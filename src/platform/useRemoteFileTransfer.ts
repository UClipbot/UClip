import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useEffect, useReducer, useRef, useState } from 'react';
import type {
  ClipVersion,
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
  requestDelete?: () => void;
  recheck: () => void;
};

type DeleteDraft = {
  clip: ClipVersion;
  title: string;
  error?: string;
  retryable: boolean;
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

export function mapRemoteFileDeleteError(error: unknown): string {
  const safe = safeError(error);
  switch (safe.code) {
    case 'busy':
      return 'remote_file_transfer_busy';
    case 'restricted':
      return 'remote_file_delete_unavailable';
    default:
      return safe.message;
  }
}

export function isRemoteFileDeleteStaleError(error: unknown): boolean {
  const { code } = safeError(error);
  return (
    code === 'conflict' || code === 'restricted' || code === 'not_found' || code === 'invalid_input'
  );
}

export function useRemoteFileTransfer(
  clip: Clip | undefined,
  onToast: (toast: Toast) => void,
  setBusy: (busy: boolean) => void,
  onDeleteConfirmOpen: () => void,
  onDeleteConfirmClose: () => void,
) {
  const id = clip?.native && !clip.deleted && clip.type === 'file' ? clip.id : undefined;
  const revision = clip?.revision;
  const key = id && revision ? id + ':' + revision : '';
  const [probe, setProbe] = useState<Probe>();
  const [retry, recheck] = useReducer((n) => n + 1, 0);
  const [pending, setPending] = useState('');
  const [deleteDraft, setDeleteDraft] = useState<DeleteDraft>();
  const lock = useRef(false);
  const probing = useRef<{ key: string } | null>(null);

  // The menu closes when the dialog opens. Keep the captured version and
  // invalidate the confirmation if the user switches server storage.
  const watching = !!key || !!deleteDraft;
  useEffect(() => {
    if (!watching) return;
    let active = true;
    const subscription = listen('sync-changed', () => {
      if (!active) return;
      setDeleteDraft(
        (draft) =>
          draft && {
            ...draft,
            retryable: false,
            error: 'data_has_changed_refresh_and_try_again',
          },
      );
      recheck();
    }).catch(() => undefined);
    return () => {
      active = false;
      void subscription.then((unlisten) => unlisten?.());
    };
  }, [watching]);

  // The native check returns "unavailable" locally when server storage is off.
  // Probe only the open menu or preview, never every row of the history.
  useEffect(() => {
    setProbe(undefined);
    if (!key) return;
    const request = { key };
    probing.current = request;
    // Avoid flashing a loading control for unconfigured and local-only records.
    const loading = setTimeout(() => {
      if (probing.current === request) setProbe({ key });
    }, 250);
    invoke<RemoteFileStatus>('remote_file_status', { clip: { id, expectedRevision: revision } })
      .then(
        (status) => {
          if (probing.current === request) setProbe({ key, status });
        },
        (error) => {
          if (probing.current === request) setProbe({ key, checkError: safeError(error).message });
        },
      )
      .finally(() => clearTimeout(loading));
    return () => {
      probing.current = null;
      clearTimeout(loading);
    };
  }, [id, revision, key, retry]);

  function updateStatus(target: string, status: RemoteFileStatus) {
    // A slow status check for this file must not undo the completed action.
    if (probing.current?.key !== target) return;
    probing.current = { key: target };
    setProbe({ key: target, status });
  }

  function cancelDelete() {
    if (lock.current) return;
    setDeleteDraft(undefined);
    onDeleteConfirmClose();
  }

  async function confirmDelete() {
    if (!deleteDraft?.retryable || lock.current) return;
    const { clip } = deleteDraft;
    const target = clip.id + ':' + clip.expectedRevision;
    lock.current = true;
    setPending(target);
    setBusy(true);
    setDeleteDraft({ ...deleteDraft, error: undefined });
    try {
      await invoke<void>('delete_remote_file', { clip });
      updateStatus(target, { role: 'source', uploaded: false });
      setDeleteDraft(undefined);
      onDeleteConfirmClose();
      onToast({ message: t('remote_file_deleted') });
    } catch (error) {
      const stale = isRemoteFileDeleteStaleError(error);
      setDeleteDraft(
        (draft) =>
          draft && {
            ...draft,
            error: mapRemoteFileDeleteError(error),
            retryable: draft.retryable && !stale,
          },
      );
      if (stale) recheck();
    } finally {
      lock.current = false;
      setPending('');
      setBusy(false);
    }
  }

  const deleteConfirmation = deleteDraft && {
    ...deleteDraft,
    busy: !!pending,
    confirm: confirmDelete,
    cancel: cancelDelete,
  };

  if (!key || probe?.key !== key || probe.status?.role === 'unavailable') {
    return { panel: undefined, deleteConfirmation };
  }

  async function transfer() {
    const status = probe?.status;
    if (!status || lock.current || !id || !revision) return;
    const upload = status.role === 'source';
    if (upload && status.uploaded) return;
    lock.current = true;
    setPending(key);
    setBusy(true);
    setProbe((current) =>
      current?.key === key ? { ...current, actionError: undefined } : current,
    );
    try {
      const failure = await transferRemoteFile({ id, expectedRevision: revision }, upload, onToast);
      if (!failure) {
        if (upload) updateStatus(key, { role: 'source', uploaded: true });
        return;
      }
      const { message, code } = failure;
      if (code === 'conflict' || code === 'restricted') {
        recheck();
      } else if (!upload && code === 'missing_file') {
        updateStatus(key, { role: 'receiver', uploaded: false });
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

  function requestDelete() {
    const status = probe?.status;
    if (lock.current || !clip || !revision || status?.role !== 'source' || !status.uploaded) return;
    setDeleteDraft({
      clip: { id: clip.id, expectedRevision: revision },
      title: clip.title,
      retryable: true,
    });
    onDeleteConfirmOpen();
  }

  return {
    panel: {
      ...probe,
      busy: !!pending,
      pending: pending === key,
      transfer,
      requestDelete,
      recheck,
    },
    deleteConfirmation,
  };
}

export async function transferRemoteFile(
  clip: ClipVersion,
  upload: boolean,
  onToast: (toast: Toast) => void,
) {
  const args = { clip };
  onToast({
    message: t(upload ? 'uploading_to_server' : 'downloading_from_server'),
    persistent: true,
  });
  try {
    if (upload) {
      const result = await invoke<RemoteFileUploadResult>('upload_remote_file', args);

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
    return { message, code: safeError(error).code };
  }
}
