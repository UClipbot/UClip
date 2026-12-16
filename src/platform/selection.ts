// Positions belong to one history query and its database revision.
export function selectionRange(anchor: number, target: number) {
  return { start: Math.min(anchor, target), end: Math.max(anchor, target) };
}

// Keep the neighbour's identity if a new capture shifts the rows during deletion.
// A sparse cache may not contain it yet, so also retain the first vacated position.
export function removalTarget(
  rows: ReadonlyMap<number, { id: string }>,
  total: number,
  removed: readonly number[],
) {
  const index = Math.min(...removed);
  if (index < 0 || index >= total) return null;
  const positions = new Set(removed);
  let next = index + 1;
  while (positions.has(next)) next++;
  return { index, id: rows.get(next < total ? next : index - 1)?.id };
}

// Rows are ordered by position and may be sparse. Removed rows can be outside the cache.
export function omitHistoryRows<T>(
  rows: ReadonlyMap<number, T>,
  removedPositions: Iterable<number>,
  total: number,
) {
  const removed = [...new Set(removedPositions)]
    .filter((index) => index >= 0 && index < total)
    .sort((a, b) => a - b);
  const remaining = new Map<number, T>();
  let skipped = 0;
  for (const [index, item] of rows) {
    while (skipped < removed.length && removed[skipped]! < index) skipped++;
    if (removed[skipped] !== index) remaining.set(index - skipped, item);
  }
  return { rows: remaining, total: total - removed.length };
}
