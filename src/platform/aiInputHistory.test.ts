import { describe, expect, test } from 'vitest';
import { AiInputHistory } from './aiInputHistory';

describe('AiInputHistory', () => {
  test('returns undefined when moving on empty history', () => {
    const history = new AiInputHistory();
    expect(history.move(-1, 'draft')).toBeUndefined();
    expect(history.move(1, 'draft')).toBeUndefined();
  });

  test('moves backward and forward through entries and restores the original draft', () => {
    const history = new AiInputHistory();
    history.submit('first');
    history.submit('second');
    history.submit('third');

    expect(history.move(1, 'wip')).toBeUndefined();
    expect(history.move(-1, 'wip')).toBe('third');
    expect(history.move(-1, 'changed while browsing')).toBe('second');
    expect(history.move(-1, 'changed again')).toBe('first');
    expect(history.move(-1, 'still oldest')).toBeUndefined();

    expect(history.move(1, 'first')).toBe('second');
    expect(history.move(1, 'second')).toBe('third');
    expect(history.move(1, 'third')).toBe('wip');
    expect(history.move(1, 'wip')).toBeUndefined();
  });

  test('restores an empty draft when exiting history', () => {
    const history = new AiInputHistory();
    history.submit('hello');

    expect(history.move(-1, '')).toBe('hello');
    expect(history.move(1, 'hello')).toBe('');
    expect(history.move(1, '')).toBeUndefined();
  });

  test('ignores empty or whitespace-only inputs and preserves raw whitespace and newlines', () => {
    const history = new AiInputHistory();
    history.submit('');
    history.submit('   \n\t  ');
    expect(history.move(-1, 'draft')).toBeUndefined();

    const multiline = '  line 1\n  line 2  ';
    const rawDraft = '  draft line 1\nline 2 ';
    history.submit(multiline);

    expect(history.move(-1, rawDraft)).toBe(multiline);
    expect(history.move(1, multiline)).toBe(rawDraft);
  });

  test('deduplicates consecutive identical submissions only', () => {
    const history = new AiInputHistory();
    history.submit('alpha');
    history.submit('alpha');
    history.submit(' alpha ');
    history.submit('beta');
    history.submit('alpha');

    expect(history.move(-1, '')).toBe('alpha');
    expect(history.move(-1, '')).toBe('beta');
    expect(history.move(-1, '')).toBe(' alpha ');
    expect(history.move(-1, '')).toBe('alpha');
    expect(history.move(-1, '')).toBeUndefined();
  });

  test('retains at most 50 entries and drops oldest first', () => {
    const history = new AiInputHistory();
    for (let i = 1; i <= 55; i += 1) {
      history.submit(`item-${i}`);
    }

    const recalled: string[] = [];
    while (true) {
      const entry = history.move(-1, 'draft');
      if (entry === undefined) break;
      recalled.push(entry);
    }

    expect(recalled).toHaveLength(50);
    expect(recalled[0]).toBe('item-55');
    expect(recalled[recalled.length - 1]).toBe('item-6');
  });

  test('submit resets browsing position even on consecutive duplicate or blank input', () => {
    const history = new AiInputHistory();
    history.submit('one');
    history.submit('two');

    expect(history.move(-1, 'old draft')).toBe('two');
    expect(history.move(-1, 'two')).toBe('one');

    history.submit('two');
    expect(history.move(1, 'after submit')).toBeUndefined();
    expect(history.move(-1, 'fresh draft')).toBe('two');
    expect(history.move(1, 'two')).toBe('fresh draft');

    expect(history.move(-1, 'draft 2')).toBe('two');
    history.submit('   ');
    expect(history.move(1, 'after blank')).toBeUndefined();
  });

  test('reset exits browsing while preserving stored entries', () => {
    const history = new AiInputHistory();
    history.submit('first');
    history.submit('second');

    expect(history.move(-1, 'draft-1')).toBe('second');
    expect(history.move(-1, 'second')).toBe('first');

    history.reset();
    expect(history.move(1, 'draft-2')).toBeUndefined();
    expect(history.move(-1, 'draft-2')).toBe('second');
    expect(history.move(1, 'second')).toBe('draft-2');
  });

  test('clear removes all entries and exits browsing', () => {
    const history = new AiInputHistory();
    history.submit('first');
    history.submit('second');
    expect(history.move(-1, 'draft')).toBe('second');

    history.clear();
    expect(history.move(-1, 'draft')).toBeUndefined();
    expect(history.move(1, 'draft')).toBeUndefined();

    history.submit('fresh');
    expect(history.move(-1, 'next')).toBe('fresh');
    expect(history.move(1, 'fresh')).toBe('next');
  });
});
