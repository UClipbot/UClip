import { useCallback, useEffect, useRef, useState, type FormEvent } from 'react';
import { t } from '../i18n';
import {
  AI_API_PROVIDERS,
  AI_CLI_PROVIDERS,
  AI_DEFAULT_PROVIDER,
  AI_DEFAULT_TEST_TIMEOUT_SECONDS,
  AI_MAX_TEST_TIMEOUT_SECONDS,
  AI_MIN_TEST_TIMEOUT_SECONDS,
  aiClient,
  aiErrorMessageKey,
  aiProviderLabelKey,
  aiSettingsValidationMessageKey,
  buildAiSettingsRequest,
  canReuseSavedKey,
  draftFromAiSettingsSnapshot,
  getAiConnectionMode,
  getDefaultBaseUrl,
  isCliProvider,
  normalizeEndpoint,
  switchAiConnectionModeDraft,
  switchAiProviderDraft,
  type AiCliProvider,
  type AiConnectionMode,
  type AiProvider,
  type AiSettingsDraft,
  type AiSettingsSnapshot,
} from '../platform/ai';
import { Icon } from './Icon';
import { AiModelControls } from './AiModelControls';

const timeoutLabels = {
  min: AI_MIN_TEST_TIMEOUT_SECONDS,
  max: AI_MAX_TEST_TIMEOUT_SECONDS,
  default: AI_DEFAULT_TEST_TIMEOUT_SECONDS,
};

const DEMO_SNAPSHOT: AiSettingsSnapshot = {
  enabled: false,
  allowScripts: false,
  provider: AI_DEFAULT_PROVIDER,
  baseUrl: '',
  cliPath: '',
  testTimeoutSeconds: AI_DEFAULT_TEST_TIMEOUT_SECONDS,
  model: '',
  hasKey: false,
  revision: 'demo',
};

const CLI_PATH_PLACEHOLDER_KEYS: Readonly<Record<AiCliProvider, string>> = {
  codex: 'ai_cli_path_placeholder_codex',
  'claude-code': 'ai_cli_path_placeholder_claude_code',
  antigravity: 'ai_cli_path_placeholder_antigravity',
  workbuddy: 'ai_cli_path_placeholder_workbuddy',
};

const CLI_GUIDE_KEYS: Readonly<Record<AiCliProvider, string>> = {
  codex: 'ai_cli_guide_codex',
  'claude-code': 'ai_cli_guide_claude_code',
  antigravity: 'ai_cli_guide_antigravity',
  workbuddy: 'ai_cli_guide_workbuddy',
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
  const [draft, setDraft] = useState<AiSettingsDraft>(() =>
    draftFromAiSettingsSnapshot(DEMO_SNAPSHOT),
  );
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
    setDraft(draftFromAiSettingsSnapshot(next));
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
  const { enabled, allowScripts, provider, baseUrl, cliPath, testTimeoutSeconds, apiKey } = draft;
  const connectionMode = getAiConnectionMode(provider);
  const cliProvider = isCliProvider(provider) ? provider : null;
  const reusesSavedKey = canReuseSavedKey(snapshot, provider, baseUrl);
  const endpointChangedWithSavedKey =
    provider === 'openai' &&
    !!snapshot?.hasKey &&
    snapshot.provider === 'openai' &&
    !reusesSavedKey;
  const defaultUrl = getDefaultBaseUrl(provider);
  const isDefaultUrl = !cliProvider && normalizeEndpoint(baseUrl) === normalizeEndpoint(defaultUrl);

  function clearFeedback() {
    actionGenRef.current++;
    setStatusMessage('');
    setErrorMessage('');
  }

  function handleConnectionModeChange(nextMode: AiConnectionMode) {
    if (nextMode === connectionMode) return;
    clearFeedback();
    setDraft((current) => switchAiConnectionModeDraft(current, nextMode, snapshot));
  }

  function handleProviderChange(next: AiProvider) {
    if (next === provider) return;
    clearFeedback();
    setDraft((current) => switchAiProviderDraft(current, next, snapshot));
  }

  async function handleTest() {
    if (!native || !snapshot || busyRef.current || loading) return;
    const built = buildAiSettingsRequest(draft, snapshot, 'test');
    if (!built.ok) {
      setStatusMessage('');
      setErrorMessage(aiSettingsValidationMessageKey(built.code));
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
      setErrorMessage(failure === 'timeout' ? 'ai_test_timed_out' : aiErrorMessageKey(failure));
    } finally {
      busyRef.current = false;
      if (mountedRef.current) setTesting(false);
    }
  }

  async function handleSave(event: FormEvent) {
    event.preventDefault();
    if (!native || !snapshot || busyRef.current || loading) return;
    const built = buildAiSettingsRequest(draft, snapshot, 'save');
    if (!built.ok) {
      setStatusMessage('');
      setErrorMessage(aiSettingsValidationMessageKey(built.code));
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

      <form noValidate onSubmit={(event) => void handleSave(event)}>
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
                setDraft((current) => ({ ...current, enabled: event.target.checked }));
              }}
            />
          </label>
          <label className="setting-row" htmlFor="ai-scripts-toggle">
            <span>{t('ai_allow_scripts')}</span>
            <input
              id="ai-scripts-toggle"
              type="checkbox"
              data-testid="ai-scripts-toggle"
              aria-describedby="ai-scripts-hint"
              checked={enabled && allowScripts}
              disabled={!enabled || !native || !snapshot || busy || loading}
              onChange={(event) => {
                clearFeedback();
                setDraft((current) => ({ ...current, allowScripts: event.target.checked }));
              }}
            />
          </label>
        </div>
        <p id="ai-scripts-hint" className="settings-feedback">
          {t('ai_allow_scripts_hint')}
        </p>

        <div className="settings-card settings-card--padded">
          <div className="policy-field ai-mode-field">
            <span>{t('ai_connection_mode')}</span>
            <div className="ai-mode-group" role="radiogroup" aria-label={t('ai_connection_mode')}>
              {(['cli', 'api'] as const).map((mode) => (
                <button
                  key={mode}
                  type="button"
                  role="radio"
                  aria-checked={connectionMode === mode}
                  className={`ai-preset-btn ${connectionMode === mode ? 'active' : ''}`}
                  data-testid={`ai-mode-${mode}`}
                  disabled={busy || loading}
                  onClick={() => handleConnectionModeChange(mode)}
                >
                  {t(`ai_mode_${mode}`)}
                </button>
              ))}
            </div>
          </div>

          <div className="policy-field ai-provider-field">
            <span>{t(cliProvider ? 'ai_cli_tool' : 'ai_provider')}</span>
            <div
              className={`ai-preset-group ${cliProvider ? 'ai-preset-group--cli' : 'ai-preset-group--api'}`}
              role="radiogroup"
              aria-label={t(cliProvider ? 'ai_cli_tool' : 'ai_provider')}
            >
              {(cliProvider ? AI_CLI_PROVIDERS : AI_API_PROVIDERS).map((value) => (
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
                  {t(aiProviderLabelKey(value))}
                </button>
              ))}
            </div>
          </div>

          {cliProvider ? (
            <>
              <div className="ai-cli-guide" role="note">
                <Icon name="info" size={14} />
                <span>{t(CLI_GUIDE_KEYS[cliProvider])}</span>
              </div>

              <label className="policy-field" htmlFor="ai-cli-path">
                <span>{t('ai_cli_path')}</span>
                <input
                  id="ai-cli-path"
                  data-testid="ai-cli-path"
                  type="text"
                  dir="ltr"
                  className="ai-mono-input"
                  value={cliPath}
                  placeholder={t(CLI_PATH_PLACEHOLDER_KEYS[cliProvider])}
                  disabled={busy || loading}
                  autoComplete="off"
                  spellCheck={false}
                  onChange={(event) => {
                    clearFeedback();
                    setDraft((current) => ({ ...current, cliPath: event.target.value }));
                  }}
                />
              </label>
            </>
          ) : (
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
                      setDraft((current) => ({
                        ...current,
                        apiKey: '',
                        baseUrl: defaultUrl,
                      }));
                    }}
                  >
                    {t('ai_reset_default_url')}
                  </button>
                )}
              </span>
              <input
                id="ai-base-url"
                type="text"
                dir="ltr"
                className="ai-mono-input"
                value={baseUrl}
                placeholder={defaultUrl}
                disabled={busy || loading}
                autoComplete="off"
                spellCheck={false}
                onChange={(event) => {
                  clearFeedback();
                  setDraft((current) => ({
                    ...current,
                    apiKey: '',
                    baseUrl: event.target.value,
                  }));
                }}
              />
            </label>
          )}

          <AiModelControls
            key={provider}
            provider={provider}
            value={draft}
            savedModel={provider === snapshot?.provider ? snapshot.model : undefined}
            disabled={busy || loading}
            onChange={(options) => {
              clearFeedback();
              setDraft((current) => ({ ...current, ...options }));
            }}
          />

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
                  setDraft((current) => ({ ...current, apiKey: event.target.value }));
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

          <label className="policy-field" htmlFor="ai-test-timeout">
            <span>{t('ai_test_timeout')}</span>
            <input
              id="ai-test-timeout"
              data-testid="ai-test-timeout"
              type="number"
              inputMode="numeric"
              min={AI_MIN_TEST_TIMEOUT_SECONDS}
              max={AI_MAX_TEST_TIMEOUT_SECONDS}
              step={1}
              dir="ltr"
              className="ai-mono-input"
              aria-describedby="ai-test-timeout-hint"
              aria-invalid={errorMessage === 'ai_test_timeout_invalid' || undefined}
              value={testTimeoutSeconds}
              placeholder={String(AI_DEFAULT_TEST_TIMEOUT_SECONDS)}
              disabled={busy || loading}
              onChange={(event) => {
                clearFeedback();
                setDraft((current) => ({ ...current, testTimeoutSeconds: event.target.value }));
              }}
            />
            <span id="ai-test-timeout-hint" className="ai-field-hint">
              {t('ai_test_timeout_hint', timeoutLabels)}
            </span>
          </label>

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
          {errorMessage && (
            <p className="ai-settings-message ai-settings-message--error" role="alert">
              {t(errorMessage, timeoutLabels)}
            </p>
          )}
          {statusMessage && (
            <p className="ai-settings-message ai-settings-message--ok" role="status">
              {t(statusMessage)}
            </p>
          )}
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
