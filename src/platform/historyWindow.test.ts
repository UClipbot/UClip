import { expect, test } from 'vitest';
import { missingWindow } from './historyWindow';

test('centers a random jump across a batch boundary into one request covering the visible range', () => {
  const rows = new Map<number, string>();
  for (let index = 0; index < 25; index++) rows.set(index, `row-${index}`);
  const request = missingWindow(rows, 5000, { start: 2485, end: 2520 }, 100);
  expect(request).toEqual({ offset: 2453, count: 100 });
  expect(request!.offset).toBeLessThanOrEqual(2485);
  expect(request!.offset + request!.count).toBeGreaterThanOrEqual(2520);
});

test('prefetches forward on downward scroll and backward on upward scroll without re-reading cached neighbors', () => {
  const rows = new Map<number, string>();
  for (let index = 2400; index < 2500; index++) rows.set(index, `row-${index}`);

  expect(missingWindow(rows, 5000, { start: 2485, end: 2520 }, 100)).toEqual({
    offset: 2500,
    count: 100,
  });
  expect(missingWindow(rows, 5000, { start: 2380, end: 2415 }, 100)).toEqual({
    offset: 2300,
    count: 100,
  });
  expect(missingWindow(rows, 5000, { start: 2410, end: 2450 }, 100)).toBeUndefined();
});

test('clamps cleanly near the start and end of history', () => {
  const nearEnd = new Map<number, string>([[4989, 'row-4989']]);
  expect(missingWindow(nearEnd, 5000, { start: 4980, end: 5000 }, 100)).toEqual({
    offset: 4900,
    count: 100,
  });

  const tailDown = new Map<number, string>();
  for (let index = 4900; index < 4990; index++) tailDown.set(index, `row-${index}`);
  expect(missingWindow(tailDown, 5000, { start: 4980, end: 5000 }, 100)).toEqual({
    offset: 4990,
    count: 10,
  });

  const headUp = new Map<number, string>();
  for (let index = 12; index < 112; index++) headUp.set(index, `row-${index}`);
  expect(missingWindow(headUp, 5000, { start: 0, end: 20 }, 100)).toEqual({
    offset: 0,
    count: 12,
  });
});
