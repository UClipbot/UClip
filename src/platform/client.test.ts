import { expect, test, vi } from 'vitest';
import { mockIPC, clearMocks } from '@tauri-apps/api/mocks';
import { desktop, safeError } from './client';

test('unknown errors and server messages never expose arbitrary content', () => {
  expect(safeError(new Error('/private/path token=secret')).message).not.toContain('secret');
  expect(safeError({ code: 'storage', message: 'secret' }).message).not.toContain('secret');
  expect(safeError({ code: 'sync_cli_unavailable', message: 'raw stderr secret' })).toEqual({
    code: 'sync_cli_unavailable',
    message: 'sync_cli_unavailable',
  });
  expect(safeError({ code: 'invented', message: 'secret' }).code).toBe('unavailable');
});

test.each([1, 2, 3, 999])(
  'contract version %s fails instead of accepting an incompatible snapshot',
  async (contractVersion) => {
    vi.stubGlobal('window', {});
    mockIPC(() => ({ contractVersion }));
    try {
      await expect(desktop.bootstrap()).rejects.toMatchObject({ code: 'unavailable' });
    } finally {
      clearMocks();
      vi.unstubAllGlobals();
    }
  },
);
