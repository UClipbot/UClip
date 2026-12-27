import { history, isolateHistory, redoDepth, undoDepth } from '@codemirror/commands';
import {
  EditorState,
  Text,
  type ChangeSpec,
  type Extension,
  type TransactionSpec,
} from '@codemirror/state';

function caret(doc: Text, offset = doc.length) {
  const anchor = Math.max(0, Math.min(offset, doc.length));
  if (anchor && (doc.sliceString(anchor - 1, anchor + 1).codePointAt(0) ?? 0) > 0xffff)
    return anchor - 1;
  return anchor;
}

// Vim's overwrite operation can replace just one UTF-16 unit of an emoji.
// Include the orphaned half in the same transaction, so undo restores the pair.
const wholeCharacters = EditorState.transactionFilter.of((tr) => {
  if (!tr.docChanged) return tr;
  const fixes: ChangeSpec[] = [];
  tr.changes.iterChangedRanges((from, to, start, end) => {
    if (from === to) return;
    const doc = tr.newDoc;
    if (caret(tr.startState.doc, from) < from && caret(doc, start) === start)
      fixes.push({ from: start - 1, to: start });
    if (caret(tr.startState.doc, to) < to && caret(doc, end) === end)
      fixes.push({ from: end, to: end + 1 });
  });
  return fixes.length ? [tr, { changes: fixes, sequential: true }] : tr;
});

export function openViDocument(value: string, offset?: number, extensions: Extension = []) {
  // Match textarea offsets even when the original clip came from Windows.
  const doc = Text.of(value.split(/\r\n?|\n/));
  return EditorState.create({
    doc,
    selection: { anchor: caret(doc, offset) },
    extensions: [history(), wholeCharacters, extensions],
  });
}

export function readViDocument(doc: Text, initial: string) {
  // Vi operators work with LF. Restore a consistent original separator on save.
  const separator = initial.match(/\r\n?|\n/)?.[0];
  if (separator === '\r\n' && !/(^|[^\r])\n|\r(?!\n)/.test(initial))
    return doc.sliceString(0, doc.length, separator);
  if (separator === '\r' && !initial.includes('\n'))
    return doc.sliceString(0, doc.length, separator);
  return doc.toString();
}

export function viDraftState(state: EditorState, initial: Text) {
  return {
    dirty: !state.doc.eq(initial),
    valid: state.doc.length > 0,
    canUndo: undoDepth(state) > 0,
    canRedo: redoDepth(state) > 0,
  };
}

export function resetViDocument(state: EditorState, initial: Text): TransactionSpec {
  return {
    changes: { from: 0, to: state.doc.length, insert: initial },
    selection: { anchor: caret(initial, state.selection.main.head) },
    annotations: isolateHistory.of('full'),
    scrollIntoView: true,
  };
}
