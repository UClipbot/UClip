import { useCallback, useEffect, useEffectEvent, useRef, useState } from 'react';
import type { KeyBindings } from '../generated/contracts';
import { getLocale, t } from '../i18n';
import { safeError } from '../platform/client';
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
  supportsScreenShortcut,
  validatePluginItemShortcut,
  type PluginChangeOperation,
  type PluginInfo,
} from '../platform/plugins';
import {
  findTranslationPlugin,
  isTranslationPlugin,
  transformClient,
  type TranslationSettings,
} from '../platform/transforms';
import PluginMarketView from './PluginMarketView';
import { Icon } from './Icon';

let nextPluginRecordingToken = PLUGIN_RECORDING_TOKEN_START;

type CardFeedback = {
  kind: 'ok' | 'error';
  message: string;
};

type RecordingState = { kind: 'item' | 'screen' | 'translation'; pluginId: string; token: number };

export interface PluginSettingsProps {
  active: boolean;
  os: string;
  primary: string;
  windowKeys: KeyBindings;
  onOpenAiSettings: () => void;
  mainShortcut?: string | null;
  quickPasteShortcut?: string | null;
}

export default function PluginSettings({
  active,
  onOpenAiSettings,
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
  const [translation, setTranslation] = useState<TranslationSettings>();
  const mountedRef = useRef(true);
  const loadedRef = useRef(false);
  const loadGenRef = useRef(0);
  const recordingRef = useRef<RecordingState | null>(null);
  const pluginsRef = useRef<PluginInfo[]>([]);
  pluginsRef.current = plugins;
  const translationDigest = findTranslationPlugin(plugins)?.digest;
  const [translationError, setTranslationError] = useState('');

  const busy = !!busyId || inspecting || loading;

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
    if (mountedRef.current) {
      setRecording(null);
    }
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

  async function saveTranslation(shortcut: string | null, floating: boolean) {
    const plugin = findTranslationPlugin(pluginsRef.current, translationDigest);
    if (!plugin || !translation || busy) return;
    const id = plugin.manifest.id;
    setBusyId(id);
    clearPluginMessage(id);
    await stopRecording();
    try {
      const saved = await transformClient.save(shortcut, floating);
      if (!mountedRef.current || !findTranslationPlugin(pluginsRef.current, plugin.digest)) return;
      setTranslation(saved);
      setPluginMessage(id, 'ok', 'market_saved');
    } catch (error) {
      if (mountedRef.current) setPluginMessage(id, 'error', safeError(error).message);
    } finally {
      if (mountedRef.current) setBusyId(null);
    }
  }

  async function commitGlobal(kind: 'screen' | 'translation', id: string, binding: string) {
    if (kind === 'translation') {
      if (translation) await saveTranslation(binding, translation.floating);
      return;
    }
    await stopRecording();
    const plugin = pluginsRef.current.find((p) => p.manifest.id === id);
    if (!mountedRef.current || !plugin?.installed) return;
    if (
      findScreenShortcutConflict(binding, os, {
        currentPluginId: id,
        plugins: pluginsRef.current,
        mainShortcut,
        quickPasteShortcut,
        translationShortcut: translation?.available ? translation.shortcut : null,
      })
    ) {
      setPluginMessage(id, 'error', 'plugin_error_conflict');
      return;
    }
    await persistShortcuts(
      plugin,
      { itemShortcut: plugin.itemShortcut, screenShortcut: binding },
      false,
    );
  }

  const handleCaptured = useEffectEvent((token: number, binding: string | null) => {
    const current = recordingRef.current;
    if (current?.token !== token) return;
    if (binding === null) void stopRecording();
    else if (current.kind === 'item') {
      // The OS consumed an existing global shortcut before keydown.
      void stopRecording();
      setPluginMessage(current.pluginId, 'error', 'plugin_error_conflict');
    } else void commitGlobal(current.kind, current.pluginId, binding);
  });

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
      if (!disposed) handleCaptured(token, binding);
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
  }, [loadPlugins]);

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

  useEffect(() => {
    setTranslation(undefined);
    setTranslationError('');
    if (!active || !translationDigest) {
      if (recordingRef.current?.kind === 'translation') void stopRecording();
      return;
    }
    let live = true;
    void transformClient.settings().then(
      (value) => {
        if (live) setTranslation(value);
      },
      (error) => {
        if (live) setTranslationError(safeError(error).message);
      },
    );
    return () => {
      live = false;
    };
  }, [active, translationDigest, stopRecording]);

  useEffect(() => {
    const successes = Object.entries(cardFeedback).filter(([, feedback]) => feedback.kind === 'ok');
    if (!successes.length) return;
    const timer = window.setTimeout(() => {
      setCardFeedback((current) => {
        const next = { ...current };
        for (const [id, feedback] of successes) if (current[id] === feedback) delete next[id];
        return next;
      });
    }, 2800);
    return () => window.clearTimeout(timer);
  }, [cardFeedback]);

  if (!active) return null;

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
  function shortcutRow(plugin: PluginInfo, kind: RecordingState['kind']) {
    const id = plugin.manifest.id;
    const item = kind === 'item';
    const translate = kind === 'translation';
    const armed = recording?.kind === kind && recording.pluginId === id;
    const globalKey = translate ? translation?.shortcut : plugin.screenShortcut;
    const label = item
      ? 'plugin_item_shortcut'
      : translate
        ? 'translation_shortcut'
        : 'plugin_screen_shortcut';
    const hint = armed
      ? item
        ? 'plugin_item_shortcut_hint'
        : 'shortcut_recording_cancel_hint'
      : translate
        ? 'translation_gesture_hint'
        : !item
          ? 'plugin_screen_capture_hint'
          : isTranslationPlugin(plugin)
            ? 'plugin_item_shortcut_translate_hint'
            : plugin.bundled && id === 'app.uclip.ocr'
              ? 'plugin_item_shortcut_ocr_hint'
              : isDirectCopyPlugin(plugin)
                ? 'plugin_item_shortcut_copy_hint'
                : '';
    const key = item
      ? plugin.itemShortcut && formatKey(plugin.itemShortcut, primary)
      : globalKey && formatGlobalShortcut(globalKey, os);
    const retry =
      !item &&
      plugin.enabled &&
      globalKey &&
      !(translate ? translation?.available : plugin.screenAvailable);
    const inputId = translate ? 'translation-shortcut' : `plugin-${kind}-key-${id}`;
    const update = (clear: boolean) => {
      if (translate) {
        if (translation)
          void saveTranslation(clear ? null : translation.shortcut, translation.floating);
      } else {
        void stopRecording().then(() =>
          persistShortcuts(
            plugin,
            {
              itemShortcut: item && clear ? null : plugin.itemShortcut,
              screenShortcut: !item && clear ? null : plugin.screenShortcut,
            },
            clear,
          ),
        );
      }
    };
    return (
      <div className="plugin-shortcut-row">
        <div className="plugin-shortcut-label">
          <label htmlFor={inputId}>{t(label)}</label>
          {hint && (
            <span className="plugin-shortcut-hint" id={inputId + '-hint'}>
              {t(hint)}
            </span>
          )}
        </div>
        <div className="plugin-shortcut-controls">
          <button
            type="button"
            className="secondary-button keycap-button"
            id={inputId}
            data-testid={`plugin-${kind}-shortcut-${id}`}
            aria-pressed={armed}
            aria-describedby={hint ? inputId + '-hint' : undefined}
            disabled={busy || !globalListenerReady || (translate && !translation)}
            onClick={(e) => {
              e.currentTarget.focus();
              void toggleRecording(kind, id);
            }}
            onBlur={(e) => {
              // A native X11 grab can blur the window without moving focus.
              if (armed && (e.relatedTarget || document.hasFocus())) void stopRecording();
            }}
            onKeyDownCapture={(e) => {
              if (recordingRef.current?.kind !== kind || recordingRef.current.pluginId !== id)
                return;
              const input = e.nativeEvent;
              const plain = !input.ctrlKey && !input.altKey && !input.metaKey;
              if (plain && input.code === 'Tab') {
                void stopRecording();
                return;
              }
              e.stopPropagation();
              if (!input.isComposing && input.keyCode !== 229) {
                e.preventDefault();
                if (input.repeat) return;
                if (plain && !input.shiftKey) {
                  if (input.code === 'Escape') {
                    void stopRecording();
                    return;
                  }
                  if (input.code === 'Backspace') {
                    if (key) update(true);
                    else void stopRecording();
                    return;
                  }
                }
              }
              if (kind !== 'item') {
                const recorded = recordGlobalShortcut(input, os);
                if (recorded?.error) setPluginMessage(id, 'error', recorded.error);
                if (recorded?.binding) void commitGlobal(kind, id, recorded.binding);
                return;
              }
              const recorded = recordPluginItemShortcut(input, primary === '⌘');
              if (!recorded) return;
              if (recorded.error !== undefined) {
                setPluginMessage(id, 'error', recorded.error);
                return;
              }
              const chord = recorded.chord;
              const error = validatePluginItemShortcut(chord, {
                windowKeys,
                plugins: pluginsRef.current,
                currentPluginId: id,
              });
              if (error) {
                setPluginMessage(id, 'error', error);
                return;
              }
              void stopRecording().then(() =>
                persistShortcuts(
                  plugin,
                  { itemShortcut: chord, screenShortcut: plugin.screenShortcut },
                  false,
                ),
              );
            }}
          >
            {armed ? t('press_keys') : key || t('shortcut_unassigned')}
          </button>
          {key && (
            <button
              type="button"
              className="text-button"
              data-testid={`plugin-${kind}-shortcut-clear-${id}`}
              disabled={busy}
              onClick={() => update(true)}
            >
              {t('clear_shortcut')}
            </button>
          )}
          {retry && (
            <button
              type="button"
              className="secondary-button"
              disabled={busy}
              data-testid={`plugin-${kind}-shortcut-retry-${id}`}
              onClick={() => update(false)}
            >
              {t('plugin_retry_shortcut')}
            </button>
          )}
        </div>
        {retry && cardFeedback[id]?.message !== 'plugin_screen_shortcut_unavailable' && (
          <span className="plugin-card-feedback plugin-card-feedback--error" role="status">
            {t('plugin_screen_shortcut_unavailable')}
          </span>
        )}
      </div>
    );
  }
  function renderConfiguration(plugin: PluginInfo) {
    return (
      <div className="plugin-shortcuts">
        {shortcutRow(plugin, 'item')}
        {supportsScreenShortcut(plugin) && shortcutRow(plugin, 'screen')}
        {isTranslationPlugin(plugin) && (
          <>
            {shortcutRow(plugin, 'translation')}
            <label className="plugin-shortcut-row plugin-translation-toggle">
              <span>{t('translation_floating')}</span>
              <input
                type="checkbox"
                data-testid="translation-floating"
                disabled={!translation?.canFloat || busy || !!recording}
                checked={!!translation?.canFloat && translation.floating}
                onChange={(event) => {
                  if (translation) void saveTranslation(translation.shortcut, event.target.checked);
                }}
              />
            </label>
            {translation && !translation.canFloat && (
              <span className="plugin-shortcut-hint">{t('translation_no_float')}</span>
            )}
            <button
              type="button"
              className="pm-btn-link"
              data-testid="plugin-translation-ai-settings"
              onClick={onOpenAiSettings}
            >
              {t('ai_open_settings')} <Icon name="chevron" size={12} />
            </button>
            {translationError && (
              <span role="alert" className="plugin-card-feedback plugin-card-feedback--error">
                {t(translationError)}
              </span>
            )}
          </>
        )}
      </div>
    );
  }

  return (
    <section className="settings-section plugin-settings" data-testid="plugin-settings-page">
      <PluginMarketView
        plugins={plugins}
        busy={busy}
        refreshing={refreshing}
        marketError={marketError}
        marketTag={marketTag}
        downloading={downloading}
        cardFeedback={cardFeedback}
        onRefresh={refreshMarket}
        onImport={handleInspectLocal}
        onChange={runChange}
        renderConfiguration={renderConfiguration}
        onStopRecording={stopRecording}
      >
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
                <dt>
                  {t('plugin_author_0', { 0: sanitizePluginLabel(inspected.manifest.author) })}
                </dt>
                <dd className="plugin-mono">
                  {t('plugin_id_0', { 0: sanitizePluginLabel(inspected.manifest.id) })}
                </dd>
              </div>
              <div>
                <dt>{t(pluginPermissionKey(inspected.manifest))}</dt>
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
      </PluginMarketView>
    </section>
  );
}
