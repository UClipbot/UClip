import { t } from '../i18n';
import type { KeyBindings, KeyChord } from '../generated/contracts';

// Optional modal navigation for history. App retains focus, selection and action guards.
export type HistoryKeyAction = 'search' | 'up' | 'down' | 'copy' | 'preview' | 'remove';
export type HistoryKeymap = (
  event: Pick<KeyboardEvent, 'key' | 'code' | 'shiftKey' | 'repeat'>,
) => HistoryKeyAction | undefined;

export const VI_PREFIX_TIMEOUT_MS = 1000;

export type ViPrefixKey = 'g' | 'd' | 'y';

export type ViPrefixState = {
  key: ViPrefixKey;
  at: number;
} | null;

export type ViHistoryAction =
  'down' | 'up' | 'top' | 'bottom' | 'search' | 'yank' | 'paste' | 'delete' | 'edit';

export type ViKeyEvent = Pick<
  KeyboardEvent,
  'key' | 'ctrlKey' | 'metaKey' | 'altKey' | 'repeat' | 'isComposing'
> & {
  keyCode?: number;
};

export type ViDecodeResult = {
  state: ViPrefixState;
  action?: ViHistoryAction;
  /** True when the key was handled by vi decoding (matched action, prefix, or suppressed repeat). */
  consumed: boolean;
};

export function decodeViHistoryKey(
  state: ViPrefixState,
  event: ViKeyEvent,
  now: number,
): ViDecodeResult {
  if (event.isComposing || event.keyCode === 229 || event.key === 'Process') {
    return { state: null, consumed: false };
  }
  if (event.ctrlKey || event.metaKey || event.altKey) {
    return { state: null, consumed: false };
  }

  const activePrefix =
    state && now >= state.at && now - state.at < VI_PREFIX_TIMEOUT_MS ? state : null;
  const key = event.key;

  if (key === 'g' || key === 'd' || key === 'y') {
    if (event.repeat) {
      return {
        state: activePrefix?.key === key ? activePrefix : null,
        consumed: true,
      };
    }
    if (activePrefix?.key === key) {
      const action: ViHistoryAction = key === 'g' ? 'top' : key === 'd' ? 'delete' : 'yank';
      return { state: null, action, consumed: true };
    }
    return { state: { key, at: now }, consumed: true };
  }

  if (key === 'j') return { state: null, action: 'down', consumed: true };
  if (key === 'k') return { state: null, action: 'up', consumed: true };
  if (key === 'G') {
    return { state: null, action: event.repeat ? undefined : 'bottom', consumed: true };
  }
  if (key === '/') {
    return { state: null, action: event.repeat ? undefined : 'search', consumed: true };
  }
  if (key === 'p') {
    return { state: null, action: event.repeat ? undefined : 'paste', consumed: true };
  }
  if (key === 'i') {
    return { state: null, action: event.repeat ? undefined : 'edit', consumed: true };
  }

  return { state: null, consumed: false };
}

export type PendingHistoryFocus = 'list' | 'row' | 'keep';

export type PendingHistoryTarget = {
  index: number;
  scope: string;
  snapshotKey: string;
  focusMode: PendingHistoryFocus;
};

export type PendingTargetResolution<T extends { id: string }> =
  | { status: 'idle' }
  | { status: 'waiting' }
  | { status: 'discard'; reason: 'scope' | 'snapshot' | 'error' | 'bounds' | 'blocked' }
  | {
      status: 'resolved';
      index: number;
      clip: T;
      focusMode: PendingHistoryFocus;
    };

export function clampHistoryIndex(index: number, total: number) {
  if (total <= 0) return -1;
  return Math.max(0, Math.min(total - 1, index));
}

export function resolvePendingHistoryTarget<T extends { id: string }>(
  pending: PendingHistoryTarget | null,
  state: {
    scope: string;
    snapshotKey: string;
    total: number;
    ready: boolean;
    blocked: boolean;
    failed: boolean;
    itemsByPosition: ReadonlyMap<number, T>;
  },
): PendingTargetResolution<T> {
  if (!pending) return { status: 'idle' };
  if (pending.scope !== state.scope) return { status: 'discard', reason: 'scope' };
  if (pending.snapshotKey !== state.snapshotKey) return { status: 'discard', reason: 'snapshot' };
  if (state.failed) return { status: 'discard', reason: 'error' };
  if (state.blocked || !state.ready) return { status: 'discard', reason: 'blocked' };
  if (pending.index < 0 || pending.index >= state.total) {
    return { status: 'discard', reason: 'bounds' };
  }
  const clip = state.itemsByPosition.get(pending.index);
  if (!clip) return { status: 'waiting' };
  return {
    status: 'resolved',
    index: pending.index,
    clip,
    focusMode: pending.focusMode,
  };
}

export function isViHistoryFocusTarget(
  target: EventTarget | null,
  list: HTMLElement | null,
): target is HTMLElement {
  if (!(target instanceof HTMLElement) || !list) return false;
  if (target.matches('input, textarea, select') || target.isContentEditable) return false;
  return target === list || (list.contains(target) && target.matches('[data-row-main]'));
}

const plain = (code: string): KeyChord => ({ code, primary: false, alt: false, shift: false });
export const DEFAULT_KEYS: KeyBindings = {
  search: { ...plain('KeyF'), primary: true },
  settings: { ...plain('Comma'), primary: true },
  copy: plain('Enter'),
  preview: plain('Space'),
  remove: plain('Delete'),
  up: plain('ArrowUp'),
  down: plain('ArrowDown'),
  dismiss: plain('Escape'),
};
export const keyLabels: Record<keyof KeyBindings, string> = {
  search: 'toggle_search',
  settings: 'settings',
  copy: 'paste_or_copy',
  preview: 'view_full_content',
  remove: 'delete_record',
  up: 'previous_record',
  down: 'next_record',
  dismiss: 'back_clear_hide',
};
type ShortcutEvent = Pick<
  KeyboardEvent,
  'code' | 'ctrlKey' | 'metaKey' | 'altKey' | 'shiftKey' | 'isComposing' | 'repeat'
> & { key?: string };

export function matchesKey(
  event: ShortcutEvent,
  chord: KeyChord,
  mac: boolean,
  allowRepeat = false,
) {
  let code = event.code === 'NumpadEnter' ? 'Enter' : event.code;
  if (
    (!code || code === 'Unidentified' || code === 'NumpadDecimal') &&
    (event.key === 'Delete' || event.key === 'Backspace')
  )
    code = event.key;
  return (
    !event.isComposing &&
    (!event.repeat || allowRepeat) &&
    code === chord.code &&
    (mac ? event.metaKey : event.ctrlKey) === chord.primary &&
    !(mac ? event.ctrlKey : event.metaKey) &&
    event.altKey === chord.alt &&
    event.shiftKey === chord.shift
  );
}

// Keep saved bindings authoritative. The default also works on keyboards
// whose only deletion key produces Backspace.
function backspaceRemoves(bindings: KeyBindings) {
  const { code, primary, alt, shift } = bindings.remove;
  return (
    code === 'Delete' &&
    !primary &&
    !alt &&
    !shift &&
    !Object.values(bindings).some(
      (key) => key.code === 'Backspace' && !key.primary && !key.alt && !key.shift,
    )
  );
}

export function matchesRemovalKey(event: ShortcutEvent, bindings: KeyBindings, mac: boolean) {
  return (
    matchesKey(event, bindings.remove, mac) ||
    (matchesKey(event, plain('Backspace'), mac) && backspaceRemoves(bindings))
  );
}

export function formatRemovalKey(bindings: KeyBindings, primary = 'Ctrl') {
  return backspaceRemoves(bindings) ? 'Delete / Backspace' : formatKey(bindings.remove, primary);
}

export function formatKey(chord: KeyChord, primary = 'Ctrl') {
  const names: Record<string, string> = {
    Comma: ',',
    Period: '.',
    Slash: '/',
    Space: 'Space',
    ArrowUp: '↑',
    ArrowDown: '↓',
    Escape: 'Esc',
  };
  return [
    ...(chord.primary ? [primary] : []),
    ...(chord.alt ? ['Alt'] : []),
    ...(chord.shift ? ['Shift'] : []),
    names[chord.code] ?? chord.code.replace(/^Key|^Digit/, ''),
  ].join(' + ');
}
export function bindingError(bindings: KeyBindings): string {
  const seen = new Set<string>();
  for (const action of Object.keys(keyLabels) as (keyof KeyBindings)[]) {
    const chord = bindings[action];
    if (
      ['search', 'settings', 'dismiss'].includes(action) &&
      !(action === 'dismiss' && chord.code === 'Escape') &&
      !chord.primary &&
      !/^F([1-9]|1[0-2])$/.test(chord.code)
    )
      return t('search_settings_and_back_require_ctrl_cmd_or_a_function_key');
    const key = JSON.stringify([chord.code, chord.primary, chord.alt, chord.shift]);
    if (seen.has(key)) return t('0_conflicts_with_another_action', { 0: t(keyLabels[action]) });
    seen.add(key);
    if (
      (chord.code === 'Escape' && action !== 'dismiss') ||
      (chord.primary &&
        [
          'KeyA',
          'KeyC',
          'KeyV',
          'KeyX',
          'KeyZ',
          'KeyY',
          'KeyQ',
          'KeyW',
          'KeyH',
          'Backspace',
          'Delete',
        ].includes(chord.code)) ||
      (chord.alt && chord.code === 'F4')
    )
      return t(
        'this_combination_is_used_for_system_text_editing_or_window_operations_choose_different_keys',
      );
    if (
      !chord.primary &&
      !chord.alt &&
      !['Enter', 'Space', 'Escape', 'Delete', 'Backspace', 'ArrowUp', 'ArrowDown'].includes(
        chord.code,
      ) &&
      !/^F([1-9]|1[0-2])$/.test(chord.code)
    )
      return t('letters_and_numbers_require_ctrl_cmd_or_alt_to_avoid_interfering_with_typing');
    if (
      !/^(Key[A-Z]|Digit[0-9]|F([1-9]|1[0-2])|Enter|Space|Escape|Delete|Backspace|ArrowUp|ArrowDown|Comma|Period|Slash)$/.test(
        chord.code,
      )
    )
      return t('this_key_is_not_supported_yet');
  }
  return '';
}
