import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { beforeEach, describe, expect, test, vi } from 'vitest';
import { PluginCopyOverlay, type PluginCopyBannerState } from '../components/PluginCopyOverlay';
import PluginMarketView from '../components/PluginMarketView';
import { GlobalShortcutSettings } from '../components/GlobalShortcutSettings';
import type { Clip } from '../demo/clips';
import { setLocale, translate } from '../i18n';
import { chinese, english } from '../i18n/messages';
import { inlinePluginActionsForClip, parseHistoryDisplay } from './historyDisplay';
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
  PLUGIN_COPY_AUTO_CLOSE_MS,
  PLUGIN_COPY_TOKEN_TTL_MS,
  PLUGIN_ERROR_CODES,
  PLUGIN_RECORDING_TOKEN_START,
  actionInputFor,
  clipMatchesInput,
  enabledActionsForClip,
  enabledPluginActionsForClip,
  enabledPluginsForClip,
  enabledScreenPlugins,
  findScreenShortcutConflict,
  formatPluginByteSize,
  isDirectCopyPlugin,
  isPluginCopyReceipt,
  isPluginStillActive,
  isSafePngDataUrl,
  localizedPluginLabel,
  matchPluginItemShortcut,
  parsePluginErrorCode,
  pluginActionDescriptionKey,
  pluginActionLabel,
  pluginClient,
  pluginCopiedToastKey,
  pluginCopyAvailableOperations,
  pluginCopyBannerTitleKey,
  pluginCopySummaryParts,
  pluginErrorMessageKey,
  pluginPermissionKey,
  pluginSelectClipMessageKey,
  primaryPluginAction,
  recordPluginItemShortcut,
  sanitizePluginLabel,
  sanitizeReceiptFileName,
  shortDigest,
  shouldPausePluginCopyAutoClose,
  supportsScreenShortcut,
  validatePluginCopyPreview,
  validatePluginItemShortcut,
  type PluginCopyReceipt,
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

const base64Plugin: PluginInfo = {
  manifest: {
    apiVersion: 2,
    id: 'app.uclip.base64',
    version: '1.1.0',
    author: 'UClip',
    name: { zh: 'Base64 编解码', en: 'Base64' },
    description: { zh: '单条记录 Base64 编解码', en: 'Encode or decode a single clip in Base64' },
    input: 'item',
    actions: [
      {
        id: 'encode',
        name: { zh: '编码为 Base64', en: 'Encode as Base64' },
        input: 'item',
        output: 'text',
      },
      {
        id: 'decode',
        name: { zh: 'Base64 解码', en: 'Decode Base64' },
        input: 'text',
        output: 'bytes',
      },
      {
        id: 'decode-file',
        name: { zh: 'Base64 解码为文件', en: 'Decode Base64 as file' },
        input: 'text',
        output: 'bytes',
      },
      {
        id: 'encode-url',
        name: { zh: '编码为 Base64URL', en: 'Encode as Base64URL' },
        input: 'item',
        output: 'text',
      },
      {
        id: 'encode-data-url',
        name: { zh: '编码为 Data URL', en: 'Encode as data URL' },
        input: 'item',
        output: 'text',
      },
      {
        id: 'decode-text',
        name: { zh: 'Base64 解码为文本', en: 'Decode Base64 as text' },
        input: 'text',
        output: 'text',
      },
    ],
  },
  digest: 'c'.repeat(64),
  installed: true,
  enabled: true,
  bundled: true,
  update: null,
  itemShortcut: { code: 'KeyB', primary: true, alt: false, shift: true },
  screenShortcut: null,
  screenAvailable: false,
};

const imageToolboxPlugin: PluginInfo = {
  manifest: {
    apiVersion: 2,
    id: 'app.uclip.image-toolbox',
    version: '1.0.0',
    author: 'UClip',
    name: { zh: '图片工具箱', en: 'Image Toolbox' },
    description: {
      zh: '本地转换、缩放和压缩图片',
      en: 'Convert, resize, and compress images locally',
    },
    input: 'item',
    actions: [
      {
        id: 'to-jpg',
        name: { zh: '转为 JPG 文件', en: 'Convert to JPG file' },
        input: 'image',
        output: 'bytes',
      },
      {
        id: 'resize-half',
        name: { zh: '缩放到 50%', en: 'Resize to 50%' },
        input: 'image',
        output: 'bytes',
      },
    ],
  },
  digest: 'd'.repeat(64),
  installed: true,
  enabled: true,
  bundled: true,
  update: null,
  itemShortcut: { code: 'KeyI', primary: true, alt: false, shift: true },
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
  test('maps fixed Rust error codes to bilingual i18n messages', () => {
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
    expect(
      findScreenShortcutConflict('Control+Alt+T', 'linux', {
        ...options,
        translationShortcut: 'Ctrl+Alt+T',
      }),
    ).toBe(true);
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
    expect(inlinePluginActionsForClip(all, textClip).map(({ plugin }) => plugin)).toEqual([
      clipEncode,
    ]);
    expect(inlinePluginActionsForClip(all, imageClip).map(({ plugin }) => plugin)).toEqual([
      qrScanner,
    ]);
    expect(inlinePluginActionsForClip(all, { ...textClip, deleted: true })).toEqual([]);
    expect(inlinePluginActionsForClip(all, { ...textClip, revision: undefined })).toEqual([]);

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

  test('filters v2 actions per action input, excludes screen shortcuts, and resolves bilingual copy keys', () => {
    const all = [qrScanner, clipEncode, base64Plugin];
    const fileClip: Clip = { ...textClip, id: 'clip-file-1', type: 'file' };

    expect(isDirectCopyPlugin(base64Plugin)).toBe(true);
    expect(isDirectCopyPlugin(qrScanner)).toBe(false);
    expect(supportsScreenShortcut(base64Plugin)).toBe(false);
    expect(supportsScreenShortcut(qrScanner)).toBe(true);
    expect(enabledScreenPlugins(all).map((p) => p.manifest.id)).toEqual(['app.uclip.qr-scanner']);

    // Text clip sees all 6 Base64 actions + clipEncode.
    expect(enabledActionsForClip(base64Plugin, textClip).map((a) => a.id)).toEqual([
      'encode',
      'decode',
      'decode-file',
      'encode-url',
      'encode-data-url',
      'decode-text',
    ]);
    expect(
      enabledPluginActionsForClip(all, textClip).map(
        ({ plugin, action, isPrimary }) => `${plugin.manifest.id}:${action.id}:${isPrimary}`,
      ),
    ).toEqual([
      'app.uclip.clip-item-encode:qr:true',
      'app.uclip.base64:encode:true',
      'app.uclip.base64:decode:false',
      'app.uclip.base64:decode-file:false',
      'app.uclip.base64:encode-url:false',
      'app.uclip.base64:encode-data-url:false',
      'app.uclip.base64:decode-text:false',
    ]);

    // Image clips support the three encoders and the QR scanner.
    expect(enabledActionsForClip(base64Plugin, imageClip).map((a) => a.id)).toEqual([
      'encode',
      'encode-url',
      'encode-data-url',
    ]);
    expect(
      enabledPluginActionsForClip(all, imageClip).map(
        ({ plugin, action, isPrimary }) => `${plugin.manifest.id}:${action.id}:${isPrimary}`,
      ),
    ).toEqual([
      'app.uclip.qr-scanner:scan:true',
      'app.uclip.base64:encode:true',
      'app.uclip.base64:encode-url:false',
      'app.uclip.base64:encode-data-url:false',
    ]);

    // File clip and deleted/unversioned clips see no v2 actions.
    expect(enabledActionsForClip(base64Plugin, fileClip)).toEqual([]);
    expect(enabledActionsForClip(base64Plugin, { ...textClip, deleted: true })).toEqual([]);
    expect(enabledActionsForClip(base64Plugin, { ...textClip, revision: undefined })).toEqual([]);

    // Single-record shortcut input check matches both text and image for action 0 (`item`), rejects file.
    const primary = primaryPluginAction(base64Plugin)!;
    const primaryInput = actionInputFor(base64Plugin, primary);
    expect(primaryInput).toBe('item');
    expect(clipMatchesInput('text', primaryInput)).toBe(true);
    expect(clipMatchesInput('image', primaryInput)).toBe(true);
    expect(clipMatchesInput('file', primaryInput)).toBe(false);
    expect(
      matchPluginItemShortcut(
        {
          code: 'KeyB',
          ctrlKey: true,
          metaKey: false,
          altKey: false,
          shiftKey: true,
          isComposing: false,
          repeat: false,
        },
        all,
        false,
      )?.manifest.id,
    ).toBe('app.uclip.base64');

    // Every new bilingual i18n key resolves in both locales.
    const keys = [
      pluginPermissionKey(base64Plugin.manifest),
      pluginSelectClipMessageKey('item'),
      pluginCopiedToastKey('text'),
      pluginCopiedToastKey('image'),
      pluginCopiedToastKey('file'),
      'plugin_item_shortcut_copy_hint',
      'plugin_menu_copy_hint',
      'plugin_menu_copy_shortcut_0',
      'plugin_menu_copy_title_0',
      'plugin_running_copy',
      ...base64Plugin.manifest.actions.map((action) =>
        pluginActionDescriptionKey(base64Plugin.manifest, action),
      ),
      pluginActionDescriptionKey(base64Plugin.manifest, {
        id: 't2t',
        name: { zh: 't', en: 't' },
        input: 'text',
        output: 'text',
      }),
      pluginActionDescriptionKey(base64Plugin.manifest, {
        id: 'i2b',
        name: { zh: 'i', en: 'i' },
        input: 'item',
        output: 'bytes',
      }),
    ];
    for (const key of keys) {
      expect(translate('en', key)).not.toBe(key);
      expect(translate('zh-CN', key)).not.toBe(key);
    }
  });

  test('filters v2 image-input actions only for images, forbids screen capture, and resolves bilingual labels', () => {
    const all = [qrScanner, clipEncode, base64Plugin, imageToolboxPlugin];
    const fileClip: Clip = { ...textClip, id: 'clip-file-1', type: 'file' };
    const mixedV2Plugin: PluginInfo = {
      ...base64Plugin,
      manifest: {
        ...base64Plugin.manifest,
        id: 'org.example.mixed-v2',
        actions: [
          {
            id: 'any',
            name: { zh: '通用', en: 'Any' },
            input: 'item',
            output: 'text',
          },
          {
            id: 'text-only',
            name: { zh: '仅文本', en: 'Text only' },
            input: 'text',
            output: 'bytes',
          },
          {
            id: 'image-only',
            name: { zh: '仅图片', en: 'Image only' },
            input: 'image',
            output: 'bytes',
          },
        ],
      },
    };
    const textOnlyV2Manifest = {
      ...base64Plugin.manifest,
      id: 'app.uclip.table',
      actions: [
        {
          id: 'to-csv',
          name: { zh: '转为 CSV', en: 'Convert to CSV' },
          input: 'text' as const,
          output: 'text' as const,
        },
      ],
    };

    expect(isDirectCopyPlugin(imageToolboxPlugin)).toBe(true);
    expect(supportsScreenShortcut(imageToolboxPlugin)).toBe(false);
    expect(enabledScreenPlugins(all).map((p) => p.manifest.id)).toEqual(['app.uclip.qr-scanner']);

    // Image-only v2 plugin is hidden on text/file/deleted/unversioned clips and shown on images.
    expect(enabledActionsForClip(imageToolboxPlugin, textClip)).toEqual([]);
    expect(enabledActionsForClip(imageToolboxPlugin, fileClip)).toEqual([]);
    expect(enabledActionsForClip(imageToolboxPlugin, { ...imageClip, deleted: true })).toEqual([]);
    expect(
      enabledActionsForClip(imageToolboxPlugin, { ...imageClip, revision: undefined }),
    ).toEqual([]);
    expect(enabledActionsForClip(imageToolboxPlugin, imageClip).map((a) => a.id)).toEqual([
      'to-jpg',
      'resize-half',
    ]);
    expect(enabledPluginsForClip(all, textClip).map((p) => p.manifest.id)).toEqual([
      'app.uclip.clip-item-encode',
      'app.uclip.base64',
    ]);
    expect(enabledPluginsForClip(all, imageClip).map((p) => p.manifest.id)).toEqual([
      'app.uclip.qr-scanner',
      'app.uclip.base64',
      'app.uclip.image-toolbox',
    ]);
    expect(
      enabledPluginActionsForClip(all, imageClip)
        .filter(({ plugin }) => plugin.manifest.id === imageToolboxPlugin.manifest.id)
        .map(({ action, isPrimary }) => `${action.id}:${isPrimary}`),
    ).toEqual(['to-jpg:true', 'resize-half:false']);

    // Mixed v2 plugin filters each action by its declared input.
    expect(enabledActionsForClip(mixedV2Plugin, textClip).map((a) => a.id)).toEqual([
      'any',
      'text-only',
    ]);
    expect(enabledActionsForClip(mixedV2Plugin, imageClip).map((a) => a.id)).toEqual([
      'any',
      'image-only',
    ]);

    // Primary action input check matches image only and rejects text/file.
    const primary = primaryPluginAction(imageToolboxPlugin)!;
    const primaryInput = actionInputFor(imageToolboxPlugin, primary);
    expect(primaryInput).toBe('image');
    expect(clipMatchesInput('image', primaryInput)).toBe(true);
    expect(clipMatchesInput('text', primaryInput)).toBe(false);
    expect(clipMatchesInput('file', primaryInput)).toBe(false);
    expect(pluginSelectClipMessageKey(primaryInput)).toBe('plugin_select_single_image_clip');

    // Permission and action description keys differentiate v2 image-only from item/text and v1.
    expect(pluginPermissionKey(clipEncode.manifest)).toBe('plugin_permission_text');
    expect(pluginPermissionKey(qrScanner.manifest)).toBe('plugin_permission_image');
    expect(pluginPermissionKey(base64Plugin.manifest)).toBe('plugin_permission_item_copy');
    expect(pluginPermissionKey(textOnlyV2Manifest)).toBe('plugin_permission_item_copy');
    expect(pluginPermissionKey(mixedV2Plugin.manifest)).toBe('plugin_permission_item_copy');
    expect(pluginPermissionKey(imageToolboxPlugin.manifest)).toBe('plugin_permission_image_copy');
    expect(
      pluginActionDescriptionKey(
        imageToolboxPlugin.manifest,
        imageToolboxPlugin.manifest.actions[0]!,
      ),
    ).toBe('plugin_action_v2_image_to_bytes');

    for (const key of [
      'plugin_permission_image_copy',
      'plugin_action_v2_image_to_bytes',
      'plugin_select_single_image_clip',
    ]) {
      expect(translate('en', key)).not.toBe(key);
      expect(translate('zh-CN', key)).not.toBe(key);
    }
    expect(translate('en', 'plugin_permission_image_copy').toLowerCase()).not.toContain('screen');
    expect(translate('zh-CN', 'plugin_permission_image_copy')).not.toContain('屏幕');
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
    await expect(pluginClient.refreshMarket()).rejects.toBe('disabled');
    await expect(
      pluginClient.installMarket({
        ...qrScanner,
        offer: { tag: 'v1.0.0', manifest: qrScanner.manifest, digest: 'offer' },
      }),
    ).rejects.toBe('disabled');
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

    await pluginClient.refreshMarket();
    expect(mocks.invoke).toHaveBeenLastCalledWith('refresh_plugin_market', {});
    await expect(pluginClient.installMarket(qrScanner)).rejects.toBe('changed');
    for (const installed of [true, false]) {
      await pluginClient.installMarket({
        ...qrScanner,
        installed,
        offer: { tag: 'v1.0.0', manifest: qrScanner.manifest, digest: 'offer' },
      });
      expect(mocks.invoke).toHaveBeenLastCalledWith('install_market_plugin', {
        id: qrScanner.manifest.id,
        digest: 'offer',
        currentDigest: installed ? qrScanner.digest : null,
      });
    }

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

  test('extends plugin_result IPC for v2 copy receipt and follow-up operations without new commands', async () => {
    mocks.isTauri.mockReturnValue(true);

    const textReceipt: PluginCopyReceipt = {
      token: 'receipt-tok-1',
      kind: 'text',
      size: 1229,
      width: null,
      height: null,
      fileName: null,
      canCopyText: true,
    };
    const fileReceipt: PluginCopyReceipt = {
      token: 'receipt-tok-1',
      kind: 'file',
      size: 1229,
      width: null,
      height: null,
      fileName: 'decoded_20261218_104521.txt',
      canCopyText: true,
    };

    for (const [token, operation, reply] of [
      ['v1-tok', 'copy', null],
      ['v2-run-tok', 'copy', textReceipt],
      [textReceipt.token, 'preview', 'hello plain text'],
      [textReceipt.token, 'copyFile', fileReceipt],
      [fileReceipt.token, 'openFolder', null],
      [fileReceipt.token, 'copyText', textReceipt],
      [textReceipt.token, 'saveAs', false],
      [textReceipt.token, 'saveAs', true],
      [textReceipt.token, 'dismiss', null],
    ] as const) {
      mocks.invoke.mockResolvedValueOnce(reply);
      expect(await pluginClient.result({ token, operation })).toEqual(reply);
      expect(mocks.invoke).toHaveBeenLastCalledWith('plugin_result', { token, operation });
    }

    mocks.isTauri.mockReturnValue(false);
    for (const operation of ['preview', 'copyFile', 'copyText', 'openFolder', 'saveAs'] as const) {
      await expect(pluginClient.result({ token: 'tok', operation })).rejects.toBe('disabled');
    }
  });
});

describe('v2 copy receipt helpers, preview safety, and overlay rendering', () => {
  test('validates PluginCopyReceipt shapes and sanitizes untrusted file names', () => {
    expect(
      isPluginCopyReceipt({
        token: 'tok-1',
        kind: 'text',
        size: 120,
        width: null,
        height: null,
        fileName: null,
        canCopyText: true,
      }),
    ).toBe(true);
    expect(
      isPluginCopyReceipt({
        token: 'tok-2',
        kind: 'image',
        size: 4096,
        width: 1920,
        height: 1080,
        fileName: null,
        canCopyText: false,
      }),
    ).toBe(true);
    expect(isPluginCopyReceipt(null)).toBe(false);
    expect(isPluginCopyReceipt({ token: '', kind: 'text', size: 1 })).toBe(false);
    expect(
      isPluginCopyReceipt({
        token: 'tok-3',
        kind: 'file',
        size: -1,
        width: null,
        height: null,
        fileName: 'a.pdf',
        canCopyText: false,
      }),
    ).toBe(false);
    expect(
      isPluginCopyReceipt({
        token: 'tok-4',
        kind: 'image',
        size: 10,
        width: 0,
        height: 10,
        fileName: null,
        canCopyText: false,
      }),
    ).toBe(false);

    expect(sanitizeReceiptFileName('decoded_20261218_104521.pdf')).toBe(
      'decoded_20261218_104521.pdf',
    );
    expect(sanitizeReceiptFileName('../../secret/evil\u202e\n.pdf')).toBe('evil .pdf');
    expect(sanitizeReceiptFileName('C:\\temp\\..\\report.txt')).toBe('report.txt');
    expect(sanitizeReceiptFileName('..')).toBe('');
    expect(sanitizeReceiptFileName(null)).toBe('');
  });

  test('formats byte sizes, summary metadata, action matrix, pause rules, and plugin active checks', () => {
    expect(PLUGIN_COPY_AUTO_CLOSE_MS).toBe(7_000);
    expect(PLUGIN_COPY_TOKEN_TTL_MS).toBe(120_000);

    expect(formatPluginByteSize(0, 'en')).toBe('0 B');
    expect(formatPluginByteSize(512, 'en')).toBe('512 B');
    expect(formatPluginByteSize(1229, 'en')).toBe('1.2 KB');
    expect(formatPluginByteSize(328 * 1024, 'en')).toBe('328 KB');
    expect(formatPluginByteSize(1.5 * 1024 * 1024, 'en')).toBe('1.5 MB');

    expect(
      pluginCopySummaryParts(
        {
          token: 't1',
          kind: 'text',
          size: 1229,
          width: null,
          height: null,
          fileName: null,
          canCopyText: true,
        },
        'en',
      ),
    ).toEqual(['1.2 KB']);
    expect(
      pluginCopySummaryParts(
        {
          token: 't2',
          kind: 'image',
          size: 128 * 1024,
          width: 1920,
          height: 1080,
          fileName: null,
          canCopyText: false,
        },
        'en',
      ),
    ).toEqual(['1920 × 1080', '128 KB']);

    expect(pluginCopyAvailableOperations({ kind: 'text', canCopyText: true })).toEqual([
      'preview',
      'copyFile',
      'saveAs',
    ]);
    expect(pluginCopyAvailableOperations({ kind: 'image', canCopyText: false })).toEqual([
      'preview',
      'copyFile',
      'saveAs',
    ]);
    expect(pluginCopyAvailableOperations({ kind: 'file', canCopyText: false })).toEqual([
      'openFolder',
      'saveAs',
    ]);
    expect(pluginCopyAvailableOperations({ kind: 'file', canCopyText: true })).toEqual([
      'openFolder',
      'copyText',
      'saveAs',
    ]);

    const idle = { hovered: false, focused: false, busy: false, previewOpen: false };
    expect(shouldPausePluginCopyAutoClose(idle)).toBe(false);
    for (const reason of Object.keys(idle)) {
      expect(shouldPausePluginCopyAutoClose({ ...idle, [reason]: true })).toBe(true);
    }

    expect(isPluginStillActive([base64Plugin], base64Plugin.manifest.id, base64Plugin.digest)).toBe(
      true,
    );
    expect(
      isPluginStillActive(
        [{ ...base64Plugin, enabled: false }],
        base64Plugin.manifest.id,
        base64Plugin.digest,
      ),
    ).toBe(false);
    expect(
      isPluginStillActive(
        [{ ...base64Plugin, digest: 'd'.repeat(64) }],
        base64Plugin.manifest.id,
        base64Plugin.digest,
      ),
    ).toBe(false);
    expect(isPluginStillActive([], base64Plugin.manifest.id, base64Plugin.digest)).toBe(false);
  });

  test('validates active preview payloads and enforces isSafePngDataUrl for images', () => {
    expect(validatePluginCopyPreview('text', 'https://example.com\nline 2')).toEqual({
      ok: true,
      value: 'https://example.com\nline 2',
    });
    expect(validatePluginCopyPreview('text', null)).toEqual({
      ok: false,
      errorKey: 'plugin_error_failed',
    });
    expect(validatePluginCopyPreview('image', 'data:image/png;base64,iVBORw0KGgo=')).toEqual({
      ok: true,
      value: 'data:image/png;base64,iVBORw0KGgo=',
    });
    expect(validatePluginCopyPreview('image', 'data:image/svg+xml;base64,PHN2Zz4=')).toEqual({
      ok: false,
      errorKey: 'plugin_error_failed',
    });
    expect(validatePluginCopyPreview('image', 'javascript:alert(1)')).toEqual({
      ok: false,
      errorKey: 'plugin_error_failed',
    });
  });

  test('resolves all new v2 copy overlay bilingual i18n keys', () => {
    const keys = [
      pluginCopyBannerTitleKey('text'),
      pluginCopyBannerTitleKey('image'),
      pluginCopyBannerTitleKey('file'),
      'plugin_copy_banner_region',
      'plugin_copy_action_preview',
      'plugin_copy_action_copy_file',
      'plugin_copy_action_copy_text',
      'plugin_copy_action_open_folder',
      'plugin_copy_action_save_as',
      'plugin_copy_preview_title_0',
      'plugin_copy_partial_preview',
      'plugin_copy_opened_folder',
      'plugin_copy_saved_as',
      'plugin_copy_expired',
    ];
    for (const key of keys) {
      expect(translate('en', key)).not.toBe(key);
      expect(translate('zh-CN', key)).not.toBe(key);
    }
  });

  test('renders v2 floating overlay per receipt kind without fetching or showing body/thumbnail by default', () => {
    setLocale('en');
    const makeBanner = (
      receipt: PluginCopyReceipt,
      feedback: PluginCopyBannerState['feedback'] = null,
    ): PluginCopyBannerState => ({
      pluginId: base64Plugin.manifest.id,
      pluginDigest: base64Plugin.digest,
      pluginName: base64Plugin.manifest.name,
      actionName: base64Plugin.manifest.actions[1]!.name,
      actionId: 'decode',
      receipt,
      createdAt: 1_700_000_000_000,
      busy: false,
      feedback,
      revision: 0,
    });

    const renderBanner = (banner: PluginCopyBannerState) =>
      renderToStaticMarkup(
        createElement(PluginCopyOverlay, {
          banner,
          preview: null,
          onOperation: () => {},
          onDismiss: () => {},
          onClosePreview: () => {},
        }),
      );

    const textHtml = renderBanner(
      makeBanner({
        token: 'tok-text',
        kind: 'text',
        size: 1229,
        width: null,
        height: null,
        fileName: null,
        canCopyText: true,
      }),
    );
    expect(textHtml).toContain('data-testid="plugin-copy-banner"');
    expect(textHtml).toContain('Text copied · 1.2 KB');
    expect(textHtml).toContain('data-testid="plugin-copy-preview"');
    expect(textHtml).toContain('data-testid="plugin-copy-as-file"');
    expect(textHtml).toContain('data-testid="plugin-copy-save-as"');
    expect(textHtml).toContain('data-testid="plugin-copy-close"');
    expect(textHtml).not.toContain('data-testid="plugin-copy-open-folder"');
    expect(textHtml).not.toContain('data-testid="plugin-copy-as-text"');
    expect(textHtml).not.toContain('data-testid="plugin-copy-preview-modal"');
    expect(textHtml).not.toContain('<img');

    const imageHtml = renderBanner(
      makeBanner({
        token: 'tok-img',
        kind: 'image',
        size: 128 * 1024,
        width: 1920,
        height: 1080,
        fileName: null,
        canCopyText: false,
      }),
    );
    expect(imageHtml).toContain('Image copied · 1920 × 1080 · 128 KB');
    expect(imageHtml).toContain('data-testid="plugin-copy-preview"');
    expect(imageHtml).toContain('data-testid="plugin-copy-as-file"');
    expect(imageHtml).toContain('data-testid="plugin-copy-save-as"');
    expect(imageHtml).not.toContain('<img');

    const binaryFileHtml = renderBanner(
      makeBanner({
        token: 'tok-pdf',
        kind: 'file',
        size: 328 * 1024,
        width: null,
        height: null,
        fileName: '../decoded_20261218_104521.pdf',
        canCopyText: false,
      }),
    );
    expect(binaryFileHtml).toContain('File copied · 328 KB');
    expect(binaryFileHtml).toContain('data-testid="plugin-copy-filename"');
    expect(binaryFileHtml).toContain('decoded_20261218_104521.pdf');
    expect(binaryFileHtml).not.toContain('../');
    expect(binaryFileHtml).toContain('data-testid="plugin-copy-open-folder"');
    expect(binaryFileHtml).toContain('data-testid="plugin-copy-save-as"');
    expect(binaryFileHtml).toContain('data-testid="plugin-copy-close"');
    expect(binaryFileHtml).not.toContain('data-testid="plugin-copy-as-text"');
    expect(binaryFileHtml).not.toContain('data-testid="plugin-copy-preview"');

    const textFileHtml = renderBanner(
      makeBanner(
        {
          token: 'tok-txt-file',
          kind: 'file',
          size: 64,
          width: null,
          height: null,
          fileName: 'decoded.txt',
          canCopyText: true,
        },
        { kind: 'error', message: 'plugin_error_storage' },
      ),
    );
    expect(textFileHtml).toContain('data-testid="plugin-copy-as-text"');
    expect(textFileHtml).toContain('data-testid="plugin-copy-feedback"');
    expect(textFileHtml).toContain('role="alert"');
  });
});

test('history shows text line counts by default and respects a saved opt-out', () => {
  expect(parseHistoryDisplay(null).lineCounts).toBe(true);
  expect(parseHistoryDisplay('{"rowNumbers":false}').lineCounts).toBe(true);
  expect(parseHistoryDisplay('{"lineCounts":false}').lineCounts).toBe(false);
});

test('history display preserves the default list and bounds stored hover selections', () => {
  expect(parseHistoryDisplay('invalid')).toEqual({
    sourceIcons: true,
    rowNumbers: true,
    lineCounts: true,
    inlineCopy: true,
    inlinePin: true,
    inlineDelete: true,
    inlineMore: true,
    hoverPlugins: [],
  });
  expect(
    parseHistoryDisplay(
      JSON.stringify({
        sourceIcons: false,
        rowNumbers: false,
        lineCounts: true,
        inlineCopy: false,
        inlinePin: false,
        inlineDelete: false,
        inlineMore: false,
        hoverPlugins: [null, 'a', 2, 'a', 'b', 'c', 'd'],
      }),
    ),
  ).toEqual({
    sourceIcons: false,
    rowNumbers: false,
    lineCounts: true,
    inlineCopy: false,
    inlinePin: false,
    inlineDelete: false,
    inlineMore: false,
    hoverPlugins: ['a', 'b', 'c'],
  });
});

test('global shortcut settings no longer render translation controls and obsolete translation keys are removed', () => {
  setLocale('en');
  const html = renderToStaticMarkup(
    createElement(GlobalShortcutSettings, {
      desktop: { status: null, busy: false, error: '' },
      quickPaste: {
        snapshot: null,
        busy: false,
        error: '',
        save: async () => undefined,
      } as unknown as Parameters<typeof GlobalShortcutSettings>[0]['quickPaste'],
      os: 'linux',
      saveMainShortcut: async () => undefined,
    }),
  );
  expect(html).toContain('id="main-window-shortcut"');
  expect(html).toContain('id="quick-paste-shortcut"');
  expect(html).not.toContain('id="translation-shortcut"');
  expect(html).not.toContain('data-testid="translation-save"');
  expect(html).not.toContain('data-testid="translation-floating"');

  for (const key of [
    'plugin_permission_translate',
    'plugin_item_shortcut_translate_hint',
    'plugin_offline_notice',
    'translation_shortcut',
  ]) {
    expect(translate('en', key)).not.toBe(key);
    expect(translate('zh-CN', key)).not.toBe(key);
  }
  for (const removed of [
    'translate_item',
    'translation_auto',
    'translation_zh',
    'translation_en',
    'translation_ja',
    'translation_ko',
    'translation_fr',
    'translation_de',
    'translation_es',
    'translation_ru',
  ]) {
    expect(removed in english).toBe(false);
    expect(removed in chinese).toBe(false);
  }
});

test('market renders local and online plugins as collapsed, localized rows', () => {
  const local = {
    ...clipEncode,
    bundled: false,
    manifest: { ...clipEncode.manifest, id: 'local.demo' },
  };
  const remote = {
    ...clipEncode,
    installed: false,
    enabled: false,
    bundled: false,
    offer: { manifest: clipEncode.manifest, tag: 'v1.0.0', digest: clipEncode.digest },
  };
  for (const locale of ['en', 'zh-CN'] as const) {
    setLocale(locale);
    const html = renderToStaticMarkup(
      createElement(PluginMarketView, {
        plugins: [remote, local],
        busy: false,
        refreshing: false,
        marketError: 'plugin_error_marketDisabled',
        marketTag: '',
        downloading: null,
        cardFeedback: { 'local.demo': { kind: 'ok', message: 'market_saved' } },
        onRefresh: vi.fn(),
        onImport: vi.fn(),
        onStopRecording: vi.fn(),
        onChange: vi.fn(),
        renderConfiguration: () => null,
        children: null,
      }),
    );
    expect(html.match(/data-testid="plugin-expand-[^"]+" aria-expanded="false"/g)).toHaveLength(2);
    expect(html).toContain('plugin-configure-local.demo');
    expect(html).toContain('plugin-icon-local.demo');
    expect(html).toContain('pm-icon-neutral');
    expect(html).toContain('plugin-icon-app.uclip.clip-item-encode');
    expect(html).not.toContain('plugin-install-app.uclip.clip-item-encode');
    expect(html).not.toContain('pm-drawer');
    for (const key of [
      'market_saved',
      'market_filter_installed',
      'plugin_error_marketDisabled',
      'market_offline',
      'market_expand_all',
    ]) {
      expect(html).toContain(translate(locale, key));
    }
  }
  setLocale('en');
});

test('offline OCR only accepts a selected image and cannot scan the screen', () => {
  const plugin: PluginInfo = {
    ...qrScanner,
    screenShortcut: null,
    manifest: {
      ...qrScanner.manifest,
      id: 'app.uclip.ocr',
      apiVersion: 2,
      input: 'item',
      actions: [
        { id: 'recognize', name: { zh: '识别', en: 'OCR' }, input: 'image', output: 'bytes' },
      ],
    },
  };
  const [action] = enabledActionsForClip(plugin, imageClip);
  expect(action?.id).toBe('recognize');
  expect(enabledActionsForClip(plugin, textClip)).toEqual([]);
  expect(enabledActionsForClip({ ...plugin, enabled: false }, imageClip)).toEqual([]);
  expect(enabledActionsForClip({ ...plugin, installed: false }, imageClip)).toEqual([]);
  expect(isDirectCopyPlugin(plugin)).toBe(true);
  expect(supportsScreenShortcut(plugin)).toBe(false);
  expect(pluginPermissionKey(plugin.manifest, true)).toBe('plugin_permission_ocr');
  // Before the native plugin existed, an imported Wasm module could have this ID.
  expect(pluginPermissionKey(plugin.manifest, false)).toBe('plugin_permission_image_copy');
  expect(pluginActionDescriptionKey(plugin.manifest, action!, false)).toBe(
    'plugin_action_v2_image_to_bytes',
  );
  expect(pluginActionDescriptionKey(plugin.manifest, action!, true)).toBe('plugin_action_ocr');
});
