import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getLocale } from '../i18n';
import type { PluginInfo, PluginRunClip } from './plugins';

export const targets = ['auto', 'zh', 'en', 'ja', 'ko', 'fr', 'de', 'es', 'ru'] as const;
export type Target = (typeof targets)[number];
export type TransformInput =
  | { kind: 'selection'; text: string }
  | { kind: 'item'; clip: PluginRunClip; excerpt: string }
  | { kind: 'plugin'; clip: PluginRunClip; excerpt: string; plugin: PluginInfo };

const imageActions = new Set(['compress', 'half', 'jpeg', 'pdf']);
const tools = new Map<string, ReadonlySet<string>>([
  [
    'app.uclip.text-cleanup',
    new Set([
      'join-lines',
      'trim-lines',
      'remove-empty',
      'deduplicate',
      'compact-spaces',
      'remove-invisible',
    ]),
  ],
  ['app.uclip.table', new Set(['to-tsv', 'to-csv', 'to-markdown', 'to-json'])],
  ['app.uclip.copy-file', new Set(['copy-file'])],
  ['app.uclip.json', new Set(['format', 'minify', 'escape', 'unescape', 'validate'])],
  ['app.uclip.timestamp', new Set(['beijing', 'utc', 'seconds', 'millis', 'from-millis'])],
  ['app.uclip.naming', new Set(['camel', 'pascal', 'snake', 'kebab', 'constant'])],
  ['app.uclip.url', new Set(['clean', 'extract', 'encode', 'decode', 'query'])],
  ['app.uclip.extract', new Set(['emails', 'phones', 'ips', 'links', 'numbers'])],
  ['app.uclip.redact', new Set(['mask'])],
  ['app.uclip.list', new Set(['lines', 'csv', 'json', 'quoted'])],
  ['app.uclip.path', new Set(['windows', 'linux', 'wsl'])],
  [
    'app.uclip.radix',
    new Set(['binary', 'octal', 'decimal', 'hex', 'from-binary', 'from-octal', 'from-hex']),
  ],
  ['app.uclip.color', new Set(['hex', 'rgb', 'hsl'])],
  [
    'app.uclip.unicode',
    new Set(['escape', 'unescape', 'html-encode', 'html-decode', 'utf8-hex', 'from-hex']),
  ],
  ['app.uclip.sql', new Set(['format', 'in-list'])],
  ['app.uclip.hash', new Set(['sha256', 'sha512', 'md5', 'sha1', 'crc32'])],
  ['app.uclip.jwt', new Set(['inspect'])],
  ['app.uclip.config', new Set(['json', 'yaml', 'toml'])],
]);

export function hasTransformChoice(plugin: PluginInfo, type: string) {
  return (
    plugin.installed &&
    plugin.enabled &&
    plugin.bundled &&
    ((type === 'text' && tools.has(plugin.manifest.id)) ||
      (type === 'image' && plugin.manifest.id === 'app.uclip.image'))
  );
}

export function transformSource(
  input: TransformInput,
  target: Target,
  action: string,
  previewToken?: string,
  goal = '',
) {
  if (input.kind === 'selection') return { kind: input.kind, text: input.text, target };
  if (input.kind === 'item') return { kind: input.kind, clip: input.clip, target };
  const { plugin, clip } = input;
  const image = plugin.manifest.id === 'app.uclip.image';
  const allowedActions = image ? imageActions : tools.get(plugin.manifest.id);
  if (
    !hasTransformChoice(plugin, image ? 'image' : 'text') ||
    !allowedActions?.has(action) ||
    !plugin.manifest.actions.some((a) => a.id === action)
  )
    throw 'changed';
  const ref = { id: plugin.manifest.id, digest: plugin.digest, action };
  if (ref.id === 'app.uclip.jwt' || ref.id === 'app.uclip.hash')
    return { kind: 'guide', plugin: ref, language: getLocale() };
  if (image) return { kind: 'image', clip, plugin: ref, goal };
  if (ref.id === 'app.uclip.redact') {
    if (!previewToken) throw 'changed';
    return { kind: 'redacted', token: previewToken, plugin: ref };
  }
  return { kind: input.kind, clip, plugin: ref };
}

export type TranslationSettings = {
  shortcut: string | null;
  floating: boolean;
  available: boolean;
  canFloat: boolean;
};
export const transformClient = {
  run: (requestId: string, revision: string, source: ReturnType<typeof transformSource>) =>
    invoke<string>('ai_transform', { request: { requestId, revision, source } }),
  copy: (requestId: string) => invoke<void>('copy_transform', { requestId }),
  onSelection: (handler: (text: string | null) => void) =>
    listen<string | null>('translate-selection', ({ payload }) => handler(payload)),
  settings: () => invoke<TranslationSettings>('translation_settings'),
  save: (shortcut: string | null, floating: boolean) =>
    invoke<TranslationSettings>('update_translation_settings', { request: { shortcut, floating } }),
  translate: () => invoke<void>('translate_button'),
};
