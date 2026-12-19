import { useEffect, useRef, useState } from 'react';
import { getLocale, t } from '../i18n';
import {
  aiClient,
  aiErrorMessageKey,
  createRequestId,
  describeAiTarget,
  getAiReadiness,
  type AiSettingsSnapshot,
} from '../platform/ai';
import {
  pluginClient,
  pluginErrorMessageKey,
  type PluginRunResult,
  localizedPluginLabel,
  pluginActionLabel,
  type PluginAction,
  type PluginInfo,
  type PluginRunClip,
} from '../platform/plugins';
import {
  targets,
  transformClient,
  transformSource,
  type Target,
  type TransformInput,
} from '../platform/transforms';
import { Modal } from './Modal';
import { Icon } from './Icon';
import './transform.css';

export function TransformModal({
  input,
  onClose,
  onLocal,
  onSettings,
}: {
  input: TransformInput;
  onClose: () => void;
  onLocal: (plugin: PluginInfo, action: PluginAction, clip: PluginRunClip) => void;
  onSettings: () => void;
}) {
  const plugin = input.kind === 'plugin' ? input.plugin : null;
  const jwt = plugin?.manifest.id === 'app.uclip.jwt';
  const guide = jwt || plugin?.manifest.id === 'app.uclip.hash';
  const file = plugin?.manifest.id === 'app.uclip.copy-file';
  const image = plugin?.manifest.id === 'app.uclip.image';
  const [goal, setGoal] = useState('');
  const redact = plugin?.manifest.id === 'app.uclip.redact';
  const [preview, setPreview] = useState<PluginRunResult>();
  const [previewError, setPreviewError] = useState('');
  const [target, setTarget] = useState<Target>('auto');
  const [action, setAction] = useState(plugin?.manifest.actions[0]);
  const [settings, setSettings] = useState<AiSettingsSnapshot>();
  const [result, setResult] = useState('');
  const [busy, setBusy] = useState(false);
  const [copying, setCopying] = useState(false);
  const [error, setError] = useState('');
  const [copied, setCopied] = useState(false);
  const request = useRef<string | null>(null);
  const automatic = useRef(input.kind === 'selection');
  const locale = getLocale();
  const readiness = getAiReadiness(settings ?? null, true);
  const disabled = settings !== undefined && readiness !== 'ready';
  const targetInfo = settings ? describeAiTarget(settings, t) : null;
  const title = plugin ? localizedPluginLabel(plugin.manifest.name, locale) : t('translate');
  const source = input.kind === 'selection' ? input.text : input.excerpt;
  const disclosure = guide
    ? 'guide_disclosure'
    : image
      ? 'image_disclosure'
      : redact
        ? 'redact_disclosure'
        : 'transform_disclosure';
  const aiLabel = guide
    ? jwt
      ? 'jwt_guide'
      : 'hash_guide'
    : image
      ? 'image_recommend'
      : redact
        ? 'redact_review'
        : plugin
          ? 'transform_ai'
          : 'translate';
  function reset() {
    const id = request.current;
    request.current = null;
    if (id) void aiClient.cancel(id).catch(() => {});
    setResult('');
    setCopied(false);
    setError('');
    setBusy(false);
  }
  async function run(snapshot: AiSettingsSnapshot) {
    reset();
    const id = createRequestId();
    request.current = id;
    setBusy(true);
    try {
      const text = await transformClient.run(
        id,
        snapshot.revision,
        transformSource(input, target, action?.id ?? '', preview?.token, goal),
      );
      if (request.current !== id) return;
      if (image && plugin) {
        const choice = plugin.manifest.actions.find((a) => a.id === text);
        if (!choice) throw 'response';
        setAction(choice);
        setResult(t('image_recommendation', { 0: pluginActionLabel(plugin, choice, locale) }));
      } else setResult(text);
    } catch (failure) {
      if (request.current === id) setError(aiErrorMessageKey(failure));
    } finally {
      if (request.current === id) setBusy(false);
    }
  }
  useEffect(() => {
    let live = true;
    let stop: (() => void) | undefined;
    let generation = 0;
    const refresh = () => {
      const current = ++generation;
      void aiClient
        .getSettings()
        .then((next) => {
          if (!live || current !== generation) return;
          setSettings(next);
          if (automatic.current && getAiReadiness(next, true) === 'ready') void run(next);
          automatic.current = false;
        })
        .catch((failure) => {
          if (live && current === generation) setError(aiErrorMessageKey(failure));
        });
    };
    refresh();
    void aiClient
      .onSettingsChanged(() => {
        if (live) {
          reset();
          setSettings(undefined);
          refresh();
        }
      })
      .then((unlisten) => {
        if (live) stop = unlisten;
        else unlisten();
      })
      .catch(() => {});
    return () => {
      live = false;
      stop?.();
      const id = request.current;
      request.current = null;
      if (id) void aiClient.cancel(id).catch(() => {});
    };
  }, []);
  useEffect(() => {
    if (!redact || input.kind !== 'plugin') return;
    let active = true;
    let token: string | undefined;
    const dismiss = (token: string) =>
      void pluginClient.result({ token, operation: 'dismiss' }).catch(() => {});
    // Let the initial StrictMode effect clean up before acquiring the plugin worker.
    void Promise.resolve().then(async () => {
      if (!active) return;
      try {
        const result = await pluginClient.run({
          id: input.plugin.manifest.id,
          digest: input.plugin.digest,
          action: 'mask',
          clip: input.clip,
        });
        if (!active) {
          dismiss(result.token);
          return;
        }
        token = result.token;
        setPreview(result);
      } catch (failure) {
        if (active) setPreviewError(pluginErrorMessageKey(failure));
      }
    });
    return () => {
      active = false;
      if (token) dismiss(token);
    };
  }, [redact, input]);
  async function copyMasked() {
    if (!preview || copying) return;
    setCopying(true);
    setError('');
    try {
      await pluginClient.result({ token: preview.token, operation: 'copy' });
      setCopied(true);
    } catch (failure) {
      setError(pluginErrorMessageKey(failure));
    } finally {
      setCopying(false);
    }
  }
  async function copy() {
    if (!request.current || copying) return;
    setCopying(true);
    setError('');
    try {
      await transformClient.copy(request.current);
      setCopied(true);
    } catch (failure) {
      setError(aiErrorMessageKey(failure));
    } finally {
      setCopying(false);
    }
  }
  return (
    <Modal title={title} onClose={onClose}>
      <div className="transform-tool" data-testid="transform-tool">
        {!plugin ? (
          <label className="setting-row">
            <span>{t('translation_target')}</span>
            <select
              data-testid="translation-target"
              disabled={busy || copying}
              value={target}
              onChange={(e) => {
                automatic.current = false;
                reset();
                setTarget(e.target.value as Target);
              }}
            >
              {targets.map((value) => (
                <option key={value} value={value}>
                  {t('translation_' + value)}
                </option>
              ))}
            </select>
          </label>
        ) : (
          plugin.manifest.actions.length > 1 && (
            <label className="setting-row">
              <span>{t('transform_action')}</span>
              <select
                disabled={busy || copying}
                value={action?.id}
                onChange={(e) => {
                  reset();
                  setAction(plugin.manifest.actions.find((a) => a.id === e.target.value));
                }}
              >
                {plugin.manifest.actions.map((a) => (
                  <option key={a.id} value={a.id}>
                    {pluginActionLabel(plugin, a, locale)}
                  </option>
                ))}
              </select>
            </label>
          )
        )}
        {redact && <span className="transform-help">{t('redact_warning')}</span>}
        {previewError && (
          <span role="alert" className="destructive">
            {t(previewError)}
          </span>
        )}
        {plugin?.manifest.id === 'app.uclip.config' && (
          <span className="transform-help">{t('config_warning')}</span>
        )}
        {guide ? (
          <p className="transform-help">{t(jwt ? 'jwt_hint' : 'hash_hint')}</p>
        ) : image ? (
          <label className="transform-goal">
            <span>{t('image_goal')}</span>
            <input
              data-testid="image-goal"
              type="text"
              value={goal}
              maxLength={240}
              disabled={busy}
              placeholder={t('image_example')}
              onChange={(event) => {
                reset();
                setGoal(event.target.value);
              }}
            />
          </label>
        ) : (
          <div className="transform-source" data-testid="transform-source" dir="auto">
            {redact ? (preview?.value ?? (previewError ? '' : t('plugin_running'))) : source}
          </div>
        )}
        {result && (
          <div className="transform-output" dir="auto" data-testid="transform-output">
            {result}
          </div>
        )}
        {busy && <span role="status">{t('transform_wait')}</span>}
        {error && (
          <span role="alert" className="destructive">
            {t(error)}
          </span>
        )}
        {copied && (
          <span role="status">{t(file ? 'transform_file_copied' : 'ai_result_copied')}</span>
        )}
        {!busy && !result && (
          <div className="transform-help">
            {file && <p>{t('transform_file_hint')}</p>}
            {disabled || !settings || !targetInfo ? (
              <p>
                {t(
                  !settings
                    ? 'ai_loading_settings'
                    : readiness === 'disabled'
                      ? 'ai_error_disabled'
                      : readiness === 'missing_key'
                        ? 'ai_error_key'
                        : 'ai_error_config',
                )}
              </p>
            ) : (
              <p>
                {t(disclosure, {
                  0: targetInfo.destination,
                  1: targetInfo.modelLabel,
                })}
              </p>
            )}
          </div>
        )}
        <div className="transform-actions">
          {busy ? (
            <button className="secondary-button" onClick={reset}>
              {t('cancel')}
            </button>
          ) : (
            <>
              {redact && !result && (
                <button
                  className="primary-button"
                  data-testid="transform-local"
                  disabled={!preview || copying}
                  onClick={() => void copyMasked()}
                >
                  {t('redact_copy')}
                </button>
              )}
              {!redact && input.kind === 'plugin' && action && (
                <button
                  type="button"
                  data-testid="transform-local"
                  className={result && !image ? 'secondary-button' : 'primary-button'}
                  disabled={copying}
                  onClick={() => onLocal(input.plugin, action, input.clip)}
                >
                  <Icon name="puzzle" size={15} />
                  {t(jwt ? 'jwt_preview' : image && result ? 'image_apply' : 'transform_local')}
                </button>
              )}
              {disabled || (!settings && error) ? (
                <button className="secondary-button" onClick={onSettings}>
                  {t('ai_open_settings')}
                </button>
              ) : (
                <button
                  type="button"
                  data-testid="transform-ai"
                  className={plugin || result ? 'secondary-button' : 'primary-button'}
                  disabled={!settings || copying || (redact && !preview)}
                  onClick={() => settings && void run(settings)}
                >
                  <Icon name="robot" size={15} />
                  {t(result ? 'transform_again' : aiLabel)}
                </button>
              )}
              {result && !image && (
                <button
                  type="button"
                  className="primary-button"
                  data-testid="transform-copy"
                  disabled={copying}
                  onClick={() => void copy()}
                >
                  <Icon name="copy" size={15} />
                  {t(file ? 'transform_file_copy' : 'copy')}
                </button>
              )}
            </>
          )}
        </div>
      </div>
    </Modal>
  );
}
