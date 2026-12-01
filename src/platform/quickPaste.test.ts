import { expect, test } from 'vitest';
import {
  QUICK_PASTE_DEFAULT_ITEMS,
  QUICK_PASTE_MAX_ITEMS,
  QUICK_PASTE_MIN_ITEMS,
} from '../generated/contracts';
import { quickPasteDigitSlot } from './quickPaste';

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
