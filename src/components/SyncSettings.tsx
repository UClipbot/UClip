import { invoke, isTauri } from '@tauri-apps/api/core';
import { useEffect, useRef, useState } from 'react';
import type {
  SyncCapacity,
  SyncJoinMode,
  SyncJoinPreview,
  SyncRemoteInput,
  SyncRemoteProgress,
  SyncRemoteSettings,
  SyncRemoteTestResult,
  SyncStatus,
  UpdateSync,
} from '../generated/contracts';
import { formatTimestamp, getLocale, t } from '../i18n';
import { safeError } from '../platform/client';
import { SyncConfigQr } from './SyncConfigQr';

type RemoteKind = 'off' | SyncRemoteInput['kind'];
const USAGE_REFRESH_INTERVAL = 6000;

const PREVIEW_SYNC_STATUS: SyncStatus = {
  paired: true,
  pairingActive: false,
  historyBackupFolder: null,
  lanEnabled: true,
  role: 'host',
  peers: 0,
  lanLastSync: null,
  lanError: null,
  remote: null,
  remoteSyncing: false,
  remoteProgress: null,
  remoteLastSync: null,
  remoteSyncedRecords: null,
  localOnlyRecords: 0,
  capacity: { usedBytes: 0, limitBytes: 2 * 1024 * 1024 * 1024 },
  remoteError: null,
  remoteCleanupWarning: null,
};

function isCloudKind(
  kind: RemoteKind,
): kind is 'google_drive' | 'google_drive_gwscli' | 'one_drive' {
  return kind === 'google_drive' || kind === 'google_drive_gwscli' || kind === 'one_drive';
}

function providerName(kind: SyncRemoteSettings['kind']) {
  switch (kind) {
    case 'webdav':
      return 'WebDAV';
    case 'sftp':
      return 'SFTP';
    case 'google_drive':
      return 'Google Drive';
    case 'google_drive_gwscli':
      return 'Google Drive (gwscli)';
    case 'one_drive':
      return 'OneDrive';
  }
}

function describeRemoteTarget(remote: SyncRemoteSettings) {
  switch (remote.kind) {
    case 'webdav':
      return `WebDAV (${remote.url})`;
    case 'sftp':
      return `SFTP (${remote.host}:${remote.port})`;
    case 'google_drive': {
      const identity = remote.accountLabel ?? remote.accountId;
      const route = remote.proxyUrl
        ? t('sync_route_proxy_0', { 0: remote.proxyUrl })
        : t('sync_route_direct');
      return [
        `Google Drive (${identity})`,
        route,
        remote.tokenInjected ? t('sync_token_injected_badge') : '',
      ]
        .filter(Boolean)
        .join(' · ');
    }
    case 'google_drive_gwscli': {
      const identity = remote.accountLabel ?? remote.accountId;
      const route = remote.proxyUrl
        ? t('sync_route_proxy_0', { 0: remote.proxyUrl })
        : t('sync_route_direct');
      return [`Google Drive (gwscli) (${identity} · ${remote.folderPath})`, route].join(' · ');
    }
    case 'one_drive': {
      const identity = remote.accountLabel ?? `${remote.driveId}/${remote.appRootId}`;
      const route = remote.proxyUrl
        ? t('sync_route_proxy_0', { 0: remote.proxyUrl })
        : t('sync_route_direct');
      return [
        `OneDrive (${identity})`,
        route,
        remote.tokenInjected ? t('sync_token_injected_badge') : '',
      ]
        .filter(Boolean)
        .join(' · ');
    }
  }
}

function formatBytes(bytes: number) {
  const units = ['B', 'KiB', 'MiB', 'GiB'];
  let unit = 0;
  while (bytes >= 1024 && unit < units.length - 1) {
    bytes /= 1024;
    unit++;
  }
  return `${bytes.toLocaleString(getLocale(), { maximumFractionDigits: 2 })} ${units[unit]}`;
}

function remoteProgressLabel(progress: SyncRemoteProgress) {
  switch (progress.stage) {
    case 'queued':
      return t('sync_storage_requested');
    case 'connecting':
      return t('sync_storage_connecting');
    case 'checking':
      return t('sync_storage_checking');
    case 'downloading':
      return t('sync_storage_downloading_0_1', { 0: progress.processed, 1: progress.total });
    case 'uploading':
      return t('sync_storage_uploading_0_1', { 0: progress.processed, 1: progress.total });
    case 'finalizing':
      return t('sync_storage_finalizing');
  }
}

type SyncOperation = () => Promise<void>;

export function SyncSettings({ active }: { active: boolean }) {
  const native = isTauri();
  const [status, setStatus] = useState<SyncStatus | null>(() =>
    native ? null : PREVIEW_SYNC_STATUS,
  );
  const [loadingError, setLoadingError] = useState('');
  const [usageError, setUsageError] = useState('');
  const [busy, setBusy] = useState(false);
  const generation = useRef(0);
  const saving = useRef(false);
  const lastUsageRead = useRef(-Infinity);
  const needsStatus = native && (active || !status);
  const readsUsage = native && active && !!status?.paired;

  useEffect(() => {
    if (!needsStatus || busy) return;
    let running = true;
    let timer: ReturnType<typeof setTimeout>;
    const refresh = async () => {
      const requested = generation.current;
      const current = () => running && !saving.current && requested === generation.current;
      try {
        const next = await invoke<SyncStatus>('sync_status', { includeUsage: false });
        if (current()) {
          setStatus((previous) => ({
            ...next,
            capacity: next.paired ? (previous?.capacity ?? null) : null,
            localOnlyRecords: next.paired ? (previous?.localOnlyRecords ?? null) : null,
          }));
          setLoadingError('');
        }
      } catch (failure) {
        if (current()) setLoadingError(safeError(failure).message);
      }
      if (running && active) timer = setTimeout(refresh, 1200);
    };
    void refresh();
    return () => {
      running = false;
      clearTimeout(timer);
    };
  }, [active, busy, needsStatus]);

  useEffect(() => {
    if (!readsUsage || busy) return;
    let running = true;
    let timer: ReturnType<typeof setTimeout>;
    const refresh = async () => {
      const requested = generation.current;
      const current = () => running && !saving.current && requested === generation.current;
      try {
        const [capacity, localOnlyRecords] =
          await invoke<[SyncCapacity, number]>('sync_history_usage');
        if (current()) {
          lastUsageRead.current = performance.now();
          setStatus((previous) =>
            previous?.paired ? { ...previous, capacity, localOnlyRecords } : previous,
          );
          setUsageError('');
        }
      } catch (failure) {
        if (current()) setUsageError(safeError(failure).message);
      }
      if (running) timer = setTimeout(refresh, USAGE_REFRESH_INTERVAL);
    };
    const delay = USAGE_REFRESH_INTERVAL - (performance.now() - lastUsageRead.current);
    if (delay > 0) timer = setTimeout(refresh, delay);
    else void refresh();
    return () => {
      running = false;
      clearTimeout(timer);
    };
  }, [busy, readsUsage]);

  function acceptUpdatedStatus(next: SyncStatus) {
    if (next.capacity) {
      lastUsageRead.current = performance.now();
      setUsageError('');
    }
    setStatus(next);
  }

  function pairingStarted() {
    setStatus((current) => (current ? { ...current, pairingActive: true } : current));
  }

  async function run(operation: SyncOperation) {
    if (saving.current) return;
    saving.current = true;
    generation.current++;
    setBusy(true);
    try {
      await operation();
    } finally {
      saving.current = false;
      setBusy(false);
    }
  }

  return active ? (
    <SyncSettingsForm
      native={native}
      status={status}
      onStatusUpdated={acceptUpdatedStatus}
      onPairingStarted={pairingStarted}
      loadingError={loadingError}
      usageError={usageError}
      busy={busy}
      run={run}
    />
  ) : null;
}

function SyncSettingsForm({
  native,
  status,
  onStatusUpdated,
  onPairingStarted,
  loadingError,
  usageError,
  busy,
  run,
}: {
  native: boolean;
  status: SyncStatus | null;
  onStatusUpdated: (next: SyncStatus) => void;
  onPairingStarted: () => void;
  loadingError: string;
  usageError: string;
  busy: boolean;
  run: (operation: SyncOperation) => Promise<void>;
}) {
  const [code, setCode] = useState('');
  const [visibleCode, setVisibleCode] = useState('');
  const [pendingJoin, setPendingJoin] = useState<
    (SyncJoinPreview & { qrLanEnabled?: boolean }) | null
  >(null);
  const [qrRevision, setQrRevision] = useState(0);
  const [confirmReplace, setConfirmReplace] = useState(false);
  const [error, setError] = useState('');
  const [historyOverLimit, setHistoryOverLimit] = useState<'create' | 'join' | null>(null);
  const [directoryState, setDirectoryState] = useState<'idle' | 'opening' | 'failed'>('idle');
  const [kindOverride, setKind] = useState<RemoteKind | null>(null);
  const [cloudToken, setCloudToken] = useState('');
  const [gwsFolderPathOverride, setGwsFolderPath] = useState<string | null>(null);
  const [cloudProxyOverride, setCloudProxy] = useState<string | null>(null);
  const [testingCloud, setTestingCloud] = useState(false);
  const [cloudTestResult, setCloudTestResult] = useState<SyncRemoteTestResult | null>(null);
  const [cloudTestError, setCloudTestError] = useState('');
  const [confirmCloudSwitch, setConfirmCloudSwitch] = useState(false);
  const testGeneration = useRef(0);
  const kind = kindOverride ?? status?.remote?.kind ?? 'off';
  const gwsFolderPath =
    gwsFolderPathOverride ??
    (status?.remote?.kind === 'google_drive_gwscli' && kind === 'google_drive_gwscli'
      ? status.remote.folderPath
      : '');
  const cloudProxy =
    cloudProxyOverride ??
    (status?.remote &&
    status.remote.kind === kind &&
    (status.remote.kind === 'google_drive' ||
      status.remote.kind === 'google_drive_gwscli' ||
      status.remote.kind === 'one_drive')
      ? (status.remote.proxyUrl ?? '')
      : '');

  useEffect(() => {
    if (!visibleCode) return;
    const timer = setTimeout(() => setVisibleCode(''), 120_000);
    return () => clearTimeout(timer);
  }, [visibleCode]);

  useEffect(() => {
    if (!status?.pairingActive) setVisibleCode('');
  }, [status?.pairingActive]);

  function invalidateCloudTest() {
    testGeneration.current++;
    setTestingCloud(false);
    setCloudTestResult(null);
    setCloudTestError('');
    setConfirmCloudSwitch(false);
  }

  function selectRemoteKind(nextKind: RemoteKind) {
    setKind(nextKind);
    setCloudToken('');
    setGwsFolderPath(
      status?.remote?.kind === 'google_drive_gwscli' && nextKind === 'google_drive_gwscli'
        ? status.remote.folderPath
        : '',
    );
    setCloudProxy(
      status?.remote &&
        status.remote.kind === nextKind &&
        (status.remote.kind === 'google_drive' ||
          status.remote.kind === 'google_drive_gwscli' ||
          status.remote.kind === 'one_drive')
        ? (status.remote.proxyUrl ?? '')
        : '',
    );
    invalidateCloudTest();
  }

  const perform = (operation: SyncOperation, request?: UpdateSync) =>
    run(async () => {
      setError('');
      try {
        await operation();
      } catch (failure) {
        const reason = safeError(failure);
        const merge = request?.action === 'finish_join' && request.mode === 'merge';
        if (request?.action === 'remote' && reason.code === 'sync_remote_target_changed') {
          invalidateCloudTest();
          setCloudTestError(reason.message);
        } else if ((request?.action === 'create' || merge) && reason.code === 'limit_exceeded') {
          setHistoryOverLimit(merge ? 'join' : 'create');
          setError('sync_existing_history_over_limit');
        } else if (request?.action === 'finish_join' && reason.code === 'sync_authentication') {
          setPendingJoin(null);
          setConfirmReplace(false);
          setError(
            pendingJoin?.qrLanEnabled !== undefined ? 'sync_qr_expired' : 'sync_pairing_failed',
          );
        } else {
          setError(reason.message);
        }
      }
    });

  const update = (request: UpdateSync) =>
    perform(async () => {
      if (!native) {
        setError('sync_cloud_browser_preview');
        return;
      }
      const next = await invoke<SyncStatus>('update_sync', { request });
      onStatusUpdated(next);
      if (request.action === 'finish_join' || request.action === 'cancel_join') {
        setPendingJoin(null);
        setConfirmReplace(false);
        setHistoryOverLimit(null);
      }
      if (request.action === 'finish_join') {
        setCode('');
        setKind(null);
      }
      if (request.action === 'remote' || request.action === 'lan')
        setQrRevision((value) => value + 1);
      if (request.action === 'remote') {
        setKind(null);
        setCloudToken('');
        setGwsFolderPath(null);
        setCloudProxy(null);
        invalidateCloudTest();
      }
      if (
        request.action === 'stop_pairing' ||
        request.action === 'lan' ||
        request.action === 'remote'
      ) {
        setVisibleCode('');
      }
    }, request);

  function buildCloudPayload(
    cloudKind: 'google_drive' | 'google_drive_gwscli' | 'one_drive',
  ): SyncRemoteInput {
    const proxyUrl = cloudProxy.trim() || null;
    if (cloudKind === 'google_drive_gwscli') {
      return {
        kind: cloudKind,
        folderPath: gwsFolderPath.trim(),
        proxyUrl,
      };
    }
    return {
      kind: cloudKind,
      accessToken: cloudToken.trim() || null,
      proxyUrl,
    };
  }

  async function testCloudConnection() {
    if (!isCloudKind(kind) || busy || testingCloud) return;
    if (kind === 'google_drive_gwscli' && !gwsFolderPath.trim()) return;
    const requested = ++testGeneration.current;
    setError('');
    setCloudTestError('');
    setCloudTestResult(null);
    setConfirmCloudSwitch(false);
    if (!native) {
      const proxyUrl = cloudProxy.trim() || null;
      const simulatedRemote: SyncRemoteSettings =
        kind === 'google_drive'
          ? {
              kind: 'google_drive',
              accountId: 'preview-account',
              accountLabel: 'preview@example.test',
              proxyUrl,
              tokenInjected: false,
            }
          : kind === 'google_drive_gwscli'
            ? {
                kind: 'google_drive_gwscli',
                accountId: 'preview@example.test',
                accountLabel: 'preview@example.test',
                folderPath: gwsFolderPath.trim() || 'UClip/Sync',
                folderId: null,
                proxyUrl,
              }
            : {
                kind: 'one_drive',
                driveId: 'preview-drive',
                appRootId: 'preview-approot',
                accountLabel: 'OneDrive Preview',
                proxyUrl,
                tokenInjected: false,
              };
      setCloudTestResult({
        remote: simulatedRemote,
        archiveState: 'empty',
        manifestCount: 0,
        recordCount: 0,
        replacingTarget: !!status?.remote,
        sameTarget: false,
      });
      return;
    }
    setTestingCloud(true);
    try {
      const payload = buildCloudPayload(kind);
      const result = await invoke<SyncRemoteTestResult>('test_sync_remote', { remote: payload });
      if (requested === testGeneration.current) {
        setCloudTestResult(result);
        setCloudTestError('');
      }
    } catch (failure) {
      if (requested === testGeneration.current) {
        setCloudTestResult(null);
        setCloudTestError(safeError(failure).message);
      }
    } finally {
      if (requested === testGeneration.current) {
        setTestingCloud(false);
      }
    }
  }

  function commitCloudRemote() {
    if (!isCloudKind(kind) || !cloudTestResult) return;
    if (cloudTestResult.replacingTarget && !confirmCloudSwitch) {
      setConfirmCloudSwitch(true);
      return;
    }
    const payload = buildCloudPayload(kind);
    if (payload.kind === 'google_drive_gwscli') {
      const tested = cloudTestResult.remote;
      if (tested.kind !== 'google_drive_gwscli') return;
      payload.testedTarget = { accountId: tested.accountId, folderId: tested.folderId };
    }
    void update({ action: 'remote', remote: payload });
  }

  function generatePairingCode() {
    return perform(async () => {
      if (!native) {
        setError('sync_cloud_browser_preview');
        return;
      }
      try {
        const nextCode = await invoke<string>('sync_pairing_code');
        onPairingStarted();
        setVisibleCode(nextCode);
      } catch (failure) {
        if (safeError(failure).code !== 'sync_connection') throw failure;
        setError('sync_pairing_start_failed');
      }
    });
  }

  function prepareJoin() {
    return perform(async () => {
      if (!native) {
        setError('sync_cloud_browser_preview');
        return;
      }
      try {
        const verified = await invoke<SyncJoinPreview>('prepare_sync_join', { code: code.trim() });
        setPendingJoin(verified);
        setHistoryOverLimit(null);
        setCode('');
      } catch (failure) {
        const reason = safeError(failure);
        if (reason.code === 'sync_authentication' || reason.code === 'sync_connection') {
          setError('sync_pairing_failed');
          return;
        }
        throw failure;
      }
    });
  }

  function finishJoin(mode: SyncJoinMode) {
    if (pendingJoin) void update({ action: 'finish_join', id: pendingJoin.id, mode });
  }

  async function openDataDirectory() {
    if (!native) return;
    setDirectoryState('opening');
    try {
      await invoke('open_data_directory');
      setDirectoryState('idle');
    } catch {
      setDirectoryState('failed');
    }
  }

  const remote = status?.remote;
  const capacity = status?.capacity;
  const progress = status?.remoteProgress;
  const countedProgress = progress && 'total' in progress ? progress : null;
  const pairingError = error === 'sync_pairing_start_failed';
  const settingsError = (pairingError ? '' : error) || loadingError || (capacity ? usageError : '');
  const lanError = status?.lanError;
  const lanErrorMessage =
    lanError &&
    t(
      lanError.code === 'sync_connection'
        ? 'sync_lan_connection_failed'
        : safeError(lanError).message,
    );
  const roleMessage = {
    off: 'sync_lan_off',
    discovering: 'sync_lan_discovering',
    host: 'sync_lan_host',
    client: 'sync_lan_client',
  } as const;
  const lastSync = (value: string | null) =>
    value && t('sync_last_0', { 0: formatTimestamp(Number(value) * 1000) });

  return (
    <section className="settings-section sync-settings" aria-labelledby="sync-heading">
      <h3 id="sync-heading">{t('sync_settings')}</h3>
      {!native && (
        <p className="settings-feedback" role="status">
          {t('sync_cloud_browser_preview')}
        </p>
      )}
      <button
        type="button"
        className="secondary-button"
        disabled={!native || directoryState === 'opening'}
        onClick={() => void openDataDirectory()}
      >
        {t('sync_open_data_directory')}
      </button>
      {directoryState === 'failed' && (
        <p className="settings-feedback" role="alert">
          {t('sync_open_data_directory_failed')}
        </p>
      )}
      {settingsError && (
        <p className="settings-feedback" role="alert">
          {t(settingsError)}
        </p>
      )}
      {!status && !loadingError && <p role="status">{t('sync_loading')}</p>}
      {status?.historyBackupFolder && (
        <p className="settings-feedback" role="status">
          {t('sync_history_backup_saved_0', { 0: status.historyBackupFolder })}
        </p>
      )}
      {status?.paired && (
        <div className="sync-capacity">
          <span
            id="sync-capacity-label"
            className="settings-feedback"
            role={!capacity && usageError ? 'alert' : undefined}
          >
            {capacity
              ? t('sync_history_usage_0_1', {
                  0: formatBytes(capacity.usedBytes),
                  1: formatBytes(capacity.limitBytes),
                })
              : t(usageError || 'sync_history_usage_loading')}
          </span>
          <meter
            aria-labelledby="sync-capacity-label"
            aria-hidden={!capacity}
            value={capacity?.usedBytes ?? 0}
            max={capacity?.limitBytes ?? 1}
          />
        </div>
      )}
      {status && !status.paired && (
        <>
          {pendingJoin?.qrLanEnabled === undefined && <p>{t('sync_share_history')}</p>}
          {!pendingJoin && (
            <button
              className="secondary-button"
              disabled={busy}
              onClick={() => void update({ action: 'create' })}
            >
              {t('sync_create_group')}
            </button>
          )}
          {!pendingJoin && historyOverLimit === 'create' && (
            <div>
              <p>{t('sync_create_from_now_description')}</p>
              <button
                className="secondary-button"
                disabled={busy}
                onClick={() => void update({ action: 'create_from_now' })}
              >
                {t('sync_create_from_now')}
              </button>
            </div>
          )}
          {!pendingJoin ? (
            <form
              className="new-form sync-form"
              onSubmit={(event) => {
                event.preventDefault();
                void prepareJoin();
              }}
            >
              <label htmlFor="sync-join-code">{t('sync_pairing_code')}</label>
              <input
                id="sync-join-code"
                type="password"
                value={code}
                maxLength={64}
                autoComplete="off"
                onChange={(event) => setCode(event.target.value)}
                spellCheck={false}
                required
              />
              <button className="secondary-button" disabled={busy || !code.trim()}>
                {t('sync_verify_pairing_code')}
              </button>
            </form>
          ) : (
            <div className="new-form sync-form" role="group" aria-label={t('sync_join_group')}>
              {pendingJoin.qrLanEnabled !== undefined ? (
                <div role="status">
                  <p>{t('sync_qr_review')}</p>
                  <p className="settings-feedback">
                    {t(pendingJoin.qrLanEnabled ? 'sync_qr_lan_on' : 'sync_lan_off')}
                    <br />
                    {pendingJoin.remote
                      ? t('sync_qr_storage_0', { 0: describeRemoteTarget(pendingJoin.remote) })
                      : t('sync_active_storage_none')}
                    {pendingJoin.remote?.kind === 'sftp' && (
                      <>
                        <br />
                        {t('sync_sftp_directory')} · <bdi>{pendingJoin.remote.directory}</bdi>
                        <br />
                        {t('sync_sftp_fingerprint')} · <bdi>{pendingJoin.remote.hostKey}</bdi>
                      </>
                    )}
                    {(pendingJoin.remote?.kind === 'webdav' ||
                      pendingJoin.remote?.kind === 'sftp') &&
                      pendingJoin.remote.username && (
                        <>
                          <br />
                          {t('sync_storage_user')} · <bdi>{pendingJoin.remote.username}</bdi>
                        </>
                      )}
                  </p>
                </div>
              ) : (
                <p role="status">
                  {pendingJoin.remote
                    ? t('sync_pairing_verified_storage_0', {
                        0: providerName(pendingJoin.remote.kind),
                      })
                    : t(
                        pendingJoin.verifiedOnLan
                          ? 'sync_pairing_verified'
                          : 'sync_group_key_ready',
                      )}
                </p>
              )}
              {confirmReplace ? (
                <>
                  <p>{t('sync_replace_local_description')}</p>
                  <button
                    className="secondary-button destructive"
                    disabled={busy}
                    onClick={() => finishJoin('replace')}
                  >
                    {t('sync_confirm_replace_local')}
                  </button>
                  <button
                    className="secondary-button"
                    disabled={busy}
                    onClick={() => setConfirmReplace(false)}
                  >
                    {t('cancel')}
                  </button>
                </>
              ) : (
                <>
                  <button
                    className="secondary-button"
                    disabled={busy}
                    onClick={() => finishJoin('merge')}
                  >
                    {t('sync_merge_local')}
                  </button>
                  {pendingJoin.verifiedOnLan && (
                    <button
                      className="secondary-button"
                      disabled={busy}
                      onClick={() => setConfirmReplace(true)}
                    >
                      {t('sync_replace_local')}
                    </button>
                  )}
                  {historyOverLimit === 'join' && (
                    <>
                      <p>{t('sync_create_from_now_description')}</p>
                      <button
                        className="secondary-button"
                        disabled={busy}
                        onClick={() => finishJoin('new_records')}
                      >
                        {t('sync_join_from_now')}
                      </button>
                    </>
                  )}
                  <button
                    className="secondary-button"
                    disabled={busy}
                    onClick={() => void update({ action: 'cancel_join', id: pendingJoin.id })}
                  >
                    {t('cancel')}
                  </button>
                </>
              )}
            </div>
          )}
        </>
      )}
      {status && native && !status.paired && !pendingJoin && (
        <SyncConfigQr
          busy={busy}
          run={run}
          onPreview={(preview, qrLanEnabled) => {
            setPendingJoin({ ...preview, qrLanEnabled });
            setConfirmReplace(false);
            setHistoryOverLimit(null);
            setCode('');
            setError('');
          }}
        />
      )}
      {status?.paired && (
        <>
          <label className="setting-row">
            {t('sync_lan_enabled')}
            <input
              type="checkbox"
              checked={status.lanEnabled}
              disabled={busy}
              onChange={(event) => void update({ action: 'lan', enabled: event.target.checked })}
            />
          </label>
          <p className="settings-feedback" role="status">
            {status.role === 'discovering' && lanError?.code === 'sync_connection'
              ? t('sync_lan_start_failed')
              : [
                  t(roleMessage[status.role], { 0: status.peers }),
                  lanErrorMessage,
                  lastSync(status.lanLastSync),
                ]
                  .filter(Boolean)
                  .join(' · ')}
          </p>
          <button
            className="secondary-button"
            disabled={busy || !status.lanEnabled}
            onClick={() => {
              if (status.pairingActive) void update({ action: 'stop_pairing' });
              else void generatePairingCode();
            }}
          >
            {t(status.pairingActive ? 'sync_hide_code' : 'sync_show_code')}
          </button>
          {pairingError && (
            <p className="settings-feedback" role="alert">
              {t('sync_pairing_start_failed')}
            </p>
          )}
          {status.pairingActive && visibleCode && (
            <div className="new-form sync-form">
              <label htmlFor="sync-show-code">{t('sync_pairing_code')}</label>
              <input
                id="sync-show-code"
                type="text"
                value={visibleCode}
                readOnly
                onFocus={(event) => event.target.select()}
                spellCheck={false}
                autoComplete="off"
              />
              <p className="settings-feedback">{t('sync_code_privacy')}</p>
            </div>
          )}

          {native && <SyncConfigQr key={qrRevision} busy={busy} run={run} />}
          <h3>{t('sync_remote_settings')}</h3>
          <p className="settings-feedback" role="status">
            {remote
              ? t('sync_active_storage_0', { 0: describeRemoteTarget(remote) })
              : t('sync_active_storage_none')}
          </p>
          <label className="setting-row" htmlFor="sync-storage-type">
            {t('sync_storage_type')}
            <select
              id="sync-storage-type"
              value={kind}
              disabled={busy || testingCloud}
              onChange={(event) => selectRemoteKind(event.target.value as RemoteKind)}
            >
              <option value="off">{t('sync_storage_off')}</option>
              <option value="webdav">WebDAV</option>
              <option value="sftp">SFTP</option>
              <option value="google_drive">Google Drive</option>
              <option value="google_drive_gwscli">Google Drive (gwscli)</option>
              <option value="one_drive">OneDrive</option>
            </select>
          </label>
          <form
            key={kind}
            className="new-form sync-form"
            onSubmit={(event) => {
              event.preventDefault();
              if (isCloudKind(kind)) {
                if (busy || testingCloud) return;
                if (!cloudTestResult) {
                  void testCloudConnection();
                } else {
                  commitCloudRemote();
                }
                return;
              }
              const form = new FormData(event.currentTarget);
              const read = (name: string) => String(form.get(name) ?? '');
              let next: SyncRemoteInput | null = null;
              if (kind === 'webdav') {
                next = {
                  kind,
                  url: read('url').trim(),
                  username: read('username'),
                  password: read('password'),
                };
              } else if (kind === 'sftp') {
                next = {
                  kind,
                  host: read('host').trim(),
                  port: Number(read('port')),
                  directory: read('directory').trim(),
                  username: read('username'),
                  password: read('password'),
                  hostKey: read('hostKey').trim(),
                };
              }
              const password =
                event.currentTarget.querySelector<HTMLInputElement>('input[type=password]');
              if (password) password.value = '';
              void update({ action: 'remote', remote: next });
            }}
          >
            {kind === 'webdav' && (
              <>
                <label htmlFor="sync-dav-url">{t('sync_dav_url')}</label>
                <input
                  id="sync-dav-url"
                  aria-describedby="sync-dav-folder-hint"
                  name="url"
                  type="url"
                  defaultValue={remote?.kind === kind ? remote.url : ''}
                  maxLength={2048}
                  required
                />
                <p id="sync-dav-folder-hint" className="settings-feedback">
                  {t('sync_dav_folder_hint')}
                </p>
              </>
            )}
            {kind === 'sftp' && (
              <>
                <label htmlFor="sync-sftp-host">{t('sync_sftp_host')}</label>
                <input
                  id="sync-sftp-host"
                  name="host"
                  defaultValue={remote?.kind === kind ? remote.host : ''}
                  maxLength={253}
                  required
                />
                <label htmlFor="sync-sftp-port">{t('sync_sftp_port')}</label>
                <input
                  id="sync-sftp-port"
                  name="port"
                  type="number"
                  min={1}
                  max={65535}
                  defaultValue={remote?.kind === kind ? remote.port : 22}
                  required
                />
                <label htmlFor="sync-sftp-folder">{t('sync_sftp_directory')}</label>
                <input
                  id="sync-sftp-folder"
                  name="directory"
                  defaultValue={remote?.kind === kind ? remote.directory : ''}
                  maxLength={2048}
                  required
                />
                <label htmlFor="sync-sftp-key">{t('sync_sftp_fingerprint')}</label>
                <input
                  id="sync-sftp-key"
                  name="hostKey"
                  placeholder="SHA256:…"
                  maxLength={52}
                  defaultValue={remote?.kind === kind ? remote.hostKey : ''}
                  required
                />
              </>
            )}
            {(kind === 'webdav' || kind === 'sftp') && (
              <>
                <label htmlFor="sync-user">{t('sync_storage_user')}</label>
                <input
                  id="sync-user"
                  name="username"
                  autoComplete="username"
                  maxLength={256}
                  defaultValue={remote?.kind === kind ? remote.username : ''}
                  required={kind === 'sftp'}
                />
                <label htmlFor="sync-password">{t('sync_storage_password')}</label>
                <input
                  id="sync-password"
                  name="password"
                  type="password"
                  autoComplete="off"
                  maxLength={2048}
                  required={kind === 'sftp'}
                />
              </>
            )}
            {isCloudKind(kind) && (
              <>
                {kind === 'google_drive_gwscli' ? (
                  <>
                    <label htmlFor="sync-gwscli-folder-path">{t('sync_gwscli_folder_path')}</label>
                    <input
                      id="sync-gwscli-folder-path"
                      aria-describedby="sync-gwscli-folder-hint"
                      name="folderPath"
                      type="text"
                      placeholder="UClip/Sync"
                      value={gwsFolderPath}
                      onChange={(event) => {
                        setGwsFolderPath(event.target.value);
                        invalidateCloudTest();
                      }}
                      autoComplete="off"
                      spellCheck={false}
                      maxLength={512}
                      required
                    />
                    <p id="sync-gwscli-folder-hint" className="settings-feedback">
                      {t('sync_gwscli_folder_hint')}
                    </p>
                  </>
                ) : (
                  <>
                    <label htmlFor="sync-cloud-token">{t('sync_cloud_access_token')}</label>
                    <input
                      id="sync-cloud-token"
                      aria-describedby="sync-cloud-token-hint"
                      name="accessToken"
                      type="password"
                      value={cloudToken}
                      onChange={(event) => {
                        setCloudToken(event.target.value);
                        invalidateCloudTest();
                      }}
                      autoComplete="off"
                      spellCheck={false}
                      maxLength={8192}
                    />
                    <p id="sync-cloud-token-hint" className="settings-feedback">
                      {t(
                        kind === 'google_drive'
                          ? 'sync_cloud_token_hint_google'
                          : 'sync_cloud_token_hint_onedrive',
                      )}
                    </p>
                  </>
                )}
                <label htmlFor="sync-cloud-proxy">{t('sync_cloud_proxy_url')}</label>
                <input
                  id="sync-cloud-proxy"
                  aria-describedby="sync-cloud-proxy-hint"
                  name="proxyUrl"
                  type="url"
                  placeholder="http://127.0.0.1:8080"
                  value={cloudProxy}
                  onChange={(event) => {
                    setCloudProxy(event.target.value);
                    invalidateCloudTest();
                  }}
                  autoComplete="off"
                  spellCheck={false}
                  maxLength={256}
                />
                <p id="sync-cloud-proxy-hint" className="settings-feedback">
                  {t('sync_cloud_proxy_hint')}
                </p>
                {testingCloud && (
                  <p className="settings-feedback" role="status">
                    {t('sync_cloud_testing')}
                  </p>
                )}
                {cloudTestError && (
                  <p className="settings-feedback" role="alert">
                    {t(cloudTestError)}
                  </p>
                )}
                {cloudTestResult && (
                  <p className="settings-feedback" role="status">
                    {cloudTestResult.archiveState === 'existing'
                      ? t('sync_cloud_test_existing_0_1', {
                          0: describeRemoteTarget(cloudTestResult.remote),
                          1: cloudTestResult.recordCount,
                        })
                      : t('sync_cloud_test_empty_0', {
                          0: describeRemoteTarget(cloudTestResult.remote),
                        })}
                  </p>
                )}
                {!testingCloud && !cloudTestResult && !cloudTestError && (
                  <p className="settings-feedback">{t('sync_cloud_test_required')}</p>
                )}
                {confirmCloudSwitch && cloudTestResult && remote && (
                  <p className="settings-feedback" role="alert">
                    {t('sync_cloud_switch_confirm_0_1', {
                      0: describeRemoteTarget(remote),
                      1: describeRemoteTarget(cloudTestResult.remote),
                    })}
                  </p>
                )}
                <div className="sync-form-actions">
                  <button
                    type="button"
                    className="secondary-button"
                    disabled={
                      busy ||
                      testingCloud ||
                      (kind === 'google_drive_gwscli' && !gwsFolderPath.trim())
                    }
                    onClick={() => void testCloudConnection()}
                  >
                    {t('sync_cloud_test')}
                  </button>
                  <button
                    type="submit"
                    className="secondary-button"
                    disabled={busy || testingCloud || !cloudTestResult}
                  >
                    {t(
                      confirmCloudSwitch
                        ? 'sync_cloud_confirm_enable'
                        : cloudTestResult?.sameTarget
                          ? 'sync_cloud_renew_enable'
                          : 'sync_save_storage',
                    )}
                  </button>
                  {confirmCloudSwitch && (
                    <button
                      type="button"
                      className="secondary-button"
                      disabled={busy}
                      onClick={() => setConfirmCloudSwitch(false)}
                    >
                      {t('cancel')}
                    </button>
                  )}
                </div>
              </>
            )}
            {!isCloudKind(kind) && (
              <button className="secondary-button" disabled={busy || (kind === 'off' && !remote)}>
                {t('sync_save_storage')}
              </button>
            )}
          </form>
          {remote && (
            <>
              <button
                className="secondary-button"
                disabled={busy || status.remoteSyncing}
                onClick={() => void update({ action: 'sync_remote_now' })}
              >
                {t('sync_storage_now')}
              </button>
              <p id="sync-storage-progress-label" className="settings-feedback" role="status">
                {progress
                  ? remoteProgressLabel(progress)
                  : status.remoteError
                    ? t(safeError(status.remoteError).message)
                    : status.remoteSyncedRecords === null
                      ? t('sync_storage_pending')
                      : t('sync_storage_confirmed_0', { 0: status.remoteSyncedRecords })}
              </p>
              {progress && (
                <progress
                  className="sync-progress"
                  aria-labelledby="sync-storage-progress-label"
                  value={countedProgress?.processed}
                  max={countedProgress?.total}
                />
              )}
              {status.remoteCleanupWarning &&
                status.remoteCleanupWarning.code !== status.remoteError?.code && (
                  <p className="settings-feedback" role="status">
                    {t(safeError(status.remoteCleanupWarning).message)}
                  </p>
                )}
              {status.remoteLastSync && (
                <p className="settings-feedback">
                  {lastSync(status.remoteLastSync)}
                  {(progress || status.remoteError) && status.remoteSyncedRecords !== null
                    ? ` · ${t('sync_storage_confirmed_0', { 0: status.remoteSyncedRecords })}`
                    : ''}
                </p>
              )}
            </>
          )}
          {!!status.localOnlyRecords && (
            <p className="settings-feedback">
              {t('sync_existing_history_local_only_0', { 0: status.localOnlyRecords })}
            </p>
          )}
        </>
      )}
    </section>
  );
}
