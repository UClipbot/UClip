import { readFileSync } from 'node:fs';
import { createElement, type ReactNode } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { setLocale } from '../i18n';
import type { Manifest, PluginInfo } from './plugins';

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  listen: vi.fn(),
}));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: mocks.invoke,
  isTauri: () => true,
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: mocks.listen,
}));

vi.mock('../components/Modal', () => ({
  Modal: ({ title, children }: { title: string; children: ReactNode }) =>
    createElement('div', { 'data-modal-title': title }, children),
}));

import { TransformModal } from '../components/TransformModal';
import {
  TRANSLATE_PLUGIN_ID,
  findTranslationPlugin,
  hasTransformChoice,
  isOfficialTranslationCatalogPlugin,
  isTranslationPlugin,
  transformClient,
  transformSource,
} from './transforms';

const catalog: { packages: { manifest: Manifest }[] } = JSON.parse(
  readFileSync('src-tauri/plugin-market/index.json', 'utf8'),
);

const targets = ['auto', 'zh', 'en', 'ja', 'ko', 'fr', 'de', 'es', 'ru'];

function installed(name: string): PluginInfo {
  const entry = catalog.packages.find((item) => item.manifest.id === 'app.uclip.' + name);
  expect(entry, `missing bundled plugin app.uclip.${name} in catalog`).toBeDefined();
  return {
    manifest: entry!.manifest,
    digest: 'installed-digest',
    installed: true,
    bundled: true,
    enabled: true,
    update: null,
    screenShortcut: null,
    itemShortcut: null,
    screenAvailable: false,
  };
}

function officialTranslatePlugin(overrides: Partial<PluginInfo> = {}): PluginInfo {
  return { ...installed('translate'), translationAvailable: true, ...overrides };
}

beforeEach(() => {
  mocks.invoke.mockReset();
  mocks.listen.mockReset();
});

afterEach(() => setLocale('en'));

const clip = { id: 'r', expectedRevision: 'rev' };

test('each shared text action sends identifiers and revision, never a clipped preview', () => {
  for (const name of [
    'copy-file',
    'text-cleanup',
    'table',
    'json',
    'url',
    'timestamp',
    'naming',
    'extract',
    'list',
    'path',
    'radix',
    'color',
    'unicode',
    'sql',
    'config',
  ]) {
    const plugin = installed(name);
    expect(hasTransformChoice(plugin, 'text')).toBe(true);
    expect(hasTransformChoice(plugin, 'image')).toBe(false);
    const input = { kind: 'plugin' as const, plugin, clip, excerpt: 'truncated' };
    for (const action of plugin.manifest.actions) {
      expect(transformSource(input, action.id)).toEqual({
        kind: 'plugin',
        clip,
        plugin: { id: plugin.manifest.id, digest: plugin.digest, action: action.id },
      });
    }
    expect(() => transformSource(input, 'unknown')).toThrow();
    for (const flag of ['bundled', 'enabled', 'installed']) {
      expect(hasTransformChoice({ ...plugin, [flag]: false }, 'text')).toBe(false);
    }
  }
  expect(hasTransformChoice(installed('base64'), 'text')).toBe(false);
});

test('a manifest cannot give a plugin additional AI actions', () => {
  for (const [name, foreign] of [
    ['sql', 'json'],
    ['config', 'format'],
    ['color', 'from-hex'],
    ['path', 'lines'],
  ] as const) {
    const plugin = installed(name);
    plugin.manifest = {
      ...plugin.manifest,
      actions: plugin.manifest.actions.map((action) => ({ ...action, id: foreign })),
    };
    expect(() =>
      transformSource({ kind: 'plugin', plugin, clip, excerpt: 'private' }, foreign),
    ).toThrow('changed');
  }
});

test('privacy review uses only a preview token and cannot use the original record', () => {
  const plugin = installed('redact');
  const input = { kind: 'plugin' as const, plugin, clip, excerpt: 'private' };
  expect(() => transformSource(input, 'mask')).toThrow();
  expect(transformSource(input, 'mask', 'safe-preview')).toEqual({
    kind: 'redacted',
    token: 'safe-preview',
    plugin: { id: plugin.manifest.id, digest: plugin.digest, action: 'mask' },
  });
});

test('image recommendations bind to an image action without preview bytes', () => {
  const plugin = installed('image');
  expect(hasTransformChoice(plugin, 'image')).toBe(true);
  expect(hasTransformChoice(plugin, 'text')).toBe(false);
  const input = { kind: 'plugin' as const, plugin, clip, excerpt: 'private image filename' };
  expect(transformSource(input, 'half', undefined, 'print')).toEqual({
    kind: 'image',
    clip,
    goal: 'print',
    plugin: { id: plugin.manifest.id, digest: plugin.digest, action: 'half' },
  });
});

test('algorithm and JWT explanations omit the selected record and all user data', () => {
  for (const name of ['jwt', 'hash']) {
    const plugin = installed(name);
    const input = { kind: 'plugin' as const, plugin, clip, excerpt: 'token value' };
    for (const action of plugin.manifest.actions) {
      expect(transformSource(input, action.id, 'preview', 'private goal')).toEqual({
        kind: 'guide',
        plugin: { id: plugin.manifest.id, digest: plugin.digest, action: action.id },
        language: expect.stringMatching(/^(zh-CN|en)$/),
      });
    }
  }
});

test('official translation plugin authorizes clip and selection requests and blocks spoofed packages', () => {
  const plugin = officialTranslatePlugin();
  expect(isTranslationPlugin(plugin)).toBe(true);
  expect(isOfficialTranslationCatalogPlugin(plugin)).toBe(true);
  expect(hasTransformChoice(plugin, 'text')).toBe(true);
  expect(hasTransformChoice(plugin, 'image')).toBe(false);
  expect(plugin.manifest.actions.map((a) => a.id)).toEqual([...targets]);
  expect(findTranslationPlugin([plugin], plugin.digest)).toBe(plugin);
  expect(findTranslationPlugin([plugin], 'wrong-digest')).toBeUndefined();

  const clipInput = { kind: 'plugin' as const, plugin, clip, excerpt: 'truncated' };
  const selectionInput = { kind: 'selection' as const, text: 'hello world', plugin };
  for (const target of targets) {
    expect(transformSource(clipInput, target)).toEqual({
      kind: 'plugin',
      clip,
      plugin: { id: TRANSLATE_PLUGIN_ID, digest: plugin.digest, action: target },
    });
    expect(transformSource(selectionInput, target)).toEqual({
      kind: 'selection',
      text: 'hello world',
      plugin: { id: TRANSLATE_PLUGIN_ID, digest: plugin.digest, action: target },
    });
  }
  expect(() => transformSource(clipInput, 'unknown')).toThrow('changed');
  expect(() => transformSource(selectionInput, 'unknown')).toThrow('changed');

  const spoofedVariants: PluginInfo[] = [
    officialTranslatePlugin({ translationAvailable: false }),
    officialTranslatePlugin({ translationAvailable: undefined }),
    officialTranslatePlugin({ bundled: false }),
    officialTranslatePlugin({ installed: false }),
    officialTranslatePlugin({ enabled: false }),
    officialTranslatePlugin({
      manifest: { ...plugin.manifest, id: 'org.evil.translate' },
    }),
    officialTranslatePlugin({
      manifest: { ...plugin.manifest, apiVersion: 2 },
    }),
    officialTranslatePlugin({
      manifest: { ...plugin.manifest, input: 'image' },
    }),
  ];
  for (const variant of spoofedVariants) {
    expect(isTranslationPlugin(variant)).toBe(false);
    expect(hasTransformChoice(variant, 'text')).toBe(false);
    expect(findTranslationPlugin([variant], variant.digest)).toBeUndefined();
    expect(() =>
      transformSource({ kind: 'plugin', plugin: variant, clip, excerpt: 'x' }, 'auto'),
    ).toThrow('changed');
    expect(() =>
      transformSource({ kind: 'selection', text: 'x', plugin: variant }, 'auto'),
    ).toThrow('changed');
  }

  // Catalog entry before install or while disabled keeps permission visibility, while spoofed/tampered does not.
  expect(
    isOfficialTranslationCatalogPlugin(
      officialTranslatePlugin({ installed: false, enabled: false, translationAvailable: false }),
    ),
  ).toBe(true);
  expect(
    isOfficialTranslationCatalogPlugin(
      officialTranslatePlugin({ enabled: false, translationAvailable: false }),
    ),
  ).toBe(true);
  expect(isOfficialTranslationCatalogPlugin(officialTranslatePlugin({ bundled: false }))).toBe(
    false,
  );
  expect(
    isOfficialTranslationCatalogPlugin(officialTranslatePlugin({ translationAvailable: false })),
  ).toBe(false);
});

test('translate-selection listener validates digest and text payload and settings commands keep exact contract', async () => {
  const received: Array<{ digest: string; text: string | null }> = [];
  mocks.listen.mockImplementation(async (_event, cb) => {
    cb({ payload: { digest: 'd1', text: 'hello' } });
    cb({ payload: { digest: 'd2', text: null } });
    cb({ payload: 'legacy-bare-string' });
    cb({ payload: { digest: 123, text: 'bad' } });
    cb({ payload: { digest: 'd3', text: 42 } });
    return () => {};
  });
  await transformClient.onSelection((payload) => received.push(payload));
  expect(mocks.listen).toHaveBeenCalledWith('translate-selection', expect.any(Function));
  expect(received).toEqual([
    { digest: 'd1', text: 'hello' },
    { digest: 'd2', text: null },
  ]);

  mocks.invoke.mockResolvedValue({
    shortcut: 'Control+Alt+T',
    floating: true,
    available: true,
    canFloat: true,
  });
  await transformClient.settings();
  expect(mocks.invoke).toHaveBeenLastCalledWith('translation_settings');
  await transformClient.save('Control+Alt+T', true);
  expect(mocks.invoke).toHaveBeenLastCalledWith('update_translation_settings', {
    request: { shortcut: 'Control+Alt+T', floating: true },
  });
});

test('TransformModal renders bilingual manifest target options without local action for official translate plugin', () => {
  const plugin = officialTranslatePlugin();
  const noop = () => {};

  setLocale('en');
  const enHtml = renderToStaticMarkup(
    createElement(TransformModal, {
      input: { kind: 'plugin', plugin, clip, excerpt: 'Hello world' },
      onClose: noop,
      onLocal: noop,
      onSettings: noop,
    }),
  );
  expect(enHtml).toContain('data-modal-title="Translate"');
  expect(enHtml).toContain('data-testid="translation-target"');
  expect(enHtml).toContain('value="auto" selected=""');
  expect(enHtml).toContain('Chinese ⇄ English');
  expect(enHtml).toContain('Simplified Chinese');
  expect(enHtml).toContain('Japanese');
  expect(enHtml).toContain('data-testid="transform-ai"');
  expect(enHtml).not.toContain('data-testid="transform-local"');

  setLocale('zh-CN');
  const zhHtml = renderToStaticMarkup(
    createElement(TransformModal, {
      input: { kind: 'selection', plugin, text: 'Hello world' },
      onClose: noop,
      onLocal: noop,
      onSettings: noop,
    }),
  );
  expect(zhHtml).toContain('data-modal-title="翻译"');
  expect(zhHtml).toContain('data-testid="translation-target"');
  expect(zhHtml).toContain('中英互译');
  expect(zhHtml).toContain('简体中文');
  expect(zhHtml).toContain('日语');
  expect(zhHtml).not.toContain('data-testid="transform-local"');

  // Non-translation tools keep their local action button and standard action selector.
  setLocale('en');
  const jsonPlugin = installed('json');
  const jsonHtml = renderToStaticMarkup(
    createElement(TransformModal, {
      input: { kind: 'plugin', plugin: jsonPlugin, clip, excerpt: '{"a":1}' },
      onClose: noop,
      onLocal: noop,
      onSettings: noop,
    }),
  );
  expect(jsonHtml).toContain('data-testid="transform-local"');
  expect(jsonHtml).not.toContain('data-testid="translation-target"');
});
