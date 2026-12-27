import { afterEach, expect, it, vi } from 'vitest';
import { editorCaret, rememberEditorCaret, placeEditorCaret } from './editorCaret';

function field(value: string, start: number, end = start) {
  return {
    value,
    selectionStart: start,
    selectionEnd: end,
    selectionDirection: 'backward',
    scrollHeight: 180,
    scrollTop: 40,
    setSelectionRange: vi.fn(),
  } as unknown as HTMLTextAreaElement;
}
afterEach(() => vi.unstubAllGlobals());

it('stores only bounded per-record position metadata and remembers offset zero', () => {
  let json = '';
  vi.stubGlobal('localStorage', {
    getItem: () => '{bad json',
    setItem: (_: string, value: string) => {
      json = value;
    },
  });
  expect(editorCaret('new-id')).toBeUndefined();
  const input = field('private-file-path', 0, 5);
  for (let i = 0; i < 101; i++) rememberEditorCaret(String(i), 1, input);
  expect(JSON.parse(json)).toHaveLength(100);
  expect(json).not.toContain('private-file-path');
  expect(editorCaret('0')).toBeUndefined();
  expect(editorCaret('100')).toEqual({ id: '100', offset: 0, field: 1, top: 40 });
  rememberEditorCaret('1', 0, field('test', 2));
  expect(JSON.parse(json)).toHaveLength(100);
  expect(editorCaret('1')?.offset).toBe(2);
});

it('retains the position in memory when persistent storage is blocked', () => {
  vi.stubGlobal('localStorage', {
    setItem() {
      throw new Error('denied');
    },
  });
  rememberEditorCaret('no-storage', 0, field('hello', 3));
  expect(editorCaret('no-storage')?.offset).toBe(3);
});

it('clamps stale positions, preserves surrogate pairs and reveals the first or last line', () => {
  const input = field('a🙂b', 0);
  placeEditorCaret(input, 100);
  expect(input.setSelectionRange).toHaveBeenLastCalledWith(4, 4);
  expect(input.scrollTop).toBe(180);
  placeEditorCaret(input, 2, 20);
  expect(input.setSelectionRange).toHaveBeenLastCalledWith(1, 1);
  expect(input.scrollTop).toBe(20);
  placeEditorCaret(input, 0, 10);
  expect(input.scrollTop).toBe(0);
});
