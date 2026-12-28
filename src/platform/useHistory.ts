import { t, formatHistoryDate, formatHistoryTime, getLocale } from '../i18n';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Channel, invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { safeError } from './client';
import { createRefreshScheduler, sameClipboardStatus } from './historyRefresh';
import { createRowDeletions } from './rowDeletions';
import { useClipDetail } from './useClipDetail';
import { HISTORY_BATCH, MAX_CACHED_ROWS, missingWindow, type HistoryRange } from './historyWindow';
import { omitHistoryRows } from './selection';
import type { ResultMask } from './resultExclusions';
import type {
  ChangeClipDeletion,
  ChangeClipPin,
  ClipNoteSnapshot,
  ClipPinSnapshot,
  DeduplicationSnapshot,
  ClipDeletionBatch,
  ClipDeletionSnapshot,
  ClipboardStatus,
  ClipDetail,
  CopyResult,
  HistoryPage,
  HistoryQuery,
  PurgeTrash,
  CollectionItem,
  CollectionsSnapshot,
  DeleteCollection,
  ClipTransferBatch,
  ClipVersion,
  EditableContent,
  EditClip,
  TransferClips,
  RenameCollection,
  TransferClip,
  ClipTransferSnapshot,
  UpdateCapturePolicy,
  UpdateClipNote,
} from '../generated/contracts';
import type { Clip, ClipType } from '../demo/clips';

export function historyClip(item: HistoryPage['items'][number], trash = false): Clip {
  return {
    id: item.id,
    revision: item.revision,
    savedAt: item.capturedAt,
    matchPreview: item.matchPreview ?? undefined,
    matchRanges: item.matchRanges,
    originalPosition: item.originalPosition ?? undefined,
    native: true,
    type: item.kind === 'files' ? 'file' : item.kind,
    title: item.kind === 'files' ? item.preview : '',
    content:
      item.kind === 'image'
        ? t('image_0_1', { 0: item.width ?? 0, 1: item.height ?? 0 })
        : item.preview,
    customTitle: item.customTitle ?? undefined,
    tags: item.tags ?? undefined,
    sourceHost: item.sourceHost ?? undefined,
    sourceApp: item.manual ? undefined : (item.sourceApp ?? undefined),
    source: item.manual ? t('manually_created') : (item.sourceApp ?? t('unknown_source')),
    time: formatHistoryTime(Number(item.capturedAt)),
    day: formatHistoryDate(Number(item.capturedAt)),
    pinned: item.pinned,
    deleted: trash,
    collection: null,
    collectionId: item.collectionId ?? undefined,
    size:
      item.kind === 'image'
        ? `${item.width} × ${item.height}`
        : item.kind === 'files'
          ? t('0_items', { 0: item.fileCount })
          : undefined,
    note: item.note ?? undefined,
  };
}

let historySequence = 0;

export type { HistoryRange };
const EMPTY_RANGE: HistoryRange = { start: 0, end: 0 };

type HistorySnapshot = {
  filters: string;
  scope: string;
  visit: number;
  sequence: number;
  key: string;
  revision: string;
  total: number;
  partial: boolean;
  rows: ReadonlyMap<number, HistoryPage['items'][number]>;
};
type HistoryDeletion = {
  key: string;
  revision: string;
  positions: ReadonlyMap<string, number>;
};

function cacheRows(
  existing: HistorySnapshot['rows'] | undefined,
  page: HistoryPage,
  offset: number,
) {
  const rows = new Map(existing);
  page.items.forEach((item, index) => rows.set(offset + index, item));
  if (rows.size > MAX_CACHED_ROWS) {
    const center = offset + page.items.length / 2;
    const evictable = [...rows.keys()]
      .filter((index) => index >= HISTORY_BATCH)
      .sort((a, b) => Math.abs(b - center) - Math.abs(a - center));
    for (const index of evictable.slice(0, rows.size - MAX_CACHED_ROWS)) rows.delete(index);
  }
  return new Map([...rows].sort(([a], [b]) => a - b));
}

type SearchOptions = import('./historyTools').SearchOptions;
async function readHistory(
  { options, ...request }: HistoryQuery & { options?: SearchOptions },
  trash: boolean,
  exclusions: ResultMask | undefined,
  aiSearchId?: string,
  searchSequence?: number,
  count?: number,
  onFirstPage?: (page: HistoryPage) => void,
) {
  let deadline: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      invoke<HistoryPage>('history_query', {
        request,
        options,
        trash,
        exclusions,
        aiSearchId,
        count,
        searchSequence,
        onFirstPage: onFirstPage ? new Channel(onFirstPage) : undefined,
      }),
      new Promise<never>((_, reject) => {
        deadline = setTimeout(() => reject(safeError({ code: 'query_timeout' })), 5000);
      }),
    ]);
  } finally {
    clearTimeout(deadline);
  }
}

function nextHistorySequence() {
  // Order concurrent IPC dispatch and keep generations increasing after a WebView reload.
  historySequence = Math.max(
    historySequence + 1,
    Math.floor((performance.timeOrigin + performance.now()) * 1000),
  );
  return historySequence;
}

export function useHistory(
  native: boolean,
  query: string,
  regex: boolean,
  type: ClipType | 'all',
  pinnedOnly: boolean,
  collectionId: string | null,
  trash: boolean,
  previewId?: string,
  settingsOnly = false,
  aiSearch?: HistoryPage & { requestId: string },
  exclusions?: ResultMask,
  options?: SearchOptions,
  previewRevision?: string,
) {
  const aiSearchId = aiSearch?.requestId;
  const filterScope = JSON.stringify([
    type,
    pinnedOnly,
    collectionId,
    trash,
    aiSearchId,
    options,
    exclusions?.generation,
  ]);
  const queryScope = JSON.stringify([filterScope, query, regex]);
  const [visit, setVisit] = useState({ scope: queryScope, id: 0 });
  if (visit.scope !== queryScope) setVisit({ scope: queryScope, id: visit.id + 1 });
  const [status, setStatus] = useState<ClipboardStatus | null>(null);
  const [result, setResult] = useState<HistorySnapshot>();
  const [collections, setCollections] = useState<CollectionsSnapshot | null>(null);
  const [range, setRange] = useState({ scope: queryScope, ...EMPTY_RANGE });
  const [queryEpoch, setQueryEpoch] = useState(0);
  const [windowIdleTick, setWindowIdleTick] = useState(0);
  const [failure, setFailure] = useState<{ key: string; message: string }>();
  const [statusError, setStatusError] = useState('');
  const { detail, detailError } = useClipDetail(native, previewId, {
    expectedRevision: previewRevision,
  });
  const [thumbnails, setThumbnails] = useState<Record<string, string>>({});
  const [visibleImages, setVisibleImages] = useState<readonly string[]>([]);
  const [mutating, setMutating] = useState(false);
  const [historyDeletion, setHistoryDeletion] = useState<HistoryDeletion>();
  const rowDeletions = useRef<ReturnType<typeof createRowDeletions> | null>(null);
  const statusGeneration = useRef(0);
  const collectionsRevision = useRef<string>(undefined);
  const mutation = useRef(false);
  const mounted = useRef(true);
  const cache = useRef(new Map<string, string>());
  const baseClipCache = useRef(
    new WeakMap<HistoryPage['items'][number], { locale: string; trash: boolean; clip: Clip }>(),
  );
  const rangeRef = useRef({ scope: queryScope, ...EMPTY_RANGE });
  const requestKeyRef = useRef('');
  const windowFetchRef = useRef<{ key: string; token: number } | null>(null);
  const windowTokenRef = useRef(0);
  const historyRevision = status?.historyRevision;
  const requestKey = JSON.stringify([queryScope, visit.id, historyRevision, queryEpoch]);
  const matching = result?.scope === queryScope ? result : undefined;
  const sameVisit = matching?.visit === visit.id;
  const fresh = matching?.key === requestKey ? matching : undefined;
  const current = fresh?.partial ? undefined : fresh;
  requestKeyRef.current = requestKey;
  const queryRange = range.scope === queryScope ? range : EMPTY_RANGE;
  const windowTarget = current ? missingWindow(current.rows, current.total, queryRange) : undefined;
  const { offset: windowOffset, count: windowCount } = windowTarget ?? {};
  const refreshing = !current && sameVisit && !matching.partial;
  const streamFirstPage = !aiSearch && !!query && !refreshing;
  const loadKey = JSON.stringify([requestKey, windowOffset, windowCount]);
  const loadKeyRef = useRef(loadKey);
  loadKeyRef.current = loadKey;
  const queryError = failure?.key === loadKey ? failure.message : '';
  const pending = native && !settingsOnly && (mutating || (!fresh && !queryError));
  const loadingWindow = !!windowTarget && !pending && !queryError;
  const page = matching ?? (!queryError && result?.filters === filterScope ? result : undefined);
  // Pending and confirmed removals share the original snapshot's coordinates.
  const removedPositions =
    historyDeletion &&
    page?.key === historyDeletion.key &&
    page.revision === historyDeletion.revision
      ? historyDeletion.positions
      : undefined;
  const canQueueDeletion = sameVisit && !!rowDeletions.current?.matches(matching);
  const displayedScope = page?.scope ?? queryScope;
  const requestRange = useCallback(
    ({ start, end }: HistoryRange) => {
      const next = { scope: displayedScope, start, end };
      rangeRef.current = next;
      setRange((previous) =>
        previous.scope === next.scope && previous.start === next.start && previous.end === next.end
          ? previous
          : next,
      );
    },
    [displayedScope],
  );
  const snapshotKey = result?.key;
  useEffect(() => {
    setHistoryDeletion((deletion) => (deletion?.key === snapshotKey ? deletion : undefined));
  }, [snapshotKey]);
  const queryFields = useMemo<Omit<HistoryQuery, 'offset' | 'expectedRevision'>>(
    () => ({
      query,
      regex,
      options,
      pinnedOnly,
      collectionId,
      kind: type === 'all' ? null : type === 'image' ? 'image' : type === 'file' ? 'files' : 'text',
    }),
    [query, regex, pinnedOnly, collectionId, type, options],
  );
  const runRefresh = useCallback(
    async (force = false) => {
      if (!native || (!force && mutation.current)) return;
      const generation = ++statusGeneration.current;
      const current = () => mounted.current && generation === statusGeneration.current;
      const reportError = (error: unknown) => {
        if (current()) setStatusError(safeError(error).message);
      };
      try {
        const next = await invoke<ClipboardStatus>('clipboard_status');
        if (!current()) return;
        setStatus((previous) => (sameClipboardStatus(previous, next) ? previous : next));
        if (!settingsOnly && collectionsRevision.current !== next.historyRevision) {
          const updateCollections = invoke<CollectionsSnapshot>('collections_list')
            .then((categories) => {
              if (!current()) return;
              collectionsRevision.current = categories.revision;
              setCollections(categories);
              setStatusError('');
            })
            .catch(reportError);
          // A mutation can release history queries once the new revision arrives.
          if (!force) await updateCollections;
        } else {
          setStatusError('');
        }
      } catch (error) {
        reportError(error);
      }
    },
    [native, settingsOnly],
  );
  const refreshScheduler = useMemo(() => createRefreshScheduler(runRefresh), [runRefresh]);
  const refresh = useCallback((force = false) => refreshScheduler.run(force), [refreshScheduler]);
  const refreshStatus = useCallback(() => refresh(false), [refresh]);
  useEffect(() => {
    mounted.current = true;
    if (!native) return;
    let stopped = false;
    let timer: ReturnType<typeof setTimeout>;
    let unlisten: (() => void) | undefined;
    const wake = () => {
      if (!stopped) void refresh();
    };
    const onVisibility = () => {
      if (document.visibilityState === 'visible') wake();
    };
    const tick = async () => {
      await refresh();
      if (!stopped) timer = setTimeout(tick, 750);
    };
    void tick();
    window.addEventListener('focus', wake);
    document.addEventListener('visibilitychange', onVisibility);
    if (!settingsOnly) {
      void listen('history-changed', wake)
        .then((stop) => {
          if (stopped) stop();
          else unlisten = stop;
        })
        .catch(() => {});
    }
    return () => {
      mounted.current = false;
      stopped = true;
      refreshScheduler.cancel();
      statusGeneration.current++;
      clearTimeout(timer);
      window.removeEventListener('focus', wake);
      document.removeEventListener('visibilitychange', onVisibility);
      unlisten?.();
    };
  }, [native, settingsOnly, refresh, refreshScheduler]);
  useEffect(() => {
    if (!native || settingsOnly || mutating || queryError || current) return;
    let active = true;
    let finished = false;
    const load = async () => {
      const sequence = nextHistorySequence();
      try {
        // Reuse the validated first page. Later refreshes and range reads stay local.
        const head =
          aiSearch && !exclusions && !matching && aiSearch.revision === historyRevision
            ? aiSearch
            : await readHistory(
                { ...queryFields, offset: 0, expectedRevision: null },
                trash,
                exclusions,
                aiSearchId,
                sequence,
                undefined,
                streamFirstPage
                  ? (page) => {
                      if (active && !finished && !mutation.current)
                        setResult({
                          filters: filterScope,
                          scope: queryScope,
                          visit: visit.id,
                          sequence,
                          key: requestKey,
                          revision: page.revision,
                          total: page.total,
                          partial: true,
                          rows: cacheRows(undefined, page, 0),
                        });
                    }
                  : undefined,
              );
        finished = true;
        if (!active || mutation.current) return;
        let rows = cacheRows(undefined, head, 0);
        // Refresh the region being read together with the new total, so a
        // recently captured record does not displace the reader's anchor.
        const latestRange = rangeRef.current.scope === queryScope ? rangeRef.current : EMPTY_RANGE;
        if (
          refreshing &&
          latestRange.end > latestRange.start &&
          latestRange.end > head.items.length &&
          head.total > head.items.length
        ) {
          const span = Math.min(1000, latestRange.end - latestRange.start);
          const offset = Math.max(0, Math.min(latestRange.start, head.total - span));
          const count = Math.min(span, head.total - offset);
          if (count > 0 && offset + count > head.items.length) {
            const next = await readHistory(
              { ...queryFields, offset, expectedRevision: head.revision },
              trash,
              exclusions,
              aiSearchId,
              sequence,
              count,
            );
            rows = cacheRows(rows, next, offset);
          }
        }
        if (active && !mutation.current)
          setResult({
            filters: filterScope,
            scope: queryScope,
            visit: visit.id,
            sequence,
            key: requestKey,
            revision: head.revision,
            total: head.total,
            partial: false,
            rows,
          });
      } catch (error) {
        finished = true;
        if (!active || mutation.current) return;
        const reason = safeError(error);
        setFailure({ key: loadKey, message: reason.message });
        if (reason.code === 'conflict') void refresh();
      }
    };
    void load();
    return () => {
      active = false;
    };
  }, [
    native,
    trash,
    aiSearch,
    exclusions,
    aiSearchId,
    historyRevision,
    current,
    filterScope,
    refreshing,
    mutating,
    queryError,
    queryFields,
    queryScope,
    refresh,
    requestKey,
    loadKey,
    settingsOnly,
    streamFirstPage,
    visit.id,
  ]);
  useEffect(() => {
    if (
      !native ||
      settingsOnly ||
      mutating ||
      queryError ||
      !current ||
      windowOffset === undefined ||
      windowCount === undefined
    )
      return;
    // Keep at most one non-search window read in flight so fast scrollbar drags stream
    // immediately without piling up stale requests or waiting on a debounce timer.
    if (windowFetchRef.current?.key === requestKey && !queryFields.query) return;
    const token = ++windowTokenRef.current;
    windowFetchRef.current = { key: requestKey, token };
    const sequence = queryFields.query ? nextHistorySequence() : undefined;
    const offset = windowOffset;
    const count = windowCount;
    void (async () => {
      try {
        const next = await readHistory(
          { ...queryFields, offset, expectedRevision: current.revision },
          trash,
          exclusions,
          aiSearchId,
          sequence,
          count,
        );
        if (windowFetchRef.current?.token === token) windowFetchRef.current = null;
        if (!mounted.current || requestKeyRef.current !== requestKey) return;
        if (windowTokenRef.current !== token && queryFields.query) return;
        if (
          !next.items.length ||
          (next.items.length < count && offset + next.items.length < current.total)
        )
          throw safeError({ code: 'conflict' });
        setResult((previous) =>
          previous?.key === requestKey
            ? { ...previous, rows: cacheRows(previous.rows, next, offset) }
            : previous,
        );
      } catch (error) {
        if (windowFetchRef.current?.token === token) windowFetchRef.current = null;
        if (
          !mounted.current ||
          mutation.current ||
          requestKeyRef.current !== requestKey ||
          windowTokenRef.current !== token
        )
          return;
        const reason = safeError(error);
        if (reason.code === 'conflict') {
          setFailure({ key: loadKey, message: reason.message });
          void refresh();
        } else if (loadKeyRef.current !== loadKey) {
          // User already scrolled to another uncached window while this read failed; wake up and load it.
          setWindowIdleTick((tick) => tick + 1);
        } else {
          setFailure({ key: loadKey, message: reason.message });
        }
      }
    })();
  }, [
    native,
    settingsOnly,
    mutating,
    queryError,
    current,
    windowOffset,
    windowCount,
    windowIdleTick,
    queryFields,
    trash,
    exclusions,
    aiSearchId,
    requestKey,
    loadKey,
    refresh,
  ]);
  useEffect(() => {
    if (!native || !page || trash || mutating || loadingWindow || !visibleImages.length) return;
    let active = true;
    void (async () => {
      for (const id of visibleImages) {
        if (!active) return;
        if (cache.current.has(id)) continue;
        try {
          const image = await invoke<ClipDetail>('clip_detail', { id, thumbnail: true });
          if (!active) return;
          if (image.imageDataUrl) {
            cache.current.set(id, image.imageDataUrl);
            if (cache.current.size > 50) cache.current.delete(cache.current.keys().next().value!);
            setThumbnails(Object.fromEntries(cache.current));
          }
        } catch {
          /* Keep the type placeholder; explicit full preview reports read failures. */
        }
      }
    })();
    return () => {
      active = false;
    };
  }, [native, page, trash, mutating, loadingWindow, visibleImages]);
  async function updatePolicy(request: UpdateCapturePolicy) {
    if (mutation.current) throw safeError({ code: 'busy' });
    mutation.current = true;
    statusGeneration.current++;
    setMutating(true);
    try {
      await invoke('update_capture_policy', { request });
    } finally {
      try {
        await refresh(true);
      } finally {
        mutation.current = false;
        if (mounted.current) setMutating(false);
      }
    }
  }
  async function createText(text: string, collectionId: string | null = null) {
    if (mutation.current) throw safeError({ code: 'busy' });
    mutation.current = true;
    setMutating(true);
    statusGeneration.current++;
    try {
      return await invoke<string>('create_text', { text, collectionId });
    } finally {
      try {
        await refresh(true);
      } finally {
        mutation.current = false;
        if (mounted.current) {
          setMutating(false);
          setQueryEpoch((epoch) => epoch + 1);
        }
      }
    }
  }
  async function copy(
    id: string,
    paste: boolean,
    fallbackToCopy: boolean,
    ids?: string[],
    waitForModifiers = false,
  ) {
    const result = await invoke<CopyResult>('copy_clip', {
      exclusionGeneration: exclusions?.generation,
      id,
      ids,
      paste,
      fallbackToCopy,
      waitForModifiers: waitForModifiers || undefined,
      historyRevision: ids ? page?.revision : undefined,
    });
    await refresh();
    return result;
  }
  function beginHistoryMutation() {
    if (mutation.current) throw safeError({ code: 'busy' });
    mutation.current = true;
    statusGeneration.current++;
    setMutating(true);
  }
  function finishHistoryMutation() {
    mutation.current = false;
    if (mounted.current) {
      setMutating(false);
      setQueryEpoch((epoch) => epoch + 1);
    }
  }
  async function mutateHistory<T>(command: string, request: unknown) {
    beginHistoryMutation();
    try {
      return await invoke<T>(command, { request, exclusionGeneration: exclusions?.generation });
    } finally {
      try {
        await refresh(true);
      } finally {
        finishHistoryMutation();
      }
    }
  }
  async function changeRowDeletion(request: ChangeClipDeletion, position?: number) {
    if (!sameVisit) throw safeError({ code: 'conflict' });
    if (removedPositions?.has(request.id)) return;
    if (!rowDeletions.current) {
      const { key, revision } = matching;
      beginHistoryMutation();
      rowDeletions.current = createRowDeletions(matching, removedPositions, {
        project: (positions) => setHistoryDeletion({ key, revision, positions }),
        write: (request) => {
          // Invalidate a forced refresh that started between two clicks.
          statusGeneration.current++;
          return invoke<ClipDeletionSnapshot>('change_clip_deletion', {
            request,
            exclusionGeneration: exclusions?.generation,
          });
        },
        refresh: () => refresh(true),
        finish: () => {
          rowDeletions.current = null;
          finishHistoryMutation();
        },
      });
    }
    return rowDeletions.current.enqueue(matching, request, position);
  }
  async function changeDeletions(
    request: ChangeClipDeletion[],
    positions?: ReadonlyMap<string, number>,
  ) {
    if (mutation.current) throw safeError({ code: 'busy' });
    const deletion = positions && page && { key: page.key, revision: page.revision, positions };
    if (deletion) setHistoryDeletion(deletion);
    try {
      const outcome = await mutateHistory<ClipDeletionBatch>('change_clip_deletions', request);
      if (deletion && outcome.failure) {
        const confirmed = new Map<string, number>();
        for (const { id } of outcome.completed) {
          const position = deletion.positions.get(id);
          if (position !== undefined) confirmed.set(id, position);
        }
        const confirmedDeletion = confirmed.size
          ? { ...deletion, positions: confirmed }
          : undefined;
        setHistoryDeletion((current) => (current === deletion ? confirmedDeletion : current));
      }
      return outcome;
    } catch (error) {
      if (deletion) setHistoryDeletion((current) => (current === deletion ? undefined : current));
      throw error;
    }
  }
  const locale = getLocale();
  const mapBaseItem = useCallback(
    (item: HistoryPage['items'][number]): Clip => {
      const cached = baseClipCache.current.get(item);
      if (cached && cached.locale === locale && cached.trash === trash) return cached.clip;
      const clip = historyClip(item, trash);
      baseClipCache.current.set(item, { locale, trash, clip });
      return clip;
    },
    [trash, locale],
  );
  const mapItem = useCallback(
    (item: HistoryPage['items'][number]): Clip => {
      const base = mapBaseItem(item);
      if (trash || item.kind !== 'image') return base;
      const image = thumbnails[item.id];
      return image ? { ...base, image } : base;
    },
    [mapBaseItem, trash, thumbnails],
  );
  const cachedItems = useMemo(() => {
    const mapped = new Map<number, Clip>();
    if (page) {
      for (const [index, item] of page.rows) mapped.set(index, mapItem(item));
    }
    return mapped;
  }, [page, mapItem]);
  const { rows: itemsByPosition, total } = useMemo(
    () =>
      removedPositions
        ? omitHistoryRows(cachedItems, removedPositions.values(), page?.total ?? 0)
        : { rows: cachedItems, total: page?.total ?? 0 },
    [cachedItems, page?.total, removedPositions],
  );
  const items = useMemo(() => [...itemsByPosition.values()], [itemsByPosition]);
  const visibleRows = useMemo(() => {
    const rows: Clip[] = [];
    for (let index = queryRange.start; index < queryRange.end; index++) {
      const clip = itemsByPosition.get(index);
      if (clip) rows.push(clip);
    }
    return rows;
  }, [itemsByPosition, queryRange]);
  async function readRange(start: number, count: number) {
    if (!current || pending) throw safeError({ code: 'conflict' });
    if (count > 1000) throw safeError({ code: 'limit_exceeded' });
    const window = await readHistory(
      { ...queryFields, offset: start, expectedRevision: current.revision },
      trash,
      exclusions,
      aiSearchId,
      undefined,
      count,
    );
    return window.items.map(mapItem);
  }
  return {
    status,
    collections: collections?.items ?? [],
    items,
    itemsByPosition,
    thumbnails,
    visibleRows,
    displayedScope,
    snapshotKey: page?.key ?? '',
    hasSnapshot: !!page,
    // Rows for this visit remain usable while a newer history revision loads.
    rowsReady: !mutating && sameVisit,
    partial: !!page?.partial,
    pending,
    counting: !!fresh?.partial && !queryError,
    error: current ? '' : queryError,
    moreError: current ? queryError : '',
    loadingWindow,
    requestRange,
    readRange,
    retryMore: () => setFailure(undefined),
    setVisibleImages,
    statusError,
    detail,
    detailError,
    total,
    revision: page?.revision,
    viewportRevision: removedPositions
      ? `${page?.revision}:${removedPositions.size}`
      : page?.revision,
    updatePolicy,
    importCurrentClipboard: () => mutateHistory<boolean>('import_current_clipboard', undefined),
    canQueueDeletion,
    changeRowDeletion,
    changeDeletion: (request: ChangeClipDeletion) =>
      mutateHistory<ClipDeletionSnapshot>('change_clip_deletion', request),
    changeDeletions,
    savingDeletions: !!historyDeletion && mutating,
    createCollection: (name: string) =>
      mutateHistory<CollectionItem>('create_collection', { name }),
    renameCollection: (request: RenameCollection) =>
      mutateHistory<CollectionItem>('rename_collection', request),
    deleteCollection: (request: DeleteCollection) =>
      mutateHistory<number>('delete_collection', request),
    editableContent: (request: ClipVersion) =>
      invoke<EditableContent>('editable_content', { request }),
    editClip: (request: EditClip) => mutateHistory<void>('edit_clip', request),
    transferClip: (request: TransferClip) =>
      mutateHistory<ClipTransferSnapshot>('transfer_clip', request),
    transferClips: (request: TransferClips) =>
      mutateHistory<ClipTransferBatch>('transfer_clips', request),
    changePin: (request: ChangeClipPin) =>
      mutateHistory<ClipPinSnapshot>('change_clip_pin', request),
    updateNote: (request: UpdateClipNote) =>
      mutateHistory<ClipNoteSnapshot>('update_clip_note', request),
    deduplicatePinned: (expectedRevision: string) =>
      mutateHistory<DeduplicationSnapshot>('deduplicate_pinned', { expectedRevision }),
    purgeTrash: (request: PurgeTrash) => mutateHistory<number>('purge_trash', request),
    createText,
    mutating,
    copy,
    refresh: refreshStatus,
    retryQuery: () => {
      setFailure(undefined);
      setQueryEpoch((epoch) => epoch + 1);
    },
  };
}
