import { useCallback, useEffect, useRef, useState } from 'react';
import type { KeyBindings } from '../generated/contracts';
import { getLocale, t } from '../i18n';
import {
  formatGlobalShortcut,
  onGlobalShortcutCapture,
  recordGlobalShortcut,
  setGlobalShortcutRecording,
} from '../platform/globalShortcut';
import { formatKey } from '../platform/keyboard';
import {
  PLUGIN_RECORDING_TOKEN_START,
  findScreenShortcutConflict,
  isDirectCopyPlugin,
  localizedPluginLabel,
  pluginActionDescriptionKey,
  pluginActionLabel,
  pluginClient,
  pluginErrorMessageKey,
  pluginPermissionKey,
  recordPluginItemShortcut,
  sanitizePluginLabel,
  shortDigest,
  supportsScreenShortcut,
  validatePluginItemShortcut,
  type PluginChangeOperation,
  type PluginInfo,
} from '../platform/plugins';
import { Icon } from './Icon';

let nextPluginRecordingToken = PLUGIN_RECORDING_TOKEN_START;

type CardFeedback = {
  kind: 'ok' | 'error';
  message: string;
};

type RecordingState = { kind: 'item' | 'screen'; pluginId: string; token: number };

export interface PluginSettingsProps {
  active: boolean;
  os: string;
  primary: string;
  windowKeys: KeyBindings;
  mainShortcut?: string | null;
  quickPasteShortcut?: string | null;
}

export default function PluginSettings({
  active,
  os,
  primary,
  windowKeys,
  mainShortcut,
  quickPasteShortcut,
}: PluginSettingsProps) {
  const locale = getLocale();
  const [plugins, setPlugins] = useState<PluginInfo[]>([]);
  const [loading, setLoading] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [marketTag, setMarketTag] = useState('');
  const [marketError, setMarketError] = useState('');
  const refreshingRef = useRef(false);
  const [downloading, setDownloading] = useState<string | null>(null);
  const [loadError, setLoadError] = useState('');
  const [busyId, setBusyId] = useState<string | null>(null);
  const [inspecting, setInspecting] = useState(false);
  const [inspected, setInspected] = useState<PluginInfo | null>(null);
  const [globalFeedback, setGlobalFeedback] = useState<CardFeedback | null>(null);
  const [cardFeedback, setCardFeedback] = useState<Record<string, CardFeedback>>({});
  const [recording, setRecording] = useState<RecordingState | null>(null);
  const [globalListenerReady, setGlobalListenerReady] = useState(false);

  const mountedRef = useRef(true);
  const loadedRef = useRef(false);
  const loadGenRef = useRef(0);
  const recordingRef = useRef<RecordingState | null>(null);
  const pluginsRef = useRef<PluginInfo[]>([]);
  pluginsRef.current = plugins;
  const latestOptionsRef = useRef({ os, windowKeys, mainShortcut, quickPasteShortcut });
  latestOptionsRef.current = { os, windowKeys, mainShortcut, quickPasteShortcut };

  const setPluginMessage = useCallback(
    (pluginId: string, kind: 'ok' | 'error', message: string) => {
      setCardFeedback((current) => ({ ...current, [pluginId]: { kind, message } }));
    },
    [],
  );

  const clearPluginMessage = useCallback((pluginId: string) => {
    setCardFeedback((current) => {
      if (!(pluginId in current)) return current;
      const next = { ...current };
      delete next[pluginId];
      return next;
    });
  }, []);

  const stopRecording = useCallback(async () => {
    const current = recordingRef.current;
    if (!current) return;
    recordingRef.current = null;
    if (mountedRef.current) setRecording(null);
    await setGlobalShortcutRecording(current.token, false).catch(() => {});
  }, []);

  const loadPlugins = useCallback(async () => {
    const generation = ++loadGenRef.current;
    setLoading(true);
    setLoadError('');
    try {
      const next = await pluginClient.list();
      if (!mountedRef.current || generation !== loadGenRef.current) return;
      loadedRef.current = true;
      setPlugins(next);
    } catch (failure) {
      if (!mountedRef.current || generation !== loadGenRef.current) return;
      setLoadError(pluginErrorMessageKey(failure));
    } finally {
      if (mountedRef.current && generation === loadGenRef.current) {
        setLoading(false);
      }
    }
  }, []);

  const refreshMarket = useCallback(async () => {
    if (refreshingRef.current) return;
    refreshingRef.current = true;
    setRefreshing(true);
    setMarketError('');
    try {
      const tag = await pluginClient.refreshMarket();
      if (!mountedRef.current) return;
      setMarketTag(tag);
      await loadPlugins();
    } catch (error) {
      if (mountedRef.current) setMarketError(pluginErrorMessageKey(error));
    } finally {
      refreshingRef.current = false;
      if (mountedRef.current) setRefreshing(false);
    }
  }, [loadPlugins]);

  const persistShortcuts = useCallback(
    async (
      plugin: PluginInfo,
      next: { itemShortcut: PluginInfo['itemShortcut']; screenShortcut: string | null },
      cleared: boolean,
    ) => {
      const id = plugin.manifest.id;
      setBusyId(id);
      setGlobalFeedback(null);
      clearPluginMessage(id);
      try {
        const updated = await pluginClient.saveShortcuts({
          id,
          digest: plugin.digest,
          itemShortcut: next.itemShortcut,
          screenShortcut: next.screenShortcut,
        });
        if (!mountedRef.current) return;
        setPlugins(updated);
        const current = updated.find((item) => item.manifest.id === id);
        if (current?.enabled && current.screenShortcut && !current.screenAvailable) {
          setPluginMessage(id, 'error', 'plugin_screen_shortcut_unavailable');
        } else {
          setPluginMessage(
            id,
            'ok',
            cleared ? 'plugin_shortcuts_cleared' : 'plugin_shortcuts_saved',
          );
        }
      } catch (failure) {
        if (!mountedRef.current) return;
        setPluginMessage(id, 'error', pluginErrorMessageKey(failure));
      } finally {
        if (mountedRef.current) setBusyId(null);
      }
    },
    [clearPluginMessage, setPluginMessage],
  );

  const commitScreenShortcut = useCallback(
    async (pluginId: string, binding: string) => {
      await stopRecording();
      if (!mountedRef.current) return;
      const plugin = pluginsRef.current.find((item) => item.manifest.id === pluginId);
      if (!plugin || !plugin.installed) return;
      const {
        os: currentOs,
        mainShortcut: main,
        quickPasteShortcut: quick,
      } = latestOptionsRef.current;
      if (
        findScreenShortcutConflict(binding, currentOs, {
          currentPluginId: pluginId,
          plugins: pluginsRef.current,
          mainShortcut: main,
          quickPasteShortcut: quick,
        })
      ) {
        setPluginMessage(pluginId, 'error', 'plugin_error_conflict');
        return;
      }
      await persistShortcuts(
        plugin,
        { itemShortcut: plugin.itemShortcut, screenShortcut: binding },
        false,
      );
    },
    [persistShortcuts, setPluginMessage, stopRecording],
  );

  useEffect(() => {
    mountedRef.current = true;
    let disposed = false;
    let unlistenChanged: (() => void) | undefined;
    let unlistenCapture: (() => void) | undefined;

    void pluginClient
      .onChanged(() => {
        if (!disposed && loadedRef.current) {
          void loadPlugins();
        }
      })
      .then((stop) => {
        if (!disposed) unlistenChanged = stop;
        else stop();
      })
      .catch(() => {});

    void onGlobalShortcutCapture((token, binding) => {
      const current = recordingRef.current;
      if (disposed || current?.token !== token) return;
      if (binding === null) {
        void stopRecording();
      } else if (current.kind === 'item') {
        // An existing global binding was consumed by the OS before keydown.
        void stopRecording();
        setPluginMessage(current.pluginId, 'error', 'plugin_error_conflict');
      } else {
        void commitScreenShortcut(current.pluginId, binding);
      }
    })
      .then((stop) => {
        if (!disposed) {
          unlistenCapture = stop;
          setGlobalListenerReady(true);
        } else {
          stop();
        }
      })
      .catch(() => {});

    return () => {
      disposed = true;
      mountedRef.current = false;
      loadGenRef.current++;
      unlistenChanged?.();
      unlistenCapture?.();
      const current = recordingRef.current;
      recordingRef.current = null;
      if (current) {
        void setGlobalShortcutRecording(current.token, false).catch(() => {});
      }
    };
  }, [commitScreenShortcut, loadPlugins, setPluginMessage, stopRecording]);

  useEffect(() => {
    if (!active) {
      if (recordingRef.current) void stopRecording();
      return;
    }
    if (!loadedRef.current) {
      void loadPlugins();
    }
    void refreshMarket();
  }, [active, loadPlugins, refreshMarket, stopRecording]);

  if (!active) return null;

  const busy = !!busyId || inspecting || loading;

  async function runChange(
    plugin: PluginInfo,
    operation: PluginChangeOperation | 'download',
    feedbackKey: string,
  ) {
    if (busy) return;
    await stopRecording();
    const id = plugin.manifest.id;
    setBusyId(id);
    setGlobalFeedback(null);
    clearPluginMessage(id);
    try {
      if (operation === 'download') setDownloading(id);
      const updated =
        operation === 'download'
          ? await pluginClient.installMarket(plugin)
          : await pluginClient.change({ id, digest: plugin.digest, operation });
      if (!mountedRef.current) return;
      setPlugins(updated);
      if (operation === 'import') {
        setInspected(null);
        setGlobalFeedback({ kind: 'ok', message: feedbackKey });
      } else {
        setPluginMessage(id, 'ok', feedbackKey);
      }
    } catch (failure) {
      if (!mountedRef.current) return;
      const errorKey = pluginErrorMessageKey(failure);
      if (operation === 'import') {
        setGlobalFeedback({ kind: 'error', message: errorKey });
      } else {
        setPluginMessage(id, 'error', errorKey);
      }
    } finally {
      if (mountedRef.current) {
        setBusyId(null);
        setDownloading(null);
      }
    }
  }

  async function handleInspectLocal() {
    if (busy) return;
    await stopRecording();
    setInspected(null);
    setInspecting(true);
    setGlobalFeedback(null);
    try {
      const preview = await pluginClient.inspect();
      if (!mountedRef.current) return;
      setInspected(preview);
    } catch (failure) {
      if (!mountedRef.current) return;
      setGlobalFeedback({ kind: 'error', message: pluginErrorMessageKey(failure) });
    } finally {
      if (mountedRef.current) setInspecting(false);
    }
  }

  async function toggleRecording(kind: RecordingState['kind'], pluginId: string) {
    if (recordingRef.current?.kind === kind && recordingRef.current.pluginId === pluginId) {
      await stopRecording();
      return;
    }
    await stopRecording();
    clearPluginMessage(pluginId);
    const token = nextPluginRecordingToken++;
    const next: RecordingState = { kind, pluginId, token };
    recordingRef.current = next;
    setRecording(next);
    try {
      await setGlobalShortcutRecording(token, true);
    } catch (failure) {
      if (recordingRef.current?.token === token) {
        await stopRecording();
        if (mountedRef.current) {
          setPluginMessage(pluginId, 'error', pluginErrorMessageKey(failure));
        }
      }
    }
  }

  function permissionLabel(manifest: PluginInfo['manifest']) {
    return t(pluginPermissionKey(manifest));
  }

  return (
    <section className="settings-section plugin-settings" data-testid="plugin-settings-page">
      <div className="plugin-settings-header">
        <h3>{t('plugin_market')}</h3>
        <button
          type="button"
          className="secondary-button"
          data-testid="plugin-market-refresh"
          disabled={busy || refreshing || marketError === 'plugin_error_marketDisabled'}
          onClick={() => void refreshMarket()}
        >
          {t(refreshing ? 'plugin_market_checking' : 'plugin_market_refresh')}
        </button>
        <button
          type="button"
          className="secondary-button"
          data-testid="plugin-import-btn"
          disabled={busy}
          onClick={() => void handleInspectLocal()}
        >
          <Icon name="upload" size={14} />
          <span>{t('plugin_import_local')}</span>
        </button>
      </div>

      <div className="ai-settings-banner plugin-notice-banner" role="note">
        <Icon name="shield" size={15} />
        <span>{t('plugin_offline_notice')}</span>
      </div>

      {(marketError || marketTag) && (
        <p className="settings-feedback" data-testid="plugin-market-status" role="status">
          {marketError ? t(marketError) : t('plugin_market_verified', { 0: marketTag })}
        </p>
      )}

      {globalFeedback && (
        <p
          className={`ai-settings-message ${
            globalFeedback.kind === 'error'
              ? 'ai-settings-message--error'
              : 'ai-settings-message--ok'
          }`}
          role={globalFeedback.kind === 'error' ? 'alert' : 'status'}
        >
          {t(globalFeedback.message)}
        </p>
      )}

      {inspected && (
        <div
          className="settings-card settings-card--padded plugin-import-review"
          data-testid="plugin-import-review"
        >
          <div className="plugin-review-head">
            <strong>{t('plugin_import_review_title')}</strong>
            <span className="plugin-badge plugin-badge--muted">{t('plugin_source_local')}</span>
          </div>
          <p className="plugin-review-warning" role="alert">
            {t('plugin_import_review_warning')}
          </p>
          <div className="plugin-card-title-row">
            <strong className="plugin-name">
              {localizedPluginLabel(inspected.manifest.name, locale)}
            </strong>
            <span className="plugin-badge">
              {t('plugin_version_0', { 0: sanitizePluginLabel(inspected.manifest.version) })}
            </span>
          </div>
          <p className="plugin-description">
            {localizedPluginLabel(inspected.manifest.description, locale)}
          </p>
          <dl className="plugin-review-meta">
            <div>
              <dt>{t('plugin_author_0', { 0: sanitizePluginLabel(inspected.manifest.author) })}</dt>
              <dd className="plugin-mono">
                {t('plugin_id_0', { 0: sanitizePluginLabel(inspected.manifest.id) })}
              </dd>
            </div>
            <div>
              <dt>{permissionLabel(inspected.manifest)}</dt>
              <dd>
                {t('plugin_actions_label')}:{' '}
                {inspected.manifest.actions
                  .map(
                    (action) =>
                      `${pluginActionLabel(inspected, action, locale)} (${t(
                        pluginActionDescriptionKey(inspected.manifest, action),
                      )})`,
                  )
                  .join(' / ')}
              </dd>
            </div>
            <div>
              <dt className="plugin-mono">
                {t('plugin_digest_0', { 0: sanitizePluginLabel(inspected.digest) })}
              </dt>
            </div>
          </dl>
          <div className="settings-card-actions">
            <button
              type="button"
              className="secondary-button"
              data-testid="plugin-import-cancel"
              disabled={busy}
              onClick={() => {
                setInspected(null);
                setGlobalFeedback(null);
              }}
            >
              {t('cancel')}
            </button>
            <button
              type="button"
              className="primary-button"
              data-testid="plugin-import-confirm"
              disabled={busy}
              onClick={() => void runChange(inspected, 'import', 'plugin_imported_feedback')}
            >
              {t('plugin_import_confirm')}
            </button>
          </div>
        </div>
      )}

      {loading && !plugins.length && (
        <p className="settings-feedback" role="status">
          {t('plugin_loading')}
        </p>
      )}

      {loadError && (
        <div className="ai-settings-banner ai-settings-banner--error" role="alert">
          <Icon name="info" size={15} />
          <span>{t(loadError)}</span>
          <button
            type="button"
            className="text-button"
            disabled={loading}
            onClick={() => void loadPlugins()}
          >
            {t('ai_retry_load')}
          </button>
        </div>
      )}

      {!loading && !loadError && !plugins.length && (
        <p className="settings-feedback">{t('plugin_empty')}</p>
      )}

      <div className="plugin-card-list">
        {plugins.map((plugin) => {
          const id = plugin.manifest.id;
          const offer = plugin.offer;
          const onlineOnly = !plugin.installed && !plugin.bundled && !!offer;
          const name = localizedPluginLabel(plugin.manifest.name, locale);
          const description = localizedPluginLabel(plugin.manifest.description, locale);
          const author = sanitizePluginLabel(plugin.manifest.author);
          const version = sanitizePluginLabel(plugin.manifest.version);
          const itemArmed = recording?.kind === 'item' && recording.pluginId === id;
          const screenArmed = recording?.kind === 'screen' && recording.pluginId === id;
          const feedback = cardFeedback[id];
          const mac = primary === '⌘';

          return (
            <article
              key={id}
              className="settings-card settings-card--padded plugin-card"
              data-testid={`plugin-card-${id}`}
            >
              <div className="plugin-card-top">
                <div className="plugin-card-identity">
                  <div className="plugin-card-title-row">
                    <strong className="plugin-name">{name}</strong>
                    <span className="plugin-badge">{t('plugin_version_0', { 0: version })}</span>
                    <span className="plugin-badge plugin-badge--muted">
                      {t(
                        plugin.release || onlineOnly
                          ? 'plugin_market_source'
                          : plugin.bundled
                            ? 'plugin_source_bundled'
                            : 'plugin_source_local',
                      )}
                    </span>
                    {plugin.installed ? (
                      <span
                        className={`plugin-badge ${plugin.enabled ? 'plugin-badge--active' : 'plugin-badge--muted'}`}
                      >
                        {t(plugin.enabled ? 'plugin_status_enabled' : 'plugin_status_disabled')}
                      </span>
                    ) : (
                      <span className="plugin-badge plugin-badge--muted">
                        {t('plugin_status_not_installed')}
                      </span>
                    )}
                  </div>
                  <p className="plugin-description">{description}</p>
                </div>

                <div className="plugin-card-controls">
                  {onlineOnly ? null : !plugin.installed ? (
                    <button
                      type="button"
                      className="primary-button"
                      data-testid={`plugin-install-${id}`}
                      disabled={busy}
                      onClick={() => void runChange(plugin, 'install', 'plugin_installed_feedback')}
                    >
                      {t('plugin_install')}
                    </button>
                  ) : (
                    <>
                      <label className="plugin-enable-switch">
                        <span>{t('plugin_enable')}</span>
                        <input
                          type="checkbox"
                          data-testid={`plugin-toggle-${id}`}
                          checked={plugin.enabled}
                          disabled={busy}
                          onChange={(event) => {
                            const enable = event.target.checked;
                            void runChange(
                              plugin,
                              enable ? 'enable' : 'disable',
                              enable ? 'plugin_enabled_feedback' : 'plugin_disabled_feedback',
                            );
                          }}
                        />
                      </label>
                      {plugin.update && (
                        <button
                          type="button"
                          className="primary-button"
                          data-testid={`plugin-update-${id}`}
                          disabled={busy}
                          onClick={() =>
                            void runChange(plugin, 'update', 'plugin_updated_feedback')
                          }
                        >
                          {t('plugin_update_available_0', {
                            0: sanitizePluginLabel(plugin.update.version),
                          })}
                        </button>
                      )}
                      <button
                        type="button"
                        className="secondary-button"
                        data-testid={`plugin-uninstall-${id}`}
                        disabled={busy}
                        onClick={() =>
                          void runChange(plugin, 'uninstall', 'plugin_uninstalled_feedback')
                        }
                      >
                        {t('plugin_uninstall')}
                      </button>
                    </>
                  )}
                </div>
              </div>

              <div className="plugin-meta-row">
                <span>{t('plugin_author_0', { 0: author })}</span>
                <span>{permissionLabel(plugin.manifest)}</span>
                <span>
                  {t('plugin_actions_label')}:{' '}
                  {plugin.manifest.actions
                    .map(
                      (action) =>
                        `${pluginActionLabel(plugin, action, locale)} (${t(
                          pluginActionDescriptionKey(plugin.manifest, action),
                        )})`,
                    )
                    .join(' / ')}
                </span>
                <span className="plugin-mono" title={sanitizePluginLabel(plugin.digest)}>
                  {t('plugin_digest_0', { 0: shortDigest(plugin.digest) })}
                </span>
              </div>

              {offer && (
                <div className="plugin-card-controls" data-testid={`plugin-offer-${id}`}>
                  {!onlineOnly && (
                    <div className="plugin-meta-row">
                      <span>{localizedPluginLabel(offer.manifest.name, locale)}</span>
                      <span>
                        {t('plugin_author_0', { 0: sanitizePluginLabel(offer.manifest.author) })}
                      </span>
                      <span>{permissionLabel(offer.manifest)}</span>
                      <span>
                        {offer.manifest.actions
                          .map((a) => localizedPluginLabel(a.name, locale))
                          .join(' / ')}
                      </span>
                      <span className="plugin-mono" title={offer.digest}>
                        {shortDigest(offer.digest)}
                      </span>
                    </div>
                  )}
                  {plugin.bundled && (
                    <span className="plugin-description">{t('plugin_market_local_only')}</span>
                  )}
                  <button
                    type="button"
                    className="primary-button"
                    data-testid={`plugin-download-${id}`}
                    disabled={busy || refreshing}
                    onClick={() =>
                      void runChange(
                        plugin,
                        'download',
                        plugin.installed ? 'plugin_updated_feedback' : 'plugin_installed_feedback',
                      )
                    }
                  >
                    {downloading === id
                      ? t('plugin_market_downloading')
                      : t(plugin.installed ? 'plugin_market_update' : 'plugin_market_install', {
                          0: offer.manifest.version,
                        })}
                  </button>
                </div>
              )}

              {plugin.installed && (
                <div className="plugin-shortcuts">
                  <div className="plugin-shortcut-row">
                    <div className="plugin-shortcut-label">
                      <label htmlFor={`plugin-item-key-${id}`}>{t('plugin_item_shortcut')}</label>
                      {itemArmed ? (
                        <span className="plugin-shortcut-hint">
                          {t('plugin_item_shortcut_hint')}
                        </span>
                      ) : isDirectCopyPlugin(plugin) ? (
                        <span className="plugin-shortcut-hint">
                          {t('plugin_item_shortcut_copy_hint')}
                        </span>
                      ) : null}
                    </div>
                    <div className="plugin-shortcut-controls">
                      <button
                        id={`plugin-item-key-${id}`}
                        type="button"
                        className="secondary-button keycap-button"
                        data-testid={`plugin-item-shortcut-${id}`}
                        aria-pressed={itemArmed}
                        disabled={busy || !globalListenerReady}
                        onClick={(event) => {
                          event.currentTarget.focus();
                          void toggleRecording('item', id);
                        }}
                        onBlur={(event) => {
                          // Native focus events distinguish an X11 shortcut grab from leaving Settings.
                          if (
                            (event.relatedTarget || document.hasFocus()) &&
                            recordingRef.current?.kind === 'item' &&
                            recordingRef.current.pluginId === id
                          ) {
                            void stopRecording();
                          }
                        }}
                        onKeyDownCapture={(event) => {
                          if (
                            recordingRef.current?.kind !== 'item' ||
                            recordingRef.current.pluginId !== id
                          ) {
                            return;
                          }
                          if (
                            event.code === 'Tab' &&
                            !event.ctrlKey &&
                            !event.altKey &&
                            !event.metaKey
                          ) {
                            void stopRecording();
                            return;
                          }
                          event.stopPropagation();
                          const input = event.nativeEvent;
                          input.stopPropagation();
                          if (!input.isComposing && input.keyCode !== 229) event.preventDefault();
                          if (
                            input.code === 'Escape' &&
                            !input.isComposing &&
                            input.keyCode !== 229 &&
                            !input.ctrlKey &&
                            !input.altKey &&
                            !input.metaKey &&
                            !input.shiftKey
                          ) {
                            void stopRecording();
                            return;
                          }
                          const recorded = recordPluginItemShortcut(input, mac);
                          if (!recorded) return;
                          if (recorded.error !== undefined) {
                            setPluginMessage(id, 'error', recorded.error);
                            return;
                          }
                          const chord = recorded.chord;
                          if (!chord) return;
                          const validationError = validatePluginItemShortcut(chord, {
                            windowKeys,
                            plugins: pluginsRef.current,
                            currentPluginId: id,
                          });
                          if (validationError) {
                            setPluginMessage(id, 'error', validationError);
                            return;
                          }
                          void stopRecording().then(() =>
                            persistShortcuts(
                              plugin,
                              {
                                itemShortcut: chord,
                                screenShortcut: plugin.screenShortcut,
                              },
                              false,
                            ),
                          );
                        }}
                      >
                        {itemArmed
                          ? t('press_keys')
                          : plugin.itemShortcut
                            ? formatKey(plugin.itemShortcut, primary)
                            : t('shortcut_unassigned')}
                      </button>
                      <button
                        type="button"
                        className="secondary-button"
                        data-testid={`plugin-item-shortcut-clear-${id}`}
                        disabled={busy || !plugin.itemShortcut}
                        onClick={() => {
                          void stopRecording().then(() =>
                            persistShortcuts(
                              plugin,
                              { itemShortcut: null, screenShortcut: plugin.screenShortcut },
                              true,
                            ),
                          );
                        }}
                      >
                        {t('clear_shortcut')}
                      </button>
                    </div>
                  </div>

                  {supportsScreenShortcut(plugin) && (
                    <div className="plugin-shortcut-row">
                      <div className="plugin-shortcut-label">
                        <label htmlFor={`plugin-screen-key-${id}`}>
                          {t('plugin_screen_shortcut')}
                        </label>
                        <span className="plugin-shortcut-hint">
                          {screenArmed
                            ? t('shortcut_recording_cancel_hint')
                            : t('plugin_screen_capture_hint')}
                        </span>
                      </div>
                      <div className="plugin-shortcut-controls">
                        <button
                          id={`plugin-screen-key-${id}`}
                          type="button"
                          className="secondary-button keycap-button"
                          data-testid={`plugin-screen-shortcut-${id}`}
                          aria-pressed={screenArmed}
                          disabled={busy || !globalListenerReady}
                          onClick={(event) => {
                            event.currentTarget.focus();
                            void toggleRecording('screen', id);
                          }}
                          onBlur={(event) => {
                            // Native focus events distinguish an X11 shortcut grab from leaving Settings.
                            if (
                              (event.relatedTarget || document.hasFocus()) &&
                              recordingRef.current?.kind === 'screen' &&
                              recordingRef.current.pluginId === id
                            ) {
                              void stopRecording();
                            }
                          }}
                          onKeyDownCapture={(event) => {
                            if (
                              recordingRef.current?.kind !== 'screen' ||
                              recordingRef.current.pluginId !== id
                            ) {
                              return;
                            }
                            if (
                              event.code === 'Tab' &&
                              !event.ctrlKey &&
                              !event.altKey &&
                              !event.metaKey
                            ) {
                              void stopRecording();
                              return;
                            }
                            event.stopPropagation();
                            const input = event.nativeEvent;
                            if (!input.isComposing && input.keyCode !== 229) event.preventDefault();
                            if (input.repeat) return;
                            if (
                              input.code === 'Escape' &&
                              !input.isComposing &&
                              input.keyCode !== 229 &&
                              !input.ctrlKey &&
                              !input.altKey &&
                              !input.metaKey &&
                              !input.shiftKey
                            ) {
                              void stopRecording();
                              return;
                            }
                            const recorded = recordGlobalShortcut(input, os);
                            if (recorded?.error) {
                              setPluginMessage(id, 'error', recorded.error);
                              return;
                            }
                            if (recorded?.binding) {
                              void commitScreenShortcut(id, recorded.binding);
                            }
                          }}
                        >
                          {screenArmed
                            ? t('press_keys')
                            : plugin.screenShortcut
                              ? formatGlobalShortcut(plugin.screenShortcut, os)
                              : t('shortcut_unassigned')}
                        </button>
                        <button
                          type="button"
                          className="secondary-button"
                          data-testid={`plugin-screen-shortcut-clear-${id}`}
                          disabled={busy || !plugin.screenShortcut}
                          onClick={() => {
                            void stopRecording().then(() =>
                              persistShortcuts(
                                plugin,
                                { itemShortcut: plugin.itemShortcut, screenShortcut: null },
                                true,
                              ),
                            );
                          }}
                        >
                          {t('clear_shortcut')}
                        </button>
                        {plugin.enabled && plugin.screenShortcut && !plugin.screenAvailable && (
                          <button
                            type="button"
                            className="secondary-button"
                            data-testid={`plugin-screen-shortcut-retry-${id}`}
                            disabled={busy}
                            onClick={() => {
                              void stopRecording().then(() =>
                                persistShortcuts(
                                  plugin,
                                  {
                                    itemShortcut: plugin.itemShortcut,
                                    screenShortcut: plugin.screenShortcut,
                                  },
                                  false,
                                ),
                              );
                            }}
                          >
                            {t('plugin_retry_shortcut')}
                          </button>
                        )}
                      </div>
                    </div>
                  )}

                  {plugin.enabled &&
                    supportsScreenShortcut(plugin) &&
                    plugin.screenShortcut &&
                    !plugin.screenAvailable &&
                    feedback?.message !== 'plugin_screen_shortcut_unavailable' && (
                      <p className="plugin-card-feedback plugin-card-feedback--error" role="status">
                        {t('plugin_screen_shortcut_unavailable')}
                      </p>
                    )}
                </div>
              )}

              {feedback && (
                <p
                  className={`plugin-card-feedback ${
                    feedback.kind === 'error'
                      ? 'plugin-card-feedback--error'
                      : 'plugin-card-feedback--ok'
                  }`}
                  role={feedback.kind === 'error' ? 'alert' : 'status'}
                >
                  {t(feedback.message)}
                </p>
              )}
            </article>
          );
        })}
      </div>
    </section>
  );
}
