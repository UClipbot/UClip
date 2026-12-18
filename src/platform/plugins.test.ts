import { beforeEach, describe, expect, test, vi } from 'vitest';
import type { Clip } from '../demo/clips';
import { translate } from '../i18n';
import { DEFAULT_KEYS } from './keyboard';

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  isTauri: vi.fn(() => false),
  listen: vi.fn(),
}));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: mocks.invoke,
  isTauri: mocks.isTauri,
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: mocks.listen,
}));

import {
  PLUGIN_ERROR_CODES,
  PLUGIN_RECORDING_TOKEN_START,
  enabledPluginsForClip,
  enabledScreenPlugins,
  findScreenShortcutConflict,
  isSafePngDataUrl,
  localizedPluginLabel,
  matchPluginItemShortcut,
  parsePluginErrorCode,
  pluginActionLabel,
  pluginClient,
  pluginErrorMessageKey,
  recordPluginItemShortcut,
  sanitizePluginLabel,
  shortDigest,
  validatePluginItemShortcut,
  type PluginInfo,
} from './plugins';

const qrScanner: PluginInfo = {
  manifest: {
    apiVersion: 1,
    id: 'app.uclip.qr-scanner',
    version: '1.0.0',
    author: 'UClip',
    name: { zh: '二维码扫描', en: 'QR Scanner' },
    description: { zh: '识别图片中的二维码', en: 'Scan QR codes from images' },
    input: 'image',
    actions: [{ id: 'scan', name: { zh: '扫描二维码', en: 'Scan QR Code' }, output: 'text' }],
  },
  digest: 'a'.repeat(64),
  installed: true,
  enabled: true,
  bundled: true,
  update: null,
  itemShortcut: { code: 'KeyS', primary: true, alt: false, shift: true },
  screenShortcut: 'Control+Shift+Q',
  screenAvailable: true,
};

const clipEncode: PluginInfo = {
  manifest: {
    apiVersion: 1,
    id: 'app.uclip.clip-item-encode',
    version: '1.0.0',
    author: 'UClip',
    name: { zh: '剪贴板编码', en: 'Clip Item Encode' },
    description: { zh: '将文本生成二维码', en: 'Encode text to QR code' },
    input: 'text',
    actions: [{ id: 'qr', name: { zh: '生成二维码', en: 'Generate QR Code' }, output: 'image' }],
  },
  digest: 'b'.repeat(64),
  installed: true,
  enabled: true,
  bundled: true,
  update: null,
  itemShortcut: { code: 'KeyE', primary: true, alt: false, shift: true },
  screenShortcut: null,
  screenAvailable: false,
};

const textClip: Clip = {
  id: 'clip-text-1',
  revision: 'rev-1',
  type: 'text',
  title: '',
  content: 'hello',
  source: 'Editor',
  time: '12:00',
  day: 'Today',
  savedAt: '1700000000000',
  pinned: false,
  collection: null,
  deleted: false,
};

const imageClip: Clip = {
  ...textClip,
  id: 'clip-img-1',
  type: 'image',
};

describe('plugin error mapping', () => {
  test('maps all 14 fixed Rust error codes to bilingual i18n messages', () => {
    for (const code of PLUGIN_ERROR_CODES) {
      expect(parsePluginErrorCode(code)).toBe(code);
      const key = pluginErrorMessageKey(code);
      expect(key).toBe(`plugin_error_${code}`);
      expect(translate('en', key)).not.toBe(key);
      expect(translate('zh-CN', key)).not.toBe(key);
    }
  });

  test('never exposes raw error text or unknown objects', () => {
    for (const bad of [
      'raw panic /secret/path',
      '',
      null,
      undefined,
      123,
      new Error('internal stack'),
      { code: 'failed', message: 'secret detail' },
    ]) {
      expect(parsePluginErrorCode(bad)).toBe('unknown');
      const key = pluginErrorMessageKey(bad);
      expect(key).toBe('plugin_error_unknown');
      expect(translate('en', key)).not.toContain('secret');
      expect(translate('zh-CN', key)).not.toContain('secret');
    }
  });
});

describe('untrusted metadata and PNG data URL safety', () => {
  test('sanitizes control and bidi override characters in manifest text', () => {
    expect(sanitizePluginLabel('  Hello\u202e\n\tWorld\u0007  ')).toBe('Hello World');
    expect(localizedPluginLabel({ zh: '', en: 'Fallback EN' }, 'zh-CN')).toBe('Fallback EN');
    expect(localizedPluginLabel({ zh: '中文名', en: '' }, 'en')).toBe('中文名');
    expect(shortDigest('abcdef0123456789')).toBe('abcdef012345');
    expect(pluginActionLabel(qrScanner, qrScanner.manifest.actions[0]!, 'en')).toBe('Scan QR Code');
    expect(pluginActionLabel(qrScanner, qrScanner.manifest.actions[0]!, 'zh-CN')).toBe(
      '扫描二维码',
    );
  });

  test('strictly validates PNG data URLs only', () => {
    expect(isSafePngDataUrl('data:image/png;base64,iVBORw0KGgo=')).toBe(true);
    expect(isSafePngDataUrl('data:image/svg+xml;base64,PHN2Zz4=')).toBe(false);
    expect(isSafePngDataUrl('javascript:alert(1)')).toBe(false);
    expect(isSafePngDataUrl('https://example.com/qr.png')).toBe(false);
    expect(isSafePngDataUrl('data:image/png;base64,')).toBe(false);
    expect(isSafePngDataUrl('data:image/png;base64,not-valid!')).toBe(false);
    expect(isSafePngDataUrl('data:image/png;base64,abc')).toBe(false);
  });
});

describe('plugin shortcut validation and conflict detection', () => {
  test('recording token range starts at 1000000000 to avoid global shortcut collisions', () => {
    expect(PLUGIN_RECORDING_TOKEN_START).toBe(1_000_000_000);
  });

  test('records item shortcuts with platform modifier and rejects IME/AltGraph/wrong modifier', () => {
    expect(
      recordPluginItemShortcut(
        {
          code: 'KeyQ',
          ctrlKey: true,
          metaKey: false,
          altKey: false,
          shiftKey: true,
          isComposing: false,
          repeat: false,
        },
        false,
      ),
    ).toEqual({
      chord: { code: 'KeyQ', primary: true, alt: false, shift: true },
    });

    expect(
      recordPluginItemShortcut(
        {
          code: 'KeyQ',
          ctrlKey: true,
          metaKey: false,
          altKey: false,
          shiftKey: false,
          isComposing: false,
          repeat: false,
        },
        true,
      ),
    ).toEqual({ error: 'use_the_ctrl_cmd_modifier_for_this_platform' });

    expect(
      recordPluginItemShortcut(
        {
          code: 'KeyQ',
          ctrlKey: true,
          metaKey: false,
          altKey: false,
          shiftKey: false,
          isComposing: true,
          repeat: false,
        },
        false,
      ),
    ).toEqual({ error: 'finish_composing_text_first' });

    expect(
      recordPluginItemShortcut(
        {
          code: 'KeyQ',
          ctrlKey: true,
          metaKey: false,
          altKey: true,
          shiftKey: false,
          isComposing: false,
          repeat: false,
          getModifierState: (key) => key === 'AltGraph',
        },
        false,
      ),
    ).toEqual({ error: 'this_key_is_not_supported_yet' });

    expect(
      recordPluginItemShortcut(
        {
          code: 'ControlLeft',
          ctrlKey: true,
          metaKey: false,
          altKey: false,
          shiftKey: false,
          isComposing: false,
          repeat: false,
        },
        false,
      ),
    ).toBeUndefined();
  });

  test('validates item shortcut rules, reserved keys, window keys, and other plugin conflicts', () => {
    const plugins = [qrScanner, clipEncode];
    const opts = { windowKeys: DEFAULT_KEYS, plugins, currentPluginId: clipEncode.manifest.id };

    // Valid primary + letter and alt + digit
    expect(
      validatePluginItemShortcut({ code: 'KeyK', primary: true, alt: false, shift: false }, opts),
    ).toBe('');
    expect(
      validatePluginItemShortcut({ code: 'Digit5', primary: false, alt: true, shift: false }, opts),
    ).toBe('');

    // Rebinding own shortcut is allowed
    expect(validatePluginItemShortcut(clipEncode.itemShortcut!, opts)).toBe('');

    // Rejects non-letter/digit
    expect(
      validatePluginItemShortcut({ code: 'Space', primary: true, alt: false, shift: false }, opts),
    ).toBe('plugin_shortcut_letter_or_digit');
    expect(
      validatePluginItemShortcut({ code: 'F5', primary: true, alt: false, shift: false }, opts),
    ).toBe('plugin_shortcut_letter_or_digit');

    // Rejects missing primary/alt
    expect(
      validatePluginItemShortcut({ code: 'KeyK', primary: false, alt: false, shift: true }, opts),
    ).toBe('plugin_shortcut_requires_modifier');

    // Rejects reserved system editing keys
    expect(
      validatePluginItemShortcut({ code: 'KeyC', primary: true, alt: false, shift: false }, opts),
    ).toBe(
      'this_combination_is_used_for_system_text_editing_or_window_operations_choose_different_keys',
    );

    // Rejects conflict with window keys (Ctrl+F = search)
    expect(
      validatePluginItemShortcut({ code: 'KeyF', primary: true, alt: false, shift: false }, opts),
    ).toBe('plugin_shortcut_conflict_window');

    expect(
      validatePluginItemShortcut(qrScanner.itemShortcut!, {
        ...opts,
        plugins: [{ ...qrScanner, enabled: false }],
      }),
    ).toBe('');
    // Rejects conflict with another installed plugin
    expect(validatePluginItemShortcut(qrScanner.itemShortcut!, opts)).toBe(
      'plugin_shortcut_conflict_plugin',
    );
  });

  test('detects global screen shortcut conflicts while permitting self-retry', () => {
    const plugins = [qrScanner, clipEncode];
    const options = {
      currentPluginId: qrScanner.manifest.id,
      plugins,
      mainShortcut: 'Ctrl+Shift+V',
      quickPasteShortcut: 'Alt+Shift+V',
    };

    expect(findScreenShortcutConflict('Control+Shift+V', 'linux', options)).toBe(true);
    expect(findScreenShortcutConflict('Alt+Shift+V', 'linux', options)).toBe(true);
    // Retrying the same plugin's own shortcut is allowed
    expect(findScreenShortcutConflict('Control+Shift+Q', 'linux', options)).toBe(false);
    // Another plugin trying to claim qrScanner's shortcut conflicts
    expect(
      findScreenShortcutConflict('Ctrl+Shift+Q', 'linux', {
        ...options,
        currentPluginId: 'app.uclip.other-image',
      }),
    ).toBe(true);
    expect(findScreenShortcutConflict('Control+Alt+S', 'linux', options)).toBe(false);
  });
});

describe('clip filtering and in-window item shortcut matching', () => {
  test('returns only installed and enabled plugins matching non-deleted text or image clips', () => {
    const disabledText: PluginInfo = {
      ...clipEncode,
      manifest: { ...clipEncode.manifest, id: 'app.uclip.disabled' },
      enabled: false,
    };
    const uninstalledImage: PluginInfo = {
      ...qrScanner,
      manifest: { ...qrScanner.manifest, id: 'app.uclip.uninstalled' },
      installed: false,
      enabled: false,
    };
    const all = [qrScanner, clipEncode, disabledText, uninstalledImage];

    expect(enabledPluginsForClip(all, textClip).map((p) => p.manifest.id)).toEqual([
      'app.uclip.clip-item-encode',
    ]);
    expect(enabledPluginsForClip(all, imageClip).map((p) => p.manifest.id)).toEqual([
      'app.uclip.qr-scanner',
    ]);
    expect(enabledPluginsForClip(all, { ...textClip, deleted: true })).toEqual([]);
    expect(enabledPluginsForClip(all, { ...textClip, revision: undefined })).toEqual([]);
    expect(enabledPluginsForClip(all, { ...textClip, type: 'file' })).toEqual([]);
    expect(enabledPluginsForClip(all, undefined)).toEqual([]);
    expect(enabledScreenPlugins(all).map((p) => p.manifest.id)).toEqual(['app.uclip.qr-scanner']);
  });

  test('matches enabled installed plugin item shortcut in main window', () => {
    const plugins = [qrScanner, { ...clipEncode, enabled: false }];
    expect(
      matchPluginItemShortcut(
        {
          code: 'KeyS',
          ctrlKey: true,
          metaKey: false,
          altKey: false,
          shiftKey: true,
          isComposing: false,
          repeat: false,
        },
        plugins,
        false,
      )?.manifest.id,
    ).toBe('app.uclip.qr-scanner');

    // Disabled plugin should never match
    expect(
      matchPluginItemShortcut(
        {
          code: 'KeyE',
          ctrlKey: true,
          metaKey: false,
          altKey: false,
          shiftKey: true,
          isComposing: false,
          repeat: false,
        },
        plugins,
        false,
      ),
    ).toBeUndefined();
  });
});

describe('plugin IPC client contract and demo safety', () => {
  beforeEach(() => {
    mocks.invoke.mockReset();
    mocks.listen.mockReset();
    mocks.isTauri.mockReset();
  });

  test('browser demo never triggers Tauri invoke or listen', async () => {
    mocks.isTauri.mockReturnValue(false);

    await expect(pluginClient.list()).rejects.toBe('disabled');
    await expect(pluginClient.inspect()).rejects.toBe('disabled');
    await expect(
      pluginClient.change({
        id: qrScanner.manifest.id,
        digest: qrScanner.digest,
        operation: 'install',
      }),
    ).rejects.toBe('disabled');
    await expect(
      pluginClient.saveShortcuts({
        id: qrScanner.manifest.id,
        digest: qrScanner.digest,
        itemShortcut: null,
        screenShortcut: null,
      }),
    ).rejects.toBe('disabled');
    await expect(
      pluginClient.run({
        id: qrScanner.manifest.id,
        digest: qrScanner.digest,
        action: 'scan',
        clip: null,
      }),
    ).rejects.toBe('disabled');
    await expect(pluginClient.result({ token: 'tok-1', operation: 'dismiss' })).rejects.toBe(
      'disabled',
    );

    const stopChanged = await pluginClient.onChanged(() => {});
    const stopScreen = await pluginClient.onScreen(() => {});
    stopChanged();
    stopScreen();

    expect(mocks.invoke).not.toHaveBeenCalled();
    expect(mocks.listen).not.toHaveBeenCalled();
  });

  test('desktop client invokes exact flat command contracts and listens to plugin events', async () => {
    mocks.isTauri.mockReturnValue(true);
    mocks.invoke.mockResolvedValue([]);
    mocks.listen.mockImplementation(async (_event, cb) => {
      cb({ payload: { id: 'app.uclip.qr-scanner', digest: 'abc' } });
      return () => {};
    });

    await pluginClient.list();
    expect(mocks.invoke).toHaveBeenLastCalledWith('plugins_list', {});

    await pluginClient.inspect();
    expect(mocks.invoke).toHaveBeenLastCalledWith('inspect_plugin', {});

    await pluginClient.change({
      id: 'app.uclip.qr-scanner',
      digest: 'abc',
      operation: 'import',
    });
    expect(mocks.invoke).toHaveBeenLastCalledWith('change_plugin', {
      id: 'app.uclip.qr-scanner',
      digest: 'abc',
      operation: 'import',
    });

    await pluginClient.saveShortcuts({
      id: 'app.uclip.qr-scanner',
      digest: 'abc',
      itemShortcut: { code: 'KeyS', primary: true, alt: false, shift: true },
      screenShortcut: 'Control+Shift+Q',
    });
    expect(mocks.invoke).toHaveBeenLastCalledWith('plugin_shortcuts', {
      id: 'app.uclip.qr-scanner',
      digest: 'abc',
      itemShortcut: { code: 'KeyS', primary: true, alt: false, shift: true },
      screenShortcut: 'Control+Shift+Q',
    });

    await pluginClient.run({
      id: 'app.uclip.clip-item-encode',
      digest: 'def',
      action: 'qr',
      clip: { id: 'clip-1', expectedRevision: 'rev-1' },
    });
    expect(mocks.invoke).toHaveBeenLastCalledWith('run_plugin', {
      id: 'app.uclip.clip-item-encode',
      digest: 'def',
      action: 'qr',
      clip: { id: 'clip-1', expectedRevision: 'rev-1' },
    });

    await pluginClient.result({ token: 'tok-9', operation: 'save' });
    expect(mocks.invoke).toHaveBeenLastCalledWith('plugin_result', {
      token: 'tok-9',
      operation: 'save',
    });

    const changed = vi.fn();
    await pluginClient.onChanged(changed);
    expect(mocks.listen).toHaveBeenCalledWith('plugins-changed', expect.any(Function));
    expect(changed).toHaveBeenCalledTimes(1);

    const screen = vi.fn();
    await pluginClient.onScreen(screen);
    expect(mocks.listen).toHaveBeenCalledWith('plugin-screen', expect.any(Function));
    expect(screen).toHaveBeenCalledWith({ id: 'app.uclip.qr-scanner', digest: 'abc' });
  });
});
