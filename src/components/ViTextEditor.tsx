import { useLayoutEffect, useRef, useState, type RefObject } from 'react';
import { defaultKeymap, historyKeymap, isolateHistory, redo, undo } from '@codemirror/commands';
import { bracketMatching, indentUnit } from '@codemirror/language';
import { Compartment, EditorState } from '@codemirror/state';
import {
  drawSelection,
  EditorView,
  highlightActiveLine,
  highlightActiveLineGutter,
  keymap,
  lineNumbers,
} from '@codemirror/view';
import { getCM, Vim, vim } from '@replit/codemirror-vim';
import { t } from '../i18n';
import { editorCaret, rememberPosition } from '../platform/editorCaret';
import {
  openViDocument,
  readViDocument,
  resetViDocument,
  viDraftState,
} from '../platform/viDocument';
import { ViEditorPanel, type ViEditorMode } from './ViEditorPanel';

export type ViDraft = ReturnType<typeof viDraftState>;
export type ViControls = {
  read: () => string;
  undo: () => void;
  redo: () => void;
  reset: () => void;
  focus: () => void;
};

const closeEditor = new WeakMap<EditorView, () => void>();
Vim.defineEx('quit', 'q', (cm) => closeEditor.get(cm.cm6)?.());
Vim.defineEx('wq', 'wq', (cm) => cm.save?.());

function status(view: EditorView) {
  const cm = getCM(view);
  const vi = cm?.state.vim;
  let mode: ViEditorMode = 'normal';
  if (vi?.insertMode) mode = cm?.state.overwrite ? 'replace' : 'insert';
  else if (vi?.visualMode) mode = vi.visualLine ? 'line' : vi.visualBlock ? 'block' : 'visual';
  const { doc, selection } = view.state;
  const head = selection.main.head;
  const line = doc.lineAt(head);
  return {
    mode,
    line: line.number,
    lines: doc.lines,
    column: head - line.from + 1,
    keys: mode === 'normal' ? (vi?.status ?? '') : '',
  };
}

export default function ViTextEditor({
  id,
  initial,
  saving,
  controls,
  onChange,
  onClose,
}: {
  id: string;
  initial: string;
  saving: boolean;
  controls: RefObject<ViControls | null>;
  onChange: (draft: ViDraft) => void;
  onClose: () => void;
}) {
  const host = useRef<HTMLDivElement>(null);
  const [info, setInfo] = useState({
    mode: 'normal' as ViEditorMode,
    line: 1,
    lines: 1,
    column: 1,
    keys: '',
  });
  const callbacks = useRef({ onChange, onClose });
  callbacks.current = { onChange, onClose };
  const editor = useRef<EditorView | null>(null);
  const [locked] = useState(() => new Compartment());

  useLayoutEffect(() => {
    const parent = host.current!;
    const saved = editorCaret(id);
    let disposed = false;
    let scheduled = false;
    let changedInCommand = false;
    function refresh() {
      if (scheduled) return;
      scheduled = true;
      // A Vim operation can dispatch several transactions before the mode settles.
      queueMicrotask(() => {
        scheduled = false;
        if (!disposed) setInfo(status(view));
      });
    }
    const nonce = document.querySelector<HTMLStyleElement>('#editor-style-nonce')?.nonce;
    const state = openViDocument(initial, saved?.offset, [
      ...(nonce ? [EditorView.cspNonce.of(nonce)] : []),
      locked.of(EditorState.readOnly.of(false)),
      EditorView.contentAttributes.of({
        'aria-label': t('record_text'),
        spellcheck: 'false',
        tabindex: '0',
      }),
      lineNumbers(),
      highlightActiveLineGutter(),
      highlightActiveLine(),
      EditorView.lineWrapping,
      drawSelection(),
      bracketMatching(),
      indentUnit.of('  '),
      vim(),
      keymap.of([...defaultKeymap, ...historyKeymap]),
      // The Vim adapter groups its own changes as a composition, but browser
      // typing after cw, o, etc. arrives separately. Keep it in that undo step.
      EditorState.transactionFilter.of((tr) => {
        if (
          changedInCommand &&
          tr.docChanged &&
          (tr.isUserEvent('input.type') || tr.isUserEvent('delete')) &&
          cm.state.vim?.insertMode
        )
          return [{ userEvent: 'input.type.compose' }, tr];
        return tr;
      }),
      EditorView.updateListener.of((update) => {
        for (const tr of update.transactions) {
          if (tr.docChanged)
            changedInCommand = tr.isUserEvent('input.type') || tr.isUserEvent('delete');
          else if (tr.isUserEvent('select')) changedInCommand = false;
        }
        if (update.docChanged) callbacks.current.onChange(viDraftState(update.state, state.doc));
        if (update.docChanged || update.selectionSet) refresh();
      }),
    ]);
    const view = new EditorView({ state, parent });
    editor.current = view;
    const cm = getCM(view)!;
    const form = parent.closest('form')!;
    const save = () => form.requestSubmit();
    const close = () => callbacks.current.onClose();
    cm.save = save;
    closeEditor.set(view, close);
    const remember = () =>
      rememberPosition(id, 0, view.state.selection.main.head, view.scrollDOM.scrollTop);

    function keyboard(event: KeyboardEvent) {
      if (event.isComposing || event.keyCode === 229 || event.key === 'Process') {
        // Let the browser finish the composition without a Vim or modal command.
        event.stopPropagation();
        return;
      }
      if (view.state.readOnly) {
        event.preventDefault();
        event.stopPropagation();
        return;
      }
      if (!view.contentDOM.contains(event.target as Node)) return;
      const vi = cm.state.vim;
      const key = event.key.toLowerCase();
      const primary = (event.ctrlKey || event.metaKey) && !event.altKey;
      if (primary && ['s', 'z', 'y'].includes(key)) {
        event.preventDefault();
        event.stopPropagation();
        if (key === 's') save();
        else if (key === 'y' || event.shiftKey) redo(view);
        else undo(view);
      } else if (
        event.key === 'Escape' &&
        !vi?.insertMode &&
        !vi?.visualMode &&
        !vi?.status &&
        !cm.state.dialog
      ) {
        event.preventDefault();
        event.stopPropagation();
        if (!event.repeat) close();
      } else if (!vi?.insertMode && !event.repeat) {
        // Separate normal-mode edit commands even if adjacent and typed rapidly.
        changedInCommand = false;
        view.dispatch({ annotations: isolateHistory.of('before') });
      }
    }
    view.dom.addEventListener('keydown', keyboard, true);
    cm.on('vim-mode-change', refresh);
    cm.on('vim-keypress', refresh);
    cm.on('vim-command-done', refresh);
    window.addEventListener('pagehide', remember);
    controls.current = {
      read: () => readViDocument(view.state.doc, initial),
      focus: () => view.focus(),
      undo: () => {
        undo(view);
        view.focus();
      },
      redo: () => {
        redo(view);
        view.focus();
      },
      reset: () => {
        view.dispatch(resetViDocument(view.state, state.doc));
        view.focus();
      },
    };
    view.focus();
    if (saved) view.scrollDOM.scrollTop = saved.top;
    view.dispatch({ effects: EditorView.scrollIntoView(state.selection.main.head) });
    refresh();
    return () => {
      disposed = true;
      remember();
      window.removeEventListener('pagehide', remember);
      view.dom.removeEventListener('keydown', keyboard, true);
      controls.current = null;
      editor.current = null;
      closeEditor.delete(view);
      view.destroy();
      // The plugin stores registers, marks and search history globally by default.
      Vim.resetVimGlobalState_();
    };
  }, [id, initial, controls, locked]);

  useLayoutEffect(() => {
    editor.current?.dispatch({
      effects: locked.reconfigure([
        EditorState.readOnly.of(saving),
        EditorView.editable.of(!saving),
      ]),
    });
  }, [saving, locked]);
  return <ViEditorPanel hostRef={host} {...info} />;
}
