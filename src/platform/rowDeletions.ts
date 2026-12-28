import type { AppError, ChangeClipDeletion, ClipDeletionSnapshot } from '../generated/contracts';
import { safeError } from './client';

type Snapshot = { key: string; revision: string; rows: ReadonlyMap<number, { id: string }> };
type Callbacks = {
  project: (positions: ReadonlyMap<string, number>) => void;
  write: (request: ChangeClipDeletion) => Promise<ClipDeletionSnapshot>;
  refresh: () => Promise<void>;
  finish: () => void;
};

// A burst belongs to one displayed snapshot. Its indices never shift, even
// when earlier clicks have already closed gaps in the visible list.
export function createRowDeletions(
  snapshot: Snapshot,
  hidden: ReadonlyMap<string, number> | undefined,
  { project, write, refresh, finish }: Callbacks,
) {
  const positions = new Map(hidden);
  let tail = Promise.resolve();
  let total = 0;
  let completed = 0;
  let failure: AppError | undefined;
  let last: ClipDeletionSnapshot | undefined;

  function matches(page: Snapshot) {
    return snapshot.key === page.key && snapshot.revision === page.revision;
  }

  async function enqueue(page: Snapshot, request: ChangeClipDeletion, index?: number) {
    if (!matches(page)) throw safeError({ code: 'conflict' });
    if (positions.has(request.id)) return;
    // Only trust a selection's fallback index outside the cache. A displayed
    // index can now point to an entirely different row in the original page.
    let position = index !== undefined && !page.rows.has(index) ? index : undefined;
    for (const [original, row] of page.rows) {
      if (row.id === request.id) {
        position = original;
        break;
      }
    }
    if (position !== undefined) {
      positions.set(request.id, position);
      project(new Map(positions));
    }
    total++;
    // Serialize only writes. A new click can start saving while the previous
    // status request is still in flight. Only the last click releases the lock.
    const save = tail.then(async () => {
      try {
        last = await write(request);
        completed++;
      } catch (error) {
        failure = safeError(error);
        positions.delete(request.id);
        project(new Map(positions));
      }
    });
    tail = save;
    try {
      await save;
      if (tail !== save) return;
      await refresh();
      if (tail !== save) return;
      return { total, completed, failure, last };
    } finally {
      if (tail === save) finish();
    }
  }

  return { matches, enqueue };
}
