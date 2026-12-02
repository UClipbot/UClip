import { expect, test } from 'vitest';
import {
  QUICK_PASTE_DEFAULT_ITEMS,
  QUICK_PASTE_MAX_ITEMS,
  QUICK_PASTE_MIN_ITEMS,
} from '../generated/contracts';
import {
  SHIFT_MODIFIER_MASK,
  quickPasteDigitSlot,
  resolveQuickPasteDigitAction,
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

test('routes plain digits and held panel modifiers to paste, and Shift+digits to pin', () => {
  const ctrlMask = 1;
  const ctrlShiftMask = 1 | SHIFT_MODIFIER_MASK;
  const altMask = 1 << 2;

  expect(resolveQuickPasteDigitAction('Digit1', 0, ctrlMask)).toEqual({ slot: 0, action: 'paste' });
  expect(resolveQuickPasteDigitAction('Digit5', ctrlMask, ctrlMask)).toEqual({
    slot: 4,
    action: 'paste',
  });
  expect(resolveQuickPasteDigitAction('Digit2', ctrlShiftMask, ctrlShiftMask)).toEqual({
    slot: 1,
    action: 'paste',
  });
  expect(resolveQuickPasteDigitAction('Digit1', SHIFT_MODIFIER_MASK, ctrlMask)).toEqual({
    slot: 0,
    action: 'pin',
  });
  expect(resolveQuickPasteDigitAction('Numpad5', SHIFT_MODIFIER_MASK, ctrlShiftMask)).toEqual({
    slot: 4,
    action: 'pin',
  });
  expect(resolveQuickPasteDigitAction('Digit3', altMask, ctrlMask)).toBeNull();
  expect(resolveQuickPasteDigitAction('KeyV', SHIFT_MODIFIER_MASK, ctrlMask)).toBeNull();
});
