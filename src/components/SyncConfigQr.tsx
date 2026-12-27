import { invoke } from '@tauri-apps/api/core';
import { useState, type FormEvent } from 'react';
import type { SyncJoinPreview } from '../generated/contracts';
import { t } from '../i18n';
import { safeError } from '../platform/client';

type Props = {
  busy: boolean;
  run: (operation: () => Promise<void>) => Promise<void>;
  onPreview?: (preview: SyncJoinPreview, lanEnabled: boolean) => void;
};

type Panel =
  | { stage: 'closed' }
  | { stage: 'export' }
  | { stage: 'import'; text: string }
  | { stage: 'image'; text: string; png: string; saved: boolean };

export function SyncConfigQr({ busy, run, onPreview }: Props) {
  const [panel, setPanel] = useState<Panel>({ stage: 'closed' });
  const [error, setError] = useState('');
  const title = t(onPreview ? 'sync_qr_import' : 'sync_qr_export');

  function perform(operation: () => Promise<void>) {
    void run(async () => {
      setError('');
      try {
        await operation();
      } catch (failure) {
        const reason = safeError(failure);
        switch (reason.code) {
          case 'invalid_input':
            setError('sync_qr_invalid');
            break;
          case 'conflict':
            setError('sync_group_conflict');
            break;
          case 'sync_authentication':
            setError('sync_qr_decrypt_failed');
            break;
          case 'limit_exceeded':
            setError('sync_qr_too_large');
            break;
          default:
            setError(reason.message);
        }
      }
    });
  }

  function start() {
    setError('');
    if (!onPreview) {
      setPanel({ stage: 'export' });
      return;
    }
    perform(async () => {
      const text = await invoke<string | null>('read_sync_qr');
      if (text) setPanel({ stage: 'import', text });
    });
  }

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const form = new FormData(event.currentTarget);
    const passphrase = String(form.get('passphrase'));
    if (Array.from(passphrase.trim()).length < 10) {
      setError('sync_qr_password_hint');
      return;
    }
    if (panel.stage === 'export' && passphrase !== form.get('confirm')) {
      setError('sync_qr_mismatch');
      return;
    }
    perform(async () => {
      if (panel.stage === 'import' && onPreview) {
        const [preview, lanEnabled] = await invoke<[SyncJoinPreview, boolean]>(
          'prepare_sync_qr_join',
          {
            text: panel.text,
            passphrase,
          },
        );
        onPreview(preview, lanEnabled);
      } else if (panel.stage === 'export') {
        const [text, png] = await invoke<[string, string]>('export_sync_qr', { passphrase });
        setPanel({ stage: 'image', text, png, saved: false });
      }
    });
  }

  function close() {
    setPanel({ stage: 'closed' });
    setError('');
  }

  return (
    <div className="sync-qr">
      {panel.stage === 'closed' ? (
        <button type="button" className="secondary-button" disabled={busy} onClick={start}>
          {title}
        </button>
      ) : (
        <div className="settings-card settings-card--padded new-form sync-form">
          <strong>{title}</strong>
          <p className="settings-feedback">
            {t(panel.stage === 'import' ? 'sync_qr_import_hint' : 'sync_qr_privacy')}
          </p>
          {panel.stage === 'image' ? (
            <>
              <img
                alt={t('sync_qr_image')}
                src={`data:image/png;base64,${panel.png}`}
                draggable={false}
              />
              <div className="sync-form-actions">
                <button
                  type="button"
                  className="primary-button"
                  disabled={busy}
                  onClick={() =>
                    perform(async () => {
                      const saved = await invoke<boolean>('save_sync_qr', { text: panel.text });
                      setPanel({ ...panel, saved });
                    })
                  }
                >
                  {t('sync_qr_save')}
                </button>
                <button type="button" className="secondary-button" disabled={busy} onClick={close}>
                  {t('close')}
                </button>
              </div>
              {panel.saved && !error && (
                <p role="status" className="settings-feedback">
                  {t('sync_qr_saved')}
                </p>
              )}
            </>
          ) : (
            <form className="new-form" onSubmit={submit}>
              <label htmlFor="sync-qr-passphrase">{t('sync_qr_password')}</label>
              <input
                id="sync-qr-passphrase"
                name="passphrase"
                type="password"
                autoFocus
                autoComplete="off"
                disabled={busy}
                maxLength={256}
                required
              />
              {panel.stage === 'export' && (
                <>
                  <p className="settings-feedback">{t('sync_qr_password_hint')}</p>
                  <label htmlFor="sync-qr-confirm">{t('sync_qr_confirm')}</label>
                  <input
                    id="sync-qr-confirm"
                    name="confirm"
                    type="password"
                    autoComplete="off"
                    disabled={busy}
                    maxLength={256}
                    required
                  />
                </>
              )}
              <div className="sync-form-actions">
                <button className="primary-button" disabled={busy}>
                  {t(panel.stage === 'export' ? 'sync_qr_generate' : 'sync_qr_preview')}
                </button>
                <button type="button" className="secondary-button" disabled={busy} onClick={close}>
                  {t('cancel')}
                </button>
              </div>
            </form>
          )}
        </div>
      )}
      {error && (
        <p role="alert" className="settings-feedback">
          {t(error)}
        </p>
      )}
    </div>
  );
}
