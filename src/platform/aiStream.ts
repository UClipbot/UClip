import { Channel, invoke, isTauri } from '@tauri-apps/api/core';

export type AiStatus = {
  stage: 'preparing' | 'waiting' | 'started' | 'thinking' | 'searching' | 'previewing';
  delta?: string;
};

// Preserve the normal command result as the only authoritative answer. Bound React
// updates to the display rate when Codex emits a burst of individual tokens.
export async function invokeWithPreview<T>(
  command: 'ai_generate' | 'ai_transform',
  request: object,
  onDelta?: (delta: string) => void,
  onStatus?: (status: AiStatus) => void,
): Promise<T> {
  if (!isTauri()) throw 'disabled';
  if (!onDelta && !onStatus) return invoke<T>(command, { request });
  let frame: number | undefined;
  let pending = '';
  let summary = '';
  function flush() {
    frame = undefined;
    if (summary) onStatus?.({ stage: 'thinking', delta: summary });
    if (pending) onDelta?.(pending);
    summary = pending = '';
  }
  const progress = new Channel<string | AiStatus>((delta) => {
    if (!delta) return;
    if (typeof delta === 'string') pending += delta;
    else if (delta.stage === 'thinking' && delta.delta) summary += delta.delta;
    else {
      if (frame !== undefined) {
        cancelAnimationFrame(frame);
        flush();
      }
      onStatus?.(delta);
      return;
    }
    frame ??= requestAnimationFrame(flush);
  });
  try {
    return await invoke<T>(command, { request, progress });
  } finally {
    progress.onmessage = () => {};
    if (frame !== undefined) cancelAnimationFrame(frame);
    if (summary) onStatus?.({ stage: 'thinking', delta: summary });
  }
}
