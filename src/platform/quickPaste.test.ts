import { expect, test } from 'vitest';
import {
  QUICK_PASTE_DEFAULT_ITEMS,
  QUICK_PASTE_MAX_ITEMS,
  QUICK_PASTE_MIN_ITEMS,
} from '../generated/contracts';
import {
  CTRL_MODIFIER_MASK,
  SHIFT_MODIFIER_MASK,
  quickPasteContentHeight,
  quickPasteDigitSlot,
  quickPasteFinalKeyCollidesWithVi,
  quickPastePinSlot,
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

test('sums only visible panel blocks plus flex gaps for the window fit', () => {
  // 5 collapsed-search rows at 520 px: 26 chrome + header 30 + list 212 + footer 25 + 2 gaps of 8.
  expect(quickPasteContentHeight(26, 8, [30, 212, 25])).toBe(309);
  // Expanded search adds the search box (34 px) and one more 8 px gap.
  expect(quickPasteContentHeight(26, 8, [30, 34, 212, 25])).toBe(351);
  // Wrapped footer increases the footer block height directly.
  expect(quickPasteContentHeight(26, 8, [30, 212, 42])).toBe(326);
  expect(quickPasteContentHeight(26, 8, [30, 34, 212, 42])).toBe(368);
  expect(quickPasteContentHeight(26, 8, [])).toBe(26);
  expect(quickPasteContentHeight(26, 8, [30.2])).toBe(57);
});
