import { useEffect, useRef, useState } from 'react';
import type { QuickPasteItem, QuickPasteSnapshot } from '../generated/contracts';
import { t } from '../i18n';
import { safeError } from '../platform/client';
import {
  cancelQuickPaste,
  expandQuickPaste,
  onQuickPasteChanged,
  pinQuickPasteImage,
  readQuickPaste,
  resolveQuickPasteDigitAction,
  searchQuickPaste,
  selectQuickPaste,
} from '../platform/quickPaste';
import { useAppearance } from '../platform/useAppearance';
import { globalShortcutKeyCode } from '../platform/globalShortcut';
import { WindowResizeGrip } from './WindowResizeGrip';
import { WindowResizeHandles } from './WindowResizeHandles';
import { Icon } from './Icon';

const noItems: QuickPasteItem[] = [];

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
  const searchField = useRef<HTMLInputElement>(null);
  const searchToggle = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLOListElement>(null);
  const acting = useRef(false);
  const current = useRef(view);
  current.current = view;
  const os = appearance.snapshot?.platform.os;
  const activeSearch = search && view?.token === search.token && !view.feedbackOnly ? search : null;
  const searchOpen = activeSearch !== null;
  const query = activeSearch?.query.trim();
  const found = query && !composing && matches?.request === activeSearch?.request ? matches : null;
  const items = query ? (found?.items ?? noItems) : (view?.items ?? noItems);
  const searchPending = !!query && !found;
  const loading = query ? searchPending : view?.loading;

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
          setError('');
          setSearch(null);
          setMatches(null);
          setComposing(false);
        }
        setRefreshError('');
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

  function closeSearch() {
    setSearch(null);
    setMatches(null);
    setComposing(false);
    searchToggle.current?.focus();
  }

  function openSearch(token: string) {
    if (searchField.current) {
      searchField.current.focus();
      searchField.current.select();
    } else {
      setSearch({ token, query: '', request: ++nextRequest.current });
    }
  }

  async function act(session: QuickPasteSnapshot, action: () => Promise<unknown>) {
    if (acting.current) return;
    acting.current = true;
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
      if (
        !session ||
        session.feedbackOnly ||
        !os ||
        !document.hasFocus() ||
        event.defaultPrevented ||
        event.isComposing ||
        event.keyCode === 229
      )
        return;
      const mask = modifiers(event);
      const keyCode = globalShortcutKeyCode(event, os);
      // A globally registered chord is handled by Rust. Some WebViews also deliver it locally.
      if (
        (keyCode === session.mainCode && mask === session.mainModifiers) ||
        (keyCode === session.quickCode && mask === session.quickModifiers)
      ) {
        event.preventDefault();
        return;
      }
      if (event.key.toLowerCase() === 'f' && (mask === 1 || (os === 'macos' && mask === 8))) {
        event.preventDefault();
        if (!event.repeat && !session.result && !busy) openSearch(session.token);
        return;
      }
      if (event.key === 'Escape') {
        event.preventDefault();
        if (!event.repeat) {
          if (searchOpen) closeSearch();
          else void act(session, () => cancelQuickPaste(session.token));
        }
        return;
      }
      if (event.target === searchField.current) {
        if (mask === 0 && event.key === 'ArrowDown' && items.length) {
          event.preventDefault();
          list.current?.querySelector('button')?.focus();
        }
        if (mask === 0 && event.key === 'Enter') {
          event.preventDefault();
          if (!event.repeat && !loading && !session.result && items.length) {
            void act(session, () => selectQuickPaste(session.token, 0, found?.request));
          }
        }
        return;
      }
      const digitAction = resolveQuickPasteDigitAction(event.code, mask, session.quickModifiers);
      if (digitAction) {
        event.preventDefault();
        if (event.repeat || loading || session.result) return;
        const item = items[digitAction.slot];
        if (!item) return;
        if (digitAction.action === 'pin') {
          if (item.kind !== 'image') {
            setError('quick_paste_pin_image_only');
            return;
          }
          void act(session, () =>
            pinQuickPasteImage(session.token, digitAction.slot, found?.request),
          );
        } else {
          void act(session, () =>
            selectQuickPaste(session.token, digitAction.slot, found?.request),
          );
        }
        return;
      }
      if (mask !== 0 && mask !== session.quickModifiers) return;
      if (!searchOpen && keyCode === session.finalKey) {
        event.preventDefault();
        if (!event.repeat) void act(session, () => expandQuickPaste(session.token));
      }
    };
    window.addEventListener('keydown', handle);
    return () => window.removeEventListener('keydown', handle);
  }, [os, items, found?.request, loading, searchOpen, busy]);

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
    <main className="quick-paste-panel" aria-label={t('quick_paste')}>
      {!feedbackOnly && os && os !== 'macos' && <WindowResizeGrip os={os} onError={setError} />}
      {!feedbackOnly && os === 'windows' && <WindowResizeHandles os={os} onError={setError} />}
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
      {activeSearch && (
        <label className="search-box quick-paste-search">
          <Icon name="search" size={16} />
          <input
            ref={searchField}
            type="search"
            aria-label={t('search_history')}
            placeholder={t('search_history_2')}
            value={activeSearch.query}
            readOnly={busy || !!result}
            onChange={(event) => {
              setError('');
              setSearch({
                ...activeSearch,
                query: event.target.value,
                request: ++nextRequest.current,
              });
            }}
            onCompositionStart={() => setComposing(true)}
            onCompositionEnd={() => setComposing(false)}
          />
        </label>
      )}
      {view && !feedbackOnly && (
        <ol ref={list} className="quick-paste-items" aria-busy={loading || busy}>
          {items.map((item, index) => (
            <li key={index}>
              <button
                type="button"
                disabled={busy || !!result}
                onClick={() =>
                  void act(view, () => selectQuickPaste(view.token, index, found?.request))
                }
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
      <div role="status" className="quick-paste-status">
        {result &&
          t(
            result.pasteRequested
              ? 'copied_and_requested_paste_to_original_app'
              : 'quick_paste_copied_manually',
          )}
        {warning && <div>{t(safeError(warning).message)}</div>}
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
            {t('quick_paste_open_main_0', { 0: searchOpen ? view.mainShortcut : finalKey })}
          </span>
          {items.some((item) => item.kind === 'image') && <span>{t('quick_paste_shift_pin')}</span>}
          <span>{t('quick_paste_esc_close')}</span>
        </footer>
      )}
    </main>
  );
}
