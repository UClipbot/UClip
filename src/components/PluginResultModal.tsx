import { getLocale, t } from '../i18n';
import {
  isDirectCopyPlugin,
  isSafePngDataUrl,
  localizedPluginLabel,
  pluginActionLabel,
  type PluginAction,
  type PluginInfo,
  type PluginRunClip,
  type PluginRunResult,
} from '../platform/plugins';
import { Icon } from './Icon';
import { Modal } from './Modal';

export type PluginRunRequest = {
  plugin: PluginInfo;
  action: PluginAction;
  clip: PluginRunClip | null;
};

export type PluginSessionState =
  | { status: 'running'; request: PluginRunRequest }
  | { status: 'success'; request: PluginRunRequest; result: PluginRunResult }
  | { status: 'error'; request: PluginRunRequest; errorKey: string };

export function PluginResultModal({
  session,
  busy,
  saved,
  feedback,
  onCopy,
  onSave,
  onRetry,
  onClose,
}: {
  session: PluginSessionState;
  busy: boolean;
  saved: boolean;
  feedback: { kind: 'ok' | 'error'; message: string } | null;
  onCopy: (token: string) => void;
  onSave: (token: string) => void;
  onRetry: () => void;
  onClose: () => void;
}) {
  const locale = getLocale();
  const { plugin, action, clip } = session.request;
  const actionTitle = pluginActionLabel(plugin, action, locale);
  const title = clip === null ? t('plugin_screen_action_0', { 0: actionTitle }) : actionTitle;
  const description = localizedPluginLabel(plugin.manifest.name, locale);
  const directCopy = isDirectCopyPlugin(plugin);
  const safeImage =
    session.status === 'success' &&
    session.result.kind === 'image' &&
    isSafePngDataUrl(session.result.value);
  const invalidImage =
    session.status === 'success' && session.result.kind === 'image' && !safeImage;
  const canUseResult =
    session.status === 'success' && !directCopy && session.result.kind !== 'file' && !invalidImage;

  return (
    <Modal title={title} description={description} onClose={onClose}>
      <div className="plugin-result" data-testid="plugin-result-modal">
        {session.status === 'running' && (
          <p className="plugin-result-loading" role="status" data-testid="plugin-result-loading">
            {t(
              clip === null
                ? 'plugin_running_screen'
                : directCopy
                  ? 'plugin_running_copy'
                  : 'plugin_running',
            )}
          </p>
        )}

        {session.status === 'error' && (
          <div className="plugin-result-error" role="alert" data-testid="plugin-result-error">
            <Icon name="info" size={16} />
            <span>{t(session.errorKey)}</span>
          </div>
        )}

        {invalidImage && (
          <div className="plugin-result-error" role="alert" data-testid="plugin-result-error">
            <Icon name="info" size={16} />
            <span>{t('plugin_error_failed')}</span>
          </div>
        )}

        {session.status === 'success' && session.result.kind === 'text' && (
          <>
            <pre className="plugin-result-text" data-testid="plugin-result-text">
              {session.result.value}
            </pre>
            <p className="plugin-result-hint">{t('plugin_result_plain_text_hint')}</p>
          </>
        )}

        {session.status === 'success' && safeImage && (
          <div className="plugin-result-image-wrap">
            <div className="plugin-result-image-frame">
              <img
                className="plugin-result-image"
                data-testid="plugin-result-image"
                src={session.result.value}
                alt={t('plugin_result_image_alt')}
                draggable={false}
              />
            </div>
          </div>
        )}

        {feedback && (
          <p
            className={`plugin-card-feedback ${
              feedback.kind === 'error' ? 'plugin-card-feedback--error' : 'plugin-card-feedback--ok'
            }`}
            role={feedback.kind === 'error' ? 'alert' : 'status'}
          >
            {t(feedback.message)}
          </p>
        )}

        <div className="form-actions plugin-result-actions">
          <button
            type="button"
            className="secondary-button"
            data-testid="plugin-result-close"
            onClick={onClose}
          >
            {t('close')}
          </button>
          <button
            type="button"
            className="secondary-button"
            data-testid="plugin-result-retry"
            disabled={session.status === 'running' || busy}
            onClick={onRetry}
          >
            {t('plugin_result_retry')}
          </button>
          {canUseResult && (
            <>
              <button
                type="button"
                className="secondary-button"
                data-testid="plugin-result-save"
                disabled={busy || saved}
                onClick={() => onSave(session.result.token)}
              >
                {t(saved ? 'plugin_result_saved_label' : 'plugin_result_save_new')}
              </button>
              <button
                type="button"
                className="primary-button"
                data-testid="plugin-result-copy"
                data-autofocus
                disabled={busy}
                onClick={() => onCopy(session.result.token)}
              >
                <Icon name="copy" size={14} />
                <span>{t('plugin_result_copy')}</span>
              </button>
            </>
          )}
        </div>
      </div>
    </Modal>
  );
}
