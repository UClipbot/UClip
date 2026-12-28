import { invoke } from '@tauri-apps/api/core';
import { invokeWithPreview } from './aiStream';
import { listen } from '@tauri-apps/api/event';
import { getLocale } from '../i18n';
import type { MenuPlugin, PluginInfo, PluginRunClip } from './plugins';

export const TRANSLATE_PLUGIN_ID = 'app.uclip.translate';
export type TranslateSelectionEvent = {
  digest: string;
  text: string | null;
};

export type TransformInput =
  | { kind: 'selection'; text: string; plugin: PluginInfo }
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

export function isOfficialTranslationCatalogPlugin(plugin: MenuPlugin) {
  const { manifest } = plugin;
  return (
    manifest.id === TRANSLATE_PLUGIN_ID &&
    plugin.bundled &&
    manifest.apiVersion === 1 &&
    manifest.input === 'text' &&
    manifest.actions[0]?.id === 'auto' &&
    manifest.actions.every((action) => action.output === 'text') &&
    (!plugin.installed || !plugin.enabled || plugin.translationAvailable === true)
  );
}

export function isTranslationPlugin(plugin: MenuPlugin) {
  return plugin.installed && plugin.enabled && isOfficialTranslationCatalogPlugin(plugin);
}

export function findTranslationPlugin(
  plugins: readonly PluginInfo[],
  digest?: string,
): PluginInfo | undefined {
  return plugins.find(
    (plugin) => isTranslationPlugin(plugin) && (digest === undefined || plugin.digest === digest),
  );
}

export function hasTransformChoice(plugin: MenuPlugin, type: string) {
  if (type === 'text' && isTranslationPlugin(plugin)) return true;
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
  action: string,
  previewToken?: string,
  goal = '',
) {
  const { plugin } = input;
  const ref = { id: plugin.manifest.id, digest: plugin.digest, action };
  if (input.kind === 'selection' || ref.id === TRANSLATE_PLUGIN_ID) {
    if (!isTranslationPlugin(plugin) || !plugin.manifest.actions.some((a) => a.id === action))
      throw 'changed';
    return input.kind === 'selection'
      ? { kind: input.kind, text: input.text, plugin: ref }
      : { kind: input.kind, clip: input.clip, plugin: ref };
  }
  const { clip } = input;
  const image = plugin.manifest.id === 'app.uclip.image';
  const allowedActions = image ? imageActions : tools.get(plugin.manifest.id);
  if (
    !hasTransformChoice(plugin, image ? 'image' : 'text') ||
    !allowedActions?.has(action) ||
    !plugin.manifest.actions.some((a) => a.id === action)
  )
    throw 'changed';
  if (ref.id === 'app.uclip.jwt' || ref.id === 'app.uclip.hash')
    return { kind: 'guide' as const, plugin: ref, language: getLocale() };
  if (image) return { kind: 'image' as const, clip, plugin: ref, goal };
  if (ref.id === 'app.uclip.redact') {
    if (!previewToken) throw 'changed';
    return { kind: 'redacted' as const, token: previewToken, plugin: ref };
  }
  return { kind: 'plugin' as const, clip, plugin: ref };
}

export type TranslationSettings = {
  shortcut: string | null;
  floating: boolean;
  available: boolean;
  canFloat: boolean;
};

export const transformClient = {
  run(
    requestId: string,
    revision: string,
    source: ReturnType<typeof transformSource>,
    onDelta?: (delta: string) => void,
  ) {
    return invokeWithPreview<string>('ai_transform', { requestId, revision, source }, onDelta);
  },
  copy: (requestId: string) => invoke<void>('copy_transform', { requestId }),
  onSelection: (handler: (payload: TranslateSelectionEvent) => void) =>
    listen<TranslateSelectionEvent>('translate-selection', ({ payload }) => {
      if (
        payload &&
        typeof payload === 'object' &&
        typeof payload.digest === 'string' &&
        (payload.text === null || typeof payload.text === 'string')
      ) {
        handler(payload);
      }
    }),
  settings: () => invoke<TranslationSettings>('translation_settings'),
  save: (shortcut: string | null, floating: boolean) =>
    invoke<TranslationSettings>('update_translation_settings', { request: { shortcut, floating } }),
  translate: () => invoke<void>('translate_button'),
};
