import { describe, expect, it } from 'vitest';
import type { ClipboardStatus } from '../generated/contracts';
import { createRefreshScheduler, sameClipboardStatus } from './historyRefresh';

function sampleStatus(overrides: Partial<ClipboardStatus> = {}): ClipboardStatus {
  return {
    policy: {
      enabled: true,
      shortTextFilter: { enabled: false, minChars: 3, minWordChars: 5 },
      excludePattern: '',
      maxItems: 30000,
      revision: '0',
    },
    historyRevision: '12',
    available: true,
    error: null,
    pasteAvailable: true,
    pasteTarget: false,
    shortcutAvailable: true,
    ...overrides,
  };
}

describe('sameClipboardStatus', () => {
  it('treats identical snapshots as equal and detects any changed field', () => {
    const base = sampleStatus();
    expect(sameClipboardStatus(null, base)).toBe(false);
    expect(sameClipboardStatus(base, sampleStatus())).toBe(true);
    expect(sameClipboardStatus(base, sampleStatus({ historyRevision: '13' }))).toBe(false);
    expect(sameClipboardStatus(base, sampleStatus({ available: false }))).toBe(false);
    expect(sameClipboardStatus(base, sampleStatus({ pasteTarget: true }))).toBe(false);
    for (const change of [{ enabled: true }, { minChars: 2 }, { minWordChars: 6 }]) {
      const shortTextFilter = { ...base.policy.shortTextFilter, ...change };
      expect(
        sameClipboardStatus(base, sampleStatus({ policy: { ...base.policy, shortTextFilter } })),
      ).toBe(false);
    }
    expect(
      sameClipboardStatus(
        base,
        sampleStatus({ policy: { ...base.policy, enabled: false, revision: '1' } }),
      ),
    ).toBe(false);
    expect(
      sameClipboardStatus(base, sampleStatus({ error: { code: 'clipboard', message: 'busy' } })),
    ).toBe(false);
  });
});

describe('createRefreshScheduler', () => {
  it('coalesces bursty non-force refreshes into one active flight and one trailing refresh', async () => {
    const resolvers: (() => void)[] = [];
    const calls: boolean[] = [];
    const scheduler = createRefreshScheduler(
      (force) =>
        new Promise<void>((resolve) => {
          calls.push(force);
          resolvers.push(resolve);
        }),
    );

    const first = scheduler.run(false);
    const second = scheduler.run(false);
    const third = scheduler.run(false);
    expect(calls).toEqual([false]);
    expect(second).toBe(first);
    expect(third).toBe(first);

    resolvers.shift()!();
    await Promise.resolve();
    expect(calls).toEqual([false, false]);

    resolvers.shift()!();
    await first;
    expect(calls).toEqual([false, false]);
  });

  it('runs forced refreshes immediately and stops trailing runs after cancel', async () => {
    const resolvers: (() => void)[] = [];
    const calls: boolean[] = [];
    const scheduler = createRefreshScheduler(
      (force) =>
        new Promise<void>((resolve) => {
          calls.push(force);
          resolvers.push(resolve);
        }),
    );

    const first = scheduler.run(false);
    void scheduler.run(false);
    const forced = scheduler.run(true);
    expect(calls).toEqual([false, true]);

    resolvers[1]!();
    await forced;

    scheduler.cancel();
    resolvers[0]!();
    await first;
    expect(calls).toEqual([false, true]);
  });
});
