import { invoke } from '@tauri-apps/api/core';
import { useEffect, useRef, useState } from 'react';
import { t } from '../i18n';
import { safeError } from '../platform/client';

type Peer = { id: string; address: string; pin: string };
type Host = Peer & { addresses: string[]; png: string };
type Report = {
  setup_code?: string | null;
  setup_sent?: boolean;
  remaining: number;
  successes: number;
  sent: number;
  added: number;
  deferred: number;
  error: string | null;
};

const stop = (id: string) => invoke<void>('stop_device_sync', { id });
const read = (
  input:
    { kind: 'image' } | { kind: 'camera'; jpeg: string } | { kind: 'invitation'; text: string },
) => invoke<Peer | null>('read_sync_qr', { input });

function Scanner({ onRead, onError }: { onRead: (peer: Peer) => void; onError: () => void }) {
  const video = useRef<HTMLVideoElement>(null);
  const callbacks = useRef({ onRead, onError });
  callbacks.current = { onRead, onError };
  useEffect(() => {
    let active = true;
    let media: MediaStream | undefined;
    let timer: ReturnType<typeof setTimeout>;
    const camera = video.current!;
    const canvas = document.createElement('canvas');
    const context = canvas.getContext('2d')!;
    async function scan() {
      if (!active) return;
      try {
        if (camera.videoWidth && camera.videoHeight) {
          const scale = Math.min(1, 960 / Math.max(camera.videoWidth, camera.videoHeight));
          canvas.width = Math.round(camera.videoWidth * scale);
          canvas.height = Math.round(camera.videoHeight * scale);
          context.drawImage(camera, 0, 0, canvas.width, canvas.height);
          const jpeg = canvas.toDataURL('image/jpeg', 0.88).split(',')[1];
          if (!jpeg) throw new Error();
          const peer = await read({ kind: 'camera', jpeg });
          if (peer) {
            if (active) callbacks.current.onRead(peer);
            else void stop(peer.id).catch(() => {});
            return;
          }
        }
        if (active) timer = setTimeout(scan, 350);
      } catch {
        if (active) callbacks.current.onError();
      }
    }
    async function start() {
      try {
        await invoke('arm_sync_camera');
        if (!active) return;
        media = await navigator.mediaDevices.getUserMedia({
          video: { facingMode: 'environment' },
          audio: false,
        });
        if (!active) {
          media.getTracks().forEach((track) => track.stop());
          return;
        }
        camera.srcObject = media;
        await camera.play();
        void scan();
      } catch {
        if (active) callbacks.current.onError();
      }
    }
    void start();
    return () => {
      active = false;
      clearTimeout(timer);
      media?.getTracks().forEach((track) => track.stop());
      camera.srcObject = null;
    };
  }, []);
  return (
    <video className="sync-camera" ref={video} muted playsInline aria-label={t('device_scan')} />
  );
}

function Result({ report }: { report: Report | null }) {
  if (!report) return null;
  if (report.error)
    return (
      <p role="alert" className="sync-banner sync-banner--error">
        {t('device_retry')}
      </p>
    );
  if (!report.successes) return null;
  if (report.deferred)
    return (
      <p role="alert" className="sync-banner sync-banner--error">
        {t('device_full', { 0: report.sent, 1: report.deferred })}
      </p>
    );
  return (
    <p role="status" className="sync-banner sync-banner--info">
      {t('device_result', { 0: report.sent, 1: report.added })}
    </p>
  );
}

export function DeviceSync({ busy, canShareSetup }: { busy: boolean; canShareSetup: boolean }) {
  const [includeConfig, setIncludeConfig] = useState(false);
  const [session, setSession] = useState<Host | Peer | null>(null);
  const [report, setReport] = useState<Report | null>(null);
  const [pending, setPending] = useState(false);
  const [mode, setMode] = useState<'idle' | 'camera' | 'paste'>('idle');
  const [notice, setNotice] = useState('');
  const generation = useRef(0);
  const current = useRef<string | null>(null);
  const host = session && 'png' in session ? (session as Host) : null;

  useEffect(
    () => () => {
      generation.current++;
      if (current.current) void stop(current.current).catch(() => {});
    },
    [],
  );

  function show(next: Peer | Host | null) {
    current.current = next?.id ?? null;
    setSession(next);
    setReport(null);
    setMode('idle');
    setNotice('');
  }

  async function change(open?: () => Promise<Peer | Host | null>) {
    const request = ++generation.current;
    setPending(true);
    setNotice('');
    try {
      if (current.current) await stop(current.current);
      if (request !== generation.current) return;
      show(null);
      if (!open) return;
      const next = await open();
      if (request === generation.current) show(next);
      else if (next) await stop(next.id);
    } catch (error) {
      if (request === generation.current) {
        const code = safeError(error).code;
        setNotice(
          code === 'sync_connection'
            ? 'device_network'
            : code === 'conflict'
              ? 'device_self'
              : code === 'invalid_input' || code === 'sync_data' || code === 'restricted'
                ? 'device_invalid'
                : 'device_retry',
        );
      }
    } finally {
      if (request === generation.current) setPending(false);
    }
  }

  function start(ip: string | null = null) {
    void change(() =>
      invoke<Host>('start_device_sync', { ip, includeConfig: canShareSetup && includeConfig }),
    );
  }

  async function review(allow: boolean) {
    if (!host || !report?.setup_code) return;
    setPending(true);
    try {
      await invoke('review_device_setup', { id: host.id, code: report.setup_code, allow });
      setReport(null);
    } catch {
      setNotice('device_retry');
    } finally {
      setPending(false);
    }
  }

  async function perform(peer: Peer, save = false) {
    const request = ++generation.current;
    setPending(true);
    setNotice('');
    try {
      if (save) {
        const saved = await invoke<boolean>('save_sync_qr', { id: peer.id });
        if (saved && request === generation.current && current.current === peer.id)
          setNotice('device_saved');
      } else {
        setReport(null);
        const result = await invoke<Report>('connect_device_sync', { id: peer.id });
        if (request === generation.current && current.current === peer.id) setReport(result);
      }
    } catch (error) {
      if (request !== generation.current || current.current !== peer.id) return;
      const reason = safeError(error);
      if (reason.code === 'sync_certificate' || reason.code === 'not_found') {
        void stop(peer.id).catch(() => {});
        show(null);
        setNotice(reason.code === 'sync_certificate' ? 'device_changed' : 'device_expired');
      } else {
        setNotice(save ? reason.message : 'device_retry');
      }
    } finally {
      if (request === generation.current) setPending(false);
    }
  }

  useEffect(() => {
    if (!session) return;
    const { id } = session;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function refresh() {
      try {
        const result = await invoke<Report | null>('device_sync_status', { id });
        if (!active || current.current !== id) return;
        if (!result) {
          show(null);
          setNotice('device_expired');
          return;
        }
        if (host) setReport(result);
      } catch {
        if (active) setNotice('device_retry');
      }
      if (active) timer = setTimeout(refresh, 1000);
    }
    void refresh();
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [session, host]);

  const seconds = report?.remaining ?? 600;
  const countdown = Math.floor(seconds / 60) + ':' + String(seconds % 60).padStart(2, '0');
  return (
    <div className="sync-overview">
      <div className="sync-overview-band">
        <div className="sync-band-head">
          <strong>{t('device_sync_title')}</strong>
          {(session || mode !== 'idle') && (
            <button type="button" className="secondary-button" onClick={() => void change()}>
              {t(host ? 'device_stop' : mode === 'idle' ? 'close' : 'cancel')}
            </button>
          )}
        </div>
        <p className="sync-muted-note">{t('device_scope')}</p>
        {!session && mode === 'idle' && canShareSetup && (
          <label className="sync-muted-note">
            <input
              type="checkbox"
              checked={includeConfig}
              disabled={pending}
              onChange={(event) => setIncludeConfig(event.target.checked)}
            />{' '}
            {t('device_include_setup')}
          </label>
        )}
        {!session && mode === 'idle' && (
          <div className="sync-device-actions">
            <button
              type="button"
              className="primary-button"
              disabled={busy || pending}
              onClick={() => start()}
            >
              {t('device_start')}
            </button>
            <button
              type="button"
              className="secondary-button"
              disabled={busy || pending}
              onClick={() => {
                setNotice('');
                setMode('camera');
              }}
            >
              {t('device_scan')}
            </button>
            <button
              type="button"
              className="secondary-button"
              disabled={busy || pending}
              onClick={() => void change(() => read({ kind: 'image' }))}
            >
              {t('device_file')}
            </button>
            <button
              type="button"
              className="secondary-button"
              disabled={busy || pending}
              onClick={() => {
                setNotice('');
                setMode('paste');
              }}
            >
              {t('device_paste')}
            </button>
          </div>
        )}
        {mode === 'camera' && (
          <Scanner
            onRead={show}
            onError={() => {
              setMode('idle');
              setNotice('device_camera_error');
            }}
          />
        )}
        {mode === 'paste' && (
          <form
            className="sync-join-input-row"
            onSubmit={(event) => {
              event.preventDefault();
              const text = String(new FormData(event.currentTarget).get('invitation') ?? '');
              void change(() => read({ kind: 'invitation', text }));
            }}
          >
            <input
              name="invitation"
              autoComplete="off"
              type="password"
              placeholder={t('device_paste')}
              aria-label={t('device_paste')}
              maxLength={512}
              required
              autoFocus
            />
            <button className="secondary-button" disabled={pending}>
              {t('device_review')}
            </button>
          </form>
        )}
        {session && (
          <div className={host ? 'sync-device-details' : ''}>
            {host && (
              <img
                draggable={false}
                onContextMenu={(event) => event.preventDefault()}
                alt={t('device_sync_title')}
                src={'data:image/png;base64,' + host.png}
              />
            )}
            <div className="sync-device-info">
              {host && <strong>{t('device_countdown', { 0: countdown })}</strong>}
              <p className="sync-lead">{t(host ? 'device_scan_hint' : 'device_confirm')}</p>
              <bdi>{session.address}</bdi>
              <bdi>
                {t('device_pin', { 0: session.pin.match(/.{4}/g)?.join(' ') ?? session.pin })}
              </bdi>
              {host && host.addresses.length > 1 && (
                <label>
                  {t('device_address')}
                  <select
                    disabled={pending}
                    value={host.address.split(':')[0]}
                    onChange={(event) => start(event.target.value)}
                  >
                    {host.addresses.map((ip) => (
                      <option key={ip}>{ip}</option>
                    ))}
                  </select>
                </label>
              )}
              <p className="sync-muted-note">{t(host ? 'device_privacy' : 'device_lifetime')}</p>
              <button
                type="button"
                className={host ? 'secondary-button' : 'primary-button'}
                disabled={pending || busy}
                onClick={() => void perform(session, !!host)}
              >
                {t(
                  host
                    ? 'device_save'
                    : pending
                      ? 'device_connecting'
                      : report?.successes
                        ? 'device_again'
                        : 'sync_storage_now',
                )}
              </button>
              {host && report?.setup_code && (
                <div role="alert" className="sync-banner">
                  <p>{t('device_check_setup', { 0: report.setup_code })}</p>
                  <div className="sync-device-actions">
                    <button
                      type="button"
                      className="secondary-button"
                      disabled={pending}
                      onClick={() => void review(false)}
                    >
                      {t('device_deny_setup')}
                    </button>
                    <button
                      type="button"
                      className="primary-button"
                      disabled={pending}
                      onClick={() => void review(true)}
                    >
                      {t('device_allow_setup')}
                    </button>
                  </div>
                </div>
              )}
              {host && report?.setup_sent && <p role="status">{t('device_setup_sent')}</p>}
              <Result report={report} />
            </div>
          </div>
        )}
        {notice && (
          <p className="sync-banner" role="status">
            {t(notice)}
          </p>
        )}
      </div>
    </div>
  );
}
