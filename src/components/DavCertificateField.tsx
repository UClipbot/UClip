import { t } from '../i18n';
import { MAX_DAV_CERTIFICATE_BYTES } from '../platform/davCertificate';

export type DavCertificateFieldProps = {
  enabled: boolean;
  pem: string;
  invalid: boolean;
  loading: boolean;
  disabled: boolean;
  onEnable: (enabled: boolean) => void;
  onPem: (pem: string) => void;
  onFile: (file: File) => void;
};

const PEM_PLACEHOLDER = '-----BEGIN CERTIFICATE-----\n…\n-----END CERTIFICATE-----';

export function DavCertificateField({
  enabled,
  pem,
  invalid,
  loading,
  disabled,
  onEnable,
  onPem,
  onFile,
}: DavCertificateFieldProps) {
  const locked = disabled || loading;
  const describedBy = [
    'sync-dav-cert-hint',
    'sync-dav-cert-format',
    loading ? 'sync-dav-cert-status' : '',
    invalid ? 'sync-dav-cert-error' : '',
  ]
    .filter(Boolean)
    .join(' ');
  const rootClassName = [
    'dav-cert-field',
    enabled ? 'dav-cert-field--open' : '',
    disabled ? 'dav-cert-field--disabled' : '',
    loading ? 'dav-cert-field--loading' : '',
    enabled && invalid ? 'dav-cert-field--invalid' : '',
  ]
    .filter(Boolean)
    .join(' ');

  return (
    <div className={rootClassName} aria-busy={loading || undefined}>
      <label className="dav-cert-toggle" htmlFor="sync-dav-trust">
        <span className="dav-cert-toggle-text">{t('sync_dav_trust_cert')}</span>
        <input
          id="sync-dav-trust"
          className="dav-cert-toggle-input"
          type="checkbox"
          checked={enabled}
          disabled={locked}
          onChange={(event) => onEnable(event.target.checked)}
        />
      </label>
      {enabled && (
        <div className="dav-cert-body">
          <p id="sync-dav-cert-hint" className="dav-cert-hint">
            {t('sync_dav_cert_hint')}
          </p>
          <div className="dav-cert-toolbar">
            <label className="dav-cert-label" htmlFor="sync-dav-cert">
              {t('sync_dav_cert_label')}
            </label>
            <span className="dav-cert-file-picker">
              <input
                id="sync-dav-cert-file"
                className="dav-cert-file-input"
                type="file"
                accept=".pem,.crt,.cer"
                disabled={locked}
                onChange={(event) => {
                  const file = event.currentTarget.files?.[0];
                  event.currentTarget.value = '';
                  if (file) onFile(file);
                }}
              />
              <label className="dav-cert-file-btn" htmlFor="sync-dav-cert-file">
                {t('sync_dav_cert_choose_file')}
              </label>
            </span>
          </div>
          <textarea
            id="sync-dav-cert"
            className="dav-cert-textarea"
            name="trustedCertificatePem"
            value={pem}
            maxLength={MAX_DAV_CERTIFICATE_BYTES}
            rows={5}
            wrap="soft"
            placeholder={PEM_PLACEHOLDER}
            spellCheck={false}
            autoComplete="off"
            autoCapitalize="off"
            autoCorrect="off"
            required
            disabled={locked}
            aria-invalid={invalid || undefined}
            aria-describedby={describedBy}
            onChange={(event) => onPem(event.target.value)}
          />
          <p id="sync-dav-cert-format" className="dav-cert-format">
            {t('sync_dav_cert_format_hint')}
          </p>
          {loading && (
            <p id="sync-dav-cert-status" className="dav-cert-status" role="status">
              {t('sync_dav_cert_loading')}
            </p>
          )}
          {invalid && (
            <p id="sync-dav-cert-error" className="dav-cert-error" role="alert">
              {t('sync_dav_cert_invalid')}
            </p>
          )}
        </div>
      )}
    </div>
  );
}
