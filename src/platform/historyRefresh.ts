import type { ClipboardStatus } from '../generated/contracts';

export function sameClipboardStatus(
  previous: ClipboardStatus | null,
  next: ClipboardStatus,
): boolean {
  if (!previous) return false;
  return (
    previous.historyRevision === next.historyRevision &&
    previous.available === next.available &&
    previous.pasteAvailable === next.pasteAvailable &&
    previous.pasteTarget === next.pasteTarget &&
    previous.shortcutAvailable === next.shortcutAvailable &&
    previous.policy.enabled === next.policy.enabled &&
    previous.policy.excludePattern === next.policy.excludePattern &&
    previous.policy.maxItems === next.policy.maxItems &&
    previous.policy.shortTextFilter.enabled === next.policy.shortTextFilter.enabled &&
    previous.policy.shortTextFilter.minChars === next.policy.shortTextFilter.minChars &&
    previous.policy.shortTextFilter.minWordChars === next.policy.shortTextFilter.minWordChars &&
    previous.policy.revision === next.policy.revision &&
    (previous.error?.code ?? null) === (next.error?.code ?? null) &&
    (previous.error?.message ?? null) === (next.error?.message ?? null)
  );
}

/**
 * Coalesces concurrent non-force status refreshes into a single active flight plus
 * at most one trailing refresh, while letting forced post-mutation refreshes run immediately.
 */
export function createRefreshScheduler(task: (force: boolean) => Promise<void>) {
  let active: Promise<void> | null = null;
  let pending = false;
  let cancelled = false;

  async function drain() {
    try {
      do {
        pending = false;
        await task(false);
      } while (pending && !cancelled);
    } finally {
      active = null;
    }
  }

  return {
    run(force = false): Promise<void> {
      cancelled = false;
      if (force) {
        pending = false;
        return task(true);
      }
      if (active) {
        pending = true;
        return active;
      }
      active = drain();
      return active;
    },
    cancel() {
      cancelled = true;
      pending = false;
    },
  };
}
