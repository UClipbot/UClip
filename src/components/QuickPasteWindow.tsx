import { useEffect, useEffectEvent, useLayoutEffect, useRef, useState } from 'react';
import type { QuickPasteItem, QuickPasteSnapshot } from '../generated/contracts';
import { t } from '../i18n';
import { safeError } from '../platform/client';
import {
  CTRL_MODIFIER_MASK,
  SHIFT_MODIFIER_MASK,
  cancelQuickPaste,
  editQuickPaste,
  expandQuickPaste,
  fitQuickPaste,
  onQuickPasteChanged,
  pinQuickPasteImage,
  quickPasteFinalKeyCollidesWithVi,
  quickPastePinSlot,
  quickPasteWindowHeight,
  readQuickPaste,
  resolveQuickPasteSlot,
  searchQuickPaste,
  selectQuickPaste,
} from '../platform/quickPaste';
import { decodeViHistoryKey, type ViPrefixState } from '../platform/keyboard';
import { useAppearance } from '../platform/useAppearance';
import { globalShortcutKeyCode } from '../platform/globalShortcut';
import { WindowResizeHandles } from './WindowResizeHandles';
import { ActionMenu } from './ActionMenu';
import { Icon } from './Icon';

const noItems: QuickPasteItem[] = [];
type ItemMenu = {
  anchor: HTMLButtonElement;
  token: string;
  slot: number;
  request?: number;
  point?: { x: number; y: number };
};

function modifiers(event: KeyboardEvent) {
  return (
    Number(event.ctrlKey) |
    (Number(event.shiftKey) << 1) |
    (Number(event.altKey) << 2) |
    (Number(event.metaKey) << 3)
  );
}

export function QuickPasteWindow() {
  const appearance = useAppearance();
  const [view, setView] = useState<QuickPasteSnapshot | null>(null);
  const [error, setError] = useState('');
  const [refreshError, setRefreshError] = useState('');
  const [busy, setBusy] = useState(false);
  const [itemMenu, setItemMenu] = useState<ItemMenu | null>(null);
  const [search, setSearch] = useState<{ token: string; query: string; request: number } | null>(
    null,
  );
  const [matches, setMatches] = useState<{
    request: number;
    items: QuickPasteItem[];
    error?: string;
  } | null>(null);
  const [composing, setComposing] = useState(false);
  const nextRequest = useRef(0);
  const composingRef = useRef(false);
  const viPrefixRef = useRef<ViPrefixState>(null);
  const pressedKeysRef = useRef<Set<string>>(new Set());
  const focusGeneration = useRef(0);
  const main = useRef<HTMLElement>(null);
  const searchField = useRef<HTMLInputElement>(null);
  const searchToggle = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLOListElement>(null);
  const lastFit = useRef<{ token: string; height: number } | null>(null);
  const acting = useRef(false);
  const current = useRef(view);
  const os = appearance.snapshot?.platform.os;
  const viMode = !!view?.viMode;
  const pinByNumber = viMode || os === 'macos';
  const activeSearch = search && view?.token === search.token && !view.feedbackOnly ? search : null;
  const searchOpen = activeSearch !== null;
  const query = activeSearch?.query.trim();
  const found = query && !composing && matches?.request === activeSearch?.request ? matches : null;
  const items = query ? (found?.items ?? noItems) : (view?.items ?? noItems);
  const searchPending = !!query && !found;
  const loading = query ? searchPending : view?.loading;
  const menu =
    view &&
    itemMenu &&
    itemMenu.token === view.token &&
    itemMenu.request === found?.request &&
    items[itemMenu.slot] &&
    !loading &&
    !busy &&
    !view.result &&
    !view.feedbackOnly
      ? itemMenu
      : null;

  function clearViPrefix() {
    viPrefixRef.current = null;
  }

  function rowButtons(): HTMLButtonElement[] {
    return list.current ? Array.from(list.current.querySelectorAll('button')) : [];
  }

  function focusedRowIndex(): number {
    const active = document.activeElement;
    if (!(active instanceof HTMLButtonElement)) return -1;
    return rowButtons().indexOf(active);
  }

  function focusRow(index: number) {
    const buttons = rowButtons();
    if (!buttons.length) {
      main.current?.focus();
      return;
    }
    const clamped = Math.max(0, Math.min(buttons.length - 1, index));
    buttons[clamped]?.focus();
  }

  function canActivateSlot(session: QuickPasteSnapshot, slotIndex: number): boolean {
    if (
      session.token !== view?.token ||
      acting.current ||
      busy ||
      session.result ||
      session.feedbackOnly ||
      loading ||
      composingRef.current
    )
      return false;
    if (searchOpen) {
      const liveValue = searchField.current?.value.trim() ?? '';
      if (activeSearch?.request !== nextRequest.current || liveValue !== (query ?? ''))
        return false;
      if (query && (found?.request !== activeSearch?.request || !!found?.error)) return false;
    }
    return !!items[slotIndex];
  }

  useEffect(() => {
    document.body.classList.add('quick-paste-window');
    let disposed = false;
    let generation = 0;
    let unlisten: (() => void) | undefined;
    const refresh = async () => {
      const request = ++generation;
      try {
        const next = await readQuickPaste();
        if (disposed || request !== generation) return;
        if (current.current?.token !== next?.token) {
          if (next) main.current?.focus({ preventScroll: true });
          clearViPrefix();
          pressedKeysRef.current.clear();
          composingRef.current = false;
          setError('');
          setItemMenu(null);
          setSearch(null);
          setMatches(null);
          setComposing(false);
        }
        setRefreshError('');
        // Native fitting can be skipped before show or during a Windows width drag.
        // Retry on the post-show or end-of-drag notification even for the same content.
        if (lastFit.current?.height !== window.innerHeight) lastFit.current = null;
        current.current = next;
        setView(next);
      } catch (failure) {
        if (!disposed && request === generation) setRefreshError(safeError(failure).message);
      }
    };
    void onQuickPasteChanged(() => void refresh()).then(
      (stop) => {
        if (disposed) stop();
        else {
          unlisten = stop;
          void refresh();
        }
      },
      () => void refresh(),
    );
    window.addEventListener('focus', refresh);
    return () => {
      disposed = true;
      window.removeEventListener('focus', refresh);
      unlisten?.();
      document.body.classList.remove('quick-paste-window');
    };
  }, []);

  useEffect(() => {
    if (searchOpen) searchField.current?.focus();
  }, [searchOpen]);

  useEffect(() => {
    if (!activeSearch || !query || composing || view?.result) return;
    const { token, request } = activeSearch;
    let disposed = false;
    const timer = window.setTimeout(() => {
      void searchQuickPaste(token, request, query).then(
        (items) => {
          if (!disposed) setMatches({ request, items });
        },
        (failure) => {
          if (!disposed) setMatches({ request, items: noItems, error: safeError(failure).message });
        },
      );
    }, 100);
    return () => {
      disposed = true;
      window.clearTimeout(timer);
    };
  }, [activeSearch, query, composing, view?.result]);

  // Ask native code for a window height that fits the visible content. It never persists a size.
  const fitWindow = useEffectEvent((force: boolean) => {
    if (!main.current || !view || document.hidden) return;
    // Keep the current height while the results are temporarily empty.
    if (loading && !items.length) return;
    const { token } = view;
    const height = quickPasteWindowHeight(main.current, list.current);
    if (!force && token === lastFit.current?.token && height === lastFit.current.height) return;
    const request = { token, height };
    lastFit.current = request;
    void fitQuickPaste(token, height).catch(() => {
      if (lastFit.current === request) lastFit.current = null;
    });
  });
  useLayoutEffect(() => {
    fitWindow(false);
  });
  useEffect(() => {
    const panel = main.current;
    if (!panel) return;
    const observer = new ResizeObserver(() => fitWindow(false));
    observer.observe(panel);
    const onFocus = () => fitWindow(true);
    const onVisibilityChange = () => {
      if (document.visibilityState === 'visible') fitWindow(true);
    };
    window.addEventListener('focus', onFocus);
    document.addEventListener('visibilitychange', onVisibilityChange);
    return () => {
      observer.disconnect();
      window.removeEventListener('focus', onFocus);
      document.removeEventListener('visibilitychange', onVisibilityChange);
    };
  }, []);

  useEffect(() => {
    const clearKeys = () => {
      pressedKeysRef.current.clear();
      focusGeneration.current++;
    };
    const onKeyUp = (event: KeyboardEvent) => {
      pressedKeysRef.current.delete(event.code || event.key);
    };
    window.addEventListener('keyup', onKeyUp);
    window.addEventListener('blur', clearKeys);
    return () => {
      window.removeEventListener('keyup', onKeyUp);
      window.removeEventListener('blur', clearKeys);
    };
  }, []);

  useEffect(() => {
    if (!viMode) {
      clearViPrefix();
      return;
    }
    const cancel = () => clearViPrefix();
    window.addEventListener('pointerdown', cancel, true);
    window.addEventListener('blur', cancel);
    return () => {
      window.removeEventListener('pointerdown', cancel, true);
      window.removeEventListener('blur', cancel);
    };
  }, [viMode]);

  useEffect(() => {
    clearViPrefix();
  }, [searchOpen, query]);

  useEffect(() => {
    if (
      !viMode ||
      !view ||
      view.feedbackOnly ||
      view.result ||
      searchOpen ||
      loading ||
      !items.length
    ) {
      return;
    }
    const active = document.activeElement;
    if (active === document.body || active === main.current) {
      rowButtons()[0]?.focus({ preventScroll: true });
    }
  }, [viMode, view?.token, view?.feedbackOnly, view?.result, searchOpen, loading, items.length]);

  function closeSearch() {
    clearViPrefix();
    composingRef.current = false;
    ++nextRequest.current;
    setItemMenu(null);
    setSearch(null);
    setMatches(null);
    setComposing(false);
    if (viMode) main.current?.focus({ preventScroll: true });
    else searchToggle.current?.focus();
  }

  function openSearch(token: string) {
    clearViPrefix();
    composingRef.current = false;
    updateSearch(token, '');
  }

  function updateSearch(token: string, query: string) {
    const request = ++nextRequest.current;
    setError('');
    setItemMenu(null);
    setMatches(null);
    setSearch({ token, query, request });
  }

  async function act(session: QuickPasteSnapshot, action: () => Promise<unknown>) {
    if (acting.current) return;
    acting.current = true;
    setItemMenu(null);
    setBusy(true);
    setError('');
    try {
      await action();
    } catch (failure) {
      if (current.current?.token === session.token) setError(safeError(failure).message);
    } finally {
      acting.current = false;
      setBusy(false);
    }
  }

  useEffect(() => {
    const handle = (event: KeyboardEvent) => {
      const session = current.current;
      const typingInSearch = event.target === searchField.current;
      if (
        session?.feedbackOnly ||
        !os ||
        !document.hasFocus() ||
        event.defaultPrevented ||
        event.isComposing ||
        composingRef.current ||
        event.keyCode === 229 ||
        event.key === 'Process'
      ) {
        clearViPrefix();
        return;
      }
      const keyId = event.code || event.key;
      const isRepeat = event.repeat && pressedKeysRef.current.has(keyId);
      // WebKitGTK can mark the first fresh bare key as a repeat after a global grab.
      const canExpand = os === 'linux' ? !isRepeat : !event.repeat;
      pressedKeysRef.current.add(keyId);
      const mask = modifiers(event);
      const keyCode = globalShortcutKeyCode(event, os);
      if (!session) {
        // Native focus can arrive before the first session snapshot reaches the WebView.
        // Look up a possible bare expansion key without replaying any slot or Vi action.
        if (mask === 0 && canExpand && !typingInSearch) {
          const generation = focusGeneration.current;
          void readQuickPaste().then(
            (next) => {
              if (
                !next ||
                next.feedbackOnly ||
                keyCode !== next.finalKey ||
                quickPasteFinalKeyCollidesWithVi(next.finalKey, next.viMode) ||
                focusGeneration.current !== generation ||
                !document.hasFocus()
              ) {
                return;
              }
              void act(next, () => expandQuickPaste(next.token));
            },
            () => {},
          );
        }
        return;
      }
      // A globally registered chord is handled by Rust. Some WebViews also deliver it locally.
      if (
        (keyCode === session.mainCode && mask === session.mainModifiers) ||
        (keyCode === session.quickCode && mask === session.quickModifiers)
      ) {
        clearViPrefix();
        event.preventDefault();
        return;
      }
      if (
        event.key.toLowerCase() === 'f' &&
        (mask === CTRL_MODIFIER_MASK || (os === 'macos' && mask === 8))
      ) {
        clearViPrefix();
        event.preventDefault();
        if (!isRepeat && !session.result && !busy) {
          if (searchOpen) closeSearch();
          else openSearch(session.token);
        }
        return;
      }
      if (event.key === 'Escape') {
        clearViPrefix();
        event.preventDefault();
        if (!isRepeat) {
          if (session.result) {
            void act(session, () => cancelQuickPaste(session.token));
          } else if (viMode && typingInSearch) {
            if (items.length > 0) focusRow(0);
            else main.current?.focus();
          } else if (searchOpen || event.target === searchField.current) {
            closeSearch();
          } else {
            void act(session, () => cancelQuickPaste(session.token));
          }
        }
        return;
      }
      const pinSlot = quickPastePinSlot(event.code, mask, session, os, typingInSearch);
      if (pinSlot !== null) {
        clearViPrefix();
        event.preventDefault();
        const repeatedPin = os === 'macos' ? isRepeat : event.repeat;
        if (!repeatedPin && items[pinSlot]?.kind === 'image' && canActivateSlot(session, pinSlot)) {
          void act(session, () => pinQuickPasteImage(session.token, pinSlot, found?.request));
        }
        return;
      }
      const slot = resolveQuickPasteSlot(event.code, mask, session.quickModifiers, typingInSearch);
      if (slot !== null) {
        clearViPrefix();
        event.preventDefault();
        if (!isRepeat && canActivateSlot(session, slot)) {
          void act(session, () => selectQuickPaste(session.token, slot, found?.request));
        }
        return;
      }
      if (typingInSearch) {
        if (mask === 0 && event.key === 'ArrowDown' && items.length) {
          event.preventDefault();
          list.current?.querySelector('button')?.focus();
        }
        if (mask === 0 && event.key === 'Enter') {
          event.preventDefault();
          if (!isRepeat && canActivateSlot(session, 0)) {
            void act(session, () => selectQuickPaste(session.token, 0, found?.request));
          }
        }
        return;
      }
      if (
        mask === SHIFT_MODIFIER_MASK &&
        event.key === 'Enter' &&
        event.target instanceof HTMLButtonElement &&
        list.current
      ) {
        const focusedSlot = Array.from(list.current.querySelectorAll('button')).indexOf(
          event.target,
        );
        if (focusedSlot !== -1 && items[focusedSlot]?.kind === 'image') {
          clearViPrefix();
          event.preventDefault();
          if (!isRepeat && canActivateSlot(session, focusedSlot)) {
            void act(session, () => pinQuickPasteImage(session.token, focusedSlot, found?.request));
          }
          return;
        }
      }
      const target = event.target;
      const inListContext =
        target instanceof HTMLElement &&
        !target.matches('input, textarea, select') &&
        !target.isContentEditable &&
        (target === main.current ||
          target === document.body ||
          target === list.current ||
          (list.current !== null && list.current.contains(target) && target.tagName === 'BUTTON'));
      if (viMode && inListContext && mask === 0 && event.key === 'Enter') {
        clearViPrefix();
        event.preventDefault();
        const focusedSlot = Math.max(0, focusedRowIndex());
        if (!isRepeat && canActivateSlot(session, focusedSlot)) {
          void act(session, () => selectQuickPaste(session.token, focusedSlot, found?.request));
        }
        return;
      }
      if (viMode) {
        if (!inListContext || window.getSelection()?.isCollapsed === false || event.key === 'd') {
          clearViPrefix();
        } else {
          const decoded = decodeViHistoryKey(
            viPrefixRef.current,
            {
              key: event.key,
              ctrlKey: event.ctrlKey,
              metaKey: event.metaKey,
              altKey: event.altKey,
              repeat: isRepeat,
              isComposing: event.isComposing,
              keyCode: event.keyCode,
            },
            performance.now(),
          );
          viPrefixRef.current = decoded.state;
          if (decoded.consumed) {
            event.preventDefault();
            if (decoded.action === 'search') {
              if (!session.result && !busy) {
                if (searchOpen) searchField.current?.focus();
                else openSearch(session.token);
              }
            } else if (
              decoded.action === 'down' ||
              decoded.action === 'up' ||
              decoded.action === 'top' ||
              decoded.action === 'bottom'
            ) {
              if (!loading && !session.result && !busy && !found?.error && items.length > 0) {
                const currentIdx = Math.max(0, focusedRowIndex());
                if (decoded.action === 'down') {
                  focusRow(currentIdx + 1);
                } else if (decoded.action === 'up') {
                  focusRow(currentIdx - 1);
                } else if (decoded.action === 'top') {
                  focusRow(0);
                } else {
                  focusRow(items.length - 1);
                }
              }
            } else if (
              decoded.action === 'paste' ||
              decoded.action === 'yank' ||
              decoded.action === 'edit'
            ) {
              const targetSlot = Math.max(0, focusedRowIndex());
              if (canActivateSlot(session, targetSlot)) {
                if (decoded.action === 'paste') {
                  void act(session, () =>
                    selectQuickPaste(session.token, targetSlot, found?.request, true),
                  );
                } else if (decoded.action === 'yank') {
                  void act(session, () =>
                    selectQuickPaste(session.token, targetSlot, found?.request, false),
                  );
                } else if (items[targetSlot]?.kind !== 'image') {
                  void act(session, () =>
                    editQuickPaste(session.token, targetSlot, found?.request),
                  );
                }
              }
            }
            return;
          }
        }
      }
      if (
        mask === 0 &&
        !searchOpen &&
        keyCode === session.finalKey &&
        !quickPasteFinalKeyCollidesWithVi(session.finalKey, session.viMode)
      ) {
        clearViPrefix();
        event.preventDefault();
        if (canExpand) void act(session, () => expandQuickPaste(session.token));
      }
    };
    document.addEventListener('keydown', handle);
    return () => document.removeEventListener('keydown', handle);
  }, [
    os,
    view?.token,
    items,
    found?.request,
    found?.error,
    loading,
    searchOpen,
    activeSearch?.request,
    busy,
    query,
    viMode,
  ]);

  const warning = view?.result?.warning;
  const failure =
    error ||
    found?.error ||
    refreshError ||
    appearance.error ||
    (view?.error && safeError(view.error).message);
  const result = view?.result;
  const finalKey = view?.finalKey?.replace(/^Key/, '') ?? view?.mainShortcut ?? '';
  const feedbackOnly = view?.feedbackOnly ?? false;
  return (
    <main
      ref={main}
      tabIndex={-1}
      className="quick-paste-panel"
      data-vi-mode={viMode ? 'true' : undefined}
      aria-label={t('quick_paste')}
    >
      {!feedbackOnly && (os === 'windows' || os === 'linux') && (
        <WindowResizeHandles os={os} horizontalOnly onError={setError} />
      )}
      <header className="quick-paste-header">
        <strong>{t('quick_paste')}</strong>
        {view && !feedbackOnly && (
          <div className="quick-paste-header-actions">
            {view.copyOnly && <span>{t('quick_paste_copy_only')}</span>}
            <button
              ref={searchToggle}
              className="icon-button"
              type="button"
              aria-label={t('search_history')}
              aria-controls="quick-paste-search"
              aria-expanded={searchOpen}
              aria-keyshortcuts={os === 'macos' ? 'Control+F Meta+F' : 'Control+F'}
              title={`${t('search_history')} (${os === 'macos' ? '⌘F' : 'Ctrl+F'})`}
              disabled={busy || !!result}
              onClick={() => (searchOpen ? closeSearch() : openSearch(view.token))}
            >
              <Icon name="search" size={16} />
            </button>
          </div>
        )}
      </header>
      {view && !feedbackOnly && (
        <label
          id="quick-paste-search"
          className="search-box quick-paste-search"
          hidden={!searchOpen}
        >
          <Icon name="search" size={16} />
          {/* WebKitGTK can stall the first Quick Paste action when mounting a search input. */}
          <input
            ref={searchField}
            type="text"
            role="searchbox"
            aria-label={t('search_history')}
            placeholder={t('search_history_2')}
            value={activeSearch?.query ?? ''}
            readOnly={busy || !!result}
            onChange={(event) => {
              if (activeSearch) updateSearch(view.token, event.target.value);
            }}
            onCompositionStart={() => {
              clearViPrefix();
              composingRef.current = true;
              setComposing(true);
            }}
            onCompositionEnd={(event) => {
              composingRef.current = false;
              if (activeSearch) updateSearch(view.token, event.currentTarget.value);
              setComposing(false);
            }}
          />
        </label>
      )}
      {view && !feedbackOnly && (
        <ol ref={list} className="quick-paste-items" aria-busy={loading || busy}>
          {items.map((item, index) => (
            <li key={index}>
              <button
                type="button"
                aria-keyshortcuts={
                  item.kind === 'image'
                    ? pinByNumber
                      ? `Shift+${index + 1} Shift+Enter`
                      : 'Shift+Enter'
                    : undefined
                }
                disabled={busy || !!result}
                onClick={() => {
                  if (canActivateSlot(view, index)) {
                    void act(view, () => selectQuickPaste(view.token, index, found?.request));
                  }
                }}
                aria-haspopup="menu"
                aria-expanded={menu?.slot === index}
                onContextMenu={(event) => {
                  event.preventDefault();
                  if (!canActivateSlot(view, index)) return;
                  setItemMenu({
                    anchor: event.currentTarget,
                    token: view.token,
                    slot: index,
                    request: found?.request,
                    point: { x: event.clientX, y: event.clientY },
                  });
                }}
                onKeyDown={(event) => {
                  if (event.key !== 'ContextMenu' && !(event.shiftKey && event.key === 'F10'))
                    return;
                  event.preventDefault();
                  if (event.nativeEvent.isComposing || !canActivateSlot(view, index)) return;
                  setItemMenu({
                    anchor: event.currentTarget,
                    token: view.token,
                    slot: index,
                    request: found?.request,
                  });
                }}
              >
                <kbd>{index + 1}</kbd>
                {item.thumbnail ? (
                  <img src={item.thumbnail} alt="" />
                ) : (
                  <Icon name={item.kind === 'files' ? 'file' : item.kind} size={17} />
                )}
                <span>
                  {item.kind === 'files'
                    ? t('0_file_references', { 0: item.fileCount ?? 0 })
                    : item.kind === 'image'
                      ? t('image')
                      : item.text}
                </span>
                {item.originalPosition !== null && (
                  <span
                    className="original-position"
                    title={t('original_item_number', { 0: item.originalPosition })}
                    aria-label={t('original_item_number', { 0: item.originalPosition })}
                  >
                    #{item.originalPosition}
                  </span>
                )}
              </button>
            </li>
          ))}
        </ol>
      )}
      {view && menu && (
        <ActionMenu anchor={menu.anchor} point={menu.point} onClose={() => setItemMenu(null)}>
          <button
            type="button"
            role="menuitem"
            onClick={() => {
              if (canActivateSlot(view, menu.slot)) {
                void act(view, () => selectQuickPaste(menu.token, menu.slot, menu.request));
              }
            }}
          >
            <Icon name="copy" size={15} />
            {t(view.copyOnly ? 'copy' : 'paste')}
          </button>
          {items[menu.slot]?.kind === 'image' && (
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                if (canActivateSlot(view, menu.slot)) {
                  void act(view, () =>
                    pinQuickPasteImage(menu.token, menu.slot, menu.request, true),
                  ).then(() =>
                    requestAnimationFrame(() => {
                      if (current.current?.token === menu.token && document.hasFocus())
                        menu.anchor.focus({ preventScroll: true });
                    }),
                  );
                }
              }}
            >
              <Icon name="pin" size={15} />
              {t('pin_image_to_desktop')}
            </button>
          )}
        </ActionMenu>
      )}
      <div role="status" className="quick-paste-status">
        {result &&
          t(
            result.pasteRequested
              ? 'copied_and_requested_paste_to_original_app'
              : 'quick_paste_copied_manually',
          )}
        {warning && (
          <div>
            {t(
              os === 'macos' && warning.code === 'restricted'
                ? 'quick_paste_allow_accessibility'
                : safeError(warning).message,
            )}
          </div>
        )}
        {failure && <div>{t(failure)}</div>}
        {!failure && !result && loading && t('searching')}
        {view &&
          !feedbackOnly &&
          !loading &&
          !items.length &&
          !failure &&
          !result &&
          t(query ? 'no_matching_records' : 'quick_paste_empty')}
      </div>
      {view && feedbackOnly && (
        <button
          className="secondary-button"
          type="button"
          onClick={() => void act(view, () => cancelQuickPaste(view.token))}
        >
          {t('dismiss_notification')}
        </button>
      )}
      {view && !feedbackOnly && (
        <footer className="quick-paste-footer">
          <span>
            {t('quick_paste_open_main_0', {
              0:
                searchOpen || quickPasteFinalKeyCollidesWithVi(view.finalKey, viMode)
                  ? view.mainShortcut
                  : finalKey,
            })}
          </span>
          {searchOpen && items.length > 0 && <span>{t('quick_paste_ctrl_paste')}</span>}
          {items.some((item) => item.kind === 'image') && (
            <span>{t(pinByNumber ? 'quick_paste_number_pin' : 'quick_paste_shift_pin')}</span>
          )}
          <span>{t(searchOpen && viMode ? 'quick_paste_vi_esc' : 'quick_paste_esc_close')}</span>
        </footer>
      )}
    </main>
  );
}
