import {
  lazy,
  Suspense,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type FormEvent,
  type KeyboardEvent,
} from 'react';
import type { ClipVersion, EditableContent, EditClip } from '../generated/contracts';
import { t } from '../i18n';
import { safeError } from '../platform/client';
import { useEditorKeyboard } from '../platform/useEditorKeyboard';
import { Modal } from './Modal';
import type { ViControls, ViDraft } from './ViTextEditor';

const ViTextEditor = lazy(() => import('./ViTextEditor'));

type Draft = { original: EditableContent; entries: EditableContent[]; cursor: number };

function equal(left: EditableContent, right: EditableContent) {
  if (left.kind === 'text') return right.kind === 'text' && left.value === right.value;
  return (
    right.kind === 'files' &&
    left.value.length === right.value.length &&
    left.value.every((value, index) => value === right.value[index])
  );
}

export function ClipEditor({
  clip,
  viMode,
  load,
  save,
  onClose,
  onSaved,
}: {
  clip: ClipVersion;
  viMode: boolean;
  load: (clip: ClipVersion) => Promise<EditableContent>;
  save: (request: EditClip) => Promise<void>;
  onClose: () => void;
  onSaved: () => void;
}) {
  const [draft, setDraft] = useState<Draft | null>(null);
  // A settings change must not replace an open editor and lose its unsaved draft.
  const [useVi] = useState(viMode);
  const vi = useRef<ViControls | null>(null);
  const [viDraft, setViDraft] = useState<ViDraft>();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const committing = useRef(false);
  useLayoutEffect(() => {
    if (error && !saving) vi.current?.focus();
  }, [error, saving]);
  const loader = useRef(load);
  loader.current = load;
  useEffect(() => {
    let active = true;
    void loader
      .current(clip)
      .then((original) => {
        if (active) setDraft({ original, entries: [original], cursor: 0 });
      })
      .catch((failure) => {
        if (active) setError(safeError(failure).message);
      });
    return () => {
      active = false;
    };
  }, [clip.id, clip.expectedRevision]);

  const content = draft?.entries[draft.cursor];
  const viText = useVi && content?.kind === 'text';
  const { form, insertMode, onKeyDownCapture, resetMotion } = useEditorKeyboard(
    clip.id,
    useVi,
    viText ? undefined : content,
    change,
    step,
  );
  const dirty = viText ? viDraft?.dirty : draft && content && !equal(content, draft.original);
  const valid = viText
    ? viDraft?.valid
    : content?.kind === 'text'
      ? !!content.value
      : content?.value.every((path) => path.length > 0);

  function change(next: EditableContent) {
    setConfirmDiscard(false);
    setDraft((current) => {
      if (!current || equal(current.entries[current.cursor]!, next)) return current;
      const entries = [
        ...current.entries.slice(Math.max(0, current.cursor - 7), current.cursor + 1),
        next,
      ];
      return { ...current, entries, cursor: entries.length - 1 };
    });
  }
  function step(delta: number) {
    setConfirmDiscard(false);
    if (viText) {
      if (delta < 0) vi.current?.undo();
      else vi.current?.redo();
      return;
    }
    setDraft(
      (current) =>
        current && {
          ...current,
          cursor: Math.min(current.entries.length - 1, Math.max(0, current.cursor + delta)),
        },
    );
  }
  function handleUndo(event: KeyboardEvent<HTMLFormElement>) {
    if (
      event.defaultPrevented ||
      (viText && event.target instanceof HTMLInputElement) ||
      committing.current ||
      event.nativeEvent.isComposing ||
      event.keyCode === 229 ||
      event.altKey ||
      !(event.ctrlKey || event.metaKey)
    )
      return;
    if (event.code !== 'KeyZ' && event.code !== 'KeyY') return;
    event.preventDefault();
    step(event.code === 'KeyY' || event.shiftKey ? 1 : -1);
  }
  function close() {
    if (committing.current) return;
    if (dirty) setConfirmDiscard(true);
    else onClose();
  }
  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!content || committing.current) return;
    if (viText && !dirty) {
      onClose();
      return;
    }
    if (!dirty || !valid || (viText && !vi.current)) return;
    committing.current = true;
    setSaving(true);
    setError('');
    try {
      const edited: EditableContent = viText
        ? { kind: 'text', value: vi.current!.read() }
        : content;
      await save({ clip, content: edited });
      onSaved();
    } catch (failure) {
      setError(safeError(failure).message);
    } finally {
      committing.current = false;
      setSaving(false);
    }
  }
  return (
    <Modal title={t('edit_record')} onClose={close} wide>
      <form
        ref={form}
        className="new-form clip-editor"
        onSubmit={submit}
        onKeyDown={handleUndo}
        onKeyDownCapture={onKeyDownCapture}
        onPointerDown={resetMotion}
      >
        {content?.kind === 'files' && useVi && (
          <div
            className="clip-editor-vi-bar"
            data-testid="editor-vi-mode"
            data-mode={insertMode ? 'insert' : 'normal'}
            role="status"
            aria-live="polite"
            aria-atomic="true"
          >
            <span className="clip-editor-vi-badge">
              {t(insertMode ? 'editor_vi_insert' : 'editor_vi_normal')}
            </span>
            <span className="clip-editor-vi-hint">
              {t(insertMode ? 'editor_vi_insert_hint' : 'editor_vi_normal_hint')}
            </span>
          </div>
        )}
        {viText && (
          <Suspense fallback={<p role="status">{t('loading_full_content')}</p>}>
            <ViTextEditor
              id={clip.id}
              initial={content.value}
              saving={saving}
              controls={vi}
              onChange={(next) => {
                setConfirmDiscard(false);
                setViDraft(next);
              }}
              onClose={close}
            />
          </Suspense>
        )}
        {content?.kind === 'text' && !viText && (
          <label>
            {t('record_text')}
            <textarea
              rows={8}
              value={content.value}
              readOnly={saving}
              onChange={(event) => change({ kind: 'text', value: event.target.value })}
            />
          </label>
        )}
        {content?.kind === 'files' && (
          <>
            <p>{t('edit_file_references_hint')}</p>
            <div className="file-path-editor">
              {content.value.map((path, index) => (
                <div className="file-path-entry" key={index}>
                  <label>
                    {t('file_path_number', { 0: index + 1 })}
                    <textarea
                      rows={1}
                      value={path}
                      readOnly={saving}
                      onChange={(event) => {
                        const paths = [...content.value];
                        paths[index] = event.target.value;
                        change({ kind: 'files', value: paths });
                      }}
                    />
                  </label>
                  <button
                    type="button"
                    className="text-button"
                    disabled={saving || content.value.length <= 1}
                    onClick={() =>
                      change({
                        kind: 'files',
                        value: content.value.filter((_, at) => at !== index),
                      })
                    }
                  >
                    {t('remove_file_path', { 0: index + 1 })}
                  </button>
                </div>
              ))}
              <button
                type="button"
                className="secondary-button"
                disabled={saving || content.value.length >= 256}
                onClick={() => change({ kind: 'files', value: [...content.value, ''] })}
              >
                {t('add_file_path')}
              </button>
            </div>
          </>
        )}
        {!content && !error && <p role="status">{t('loading_full_content')}</p>}
        {error && (
          <p role="alert" className="settings-feedback">
            {t(error)}
          </p>
        )}
        {confirmDiscard && (
          <div className="editor-discard">
            <p role="alert">{t('discard_unsaved_edit')}</p>
            <button
              type="button"
              className="secondary-button"
              onClick={() => {
                setConfirmDiscard(false);
                vi.current?.focus();
              }}
            >
              {t('keep_editing')}
            </button>
            <button type="button" className="secondary-button" onClick={onClose}>
              {t('discard_changes')}
            </button>
          </div>
        )}
        <div className="form-actions">
          {draft && (
            <>
              <button
                type="button"
                className="text-button"
                disabled={saving || (viText ? !viDraft?.canUndo : draft.cursor === 0)}
                onClick={() => step(-1)}
              >
                {t('undo')}
              </button>
              <button
                type="button"
                className="text-button"
                disabled={
                  saving || (viText ? !viDraft?.canRedo : draft.cursor === draft.entries.length - 1)
                }
                onClick={() => step(1)}
              >
                {t('redo_edit')}
              </button>
              <button
                type="button"
                className="text-button"
                disabled={saving || !dirty}
                onClick={() => (viText ? vi.current?.reset() : change(draft.original))}
              >
                {t('reset_edit')}
              </button>
            </>
          )}
          <button type="button" className="secondary-button" disabled={saving} onClick={close}>
            {t('cancel')}
          </button>
          <button type="submit" className="primary-button" disabled={saving || !dirty || !valid}>
            {t(saving ? 'saving' : 'save_edit')}
          </button>
        </div>
      </form>
    </Modal>
  );
}
