import { useLayoutEffect, useId, useRef } from 'react';
import { createPortal } from 'react-dom';
import { t } from '../i18n';
import type { AiScriptOffer } from '../platform/ai';
import { Icon } from './Icon';
import './aiScriptDialog.css';

export interface AiScriptDialogProps {
  offer: AiScriptOffer;
  enabled: boolean;
  onConfirm: () => void;
  onCancel: () => void;
  onSettings: () => void;
}

const LANGUAGE_LABELS: Readonly<Record<AiScriptOffer['language'], string>> = {
  javascript: 'JavaScript',
  python: 'Python',
  shell: 'Shell',
};

export function AiScriptDialog({
  offer,
  enabled,
  onConfirm,
  onCancel,
  onSettings,
}: AiScriptDialogProps) {
  const baseId = useId();
  const titleId = `${baseId}-title`;
  const scopeId = `${baseId}-scope`;
  const codeLabelId = `${baseId}-code-label`;

  const dialogRef = useRef<HTMLDialogElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const isSandbox = offer.language === 'javascript';
  const isNative = !isSandbox;
  const languageLabel = LANGUAGE_LABELS[offer.language];
  const interpreterLabel = offer.interpreter.trim() || languageLabel;
  const purposeText = offer.purpose.trim();
  const lineCount = offer.code ? offer.code.split(/\r\n|\r|\n/).length : 0;

  // A modal dialog makes the rest of the window inert, including the chat composer.
  useLayoutEffect(() => {
    const dialog = dialogRef.current!;
    dialog.showModal();
    cancelRef.current?.focus({ preventScroll: true });
    return () => dialog.close();
  }, []);

  return createPortal(
    <dialog
      onCancel={(event) => {
        event.preventDefault();
        onCancel();
      }}
      onKeyDown={(event) => {
        event.stopPropagation();
        if (event.repeat && (event.key === 'Enter' || event.key === ' ')) event.preventDefault();
      }}
      ref={dialogRef}
      className={`ai-script-dialog ${isNative ? 'ai-script-dialog--native' : 'ai-script-dialog--sandbox'}`}
      aria-modal="true"
      aria-labelledby={titleId}
      aria-describedby={scopeId}
      data-testid="ai-script-dialog"
    >
      <div className="ai-script-header">
        <div className="ai-script-header-main">
          <span className="ai-script-icon" aria-hidden="true">
            <Icon name={isNative ? 'shield' : 'code'} size={16} />
          </span>
          <div className="ai-script-heading">
            <h2 id={titleId} className="ai-script-title">
              {t(isNative ? 'ai_script_dialog_title_native' : 'ai_script_dialog_title_sandbox')}
            </h2>
            <div className="ai-script-badges">
              <span className="ai-script-badge">{languageLabel}</span>
              <span
                className={`ai-script-badge ${isNative ? 'ai-script-badge--native' : 'ai-script-badge--sandbox'}`}
              >
                {t(isNative ? 'ai_script_badge_native' : 'ai_script_badge_sandbox')}
              </span>
            </div>
          </div>
        </div>
        <button type="button" className="icon-button" aria-label={t('close')} onClick={onCancel}>
          <Icon name="close" size={15} />
        </button>
      </div>

      <div className="ai-script-body">
        <div className="ai-script-meta">
          <div className="ai-script-meta-block">
            <div className="ai-script-label-row">
              <span className="ai-script-section-label">{t('ai_script_purpose_label')}</span>
              <span className="ai-script-model-tag">{t('ai_script_from_model')}</span>
            </div>
            <p
              className={`ai-script-purpose ${purposeText ? '' : 'ai-script-purpose--empty'}`}
              dir="auto"
            >
              {purposeText || t('ai_script_purpose_empty')}
            </p>
          </div>
          <div className="ai-script-meta-row">
            <span className="ai-script-section-label">{t('ai_script_interpreter_label')}</span>
            <code className="ai-script-interpreter" dir="ltr">
              {interpreterLabel}
            </code>
          </div>
        </div>

        <div className="ai-script-code-section">
          <div className="ai-script-label-row">
            <span id={codeLabelId} className="ai-script-section-label">
              {t('ai_script_code_label')}
            </span>
            {lineCount > 0 && (
              <span className="ai-script-code-meta">
                {lineCount === 1
                  ? t('ai_script_lines_one')
                  : t('ai_script_lines', { 0: lineCount })}
              </span>
            )}
          </div>
          <pre
            className="ai-script-code"
            tabIndex={0}
            role="region"
            aria-labelledby={codeLabelId}
            dir="ltr"
          >
            <code>{offer.code}</code>
          </pre>
        </div>

        <div
          id={scopeId}
          className={`ai-script-scope ${isNative ? 'ai-script-scope--native' : 'ai-script-scope--sandbox'}`}
        >
          <div className="ai-script-scope-title">
            <Icon name={isNative ? 'info' : 'shield'} size={14} />
            <span>
              {t(isNative ? 'ai_script_scope_title_native' : 'ai_script_scope_title_sandbox')}
            </span>
          </div>
          <p className="ai-script-scope-body">
            {t(isNative ? 'ai_script_scope_body_native' : 'ai_script_scope_body_sandbox')}
          </p>
          <p className="ai-script-local-only">{t('ai_script_local_only_notice')}</p>
        </div>
      </div>

      <div className="ai-script-footer">
        {!enabled && (
          <p className="ai-script-settings-note">
            <Icon name="info" size={13} />
            <span>{t('ai_script_settings_reset_hint')}</span>
          </p>
        )}
        <div className="ai-script-actions">
          {!enabled && (
            <button
              type="button"
              className="text-button ai-script-settings-btn"
              data-testid="ai-script-settings"
              onClick={onSettings}
            >
              <Icon name="settings" size={13} />
              <span>{t('ai_open_settings')}</span>
            </button>
          )}
          <div className="ai-script-primary-actions">
            <button
              ref={cancelRef}
              type="button"
              className="secondary-button"
              data-testid="ai-script-cancel"
              onClick={onCancel}
            >
              {t('ai_script_cancel')}
            </button>
            <button
              type="button"
              className={
                isNative ? 'ai-script-run ai-script-run--native' : 'primary-button ai-script-run'
              }
              data-testid="ai-script-run"
              onClick={onConfirm}
            >
              {t(enabled ? 'ai_script_confirm_run' : 'ai_script_allow_once')}
            </button>
          </div>
        </div>
      </div>
    </dialog>,
    document.body,
  );
}
