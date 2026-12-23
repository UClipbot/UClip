import { expect, test } from 'vitest';
import { initialClips } from '../demo/clips';
import { extractAiConversationHistory } from './ai';
import { changeExclusions, forResult } from './resultExclusions';
import { beginActivity, recordStatus } from './aiActivity';

test('one click excludes a unique group and undo respects an individual restore', () => {
  const [a, b, c] = initialClips;
  const empty = { scope: 'result-a', groups: [], generation: 0 };
  const first = changeExclusions(empty, { type: 'exclude', items: [a!, b!, b!] }, 1);
  expect(first.groups).toEqual([[a, b]]);
  const second = changeExclusions(first, { type: 'exclude', items: [b!, c!] }, 2);
  expect(second.groups).toEqual([[a, b], [c]]);
  const restored = changeExclusions(second, { type: 'restore', id: a!.id }, 3);
  expect(changeExclusions(restored, { type: 'undo' }, 4).groups).toEqual([[b]]);
  expect(changeExclusions(restored, { type: 'restore' }, 5).groups).toEqual([]);
  expect(forResult(second, 'result-a')).toBe(second);
  expect(forResult(second, 'result-b').groups).toEqual([]);
  expect(forResult(forResult(second, 'result-b'), 'result-a').groups).toEqual([]);
});

test('follow-ups get the search and clarifications, never the activity, item contents or tokens', () => {
  const search = {
    prompt: 'Find tickets',
    clarifications: [{ question: 'Which?', answer: 'Open ones' }],
    activity: { steps: [{ text: 'private-progress' }] },
    reply: {
      kind: 'history',
      searchSummary: 'open tickets, 3 matches',
      token: 'approval',
      items: [{ preview: 'private-clip' }],
    },
  };
  expect(extractAiConversationHistory([search])).toEqual([
    { user: 'Find tickets\nWhich?\nOpen ones', assistant: 'open tickets, 3 matches' },
  ]);
  expect(extractAiConversationHistory([{ ...search, localCommand: true }])).toEqual([]);
  expect(extractAiConversationHistory([])).toEqual([]);
});

test('streamed summaries are coalesced per stage and bounded', () => {
  const waiting = recordStatus(beginActivity('prepare'), { stage: 'waiting' });
  const first = recordStatus(waiting, { stage: 'thinking', delta: 'abc' });
  const second = recordStatus(first, { stage: 'thinking', delta: 'xyz' });
  expect(second.steps.length).toBe(3);
  expect(second.steps[2]!.text).toBe('abcxyz');
  expect(
    recordStatus(second, { stage: 'thinking', delta: 'x'.repeat(35000) }).steps[2]!.text?.length,
  ).toBe(32000);
  expect(recordStatus(second, { stage: 'searching' }).steps[3]?.text).toBeUndefined();
});
