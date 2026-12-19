import { describe, expect, test } from 'vitest';
import {
  AI_PANEL_DEFAULT_WIDTH,
  AI_PANEL_MIN_WIDTH,
  AI_PANEL_NARROW_MIN_WIDTH,
  AI_PANEL_WIDTH_STORAGE_KEY,
  LEFT_PANEL_MIN_WIDTH,
  LEFT_PANEL_NARROW_MIN_WIDTH,
  aiPanelWidthBounds,
  clampAiPanelWidth,
  defaultAiPanelWidth,
  parseAiPanelWidth,
  readStoredAiPanelWidth,
  resolveAiPanelWidth,
  writeStoredAiPanelWidth,
  type WidthStorage,
} from './aiPanelWidth';

function memoryStorage(initial: Record<string, string> = {}): WidthStorage {
  const store = new Map(Object.entries(initial));
  return {
    getItem: (key) => store.get(key) ?? null,
    setItem: (key, value) => {
      store.set(key, value);
    },
    removeItem: (key) => {
      store.delete(key);
    },
  };
}

describe('aiPanelWidth', () => {
  test('uses 360px on regular workspaces and preserves narrow proportions', () => {
    expect(defaultAiPanelWidth(826, 840)).toBe(AI_PANEL_DEFAULT_WIDTH);
    expect(defaultAiPanelWidth(1200, 1214)).toBe(AI_PANEL_DEFAULT_WIDTH);
    expect(defaultAiPanelWidth(600, 614)).toBe(276);
    expect(defaultAiPanelWidth(466, 480)).toBe(219);
    expect(defaultAiPanelWidth(506, 520)).toBe(238);
  });

  test('allows AI panel to exceed 50% while preserving usable minimums on both sides', () => {
    const regular = aiPanelWidthBounds(826);
    expect(regular.min).toBe(AI_PANEL_MIN_WIDTH);
    expect(regular.max).toBe(826 - LEFT_PANEL_MIN_WIDTH);
    expect(regular.max).toBeGreaterThan(826 / 2);

    const wide = aiPanelWidthBounds(1200);
    expect(wide.min).toBe(AI_PANEL_MIN_WIDTH);
    expect(wide.max).toBe(1200 - LEFT_PANEL_MIN_WIDTH);
    expect(wide.max / 1200).toBeGreaterThan(0.5);
  });

  test('remains adjustable in a 480px narrow window with usable left and right bounds', () => {
    const narrow = aiPanelWidthBounds(466);
    expect(narrow.min).toBe(AI_PANEL_NARROW_MIN_WIDTH);
    expect(466 - narrow.max).toBeGreaterThanOrEqual(LEFT_PANEL_NARROW_MIN_WIDTH);
    expect(narrow.max - narrow.min).toBeGreaterThanOrEqual(60);
    expect(narrow.max).toBeGreaterThan(466 / 2);

    const def = defaultAiPanelWidth(466, 480);
    expect(def).toBeGreaterThan(narrow.min);
    expect(def).toBeLessThan(narrow.max);
  });

  test('bounds stay monotonic and valid across all workspace widths', () => {
    let previous = aiPanelWidthBounds(0);
    for (const width of [0, 120, 300, 395, 396, 420, 466, 506, 520, 572, 640, 826, 1200, 1920]) {
      const current = aiPanelWidthBounds(width);
      expect(current.min).toBeLessThanOrEqual(current.max);
      expect(current.min).toBeGreaterThanOrEqual(previous.min);
      expect(current.max).toBeGreaterThanOrEqual(previous.max);
      previous = current;
    }
    expect(aiPanelWidthBounds(-100)).toEqual({ min: 0, max: 0 });
    expect(aiPanelWidthBounds(Number.NaN)).toEqual({ min: 0, max: 0 });
  });

  test('clamps temporarily when workspace shrinks and restores preference when enlarged', () => {
    const storage = memoryStorage();
    expect(writeStoredAiPanelWidth(540, storage)).toBe(true);
    expect(readStoredAiPanelWidth(storage)).toBe(540);

    // Narrowed window clamps without changing the stored preference.
    expect(resolveAiPanelWidth(readStoredAiPanelWidth(storage), 466, 480)).toBe(266);
    expect(readStoredAiPanelWidth(storage)).toBe(540);

    // Enlarged window restores the saved preference.
    expect(resolveAiPanelWidth(readStoredAiPanelWidth(storage), 826, 840)).toBe(540);
    expect(resolveAiPanelWidth(readStoredAiPanelWidth(storage), 1200, 1214)).toBe(540);

    // Clearing restores default behavior.
    expect(writeStoredAiPanelWidth(null, storage)).toBe(true);
    expect(readStoredAiPanelWidth(storage)).toBeNull();
    expect(resolveAiPanelWidth(readStoredAiPanelWidth(storage), 826, 840)).toBe(360);
  });

  test('rejects invalid or corrupted storage values and survives storage exceptions', () => {
    for (const bad of [
      null,
      '',
      '  ',
      'abc',
      '360px',
      '-50',
      '0',
      '120',
      '99999',
      'NaN',
      'Infinity',
    ]) {
      expect(parseAiPanelWidth(bad)).toBeNull();
    }
    expect(parseAiPanelWidth(' 420 ')).toBe(420);
    expect(parseAiPanelWidth('420.6')).toBe(421);

    const corrupt = memoryStorage({ [AI_PANEL_WIDTH_STORAGE_KEY]: '{"bad":true}' });
    expect(readStoredAiPanelWidth(corrupt)).toBeNull();

    const throwing: WidthStorage = {
      getItem: () => {
        throw new Error('blocked');
      },
      setItem: () => {
        throw new Error('quota');
      },
      removeItem: () => {
        throw new Error('blocked');
      },
    };
    expect(readStoredAiPanelWidth(throwing)).toBeNull();
    expect(writeStoredAiPanelWidth(400, throwing)).toBe(false);
    expect(writeStoredAiPanelWidth(null, throwing)).toBe(false);
    expect(readStoredAiPanelWidth(null)).toBeNull();
    expect(writeStoredAiPanelWidth(400, null)).toBe(false);
    expect(writeStoredAiPanelWidth(null, null)).toBe(false);
    expect(clampAiPanelWidth(Number.NaN, 826)).toBe(360);
  });
});
