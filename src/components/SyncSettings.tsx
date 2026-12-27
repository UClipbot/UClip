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
import { useDavCertificate } from '../platform/davCertificate';
import { DavCertificateField } from './DavCertificateField';
import { SyncConfigQr } from './SyncConfigQr';
import './syncSettings.css';

type RemoteKind = 'off' | SyncRemoteInput['kind'];
const USAGE_REFRESH_INTERVAL = 6000;

const PREVIEW_SYNC_STATUS: SyncStatus = {
  paired: true,
  groupId: null,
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
  remotePartial: null,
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
  const davCertificate = useDavCertificate(status?.remote);
  const [cloudToken, setCloudToken] = useState('');
  const [gwsFolderPathOverride, setGwsFolderPath] = useState<string | null>(null);
  const [cloudProxyOverride, setCloudProxy] = useState<string | null>(null);
  const [testingCloud, setTestingCloud] = useState(false);
  const [cloudTestResult, setCloudTestResult] = useState<SyncRemoteTestResult | null>(null);
  const [cloudTestError, setCloudTestError] = useState('');
  const [confirmCloudSwitch, setConfirmCloudSwitch] = useState(false);
  const [showJoinGroup, setShowJoinGroup] = useState(false);
  const [storageEditorOpen, setStorageEditorOpen] = useState(false);
  const [partialDetailsOpen, setPartialDetailsOpen] = useState(false);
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

  useEffect(() => {
    if (!status?.remotePartial && !status?.remoteSyncing) setPartialDetailsOpen(false);
  }, [status?.remotePartial, status?.remoteSyncing]);

  function invalidateCloudTest() {
    testGeneration.current++;
    setTestingCloud(false);
    setCloudTestResult(null);
    setCloudTestError('');
    setConfirmCloudSwitch(false);
  }

  function selectRemoteKind(nextKind: RemoteKind) {
    davCertificate.reset();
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
        const joining = request?.action === 'finish_join' || request?.action === 'switch_group';
        const merge = joining && request.mode === 'merge';
        if (request?.action === 'remote' && reason.code === 'sync_remote_target_changed') {
          invalidateCloudTest();
          setCloudTestError(reason.message);
        } else if ((request?.action === 'create' || merge) && reason.code === 'limit_exceeded') {
          setHistoryOverLimit(merge ? 'join' : 'create');
          setError('sync_existing_history_over_limit');
        } else if (joining && reason.code === 'sync_authentication') {
          setPendingJoin(null);
          setConfirmReplace(false);
          setError(
            pendingJoin?.qrLanEnabled !== undefined ? 'sync_qr_expired' : 'sync_preview_expired',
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
      const joined = request.action === 'finish_join' || request.action === 'switch_group';
      if (joined || request.action === 'cancel_join') {
        setShowJoinGroup(false);
        setPendingJoin(null);
        setConfirmReplace(false);
        setHistoryOverLimit(null);
      }
      if (joined || request.action === 'create' || request.action === 'create_from_now') {
        setCode('');
        setHistoryOverLimit(null);
      }
      if (joined || request.action === 'remote' || request.action === 'lan')
        setQrRevision((value) => value + 1);
      if (joined || request.action === 'remote') {
        setStorageEditorOpen(false);
        setPartialDetailsOpen(false);
        davCertificate.reset();
        setKind(null);
        setCloudToken('');
        setGwsFolderPath(null);
        setCloudProxy(null);
        invalidateCloudTest();
      }
      if (
        joined ||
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
      const input = code.trim();
      if (!/^(?:[0-9]{8}|uclip1-[A-Za-z0-9_-]{43})$/.test(input)) {
        setError('sync_invalid_join_code');
        return;
      }
      try {
        const verified = await invoke<SyncJoinPreview>('prepare_sync_join', { code: input });
        setPendingJoin(verified);
        setHistoryOverLimit(null);
        setCode('');
      } catch (failure) {
        const reason = safeError(failure);
        if (reason.code === 'conflict') {
          setError('sync_group_conflict');
          return;
        }
        if (reason.code === 'invalid_input') {
          setError('sync_invalid_join_code');
          return;
        }
        if (reason.code === 'sync_authentication' || reason.code === 'sync_connection') {
          setError('sync_pairing_failed');
          return;
        }
        throw failure;
      }
    });
  }

  function finishJoin(mode: SyncJoinMode) {
    if (pendingJoin) {
      void update({
        action: status?.paired ? 'switch_group' : 'finish_join',
        id: pendingJoin.id,
        mode,
      });
    }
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
  const remotePartial = status?.remotePartial ?? null;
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
  const isSwitchingGroup = !!status?.paired;
  const joinPanelOpen = showJoinGroup || !!pendingJoin;
  const currentGroupId = status?.groupId;
  const pendingGroupId = pendingJoin?.groupId;
  const hasLocalRemote = isSwitchingGroup && !!remote;

  const renderPreviewDetails = (preview: SyncJoinPreview & { qrLanEnabled?: boolean }) => {
    const target = preview.remote;
    const storageLine = target
      ? hasLocalRemote
        ? t('sync_switch_storage_kept_0', { 0: describeRemoteTarget(target) })
        : preview.qrLanEnabled !== undefined
          ? t('sync_qr_storage_0', { 0: describeRemoteTarget(target) })
          : t('sync_join_storage_copy_0', { 0: describeRemoteTarget(target) })
      : t('sync_active_storage_none');
    const hasExtraFields =
      target?.kind === 'sftp' ||
      (target?.kind === 'webdav' && (!!target.username || !!target.trustedCertificatePem));

    return (
      <div className="sync-preview-details" role="status">
        {preview.qrLanEnabled !== undefined ? (
          <p>{t('sync_qr_review')}</p>
        ) : (
          !isSwitchingGroup && (
            <p>
              {target
                ? t('sync_pairing_verified_storage_0', { 0: providerName(target.kind) })
                : t(preview.verifiedOnLan ? 'sync_pairing_verified' : 'sync_group_key_ready')}
            </p>
          )
        )}
        {preview.qrLanEnabled !== undefined && (
          <p className="settings-feedback">
            {t(preview.qrLanEnabled ? 'sync_qr_lan_on' : 'sync_lan_off')}
          </p>
        )}
        {(target || preview.qrLanEnabled !== undefined || isSwitchingGroup) && (
          <p className="settings-feedback">{storageLine}</p>
        )}
        {hasExtraFields && target && (
          <dl className="sync-preview-kv">
            {target.kind === 'sftp' && (
              <>
                <div className="sync-preview-kv-row">
                  <dt>{t('sync_sftp_directory')}</dt>
                  <dd>
                    <bdi>{target.directory}</bdi>
                  </dd>
                </div>
                <div className="sync-preview-kv-row">
                  <dt>{t('sync_sftp_fingerprint')}</dt>
                  <dd>
                    <bdi>{target.hostKey}</bdi>
                  </dd>
                </div>
              </>
            )}
            {(target.kind === 'webdav' || target.kind === 'sftp') && target.username && (
              <div className="sync-preview-kv-row">
                <dt>{t('sync_storage_user')}</dt>
                <dd>
                  <bdi>{target.username}</bdi>
                </dd>
              </div>
            )}
            {target.kind === 'webdav' && target.trustedCertificatePem && (
              <div className="sync-preview-kv-row">
                <dt>{t('sync_dav_trust_cert')}</dt>
                <dd>{t('sync_dav_cert_label')}</dd>
              </div>
            )}
          </dl>
        )}
      </div>
    );
  };

  const renderJoinPanel = () => (
    <div
      id={isSwitchingGroup ? 'sync-switch-group-panel' : undefined}
      className={isSwitchingGroup ? 'sync-join-panel' : 'sync-join-panel sync-join-panel--primary'}
    >
      <div className="sync-join-head">
        <h4 className="sync-join-title">
          {t(
            pendingJoin
              ? isSwitchingGroup
                ? 'sync_confirm_switch_title'
                : 'sync_confirm_join_title'
              : isSwitchingGroup
                ? 'sync_switch_group_title'
                : 'sync_join_existing_title',
          )}
        </h4>
        {isSwitchingGroup && !pendingJoin && (
          <button
            type="button"
            className="secondary-button sync-compact-btn"
            disabled={busy}
            onClick={() => {
              setShowJoinGroup(false);
              setCode('');
              setError('');
            }}
          >
            {t('sync_close_join_group')}
          </button>
        )}
      </div>

      {!pendingJoin ? (
        <>
          <p className="sync-lead">{t('sync_same_webdav_hint')}</p>
          <ul className="sync-methods-list" aria-label={t('sync_join_methods_label')}>
            <li>{t('sync_join_method_lan')}</li>
            <li>{t('sync_join_method_key')}</li>
            <li>{t('sync_join_method_qr')}</li>
          </ul>
          <form
            className="new-form sync-form"
            onSubmit={(event) => {
              event.preventDefault();
              void prepareJoin();
            }}
          >
            <label htmlFor="sync-join-code">{t('sync_join_code_label')}</label>
            <div className="sync-join-input-row">
              <input
                id="sync-join-code"
                disabled={busy}
                autoFocus={isSwitchingGroup}
                type="password"
                value={code}
                maxLength={64}
                autoComplete="off"
                placeholder={t('sync_join_code_placeholder')}
                onChange={(event) => setCode(event.target.value)}
                spellCheck={false}
                required
              />
              <button type="submit" className="primary-button" disabled={busy || !code.trim()}>
                {t('sync_verify_pairing_code')}
              </button>
            </div>
          </form>
          {native && (
            <div className="sync-join-qr-row">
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
            </div>
          )}
        </>
      ) : (
        <div
          className="sync-confirm-box"
          role="group"
          aria-label={t(isSwitchingGroup ? 'sync_confirm_switch_title' : 'sync_join_group')}
        >
          {(isSwitchingGroup || pendingGroupId) && (
            <div className="sync-group-diff">
              {isSwitchingGroup && (
                <>
                  <div className="sync-group-diff-item">
                    <span className="sync-group-id-caption">{t('sync_group_current')}</span>
                    <span className="sync-group-id">
                      <bdi>{currentGroupId ?? t('sync_group_id_pending')}</bdi>
                    </span>
                  </div>
                  <span className="sync-group-diff-arrow" aria-hidden="true">
                    →
                  </span>
                </>
              )}
              <div className="sync-group-diff-item">
                <span className="sync-group-id-caption">{t('sync_group_target')}</span>
                <span className="sync-group-id sync-group-id--target">
                  <bdi>{pendingGroupId ?? t('sync_group_id_pending')}</bdi>
                </span>
              </div>
            </div>
          )}

          {renderPreviewDetails(pendingJoin)}

          {isSwitchingGroup ? (
            <>
              <p className="sync-switch-notice" role="status">
                {t('sync_switch_warning')}
              </p>
              <div className="sync-choice-list">
                <div className="sync-choice-item sync-choice-item--recommended">
                  <div className="sync-choice-head">
                    <button
                      type="button"
                      className="primary-button"
                      disabled={busy}
                      onClick={() => finishJoin('new_records')}
                    >
                      {t('sync_switch_new_records')}
                    </button>
                    <span className="sync-recommended-pill">{t('sync_recommended_badge')}</span>
                  </div>
                  <p className="sync-choice-hint">{t('sync_switch_new_records_hint')}</p>
                </div>
                <div className="sync-choice-item">
                  <button
                    type="button"
                    className="secondary-button"
                    disabled={busy}
                    onClick={() => finishJoin('merge')}
                  >
                    {t('sync_switch_merge')}
                  </button>
                  <p className="sync-choice-hint">{t('sync_switch_merge_hint')}</p>
                </div>
              </div>
              <div className="sync-confirm-footer">
                <button
                  type="button"
                  className="secondary-button"
                  disabled={busy}
                  onClick={() => void update({ action: 'cancel_join', id: pendingJoin.id })}
                >
                  {t('cancel')}
                </button>
              </div>
            </>
          ) : confirmReplace ? (
            <>
              <p className="sync-switch-notice">{t('sync_replace_local_description')}</p>
              <div className="sync-form-actions">
                <button
                  type="button"
                  className="secondary-button destructive"
                  disabled={busy}
                  onClick={() => finishJoin('replace')}
                >
                  {t('sync_confirm_replace_local')}
                </button>
                <button
                  type="button"
                  className="secondary-button"
                  disabled={busy}
                  onClick={() => setConfirmReplace(false)}
                >
                  {t('cancel')}
                </button>
              </div>
            </>
          ) : (
            <>
              <div className="sync-form-actions">
                <button
                  type="button"
                  className="primary-button"
                  disabled={busy}
                  onClick={() => finishJoin('merge')}
                >
                  {t('sync_merge_local')}
                </button>
                {pendingJoin.verifiedOnLan && (
                  <button
                    type="button"
                    className="secondary-button"
                    disabled={busy}
                    onClick={() => setConfirmReplace(true)}
                  >
                    {t('sync_replace_local')}
                  </button>
                )}
                <button
                  type="button"
                  className="secondary-button"
                  disabled={busy}
                  onClick={() => void update({ action: 'cancel_join', id: pendingJoin.id })}
                >
                  {t('cancel')}
                </button>
              </div>
              {historyOverLimit === 'join' && (
                <div className="sync-choice-item sync-choice-item--recommended">
                  <p className="sync-choice-hint">{t('sync_create_from_now_description')}</p>
                  <button
                    type="button"
                    className="primary-button"
                    disabled={busy}
                    onClick={() => finishJoin('new_records')}
                  >
                    {t('sync_join_from_now')}
                  </button>
                </div>
              )}
            </>
          )}
        </div>
      )}
    </div>
  );

  return (
    <section className="settings-section sync-settings" aria-labelledby="sync-heading">
      <h3 id="sync-heading">{t('sync_settings')}</h3>
      {!native && (
        <p className="sync-banner" role="status">
          {t('sync_cloud_browser_preview')}
        </p>
      )}
      {settingsError && (
        <p className="sync-banner sync-banner--error" role="alert">
          {t(settingsError)}
        </p>
      )}
      {!status && !loadingError && <p role="status">{t('sync_loading')}</p>}
      {!joinPanelOpen && status?.historyBackupFolder && (
        <p className="sync-banner sync-banner--info" role="status">
          {t('sync_history_backup_saved_0', { 0: status.historyBackupFolder })}
        </p>
      )}

      {status && !status.paired && (
        <>
          {renderJoinPanel()}
          {!pendingJoin && (
            <div className="sync-flat-section">
              <h3>{t('sync_create_group_title')}</h3>
              <p className="sync-lead">{t('sync_create_group_hint')}</p>
              <p className="sync-muted-note">{t('sync_share_history')}</p>
              <div className="sync-form-actions">
                <button
                  type="button"
                  className="secondary-button"
                  disabled={busy}
                  onClick={() => void update({ action: 'create' })}
                >
                  {t('sync_create_group')}
                </button>
              </div>
              {historyOverLimit === 'create' && (
                <div className="sync-choice-item sync-choice-item--recommended">
                  <p className="sync-choice-hint">{t('sync_create_from_now_description')}</p>
                  <button
                    type="button"
                    className="primary-button"
                    disabled={busy}
                    onClick={() => void update({ action: 'create_from_now' })}
                  >
                    {t('sync_create_from_now')}
                  </button>
                </div>
              )}
            </div>
          )}
        </>
      )}

      {status?.paired && (
        <>
          <div className="sync-overview" hidden={!!pendingJoin}>
            <div className="sync-overview-band">
              <div className="sync-band-head">
                <div className="sync-group-identity">
                  <span className="sync-status-dot" aria-hidden="true" />
                  <span className="sync-band-label">{t('sync_group_label')}</span>
                  <span className="sync-group-id" title={t('sync_group_id_label')}>
                    <span className="sync-group-id-caption">{t('sync_group_id_label')}</span>
                    <bdi>{currentGroupId ?? t('sync_group_id_pending')}</bdi>
                  </span>
                </div>
                <button
                  type="button"
                  className="sync-switch-trigger"
                  aria-expanded={joinPanelOpen}
                  aria-controls="sync-switch-group-panel"
                  disabled={busy || !!pendingJoin}
                  onClick={() => {
                    setShowJoinGroup(!showJoinGroup);
                    setCode('');
                    setError('');
                  }}
                >
                  {t('sync_join_existing_group')}
                </button>
              </div>
              <div className="sync-capacity">
                <div className="sync-capacity-meta">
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
                  {!!status.localOnlyRecords && (
                    <span className="sync-local-only-note">
                      {t('sync_existing_history_local_only_0', { 0: status.localOnlyRecords })}
                    </span>
                  )}
                </div>
                <meter
                  aria-labelledby="sync-capacity-label"
                  aria-hidden={!capacity}
                  value={capacity?.usedBytes ?? 0}
                  max={capacity?.limitBytes ?? 1}
                />
              </div>
            </div>

            <div className="sync-overview-band" hidden={joinPanelOpen}>
              <div className="sync-band-head">
                <span className="sync-band-label">{t('sync_remote_settings')}</span>
                <div className="sync-band-actions">
                  {remote && (
                    <button
                      type="button"
                      className="primary-button sync-compact-btn"
                      disabled={busy || status.remoteSyncing}
                      onClick={() => void update({ action: 'sync_remote_now' })}
                    >
                      {t('sync_storage_now')}
                    </button>
                  )}
                  <button
                    type="button"
                    className="secondary-button sync-compact-btn"
                    aria-expanded={storageEditorOpen}
                    aria-controls="sync-storage-editor"
                    disabled={busy}
                    onClick={() => setStorageEditorOpen((open) => !open)}
                  >
                    {t(
                      storageEditorOpen
                        ? 'sync_hide_storage_editor'
                        : remote
                          ? 'sync_edit_storage'
                          : 'sync_configure_storage',
                    )}
                  </button>
                </div>
              </div>

              <p
                className={
                  remote ? 'sync-storage-target' : 'sync-storage-target sync-storage-target--empty'
                }
                role="status"
              >
                {remote
                  ? t('sync_active_storage_0', { 0: describeRemoteTarget(remote) })
                  : t('sync_active_storage_none')}
              </p>

              {remote && (
                <div className="sync-storage-status">
                  {(progress || status.remoteError || !remotePartial) && (
                    <p
                      id="sync-storage-progress-label"
                      className={
                        !progress && status.remoteError
                          ? 'settings-feedback sync-status-line sync-status-line--error'
                          : 'settings-feedback sync-status-line'
                      }
                      role="status"
                    >
                      {progress
                        ? remoteProgressLabel(progress)
                        : status.remoteError
                          ? t(safeError(status.remoteError).message)
                          : status.remoteSyncedRecords === null
                            ? t('sync_storage_pending')
                            : t('sync_storage_confirmed_0', { 0: status.remoteSyncedRecords })}
                    </p>
                  )}
                  {progress && (
                    <progress
                      className="sync-progress"
                      aria-labelledby="sync-storage-progress-label"
                      value={countedProgress?.processed}
                      max={countedProgress?.total}
                    />
                  )}
                  {remotePartial && !status.remoteError && (
                    <div className="sync-partial-warning" role="status">
                      <div className="sync-partial-head">
                        <p className="sync-partial-summary">
                          {status.remoteSyncedRecords === null
                            ? t('sync_storage_partial_skipped_0', { 0: remotePartial.skipped })
                            : t('sync_storage_partial_0_1', {
                                0: status.remoteSyncedRecords,
                                1: remotePartial.skipped,
                              })}
                        </p>
                        {remotePartial.issues.length > 0 && (
                          <button
                            type="button"
                            className="secondary-button sync-partial-toggle"
                            aria-expanded={partialDetailsOpen}
                            aria-controls="sync-partial-details"
                            onClick={() => setPartialDetailsOpen((open) => !open)}
                          >
                            {t(
                              partialDetailsOpen
                                ? 'sync_partial_hide_details'
                                : 'sync_partial_show_details',
                            )}
                          </button>
                        )}
                      </div>
                      {remotePartial.issues.length > 0 && partialDetailsOpen && (
                        <div id="sync-partial-details" className="sync-partial-details">
                          <ul className="sync-partial-list">
                            {remotePartial.issues.map((issue, index) => (
                              <li
                                key={`${issue.id}-${issue.field}-${index}`}
                                className="sync-partial-item"
                              >
                                <div className="sync-partial-meta">
                                  <code className="sync-partial-id">
                                    <bdi>{issue.id}</bdi>
                                  </code>
                                  <code className="sync-partial-field">{issue.field}</code>
                                </div>
                                <p className="sync-partial-reason">
                                  {t(`sync_partial_reason_${issue.field}`)}
                                </p>
                              </li>
                            ))}
                          </ul>
                          {remotePartial.skipped > remotePartial.issues.length && (
                            <p className="sync-partial-truncated">
                              {t('sync_partial_truncated_0_1', {
                                0: remotePartial.issues.length,
                                1: remotePartial.skipped,
                              })}
                            </p>
                          )}
                        </div>
                      )}
                    </div>
                  )}
                  {status.remoteCleanupWarning &&
                    status.remoteCleanupWarning.code !== status.remoteError?.code && (
                      <p
                        className="settings-feedback sync-status-line sync-status-line--warn"
                        role="status"
                      >
                        {t(safeError(status.remoteCleanupWarning).message)}
                      </p>
                    )}
                  {!progress &&
                    !status.remoteError &&
                    !remotePartial &&
                    status.remoteSyncedRecords === 0 && (
                      <p className="settings-feedback">{t('sync_empty_group_hint')}</p>
                    )}
                  {status.remoteLastSync && (
                    <p className="settings-feedback sync-status-line">
                      {lastSync(status.remoteLastSync)}
                      {((progress && !remotePartial) || status.remoteError) &&
                      status.remoteSyncedRecords !== null
                        ? ` · ${t('sync_storage_confirmed_0', { 0: status.remoteSyncedRecords })}`
                        : ''}
                    </p>
                  )}
                </div>
              )}

              <div id="sync-storage-editor" className="sync-drawer" hidden={!storageEditorOpen}>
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
                  key={`${currentGroupId}:${kind}`}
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
                      if (busy || davCertificate.blocked) return;
                      next = {
                        trustedCertificatePem: davCertificate.field.enabled
                          ? davCertificate.field.pem.trim()
                          : undefined,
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
                        onChange={(event) => davCertificate.changeUrl(event.target.value)}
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
                      <DavCertificateField {...davCertificate.field} disabled={busy} />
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
                          <label htmlFor="sync-gwscli-folder-path">
                            {t('sync_gwscli_folder_path')}
                          </label>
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
                        <p className="settings-feedback sync-status-line--error" role="alert">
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
                        <p className="sync-switch-notice" role="alert">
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
                          className="primary-button"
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
                    <div className="sync-form-actions">
                      <button
                        type="submit"
                        className="primary-button"
                        disabled={
                          busy ||
                          (kind === 'off' && !remote) ||
                          (kind === 'webdav' && davCertificate.blocked)
                        }
                      >
                        {t('sync_save_storage')}
                      </button>
                    </div>
                  )}
                </form>
              </div>
            </div>
          </div>

          {joinPanelOpen && renderJoinPanel()}

          <div className="sync-flat-section" hidden={joinPanelOpen}>
            <h3>{t('sync_add_devices')}</h3>
            <div className="sync-lan-row">
              <label className="setting-row">
                {t('sync_lan_enabled')}
                <input
                  type="checkbox"
                  checked={status.lanEnabled}
                  disabled={busy}
                  onChange={(event) =>
                    void update({ action: 'lan', enabled: event.target.checked })
                  }
                />
              </label>
              <p className="settings-feedback sync-status-line" role="status">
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
            </div>
            <div className="sync-device-actions">
              <button
                type="button"
                className="secondary-button"
                disabled={busy || !status.lanEnabled}
                onClick={() => {
                  if (status.pairingActive) void update({ action: 'stop_pairing' });
                  else void generatePairingCode();
                }}
              >
                {t(status.pairingActive ? 'sync_hide_code' : 'sync_show_code')}
              </button>
              {native && <SyncConfigQr key={qrRevision} busy={busy} run={run} />}
            </div>
            {pairingError && (
              <p className="sync-banner sync-banner--error" role="alert">
                {t('sync_pairing_start_failed')}
              </p>
            )}
            {status.pairingActive && visibleCode && (
              <div className="new-form sync-form sync-code-reveal">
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
            <p className="sync-muted-note">{t('sync_add_devices_cross_lan_hint')}</p>
          </div>
        </>
      )}

      <div className="sync-footer">
        <div className="sync-footer-row">
          <span className="sync-footer-label">{t('sync_data_directory_label')}</span>
          <button
            type="button"
            className="secondary-button sync-compact-btn"
            disabled={!native || directoryState === 'opening'}
            onClick={() => void openDataDirectory()}
          >
            {t('sync_open_data_directory')}
          </button>
        </div>
        {directoryState === 'failed' && (
          <p className="sync-banner sync-banner--error" role="alert">
            {t('sync_open_data_directory_failed')}
          </p>
        )}
      </div>
    </section>
  );
}
