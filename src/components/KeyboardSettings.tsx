import { t } from '../i18n';
import { useEffect, useRef, useState } from 'react';
import type { KeyBindings, KeyboardSnapshot, UpdateKeyBindings } from '../generated/contracts';
import {
  DEFAULT_KEYS,
  bindingError,
  formatKey,
  formatRemovalKey,
  keyLabels,
} from '../platform/keyboard';
import { safeError } from '../platform/client';

export function KeyboardSettings({
  snapshot,
  busy,
  primary,
  save,
}: {
  snapshot?: KeyboardSnapshot;
  busy: boolean;
  primary: string;
  save: (request: UpdateKeyBindings) => Promise<unknown>;
}) {
  const [draft, setDraft] = useState<KeyBindings>(DEFAULT_KEYS);
  const [recording, setRecording] = useState<keyof KeyBindings | null>(null);
  const [feedback, setFeedback] = useState('');
  const committedBindings = useRef('');
  const bindingsKey = snapshot ? JSON.stringify(snapshot.bindings) : '';
  useEffect(() => {
    if (!snapshot) return;
    if (committedBindings.current !== bindingsKey) {
      committedBindings.current = bindingsKey;
      setDraft(snapshot.bindings);
    }
  }, [snapshot, bindingsKey]);
  const error = bindingError(draft);
  return (
    <section className="settings-section" aria-labelledby="window-shortcuts-heading">
      <h3 id="window-shortcuts-heading">{t('window_shortcuts')}</h3>
      <p className="settings-feedback">
        {t(
          'click_a_shortcut_and_press_new_keys_input_methods_menus_and_text_editing_take_priority_esc_always_provides_a_way_out',
        )}
      </p>
      <div className="settings-card">
        <label className="setting-row" htmlFor="history-vi-mode">
          <span>{t('history_vi_mode')}</span>
          <input
            id="history-vi-mode"
            data-testid="history-vi-mode"
            type="checkbox"
            aria-describedby="history-vi-mode-hint"
            checked={!!snapshot?.viMode}
            disabled={!snapshot || busy}
            onChange={(event) => {
              if (!snapshot || busy) return;
              const viMode = event.target.checked;
              setRecording(null);
              setFeedback('');
              void save({
                bindings: snapshot.bindings,
                viMode,
                expectedRevision: snapshot.revision,
              })
                .then(() =>
                  setFeedback(viMode ? 'history_vi_mode_enabled' : 'history_vi_mode_disabled'),
                )
                .catch((failure) => setFeedback(safeError(failure).message));
            }}
          />
        </label>
        <p id="history-vi-mode-hint" className="settings-feedback">
          {t('history_vi_mode_hint')}
        </p>
        {(Object.keys(keyLabels) as (keyof KeyBindings)[]).map((action) => (
          <div className="setting-row" key={action}>
            <span>{t(keyLabels[action])}</span>
            <button
              className="secondary-button keycap-button"
              type="button"
              disabled={!snapshot || busy}
              aria-label={t('change_shortcut_for_0', { 0: t(keyLabels[action]) })}
              aria-pressed={recording === action}
              onClick={() => {
                setRecording(action);
                setFeedback('');
              }}
              onKeyDownCapture={(event) => {
                if (recording !== action) return;
                event.preventDefault();
                event.stopPropagation();
                if (event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) {
                  setFeedback('finish_composing_text_first');
                  return;
                }
                if (event.code === 'Escape') {
                  setRecording(null);
                  return;
                }
                if (/^(Control|Shift|Alt|Meta)(Left|Right)$/.test(event.code)) return;
                const mac = primary === '⌘';
                if (mac ? event.ctrlKey : event.metaKey) {
                  setFeedback('use_the_ctrl_cmd_modifier_for_this_platform');
                  return;
                }
                setDraft({
                  ...draft,
                  [action]: {
                    code: event.code === 'NumpadEnter' ? 'Enter' : event.code,
                    primary: mac ? event.metaKey : event.ctrlKey,
                    alt: event.altKey,
                    shift: event.shiftKey,
                  },
                });
                setRecording(null);
              }}
            >
              {recording === action
                ? t('press_keys')
                : action === 'remove'
                  ? formatRemovalKey(draft, primary)
                  : formatKey(draft[action], primary)}
            </button>
          </div>
        ))}
      </div>
      <div className="form-actions">
        <button
          className="secondary-button"
          type="button"
          disabled={busy}
          onClick={() => {
            setDraft(DEFAULT_KEYS);
            setRecording(null);
            setFeedback('default_shortcuts_have_not_been_saved_yet');
          }}
        >
          {t('restore_default_shortcuts')}
        </button>
        <button
          className="primary-button"
          type="button"
          data-testid="save-window-keys"
          disabled={!snapshot || busy || !!error || !!recording}
          onClick={() => {
            if (snapshot)
              void save({ bindings: draft, viMode: null, expectedRevision: snapshot.revision })
                .then(() => setFeedback('window_shortcuts_saved'))
                .catch((error) => setFeedback(safeError(error).message));
          }}
        >
          {t('save_window_shortcuts')}
        </button>
      </div>
      <p className="settings-feedback" role="status">
        {t(error || feedback)}
      </p>
    </section>
  );
}
