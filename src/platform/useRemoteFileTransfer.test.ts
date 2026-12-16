import { afterEach, expect, test } from 'vitest';
import { setLocale } from '../i18n';
import {
  formatRemoteFileBytes,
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

test('formats remote file sizes cleanly', () => {
  setLocale('en');
  expect(formatRemoteFileBytes(0)).toBe('0 B');
  expect(formatRemoteFileBytes(1536)).toBe('1.5 KiB');
  expect(formatRemoteFileBytes(10 * 1024 * 1024)).toBe('10 MiB');
});
