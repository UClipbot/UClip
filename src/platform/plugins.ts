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

export type PluginInputKind = 'text' | 'image' | 'item';
export type PluginActionInputKind = 'text' | 'image' | 'item';
export type PluginOutputKind = 'text' | 'image' | 'bytes';
export type PluginResultKind = 'text' | 'image' | 'file';

export type PluginAction = {
  id: string;
  name: Label;
  input?: PluginActionInputKind;
  output: PluginOutputKind;
};

export type Manifest = {
  apiVersion: 1 | 2;
  id: string;
  version: string;
  author: string;
  name: Label;
  description: Label;
  input: PluginInputKind;
  actions: PluginAction[];
};

export type MenuPlugin = {
  manifest: Manifest;
  digest: string;
  bundled: boolean;
  itemShortcut: KeyChord | null;
  translationAvailable?: boolean;
  installed: boolean;
  enabled: boolean;
};

export type PluginInfo = MenuPlugin & {
  update: Manifest | null;
  release?: string | null;
  offer?: { tag: string; manifest: Manifest; digest: string } | null;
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
  kind: PluginResultKind;
  value: string;
};

export type PluginCopyReceipt = {
  token: string;
  kind: PluginResultKind;
  size: number;
  width: number | null;
  height: number | null;
  fileName: string | null;
  canCopyText: boolean;
};

export type PluginCopyFollowUpOperation =
  'preview' | 'copyFile' | 'copyText' | 'openFolder' | 'saveAs';

export type PluginResultOperation = 'copy' | 'save' | 'dismiss' | PluginCopyFollowUpOperation;

export type PluginResultReturnMap = {
  copy: PluginCopyReceipt | null;
  save: null;
  dismiss: null;
  preview: string;
  copyFile: PluginCopyReceipt;
  copyText: PluginCopyReceipt;
  openFolder: null;
  saveAs: boolean;
};

export const PLUGIN_COPY_AUTO_CLOSE_MS = 7_000;
export const PLUGIN_COPY_TOKEN_TTL_MS = 120_000;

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
  'ocrUnavailable',
  'noText',
  'multiple',
  'screen',
  'clipboard',
  'conflict',
  'restricted',
  'offline',
  'untrusted',
  'marketDisabled',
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

export function primaryPluginAction(plugin: MenuPlugin): PluginAction | undefined {
  return plugin.manifest.actions[0];
}

export function pluginActionLabel(
  plugin: MenuPlugin,
  action: PluginAction,
  locale: Locale,
): string {
  return (
    localizedPluginLabel(action.name, locale) ||
    localizedPluginLabel(plugin.manifest.name, locale) ||
    sanitizePluginLabel(action.id)
  );
}

export function isDirectCopyPlugin(plugin: Pick<PluginInfo, 'manifest'>): boolean {
  return plugin.manifest.apiVersion === 2;
}

export function supportsScreenShortcut(plugin: Pick<PluginInfo, 'manifest'>): boolean {
  return plugin.manifest.apiVersion === 1 && plugin.manifest.input === 'image';
}

export function actionInputFor(
  plugin: Pick<PluginInfo, 'manifest'>,
  action: PluginAction,
): PluginInputKind {
  if (plugin.manifest.apiVersion === 2) {
    return action.input ?? plugin.manifest.input;
  }
  return plugin.manifest.input;
}

export function clipMatchesInput(clipType: Clip['type'], input: PluginInputKind): boolean {
  if (input === 'item') return clipType === 'text' || clipType === 'image';
  return clipType === input;
}

export function pluginPermissionKey(manifest: Manifest, bundled = false): string {
  if (bundled && manifest.id === 'app.uclip.ocr') return 'plugin_permission_ocr';
  if (manifest.apiVersion === 2) {
    if (
      manifest.actions.length > 0 &&
      manifest.actions.every((action) => action.input === 'image')
    ) {
      return 'plugin_permission_image_copy';
    }
    return 'plugin_permission_item_copy';
  }
  return manifest.input === 'image' ? 'plugin_permission_image' : 'plugin_permission_text';
}

export function pluginActionDescriptionKey(
  manifest: Manifest,
  action: PluginAction,
  bundled = false,
): string {
  if (bundled && manifest.id === 'app.uclip.ocr') return 'plugin_action_ocr';
  if (manifest.apiVersion === 2) {
    const input = action.input ?? 'item';
    if (action.output === 'bytes') {
      if (input === 'text') return 'plugin_action_v2_text_to_bytes';
      if (input === 'image') return 'plugin_action_v2_image_to_bytes';
      return 'plugin_action_v2_item_to_bytes';
    }
    return input === 'text' ? 'plugin_action_v2_text_to_text' : 'plugin_action_v2_item_to_text';
  }
  return action.output === 'image' ? 'plugin_output_image' : 'plugin_output_text';
}

export function pluginSelectClipMessageKey(input: PluginInputKind): string {
  if (input === 'image') return 'plugin_select_single_image_clip';
  if (input === 'item') return 'plugin_select_single_item_clip';
  return 'plugin_select_single_text_clip';
}

export function pluginCopiedToastKey(kind: PluginResultKind): string {
  if (kind === 'file') return 'plugin_result_copied_file';
  if (kind === 'image') return 'plugin_result_copied_image';
  return 'plugin_result_copied_text';
}

export function pluginCopyBannerTitleKey(kind: PluginResultKind): string {
  if (kind === 'file') return 'plugin_copy_banner_file';
  if (kind === 'image') return 'plugin_copy_banner_image';
  return 'plugin_copy_banner_text';
}

export function isPluginCopyReceipt(value: unknown): value is PluginCopyReceipt {
  if (!value || typeof value !== 'object') return false;
  const candidate = value as Record<string, unknown>;
  const validKind =
    candidate.kind === 'text' || candidate.kind === 'image' || candidate.kind === 'file';
  const validDim = (dim: unknown) =>
    dim === null || (typeof dim === 'number' && Number.isFinite(dim) && dim > 0);
  return (
    typeof candidate.token === 'string' &&
    candidate.token.length > 0 &&
    validKind &&
    typeof candidate.size === 'number' &&
    Number.isFinite(candidate.size) &&
    candidate.size >= 0 &&
    validDim(candidate.width) &&
    validDim(candidate.height) &&
    (candidate.fileName === null || typeof candidate.fileName === 'string') &&
    typeof candidate.canCopyText === 'boolean'
  );
}

export function sanitizeReceiptFileName(fileName: string | null | undefined): string {
  if (!fileName) return '';
  const leaf = fileName.replace(/\\/g, '/').split('/').pop() ?? '';
  const clean = sanitizePluginLabel(leaf);
  if (!clean || clean === '.' || clean === '..') return '';
  return clean;
}

export function formatPluginByteSize(bytes: number, locale: Locale = 'en'): string {
  const safe = Number.isFinite(bytes) && bytes > 0 ? bytes : 0;
  if (safe < 1024) return `${Math.round(safe)} B`;
  const units = ['KB', 'MB', 'GB'] as const;
  let value = safe / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit++;
  }
  const maxFraction = value >= 100 ? 0 : 1;
  return `${value.toLocaleString(locale, { maximumFractionDigits: maxFraction })} ${units[unit]}`;
}

export function pluginCopySummaryParts(receipt: PluginCopyReceipt, locale: Locale): string[] {
  const parts: string[] = [];
  if (
    receipt.kind === 'image' &&
    receipt.width !== null &&
    receipt.height !== null &&
    receipt.width > 0 &&
    receipt.height > 0
  ) {
    parts.push(`${Math.round(receipt.width)} × ${Math.round(receipt.height)}`);
  }
  parts.push(formatPluginByteSize(receipt.size, locale));
  return parts;
}

export function pluginCopyAvailableOperations(
  receipt: Pick<PluginCopyReceipt, 'kind' | 'canCopyText'>,
): PluginCopyFollowUpOperation[] {
  if (receipt.kind === 'file') {
    return receipt.canCopyText ? ['openFolder', 'copyText', 'saveAs'] : ['openFolder', 'saveAs'];
  }
  return ['preview', 'copyFile', 'saveAs'];
}

export function shouldPausePluginCopyAutoClose(state: {
  hovered: boolean;
  focused: boolean;
  busy: boolean;
  previewOpen: boolean;
}): boolean {
  return state.hovered || state.focused || state.busy || state.previewOpen;
}

export function isPluginStillActive(
  plugins: readonly PluginInfo[],
  pluginId: string,
  pluginDigest: string,
): boolean {
  return plugins.some(
    (plugin) =>
      plugin.manifest.id === pluginId &&
      plugin.digest === pluginDigest &&
      plugin.installed &&
      plugin.enabled,
  );
}

export function validatePluginCopyPreview(
  kind: 'text' | 'image',
  value: unknown,
): { ok: true; value: string } | { ok: false; errorKey: string } {
  if (typeof value !== 'string') {
    return { ok: false, errorKey: 'plugin_error_failed' };
  }
  if (kind === 'image' && !isSafePngDataUrl(value)) {
    return { ok: false, errorKey: 'plugin_error_failed' };
  }
  return { ok: true, value };
}

export function enabledActionsForClip(plugin: PluginInfo, clip: Clip | undefined): PluginAction[] {
  if (!clip || clip.deleted || !clip.revision) return [];
  return actionsForType(plugin, clip.type);
}

function actionsForType(plugin: MenuPlugin, type: Clip['type']) {
  if (type !== 'text' && type !== 'image') return [];
  if (!plugin.installed || !plugin.enabled) return [];
  if (!clipMatchesInput(type, plugin.manifest.input)) return [];
  return plugin.manifest.actions.filter((action) =>
    clipMatchesInput(type, actionInputFor(plugin, action)),
  );
}

export function enabledPluginsForClip(
  plugins: readonly PluginInfo[],
  clip: Clip | undefined,
): PluginInfo[] {
  return plugins.filter((plugin) => enabledActionsForClip(plugin, clip).length > 0);
}

export function enabledPluginActionsForClip(
  plugins: readonly PluginInfo[],
  clip: Clip | undefined,
): Array<{ plugin: PluginInfo; action: PluginAction; isPrimary: boolean }> {
  return clip?.revision && !clip.deleted ? pluginActionsForType(plugins, clip.type) : [];
}

export function pluginActionsForType<T extends MenuPlugin>(
  plugins: readonly T[],
  type: Clip['type'],
) {
  return plugins.flatMap((plugin) => {
    const primary = primaryPluginAction(plugin);
    return actionsForType(plugin, type).map((action) => ({
      plugin,
      action,
      isPrimary: action === primary,
    }));
  });
}

export function enabledScreenPlugins(plugins: readonly PluginInfo[]): PluginInfo[] {
  return plugins.filter(
    (plugin) =>
      plugin.installed &&
      plugin.enabled &&
      supportsScreenShortcut(plugin) &&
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
    translationShortcut?: string | null;
  },
): boolean {
  const normalized = formatGlobalShortcut(binding, os).toLowerCase();
  if (!normalized) return false;
  const reserved = [
    options.mainShortcut,
    options.quickPasteShortcut,
    options.translationShortcut,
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
  refreshMarket: () => invokePlugin<string>('refresh_plugin_market', {}),
  installMarket: (plugin: PluginInfo) => {
    if (!plugin.offer) return Promise.reject('changed');
    return invokePlugin<PluginInfo[]>('install_market_plugin', {
      id: plugin.manifest.id,
      digest: plugin.offer.digest,
      currentDigest: plugin.installed ? plugin.digest : null,
    });
  },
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
  result: <Op extends PluginResultOperation>(args: { token: string; operation: Op }) =>
    invokePlugin<PluginResultReturnMap[Op]>('plugin_result', args),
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
