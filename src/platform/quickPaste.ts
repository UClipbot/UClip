import type { MenuPlugin } from './plugins';
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import { formatHistoryDate, formatHistoryTime, formatTimestamp, type Values } from '../i18n';
import type {
  QuickPasteIntent,
  QuickPasteOpen,
  HistoryItem,
  RemoteFileStatus,
  CopyResult,
  ErrorCode,
  QuickPasteItem,
  QuickPasteSettings,
  QuickPasteSnapshot,
  UpdateQuickPastePreferences,
} from '../generated/contracts';

export const readQuickPaste = () => invoke<QuickPasteSnapshot | null>('quick_paste_snapshot');
export type QuickPastePage = { items: QuickPasteItem[]; hasMore: boolean };
export const searchQuickPaste = (token: string, request: number, query: string, offset = 0) =>
  invoke<QuickPastePage>('search_quick_paste', { token, request, query, offset });
export const setQuickPasteContinuous = (token: string, enabled: boolean) =>
  invoke<void>('set_quick_paste_continuous', { token, enabled });
export const selectQuickPaste = (
  token: string,
  slot: number,
  search?: number,
  paste?: boolean,
  continuous?: boolean,
) => invoke<CopyResult>('select_quick_paste', { token, slot, search, paste, continuous });
export const pinQuickPasteImage = (
  token: string,
  slot: number,
  search?: number,
  keepOpen = false,
) => invoke<void>('pin_quick_paste_image', { token, slot, search, keepOpen });
export const changeQuickPastePin = (
  token: string,
  slot: number,
  pinned: boolean,
  search?: number,
) => invoke<QuickPasteSnapshot | null>('change_quick_paste_pin', { token, slot, pinned, search });
export const trashQuickPasteItem = (token: string, slot: number, search?: number) =>
  invoke<QuickPasteSnapshot | null>('trash_quick_paste_item', { token, slot, search });
export const editQuickPaste = (
  token: string,
  slot: number,
  search?: number,
  intent: QuickPasteIntent = 'edit',
) => invoke<void>('edit_quick_paste', { token, slot, search, intent });
export const takePendingQuickPasteEdit = () =>
  invoke<QuickPasteOpen | null>('take_pending_quick_paste_edit');
export const onQuickPasteEditRequested = (handler: () => void) =>
  getCurrentWebviewWindow().listen('quick-paste-edit-requested', handler);
export const startQuickPasteDrag = () => invoke<void>('start_window_drag');
export type RecordAction =
  | {
      kind:
        | 'preview'
        | 'edit'
        | 'translate'
        | 'note'
        | 'pin'
        | 'delete'
        | 'move'
        | 'copyToCollection'
        | 'upload'
        | 'download';
    }
  | { kind: 'plugin'; plugin: string; digest: string; action: string };
export type QuickPasteMenu = {
  pinned: boolean;
  hasNote: boolean;
  hasCollections: boolean;
  plugins: MenuPlugin[] | null;
};
export type QuickPasteTarget = { token: string; slot: number; search?: number };
export const readQuickPasteMenu = (target: QuickPasteTarget) =>
  invoke<QuickPasteMenu>('quick_paste_menu', target);
export const quickPasteFileStatus = (target: QuickPasteTarget) =>
  invoke<RemoteFileStatus>('quick_paste_file_status', target);
export const openQuickPasteItem = (target: QuickPasteTarget, action: RecordAction) =>
  invoke<void>('open_quick_paste_item', { ...target, action });
export type PendingQuickPasteAction = { item: HistoryItem; action: RecordAction };
export const takePendingQuickPasteAction = () =>
  invoke<PendingQuickPasteAction | null>('take_pending_quick_paste_action');
export const onQuickPasteActionRequested = (handler: () => void) =>
  getCurrentWebviewWindow().listen('quick-paste-action-requested', handler);
export type QuickPasteFit = { token: string; cssHeight: number; devicePixelRatio: number };
export const fitQuickPaste = (request: QuickPasteFit) => invoke<void>('fit_quick_paste', request);
export const expandQuickPaste = (token: string) => invoke('expand_quick_paste', { token });
export const cancelQuickPaste = (token: string) => invoke('cancel_quick_paste', { token });
export const onQuickPasteChanged = (refresh: () => void) =>
  getCurrentWebviewWindow().listen('quick-paste-changed', refresh);
export const onQuickPasteUnavailable = (report: (error: { code: ErrorCode }) => void) =>
  getCurrentWebviewWindow().listen<ErrorCode>('quick-paste-unavailable', ({ payload }) =>
    report({ code: payload }),
  );
export const getQuickPasteSettings = () => invoke<QuickPasteSettings>('quick_paste_settings');
export const updateQuickPasteSettings = (request: UpdateQuickPastePreferences) =>
  invoke<QuickPasteSettings>('update_quick_paste_settings', { request });

export const CTRL_MODIFIER_MASK = 1;
export const SHIFT_MODIFIER_MASK = 1 << 1;

export function quickPasteDigitSlot(code: string): number | null {
  const match = /^(?:Digit|Numpad)([1-9])$/.exec(code);
  return match ? Number(match[1]) - 1 : null;
}

export function quickPastePinSlot(
  code: string,
  modifierMask: number,
  session: Pick<QuickPasteSnapshot, 'quickModifiers' | 'viMode'>,
  os: string,
  inSearch: boolean,
): number | null {
  if (inSearch || (!session.viMode && os !== 'macos')) return null;
  // On Mac the opening shortcut's modifiers may still be held when Shift is pressed.
  const shiftAdded =
    os === 'macos' &&
    modifierMask !== session.quickModifiers &&
    modifierMask === (session.quickModifiers | SHIFT_MODIFIER_MASK);
  return modifierMask === SHIFT_MODIFIER_MASK || shiftAdded ? quickPasteDigitSlot(code) : null;
}

export function resolveQuickPasteSlot(
  code: string,
  modifierMask: number,
  quickModifiers: number,
  inSearch = false,
): number | null {
  const allowed = inSearch
    ? modifierMask === CTRL_MODIFIER_MASK
    : modifierMask === 0 || modifierMask === SHIFT_MODIFIER_MASK || modifierMask === quickModifiers;
  if (!allowed) {
    return null;
  }
  return quickPasteDigitSlot(code);
}

const VI_QUICK_PASTE_COLLIDING_CODES = new Set([
  'KeyJ',
  'KeyK',
  'KeyG',
  'KeyY',
  'KeyP',
  'KeyI',
  'Slash',
  'NumpadDivide',
  'Enter',
  'NumpadEnter',
]);

export function quickPasteFinalKeyCollidesWithVi(
  finalKey: string | null | undefined,
  viMode: boolean,
): boolean {
  return viMode && !!finalKey && VI_QUICK_PASTE_COLLIDING_CODES.has(finalKey);
}

export const QUICK_PANEL_ROW_SELECTOR = 'button[data-quick-slot]';

const QUICK_PANEL_NO_DRAG_SELECTOR = [
  'button',
  'a',
  'input',
  'select',
  'textarea',
  '[role="button"]',
  '[role="menuitem"]',
  '[role="searchbox"]',
  '[inert]',
  '.window-resize-handles',
  '.quick-panel-search',
  '.quick-panel-list',
  '.action-menu',
].join(', ');

export function canStartQuickPanelDrag(
  target: EventTarget | null,
  { button, menuOpen, busy }: { button: number; menuOpen: boolean; busy: boolean },
): boolean {
  if (button !== 0 || menuOpen || busy) return false;
  if (!target || typeof target !== 'object') return false;
  const candidate = target as Partial<Element>;
  if (typeof candidate.closest !== 'function') return false;
  if (!candidate.closest('.quick-paste-panel')) return false;
  return !candidate.closest(QUICK_PANEL_NO_DRAG_SELECTOR);
}

export function quickPasteRowButtons(list: ParentNode | null): HTMLButtonElement[] {
  return list ? Array.from(list.querySelectorAll<HTMLButtonElement>(QUICK_PANEL_ROW_SELECTOR)) : [];
}

export function isQuickPasteRowSelectButton(
  target: EventTarget | null,
  list: ParentNode | null,
): target is HTMLButtonElement {
  if (!target || typeof target !== 'object') return false;
  const candidate = target as Partial<HTMLButtonElement>;
  if (candidate.tagName !== 'BUTTON' || typeof candidate.hasAttribute !== 'function') return false;
  if (!candidate.hasAttribute('data-quick-slot')) return false;
  if (!list) return true;
  return typeof (list as Node).contains === 'function' && (list as Node).contains(target as Node);
}

export function isQuickPasteListContext(
  target: EventTarget | null,
  main: HTMLElement | null,
  list: HTMLElement | null,
  body: HTMLElement | null,
): boolean {
  if (!target || typeof target !== 'object') return false;
  const element = target as Partial<HTMLElement>;
  if (typeof element.matches === 'function' && element.matches('input, textarea, select')) {
    return false;
  }
  if (element.isContentEditable) return false;
  return (
    target === main ||
    target === body ||
    target === list ||
    isQuickPasteRowSelectButton(target, list)
  );
}

export function formatQuickPasteTimestamp(
  capturedAt: string | null | undefined,
  now = new Date(),
): { label: string; full: string } {
  if (!capturedAt) return { label: '', full: '' };
  const timestamp = Number(capturedAt);
  if (!Number.isFinite(timestamp) || timestamp <= 0) return { label: '', full: '' };
  const date = new Date(timestamp);
  if (Number.isNaN(date.getTime())) return { label: '', full: '' };
  const label =
    date.toDateString() === now.toDateString()
      ? formatHistoryTime(timestamp)
      : formatHistoryDate(timestamp, now);
  return { label, full: formatTimestamp(timestamp) };
}

export function quickPasteItemSummary(
  item: Pick<QuickPasteItem, 'kind' | 'text' | 'fileCount'>,
  translate: (key: string, values?: Values) => string,
): string {
  if (item.kind === 'files') {
    const path = item.text;
    if (!path.trim()) return translate('0_file_references', { 0: item.fileCount ?? 0 });
    // A backslash is a valid character in a Unix filename.
    const parts = path.startsWith('/') ? path.split('/') : path.split(/[\\/]/);
    return parts.reverse().find(Boolean) || path;
  }
  if (item.kind === 'image') {
    return item.text.trim() || translate('image');
  }
  return item.text;
}

export const searchRowHeight = 66;
export const searchRowGap = 6;
export const searchRowStride = searchRowHeight + searchRowGap;

/** The full window bounds the list even while loading hides its DOM node. */
export function quickPasteSearchRange(count: number, firstVisible: number, viewportHeight: number) {
  const first = Math.min(Math.max(0, firstVisible), Math.max(0, count - 1));
  // Keep the partially visible last row and adjacent keyboard targets mounted.
  const visible = Math.ceil(viewportHeight / searchRowStride) + 1;
  const overscan = 2;
  const start = Math.max(0, first - overscan);
  const end = Math.min(count, first + visible + overscan);
  // The list supplies a gap between each spacer and its adjacent row.
  const spacer = (n: number) => Math.max(0, n * searchRowStride - searchRowGap);
  return { start, end, before: spacer(start), after: spacer(count - end) };
}

/** Pure layout sum behind quickPasteWindowHeight: panel chrome, visible blocks and flex gaps. */
export function quickPasteContentHeight(chrome: number, gap: number, blocks: number[]): number {
  const gaps = Math.max(blocks.length - 1, 0) * gap;
  return Math.ceil(chrome + gaps + blocks.reduce((sum, height) => sum + height, 0));
}

/**
 * Required viewport height in CSS pixels, in the same units as window.innerHeight.
 * The list reports its full scroll height even when the current window clips it.
 */
export function quickPasteWindowHeight(panel: HTMLElement, list: HTMLElement | null): number {
  const style = getComputedStyle(panel);
  const px = (value: string) => Number.parseFloat(value) || 0;
  const chrome =
    px(style.paddingTop) +
    px(style.paddingBottom) +
    px(style.borderTopWidth) +
    px(style.borderBottomWidth);
  const blocks: number[] = [];
  for (const child of Array.from(panel.children)) {
    const box = getComputedStyle(child);
    if (box.display === 'none' || box.position === 'absolute' || box.position === 'fixed') continue;
    const height =
      child === list
        ? (child as HTMLElement).scrollHeight + px(box.borderTopWidth) + px(box.borderBottomWidth)
        : child.getBoundingClientRect().height;
    blocks.push(height);
  }
  const frame = Math.max(window.innerHeight - panel.getBoundingClientRect().height, 0);
  return quickPasteContentHeight(chrome, px(style.rowGap), blocks) + Math.ceil(frame);
}
