import { afterEach, expect, test } from 'vitest';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { RemoteFileButton } from '../components/RemoteFileButton';
import type { RemoteFileStatus } from '../generated/contracts';
import { setLocale } from '../i18n';
import {
  formatRemoteFileBytes,
  isRemoteFileDeleteStaleError,
  mapRemoteFileDeleteError,
  mapRemoteFileDownloadError,
  mapRemoteFileUploadError,
} from './useRemoteFileTransfer';

afterEach(() => setLocale('en'));

test('upload error mapping distinguishes limits, unsupported files, missing files, conflicts, and busy', () => {
  expect(mapRemoteFileUploadError({ code: 'limit_exceeded' })).toBe(
    'remote_file_upload_limit_exceeded',
  );
  expect(mapRemoteFileUploadError({ code: 'invalid_input' })).toBe(
    'remote_file_upload_unsupported',
  );
  expect(mapRemoteFileUploadError({ code: 'missing_file' })).toBe('remote_file_upload_missing');
  expect(mapRemoteFileUploadError({ code: 'sync_conflict' })).toBe('remote_file_upload_conflict');
  expect(mapRemoteFileUploadError({ code: 'busy' })).toBe('remote_file_transfer_busy');
  expect(mapRemoteFileUploadError({ code: 'sync_authentication' })).toBe(
    'sync_authentication_failed',
  );
  expect(mapRemoteFileUploadError({ code: 'sync_connection' })).toBe('sync_connection_failed');
});

test('download error mapping distinguishes missing upload, target collision, corruption, conflict, and limits', () => {
  expect(mapRemoteFileDownloadError({ code: 'missing_file' })).toBe('remote_file_not_uploaded');
  expect(mapRemoteFileDownloadError({ code: 'duplicate_name' })).toBe('remote_file_target_exists');
  expect(mapRemoteFileDownloadError({ code: 'sync_data' })).toBe('remote_file_corrupted');
  expect(mapRemoteFileDownloadError({ code: 'sync_conflict' })).toBe(
    'remote_file_download_conflict',
  );
  expect(mapRemoteFileDownloadError({ code: 'limit_exceeded' })).toBe(
    'remote_file_download_limit_exceeded',
  );
  expect(mapRemoteFileDownloadError({ code: 'busy' })).toBe('remote_file_transfer_busy');
  expect(mapRemoteFileDownloadError({ code: 'sync_authentication' })).toBe(
    'sync_authentication_failed',
  );
});

test('delete error mapping distinguishes busy, restricted, stale, and network errors', () => {
  expect(mapRemoteFileDeleteError({ code: 'busy' })).toBe('remote_file_transfer_busy');
  expect(mapRemoteFileDeleteError({ code: 'restricted' })).toBe('remote_file_delete_unavailable');
  expect(mapRemoteFileDeleteError({ code: 'conflict' })).toBe(
    'data_has_changed_refresh_and_try_again',
  );
  expect(mapRemoteFileDeleteError({ code: 'sync_connection' })).toBe('sync_connection_failed');
  expect(mapRemoteFileDeleteError({ code: 'sync_authentication' })).toBe(
    'sync_authentication_failed',
  );
  expect(isRemoteFileDeleteStaleError({ code: 'conflict' })).toBe(true);
  expect(isRemoteFileDeleteStaleError({ code: 'restricted' })).toBe(true);
  expect(isRemoteFileDeleteStaleError({ code: 'not_found' })).toBe(true);
  expect(isRemoteFileDeleteStaleError({ code: 'sync_connection' })).toBe(false);
  expect(isRemoteFileDeleteStaleError({ code: 'busy' })).toBe(false);
});

test('only an uploaded source offers deletion in the preview and More menu', () => {
  setLocale('en');
  const render = (status: RemoteFileStatus, menu = false, pending = false) =>
    renderToStaticMarkup(
      createElement(RemoteFileButton, {
        state: {
          key: 'file:7',
          status,
          busy: pending,
          pending,
          transfer: () => {},
          requestDelete: () => {},
          recheck: () => {},
        },
        menuAction: menu ? (action) => action() : undefined,
      }),
    );
  const uploaded = { role: 'source', uploaded: true } as const;
  for (const menu of [false, true]) {
    const button = render(uploaded, menu);
    expect(button).toContain(menu ? 'menu-remote-file-delete' : 'remote-file-delete');
    expect(button).toContain('Delete from server');
    expect(button).not.toContain('disabled');
    expect(render(uploaded, menu, true)).toContain('disabled');
    expect(render({ ...uploaded, uploaded: false }, menu)).toContain('Upload to server');
    expect(render({ role: 'receiver', uploaded: true }, menu)).toContain('Download from server');
    expect(render({ role: 'receiver', uploaded: false }, menu)).toContain('Check again');
  }
});

test('formats remote file sizes cleanly', () => {
  setLocale('en');
  expect(formatRemoteFileBytes(0)).toBe('0 B');
  expect(formatRemoteFileBytes(1536)).toBe('1.5 KiB');
  expect(formatRemoteFileBytes(10 * 1024 * 1024)).toBe('10 MiB');
});
