import { invoke } from '@tauri-apps/api/core';
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import type {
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
export const selectQuickPaste = (token: string, slot: number, search?: number) =>
  invoke<CopyResult>('select_quick_paste', { token, slot, search });
export const pinQuickPasteImage = (token: string, slot: number, search?: number) =>
  invoke<void>('pin_quick_paste_image', { token, slot, search });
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

export const SHIFT_MODIFIER_MASK = 1 << 1;

export type QuickPasteDigitAction = {
  slot: number;
  action: 'paste' | 'pin';
};

export function quickPasteDigitSlot(code: string): number | null {
  const match = /^(?:Digit|Numpad)([1-9])$/.exec(code);
  return match ? Number(match[1]) - 1 : null;
}

export function resolveQuickPasteDigitAction(
  code: string,
  modifierMask: number,
  quickModifiers: number,
): QuickPasteDigitAction | null {
  const slot = quickPasteDigitSlot(code);
  if (slot === null) return null;
  if (modifierMask === SHIFT_MODIFIER_MASK) {
    return { slot, action: 'pin' };
  }
  if (modifierMask === 0 || modifierMask === quickModifiers) {
    return { slot, action: 'paste' };
  }
  return null;
}
