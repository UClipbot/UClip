import { expect, it } from 'vitest';
import { isolateHistory, redo, undo } from '@codemirror/commands';
import type { Transaction } from '@codemirror/state';
import { openViDocument, readViDocument, resetViDocument, viDraftState } from './viDocument';

function draft(text: string) {
  const state = openViDocument(text);
  const editor = {
    state,
    dispatch(tr: Transaction) {
      editor.state = tr.state;
    },
    append(insert: string) {
      editor.dispatch(
        editor.state.update({
          changes: { from: editor.state.doc.length, insert },
          annotations: isolateHistory.of('full'),
        }),
      );
    },
    flags() {
      return viDraftState(editor.state, state.doc);
    },
  };
  return editor;
}

it('opens at the end, preserves offset zero and clamps stale offsets safely', () => {
  expect(openViDocument('a\r\n🙂').selection.main.head).toBe(4);
  expect(openViDocument('a\r\n🙂', 0).selection.main.head).toBe(0);
  expect(openViDocument('a\r\n🙂', 3).selection.main.head).toBe(2);
  expect(openViDocument('a\r\n🙂', 99).selection.main.head).toBe(4);
});

it('overwrites a whole emoji and restores it with a single undo', () => {
  const editor = draft('a🙂b');
  editor.dispatch(editor.state.update({ changes: { from: 1, to: 2, insert: 'x' } }));
  expect(editor.state.doc.toString()).toBe('axb');
  expect(undo(editor)).toBe(true);
  expect(editor.state.doc.toString()).toBe('a🙂b');
  expect(redo(editor)).toBe(true);
  expect(editor.state.doc.toString()).toBe('axb');
});

it('restores a draft with one undo after reset, and can redo the reset', () => {
  const editor = draft('a\r\nb');
  const original = editor.state.doc;
  editor.append('cd');
  editor.append('\ne');
  expect(readViDocument(editor.state.doc, 'a\r\nb')).toBe('a\r\nbcd\r\ne');
  editor.dispatch(editor.state.update(resetViDocument(editor.state, original)));
  expect(editor.flags()).toEqual({ dirty: false, valid: true, canUndo: true, canRedo: false });
  expect(undo(editor)).toBe(true);
  expect(editor.state.doc.toString()).toBe('a\nbcd\ne');
  expect(redo(editor)).toBe(true);
  expect(editor.flags().dirty).toBe(false);
  expect(undo(editor)).toBe(true);
  expect(undo(editor)).toBe(true);
  expect(editor.state.doc.toString()).toBe('a\nbcd');
});

it('supports more than eight edits, then invalidates redo only on a new edit', () => {
  const editor = draft('original');
  for (let n = 0; n < 30; n++) editor.append(String(n));
  for (let n = 0; n < 30; n++) expect(undo(editor)).toBe(true);
  expect(editor.flags()).toEqual({ dirty: false, valid: true, canUndo: false, canRedo: true });
  expect(redo(editor)).toBe(true);
  editor.append(' new');
  expect(redo(editor)).toBe(false);
  expect(editor.state.doc.toString()).toBe('original0 new');
});

it('allows undoing deletion of the entire document while saving is unavailable', () => {
  const editor = draft('text');
  editor.dispatch(editor.state.update({ changes: { from: 0, to: 4 } }));
  expect(editor.flags()).toEqual({ dirty: true, valid: false, canUndo: true, canRedo: false });
  expect(undo(editor)).toBe(true);
  expect(editor.flags().valid).toBe(true);
});
