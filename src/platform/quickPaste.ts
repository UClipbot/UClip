import { invoke } from '@tauri-apps/api/core';
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import type {
  ClipVersion,
  CopyResult,
  ErrorCode,
  QuickPasteItem,
  QuickPasteSettings,
  QuickPasteSnapshot,
  UpdateQuickPastePreferences,
} from '../generated/contracts';

export const readQuickPaste = () => invoke<QuickPasteSnapshot | null>('quick_paste_snapshot');
export const searchQuickPaste = (token: string, request: number, query: string) =>
  invoke<QuickPasteItem[]>('search_quick_paste', { token, request, query });
export const selectQuickPaste = (token: string, slot: number, search?: number, paste?: boolean) =>
  invoke<CopyResult>('select_quick_paste', { token, slot, search, paste });
export const pinQuickPasteImage = (
  token: string,
  slot: number,
  search?: number,
  keepOpen = false,
) => invoke<void>('pin_quick_paste_image', { token, slot, search, keepOpen });
export const editQuickPaste = (token: string, slot: number, search?: number) =>
  invoke<void>('edit_quick_paste', { token, slot, search });
export const takePendingQuickPasteEdit = () =>
  invoke<ClipVersion | null>('take_pending_quick_paste_edit');
export const onQuickPasteEditRequested = (handler: () => void) =>
  getCurrentWebviewWindow().listen('quick-paste-edit-requested', handler);
export const fitQuickPaste = (token: string, height: number) =>
  invoke<void>('fit_quick_paste', { token, height });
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

/** Pure layout sum behind quickPasteWindowHeight: panel chrome, visible blocks and flex gaps. */
export function quickPasteContentHeight(chrome: number, gap: number, blocks: number[]): number {
  const gaps = Math.max(blocks.length - 1, 0) * gap;
  return Math.ceil(chrome + gaps + blocks.reduce((sum, height) => sum + height, 0));
}

/**
 * Logical window height that shows every visible block of the panel without clipping.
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
