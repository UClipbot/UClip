import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type RefObject,
} from 'react';
import type { Clip } from '../demo/clips';
import { t } from '../i18n';
import {
  aiClient,
  aiErrorMessageKey,
  clipExcerpt,
  createRequestId,
  formatAiEndpoint,
  getAiReadiness,
  parseAiErrorCode,
  toAttachedClip,
  type AiErrorCode,
  type HistoryResult,
  type AiSettingsSnapshot,
  type AttachedClip,
} from '../platform/ai';
import { AiHistoryResult } from './AiHistoryResult';
import { Icon } from './Icon';

interface AiResultState {
  kind: 'text';
  text: string;
  attachedClip: AttachedClip | null;
}

const QUICK_PROMPTS = [
  { id: 'translate', labelKey: 'ai_quick_translate', promptKey: 'ai_prompt_translate' },
  { id: 'summarize', labelKey: 'ai_quick_summarize', promptKey: 'ai_prompt_summarize' },
  { id: 'polish', labelKey: 'ai_quick_polish', promptKey: 'ai_prompt_polish' },
] as const;

export interface AiAssistantBarProps {
  native: boolean;
  panelRef?: RefObject<HTMLElement | null>;
  attachableClip: Clip | null;
  savingDisabled?: boolean;
  onClose: () => void;
  onOpenSettings: () => void;
  onSaveResult: (text: string) => Promise<boolean>;
  onNotify: (message: string) => void;
}

export default function AiAssistantBar({
  native,
  panelRef,
  attachableClip,
  savingDisabled = false,
  onClose,
  onOpenSettings,
  onSaveResult,
  onNotify,
}: AiAssistantBarProps) {
  const [settings, setSettings] = useState<AiSettingsSnapshot | null>(null);
  const [loadError, setLoadError] = useState('');
  const [prompt, setPrompt] = useState('');
  const [attachedClip, setAttachedClip] = useState<AttachedClip | null>(null);
  const [generating, setGenerating] = useState(false);
  const [result, setResult] = useState<AiResultState | HistoryResult | null>(null);
  const [error, setError] = useState('');
  const [errorCode, setErrorCode] = useState<AiErrorCode | 'unknown' | null>(null);
  const [copyingResult, setCopyingResult] = useState(false);
  const [savingResult, setSavingResult] = useState(false);

  const inputRef = useRef<HTMLTextAreaElement>(null);
  const composingRef = useRef(false);
  const mountedRef = useRef(true);
  const settingsGenRef = useRef(0);
  const activeRequestIdRef = useRef<string | null>(null);
  const clearResult = useCallback(() => {
    const id = activeRequestIdRef.current;
    activeRequestIdRef.current = null;
    if (id) void aiClient.cancel(id).catch(() => {});
    setGenerating(false);
    setResult(null);
  }, []);
  const settingsRevision = useRef('');

  const refreshSettings = useCallback(async () => {
    if (!native) return;
    const generation = ++settingsGenRef.current;
    try {
      const next = await aiClient.getSettings();
      if (!mountedRef.current || generation !== settingsGenRef.current) return;
      if (settingsRevision.current && settingsRevision.current !== next.revision) {
        clearResult();
        setAttachedClip(null);
        setError('');
        setErrorCode(null);
      }
      settingsRevision.current = next.revision;
      setSettings(next);
      setLoadError('');
    } catch (failure) {
      if (!mountedRef.current || generation !== settingsGenRef.current) return;
      setLoadError(aiErrorMessageKey(failure));
    }
  }, [native, clearResult]);

  useEffect(() => {
    mountedRef.current = true;
    requestAnimationFrame(() => {
      inputRef.current?.focus({ preventScroll: true });
    });
    return () => {
      mountedRef.current = false;
      const pendingRequestId = activeRequestIdRef.current;
      activeRequestIdRef.current = null;
      if (pendingRequestId) {
        void aiClient.cancel(pendingRequestId).catch(() => {});
      }
    };
  }, []);

  useEffect(() => {
    if (!native) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void refreshSettings();
    const onFocus = () => {
      if (!disposed) void refreshSettings();
    };
    window.addEventListener('focus', onFocus);
    void aiClient
      .onSettingsChanged(() => {
        if (!disposed) void refreshSettings();
      })
      .then((stop) => {
        if (disposed) stop();
        else unlisten = stop;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      window.removeEventListener('focus', onFocus);
      unlisten?.();
    };
  }, [native, refreshSettings]);

  useEffect(() => {
    const element = inputRef.current;
    if (!element) return;
    element.style.height = 'auto';
    element.style.height = `${Math.min(element.scrollHeight, 84)}px`;
  }, [prompt]);

  const readiness = getAiReadiness(settings, native, loadError);
  const canSubmit = native && readiness === 'ready' && !generating && prompt.trim().length > 0;
  const endpointHost = settings ? formatAiEndpoint(settings.baseUrl) : '';
  const targetSummary =
    settings && (settings.model.trim() || endpointHost)
      ? [settings.model.trim(), endpointHost].filter(Boolean).join(' · ')
      : '';
  const attachableDiffers = !!(
    attachedClip &&
    attachableClip &&
    (attachableClip.id !== attachedClip.id ||
      (attachableClip.revision ?? 'demo') !== attachedClip.revision)
  );

  function focusInputEnd() {
    requestAnimationFrame(() => {
      const element = inputRef.current;
      if (!element) return;
      element.focus({ preventScroll: true });
      const length = element.value.length;
      element.setSelectionRange(length, length);
    });
  }

  function applyQuickPrompt(promptKey: string) {
    if (generating) return;
    clearResult();
    setPrompt(t(promptKey));
    setError('');
    setErrorCode(null);
    focusInputEnd();
  }

  function attachCurrentClip() {
    if (generating || !attachableClip) return;
    setAttachedClip(toAttachedClip(attachableClip));
    clearResult();
    setError('');
    setErrorCode(null);
    focusInputEnd();
  }

  function removeAttachedClip() {
    if (generating) return;
    setAttachedClip(null);
    clearResult();
    setError('');
    setErrorCode(null);
    focusInputEnd();
  }

  function handleCancel() {
    clearResult();
    focusInputEnd();
    setErrorCode('cancelled');
    setError('ai_error_cancelled');
  }

  async function handleSubmit() {
    if (!canSubmit || !settings || (activeRequestIdRef.current && !result)) return;
    const requestId = createRequestId();
    activeRequestIdRef.current = requestId;
    setResult(null);
    setGenerating(true);
    setError('');
    setErrorCode(null);

    try {
      const output = await aiClient.generate({
        requestId,
        revision: settings.revision,
        prompt: prompt.trim(),
        clip: attachedClip ? { id: attachedClip.id, revision: attachedClip.revision } : null,
      });
      if (!mountedRef.current || activeRequestIdRef.current !== requestId) return;
      setGenerating(false);
      if (settingsRevision.current !== settings.revision) return;
      setResult(output.kind === 'history' ? output : { ...output, attachedClip });
    } catch (failure) {
      if (!mountedRef.current || activeRequestIdRef.current !== requestId) return;
      activeRequestIdRef.current = null;
      setGenerating(false);
      const code = parseAiErrorCode(failure);
      setErrorCode(code);
      setError(aiErrorMessageKey(failure));
      if (code === 'changed' || code === 'disabled' || code === 'key' || code === 'config') {
        void refreshSettings();
      }
    }
  }

  function handleKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (
      event.nativeEvent.isComposing ||
      event.keyCode === 229 ||
      event.key === 'Process' ||
      composingRef.current
    ) {
      return;
    }
    if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault();
      if (!event.repeat && canSubmit) void handleSubmit();
    }
  }

  async function handleCopyResult() {
    if (result?.kind !== 'text' || copyingResult || !native) return;
    setCopyingResult(true);
    try {
      await aiClient.copyResult(result.text);
      if (mountedRef.current) onNotify(t('ai_result_copied'));
    } catch (failure) {
      if (mountedRef.current) onNotify(t(aiErrorMessageKey(failure)));
    } finally {
      if (mountedRef.current) setCopyingResult(false);
    }
  }

  async function handleSaveResult() {
    if (result?.kind !== 'text' || savingResult || savingDisabled || !native) return;
    setSavingResult(true);
    try {
      const saved = await onSaveResult(result.text);
      if (mountedRef.current && saved) onNotify(t('ai_result_saved'));
    } finally {
      if (mountedRef.current) setSavingResult(false);
    }
  }

  const setupStatusKey =
    readiness === 'disabled'
      ? 'ai_disabled_status'
      : readiness === 'missing_key'
        ? 'ai_key_required_status'
        : 'ai_not_configured_status';

  return (
    <section
      ref={panelRef}
      id="ai-assistant-panel"
      className="ai-panel"
      aria-label={t('ai_assistant')}
      data-testid="ai-assistant-panel"
    >
      <div className="ai-panel-header">
        <div className="ai-target-info">
          <Icon name="robot" size={14} className="ai-target-icon" />
          {readiness === 'demo' ? (
            <span className="ai-status-pill ai-status-pill--muted">
              {t('ai_desktop_only_badge')}
            </span>
          ) : readiness === 'loading' ? (
            <span className="ai-target-text">{t('ai_loading_settings')}</span>
          ) : readiness === 'error' ? (
            <>
              <span className="ai-status-pill ai-status-pill--danger">{t(loadError)}</span>
              <button
                type="button"
                className="ai-inline-link"
                onClick={() => void refreshSettings()}
              >
                {t('ai_retry_load')}
              </button>
            </>
          ) : readiness === 'ready' && settings ? (
            <span className="ai-target-text" title={`${settings.model} · ${settings.baseUrl}`}>
              <strong>{settings.model}</strong>
              {endpointHost && <span className="ai-target-host">{endpointHost}</span>}
            </span>
          ) : (
            <>
              <span className="ai-status-pill ai-status-pill--warn">{t(setupStatusKey)}</span>
              {targetSummary && (
                <span className="ai-target-host" title={settings?.baseUrl}>
                  {targetSummary}
                </span>
              )}
              <button
                type="button"
                className="ai-inline-link"
                data-testid="ai-guide-settings"
                onClick={onOpenSettings}
              >
                {t('ai_open_settings')}
              </button>
            </>
          )}
        </div>
        <div className="ai-header-actions">
          {readiness === 'ready' && (
            <button
              type="button"
              className="icon-button ai-header-button"
              aria-label={t('ai_open_settings')}
              title={t('ai_open_settings')}
              onClick={onOpenSettings}
            >
              <Icon name="settings" size={14} />
            </button>
          )}
          <button
            type="button"
            className="icon-button ai-header-button"
            aria-label={t('ai_close')}
            title={`${t('ai_close')} (Esc)`}
            onClick={onClose}
          >
            <Icon name="close" size={14} />
          </button>
        </div>
      </div>

      {readiness === 'demo' && (
        <div className="ai-notice ai-notice--info" role="status">
          <span>{t('ai_desktop_only_hint')}</span>
          <button type="button" className="ai-inline-link" onClick={onOpenSettings}>
            {t('ai_open_settings')}
          </button>
        </div>
      )}

      <div className={`ai-input-box ${generating ? 'is-busy' : ''}`}>
        <label className="sr-only" htmlFor="ai-prompt-input">
          {t('ai_prompt_label')}
        </label>
        <textarea
          ref={inputRef}
          id="ai-prompt-input"
          rows={1}
          autoComplete="off"
          spellCheck={false}
          value={prompt}
          readOnly={generating}
          placeholder={t('ai_prompt_placeholder')}
          aria-label={t('ai_prompt_label')}
          onChange={(event) => {
            if (result?.kind === 'history') clearResult();
            setPrompt(event.target.value);
            if (error) {
              setError('');
              setErrorCode(null);
            }
          }}
          onCompositionStart={() => {
            composingRef.current = true;
          }}
          onCompositionEnd={() => {
            composingRef.current = false;
          }}
          onKeyDown={handleKeyDown}
        />
        {generating ? (
          <button
            type="button"
            className="ai-action-btn ai-action-btn--cancel"
            aria-label={t('ai_cancel')}
            title={t('ai_cancel')}
            data-testid="ai-cancel"
            onClick={handleCancel}
          >
            <Icon name="stop" size={13} />
            <span>{t('ai_cancel')}</span>
          </button>
        ) : (
          <button
            type="button"
            className="ai-action-btn ai-action-btn--send"
            aria-label={t('ai_send')}
            title={t('ai_send')}
            data-testid="ai-send"
            disabled={!canSubmit}
            onClick={() => void handleSubmit()}
          >
            <Icon name="send" size={14} />
          </button>
        )}
      </div>

      <div className="ai-toolbar">
        {attachedClip ? (
          <div className="ai-quick-chips" role="group" aria-label={t('ai_assistant')}>
            {QUICK_PROMPTS.map((item) => (
              <button
                key={item.id}
                type="button"
                className="ai-chip"
                disabled={generating}
                onClick={() => applyQuickPrompt(item.promptKey)}
              >
                {t(item.labelKey)}
              </button>
            ))}
          </div>
        ) : (
          <span className="ai-field-hint">{t('ai_prompt_scope')}</span>
        )}
        {!attachedClip ? (
          <button
            type="button"
            className="ai-chip ai-chip--attach"
            data-testid="ai-attach-selected"
            disabled={generating || !attachableClip}
            title={
              attachableClip
                ? clipExcerpt(attachableClip.content || attachableClip.title, 90)
                : t('ai_attach_selected_hint')
            }
            onClick={attachCurrentClip}
          >
            <Icon name="paperclip" size={12} />
            <span>{t('ai_attach_selected')}</span>
          </button>
        ) : attachableDiffers ? (
          <button
            type="button"
            className="ai-chip ai-chip--attach"
            data-testid="ai-replace-attached"
            disabled={generating}
            title={clipExcerpt(attachableClip.content || attachableClip.title, 90)}
            onClick={attachCurrentClip}
          >
            <Icon name="paperclip" size={12} />
            <span>{t('ai_replace_attached')}</span>
          </button>
        ) : null}
      </div>

      {attachedClip && (
        <div className="ai-attached-clip" data-testid="ai-attached-clip">
          <Icon name="paperclip" size={12} />
          <span className="ai-attached-tag">{t('ai_attached_label')}</span>
          <span className="ai-attached-excerpt" title={attachedClip.excerpt}>
            {attachedClip.excerpt}
          </span>
          <button
            type="button"
            className="ai-attached-remove"
            aria-label={t('ai_remove_attached')}
            title={t('ai_remove_attached')}
            data-testid="ai-remove-attached"
            disabled={generating}
            onClick={removeAttachedClip}
          >
            <Icon name="close" size={12} />
          </button>
        </div>
      )}

      {generating && (
        <div className="ai-status-line" role="status">
          <span className="ai-spinner" aria-hidden="true" />
          <span>{t('ai_generating')}</span>
        </div>
      )}

      {error && (
        <div
          className={`ai-feedback ${errorCode === 'cancelled' ? 'ai-feedback--muted' : 'ai-feedback--error'}`}
          role={errorCode === 'cancelled' ? 'status' : 'alert'}
          data-testid="ai-error"
        >
          <span>{t(error)}</span>
        </div>
      )}

      {result?.kind === 'history' && <AiHistoryResult result={result} dismiss={clearResult} />}
      {result?.kind === 'text' && (
        <div className="ai-result" data-testid="ai-result">
          <div className="ai-result-header">
            <span className="ai-result-meta">
              <strong>{t('ai_result_title')}</strong>
              <span className="ai-result-scope">
                {result.attachedClip
                  ? `${t('ai_result_from_attached')}: ${clipExcerpt(result.attachedClip.excerpt, 36)}`
                  : t('ai_result_prompt_only')}
              </span>
            </span>
            <button
              type="button"
              className="icon-button ai-header-button"
              aria-label={t('ai_result_dismiss')}
              title={t('ai_result_dismiss')}
              onClick={clearResult}
            >
              <Icon name="close" size={13} />
            </button>
          </div>
          <div className="ai-result-body">
            <pre className="ai-result-text">{result.text}</pre>
          </div>
          <div className="ai-result-actions">
            <button
              type="button"
              className="secondary-button ai-result-btn"
              disabled={!native || copyingResult}
              data-testid="ai-copy-result"
              onClick={() => void handleCopyResult()}
            >
              <Icon name="copy" size={13} />
              <span>{t('ai_result_copy')}</span>
            </button>
            <button
              type="button"
              className="primary-button ai-result-btn"
              disabled={!native || savingResult || savingDisabled}
              data-testid="ai-save-result"
              onClick={() => void handleSaveResult()}
            >
              <Icon name="plus" size={13} />
              <span>{savingResult ? t('ai_result_saving') : t('ai_result_save_new')}</span>
            </button>
          </div>
        </div>
      )}
    </section>
  );
}
