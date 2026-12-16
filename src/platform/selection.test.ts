import { describe, expect, it } from 'vitest';
import { omitHistoryRows, removalTarget, selectionRange } from './selection';
describe('result selection', () => {
  it('selects inclusive ranges in display order in either direction', () => {
    expect(selectionRange(23, 30)).toEqual({ start: 23, end: 30 });
    expect(selectionRange(30, 23)).toEqual({ start: 23, end: 30 });
  });
  it('allows a single index as an inclusive range', () => {
    expect(selectionRange(25, 25)).toEqual({ start: 25, end: 25 });
  });
  it('shifts a sparse history window for removals both inside and outside the cache', () => {
    const rows = new Map([
      [0, 'head'],
      [10, 'visible'],
      [11, 'removed'],
      [12, 'next'],
    ]);
    const projected = omitHistoryRows(rows, [11, 3, 11, 16, 20], 20);
    expect([...projected.rows]).toEqual([
      [0, 'head'],
      [9, 'visible'],
      [10, 'next'],
    ]);
    expect(projected.total).toBe(17);
    expect(rows.get(11)).toBe('removed');
  });
  it('tracks the next surviving row by id, falling back to the previous row at the end', () => {
    const rows = new Map(['a', 'b', 'c', 'd'].map((id, index) => [index, { id }]));
    expect(removalTarget(rows, 4, [1])).toEqual({ index: 1, id: 'c' });
    expect(removalTarget(rows, 4, [3, 0, 1])).toEqual({ index: 0, id: 'c' });
    expect(removalTarget(rows, 4, [2, 3])).toEqual({ index: 2, id: 'b' });
    expect(removalTarget(rows, 4, [0, 1, 2, 3])).toEqual({ index: 0, id: undefined });
  });
  it('keeps the vacated position when the next row is outside the loaded window', () => {
    const rows = new Map([
      [98, { id: 'before' }],
      [99, { id: 'deleted' }],
    ]);
    expect(removalTarget(rows, 130, [99])).toEqual({ index: 99, id: undefined });
  });
});
