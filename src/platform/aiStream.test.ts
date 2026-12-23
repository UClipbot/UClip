import { afterEach, expect, test, vi } from 'vitest';
import { invokeWithPreview } from './aiStream';

const invoke = vi.hoisted(() => vi.fn());
vi.mock('@tauri-apps/api/core', () => ({
  invoke,
  isTauri: () => true,
  Channel: class {
    constructor(public onmessage: (text: string) => void) {}
  },
}));

afterEach(() => {
  vi.unstubAllGlobals();
  invoke.mockReset();
});

test.each(['ai_generate', 'ai_transform'] as const)(
  '%s batches text and discards late events',
  async (command) => {
    const frames: Array<() => void> = [];
    vi.stubGlobal('requestAnimationFrame', (callback: () => void) => frames.push(callback));
    const cancel = vi.fn();
    vi.stubGlobal('cancelAnimationFrame', cancel);
    let finish!: (s: string) => void;
    invoke.mockImplementation(
      () =>
        new Promise<string>((resolve) => {
          finish = resolve;
        }),
    );
    const onText = vi.fn();
    const result = invokeWithPreview<string>(command, { requestId: 'a' }, onText);
    const progress = invoke.mock.calls[0]![1].progress;
    progress.onmessage('你');
    progress.onmessage('好');
    expect(frames).toHaveLength(1);
    frames[0]!();
    expect(onText).toHaveBeenCalledExactlyOnceWith('你好');
    progress.onmessage('unpainted');
    finish('final');
    expect(await result).toBe('final');
    expect(cancel).toHaveBeenCalledWith(2);
    progress.onmessage('late');
    expect(frames).toHaveLength(2);
    expect(onText).toHaveBeenCalledTimes(1);
  },
);

test('calls without a preview keep the original command shape', async () => {
  invoke.mockResolvedValue('ok');
  expect(await invokeWithPreview('ai_transform', { requestId: 'b' })).toBe('ok');
  expect(invoke).toHaveBeenCalledWith('ai_transform', { request: { requestId: 'b' } });
});

test('separates activity events from answer text and closes both when finished', async () => {
  const frames: Array<() => void> = [];
  vi.stubGlobal('requestAnimationFrame', (callback: () => void) => frames.push(callback));
  vi.stubGlobal('cancelAnimationFrame', vi.fn());
  let finish!: (value: string) => void;
  invoke.mockImplementation(
    () =>
      new Promise<string>((resolve) => {
        finish = resolve;
      }),
  );
  const text = vi.fn();
  const status = vi.fn();
  const result = invokeWithPreview('ai_generate', {}, text, status);
  const channel = invoke.mock.calls[0]![1].progress;
  channel.onmessage({ stage: 'started' });
  channel.onmessage({ stage: 'thinking', delta: 'summary ' });
  channel.onmessage({ stage: 'thinking', delta: 'of work' });
  channel.onmessage('answer');
  frames[0]!();
  expect(text).toHaveBeenCalledExactlyOnceWith('answer');
  expect(status.mock.calls).toEqual([
    [{ stage: 'started' }],
    [{ stage: 'thinking', delta: 'summary of work' }],
  ]);
  finish('done');
  await result;
  channel.onmessage({ stage: 'thinking', delta: 'late' });
  expect(status).toHaveBeenCalledTimes(2);
});
