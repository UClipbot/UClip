import { beforeEach, describe, expect, it } from 'vitest';
import { setLocale } from '../i18n';
beforeEach(() => setLocale('zh-CN'));
import {
  bindingError,
  clampHistoryIndex,
  decodeViHistoryKey,
  DEFAULT_KEYS,
  formatRemovalKey,
  matchesKey,
  matchesRemovalKey,
  resolvePendingHistoryTarget,
  VI_PREFIX_TIMEOUT_MS,
  type PendingHistoryTarget,
  type ViKeyEvent,
  type ViPrefixState,
} from './keyboard';
const event = {
  code: 'KeyF',
  ctrlKey: true,
  metaKey: false,
  altKey: false,
  shiftKey: false,
  isComposing: false,
  repeat: false,
};
const viKey = (key: string, extra: Partial<ViKeyEvent> = {}): ViKeyEvent => ({
  key,
  ctrlKey: false,
  metaKey: false,
  altKey: false,
  repeat: false,
  isComposing: false,
  ...extra,
});
describe('window shortcut boundaries', () => {
  it('matches distinct unmodified presses of Delete and Backspace on all platforms', () => {
    expect(formatRemovalKey(DEFAULT_KEYS)).toBe('Delete / Backspace');
    for (const mac of [false, true]) {
      for (const key of ['Delete', 'Backspace']) {
        const press = { ...event, key, code: key, ctrlKey: false };
        expect(matchesRemovalKey(press, DEFAULT_KEYS, mac)).toBe(true);
        expect(matchesRemovalKey({ ...press, code: '' }, DEFAULT_KEYS, mac)).toBe(true);
        for (const flag of ['ctrlKey', 'metaKey', 'altKey', 'shiftKey', 'isComposing', 'repeat']) {
          expect(matchesRemovalKey({ ...press, [flag]: true }, DEFAULT_KEYS, mac)).toBe(false);
        }
      }
    }
    const numpad = { ...event, code: 'NumpadDecimal', ctrlKey: false };
    expect(matchesRemovalKey({ ...numpad, key: 'Delete' }, DEFAULT_KEYS, false)).toBe(true);
    expect(matchesRemovalKey({ ...numpad, key: '.' }, DEFAULT_KEYS, false)).toBe(false);
  });
  it('respects reassigned deletion and Backspace shortcuts', () => {
    const backspace = { ...event, code: 'Backspace', ctrlKey: false };
    const reassigned = { ...DEFAULT_KEYS, preview: { ...DEFAULT_KEYS.preview, code: 'Backspace' } };
    expect(formatRemovalKey(reassigned)).toBe('Delete');
    expect(matchesRemovalKey(backspace, reassigned, false)).toBe(false);
    const custom = { ...DEFAULT_KEYS, remove: { ...DEFAULT_KEYS.remove, code: 'F6' } };
    expect(formatRemovalKey(custom)).toBe('F6');
    expect(matchesRemovalKey(backspace, custom, false)).toBe(false);
    expect(matchesRemovalKey({ ...backspace, code: 'Delete' }, custom, false)).toBe(false);
    expect(matchesRemovalKey({ ...backspace, code: 'F6' }, custom, false)).toBe(true);
  });
  it('uses the platform primary key and refuses IME and repeated copy actions', () => {
    expect(matchesKey(event, DEFAULT_KEYS.search, false)).toBe(true);
    expect(matchesKey(event, DEFAULT_KEYS.search, true)).toBe(false);
    expect(matchesKey({ ...event, ctrlKey: false, metaKey: true }, DEFAULT_KEYS.search, true)).toBe(
      true,
    );
    expect(matchesKey({ ...event, isComposing: true }, DEFAULT_KEYS.search, false)).toBe(false);
    expect(
      matchesKey({ ...event, code: 'NumpadEnter', ctrlKey: false }, DEFAULT_KEYS.copy, false),
    ).toBe(true);
    expect(
      matchesKey(
        { ...event, code: 'Enter', ctrlKey: false, repeat: true },
        DEFAULT_KEYS.copy,
        false,
      ),
    ).toBe(false);
    expect(
      matchesKey(
        { ...event, code: 'ArrowDown', ctrlKey: false, repeat: true },
        DEFAULT_KEYS.down,
        false,
        true,
      ),
    ).toBe(true);
  });
  it('rejects duplicate assignments, system editing keys and plain typing for global actions', () => {
    expect(bindingError(DEFAULT_KEYS)).toBe('');
    expect(bindingError({ ...DEFAULT_KEYS, preview: DEFAULT_KEYS.copy })).toContain('\u91cd\u590d');
    expect(
      bindingError({ ...DEFAULT_KEYS, copy: { ...DEFAULT_KEYS.search, code: 'KeyC' } }),
    ).toContain('\u7cfb\u7edf\u6587\u672c\u7f16\u8f91');
    expect(
      bindingError({ ...DEFAULT_KEYS, search: { ...DEFAULT_KEYS.copy, code: 'Space' } }),
    ).toContain('Ctrl/Cmd');
  });
});

describe('history vi key decoder', () => {
  it('decodes exact logical single keys with expected repeat semantics and layout sensitivity', () => {
    expect(decodeViHistoryKey(null, viKey('j'), 100)).toEqual({
      state: null,
      action: 'down',
      consumed: true,
    });
    expect(decodeViHistoryKey(null, viKey('j', { repeat: true }), 120)).toEqual({
      state: null,
      action: 'down',
      consumed: true,
    });
    expect(decodeViHistoryKey(null, viKey('k', { repeat: true }), 140)).toEqual({
      state: null,
      action: 'up',
      consumed: true,
    });
    // Uppercase G works regardless of Shift state (e.g. CapsLock) and does not repeat.
    expect(decodeViHistoryKey(null, viKey('G'), 160)).toEqual({
      state: null,
      action: 'bottom',
      consumed: true,
    });
    expect(decodeViHistoryKey(null, viKey('G', { repeat: true }), 180)).toEqual({
      state: null,
      action: undefined,
      consumed: true,
    });
    expect(decodeViHistoryKey(null, viKey('/'), 200)).toEqual({
      state: null,
      action: 'search',
      consumed: true,
    });
    expect(decodeViHistoryKey(null, viKey('/', { repeat: true }), 220)).toEqual({
      state: null,
      action: undefined,
      consumed: true,
    });
    expect(decodeViHistoryKey(null, viKey('p'), 240)).toEqual({
      state: null,
      action: 'paste',
      consumed: true,
    });
    expect(decodeViHistoryKey(null, viKey('p', { repeat: true }), 260)).toEqual({
      state: null,
      action: undefined,
      consumed: true,
    });
    expect(decodeViHistoryKey(null, viKey('i'), 280)).toEqual({
      state: null,
      action: 'edit',
      consumed: true,
    });
    expect(decodeViHistoryKey(null, viKey('i', { repeat: true }), 300)).toEqual({
      state: null,
      action: undefined,
      consumed: true,
    });
    // Unmapped, uppercase non-G, and non-Latin logical keys are left untouched.
    for (const key of ['h', 'l', 'u', 'x', 'J', 'K', 'Y', 'D', 'P', 'I', '\u043e', 'Space']) {
      expect(decodeViHistoryKey(null, viKey(key), 320)).toEqual({
        state: null,
        consumed: false,
      });
    }
  });

  it('requires two separate keydowns for gg/yy/dd, ignores repeats, and expires after 1 second', () => {
    for (const [prefix, action] of [
      ['g', 'top'],
      ['y', 'yank'],
      ['d', 'delete'],
    ] as const) {
      let state: ViPrefixState = null;
      const first = decodeViHistoryKey(state, viKey(prefix), 1000);
      expect(first).toEqual({ state: { key: prefix, at: 1000 }, consumed: true });
      state = first.state;

      // Holding the first key does not complete the sequence or extend the timeout.
      const heldFirst = decodeViHistoryKey(state, viKey(prefix, { repeat: true }), 1500);
      expect(heldFirst).toEqual({ state: { key: prefix, at: 1000 }, consumed: true });
      state = heldFirst.state;

      // Second distinct press within timeout completes the sequence.
      const second = decodeViHistoryKey(state, viKey(prefix), 1000 + VI_PREFIX_TIMEOUT_MS - 1);
      expect(second).toEqual({ state: null, action, consumed: true });
      state = second.state;

      // Holding the second key after completion neither re-fires nor starts a new prefix.
      const heldAfter = decodeViHistoryKey(state, viKey(prefix, { repeat: true }), 2050);
      expect(heldAfter).toEqual({ state: null, consumed: true });

      // Timeout expires the pending prefix so a later press starts a fresh prefix.
      const started = decodeViHistoryKey(null, viKey(prefix), 3000);
      const expired = decodeViHistoryKey(started.state, viKey(prefix), 3000 + VI_PREFIX_TIMEOUT_MS);
      expect(expired).toEqual({
        state: { key: prefix, at: 3000 + VI_PREFIX_TIMEOUT_MS },
        consumed: true,
      });
    }
  });

  it('clears pending prefixes on unrelated keys, Escape, modifiers and IME without blocking normal keys', () => {
    const started = decodeViHistoryKey(null, viKey('g'), 100).state;
    expect(decodeViHistoryKey(started, viKey('ArrowDown'), 200)).toEqual({
      state: null,
      consumed: false,
    });
    expect(decodeViHistoryKey(started, viKey('Escape'), 200)).toEqual({
      state: null,
      consumed: false,
    });
    expect(decodeViHistoryKey(started, viKey('c', { ctrlKey: true }), 200)).toEqual({
      state: null,
      consumed: false,
    });
    expect(decodeViHistoryKey(started, viKey('g', { altKey: true }), 200)).toEqual({
      state: null,
      consumed: false,
    });
    expect(decodeViHistoryKey(started, viKey('g', { metaKey: true }), 200)).toEqual({
      state: null,
      consumed: false,
    });
    expect(decodeViHistoryKey(started, viKey('g', { isComposing: true }), 200)).toEqual({
      state: null,
      consumed: false,
    });
    expect(decodeViHistoryKey(started, viKey('g', { keyCode: 229 }), 200)).toEqual({
      state: null,
      consumed: false,
    });
    expect(decodeViHistoryKey(started, viKey('Process'), 200)).toEqual({
      state: null,
      consumed: false,
    });
    // Unrelated vi key clears prior prefix and still executes normally.
    expect(decodeViHistoryKey(started, viKey('j'), 200)).toEqual({
      state: null,
      action: 'down',
      consumed: true,
    });
    expect(decodeViHistoryKey(started, viKey('G'), 200)).toEqual({
      state: null,
      action: 'bottom',
      consumed: true,
    });
    // Cross-prefix key clears g and starts y instead of triggering gg or yy.
    const switched = decodeViHistoryKey(started, viKey('y'), 200);
    expect(switched).toEqual({ state: { key: 'y', at: 200 }, consumed: true });
    expect(decodeViHistoryKey(switched.state, viKey('g'), 250)).toEqual({
      state: { key: 'g', at: 250 },
      consumed: true,
    });
  });
});

describe('pending virtual history target resolution', () => {
  const baseTarget: PendingHistoryTarget = {
    index: 9999,
    scope: 'scope-1',
    snapshotKey: 'snap-1:0',
    focusMode: 'row',
  };
  const baseState = {
    scope: 'scope-1',
    snapshotKey: 'snap-1:0',
    total: 10000,
    ready: true,
    blocked: false,
    failed: false,
    itemsByPosition: new Map<number, { id: string }>([[0, { id: 'clip-0' }]]),
  };

  it('clamps empty and non-empty ranges cleanly', () => {
    expect(clampHistoryIndex(0, 0)).toBe(-1);
    expect(clampHistoryIndex(-5, 10)).toBe(0);
    expect(clampHistoryIndex(25, 10)).toBe(9);
  });

  it('waits while unloaded and resolves to the exact loaded record once in cache', () => {
    expect(resolvePendingHistoryTarget(null, baseState)).toEqual({ status: 'idle' });
    expect(resolvePendingHistoryTarget(baseTarget, baseState)).toEqual({ status: 'waiting' });

    const loaded = new Map(baseState.itemsByPosition);
    loaded.set(9999, { id: 'clip-9999' });
    expect(
      resolvePendingHistoryTarget(baseTarget, { ...baseState, itemsByPosition: loaded }),
    ).toEqual({
      status: 'resolved',
      index: 9999,
      clip: { id: 'clip-9999' },
      focusMode: 'row',
    });
  });

  it('discards stale targets on scope, snapshot, revision, failure, blocked, or bounds changes', () => {
    expect(resolvePendingHistoryTarget(baseTarget, { ...baseState, scope: 'scope-2' })).toEqual({
      status: 'discard',
      reason: 'scope',
    });
    expect(
      resolvePendingHistoryTarget(baseTarget, { ...baseState, snapshotKey: 'snap-2:0' }),
    ).toEqual({ status: 'discard', reason: 'snapshot' });
    expect(resolvePendingHistoryTarget(baseTarget, { ...baseState, failed: true })).toEqual({
      status: 'discard',
      reason: 'error',
    });
    expect(resolvePendingHistoryTarget(baseTarget, { ...baseState, blocked: true })).toEqual({
      status: 'discard',
      reason: 'blocked',
    });
    expect(resolvePendingHistoryTarget(baseTarget, { ...baseState, ready: false })).toEqual({
      status: 'discard',
      reason: 'blocked',
    });
    expect(resolvePendingHistoryTarget(baseTarget, { ...baseState, total: 5000 })).toEqual({
      status: 'discard',
      reason: 'bounds',
    });
    expect(resolvePendingHistoryTarget(baseTarget, { ...baseState, total: 0 })).toEqual({
      status: 'discard',
      reason: 'bounds',
    });
  });
});
