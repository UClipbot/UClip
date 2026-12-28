import { describe, expect, it, vi } from 'vitest';
import type { ChangeClipDeletion } from '../generated/contracts';
import { createRowDeletions } from './rowDeletions';
import { omitHistoryRows } from './selection';

const page = {
  key: 'search',
  revision: '12',
  rows: new Map(['a', 'b', 'c', 'd'].map((id, i) => [i + 30, { id }])),
};
const remove = (id: string) => ({ id, expectedRevision: '1', deleted: true });
const saved = ({ id, deleted }: ChangeClipDeletion) => ({ id, deleted, revision: '2' });

function gate() {
  let release!: () => void;
  const wait = new Promise<void>((resolve) => (release = resolve));
  return { wait, release };
}

function fixture(hidden?: Map<string, number>) {
  const project = vi.fn<(positions: ReadonlyMap<string, number>) => void>();
  const write = vi.fn(async (request: ChangeClipDeletion) => saved(request));
  const refresh = vi.fn(async () => {});
  const finish = vi.fn();
  const queue = createRowDeletions(page, hidden, { project, write, refresh, finish });
  function rows() {
    const positions = project.mock.lastCall![0];
    return [...omitHistoryRows(page.rows, positions.values(), 34).rows.values()].map((r) => r.id);
  }
  return { queue, rows, write, refresh, finish };
}

describe('consecutive row deletions', () => {
  it('hides shifted rows immediately, writes each id once in order and refreshes once', async () => {
    const { queue, rows, write, refresh, finish } = fixture();
    const lock = gate();
    write.mockImplementationOnce(async (request) => {
      await lock.wait;
      return saved(request);
    });
    const a = queue.enqueue(page, remove('a'), 30);
    const c = queue.enqueue(page, remove('c'), 31);
    const b = queue.enqueue(page, remove('b'), 30);
    expect(rows()).toEqual(['d']);
    await queue.enqueue(page, remove('b'), 30);
    expect(write).toHaveBeenCalledTimes(1);
    expect(refresh).not.toHaveBeenCalled();
    lock.release();
    expect(await Promise.all([a, c, b])).toEqual([
      undefined,
      undefined,
      { total: 3, completed: 3, last: saved(remove('b')), failure: undefined },
    ]);
    expect(write.mock.calls.flat()).toEqual(['a', 'c', 'b'].map(remove));
    expect(refresh).toHaveBeenCalledTimes(1);
    expect(finish).toHaveBeenCalledTimes(1);
  });

  it('rolls back just a conflicting row and keeps earlier confirmed rows hidden', async () => {
    const { queue, rows, write } = fixture(new Map([['a', 30]]));
    write.mockResolvedValueOnce(saved(remove('b'))).mockRejectedValueOnce({ code: 'conflict' });
    const b = queue.enqueue(page, remove('b'), 30);
    const c = queue.enqueue(page, remove('c'), 30);
    const d = queue.enqueue(page, remove('d'), 30);
    expect(rows()).toEqual([]);
    await Promise.all([b, c]);
    expect(await d).toMatchObject({
      total: 3,
      completed: 2,
      failure: { code: 'conflict' },
      last: saved(remove('d')),
    });
    expect(rows()).toEqual(['c']);
  });

  it('accepts another click during a slow refresh and ignores its stale completion', async () => {
    const { queue, rows, refresh, finish } = fixture();
    const started = gate();
    const slow = gate();
    refresh.mockImplementationOnce(() => {
      started.release();
      return slow.wait;
    });
    const first = queue.enqueue(page, remove('a'), 30);
    await started.wait;
    const second = queue.enqueue(page, remove('b'), 30);
    expect(rows()).toEqual(['c', 'd']);
    expect(await second).toMatchObject({ completed: 2, last: saved(remove('b')) });
    slow.release();
    expect(await first).toBeUndefined();
    expect(finish).toHaveBeenCalledTimes(1);
  });

  it('retains the exact undo revision of the last success when the final write fails', async () => {
    const { queue, rows, write } = fixture();
    const deleted = { id: 'b', revision: '17', deleted: true };
    write.mockResolvedValueOnce(deleted).mockRejectedValueOnce({ code: 'storage' });
    const first = queue.enqueue(page, remove('b'), 31);
    const second = queue.enqueue(page, remove('c'), 31);
    await first;
    expect(await second).toMatchObject({
      last: deleted,
      completed: 1,
      failure: { code: 'storage' },
    });
    expect(rows()).toEqual(['a', 'c', 'd']);
  });

  it('isolates queries and revisions and reports a failed restoration without hiding it', async () => {
    const { queue, rows, write, finish } = fixture();
    const restore = { ...remove('b'), deleted: false };
    for (const other of [
      { ...page, key: 'trash' },
      { ...page, revision: '13' },
    ]) {
      await expect(queue.enqueue(other, restore, 31)).rejects.toMatchObject({ code: 'conflict' });
    }
    expect(write).not.toHaveBeenCalled();
    write.mockRejectedValueOnce({ code: 'limit_exceeded' });
    const result = queue.enqueue(page, restore, 31);
    expect(rows()).toEqual(['a', 'c', 'd']);
    expect(await result).toMatchObject({ completed: 0, failure: { code: 'limit_exceeded' } });
    expect(rows()).toEqual(['a', 'b', 'c', 'd']);
    expect(finish).toHaveBeenCalledTimes(1);
  });
});
