export const HISTORY_BATCH = 100;
export const MAX_HISTORY_WINDOW = 1000;
export const MAX_CACHED_ROWS = 4000;

export type HistoryRange = { start: number; end: number };
export type HistoryWindowRequest = { offset: number; count: number };

export function missingWindow<T>(
  rows: ReadonlyMap<number, T>,
  total: number,
  range: HistoryRange,
  batch = HISTORY_BATCH,
): HistoryWindowRequest | undefined {
  const start = Math.max(0, range.start);
  const end = Math.min(total, range.end);
  let firstMiss = -1;
  let lastMiss = -1;
  for (let index = start; index < end; index++) {
    if (!rows.has(index)) {
      if (firstMiss === -1) firstMiss = index;
      lastMiss = index;
    }
  }
  if (firstMiss === -1) return undefined;
  const span = lastMiss - firstMiss + 1;
  const target = Math.min(total, Math.min(MAX_HISTORY_WINDOW, Math.max(batch, span)));
  if (firstMiss > 0 && rows.has(firstMiss - 1)) {
    // Incremental downward scroll: start at the first missing row and prefetch ahead.
    const count = Math.min(target, total - firstMiss);
    return count > 0 ? { offset: firstMiss, count } : undefined;
  }
  if (lastMiss + 1 < total && rows.has(lastMiss + 1)) {
    // Incremental upward scroll: end right before the cached boundary and prefetch above.
    const endExclusive = lastMiss + 1;
    const offset = Math.max(0, endExclusive - target);
    const count = endExclusive - offset;
    return count > 0 ? { offset, count } : undefined;
  }
  // Random jump (e.g. dragging the scrollbar to the middle): center the batch so the
  // entire visible range loads in one request with overscan cached in both directions.
  const padBefore = Math.floor((target - span) / 2);
  const offset = Math.max(0, Math.min(firstMiss - padBefore, total - target));
  const count = Math.min(target, total - offset);
  return count > 0 ? { offset, count } : undefined;
}
