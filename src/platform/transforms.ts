import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { PluginInfo, PluginRunClip } from './plugins';

export const targets = ['auto', 'zh', 'en', 'ja', 'ko', 'fr', 'de', 'es', 'ru'] as const;
export type Target = (typeof targets)[number];
export type TransformInput =
  | { kind: 'selection'; text: string }
  | { kind: 'item'; clip: PluginRunClip; excerpt: string }
  | { kind: 'plugin'; clip: PluginRunClip; excerpt: string; plugin: PluginInfo };

const tools = new Set([
  'app.uclip.text-cleanup',
  'app.uclip.table',
  'app.uclip.copy-file',
  'app.uclip.json',
  'app.uclip.timestamp',
  'app.uclip.naming',
  'app.uclip.url',
  'app.uclip.extract',
  'app.uclip.redact',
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
  if (
    !hasTransformChoice(plugin, image ? 'image' : 'text') ||
    !plugin.manifest.actions.some((a) => a.id === action)
  )
    throw 'changed';
  const ref = { id: plugin.manifest.id, digest: plugin.digest, action };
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
