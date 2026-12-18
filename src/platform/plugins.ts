import { invoke, isTauri } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { Clip } from '../demo/clips';
import type { KeyBindings, KeyChord } from '../generated/contracts';
import type { Locale } from '../i18n';
import { formatGlobalShortcut } from './globalShortcut';
import { matchesKey } from './keyboard';

export type Label = {
  zh: string;
  en: string;
};

export type PluginInputKind = 'text' | 'image';
export type PluginOutputKind = 'text' | 'image';

export type PluginAction = {
  id: string;
  name: Label;
  output: PluginOutputKind;
};

export type Manifest = {
  apiVersion: 1;
  id: string;
  version: string;
  author: string;
  name: Label;
  description: Label;
  input: PluginInputKind;
  actions: PluginAction[];
};

export type PluginInfo = {
  manifest: Manifest;
  digest: string;
  installed: boolean;
  enabled: boolean;
  bundled: boolean;
  update: Manifest | null;
  itemShortcut: KeyChord | null;
  screenShortcut: string | null;
  screenAvailable: boolean;
};

export type PluginChangeOperation =
  'install' | 'update' | 'enable' | 'disable' | 'uninstall' | 'import';

export type PluginRunClip = {
  id: string;
  expectedRevision: string;
};

export type PluginRunResult = {
  token: string;
  kind: 'text' | 'image';
  value: string;
};

export type PluginResultOperation = 'copy' | 'save' | 'dismiss';

export type PluginScreenEvent = {
  id: string;
  digest: string;
};

export const PLUGIN_RECORDING_TOKEN_START = 1_000_000_000;

export const PLUGIN_ERROR_CODES = [
  'storage',
  'busy',
  'invalid',
  'disabled',
  'changed',
  'limit',
  'failed',
  'noCode',
  'multiple',
  'screen',
  'clipboard',
  'conflict',
  'restricted',
] as const;

export type PluginErrorCode = (typeof PLUGIN_ERROR_CODES)[number];

const PLUGIN_ERROR_SET: ReadonlySet<string> = new Set(PLUGIN_ERROR_CODES);

const RESERVED_PRIMARY_CODES: ReadonlySet<string> = new Set([
  'KeyA',
  'KeyC',
  'KeyV',
  'KeyX',
  'KeyZ',
  'KeyY',
  'KeyQ',
  'KeyW',
  'KeyH',
]);

// Strip C0/C1 control characters and Unicode bidi overrides from untrusted package metadata.
const UNSAFE_TEXT_RE = /[\u0000-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069]/g;
const PNG_DATA_URL_PREFIX = 'data:image/png;base64,';
const BASE64_BODY_RE = /^[A-Za-z0-9+/]+={0,2}$/;

export function parsePluginErrorCode(error: unknown): PluginErrorCode | 'unknown' {
  if (typeof error === 'string' && PLUGIN_ERROR_SET.has(error)) {
    return error as PluginErrorCode;
  }
  return 'unknown';
}

export function pluginErrorMessageKey(error: unknown): string {
  return `plugin_error_${parsePluginErrorCode(error)}`;
}

export function sanitizePluginLabel(value: string): string {
  return value.replace(UNSAFE_TEXT_RE, ' ').replace(/\s+/g, ' ').trim();
}

export function localizedPluginLabel(label: Label | undefined, locale: Locale): string {
  if (!label) return '';
  const primary = locale === 'zh-CN' ? label.zh : label.en;
  const fallback = locale === 'zh-CN' ? label.en : label.zh;
  return sanitizePluginLabel(primary) || sanitizePluginLabel(fallback);
}

export function shortDigest(digest: string): string {
  const clean = sanitizePluginLabel(digest);
  return clean.length > 12 ? clean.slice(0, 12) : clean;
}

export function isSafePngDataUrl(value: string): boolean {
  if (!value.startsWith(PNG_DATA_URL_PREFIX)) return false;
  const payload = value.slice(PNG_DATA_URL_PREFIX.length);
  return payload.length > 0 && payload.length % 4 === 0 && BASE64_BODY_RE.test(payload);
}

export function primaryPluginAction(plugin: PluginInfo): PluginAction | undefined {
  return plugin.manifest.actions[0];
}

export function pluginActionLabel(
  plugin: PluginInfo,
  action: PluginAction,
  locale: Locale,
): string {
  return (
    localizedPluginLabel(action.name, locale) ||
    localizedPluginLabel(plugin.manifest.name, locale) ||
    sanitizePluginLabel(action.id)
  );
}

export function enabledPluginsForClip(
  plugins: readonly PluginInfo[],
  clip: Clip | undefined,
): PluginInfo[] {
  if (!clip || clip.deleted || !clip.revision) return [];
  if (clip.type !== 'text' && clip.type !== 'image') return [];
  const input: PluginInputKind = clip.type;
  return plugins.filter(
    (plugin) =>
      plugin.installed &&
      plugin.enabled &&
      plugin.manifest.input === input &&
      plugin.manifest.actions.length > 0,
  );
}

export function enabledScreenPlugins(plugins: readonly PluginInfo[]): PluginInfo[] {
  return plugins.filter(
    (plugin) =>
      plugin.installed &&
      plugin.enabled &&
      plugin.manifest.input === 'image' &&
      plugin.manifest.actions.length > 0,
  );
}

export function keyChordKey(chord: KeyChord): string {
  return JSON.stringify([chord.code, chord.primary, chord.alt, chord.shift]);
}

export function isValidPluginItemKeyCode(code: string): boolean {
  return /^(Key[A-Z]|Digit[0-9])$/.test(code);
}

export function recordPluginItemShortcut(
  event: Pick<
    KeyboardEvent,
    'code' | 'ctrlKey' | 'metaKey' | 'altKey' | 'shiftKey' | 'isComposing' | 'repeat'
  > & { keyCode?: number; getModifierState?: (key: string) => boolean },
  mac: boolean,
): { chord: KeyChord; error?: never } | { error: string; chord?: never } | undefined {
  if (event.isComposing || event.keyCode === 229) {
    return { error: 'finish_composing_text_first' };
  }
  if (event.repeat || /^(Control|Shift|Alt|Meta)(Left|Right)$/.test(event.code)) {
    return undefined;
  }
  if (event.getModifierState?.('AltGraph')) {
    return { error: 'this_key_is_not_supported_yet' };
  }
  if (mac ? event.ctrlKey : event.metaKey) {
    return { error: 'use_the_ctrl_cmd_modifier_for_this_platform' };
  }
  return {
    chord: {
      code: event.code,
      primary: mac ? event.metaKey : event.ctrlKey,
      alt: event.altKey,
      shift: event.shiftKey,
    },
  };
}

export function validatePluginItemShortcut(
  chord: KeyChord,
  options: {
    windowKeys: KeyBindings;
    plugins: readonly PluginInfo[];
    currentPluginId: string;
  },
): string {
  if (!isValidPluginItemKeyCode(chord.code)) {
    return 'plugin_shortcut_letter_or_digit';
  }
  if (!chord.primary && !chord.alt) {
    return 'plugin_shortcut_requires_modifier';
  }
  if (chord.primary && RESERVED_PRIMARY_CODES.has(chord.code)) {
    return 'this_combination_is_used_for_system_text_editing_or_window_operations_choose_different_keys';
  }
  const target = keyChordKey(chord);
  for (const bound of Object.values(options.windowKeys)) {
    if (keyChordKey(bound) === target) {
      return 'plugin_shortcut_conflict_window';
    }
  }
  for (const other of options.plugins) {
    if (
      other.installed &&
      other.enabled &&
      other.manifest.id !== options.currentPluginId &&
      other.itemShortcut &&
      keyChordKey(other.itemShortcut) === target
    ) {
      return 'plugin_shortcut_conflict_plugin';
    }
  }
  return '';
}

export function findScreenShortcutConflict(
  binding: string,
  os: string,
  options: {
    currentPluginId: string;
    plugins: readonly PluginInfo[];
    mainShortcut?: string | null;
    quickPasteShortcut?: string | null;
  },
): boolean {
  const normalized = formatGlobalShortcut(binding, os).toLowerCase();
  if (!normalized) return false;
  const reserved = [
    options.mainShortcut,
    options.quickPasteShortcut,
    ...options.plugins
      .filter(
        (plugin) =>
          plugin.installed && plugin.enabled && plugin.manifest.id !== options.currentPluginId,
      )
      .map((plugin) => plugin.screenShortcut),
  ];
  return reserved.some(
    (entry) => !!entry && formatGlobalShortcut(entry, os).toLowerCase() === normalized,
  );
}

export function matchPluginItemShortcut(
  event: Pick<
    KeyboardEvent,
    'code' | 'ctrlKey' | 'metaKey' | 'altKey' | 'shiftKey' | 'isComposing' | 'repeat'
  >,
  plugins: readonly PluginInfo[],
  mac: boolean,
): PluginInfo | undefined {
  return plugins.find(
    (plugin) =>
      plugin.installed &&
      plugin.enabled &&
      plugin.manifest.actions.length > 0 &&
      !!plugin.itemShortcut &&
      matchesKey(event, plugin.itemShortcut, mac, false),
  );
}

async function invokePlugin<T>(command: string, args: Record<string, unknown>): Promise<T> {
  if (!isTauri()) throw 'disabled';
  return invoke<T>(command, args);
}

export const pluginClient = {
  list: () => invokePlugin<PluginInfo[]>('plugins_list', {}),
  inspect: () => invokePlugin<PluginInfo | null>('inspect_plugin', {}),
  change: (args: { id: string; digest: string; operation: PluginChangeOperation }) =>
    invokePlugin<PluginInfo[]>('change_plugin', args),
  saveShortcuts: (args: {
    id: string;
    digest: string;
    itemShortcut: KeyChord | null;
    screenShortcut: string | null;
  }) => invokePlugin<PluginInfo[]>('plugin_shortcuts', args),
  run: (args: { id: string; digest: string; action: string; clip: PluginRunClip | null }) =>
    invokePlugin<PluginRunResult>('run_plugin', args),
  result: (args: { token: string; operation: PluginResultOperation }) =>
    invokePlugin<void>('plugin_result', args),
  onChanged: (handler: () => void) =>
    isTauri() ? listen('plugins-changed', () => handler()) : Promise.resolve(() => {}),
  onScreen: (handler: (payload: PluginScreenEvent) => void) =>
    isTauri()
      ? listen<PluginScreenEvent>('plugin-screen', ({ payload }) => {
          if (payload && typeof payload.id === 'string' && typeof payload.digest === 'string') {
            handler(payload);
          }
        })
      : Promise.resolve(() => {}),
};
