import { useEffect, useEffectEvent, useLayoutEffect, useRef, useState } from 'react';
import type {
  AppError,
  QuickPasteIntent,
  QuickPasteItem,
  QuickPasteSnapshot,
} from '../generated/contracts';
import { t } from '../i18n';
import { safeError } from '../platform/client';
import {
  CTRL_MODIFIER_MASK,
  QUICK_PANEL_ROW_SELECTOR,
  SHIFT_MODIFIER_MASK,
  canStartQuickPanelDrag,
  cancelQuickPaste,
  setQuickPasteContinuous,
  changeQuickPastePin,
  editQuickPaste,
  openQuickPasteItem,
  expandQuickPaste,
  fitQuickPaste,
  formatQuickPasteTimestamp,
  isQuickPasteListContext,
  isQuickPasteRowSelectButton,
  onQuickPasteChanged,
  pinQuickPasteImage,
  quickPasteFinalKeyCollidesWithVi,
  quickPasteItemSummary,
  quickPastePinSlot,
  quickPasteSearchRange,
  type QuickPasteFit,
  quickPasteWindowHeight,
  readQuickPaste,
  resolveQuickPasteSlot,
  searchQuickPaste,
  searchRowGap,
  searchRowHeight,
  searchRowStride as rowStride,
  selectQuickPaste,
  startQuickPasteDrag,
  trashQuickPasteItem,
} from '../platform/quickPaste';
import { clipMenuActionsVisibility, useHistoryDisplay } from '../platform/historyDisplay';
import { decodeViHistoryKey, type ViPrefixState } from '../platform/keyboard';
import { useAppearance } from '../platform/useAppearance';
import { globalShortcutKeyCode } from '../platform/globalShortcut';
import { WindowResizeHandles } from './WindowResizeHandles';
import { QuickPasteItemMenu, type ItemMenu } from './QuickPasteItemMenu';
import { ClipRowActions } from './ClipRowActions';
import { Highlighted } from './Highlighted';
import { BrandMark, Icon, type IconName } from './Icon';
import './quickPanel.css';

const noItems: QuickPasteItem[] = [];

type SearchState = {
  token: string;
  query: string;
  request: number;
  immediate?: boolean;
};

function modifiers(event: KeyboardEvent) {
  return (
    Number(event.ctrlKey) |
    (Number(event.shiftKey) << 1) |
    (Number(event.altKey) << 2) |
    (Number(event.metaKey) << 3)
  );
}

function kindIcon(kind: QuickPasteItem['kind']): IconName {
  return kind === 'files' ? 'file' : kind;
}

function kindLabel(kind: QuickPasteItem['kind']): string {
  return t(kind === 'files' ? 'file' : kind);
}

export function QuickPasteWindow() {
  const appearance = useAppearance();
  const { display: rowDisplay } = useHistoryDisplay();
  const [view, setView] = useState<QuickPasteSnapshot | null>(null);
  const [error, setError] = useState('');
  const [refreshError, setRefreshError] = useState('');
  const [continuous, setContinuous] = useState(false);
  const [queuedCount, setQueuedCount] = useState(0);
  const series = useRef<{ token: string; slots: number[] } | null>(null);
  const [busy, setBusy] = useState(false);
  const [itemMenu, setItemMenu] = useState<ItemMenu | null>(null);
  const [search, setSearch] = useState<SearchState | null>(null);
  const [matches, setMatches] = useState<{
    request: number;
    items: QuickPasteItem[];
    hasMore: boolean;
    pageError?: AppError;
    error?: string;
  } | null>(null);
  const [composing, setComposing] = useState(false);
  const nextRequest = useRef(0);
  const refreshGeneration = useRef(0);
  const loadingPage = useRef<{ request: number; offset: number } | null>(null);
  const [firstVisible, setFirstVisible] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(() => window.innerHeight);
  const pendingFocus = useRef<number | null>(null);
  const composingRef = useRef(false);
  const viPrefixRef = useRef<ViPrefixState>(null);
  const pressedKeysRef = useRef<Set<string>>(new Set());
  const focusGeneration = useRef(0);
  const main = useRef<HTMLElement>(null);
  const searchField = useRef<HTMLInputElement>(null);
  const searchToggle = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLOListElement>(null);
  const lastFit = useRef<QuickPasteFit | null>(null);
  const acting = useRef(false);
  const current = useRef(view);
  const os = appearance.snapshot?.platform.os;
  const viMode = !!view?.viMode;
  const pinByNumber = viMode || os === 'macos';
  const activeSearch = search && view?.token === search.token && !view.feedbackOnly ? search : null;
  const searchOpen = activeSearch !== null;
  const query = activeSearch?.query.trim() ?? '';
  const found =
    activeSearch && !composing && matches?.request === activeSearch.request ? matches : null;
  const items = searchOpen ? (found?.items ?? noItems) : (view?.items ?? noItems);
  const loading = searchOpen ? !found : view?.loading;
  const { start, end, before, after } = searchOpen
    ? quickPasteSearchRange(items.length, firstVisible, viewportHeight)
    : { start: 0, end: items.length, before: 0, after: 0 };
  const renderedItems = items.slice(start, end);
  const menu =
    view &&
    itemMenu &&
    itemMenu.token === view.token &&
    itemMenu.search === found?.request &&
    items[itemMenu.slot] &&
    !loading &&
    !busy &&
    !view.result &&
    !view.feedbackOnly
      ? itemMenu
      : null;
  const menuItem = menu ? items[menu.slot] : undefined;

  function clearViPrefix() {
    viPrefixRef.current = null;
  }

  function focusedRowIndex(): number {
    const active = document.activeElement;
    if (isQuickPasteRowSelectButton(active, list.current)) return Number(active.dataset.quickSlot);
    // A focused row can unmount on a large wheel scroll.
    return searchOpen && list.current && list.current.scrollTop > 0
      ? Math.floor(list.current.scrollTop / rowStride)
      : -1;
  }

  function focusRow(index: number) {
    const node = list.current;
    if (!node || !items.length) {
      main.current?.focus();
      return;
    }
    const clamped = Math.max(0, Math.min(items.length - 1, index));
    const button = node.querySelector<HTMLButtonElement>(`button[data-quick-slot="${clamped}"]`);
    if (button) button.focus();
    else {
      pendingFocus.current = clamped;
      node.scrollTop = clamped * rowStride;
      setFirstVisible(Math.floor(node.scrollTop / rowStride));
    }
  }

  useLayoutEffect(() => {
    const index = pendingFocus.current;
    if (index !== null) {
      pendingFocus.current = null;
      list.current?.querySelector<HTMLButtonElement>(`button[data-quick-slot="${index}"]`)?.focus();
    }
  }, [firstVisible]);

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
      if (!found || found.request !== activeSearch?.request || !!found.error) return false;
    }
    return !!items[slotIndex];
  }

  useEffect(() => {
    document.body.classList.add('quick-paste-window');
    let disposed = false;
    let unlisten: (() => void) | undefined;
    const refresh = async () => {
      const request = ++refreshGeneration.current;
      try {
        const next = await readQuickPaste();
        if (disposed || request !== refreshGeneration.current) return;
        if (current.current?.token !== next?.token) {
          series.current = null;
          setContinuous(false);
          setQueuedCount(0);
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
        if (lastFit.current?.cssHeight !== window.innerHeight) lastFit.current = null;
        current.current = next;
        setView(next);
      } catch (failure) {
        if (!disposed && request === refreshGeneration.current)
          setRefreshError(safeError(failure).message);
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
    if (!activeSearch || composing || view?.result) return;
    const { token, request } = activeSearch;
    let disposed = false;
    const timer = window.setTimeout(
      () => {
        void searchQuickPaste(token, request, query).then(
          (page) => {
            if (!disposed) setMatches({ request, ...page });
          },
          (failure) => {
            if (!disposed)
              setMatches({
                request,
                items: noItems,
                hasMore: false,
                error: safeError(failure).message,
              });
          },
        );
      },
      // Give the first keystroke a chance to cancel a full browse render after Ctrl+F.
      activeSearch.immediate ? 0 : query ? 100 : 40,
    );
    return () => {
      disposed = true;
      window.clearTimeout(timer);
    };
  }, [activeSearch, query, composing, view?.result]);

  useLayoutEffect(() => {
    pendingFocus.current = null;
    setFirstVisible(0);
    // WebKit retains the old scroll offset while the empty list is display:none.
    // Reset it again once the first page has made the list visible.
    if (list.current) list.current.scrollTop = 0;
  }, [activeSearch?.request, found?.request, view?.token]);

  function loadNextPage() {
    if (
      !activeSearch ||
      !found?.hasMore ||
      (loadingPage.current?.request === found.request &&
        loadingPage.current.offset === found.items.length) ||
      view?.result ||
      busy
    )
      return;
    const { token, request } = activeSearch;
    // Retain the in-flight offset until the new page has rendered. Multiple scroll
    // events can arrive between IPC completion and the React commit.
    const offset = found.items.length;
    loadingPage.current = { request, offset };
    void searchQuickPaste(token, request, query, offset).then(
      (page) => {
        setMatches((previous) =>
          previous?.request === request
            ? { request, items: previous.items.concat(page.items), hasMore: page.hasMore }
            : previous,
        );
      },
      (failure) => {
        if (nextRequest.current !== request || current.current?.token !== token) return;
        loadingPage.current = null;
        // Keep the visible snapshot in place until the user chooses to refresh.
        const pageError = safeError(failure);
        setMatches((previous) =>
          previous?.request === request ? { ...previous, pageError } : previous,
        );
      },
    );
  }

  function scrollResults(node: HTMLOListElement) {
    if (!searchOpen) return;
    setFirstVisible(Math.floor(Math.max(0, node.scrollTop) / rowStride));
    if (
      node.scrollTop + node.clientHeight >= node.scrollHeight - 5 * rowStride &&
      !found?.pageError
    )
      loadNextPage();
  }

  // Ask native code for a window height that fits the visible content. It never persists a size.
  const fitWindow = useEffectEvent((force: boolean) => {
    // Search owns the existing viewport. Never fit the window to the result count.
    if (!main.current || !view || document.hidden || searchOpen) return;
    // Keep the current height while the results are temporarily empty.
    if (loading && !items.length) return;
    const { token } = view;
    const cssHeight = quickPasteWindowHeight(main.current, list.current);
    const { devicePixelRatio } = window;
    const previous = lastFit.current;
    if (
      !force &&
      previous?.token === token &&
      previous.cssHeight === cssHeight &&
      previous.devicePixelRatio === devicePixelRatio
    )
      return;
    const request = { token, cssHeight, devicePixelRatio };
    lastFit.current = request;
    void fitQuickPaste(request).catch(() => {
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
    // A scale change can leave the panel's CSS dimensions unchanged.
    const onResize = () => {
      setViewportHeight(window.innerHeight);
      if (lastFit.current?.devicePixelRatio !== window.devicePixelRatio) fitWindow(false);
    };
    window.addEventListener('focus', onFocus);
    window.addEventListener('resize', onResize);
    document.addEventListener('visibilitychange', onVisibilityChange);
    return () => {
      observer.disconnect();
      window.removeEventListener('focus', onFocus);
      window.removeEventListener('resize', onResize);
      document.removeEventListener('visibilitychange', onVisibilityChange);
    };
  }, []);

  useEffect(() => {
    const clearKeys = () => {
      series.current = null;
      setQueuedCount(0);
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
      list.current
        ?.querySelector<HTMLButtonElement>(QUICK_PANEL_ROW_SELECTOR)
        ?.focus({ preventScroll: true });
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

  function toggleContinuous(session: QuickPasteSnapshot, enabled: boolean) {
    void act(session, async () => {
      await setQuickPasteContinuous(session.token, enabled);
      if (current.current?.token === session.token) setContinuous(enabled);
    });
  }

  function openSearch(token: string) {
    if (continuous) {
      void setQuickPasteContinuous(token, false).catch((failure) =>
        setError(safeError(failure).message),
      );
    }
    setContinuous(false);
    clearViPrefix();
    composingRef.current = false;
    updateSearch(token, '');
  }

  function updateSearch(token: string, nextQuery: string, immediate = false) {
    const request = ++nextRequest.current;
    setError('');
    setItemMenu(null);
    setMatches(null);
    setSearch({ token, query: nextQuery, request, immediate });
  }

  function enqueueSlot(session: QuickPasteSnapshot, index: number) {
    const pending = series.current;
    if (pending?.token === session.token) {
      if (pending.slots.length < 64) pending.slots.push(index);
      setQueuedCount(pending.slots.length);
      return;
    }
    if (!canActivateSlot(session, index)) return;
    const queue = { token: session.token, slots: [index] };
    series.current = queue;
    void act(session, async () => {
      try {
        while (series.current === queue && queue.slots.length) {
          const slot = queue.slots.shift()!;
          const item = session.items[slot];
          if (!item) break;
          setQueuedCount(queue.slots.length);
          const delivered = await selectQuickPaste(queue.token, slot, undefined, true, true);
          const copyOnly = session.copyOnly || item.kind !== 'text';
          if (delivered.warning || !delivered.copied || (!delivered.pasteRequested && !copyOnly))
            break;
        }
      } finally {
        if (series.current === queue) {
          series.current = null;
          setQueuedCount(0);
        }
      }
    });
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

  // Menu cleanup runs while the row is disabled. Wait for React to commit the
  // refreshed buttons before restoring keyboard focus, including search results.
  const [restoreFocus, setRestoreFocus] = useState<{ token: string; slot: number } | null>(null);
  useLayoutEffect(() => {
    if (!restoreFocus || busy || loading) return;
    setRestoreFocus(null);
    if (restoreFocus.token !== view?.token || !document.hasFocus() || menu) return;
    const active = document.activeElement;
    if (
      active === searchField.current ||
      (active &&
        active !== main.current &&
        active !== document.body &&
        !list.current?.contains(active))
    )
      return;
    if (items.length) focusRow(restoreFocus.slot);
    else (searchOpen ? searchField.current : main.current)?.focus({ preventScroll: true });
  }, [restoreFocus, busy, loading, view?.token, menu, items.length, searchOpen]);

  async function runMutation(
    session: QuickPasteSnapshot,
    action: () => Promise<QuickPasteSnapshot | null>,
    options?: { restoreRow?: number },
  ) {
    if (acting.current) return;
    acting.current = true;
    setItemMenu(null);
    setBusy(true);
    setError('');
    const activeQuery =
      activeSearch && activeSearch.token === session.token ? activeSearch.query : null;
    try {
      const next = await action();
      if (current.current?.token !== session.token) return;
      ++refreshGeneration.current;
      if (!next) {
        if (current.current?.token === session.token) {
          current.current = null;
          setView(null);
          setSearch(null);
          setMatches(null);
          setItemMenu(null);
        }
        return;
      }
      if (next.token === session.token) {
        current.current = next;
        setView(next);
        if (activeQuery !== null) {
          updateSearch(session.token, activeQuery, true);
        }
        if (options?.restoreRow !== undefined) {
          setRestoreFocus({ token: session.token, slot: options.restoreRow });
        }
      }
    } catch (failure) {
      if (current.current?.token === session.token) setError(safeError(failure).message);
    } finally {
      acting.current = false;
      setBusy(false);
    }
  }

  // Keyboard actions must see the same slot map as the newly rendered results.
  useLayoutEffect(() => {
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
      if (menu) {
        if (event.key === 'Escape') {
          clearViPrefix();
          event.preventDefault();
          setItemMenu(null);
        }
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
          if (continuous) {
            series.current = null;
            setContinuous(false);
            setQueuedCount(0);
            void cancelQuickPaste(session.token).catch((failure) =>
              setError(safeError(failure).message),
            );
          } else if (session.result) {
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
        if (continuous && !searchOpen && !isRepeat && items[slot]) {
          enqueueSlot(session, slot);
        } else if (!isRepeat && canActivateSlot(session, slot)) {
          void act(session, () => selectQuickPaste(session.token, slot, found?.request));
        }
        return;
      }
      if (typingInSearch) {
        if (mask === 0 && event.key === 'ArrowDown' && items.length) {
          event.preventDefault();
          focusRow(0);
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
        isQuickPasteRowSelectButton(event.target, list.current)
      ) {
        const focusedSlot = focusedRowIndex();
        if (focusedSlot !== -1 && items[focusedSlot]?.kind === 'image') {
          clearViPrefix();
          event.preventDefault();
          if (!isRepeat && canActivateSlot(session, focusedSlot)) {
            void act(session, () => pinQuickPasteImage(session.token, focusedSlot, found?.request));
          }
          return;
        }
      }
      const inListContext = isQuickPasteListContext(
        event.target,
        main.current,
        list.current,
        document.body,
      );
      if (
        mask === 0 &&
        (event.key === 'ArrowDown' || event.key === 'ArrowUp') &&
        (searchOpen ? inListContext : isQuickPasteRowSelectButton(event.target, list.current)) &&
        !loading &&
        !session.result &&
        !busy &&
        !found?.error &&
        items.length > 0
      ) {
        clearViPrefix();
        event.preventDefault();
        const currentIdx = focusedRowIndex();
        if (event.key === 'ArrowDown') {
          focusRow(currentIdx + 1);
        } else if (currentIdx <= 0 && searchOpen) {
          searchField.current?.focus();
        } else {
          focusRow(currentIdx - 1);
        }
        return;
      }
      if (viMode && inListContext && mask === 0 && event.key === 'Enter') {
        clearViPrefix();
        event.preventDefault();
        const focusedSlot = Math.max(0, focusedRowIndex());
        if (continuous && !searchOpen && !isRepeat && items[focusedSlot]) {
          enqueueSlot(session, focusedSlot);
        } else if (!isRepeat && canActivateSlot(session, focusedSlot)) {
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
                if (decoded.action === 'paste' && continuous && !searchOpen) {
                  enqueueSlot(session, targetSlot);
                } else if (decoded.action === 'paste') {
                  void act(session, () =>
                    selectQuickPaste(session.token, targetSlot, found?.request, true),
                  );
                } else if (decoded.action === 'yank') {
                  void act(session, () =>
                    selectQuickPaste(session.token, targetSlot, found?.request, false),
                  );
                } else if (items[targetSlot]?.kind !== 'image') {
                  void act(session, () =>
                    openQuickPasteItem(
                      { token: session.token, slot: targetSlot, search: found?.request },
                      { kind: 'edit' },
                    ),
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
    continuous,
    items,
    found?.request,
    found?.error,
    loading,
    searchOpen,
    activeSearch?.request,
    busy,
    query,
    viMode,
    menu,
  ]);

  function openInMain(intent: QuickPasteIntent) {
    if (!view || !menu || !canActivateSlot(view, menu.slot)) return;
    void act(view, () => editQuickPaste(menu.token, menu.slot, menu.search, intent));
  }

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
  const resizable = !feedbackOnly && (os === 'windows' || os === 'linux');
  const menuActions = clipMenuActionsVisibility(rowDisplay, {
    fromRow: true,
    hasOtherItems: true,
  });

  return (
    <main
      ref={main}
      tabIndex={-1}
      className="quick-paste-panel quick-panel"
      data-search={searchOpen || undefined}
      data-vi-mode={viMode ? 'true' : undefined}
      data-resize-os={resizable ? os : undefined}
      aria-label={t('quick_paste')}
      onMouseDown={(event) => {
        if (
          event.detail > 1 ||
          !canStartQuickPanelDrag(event.target, {
            button: event.button,
            menuOpen: !!menu,
            busy: busy || !!result || feedbackOnly,
          })
        ) {
          return;
        }
        event.preventDefault();
        void startQuickPasteDrag().catch(() => {});
      }}
    >
      {resizable && <WindowResizeHandles os={os} horizontalOnly onError={setError} />}
      <header className="quick-panel-header" title={feedbackOnly ? undefined : t('drag_window')}>
        <div className="quick-panel-brand">
          <span className="quick-panel-logo" aria-hidden="true">
            <BrandMark />
          </span>
          <div className="quick-panel-title-wrap">
            <strong className="quick-panel-title">{t('quick_paste')}</strong>
            {view && !feedbackOnly && view.copyOnly && (
              <span className="quick-panel-pill quick-panel-pill--accent">
                {t('quick_paste_copy_only')}
              </span>
            )}
            {view && !feedbackOnly && !view.copyOnly && continuous && (
              <span
                className="quick-panel-pill quick-panel-pill--accent"
                data-testid="quick-continuous-count"
              >
                {t('quick_paste_queued_0', { 0: queuedCount })}
              </span>
            )}
            {view && !feedbackOnly && !loading && items.length > 0 && (
              <span className="quick-panel-pill">{items.length}</span>
            )}
          </div>
        </div>
        {view && !feedbackOnly && (
          <div className="quick-panel-header-actions">
            {!searchOpen && (
              <button
                className="quick-panel-tool"
                type="button"
                data-testid="quick-continuous"
                aria-pressed={continuous}
                title={t(view.copyOnly ? 'quick_paste_copy_target' : 'quick_paste_continuous_hint')}
                disabled={busy || !!result}
                style={
                  continuous
                    ? {
                        background: 'var(--accent-soft)',
                        color: 'var(--accent)',
                        borderColor: 'var(--accent-border)',
                      }
                    : undefined
                }
                onClick={() => toggleContinuous(view, !continuous)}
              >
                <Icon name="list" size={14} />
                <span>{t('quick_paste_continuous')}</span>
              </button>
            )}
            <button
              ref={searchToggle}
              className="quick-panel-tool"
              type="button"
              aria-label={t('search_history')}
              aria-controls="quick-paste-search"
              aria-expanded={searchOpen}
              aria-keyshortcuts={os === 'macos' ? 'Control+F Meta+F' : 'Control+F'}
              title={`${t('search_history')} (${os === 'macos' ? '⌘F' : 'Ctrl+F'})`}
              disabled={busy || !!result}
              onClick={() => (searchOpen ? closeSearch() : openSearch(view.token))}
            >
              <Icon name="search" size={14} />
            </button>
            <button
              className="quick-panel-tool"
              type="button"
              aria-label={t('show_window_shortcut')}
              title={t('quick_paste_open_main_0', { 0: view.mainShortcut })}
              disabled={busy || !!result}
              onClick={() => void act(view, () => expandQuickPaste(view.token))}
            >
              <Icon name="external" size={14} />
              <span className="quick-panel-tool-label">{t('show_window_shortcut')}</span>
            </button>
          </div>
        )}
      </header>
      {view && !feedbackOnly && (
        <div id="quick-paste-search" className="quick-panel-search" hidden={!searchOpen}>
          <div className="quick-panel-search-box">
            <Icon name="search" size={14} />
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
            {activeSearch && activeSearch.query.length > 0 && (
              <button
                type="button"
                className="quick-panel-search-clear"
                aria-label={t('close')}
                disabled={busy || !!result}
                onClick={() => {
                  updateSearch(view.token, '');
                  searchField.current?.focus();
                }}
              >
                <Icon name="close" size={12} />
              </button>
            )}
            <span className="quick-panel-esc-chip" aria-hidden="true">
              Esc
            </span>
          </div>
        </div>
      )}
      {view && !feedbackOnly && (
        <ol
          ref={list}
          className="quick-panel-list"
          style={searchOpen ? { rowGap: searchRowGap } : undefined}
          aria-busy={loading || busy}
          onScroll={(event) => scrollResults(event.currentTarget)}
        >
          {before > 0 && <li role="presentation" style={{ height: before }} />}
          {renderedItems.map((item, offset) => {
            const index = start + offset;
            const summary = quickPasteItemSummary(item, t);
            const hit = item.searchMatch;
            const hitLabel =
              hit?.field === 'note'
                ? t('note')
                : hit?.field === 'host'
                  ? t('detail_source_host')
                  : '';
            const match = hit && (
              <>
                {hitLabel && `${hitLabel} · `}
                <Highlighted text={hit.preview} ranges={hit.ranges} />
              </>
            );
            const replaceSummary = item.kind === 'text' && hit?.field === 'content';
            const filePath = item.kind === 'files' && item.text.trim() ? item.text : '';
            const fileCount = filePath ? (item.fileCount ?? 0) : 0;
            const showFilePath =
              Boolean(filePath) && hit?.field !== 'content' && filePath !== summary;
            const shortLabel = summary.slice(0, 32) || kindLabel(item.kind);
            const sourceApp = item.manual ? t('manually_created') : item.sourceApp?.trim();
            const sourceHost = hit?.field === 'host' ? undefined : item.sourceHost?.trim();
            const time = formatQuickPasteTimestamp(item.capturedAt);
            const hostTooltip = sourceHost && t('detail_source_host') + ' · ' + sourceHost;
            const isMenuOpen = menu?.slot === index;
            const copyOnly = continuous && !view.copyOnly && item.kind !== 'text';
            const rowAriaLabel = [
              `${index + 1}.`,
              kindLabel(item.kind),
              copyOnly && t('quick_paste_copy_only'),
              !replaceSummary && (filePath || summary),
              fileCount > 1 && t('0_file_references', { 0: fileCount }),
              hitLabel,
              !(filePath && hit?.field === 'content') && hit?.preview,
              item.pinned ? t('pinned') : '',
              sourceApp,
              sourceHost,
            ]
              .filter(Boolean)
              .join(' · ');
            return (
              <li
                key={index}
                className="quick-panel-item"
                style={searchOpen ? { height: searchRowHeight } : undefined}
              >
                <article
                  className={`quick-panel-card${item.pinned ? ' is-pinned' : ''}${isMenuOpen ? ' is-menu-open' : ''}`}
                  data-kind={item.kind}
                  onContextMenu={(event) => {
                    event.preventDefault();
                    if (!canActivateSlot(view, index)) return;
                    const anchor =
                      event.currentTarget.querySelector<HTMLButtonElement>(
                        QUICK_PANEL_ROW_SELECTOR,
                      );
                    if (!anchor) return;
                    setItemMenu({
                      anchor,
                      token: view.token,
                      slot: index,
                      search: found?.request,
                      point: { x: event.clientX, y: event.clientY },
                    });
                  }}
                >
                  <button
                    type="button"
                    className="quick-panel-card-select"
                    data-quick-slot={index}
                    title={filePath || undefined}
                    aria-label={rowAriaLabel}
                    aria-keyshortcuts={
                      item.kind === 'image'
                        ? pinByNumber && index < 9 && !searchOpen
                          ? `Shift+${index + 1} Shift+Enter`
                          : 'Shift+Enter'
                        : undefined
                    }
                    aria-haspopup="menu"
                    aria-expanded={isMenuOpen}
                    disabled={busy || !!result}
                    onClick={() => {
                      if (canActivateSlot(view, index)) {
                        if (continuous && !searchOpen) enqueueSlot(view, index);
                        else
                          void act(view, () => selectQuickPaste(view.token, index, found?.request));
                      }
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
                        search: found?.request,
                      });
                    }}
                  />
                  <div className="quick-panel-leading" aria-hidden="true">
                    <div className="quick-panel-card-type">
                      <kbd className="quick-panel-kbd">{index + 1}</kbd>
                      <span
                        className="quick-panel-type-badge"
                        data-kind={item.kind}
                        title={kindLabel(item.kind)}
                      >
                        <Icon name={kindIcon(item.kind)} size={14} />
                      </span>
                    </div>
                    {item.thumbnail && (
                      <img className="quick-panel-thumb" src={item.thumbnail} alt="" />
                    )}
                  </div>
                  <div className="quick-panel-card-main" aria-hidden="true">
                    {item.kind === 'text' ? (
                      <div className="quick-panel-text">{replaceSummary ? match : summary}</div>
                    ) : fileCount > 1 || copyOnly ? (
                      <div className="quick-panel-media-heading">
                        <span className="quick-panel-media-title">{summary}</span>
                        {fileCount > 1 && (
                          <span className="quick-panel-pill quick-panel-file-count">
                            +{fileCount - 1}
                          </span>
                        )}
                        {copyOnly && (
                          <span className="quick-panel-pill quick-panel-file-count">
                            {t('quick_paste_copy_only')}
                          </span>
                        )}
                      </div>
                    ) : (
                      <span className="quick-panel-media-title">{summary}</span>
                    )}
                    {showFilePath && <span className="quick-panel-media-sub">{filePath}</span>}
                    {!replaceSummary && match && (
                      <span className="quick-panel-media-sub">{match}</span>
                    )}
                  </div>
                  <div className="quick-panel-card-meta">
                    {item.pinned && (
                      <span className="quick-panel-pin-indicator">
                        <Icon name="pin" size={12} />
                      </span>
                    )}
                    {item.originalPosition !== null && (
                      <span
                        className="quick-panel-origin"
                        title={t('original_item_number', { 0: item.originalPosition })}
                      >
                        #{item.originalPosition}
                      </span>
                    )}
                    {time.label && (
                      <span className="quick-panel-time" title={time.full}>
                        {time.label}
                      </span>
                    )}
                    {sourceApp && (
                      <span className="quick-panel-source-app" title={sourceApp}>
                        {sourceApp}
                      </span>
                    )}
                    {sourceHost && (
                      <div className="quick-panel-meta-sub" title={hostTooltip}>
                        <span className="quick-panel-host-icon" aria-hidden="true">
                          <Icon name="monitor" size={11} />
                        </span>
                        <span className="sr-only">{hostTooltip}</span>
                        <span className="quick-panel-host-name" aria-hidden="true">
                          {sourceHost}
                        </span>
                      </div>
                    )}
                  </div>
                  <ClipRowActions
                    pinned={item.pinned}
                    expanded={isMenuOpen}
                    label={t('more_actions_0', { 0: shortLabel })}
                    disabled={busy || !!result}
                    showCopy={rowDisplay.inlineCopy}
                    showPin={rowDisplay.inlinePin}
                    showDelete={rowDisplay.inlineDelete}
                    showMore={rowDisplay.inlineMore}
                    onCopy={() => {
                      if (canActivateSlot(view, index)) {
                        void act(view, () =>
                          selectQuickPaste(view.token, index, found?.request, false),
                        );
                      }
                    }}
                    onPin={() => {
                      if (canActivateSlot(view, index)) {
                        void runMutation(
                          view,
                          () =>
                            changeQuickPastePin(view.token, index, !item.pinned, found?.request),
                          { restoreRow: index },
                        );
                      }
                    }}
                    onDelete={() => {
                      if (canActivateSlot(view, index)) {
                        void runMutation(
                          view,
                          () => trashQuickPasteItem(view.token, index, found?.request),
                          { restoreRow: index },
                        );
                      }
                    }}
                    onMore={(anchor) => {
                      if (!canActivateSlot(view, index)) return;
                      setItemMenu((existing) =>
                        existing?.token === view.token &&
                        existing.slot === index &&
                        existing.search === found?.request &&
                        existing.anchor === anchor
                          ? null
                          : {
                              anchor,
                              token: view.token,
                              slot: index,
                              search: found?.request,
                            },
                      );
                    }}
                  />
                </article>
              </li>
            );
          })}
          {after > 0 && <li role="presentation" style={{ height: after }} />}
        </ol>
      )}
      {view && menu && menuItem && (
        <QuickPasteItemMenu
          key={`${menu.token}:${menu.search}:${menu.slot}`}
          menu={menu}
          item={menuItem}
          copyOnly={view.copyOnly}
          mac={os === 'macos'}
          onClose={() => setItemMenu(null)}
          onSelect={(paste) => {
            if (canActivateSlot(view, menu.slot))
              void act(view, () => selectQuickPaste(menu.token, menu.slot, menu.search, paste));
          }}
          visibility={menuActions}
          onAi={view.aiEnabled && menuItem.kind !== 'files' ? () => openInMain('ai') : undefined}
          onMore={() => openInMain('actions')}
          onPinImage={() => {
            if (!canActivateSlot(view, menu.slot)) return;
            void act(view, () => pinQuickPasteImage(menu.token, menu.slot, menu.search, true)).then(
              () => setRestoreFocus({ token: menu.token, slot: menu.slot }),
            );
          }}
          onAction={(action) => {
            if (!canActivateSlot(view, menu.slot)) return;
            if (action.kind === 'pin' || action.kind === 'delete') {
              void runMutation(
                view,
                () =>
                  action.kind === 'pin'
                    ? changeQuickPastePin(menu.token, menu.slot, !menuItem.pinned, menu.search)
                    : trashQuickPasteItem(menu.token, menu.slot, menu.search),
                { restoreRow: menu.slot },
              );
              return;
            }
            void act(view, () =>
              openQuickPasteItem(
                { token: menu.token, slot: menu.slot, search: menu.search },
                action,
              ),
            );
          }}
        />
      )}
      <div
        role="status"
        className={`quick-panel-status${failure ? ' quick-panel-status--error' : ''}`}
      >
        {result &&
          t(
            warning?.code === 'paste_unconfirmed'
              ? 'copied'
              : result.pasteRequested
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
        {found?.pageError && activeSearch && (
          <button
            type="button"
            onClick={() => {
              if (found.pageError?.code === 'conflict') {
                searchField.current?.focus({ preventScroll: true });
                updateSearch(activeSearch.token, activeSearch.query);
              } else loadNextPage();
            }}
          >
            {t(found.pageError.message)} · {t('retry_loading_history')}
          </button>
        )}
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
        <div className="quick-panel-feedback-actions">
          <button
            className="secondary-button"
            type="button"
            onClick={() => void act(view, () => cancelQuickPaste(view.token))}
          >
            {t('dismiss_notification')}
          </button>
        </div>
      )}
      {view && !feedbackOnly && (
        <footer className="quick-panel-footer">
          {view.copyOnly && !searchOpen ? (
            <span>{t(continuous ? 'quick_paste_copy_series' : 'quick_paste_copy_target')}</span>
          ) : continuous && !view.copyOnly ? (
            <span>{t('quick_paste_continuous_footer')}</span>
          ) : (
            <>
              <span>
                {t('quick_paste_open_main_0', {
                  0:
                    searchOpen || quickPasteFinalKeyCollidesWithVi(view.finalKey, viMode)
                      ? view.mainShortcut
                      : finalKey,
                })}
              </span>
              {searchOpen && items.length > 0 && <span>{t('quick_paste_ctrl_paste')}</span>}
              {renderedItems.some((item) => item.kind === 'image') && (
                <span>{t(pinByNumber ? 'quick_paste_number_pin' : 'quick_paste_shift_pin')}</span>
              )}
              <span>
                {t(searchOpen && viMode ? 'quick_paste_vi_esc' : 'quick_paste_esc_close')}
              </span>
            </>
          )}
        </footer>
      )}
    </main>
  );
}
