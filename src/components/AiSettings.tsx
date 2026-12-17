import { useCallback, useEffect, useRef, useState, type FormEvent } from 'react';
import { t } from '../i18n';
import {
  AI_DEFAULT_BASE_URLS,
  aiClient,
  aiErrorMessageKey,
  buildAiSettingsRequest,
  canReuseSavedKey,
  normalizeEndpoint,
  type AiProvider,
  type AiSettingsSnapshot,
} from '../platform/ai';
import { Icon } from './Icon';

const DEMO_SNAPSHOT: AiSettingsSnapshot = {
  enabled: false,
  provider: 'openai',
  baseUrl: AI_DEFAULT_BASE_URLS.openai,
  model: '',
  hasKey: false,
  revision: 'demo',
};

export interface AiSettingsProps {
  active: boolean;
  native: boolean;
}

export default function AiSettings({ active, native }: AiSettingsProps) {
  const [snapshot, setSnapshot] = useState<AiSettingsSnapshot | null>(() =>
    native ? null : DEMO_SNAPSHOT,
  );
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState('');
  const [enabled, setEnabled] = useState(false);
  const [provider, setProvider] = useState<AiProvider>('openai');
  const [baseUrl, setBaseUrl] = useState<string>(AI_DEFAULT_BASE_URLS.openai);
  const [model, setModel] = useState('');
  const [apiKey, setApiKey] = useState('');
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [statusMessage, setStatusMessage] = useState('');
  const [errorMessage, setErrorMessage] = useState('');

  const mountedRef = useRef(true);
  const loadedRef = useRef(!native);
  const loadGenRef = useRef(0);
  const actionGenRef = useRef(0);
  const busyRef = useRef(false);

  const applySnapshot = useCallback((next: AiSettingsSnapshot) => {
    setSnapshot(next);
    setEnabled(next.enabled);
    setProvider(next.provider);
    setBaseUrl(next.baseUrl || AI_DEFAULT_BASE_URLS[next.provider]);
    setModel(next.model);
    setApiKey('');
  }, []);

  const loadSettings = useCallback(async () => {
    if (!native) return;
    const generation = ++loadGenRef.current;
    setLoading(true);
    setLoadError('');
    try {
      const next = await aiClient.getSettings();
      if (!mountedRef.current || generation !== loadGenRef.current) return;
      loadedRef.current = true;
      applySnapshot(next);
    } catch (failure) {
      if (!mountedRef.current || generation !== loadGenRef.current) return;
      setLoadError(aiErrorMessageKey(failure));
    } finally {
      if (mountedRef.current && generation === loadGenRef.current) {
        setLoading(false);
      }
    }
  }, [native, applySnapshot]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      loadGenRef.current++;
      actionGenRef.current++;
    };
  }, []);

  useEffect(() => {
    if (!native || !active) return;
    if (!loadedRef.current) {
      void loadSettings();
    }
  }, [native, active, loadSettings]);

  if (!active) return null;

  const busy = saving || testing;
  const reusesSavedKey = canReuseSavedKey(snapshot, provider, baseUrl);
  const endpointChangedWithSavedKey =
    provider === 'openai' &&
    !!snapshot?.hasKey &&
    snapshot.provider === 'openai' &&
    !reusesSavedKey;
  const defaultUrl = AI_DEFAULT_BASE_URLS[provider];
  const isDefaultUrl = normalizeEndpoint(baseUrl) === normalizeEndpoint(defaultUrl);

  function clearFeedback() {
    actionGenRef.current++;
    setStatusMessage('');
    setErrorMessage('');
  }

  function handleProviderChange(next: AiProvider) {
    if (next === provider) return;
    clearFeedback();
    setProvider(next);
    setBaseUrl(
      snapshot?.provider === next
        ? snapshot.baseUrl || AI_DEFAULT_BASE_URLS[next]
        : AI_DEFAULT_BASE_URLS[next],
    );
    setModel(snapshot?.provider === next ? snapshot.model : '');
    setApiKey('');
  }

  async function handleTest() {
    if (!native || !snapshot || busyRef.current || loading) return;
    const built = buildAiSettingsRequest(
      { enabled, provider, baseUrl, model, apiKey },
      snapshot,
      'test',
    );
    if (!built.ok) {
      setStatusMessage('');
      setErrorMessage(aiErrorMessageKey(built.code));
      return;
    }

    const generation = ++actionGenRef.current;
    busyRef.current = true;
    setTesting(true);
    setStatusMessage('');
    setErrorMessage('');
    try {
      await aiClient.testConnection(built.request);
      if (!mountedRef.current || generation !== actionGenRef.current) return;
      setStatusMessage('ai_test_succeeded');
    } catch (failure) {
      if (!mountedRef.current || generation !== actionGenRef.current) return;
      setErrorMessage(aiErrorMessageKey(failure));
    } finally {
      busyRef.current = false;
      if (mountedRef.current) setTesting(false);
    }
  }

  async function handleSave(event: FormEvent) {
    event.preventDefault();
    if (!native || !snapshot || busyRef.current || loading) return;
    const built = buildAiSettingsRequest(
      { enabled, provider, baseUrl, model, apiKey },
      snapshot,
      'save',
    );
    if (!built.ok) {
      setStatusMessage('');
      setErrorMessage(aiErrorMessageKey(built.code));
      return;
    }

    const generation = ++actionGenRef.current;
    busyRef.current = true;
    setSaving(true);
    setStatusMessage('');
    setErrorMessage('');
    try {
      const saved = await aiClient.saveSettings(built.request);
      if (!mountedRef.current || generation !== actionGenRef.current) return;
      loadedRef.current = true;
      applySnapshot(saved);
      setStatusMessage('ai_settings_saved');
    } catch (failure) {
      if (!mountedRef.current || generation !== actionGenRef.current) return;
      setErrorMessage(aiErrorMessageKey(failure));
    } finally {
      busyRef.current = false;
      if (mountedRef.current) setSaving(false);
    }
  }

  return (
    <section className="settings-section ai-settings" data-testid="ai-settings-page">
      <h3>{t('ai_settings_title')}</h3>

      {!native && (
        <div className="ai-settings-banner" role="status">
          <Icon name="info" size={15} />
          <span>{t('ai_desktop_only_hint')}</span>
        </div>
      )}

      {native && loading && !snapshot && (
        <p className="settings-feedback" role="status">
          {t('ai_loading_settings')}
        </p>
      )}

      {native && loadError && (
        <div className="ai-settings-banner ai-settings-banner--error" role="alert">
          <Icon name="info" size={15} />
          <span>{t(loadError)}</span>
          <button
            type="button"
            className="text-button"
            disabled={loading}
            onClick={() => void loadSettings()}
          >
            {t('ai_retry_load')}
          </button>
        </div>
      )}

      <form onSubmit={(event) => void handleSave(event)}>
        <div className="settings-card">
          <label className="setting-row">
            <span>{t('ai_enable_assistant')}</span>
            <input
              type="checkbox"
              data-testid="ai-enable-toggle"
              checked={enabled}
              disabled={!native || !snapshot || busy || loading}
              onChange={(event) => {
                clearFeedback();
                setEnabled(event.target.checked);
              }}
            />
          </label>
        </div>

        <div className="settings-card settings-card--padded">
          <div className="policy-field ai-provider-field">
            <span>{t('ai_provider')}</span>
            <div className="ai-preset-group" role="radiogroup" aria-label={t('ai_provider')}>
              {(
                [
                  ['openai', t('ai_provider_openai')],
                  ['ollama', t('ai_provider_ollama')],
                ] as const
              ).map(([value, label]) => (
                <button
                  key={value}
                  type="button"
                  role="radio"
                  aria-checked={provider === value}
                  className={`ai-preset-btn ${provider === value ? 'active' : ''}`}
                  data-testid={`ai-provider-${value}`}
                  disabled={busy || loading}
                  onClick={() => handleProviderChange(value)}
                >
                  {label}
                </button>
              ))}
            </div>
          </div>

          <label className="policy-field" htmlFor="ai-base-url">
            <span className="ai-field-label-row">
              <span>{t('ai_base_url')}</span>
              {!isDefaultUrl && (
                <button
                  type="button"
                  className="ai-inline-link"
                  disabled={busy || loading}
                  onClick={() => {
                    clearFeedback();
                    setApiKey('');
                    setBaseUrl(defaultUrl);
                  }}
                >
                  {t('ai_reset_default_url')}
                </button>
              )}
            </span>
            <input
              id="ai-base-url"
              type="text"
              className="ai-mono-input"
              value={baseUrl}
              placeholder={defaultUrl}
              disabled={busy || loading}
              autoComplete="off"
              spellCheck={false}
              onChange={(event) => {
                clearFeedback();
                setApiKey('');
                setBaseUrl(event.target.value);
              }}
            />
          </label>

          <label className="policy-field" htmlFor="ai-model">
            <span>{t('ai_model')}</span>
            <input
              id="ai-model"
              type="text"
              className="ai-mono-input"
              value={model}
              placeholder={t(
                provider === 'openai'
                  ? 'ai_model_placeholder_openai'
                  : 'ai_model_placeholder_ollama',
              )}
              disabled={busy || loading}
              autoComplete="off"
              spellCheck={false}
              onChange={(event) => {
                clearFeedback();
                setModel(event.target.value);
              }}
            />
          </label>

          {provider === 'openai' && (
            <label className="policy-field" htmlFor="ai-api-key">
              <span className="ai-field-label-row">
                <span>{t('ai_api_key')}</span>
                {reusesSavedKey && (
                  <span className="ai-key-badge">{t('ai_api_key_saved_badge')}</span>
                )}
              </span>
              <input
                id="ai-api-key"
                type="password"
                className="ai-mono-input"
                value={apiKey}
                placeholder={t(
                  reusesSavedKey ? 'ai_api_key_saved_placeholder' : 'ai_api_key_enter_placeholder',
                )}
                disabled={!native || busy || loading}
                autoComplete="new-password"
                spellCheck={false}
                onChange={(event) => {
                  clearFeedback();
                  setApiKey(event.target.value);
                }}
              />
              {endpointChangedWithSavedKey && !apiKey.trim() && (
                <span className="ai-field-warning" role="status">
                  {t('ai_api_key_endpoint_changed')}
                </span>
              )}
              <span className="ai-field-hint">{t('ai_api_key_session_hint')}</span>
            </label>
          )}

          {errorMessage && (
            <p className="ai-settings-message ai-settings-message--error" role="alert">
              {t(errorMessage)}
            </p>
          )}
          {statusMessage && (
            <p className="ai-settings-message ai-settings-message--ok" role="status">
              {t(statusMessage)}
            </p>
          )}

          <div className="settings-card-actions">
            <button
              type="button"
              className="secondary-button"
              data-testid="ai-test-connection"
              disabled={!native || !snapshot || busy || loading}
              onClick={() => void handleTest()}
            >
              {testing ? t('ai_testing_connection') : t('ai_test_connection')}
            </button>
            <button
              type="submit"
              className="primary-button"
              data-testid="ai-save-settings"
              disabled={!native || !snapshot || busy || loading}
            >
              {saving ? t('saving') : t('ai_save_settings')}
            </button>
          </div>
        </div>
      </form>

      <div className="ai-scope-card">
        <div className="ai-scope-title">
          <Icon name="shield" size={14} />
          <span>{t('ai_data_scope_title')}</span>
        </div>
        <p>{t('ai_data_scope_body')}</p>
      </div>
    </section>
  );
}
