import { useLayoutEffect, useRef, useState, type KeyboardEvent } from 'react';
import type { EditableContent } from '../generated/contracts';
import { editorCaret, placeEditorCaret, rememberEditorCaret } from './editorCaret';
import { VI_PREFIX_TIMEOUT_MS } from './keyboard';
import { viEdit, type Register } from './viEditor';

export function useEditorKeyboard(
  id: string,
  viMode: boolean,
  content: EditableContent | undefined,
  change: (next: EditableContent) => void,
  step: (delta: number) => void,
) {
  const form = useRef<HTMLFormElement>(null);
  const active = useRef<HTMLTextAreaElement | null>(null);
  const pending = useRef<{ input: HTMLTextAreaElement; pos: number } | null>(null);
  const prefix = useRef<{ key: string; at: number } | null>(null);
  const column = useRef<number | undefined>(undefined);
  const register = useRef<Register | undefined>(undefined);
  const [insertMode, setInsertMode] = useState(false);
  const loaded = !!content;

  function resetMotion() {
    prefix.current = null;
    column.current = undefined;
  }

  useLayoutEffect(() => {
    const root = form.current;
    if (!root || !loaded) return;
    const fields = root.querySelectorAll('textarea');
    const saved = editorCaret(id);
    const field = fields[saved?.field ?? 0] ?? fields[0];
    if (!field) return;
    function remember() {
      const input = active.current;
      if (!input || !root) return;
      const index = Array.from(root.querySelectorAll('textarea')).indexOf(input);
      if (index >= 0) rememberEditorCaret(id, index, input);
    }
    function focus(event: FocusEvent) {
      if (event.target instanceof HTMLTextAreaElement && active.current !== event.target) {
        active.current = event.target;
        resetMotion();
      }
    }
    root.addEventListener('focusin', focus);
    window.addEventListener('pagehide', remember);
    active.current = field;
    placeEditorCaret(field, saved?.offset ?? field.value.length, saved?.top);
    field.focus();
    return () => {
      remember();
      root.removeEventListener('focusin', focus);
      window.removeEventListener('pagehide', remember);
    };
  }, [id, loaded]);

  useLayoutEffect(() => {
    setInsertMode(false);
    resetMotion();
    register.current = undefined;
  }, [id, viMode]);

  // React has now committed a controlled value changed by a normal-mode command.
  useLayoutEffect(() => {
    if (pending.current) {
      const { input, pos } = pending.current;
      pending.current = null;
      placeEditorCaret(input, pos);
    }
  }, [content]);

  // Capture before Modal's native Escape listener. In normal mode an unhandled
  // Escape still follows the existing close / confirm-discard path.
  function onKeyDownCapture(event: KeyboardEvent<HTMLFormElement>) {
    const input = event.target;
    if (!viMode || !content || !(input instanceof HTMLTextAreaElement) || input.readOnly) return;
    const key = event.key;
    if (event.nativeEvent.isComposing || event.keyCode === 229 || key === 'Process') {
      resetMotion();
      return;
    }
    const consume = () => {
      event.preventDefault();
      event.stopPropagation();
    };
    if (key === 'Escape') {
      if (insertMode || prefix.current || event.repeat) consume();
      setInsertMode(false);
      resetMotion();
      return;
    }
    if (insertMode) return;
    if (event.ctrlKey || event.metaKey || event.altKey) {
      resetMotion();
      if (event.ctrlKey && !event.altKey && !event.metaKey && key === 'r') {
        consume();
        step(1);
      }
      return;
    }
    if (key === 'Shift') return;
    if (key.length !== 1 && !['Enter', 'Backspace', 'Delete'].includes(key)) {
      resetMotion();
      return;
    }
    consume();
    if (event.repeat && !['h', 'j', 'k', 'l', ' ', 'w', 'b', 'Backspace'].includes(key)) return;
    const now = performance.now();
    const prev = prefix.current;
    prefix.current = null;
    if (key !== 'j' && key !== 'k') column.current = undefined;
    const command = prev && now - prev.at < VI_PREFIX_TIMEOUT_MS ? prev.key + key : key;
    if (['g', 'd', 'y', 'c'].includes(command)) {
      prefix.current = { key, at: now };
      return;
    }
    if (command === 'u') {
      step(-1);
      return;
    }
    const result = viEdit(
      input.value,
      input.selectionStart,
      command,
      register.current,
      column.current,
    );
    if (!result) return;
    column.current = result.column;
    if (result.register) register.current = result.register;
    if (result.insert) setInsertMode(true);
    if (result.text === undefined || result.text === input.value) {
      placeEditorCaret(input, result.pos);
      return;
    }
    pending.current = { input, pos: result.pos };
    if (content.kind === 'text') {
      change({ kind: 'text', value: result.text });
    } else {
      const paths = [...content.value];
      const index = Array.from(event.currentTarget.querySelectorAll('textarea')).indexOf(input);
      paths[index] = result.text;
      change({ kind: 'files', value: paths });
    }
  }

  return { form, insertMode, onKeyDownCapture, resetMotion };
}
