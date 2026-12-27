import { useEffect, useMemo, useRef, useState, type DragEvent, type MouseEvent } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { t } from '../i18n';
import type { Clip } from '../demo/clips';
import { safeError } from './client';

type Panel = 'item' | 'search' | 'queue' | 'privacy' | 'welcome' | 'backup';
interface Filters {
  fuzzy: boolean;
  used: 'all' | 'used' | 'pasted';
  source: string;
  follow: boolean;
  tag: string;
  today: boolean;
  kind: 'all' | 'text' | 'image' | 'files' | 'links';
}
const defaults: Filters = {
  fuzzy: false,
  used: 'all',
  source: '',
  follow: false,
  tag: '',
  today: false,
  kind: 'all',
};
const initial = {
  ignored: '',
  allowed: '',
  blockSecrets: true,
  secretTtl: 0,
  keepDays: 0,
  keepCount: 0,
  lightweight: false,
  noFocus: false,
  winV: false,
  sendLive: false,
  receiveLive: false,
};
interface View {
  id: string;
  name: string;
  query: string;
  regex: boolean;
  filters: Filters;
}
interface State {
  sequence: { done: number; automatic: boolean; paused: boolean } | null;
  desk: { queue: { id: string; label: string }[]; bindings: Record<string, string> };
  prefs: typeof initial;
  peers: string[];
  source?: string;
  secret: boolean;
  fresh: boolean;
  conflict: boolean;
  count: number | null;
}
interface DragData {
  text: string;
  html?: string;
  rtf?: string;
}
export type SearchOptions = Omit<Filters, 'follow' | 'today'> & { since: number | null };
function read(key: string): View[] {
  try {
    const data: unknown = JSON.parse(localStorage.getItem(key) ?? '[]');
    return Array.isArray(data)
      ? data.filter(
          (v) =>
            typeof v?.query === 'string' &&
            typeof v.name === 'string' &&
            typeof v.filters?.source === 'string' &&
            typeof v.filters?.tag === 'string',
        )
      : [];
  } catch {
    return [];
  }
}
function version(clip?: Clip) {
  return clip && { id: clip.id, expectedRevision: clip.revision };
}
function command<T = State>(action: string, args: Record<string, unknown> = {}) {
  return invoke<T>('history_tools', { request: { action, ...args } });
}
export function useHistoryTools(
  enabled: boolean,
  windows: boolean,
  mac: boolean,
  query: string,
  regex: boolean,
  apply: (query: string, regex: boolean) => void,
  settings: () => Promise<unknown>,
  notify: (message: string) => void,
) {
  const [state, setState] = useState<State>();
  const [prefs, setPrefs] = useState(initial);
  const [panel, setPanel] = useState<Panel>();
  const [item, setItem] = useState<Clip>();
  const [title, setTitle] = useState('');
  const [tags, setTags] = useState('');
  const [binding, setBinding] = useState('');
  const [message, setMessage] = useState('');
  const [inspection, setInspection] = useState('');
  const [busy, setBusy] = useState(false);
  const [filters, setFilters] = useState(defaults);
  const [recent, setRecent] = useState(() => read('history.recent'));
  const [views, setViews] = useState(() => read('history.views'));
  const dragging = useRef<{ id: string; rev?: string; data?: DragData } | null>(null);
  const generation = useRef(0);
  const locking = useRef(false);
  const started = useRef(false);
  const running = useRef(false);
  const dirty = useRef(false);
  const [refreshId, setRefreshId] = useState(0);
  function applyState(next: State, manageQueue = false) {
    setState(next);
    if (next.sequence || manageQueue) {
      setPanel('queue');
    } else if (running.current) {
      setPanel(undefined);
      setMessage('');
    }
    running.current = !!next.sequence;
  }
  const [today, setToday] = useState(() => new Date().setHours(0, 0, 0, 0));
  const source = state?.source;
  const options = useMemo<SearchOptions | undefined>(() => {
    if (JSON.stringify(filters) === JSON.stringify(defaults)) return;
    const { today: current, follow, ...rest } = filters;
    return {
      ...rest,
      fuzzy: rest.fuzzy && !regex,
      source: follow ? source || '\u0001unknown' : rest.source.trim(),
      tag: rest.tag.trim(),
      since: current ? today : null,
    };
  }, [filters, regex, source, today]);
  useEffect(() => {
    if (!enabled) return;
    let disposed = false;
    function refresh() {
      if (document.hidden) return;
      if (locking.current) {
        dirty.current = true;
        return;
      }
      const n = ++generation.current;
      void command(panel === 'item' ? 'discover' : 'status')
        .then((s) => {
          if (disposed || n !== generation.current) return;
          applyState(s);
          if (!started.current) {
            started.current = true;
            setPrefs(s.prefs);
            if (s.fresh) {
              setPanel((current) => current ?? 'welcome');
              void command('welcomed').catch(() => {});
            }
            if (s.conflict) setMessage(t('ht_binding_failed'));
          }
        })
        .catch(() => {});
      setToday(new Date().setHours(0, 0, 0, 0));
    }
    refresh();
    document.addEventListener('visibilitychange', refresh);
    window.addEventListener('focus', refresh);
    const off = listen('workflow-changed', refresh);
    const timer = window.setInterval(
      refresh,
      panel === 'item' || panel === 'privacy' ? 3000 : 60000,
    );
    return () => {
      disposed = true;
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', refresh);
      window.removeEventListener('focus', refresh);
      void off.then((f) => f());
    };
  }, [enabled, panel, refreshId]);
  useEffect(() => {
    if (
      !enabled ||
      !query.trim() ||
      query.length > 256 ||
      /-----BEGIN|eyJ[\w-]+\.|(?:sk-|gh[pousr]_|github_pat_|xox[baprs]-|glpat-|sk_live_|AKIA|ASIA|AIza)\S{12}/.test(
        query,
      )
    )
      return;
    const timer = setTimeout(() => {
      const v = { id: crypto.randomUUID(), name: query, query, regex, filters };
      setRecent((old) =>
        [
          v,
          ...old.filter(
            (o) =>
              o.query !== query ||
              JSON.stringify(o.filters) !== JSON.stringify(filters) ||
              o.regex !== regex,
          ),
        ].slice(0, 12),
      );
    }, 900);
    return () => clearTimeout(timer);
  }, [enabled, query, regex, filters]);
  useEffect(() => {
    if (enabled)
      try {
        localStorage.setItem('history.recent', JSON.stringify(recent));
        localStorage.setItem('history.views', JSON.stringify(views));
      } catch {
        /* Storage may be unavailable. */
      }
  }, [enabled, recent, views]);
  function close() {
    if (running.current) {
      void run('queueStop');
      return;
    }
    if (!locking.current) {
      setPanel(undefined);
      setInspection('');
      setItem(undefined);
    }
  }
  function open(p: Panel, c?: Clip) {
    if (locking.current || running.current) return;
    setMessage(state?.conflict ? t('ht_binding_failed') : '');
    setPanel(p);
    setInspection('');
    // Start only on explicit navigation. Refreshes, adding clips and returning
    // to the editor must never replace the clipboard or re-arm a stopped queue.
    if (p === 'queue' && panel !== 'queue') void run('queueStart');
    if (p === 'privacy') setPrefs(state?.prefs ?? initial);
    if (c) {
      setItem(c);
      setTitle(c.customTitle ?? '');
      setTags(c.tags?.join(', ') ?? '');
      setBinding(state?.desk.bindings[c.id] ?? '');
    }
  }
  function filter(patch: Partial<Filters>) {
    if (patch.fuzzy && regex) apply(query, false);
    setFilters((f) => ({ ...f, ...patch }));
  }
  async function run(action: string, value?: string, target = item, ids?: string[]) {
    if (locking.current) return;
    const report = panel || action.startsWith('queue') ? setMessage : notify;
    if (action === 'reset') {
      setFilters(defaults);
      return;
    }
    if (action === 'saveView') {
      if (value?.trim())
        setViews((v) =>
          [
            { id: crypto.randomUUID(), name: value.trim(), query, regex, filters },
            ...v.filter((x) => x.name !== value.trim()),
          ].slice(0, 64),
        );
      return;
    }
    if (action === 'forget') {
      setViews((v) => v.filter((x) => x.id !== value));
      setRecent((v) => v.filter((x) => x.id !== value));
      return;
    }
    if (action === 'apply') {
      const v = [...views, ...recent].find((x) => x.id === value);
      if (v) {
        setFilters(v.filters);
        apply(v.query, v.regex);
        close();
      }
      return;
    }
    if (action === 'openSettings') {
      close();
      await settings().catch((e) => notify(safeError(e).message));
      return;
    }
    locking.current = true;
    generation.current++;
    setBusy(true);
    setMessage('');
    if (action === 'inspect' || action === 'backup') setInspection('');
    try {
      const manageQueue = action === 'queueManage';
      const s = await command(manageQueue ? 'queueStop' : action, {
        ids: ids ?? (value && ['remove', 'up', 'down'].includes(action) ? [value] : undefined),
        value: action === 'bind' ? binding.trim() : value,
        clip: version(target),
        prefs: action === 'settings' ? prefs : undefined,
        labels: action === 'metadata' ? { title, tags: tags.split(/[,，、\n]/) } : undefined,
      });
      applyState(s, manageQueue);
      if (action.startsWith('queue')) return;
      if (action === 'inspect') {
        if (s.count != null) setInspection(t('ht_inspected') + ' ' + s.count);
        return;
      }
      if (action === 'restore') setInspection('');
      if (['backup', 'saveFile', 'restore'].includes(action) && s.count == null) return;
      if (['metadata', 'plain', 'markdown', 'pasteFile'].includes(action)) {
        setPanel(undefined);
        setItem(undefined);
      }
      if (!['up', 'down', 'remove'].includes(action))
        report(
          t(
            action === 'skip'
              ? 'ht_skip_ready'
              : action === 'add'
                ? 'ht_added'
                : action === 'send'
                  ? 'ht_sent'
                  : action === 'copySecret'
                    ? 'ht_copied'
                    : ['next', 'merge', 'plain', 'markdown', 'pasteFile'].includes(action)
                      ? 'ht_pasted'
                      : 'ht_saved',
          ),
        );
    } catch (e) {
      if (action.startsWith('queue')) dirty.current = true;
      report(safeError(e).message);
    } finally {
      locking.current = false;
      setBusy(false);
      if (dirty.current) {
        dirty.current = false;
        setRefreshId((id) => id + 1);
      }
    }
  }
  const filePress = useRef<{ x: number; y: number; id: string } | null>(null);
  function moveDrag(e: MouseEvent, c: Clip) {
    const start = filePress.current;
    if (
      !start ||
      start.id !== c.id ||
      !(e.buttons & 1) ||
      Math.hypot(e.clientX - start.x, e.clientY - start.y) < 6
    )
      return;
    e.preventDefault();
    filePress.current = null;
    void command('dragFile', { clip: version(c) }).catch((err) => notify(safeError(err).message));
  }
  function prepareDrag(e: MouseEvent, c: Clip) {
    filePress.current = null;
    if (e.button !== 0 || !enabled || c.deleted) return;
    if (c.type === 'image' || c.type === 'file') {
      filePress.current = { x: e.clientX, y: e.clientY, id: c.id };
      return;
    }

    const entry = { id: c.id, rev: c.revision, data: undefined as DragData | undefined };
    dragging.current = entry;
    void command<DragData>('dragText', { clip: version(c) })
      .then((d) => {
        entry.data = d;
      })
      .catch(() => {});
  }
  function drag(e: DragEvent, c: Clip) {
    e.stopPropagation();
    const row = dragging.current;
    if (row?.id !== c.id || row.rev !== c.revision || !row.data) {
      e.preventDefault();
      notify(t('ht_drag_retry'));
      return;
    }
    e.dataTransfer.effectAllowed = 'copy';
    e.dataTransfer.setData('text/plain', row.data.text);
    if (row.data.html) e.dataTransfer.setData('text/html', row.data.html);
    if (row.data.rtf) e.dataTransfer.setData('text/rtf', row.data.rtf);
  }
  return {
    panel,
    item,
    windows,
    mac,
    sequence: state?.sequence,
    secret: state?.secret ?? false,
    message: message || (filters.follow && !source ? t('ht_no_source') : ''),
    inspection,
    busy,
    open,
    close,
    manageQueue: () => void run('queueManage'),
    filters,
    filter,
    options,
    filtered: !!options,
    views,
    recent,
    queue: state?.desk.queue ?? [],
    peers: state?.peers ?? [],
    prefs,
    pref: (p: Partial<typeof prefs>) => setPrefs((old) => ({ ...old, ...p })),
    title,
    tags,
    binding,
    setTitle,
    setTags,
    setBinding,
    run,
    prepareDrag,
    moveDrag,
    drag,
    clearDrag: () => {
      dragging.current = null;
      filePress.current = null;
    },
    add: (clips: Clip[]) =>
      void run(
        'add',
        undefined,
        undefined,
        clips.map((c) => c.id),
      ),
  };
}
export type HistoryToolsModel = ReturnType<typeof useHistoryTools>;
