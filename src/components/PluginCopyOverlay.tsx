import { useEffect, useRef, useState, type RefObject } from 'react';
import { getLocale, t } from '../i18n';
import {
  PLUGIN_COPY_AUTO_CLOSE_MS,
  isSafePngDataUrl,
  localizedPluginLabel,
  pluginCopyAvailableOperations,
  pluginCopyBannerTitleKey,
  pluginCopySummaryParts,
  sanitizePluginLabel,
  sanitizeReceiptFileName,
  shouldPausePluginCopyAutoClose,
  type Label,
  type PluginCopyFollowUpOperation,
  type PluginCopyReceipt,
} from '../platform/plugins';
import { Icon, type IconName } from './Icon';
import { Modal } from './Modal';

export type PluginCopyPreviewState = {
  kind: 'text' | 'image';
  value: string;
};

export type PluginCopyBannerState = {
  pluginId: string;
  pluginDigest: string;
  pluginName: Label;
  actionName: Label;
  actionId: string;
  receipt: PluginCopyReceipt;
  createdAt: number;
  busy: boolean;
  feedback: { kind: 'ok' | 'error'; message: string } | null;
  revision: number;
};

const OPERATION_META: Record<
  PluginCopyFollowUpOperation,
  { icon: IconName; labelKey: string; testId: string }
> = {
  preview: {
    icon: 'eye',
    labelKey: 'plugin_copy_action_preview',
    testId: 'plugin-copy-preview',
  },
  copyFile: {
    icon: 'file',
    labelKey: 'plugin_copy_action_copy_file',
    testId: 'plugin-copy-as-file',
  },
  copyText: {
    icon: 'text',
    labelKey: 'plugin_copy_action_copy_text',
    testId: 'plugin-copy-as-text',
  },
  openFolder: {
    icon: 'folder',
    labelKey: 'plugin_copy_action_open_folder',
    testId: 'plugin-copy-open-folder',
  },
  saveAs: {
    icon: 'download',
    labelKey: 'plugin_copy_action_save_as',
    testId: 'plugin-copy-save-as',
  },
};

export function PluginCopyOverlay({
  banner,
  preview,
  bannerRef,
  aboveActions = false,
  onOperation,
  onDismiss,
  onClosePreview,
}: {
  banner: PluginCopyBannerState;
  preview: PluginCopyPreviewState | null;
  bannerRef?: RefObject<HTMLDivElement | null>;
  aboveActions?: boolean;
  onOperation: (operation: PluginCopyFollowUpOperation) => void;
  onDismiss: () => void;
  onClosePreview: () => void;
}) {
  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);
  const onDismissRef = useRef(onDismiss);
  onDismissRef.current = onDismiss;
  const previewTriggerRef = useRef<HTMLElement | null>(null);

  const handleOperation = (operation: PluginCopyFollowUpOperation) => {
    if (operation === 'preview') {
      previewTriggerRef.current =
        document.activeElement instanceof HTMLElement ? document.activeElement : null;
    }
    onOperation(operation);
  };

  const handleClosePreview = () => {
    onClosePreview();
    const trigger = previewTriggerRef.current;
    previewTriggerRef.current = null;
    requestAnimationFrame(() => {
      if (trigger?.isConnected && trigger.getClientRects().length) {
        trigger.focus({ preventScroll: true });
      }
    });
  };

  const paused = shouldPausePluginCopyAutoClose({
    hovered,
    focused,
    busy: banner.busy,
    previewOpen: !!preview,
  });

  useEffect(() => {
    if (paused) return;
    const timer = setTimeout(() => {
      onDismissRef.current();
    }, PLUGIN_COPY_AUTO_CLOSE_MS);
    return () => clearTimeout(timer);
  }, [paused, banner.receipt.token, banner.revision]);

  const locale = getLocale();
  const { receipt } = banner;
  const summaryParts = pluginCopySummaryParts(receipt, locale);
  const summaryText = [t(pluginCopyBannerTitleKey(receipt.kind)), ...summaryParts].join(' · ');
  const safeFileName = receipt.kind === 'file' ? sanitizeReceiptFileName(receipt.fileName) : '';
  const operations = pluginCopyAvailableOperations(receipt);
  const actionTitle =
    localizedPluginLabel(banner.actionName, locale) ||
    localizedPluginLabel(banner.pluginName, locale) ||
    sanitizePluginLabel(banner.actionId);
  const previewDescription = [localizedPluginLabel(banner.pluginName, locale), ...summaryParts]
    .filter(Boolean)
    .join(' · ');
  const safePreviewImage =
    preview?.kind === 'image' && isSafePngDataUrl(preview.value) ? preview.value : null;

  return (
    <>
      <div
        ref={bannerRef}
        className={
          aboveActions
            ? 'plugin-copy-banner plugin-copy-banner--above-actions'
            : 'plugin-copy-banner'
        }
        role="region"
        aria-label={t('plugin_copy_banner_region')}
        data-testid="plugin-copy-banner"
        data-kind={receipt.kind}
        data-paused={paused ? 'true' : 'false'}
        onMouseEnter={() => setHovered(true)}
        onMouseLeave={() => setHovered(false)}
        onFocus={() => setFocused(true)}
        onBlur={(event) => {
          if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
            setFocused(false);
          }
        }}
      >
        <div className="plugin-copy-banner-head">
          <span className={`plugin-copy-kind plugin-copy-kind--${receipt.kind}`} aria-hidden="true">
            <Icon name={receipt.kind} size={14} />
          </span>
          <div className="plugin-copy-meta">
            <span className="plugin-copy-summary" role="status" data-testid="plugin-copy-summary">
              {summaryText}
            </span>
            {safeFileName && (
              <code
                className="plugin-copy-filename"
                data-testid="plugin-copy-filename"
                title={safeFileName}
              >
                {safeFileName}
              </code>
            )}
          </div>
          <button
            type="button"
            className="icon-button plugin-copy-close"
            aria-label={t('close')}
            title={t('close')}
            data-testid="plugin-copy-close"
            onClick={onDismiss}
          >
            <Icon name="close" size={14} />
          </button>
        </div>

        {banner.feedback && (
          <p
            className={`plugin-card-feedback plugin-copy-feedback ${
              banner.feedback.kind === 'error'
                ? 'plugin-card-feedback--error'
                : 'plugin-card-feedback--ok'
            }`}
            role={banner.feedback.kind === 'error' ? 'alert' : 'status'}
            data-testid="plugin-copy-feedback"
          >
            {t(banner.feedback.message)}
          </p>
        )}

        <div className="plugin-copy-actions">
          {operations.map((operation) => {
            const meta = OPERATION_META[operation];
            return (
              <button
                key={operation}
                type="button"
                className="secondary-button plugin-copy-action"
                data-testid={meta.testId}
                disabled={banner.busy}
                onClick={() => handleOperation(operation)}
              >
                <Icon name={meta.icon} size={13} />
                <span>{t(meta.labelKey)}</span>
              </button>
            );
          })}
        </div>
      </div>

      {preview && (
        <Modal
          title={t('plugin_copy_preview_title_0', { 0: actionTitle })}
          description={previewDescription || undefined}
          onClose={handleClosePreview}
        >
          <div className="plugin-result" data-testid="plugin-copy-preview-modal">
            {preview.kind === 'text' && (
              <>
                <pre className="plugin-result-text" data-testid="plugin-copy-preview-text">
                  {preview.value}
                </pre>
                <p className="plugin-result-hint">
                  {t(
                    new TextEncoder().encode(preview.value).length < receipt.size
                      ? 'plugin_copy_partial_preview'
                      : 'plugin_result_plain_text_hint',
                  )}
                </p>
              </>
            )}

            {preview.kind === 'image' && safePreviewImage && (
              <div className="plugin-copy-preview-image-wrap">
                <div className="plugin-copy-preview-image-frame">
                  <img
                    className="plugin-copy-preview-image"
                    data-testid="plugin-copy-preview-image"
                    src={safePreviewImage}
                    alt={t('plugin_result_image_alt')}
                    draggable={false}
                  />
                </div>
              </div>
            )}

            {preview.kind === 'image' && !safePreviewImage && (
              <div className="plugin-result-error" role="alert">
                <Icon name="info" size={16} />
                <span>{t('plugin_error_failed')}</span>
              </div>
            )}

            <div className="form-actions plugin-result-actions">
              <button
                type="button"
                className="secondary-button"
                data-testid="plugin-copy-preview-close"
                data-autofocus
                onClick={handleClosePreview}
              >
                {t('close')}
              </button>
            </div>
          </div>
        </Modal>
      )}
    </>
  );
}
