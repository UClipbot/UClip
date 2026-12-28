import { expect, test } from 'vitest';
import {
  QUICK_PASTE_DEFAULT_ITEMS,
  QUICK_PASTE_MAX_ITEMS,
  QUICK_PASTE_MIN_ITEMS,
} from '../generated/contracts';
import {
  CTRL_MODIFIER_MASK,
  QUICK_PANEL_ROW_SELECTOR,
  SHIFT_MODIFIER_MASK,
  canStartQuickPanelDrag,
  formatQuickPasteTimestamp,
  isQuickPasteListContext,
  isQuickPasteRowSelectButton,
  quickPasteContentHeight,
  quickPasteDigitSlot,
  quickPasteFinalKeyCollidesWithVi,
  quickPasteItemSummary,
  quickPastePinSlot,
  quickPasteRowButtons,
  quickPasteSearchRange,
  searchRowGap,
  searchRowHeight,
  searchRowStride,
  resolveQuickPasteSlot,
} from './quickPaste';

test('maps Digit1-9 and Numpad1-9 to 0-based quick paste slots and ignores 0 and non-digits', () => {
  expect(QUICK_PASTE_MIN_ITEMS).toBe(3);
  expect(QUICK_PASTE_DEFAULT_ITEMS).toBe(5);
  expect(QUICK_PASTE_MAX_ITEMS).toBe(9);
  for (let digit = 1; digit <= QUICK_PASTE_MAX_ITEMS; digit++) {
    expect(quickPasteDigitSlot(`Digit${digit}`)).toBe(digit - 1);
    expect(quickPasteDigitSlot(`Numpad${digit}`)).toBe(digit - 1);
  }
  for (const code of ['Digit0', 'Numpad0', 'KeyV', 'Escape', 'NumpadEnter', 'F1']) {
    expect(quickPasteDigitSlot(code)).toBeNull();
  }
});

test('resolves slots for plain digits, Shift+digits, and held panel modifiers outside search', () => {
  const ctrlShiftMask = CTRL_MODIFIER_MASK | SHIFT_MODIFIER_MASK;
  const altMask = 1 << 2;

  expect(resolveQuickPasteSlot('Digit1', 0, CTRL_MODIFIER_MASK)).toBe(0);
  expect(resolveQuickPasteSlot('Digit5', CTRL_MODIFIER_MASK, CTRL_MODIFIER_MASK)).toBe(4);
  expect(resolveQuickPasteSlot('Digit2', ctrlShiftMask, ctrlShiftMask)).toBe(1);
  expect(resolveQuickPasteSlot('Digit1', SHIFT_MODIFIER_MASK, CTRL_MODIFIER_MASK)).toBe(0);
  expect(resolveQuickPasteSlot('Numpad5', SHIFT_MODIFIER_MASK, ctrlShiftMask)).toBe(4);
  expect(resolveQuickPasteSlot('Digit3', altMask, CTRL_MODIFIER_MASK)).toBeNull();
  expect(resolveQuickPasteSlot('KeyV', SHIFT_MODIFIER_MASK, CTRL_MODIFIER_MASK)).toBeNull();
});

test('resolves only exact Ctrl+digits inside search and leaves plain, Shift, Meta, and panel chords to typing', () => {
  const ctrlShiftMask = CTRL_MODIFIER_MASK | SHIFT_MODIFIER_MASK;
  const ctrlAltMask = CTRL_MODIFIER_MASK | (1 << 2);
  const metaMask = 1 << 3;

  expect(resolveQuickPasteSlot('Digit1', CTRL_MODIFIER_MASK, ctrlAltMask, true)).toBe(0);
  expect(resolveQuickPasteSlot('Numpad4', CTRL_MODIFIER_MASK, ctrlShiftMask, true)).toBe(3);
  expect(resolveQuickPasteSlot('Digit1', 0, CTRL_MODIFIER_MASK, true)).toBeNull();
  expect(resolveQuickPasteSlot('Digit1', SHIFT_MODIFIER_MASK, CTRL_MODIFIER_MASK, true)).toBeNull();
  expect(resolveQuickPasteSlot('Digit2', SHIFT_MODIFIER_MASK, CTRL_MODIFIER_MASK, true)).toBeNull();
  expect(resolveQuickPasteSlot('Digit3', SHIFT_MODIFIER_MASK, CTRL_MODIFIER_MASK, true)).toBeNull();
  expect(resolveQuickPasteSlot('Digit2', ctrlAltMask, ctrlAltMask, true)).toBeNull();
  expect(resolveQuickPasteSlot('Digit2', ctrlShiftMask, ctrlShiftMask, true)).toBeNull();
  expect(resolveQuickPasteSlot('Digit2', metaMask, metaMask, true)).toBeNull();
  expect(resolveQuickPasteSlot('KeyV', CTRL_MODIFIER_MASK, CTRL_MODIFIER_MASK, true)).toBeNull();
});

test('macOS pins Shift+digits with or without Vi, including a still-held opening modifier', () => {
  const command = 1 << 3;
  for (const viMode of [true, false]) {
    const session = { viMode, quickModifiers: command };
    for (const code of ['Digit2', 'Numpad2']) {
      for (const mask of [SHIFT_MODIFIER_MASK, command | SHIFT_MODIFIER_MASK]) {
        expect(quickPastePinSlot(code, mask, session, 'macos', false)).toBe(1);
        expect(quickPastePinSlot(code, mask, session, 'macos', true)).toBeNull();
      }
      for (const mask of [0, command, CTRL_MODIFIER_MASK | SHIFT_MODIFIER_MASK]) {
        expect(quickPastePinSlot(code, mask, session, 'macos', false)).toBeNull();
      }
    }
  }
});

test('preserves exact panel chords and non-Mac Shift+digit behavior', () => {
  const quickModifiers = CTRL_MODIFIER_MASK | SHIFT_MODIFIER_MASK;
  const session = { viMode: false, quickModifiers };
  for (const os of ['macos', 'linux', 'windows']) {
    expect(quickPastePinSlot('Digit3', quickModifiers, session, os, false)).toBeNull();
    expect(resolveQuickPasteSlot('Digit3', quickModifiers, quickModifiers)).toBe(2);
  }
  for (const os of ['linux', 'windows']) {
    expect(quickPastePinSlot('Digit3', SHIFT_MODIFIER_MASK, session, os, false)).toBeNull();
    expect(
      quickPastePinSlot('Digit3', SHIFT_MODIFIER_MASK, { ...session, viMode: true }, os, false),
    ).toBe(2);
  }
});

test('flags bare vi-colliding final keys only when vi mode is enabled', () => {
  for (const code of [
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
  ]) {
    expect(quickPasteFinalKeyCollidesWithVi(code, true)).toBe(true);
    expect(quickPasteFinalKeyCollidesWithVi(code, false)).toBe(false);
  }
  for (const code of ['KeyV', 'KeyD', 'F1', null, undefined]) {
    expect(quickPasteFinalKeyCollidesWithVi(code, true)).toBe(false);
  }
});

test('search virtualization preserves the scroll extent at both ends and across page boundaries', () => {
  for (const count of [0, 1, 5, 50, 51, 10000]) {
    for (const first of [0, 15, 16, 17, 49, 50, 100, 9991, 9999]) {
      const { start, end, before, after } = quickPasteSearchRange(
        count,
        first,
        QUICK_PASTE_MAX_ITEMS * searchRowStride,
      );
      const rows = end - start;
      const gaps = Math.max(0, rows - 1) + Number(before > 0) + Number(after > 0);
      expect(before + after + rows * searchRowHeight + gaps * searchRowGap).toBe(
        Math.max(0, count * searchRowStride - searchRowGap),
      );
      expect(rows).toBeLessThan(50);
      if (first < count) {
        expect(start).toBeLessThanOrEqual(first);
        expect(end).toBeGreaterThanOrEqual(Math.min(count, first + QUICK_PASTE_MAX_ITEMS + 1));
      }
    }
  }
});

test('search mounts only the viewport and nearby keyboard targets after a resize', () => {
  for (const height of [0, 250, 405, 720, 1100]) {
    const visible = Math.ceil(height / searchRowStride);
    const { start, end } = quickPasteSearchRange(10000, 49, height);
    expect(start).toBeLessThan(49);
    expect(end).toBeGreaterThan(49 + visible + 1);
    expect(end - start).toBeLessThanOrEqual(visible + 5);
  }
  expect(quickPasteSearchRange(50, 0, 405).end).toBeLessThanOrEqual(9);
});

test('sums visible blocks and gaps when fitting the recent list', () => {
  // 5 collapsed-search rows at 520 px: 26 chrome + header 30 + list 212 + footer 25 + 2 gaps of 8.
  expect(quickPasteContentHeight(26, 8, [30, 212, 25])).toBe(309);
  // Wrapped footer increases the footer block height directly.
  expect(quickPasteContentHeight(26, 8, [30, 212, 42])).toBe(326);
  expect(quickPasteContentHeight(26, 8, [])).toBe(26);
  expect(quickPasteContentHeight(26, 8, [30.2])).toBe(57);
});

test('row selection helpers select only quick-slot buttons and never action buttons', () => {
  type FakeButton = {
    tagName: string;
    attrs: Record<string, string>;
    hasAttribute: (name: string) => boolean;
    matches: (selector: string) => boolean;
    isContentEditable: boolean;
  };
  const makeButton = (slot?: number, cls = ''): FakeButton => ({
    tagName: 'BUTTON',
    attrs: slot === undefined ? {} : { 'data-quick-slot': String(slot) },
    hasAttribute: (name) =>
      slot !== undefined && name === 'data-quick-slot' ? true : cls ? name === 'class' : false,
    matches: () => false,
    isContentEditable: false,
  });

  const row0 = makeButton(0);
  const row1 = makeButton(1);
  const copyBtn = makeButton(undefined, 'icon-button row-copy');
  const pinBtn = makeButton(undefined, 'icon-button row-pin');
  const deleteBtn = makeButton(undefined, 'icon-button row-delete');
  const moreBtn = makeButton(undefined, 'icon-button row-more');
  const outsideRow = makeButton(9);
  const allInside = new Set<unknown>([row0, row1, copyBtn, pinBtn, deleteBtn, moreBtn]);

  const list = {
    contains: (node: unknown) => allInside.has(node),
    querySelectorAll: (selector: string) => {
      expect(selector).toBe(QUICK_PANEL_ROW_SELECTOR);
      return [row0, row1];
    },
  } as unknown as HTMLElement;
  const main = { matches: () => false, isContentEditable: false } as unknown as HTMLElement;
  const body = { matches: () => false, isContentEditable: false } as unknown as HTMLElement;
  const searchInput = {
    tagName: 'INPUT',
    matches: (selector: string) => selector.includes('input'),
    isContentEditable: false,
  } as unknown as EventTarget;

  expect(quickPasteRowButtons(list)).toEqual([row0, row1]);
  expect(quickPasteRowButtons(null)).toEqual([]);

  expect(isQuickPasteRowSelectButton(row0 as unknown as EventTarget, list)).toBe(true);
  expect(isQuickPasteRowSelectButton(outsideRow as unknown as EventTarget, list)).toBe(false);
  for (const actionBtn of [copyBtn, pinBtn, deleteBtn, moreBtn]) {
    expect(isQuickPasteRowSelectButton(actionBtn as unknown as EventTarget, list)).toBe(false);
    expect(isQuickPasteListContext(actionBtn as unknown as EventTarget, main, list, body)).toBe(
      false,
    );
  }

  expect(isQuickPasteListContext(row0 as unknown as EventTarget, main, list, body)).toBe(true);
  expect(isQuickPasteListContext(main, main, list, body)).toBe(true);
  expect(isQuickPasteListContext(list, main, list, body)).toBe(true);
  expect(isQuickPasteListContext(body, main, list, body)).toBe(true);
  expect(isQuickPasteListContext(searchInput, main, list, body)).toBe(false);
});

test('formats quick paste timestamps and item summaries safely', () => {
  expect(formatQuickPasteTimestamp('')).toEqual({ label: '', full: '' });
  expect(formatQuickPasteTimestamp(null)).toEqual({ label: '', full: '' });
  expect(formatQuickPasteTimestamp('not-a-number')).toEqual({ label: '', full: '' });
  expect(formatQuickPasteTimestamp('0')).toEqual({ label: '', full: '' });

  const now = new Date(2026, 11, 22, 15, 30, 0);
  const sameDay = new Date(2026, 11, 22, 14, 5, 0).getTime();
  const yesterday = new Date(2026, 11, 21, 10, 0, 0).getTime();
  const formattedToday = formatQuickPasteTimestamp(String(sameDay), now);
  const formattedYesterday = formatQuickPasteTimestamp(String(yesterday), now);
  expect(formattedToday.label.length).toBeGreaterThan(0);
  expect(formattedToday.full.length).toBeGreaterThan(0);
  expect(formattedYesterday.label.length).toBeGreaterThan(0);
  expect(formattedYesterday.label).not.toBe(formattedToday.label);

  const tr = (key: string, values?: Record<string, string | number>) =>
    values && 0 in values ? `${key}:${values[0]}` : key;
  expect(quickPasteItemSummary({ kind: 'files', text: '', fileCount: 3 }, tr)).toBe(
    '0_file_references:3',
  );
  expect(quickPasteItemSummary({ kind: 'image', text: '', fileCount: null }, tr)).toBe('image');
  expect(
    quickPasteItemSummary({ kind: 'image', text: 'Image 640 × 480', fileCount: null }, tr),
  ).toBe('Image 640 × 480');
  expect(quickPasteItemSummary({ kind: 'text', text: 'hello', fileCount: null }, tr)).toBe('hello');
});

test.each([
  ['/tmp/项目/annual report.pdf', 'annual report.pdf'],
  ['C:\\Users\\Alice\\report.txt', 'report.txt'],
  ['\\\\server\\share\\folder\\', 'folder'],
  ['/tmp/a\\b.txt', 'a\\b.txt'],
  ['/', '/'],
])('quick panel names the file at %s', (text, name) => {
  expect(quickPasteItemSummary({ kind: 'files', text, fileCount: 3 }, (key) => key)).toBe(name);
});

test('quick panel drag accepts titlebar/blank areas and rejects interactive or list targets', () => {
  const makeTarget = (matches: readonly string[]) =>
    ({
      closest: (selector: string) => {
        const parts = selector.split(',').map((part) => part.trim());
        return parts.some((part) => matches.includes(part)) ? {} : null;
      },
    }) as unknown as EventTarget;

  const header = makeTarget(['.quick-paste-panel']);
  const headerButton = makeTarget(['.quick-paste-panel', 'button']);
  const searchInput = makeTarget(['.quick-paste-panel', '.quick-panel-search', 'input']);
  const listScrollbar = makeTarget(['.quick-paste-panel', '.quick-panel-list']);
  const resizeHandle = makeTarget(['.quick-paste-panel', '.window-resize-handles']);
  const menuItem = makeTarget(['.action-menu', 'button']);
  const outside = makeTarget([]);

  expect(canStartQuickPanelDrag(header, { button: 0, menuOpen: false, busy: false })).toBe(true);
  expect(canStartQuickPanelDrag(header, { button: 2, menuOpen: false, busy: false })).toBe(false);
  expect(canStartQuickPanelDrag(header, { button: 0, menuOpen: true, busy: false })).toBe(false);
  expect(canStartQuickPanelDrag(header, { button: 0, menuOpen: false, busy: true })).toBe(false);

  for (const blocked of [
    headerButton,
    searchInput,
    listScrollbar,
    resizeHandle,
    menuItem,
    outside,
  ]) {
    expect(canStartQuickPanelDrag(blocked, { button: 0, menuOpen: false, busy: false })).toBe(
      false,
    );
  }
  expect(canStartQuickPanelDrag(null, { button: 0, menuOpen: false, busy: false })).toBe(false);
});
