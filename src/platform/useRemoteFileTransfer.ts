import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useEffect, useReducer, useRef, useState } from 'react';
import type {
  RemoteFileDownloadResult,
  RemoteFileStatus,
  RemoteFileUploadResult,
} from '../generated/contracts';
import type { Clip } from '../demo/clips';
import { getLocale, t } from '../i18n';
import { safeError } from './client';

type Toast = { message: string; persistent?: boolean } | null;
type Probe = {
  key: string;
  status?: RemoteFileStatus;
  checkError?: string;
  actionError?: string;
};

export type RemoteFilePanelState = Probe & {
  busy: boolean;
  pending: boolean;
  transfer: () => void;
  recheck: () => void;
};
export function formatRemoteFileBytes(bytes: number): string {
  const units = ['B', 'KiB', 'MiB'];
  let value = Math.max(0, bytes);
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit++;
  }
  return `${value.toLocaleString(getLocale(), { maximumFractionDigits: unit === 0 ? 0 : 1 })} ${units[unit]}`;
}

export function mapRemoteFileUploadError(error: unknown): string {
  const safe = safeError(error);
  switch (safe.code) {
    case 'limit_exceeded':
      return 'remote_file_upload_limit_exceeded';
    case 'invalid_input':
      return 'remote_file_upload_unsupported';
    case 'missing_file':
      return 'remote_file_upload_missing';
    case 'sync_conflict':
      return 'remote_file_upload_conflict';
    case 'busy':
      return 'remote_file_transfer_busy';
    default:
      return safe.message;
  }
}

export function mapRemoteFileDownloadError(error: unknown): string {
  const safe = safeError(error);
  switch (safe.code) {
    case 'missing_file':
      return 'remote_file_not_uploaded';
    case 'duplicate_name':
      return 'remote_file_target_exists';
    case 'busy':
      return 'remote_file_transfer_busy';
    case 'sync_data':
      return 'remote_file_corrupted';
    case 'sync_conflict':
      return 'remote_file_download_conflict';
    case 'limit_exceeded':
      return 'remote_file_download_limit_exceeded';
    default:
      return safe.message;
  }
}

export function useRemoteFileTransfer(
  clip: Clip | undefined,
  onToast: (toast: Toast) => void,
  setBusy: (busy: boolean) => void,
): RemoteFilePanelState | undefined {
  const id = clip?.native && !clip.deleted && clip.type === 'file' ? clip.id : undefined;
  const revision = clip?.revision;
  const key = id && revision ? id + ':' + revision : '';
  const [probe, setProbe] = useState<Probe>();
  const [retry, recheck] = useReducer((n) => n + 1, 0);
  const [pending, setPending] = useState('');
  const lock = useRef(false);

  // The native check returns "unavailable" locally when server storage is off.
  // Probe only the open menu or preview, never every row of the history.
  useEffect(() => {
    setProbe(undefined);
    if (!key) return;
    let active = true;
    const subscription = listen('sync-changed', () => {
      if (active) recheck();
    }).catch(() => undefined);
    // Avoid flashing a loading control for unconfigured and local-only records.
    const loading = setTimeout(() => {
      if (active) setProbe({ key });
    }, 250);
    invoke<RemoteFileStatus>('remote_file_status', { clip: { id, expectedRevision: revision } })
      .then(
        (status) => {
          if (active) setProbe({ key, status });
        },
        (error) => {
          if (active) setProbe({ key, checkError: safeError(error).message });
        },
      )
      .finally(() => clearTimeout(loading));
    return () => {
      active = false;
      clearTimeout(loading);
      void subscription.then((unlisten) => unlisten?.());
    };
  }, [id, revision, key, retry]);

  if (!key || probe?.key !== key || probe.status?.role === 'unavailable') return undefined;
  async function transfer() {
    const status = probe?.status;
    if (!status || lock.current) return;
    lock.current = true;
    setPending(key);
    setBusy(true);
    const upload = status.role === 'source';
    setProbe((current) =>
      current?.key === key ? { ...current, actionError: undefined } : current,
    );
    const args = { clip: { id, expectedRevision: revision } };
    onToast({
      message: t(upload ? 'uploading_to_server' : 'downloading_from_server'),
      persistent: true,
    });
    try {
      if (upload) {
        const result = await invoke<RemoteFileUploadResult>('upload_remote_file', args);
        setProbe((current) =>
          current?.key === key ? { key, status: { role: 'source', uploaded: true } } : current,
        );
        onToast({
          message:
            result.state === 'already_uploaded'
              ? t('remote_file_already_uploaded')
              : t('remote_file_uploaded_0', { 0: formatRemoteFileBytes(result.totalBytes) }),
        });
      } else {
        const result = await invoke<RemoteFileDownloadResult>('download_remote_file', args);
        if (result.cancelled) {
          onToast(null);
          return;
        }
        const size = formatRemoteFileBytes(result.totalBytes);
        onToast({
          message:
            result.fileCount > 1
              ? t('remote_file_downloaded_files_0_1', { 0: result.fileCount, 1: size })
              : t('remote_file_downloaded_0', { 0: size }),
        });
      }
    } catch (error) {
      const message = upload ? mapRemoteFileUploadError(error) : mapRemoteFileDownloadError(error);
      onToast({ message: t(message) });
      const { code } = safeError(error);
      if (code === 'conflict' || code === 'restricted') {
        recheck();
      } else if (!upload && code === 'missing_file') {
        setProbe((current) =>
          current?.key === key ? { key, status: { role: 'receiver', uploaded: false } } : current,
        );
      } else {
        setProbe((current) =>
          current?.key === key ? { ...current, actionError: message } : current,
        );
      }
    } finally {
      lock.current = false;
      setPending('');
      setBusy(false);
    }
  }
  return { ...probe, busy: !!pending, pending: pending === key, transfer, recheck };
}
