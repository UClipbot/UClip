import { readFileSync } from 'node:fs';
import { expect, test } from 'vitest';
import type { Manifest, PluginInfo } from './plugins';
import { hasTransformChoice, transformSource } from './transforms';

const catalog: { packages: { manifest: Manifest }[] } = JSON.parse(
  readFileSync('src-tauri/plugin-market/index.json', 'utf8'),
);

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
      expect(transformSource(input, 'auto', action.id)).toEqual({
        kind: 'plugin',
        clip,
        plugin: { id: plugin.manifest.id, digest: plugin.digest, action: action.id },
      });
    }
    expect(() => transformSource(input, 'auto', 'unknown')).toThrow();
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
      transformSource({ kind: 'plugin', plugin, clip, excerpt: 'private' }, 'auto', foreign),
    ).toThrow('changed');
  }
});

test('privacy review uses only a preview token and cannot use the original record', () => {
  const plugin = installed('redact');
  const input = { kind: 'plugin' as const, plugin, clip, excerpt: 'private' };
  expect(() => transformSource(input, 'auto', 'mask')).toThrow();
  expect(transformSource(input, 'auto', 'mask', 'safe-preview')).toEqual({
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
  expect(transformSource(input, 'auto', 'half', undefined, 'print')).toEqual({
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
      expect(transformSource(input, 'auto', action.id, 'preview', 'private goal')).toEqual({
        kind: 'guide',
        plugin: { id: plugin.manifest.id, digest: plugin.digest, action: action.id },
        language: expect.stringMatching(/^(zh-CN|en)$/),
      });
    }
  }
});
