import { t, formatHistoryTime, getLocale } from './i18n';
import { removalTarget, selectionRange } from './platform/selection';
import {
  lazy,
  Suspense,
  useEffect,
  useEffectEvent,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type FormEvent,
} from 'react';
import { PanelResizer } from './components/PanelResizer';
import { AiPanelResizer } from './components/AiPanelResizer';
import { AI_PANEL_NARROW_MIN_WIDTH, LEFT_PANEL_NARROW_MIN_WIDTH } from './platform/aiPanelWidth';
import {
  collectionSidebarWidthBounds,
  resolveCollectionSidebarWidth,
} from './platform/collectionSidebarWidth';
import { WindowResizeGrip } from './components/WindowResizeGrip';
import { WindowResizeHandles } from './components/WindowResizeHandles';
import { GlobalShortcutSettings } from './components/GlobalShortcutSettings';
import {
  onQuickPasteEditRequested,
  takePendingQuickPasteEdit,
  onQuickPasteActionRequested,
  type PendingQuickPasteAction,
  type RecordAction,
  onQuickPasteUnavailable,
  quickPasteDigitSlot,
  takePendingQuickPasteAction,
} from './platform/quickPaste';
import type { ClipVersion, QuickPasteOpen } from './generated/contracts';
import appIcon from '../assets/app-icon.svg';
import { Icon } from './components/Icon';
import { ClipMenuActions } from './components/ClipMenuActions';
import { ClipRowActions } from './components/ClipRowActions';
import { SearchExclusionBar } from './components/SearchExclusionBar';
import { useResultExclusions } from './platform/resultExclusions';
import { TransformModal } from './components/TransformModal';
import {
  findTranslationPlugin,
  hasTransformChoice,
  isTranslationPlugin,
  transformClient,
  type TranslateSelectionEvent,
  type TransformInput,
} from './platform/transforms';
import { Modal } from './components/Modal';
import { ActionMenu } from './components/ActionMenu';
import { FilterMenu } from './components/FilterMenu';
import { ClipPreview } from './components/ClipPreview';
import { ClipEditor } from './components/ClipEditor';
import {
  initialClips,
  collectionNames,
  typeNames,
  type Clip,
  type ClipType,
  type Collection,
  type View,
} from './demo/clips';
import { useClipQuery } from './demo/useClipQuery';
import { AiHistoryHeader } from './components/AiHistoryResult';
import { historyClip, useHistory } from './platform/useHistory';
import { useCollectionCounts } from './platform/useCollectionCounts';
import { KeyboardSettings } from './components/KeyboardSettings';
import { AboutSettings } from './components/AboutSettings';
import {
  PluginCopyOverlay,
  type PluginCopyBannerState,
  type PluginCopyPreviewState,
} from './components/PluginCopyOverlay';
import {
  PluginResultModal,
  type PluginRunRequest,
  type PluginSessionState,
} from './components/PluginResultModal';
import { useAiSettings } from './platform/useAiSettings';
import {
  aiClient,
  aiErrorMessageKey,
  AI_MAX_ATTACHED_CLIPS,
  describeAttachmentRejection,
  evaluateAttachableClips,
  type AiPreview,
  type AttachedClip,
} from './platform/ai';
import { formatGlobalShortcut } from './platform/globalShortcut';
import {
  PLUGIN_COPY_TOKEN_TTL_MS,
  actionInputFor,
  clipMatchesInput,
  enabledPluginActionsForClip,
  enabledScreenPlugins,
  isDirectCopyPlugin,
  isPluginCopyReceipt,
  isPluginStillActive,
  localizedPluginLabel,
  matchPluginItemShortcut,
  parsePluginErrorCode,
  pluginActionLabel,
  pluginClient,
  pluginCopiedToastKey,
  pluginErrorMessageKey,
  pluginSelectClipMessageKey,
  primaryPluginAction,
  supportsScreenShortcut,
  validatePluginCopyPreview,
  type PluginAction,
  type PluginCopyFollowUpOperation,
  type PluginInfo,
  type PluginRunClip,
} from './platform/plugins';
import { usePlugins } from './platform/usePlugins';
import { WindowTitlebar } from './components/WindowTitlebar';
import { useWindowFrame, windowFrame } from './platform/windowFrame';
import {
  clipMenuActionsVisibility,
  inlinePluginActionsForClip,
  inlineRowActions,
  menuPluginActionsForClip,
  useHistoryDisplay,
} from './platform/historyDisplay';
import { useRowMetadata } from './platform/useRowMetadata';
import { HistoryDisplaySettings } from './components/HistoryDisplaySettings';
import { RowPluginButtons } from './components/RowPluginButtons';
import { Highlighted } from './components/Highlighted';
import { HistoryViewport } from './components/HistoryViewport';
import { useHistoryTools } from './platform/historyTools';
import { HistoryTools } from './components/HistoryTools';
import { HoverPreview } from './components/HoverPreview';
import {
  DEFAULT_KEYS,
  clampHistoryIndex,
  decodeViHistoryKey,
  formatKey,
  formatRemovalKey,
  isViHistoryFocusTarget,
  matchesKey,
  matchesRemovalKey,
  resolvePendingHistoryTarget,
  type HistoryKeyAction,
  type HistoryKeymap,
  type PendingHistoryFocus,
  type PendingHistoryTarget,
  type ViPrefixState,
} from './platform/keyboard';
import { useDesktop } from './platform/useDesktop';
import { useQuickPastePreferences } from './platform/useQuickPastePreferences';
import { RemoteFileButton } from './components/RemoteFileButton';
import { transferRemoteFile, useRemoteFileTransfer } from './platform/useRemoteFileTransfer';
import { safeError } from './platform/client';
import { useAppearance } from './platform/useAppearance';
import {
  MAX_CLIP_NOTE_CHARS,
  MAX_HISTORY_ITEMS_PER_TAB,
  QUICK_PASTE_DEFAULT_ITEMS,
  QUICK_PASTE_MAX_ITEMS,
  QUICK_PASTE_MIN_ITEMS,
} from './generated/contracts';
import type {
  Theme,
  Language,
  CollectionItem,
  TransferMode,
  PurgeTrash,
} from './generated/contracts';

type Toast = { message: string; undo?: () => void; persistent?: boolean };
type Menu = {
  anchor: HTMLElement;
  point?: { x: number; y: number };
  clipId?: string;
  collectionId?: string;
  source?: 'row' | 'detail';
};
type RightPanelTab = 'detail' | 'ai';
type AppView = View | `collection:${string}`;
type AppModal =
  | 'settings'
  | 'new'
  | 'shortcuts'
  | 'deduplicate'
  | 'purge-trash'
  | 'delete-remote-file'
  | 'collection'
  | 'transfer'
  | 'delete-collection'
  | 'edit'
  | 'note'
  | 'transform'
  | 'plugin';
type SelectionEntry = { clip: Clip; index: number };
const SyncSettings = lazy(() =>
  import('./components/SyncSettings').then(({ SyncSettings }) => ({ default: SyncSettings })),
);
const AiAssistantBar = lazy(() => import('./components/AiAssistantBar'));
const AiSettings = lazy(() => import('./components/AiSettings'));
const PluginSettings = lazy(() => import('./components/PluginSettings'));

const SHORT_TEXT_FILTER_MAX = 1000;

function parseShortTextThreshold(raw: string): number | null {
  const n = Number(raw);
  return /^\d+$/.test(raw) && n <= SHORT_TEXT_FILTER_MAX ? n : null;
}

const viewTitles: Record<View, string> = {
  all: 'all_history',
  pinned: 'pinned',
  trash: 'trash',
  ...collectionNames,
};
export type ShortcutFeedback = { status: 'copied' | 'failed' | 'paste_unconfirmed' };

export function App({
  historyKeymap,
  shortcutFeedback,
  initialSettingsPage,
}: {
  historyKeymap?: HistoryKeymap;
  shortcutFeedback?: ShortcutFeedback;
  initialSettingsPage?: 'capture' | 'ai';
}) {
  const appearance = useAppearance();
  const [clips, setClips] = useState<Clip[]>(() => initialClips.map((clip) => ({ ...clip })));
  const [historyView, setView] = useState<AppView>('all');
  const [historyType, setType] = useState<ClipType | 'all'>('all');
  const [searchQuery, setQuery] = useState('');
  const [searchOverride, setSearchOverride] = useState<boolean | null>(null);
  const prevShowSearchDefault = useRef(appearance.showSearchByDefault);
  const searchVisible = searchOverride ?? appearance.showSearchByDefault;
  const [historyRegex, setRegex] = useState(false);
  const [oldest, setOldest] = useState(false);
  const [grid, setGrid] = useState(false);
  const workspaceRef = useRef<HTMLElement>(null);
  const sidebarRef = useRef<HTMLElement>(null);
  const [sidebarWidth, setSidebarWidth] = useState(0);
  const [compactInspector, setCompactInspector] = useState(false);
  const [collectionsOpen, setCollectionsOpen] = useState(false);
  const [collectionWidth, setCollectionWidth] = useState<number | null>(null);
  const [rightPanelOpen, setRightPanelOpen] = useState(false);
  const [rightTab, setRightTab] = useState<RightPanelTab>('detail');
  const [selectedId, setSelectedId] = useState('note-1');
  const [selection, setSelection] = useState<{
    scope: string;
    query: string;
    entries: SelectionEntry[];
  }>({ scope: '', query: '', entries: [] });
  const anchorIndex = useRef<number | null>(null);
  const currentSelectionScope = useRef('');
  const [batchBusy, setBatchBusy] = useState(false);
  const batchLock = useRef(false);
  const [preview, setPreview] = useState<{
    id: string;
    focus: HTMLElement | null;
    focusPanel?: boolean;
    quickClip?: Clip;
  } | null>(null);
  const [menu, setMenu] = useState<Menu | null>(null);
  const [modal, setModal] = useState<AppModal | null>(null);
  const rightPanelOpenRef = useRef(rightPanelOpen);
  rightPanelOpenRef.current = rightPanelOpen;
  const rightTabRef = useRef(rightTab);
  rightTabRef.current = rightTab;
  const previewRef = useRef(preview);
  previewRef.current = preview;
  const menuRef = useRef(menu);
  menuRef.current = menu;
  const modalRef = useRef<AppModal | null>(modal);
  modalRef.current = modal;
  const searchQueryRef = useRef(searchQuery);
  searchQueryRef.current = searchQuery;
  const [aiOpen, setAiOpen] = useState(false);
  const [aiMounted, setAiMounted] = useState(false);
  const aiOpenRef = useRef(aiOpen);
  aiOpenRef.current = aiOpen;
  const aiPanelRef = useRef<HTMLElement>(null);
  const detailPanelRef = useRef<HTMLElement>(null);
  const [aiPreview, setAiPreview] = useState<AiPreview | null>(null);
  const [detailSearch, setDetailSearch] = useState<Extract<AiPreview, { kind: 'history' }>>();
  const [attachmentRequest, setAttachmentRequest] = useState<AttachedClip[] | null>(null);
  const [settingsPage, setSettingsPage] = useState(() => {
    const page = initialSettingsPage ?? new URLSearchParams(window.location.search).get('page');
    return page === 'ai' || page === 'plugins' ? page : 'capture';
  });
  const [collectionName, setCollectionName] = useState('');
  const [editingCollection, setEditingCollection] = useState<CollectionItem | null>(null);
  const [collectionError, setCollectionError] = useState('');
  const [transfer, setTransfer] = useState<{
    clips: Clip[];
    mode: TransferMode;
    completed: number;
  } | null>(null);
  const [editingClip, setEditingClip] = useState<ClipVersion | null>(null);
  const [noteClip, setNoteClip] = useState<Clip | null>(null);
  const [noteDraft, setNoteDraft] = useState('');
  const [noteError, setNoteError] = useState('');
  const [transferTarget, setTransferTarget] = useState('');
  const [transferError, setTransferError] = useState('');
  const [transferUnknown, setTransferUnknown] = useState(false);
  const [dedupRevision, setDedupRevision] = useState('');
  const [dedupError, setDedupError] = useState('');
  const [trashPurge, setTrashPurge] = useState<PurgeTrash | null>(null);
  const [trashPurgeError, setTrashPurgeError] = useState('');
  const [toast, setToast] = useState<Toast | null>(null);
  useEffect(() => {
    if (shortcutFeedback) {
      setToast({
        message:
          shortcutFeedback.status === 'copied'
            ? t('ht_copied')
            : shortcutFeedback.status === 'paste_unconfirmed'
              ? t('paste_unconfirmed')
              : safeError({ code: 'target_lost' }).message,
      });
    }
  }, [shortcutFeedback]);
  const [remoteFileBusy, setRemoteFileBusy] = useState(false);
  const remoteFileBusyRef = useRef(remoteFileBusy);
  remoteFileBusyRef.current = remoteFileBusy;
  const [transform, setTransform] = useState<TransformInput | null>(null);
  const [pluginSession, setPluginSession] = useState<PluginSessionState | null>(null);
  const pluginSessionRef = useRef<PluginSessionState | null>(null);
  pluginSessionRef.current = pluginSession;
  const [pluginResultBusy, setPluginResultBusy] = useState(false);
  const [pluginResultSaved, setPluginResultSaved] = useState(false);
  const [pluginResultFeedback, setPluginResultFeedback] = useState<{
    kind: 'ok' | 'error';
    message: string;
  } | null>(null);
  const [pluginCopyBanner, setPluginCopyBanner] = useState<PluginCopyBannerState | null>(null);
  const pluginCopyBannerRef = useRef<PluginCopyBannerState | null>(null);
  pluginCopyBannerRef.current = pluginCopyBanner;
  const [pluginCopyPreview, setPluginCopyPreview] = useState<PluginCopyPreviewState | null>(null);
  const pluginCopyPreviewRef = useRef<PluginCopyPreviewState | null>(null);
  pluginCopyPreviewRef.current = pluginCopyPreview;
  const pluginCopyBannerElRef = useRef<HTMLDivElement | null>(null);
  const pluginCopyOpGenRef = useRef(0);
  const pluginRunGenRef = useRef(0);
  const pluginDismissedToken = useRef<string | undefined>(undefined);
  const os = appearance.snapshot?.platform.os;
  const settingsWindow =
    appearance.native && new URLSearchParams(window.location.search).get('window') === 'settings';
  const { settings: aiSettings, refresh: refreshAiSettings } = useAiSettings(
    appearance.native && !settingsWindow,
  );
  const aiVisible = rightPanelOpen && aiOpen && !!aiSettings?.enabled;
  const aiTabActive = aiVisible && rightTab === 'ai';
  const aiTabActiveRef = useRef(aiTabActive);
  aiTabActiveRef.current = aiTabActive;
  const detailTabActive = rightPanelOpen && rightTab === 'detail';
  useEffect(() => {
    if (!appearance.native || settingsWindow) return;
    void aiClient.setPanelOpen(rightPanelOpen).catch(() => {});
  }, [rightPanelOpen, appearance.native, settingsWindow]);
  // Keep the viewed search stable when a reply arrives while inspecting one of its rows.
  const sessionHistory = aiPreview?.kind === 'history' ? aiPreview : undefined;
  const aiHistory = aiTabActive ? sessionHistory : aiVisible ? detailSearch : undefined;
  const aiTrashActive = !!aiHistory?.trash;
  const hideSearchForAi = aiTabActive || !!aiHistory;
  const aiSearch = !aiTrashActive ? aiHistory : undefined;
  const aiSearchRef = useRef(aiSearch);
  aiSearchRef.current = aiSearch;
  // An AI search is a separate local view, even if it was opened from Trash or a collection.
  const view = aiSearch ? 'all' : historyView;
  const type = aiSearch ? 'all' : historyType;
  const query = searchVisible && !aiSearch ? searchQuery : '';
  const regex = !aiSearch && historyRegex;
  const onAiDisabled = useEffectEvent(() => {
    setAttachmentRequest(null);
    setAiMounted(false);
    setAiPreview(null);
    if (aiOpenRef.current) closeAi();
  });
  useEffect(() => {
    if (!aiSettings?.enabled) onAiDisabled();
  }, [aiSettings?.enabled]);
  const rowPreferences = useHistoryDisplay();
  const pluginsState = usePlugins(
    appearance.native && (!settingsWindow || settingsPage === 'appearance'),
  );
  const rowPlugins = useMemo(
    () =>
      rowPreferences.display.hoverPlugins.flatMap((id) => {
        const plugin = pluginsState.plugins.find((plugin) => plugin.manifest.id === id);
        return plugin ? [plugin] : [];
      }),
    [rowPreferences.display.hoverPlugins, pluginsState.plugins],
  );
  const tools = useHistoryTools(
    appearance.native && !settingsWindow,
    os === 'windows',
    os === 'macos',
    query,
    regex,
    (q, r) => {
      setQuery(q);
      setRegex(r);
      setSearchOverride(true);
    },
    () => desktop.openSettings(),
    (message) => setToast({ message }),
  );
  const filtersActive = tools.filtered || historyView !== 'all' || historyType !== 'all';
  const searchToggleLabel = t(filtersActive ? 'toggle_search_filtered' : 'toggle_search');
  const desktop = useDesktop(
    appearance.native,
    !!(
      modal ||
      tools.panel ||
      menu ||
      detailTabActive ||
      remoteFileBusy ||
      pluginCopyPreview ||
      pluginCopyBanner?.busy
    ),
    !settingsWindow,
  );
  const viMode = appearance.native && !settingsWindow && !!desktop.status?.keyboard.viMode;
  const desktopReady = !appearance.native || !!desktop.status || !!desktop.error;
  const hardwareAcceleration = desktop.status?.hardwareAcceleration;
  const quickPaste = useQuickPastePreferences(settingsWindow);
  const canUseNativeTitlebar = windowFrame?.canUseNativeTitlebar ?? true;
  const nativeTitlebar = desktop.status?.preferences.nativeTitlebar ?? windowFrame?.nativeTitlebar;
  const customChrome =
    appearance.native && !settingsWindow && (!canUseNativeTitlebar || nativeTitlebar === false);
  const customSettingsChrome = !!windowFrame && settingsWindow;
  useWindowFrame(customSettingsChrome || customChrome);
  useEffect(() => {
    document.body.classList.toggle('settings-window', settingsWindow);
    return () => document.body.classList.remove('settings-window');
  }, [settingsWindow]);
  useEffect(() => {
    if (!settingsWindow) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void aiClient
      .onOpenSettings(() => {
        if (!disposed) setSettingsPage('ai');
      })
      .then((stop) => {
        if (disposed) stop();
        else unlisten = stop;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [settingsWindow]);
  useEffect(() => {
    if (!appearance.native) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void onQuickPasteUnavailable((error) =>
      setToast({
        message:
          error.code === 'restricted' || error.code === 'unavailable'
            ? t('quick_paste_unavailable')
            : safeError(error).message,
      }),
    )
      .then((stop) => {
        if (disposed) stop();
        else unlisten = stop;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [appearance.native]);
  const copying = useRef(false);
  const [newTitle, setNewTitle] = useState('');
  const [newContent, setNewContent] = useState('');
  const modalFocus = useRef<HTMLElement | null>(null);
  const search = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const viewport = useRef<HistoryViewport>(null);
  const viPrefixRef = useRef<ViPrefixState>(null);
  const [pendingTarget, setPendingTargetState] = useState<PendingHistoryTarget | null>(null);
  const pendingTargetRef = useRef<PendingHistoryTarget | null>(null);
  const [pendingRemoval, setPendingRemoval] = useState<{
    query: string;
    index: number;
    id?: string;
    confirmed: boolean;
  } | null>(null);
  const pendingRowFocusRef = useRef<{ index: number; id: string; scope: string } | null>(null);
  const transferringToListRef = useRef(false);
  const explicitSearchFocusRef = useRef(false);
  const wasHiddenRef = useRef(false);
  const nativeCollectionId =
    appearance.native && view.startsWith('collection:') ? view.slice(11) : null;
  const canExclude =
    !aiTrashActive &&
    (!!aiSearch ||
      tools.filtered ||
      !!query.trim() ||
      type !== 'all' ||
      view === 'pinned' ||
      view.startsWith('collection:'));
  const localScope = JSON.stringify([
    'local',
    tools.options,
    searchVisible ? searchQuery : '',
    historyRegex,
    historyType,
    historyView,
  ]);
  const searchScope = JSON.stringify([
    'ai',
    (aiSearch ?? sessionHistory)?.resultId ?? (aiSearch ?? sessionHistory)?.requestId,
  ]);
  const localExclusions = useResultExclusions(localScope);
  const aiExclusions = useResultExclusions(searchScope);
  const exclusionScope = aiSearch ? searchScope : localScope;
  const { excluded, mask, update: updateExclusions } = aiSearch ? aiExclusions : localExclusions;
  const requestedDetailId =
    detailTabActive && (!appearance.native || view !== 'trash' || preview?.quickClip)
      ? (preview?.id ?? (selectedId || undefined))
      : undefined;
  const live = useHistory(
    appearance.native,
    query,
    regex,
    type,
    view === 'pinned',
    nativeCollectionId,
    view === 'trash',
    requestedDetailId,
    settingsWindow,
    aiSearch,
    mask,
    aiSearch ? undefined : tools.options,
    preview?.quickClip?.revision,
  );
  const metadata = useRowMetadata(live.visibleRows, rowPreferences.display);
  const wayland = os === 'linux' && appearance.snapshot?.platform.sessionHint === 'wayland';
  const waylandClipboardRestricted = wayland && live.status?.error?.code === 'restricted';
  const waylandWindowFixed = wayland && desktop.status?.shortcutAvailable === false;
  const keepWindowVisible =
    waylandWindowFixed || (!!desktop.status && !desktop.status.preferences.autoHide);
  const statusError =
    appearance.error ||
    live.statusError ||
    (live.status?.error && !waylandClipboardRestricted ? safeError(live.status.error).message : '');
  const currentCollection = live.collections.find((item) => item.id === nativeCollectionId);
  const demoQuery = useClipQuery(
    clips,
    appearance.native ? 'all' : (view as View),
    type,
    appearance.native ? '' : query,
    !appearance.native && regex,
    oldest,
  );
  const demoResult = useMemo(() => {
    if (appearance.native || !mask) return demoQuery;
    const ids = new Set(mask.ids);
    return { ...demoQuery, items: demoQuery.items.filter((item) => !ids.has(item.id)) };
  }, [appearance.native, demoQuery, mask]);
  const result = appearance.native
    ? { items: live.items, pending: live.pending, error: live.error }
    : demoResult;
  const itemsByPosition = useMemo(
    () =>
      appearance.native
        ? live.itemsByPosition
        : new Map(demoResult.items.map((clip, index) => [index, clip])),
    [appearance.native, live.itemsByPosition, demoResult.items],
  );
  const positions = useMemo(
    () => new Map([...itemsByPosition].map(([index, clip]) => [clip.id, index])),
    [itemsByPosition],
  );
  const total = appearance.native ? live.total : result.items.length;
  const searching = result.pending || (appearance.native && live.counting);
  const recordCount = aiHistory?.trash
    ? aiHistory.total
    : appearance.native && live.partial
      ? `≥${total}`
      : total;
  const showSearchProgress = searching && !aiTrashActive;
  const [policyPattern, setPolicyPattern] = useState('');
  const [policyMax, setPolicyMax] = useState<number | ''>(MAX_HISTORY_ITEMS_PER_TAB);
  const [policyMaxAdjusted, setPolicyMaxAdjusted] = useState(false);
  const [shortTextFilterEnabled, setShortTextFilterEnabled] = useState(false);
  const [shortTextMinChars, setShortTextMinChars] = useState('');
  const [shortTextMinWordChars, setShortTextMinWordChars] = useState('');
  const parsedShortTextMinChars = parseShortTextThreshold(shortTextMinChars);
  const parsedShortTextMinWordChars = parseShortTextThreshold(shortTextMinWordChars);
  const shortTextMinCharsInvalid = shortTextFilterEnabled && parsedShortTextMinChars === null;
  const shortTextMinWordCharsInvalid =
    shortTextFilterEnabled && parsedShortTextMinWordChars === null;
  const shortTextFilterInvalid = shortTextMinCharsInvalid || shortTextMinWordCharsInvalid;
  useEffect(() => {
    if (live.status) {
      setPolicyPattern(live.status.policy.excludePattern);
      setPolicyMax(live.status.policy.maxItems);
      setPolicyMaxAdjusted(false);
      setShortTextFilterEnabled(live.status.policy.shortTextFilter.enabled);
      setShortTextMinChars(String(live.status.policy.shortTextFilter.minChars));
      setShortTextMinWordChars(String(live.status.policy.shortTextFilter.minWordChars));
    }
  }, [live.status?.policy.revision]);
  const selected = result.items.find((clip) => clip.id === selectedId) ?? result.items[0];
  useEffect(() => {
    if (
      !result.pending &&
      !result.error &&
      result.items.length &&
      !result.items.some((item) => item.id === selectedId)
    ) {
      const first = result.items[0];
      if (first) setSelectedId(first.id);
    }
  }, [result.items, result.pending, result.error, selectedId]);
  const selectionQuery = JSON.stringify([
    query,
    regex,
    type,
    view,
    oldest,
    aiSearch?.requestId,
    mask?.generation,
  ]);
  const selectionScope = JSON.stringify([selectionQuery, live.revision]);
  const currentSnapshotKey = appearance.native
    ? `${live.snapshotKey}:${live.partial ? '1' : '0'}`
    : selectionScope;
  currentSelectionScope.current = selectionScope;
  function clearViPrefix() {
    viPrefixRef.current = null;
  }
  function setPendingTarget(next: PendingHistoryTarget | null) {
    pendingTargetRef.current = next;
    setPendingTargetState(next);
  }
  function clearPendingTarget() {
    setPendingRemoval(null);
    pendingRowFocusRef.current = null;
    if (!pendingTargetRef.current) return;
    pendingTargetRef.current = null;
    setPendingTargetState(null);
  }
  const replaceSelection = (entries: SelectionEntry[]) =>
    setSelection({ scope: selectionScope, query: selectionQuery, entries });
  useEffect(() => {
    if (selection.scope === selectionScope) return;
    const sameQuery = selection.query === selectionQuery;
    if (sameQuery && result.pending) return;
    const previous =
      sameQuery && !result.error && selection.entries.length === 1
        ? selection.entries[0]?.clip
        : undefined;
    // Refresh the position of a single unchanged row after a background history update.
    const index = previous ? positions.get(previous.id) : undefined;
    const clip = index === undefined ? undefined : itemsByPosition.get(index);
    const preserved =
      clip && index !== undefined && clip.revision === previous?.revision ? { clip, index } : null;
    anchorIndex.current = preserved?.index ?? null;
    replaceSelection(preserved ? [preserved] : []);
  }, [
    selection,
    selectionQuery,
    selectionScope,
    positions,
    itemsByPosition,
    result.pending,
    result.error,
  ]);
  // Keep the next selection visible and actionable between distinct key presses.
  // Never infer a deletion target from the vacated index or an unloaded row.
  const neighbourIndex =
    pendingRemoval?.query === selectionQuery &&
    pendingRemoval.id &&
    !batchBusy &&
    (live.canQueueDeletion || pendingRemoval.confirmed)
      ? positions.get(pendingRemoval.id)
      : undefined;
  const neighbour = neighbourIndex === undefined ? undefined : itemsByPosition.get(neighbourIndex);
  const selectionEntries =
    neighbour && neighbourIndex !== undefined
      ? [{ clip: neighbour, index: neighbourIndex }]
      : selection.scope === selectionScope && !pendingRemoval?.confirmed
        ? selection.entries
        : [];
  const selectedClips = appearance.native
    ? selectionEntries.map(({ clip }) => clip)
    : result.items.filter((clip) => selectionEntries.some((entry) => entry.clip.id === clip.id));
  const selectedIds = new Set(selectedClips.map(({ id }) => id));
  function selectResultRange(start: number, end: number) {
    const entries: SelectionEntry[] = [];
    for (const [index, clip] of itemsByPosition) {
      if (index >= start && index <= end) entries.push({ clip, index });
    }
    const count = end - start + 1;
    if (entries.length === count) {
      replaceSelection(entries.sort((a, b) => a.index - b.index));
      return;
    }
    if (!appearance.native) return;
    batchLock.current = true;
    setBatchBusy(true);
    void live
      .readRange(start, count)
      .then((clips) => {
        if (currentSelectionScope.current === selectionScope && clips.length === count)
          replaceSelection(clips.map((clip, index) => ({ clip, index: start + index })));
      })
      .catch((error) => {
        if (currentSelectionScope.current === selectionScope)
          setToast({ message: safeError(error).message });
      })
      .finally(() => {
        batchLock.current = false;
        setBatchBusy(false);
      });
  }
  function selectClip(id: string, extend = false, toggle = false) {
    if (!ready || batchLock.current) return;
    clearPendingTarget();
    const index = positions.get(id);
    if (index === undefined) return;
    setSelectedId(id);
    if (extend && anchorIndex.current !== null) {
      const { start, end } = selectionRange(anchorIndex.current, index);
      selectResultRange(start, end);
      return;
    }
    anchorIndex.current = index;
    const entry = { clip: itemsByPosition.get(index)!, index };
    const withoutCurrent = selectionEntries.filter(({ clip }) => clip.id !== id);
    const entries = toggle
      ? withoutCurrent.length === selectionEntries.length
        ? [...withoutCurrent, entry]
        : withoutCurrent
      : [entry];
    replaceSelection(entries.sort((a, b) => a.index - b.index));
    if (!toggle && rightPanelOpenRef.current && rightTabRef.current === 'detail') {
      setPreview({ id, focus: null, focusPanel: false });
    }
  }
  function clearSelection() {
    if (batchLock.current) return;
    clearPendingTarget();
    replaceSelection([]);
    anchorIndex.current = null;
  }
  function prepareRemovalFocus(indices: number[]) {
    clearPendingTarget();
    // Keep focus inside the list while the original button is unmounted.
    list.current?.focus({ preventScroll: true });
    const target = removalTarget(itemsByPosition, total, indices);
    if (target)
      setPendingRemoval({ ...target, query: selectionQuery, confirmed: !appearance.native });
  }
  function finishRemovalFocus(success: boolean) {
    // Intervening navigation, focus changes or a window blur cancel the request.
    setPendingRemoval((target) => (success && target ? { ...target, confirmed: true } : null));
  }
  async function removeSelected() {
    if (batchLock.current || copying.current || !selectedClips.length) return;
    if (!ready && !(canRemoveRow && neighbour)) return;
    if (selectedClips.length === 1) {
      removeClip(selectedClips[0]!);
      return;
    }
    const targets = [...selectedClips];
    batchLock.current = true;
    setBatchBusy(true);
    replaceSelection([]);
    anchorIndex.current = null;
    prepareRemovalFocus(
      appearance.native
        ? selectionEntries.map(({ index }) => index)
        : targets.map((clip) => positions.get(clip.id)!),
    );
    try {
      if (!appearance.native) {
        const ids = new Set(targets.map((clip) => clip.id));
        setClips((current) =>
          current.map((clip) => (ids.has(clip.id) ? { ...clip, deleted: !clip.deleted } : clip)),
        );
        setToast({
          message: t('batch_changed', { 0: targets.length }),
          undo: () => {
            setClips((current) =>
              current.map((clip) => {
                const original = targets.find((target) => target.id === clip.id);
                return original ? { ...clip, deleted: original.deleted } : clip;
              }),
            );
          },
        });
      } else {
        const outcome = await live.changeDeletions(
          targets.map((clip) => ({
            id: clip.id,
            expectedRevision: clip.revision!,
            deleted: !clip.deleted,
          })),
          new Map(selectionEntries.map(({ clip, index }) => [clip.id, index])),
        );
        finishRemovalFocus(!outcome.failure && outcome.completed.length === targets.length);
        const undo =
          outcome.completed.length && view !== 'trash'
            ? () => {
                if (batchLock.current) return;
                batchLock.current = true;
                setBatchBusy(true);
                void live
                  .changeDeletions(
                    outcome.completed.map((clip) => ({
                      id: clip.id,
                      expectedRevision: clip.revision,
                      deleted: false,
                    })),
                  )
                  .then((restored) =>
                    setToast({
                      message: restored.failure
                        ? t('batch_partial', {
                            0: restored.completed.length,
                            1: outcome.completed.length,
                            2: t(safeError(restored.failure).message),
                          })
                        : t('deletion_undone'),
                    }),
                  )
                  .catch((error) => setToast({ message: safeError(error).message }))
                  .finally(() => {
                    batchLock.current = false;
                    setBatchBusy(false);
                  });
              }
            : undefined;
        setToast({
          message: outcome.failure
            ? t('batch_partial', {
                0: outcome.completed.length,
                1: targets.length,
                2: t(safeError(outcome.failure).message),
              })
            : t(view === 'trash' ? 'batch_restored' : 'batch_changed', {
                0: outcome.completed.length,
              }),
          undo,
        });
      }
    } catch (error) {
      finishRemovalFocus(false);
      setToast({ message: safeError(error).message });
    } finally {
      batchLock.current = false;
      setBatchBusy(false);
    }
  }
  async function copySelected(paste = false, fallbackToCopy = false) {
    if (!ready || batchLock.current || copying.current || !selectedClips.length) return;
    if (selectedClips.length === 1) {
      await copyClip(selectedClips[0]!, { paste, fallbackToCopy });
      return;
    }
    const targets = [...selectedClips];
    if (
      targets.some((clip) => clip.deleted || clip.type === 'image') ||
      targets.some((clip) => (clip.type === 'file') !== (targets[0]!.type === 'file'))
    ) {
      setToast({ message: t('batch_paste_types') });
      return;
    }
    copying.current = true;
    batchLock.current = true;
    setBatchBusy(true);
    try {
      if (appearance.native) {
        const outcome = await live.copy(
          targets[0]!.id,
          paste,
          fallbackToCopy,
          targets.map((clip) => clip.id),
        );
        setToast({
          message: outcome.warning
            ? `${outcome.pasteRequested ? t('copied_and_requested_paste_to_original_app') : t('copied')} · ${t(safeError(outcome.warning).message)}`
            : outcome.pasteRequested
              ? t('copied_and_requested_paste_to_original_app')
              : t('copied'),
        });
        if (outcome.pasteRequested) void desktop.hide().catch(() => {});
      } else if (targets[0]!.type === 'file') {
        setToast({ message: t('copying_0_is_not_available_yet', { 0: t('file') }) });
      } else {
        await navigator.clipboard.writeText(targets.map((clip) => clip.content).join('\n'));
        setToast({ message: t('sample_text_copied') });
      }
    } catch (error) {
      setToast({
        message: appearance.native
          ? safeError(error).message
          : t('the_browser_blocked_copying_select_and_copy_text_in_the_full_preview'),
      });
    } finally {
      copying.current = false;
      batchLock.current = false;
      setBatchBusy(false);
    }
  }
  const previewCandidate = detailTabActive
    ? ((preview && (preview.quickClip ?? result.items.find((clip) => clip.id === preview.id))) ??
      selected)
    : undefined;
  const previewDeletedUnavailable = !!(
    appearance.native &&
    previewCandidate &&
    previewCandidate.deleted
  );
  const previewClip =
    previewCandidate && appearance.native && !previewCandidate.deleted
      ? {
          ...previewCandidate,
          content:
            live.detail?.id === previewCandidate.id ? live.detail.text : t('loading_full_content'),
          image:
            live.detail?.id === previewCandidate.id
              ? (live.detail.imageDataUrl ?? undefined)
              : undefined,
        }
      : previewCandidate;
  const sidebarVisible = !settingsWindow && collectionsOpen;
  // Only the inspector adapts to the space left by the docked sidebar.
  useLayoutEffect(() => {
    const workspace = workspaceRef.current;
    if (!workspace || !rightPanelOpen) return;
    const sidebar = sidebarRef.current;
    const measure = () => {
      const width = sidebar?.offsetWidth ?? 0;
      setSidebarWidth(width);
      setCompactInspector(
        window.innerWidth < 480 ||
          workspace.clientWidth - width < LEFT_PANEL_NARROW_MIN_WIDTH + AI_PANEL_NARROW_MIN_WIDTH,
      );
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(workspace);
    if (sidebar) observer.observe(sidebar);
    return () => observer.disconnect();
  }, [rightPanelOpen, sidebarVisible]);
  const narrowOverlayOpen = rightPanelOpen && compactInspector;
  const collectionCounts = useCollectionCounts(
    appearance.native && sidebarVisible && live.collections.length > 0,
    live.status?.historyRevision,
  );
  const scopeOptions: {
    value: string;
    label: string;
    collection?: CollectionItem;
    count?: number;
  }[] = appearance.native
    ? [
        { value: 'all', label: t('all_history') },
        { value: 'pinned', label: t('pinned') },
        ...live.collections.map((collection) => ({
          value: `collection:${collection.id}`,
          label: collection.name,
          collection,
          count: collectionCounts?.[collection.id],
        })),
        { value: 'trash', label: t('trash') },
      ]
    : Object.entries(viewTitles).map(([value, label]) => ({ value, label: t(label) }));
  const ready = !result.error && (appearance.native ? live.rowsReady : !result.pending);
  const canRemoveRow = ready || (!result.error && live.canQueueDeletion);
  const historyReady = ready && !result.pending;
  const exclusionBusy = (!ready && !result.error) || batchBusy || live.mutating;
  function changeResultExclusions(action: Parameters<typeof updateExclusions>[0]) {
    if (
      !canExclude ||
      exclusionBusy ||
      copying.current ||
      batchLock.current ||
      (action.type === 'exclude' && !ready)
    )
      return;
    clearSelection();
    setMenu(null);
    setPreview(null);
    setSelectedId('');
    updateExclusions(action);
    list.current?.focus({ preventScroll: true });
  }
  function excludeFromResults(clip: Clip) {
    const items = selectedIds.has(clip.id) ? selectedClips : [clip];
    changeResultExclusions({ type: 'exclude', items });
  }
  function restoreExcluded(id?: string) {
    changeResultExclusions({ type: 'restore', id });
  }
  function undoExclusion() {
    changeResultExclusions({ type: 'undo' });
  }
  const menuClip = menu?.clipId
    ? preview?.quickClip?.id === menu.clipId
      ? preview.quickClip
      : result.items.find((clip) => clip.id === menu.clipId)
    : undefined;
  const menuAiAttachment =
    menuClip && aiSettings?.enabled && view !== 'trash' && !aiTrashActive && !menuClip.deleted
      ? evaluateAttachableClips(aiAttachmentTargets(menuClip), view, appearance.native)
      : null;
  const showMenuAddToAi =
    menuAiAttachment &&
    (menuAiAttachment.ok ||
      (menuAiAttachment.count > 1 && selectedClips.some((clip) => clip.type !== 'file')));
  const menuFromRow = menu?.source !== 'detail';
  const menuClipPluginActions =
    appearance.native && selectedClips.length <= 1
      ? menuPluginActionsForClip(pluginsState.plugins, rowPlugins, menuClip, {
          deduplicateInline: menuFromRow && ready && !batchBusy,
        })
      : [];
  const menuActionsVisibility = menuClip
    ? clipMenuActionsVisibility(rowPreferences.display, {
        deleted: menuClip.deleted,
        multi: selectedClips.length > 1,
        fromRow: menuFromRow,
        hasOtherItems: menuClip.deleted ? appearance.native : true,
      })
    : { copy: true, pin: true, delete: true };
  const screenPlugins = appearance.native ? enabledScreenPlugins(pluginsState.plugins) : [];
  const menuCollection = menu?.collectionId
    ? live.collections.find((collection) => collection.id === menu.collectionId)
    : undefined;
  const { panel: remoteFile, deleteConfirmation: remoteFileDelete } = useRemoteFileTransfer(
    (selectedClips.length <= 1 ? menuClip : undefined) ?? previewClip,
    setToast,
    setRemoteFileBusy,
    () => openModal('delete-remote-file'),
    () => {
      if (modalRef.current === 'delete-remote-file') closeModal();
    },
  );
  useEffect(() => {
    if (menu && !menu.anchor.isConnected) setMenu(null);
  });
  const modifier =
    appearance.snapshot?.platform.os === 'macos' ||
    (!appearance.native && /Mac|iPhone|iPad/.test(navigator.platform))
      ? '⌘'
      : 'Ctrl';
  const activeKeys = desktop.status?.keyboard.bindings ?? DEFAULT_KEYS;
  function changeClip(id: string, update: Partial<Clip>) {
    setClips((current) => current.map((clip) => (clip.id === id ? { ...clip, ...update } : clip)));
  }
  // A Quick Paste preview can be outside the current history scope, so a list
  // refresh alone cannot supply its new revision after a successful mutation.
  function updateQuickPreview(clip: Clip, update: Partial<Clip>) {
    setPreview((current) =>
      current?.quickClip && current.id === clip.id && current.quickClip.revision === clip.revision
        ? { ...current, quickClip: { ...current.quickClip, ...update } }
        : current,
    );
  }
  async function togglePin(clip: Clip, quick = false) {
    if ((!quick && !ready) || batchLock.current || live.mutating || clip.deleted) return;
    if (appearance.native) {
      if (!clip.revision) return;
      try {
        const changed = await live.changePin({
          id: clip.id,
          expectedRevision: clip.revision,
          pinned: !clip.pinned,
        });
        updateQuickPreview(clip, changed);
        setToast({ message: clip.pinned ? t('unpinned') : t('pinned') });
      } catch (error) {
        setToast({ message: safeError(error).message });
      }
      return;
    }
    changeClip(clip.id, { pinned: !clip.pinned });
    setToast({ message: clip.pinned ? t('sample_unpinned') : t('sample_pinned') });
  }
  async function deduplicatePinned() {
    if (live.mutating) return;
    setDedupError('');
    try {
      const result = await live.deduplicatePinned(dedupRevision);
      closeModal();
      setToast({
        message: result.removed
          ? t('done_deleted_0_unpinned_duplicates', { 0: result.removed })
          : t('no_unpinned_duplicates_to_delete'),
      });
    } catch (error) {
      setDedupError(safeError(error).message);
    }
  }
  function confirmTrashPurge(ids?: string[]) {
    if (!historyReady || !live.revision || live.mutating || batchLock.current) return;
    setTrashPurge(
      ids
        ? { scope: 'selected', ids, expectedRevision: live.revision }
        : { scope: 'all', expectedRevision: live.revision },
    );
    setTrashPurgeError('');
    openModal('purge-trash');
  }
  async function purgeTrash() {
    if (!trashPurge || live.mutating || trashPurgeError) return;
    try {
      const count = await live.purgeTrash(trashPurge);
      clearSelection();
      closeModal();
      setToast({ message: count ? t('trash_purged_count', { 0: count }) : t('trash_is_empty') });
    } catch (error) {
      setTrashPurgeError(safeError(error).message);
    }
  }
  function removeClip(clip: Clip) {
    if (batchLock.current) return;
    if (appearance.native) {
      void deleteNativeClip(clip);
      return;
    }
    prepareRemovalFocus([result.items.findIndex((item) => item.id === clip.id)]);
    changeClip(clip.id, { deleted: !clip.deleted });
    if (preview) setPreview(null);
    setToast({
      message: clip.deleted ? t('sample_restored') : t('sample_moved_to_trash'),
      undo: () => changeClip(clip.id, { deleted: !!clip.deleted }),
    });
  }
  async function deleteNativeClip(clip: Clip, quick = false) {
    if (!clip.revision || (quick ? live.mutating : !canRemoveRow)) return;
    // Retire the previous undo while the next write owns the history lock.
    setToast((current) => (current?.undo ? null : current));
    const index =
      positions.get(clip.id) ?? selectionEntries.find((entry) => entry.clip.id === clip.id)?.index;
    prepareRemovalFocus(index === undefined ? [] : [index]);
    try {
      const request = { id: clip.id, expectedRevision: clip.revision, deleted: !clip.deleted };
      // Quick Paste can supply a versioned clip before the main list has a snapshot.
      const outcome =
        quick && !ready
          ? { last: await live.changeDeletion(request), completed: 1, total: 1, failure: undefined }
          : await live.changeRowDeletion(request, index);
      if (!outcome) return;
      const { last: deleted, completed, total, failure } = outcome;
      finishRemovalFocus(deleted?.id === clip.id);
      if (!deleted) {
        setToast({ message: safeError(failure).message });
        return;
      }
      const partial = failure
        ? t('batch_partial', { 0: completed, 1: total, 2: t(failure.message) })
        : undefined;
      if (preview) setPreview(null);
      if (clip.deleted) {
        const missingCollection =
          clip.collectionId &&
          !live.collections.some((collection) => collection.id === clip.collectionId);
        setToast({
          message: partial ?? t(missingCollection ? 'restored_to_history' : 'record_restored'),
        });
        return;
      }
      setToast({
        message: partial ?? t('deleted'),
        undo: () => {
          void (async () => {
            try {
              await live.changeDeletion({
                id: deleted.id,
                expectedRevision: deleted.revision,
                deleted: false,
              });
              setSelectedId(deleted.id);
              setToast({ message: t('deletion_undone') });
            } catch (error) {
              setToast({ message: safeError(error).message });
            }
          })();
        },
      });
    } catch (error) {
      finishRemovalFocus(false);
      setToast({ message: safeError(error).message });
    }
  }
  async function copyClip(
    clip: Clip,
    { paste = false, fallbackToCopy = false, numberedShortcut = false } = {},
  ) {
    const inResults = positions.has(clip.id);
    const fromQuickPreview = preview?.quickClip?.id === clip.id;
    if (
      batchLock.current ||
      !ready ||
      (!fromQuickPreview && !inResults && !selectedIds.has(clip.id))
    )
      return;
    if (fromQuickPreview && live.detailError) {
      setToast({ message: live.detailError });
      return;
    }
    if (clip.deleted) {
      removeClip(clip);
      return;
    }
    if (appearance.native) {
      if (copying.current) return;
      copying.current = true;
      try {
        const outcome = await live.copy(
          clip.id,
          paste,
          fallbackToCopy,
          inResults && !numberedShortcut ? undefined : [clip.id],
          numberedShortcut,
        );
        setToast({
          message: outcome.warning
            ? `${outcome.pasteRequested ? t('copied_and_requested_paste_to_original_app') : t('copied')}；${t(safeError(outcome.warning).message)}`
            : outcome.pasteRequested
              ? t('copied_and_requested_paste_to_original_app')
              : t('copied'),
        });
        if (fallbackToCopy && outcome.pasteRequested) void desktop.hide().catch(() => {});
      } catch (error) {
        setToast({ message: safeError(error).message });
      } finally {
        copying.current = false;
      }
      return;
    }
    if (clip.type === 'image' || clip.type === 'file') {
      setToast({ message: t('copying_0_is_not_available_yet', { 0: t(typeNames[clip.type]) }) });
      return;
    }
    try {
      await navigator.clipboard.writeText(clip.content);
      setToast({ message: t('sample_text_copied') });
    } catch {
      setToast({
        message: t('the_browser_blocked_copying_select_and_copy_text_in_the_full_preview'),
      });
    }
  }
  async function saveCapture(enabled: boolean, draft = false) {
    if (!live.status) return;
    const policy = live.status.policy;
    const maxItems = draft ? policyMax : policy.maxItems;
    if (maxItems === '' || (draft && shortTextFilterInvalid)) return;
    try {
      await live.updatePolicy({
        enabled,
        shortTextFilter: draft
          ? {
              enabled: shortTextFilterEnabled,
              minChars: parsedShortTextMinChars ?? policy.shortTextFilter.minChars,
              minWordChars: parsedShortTextMinWordChars ?? policy.shortTextFilter.minWordChars,
            }
          : null,
        excludePattern: draft ? policyPattern : policy.excludePattern,
        maxItems,
        expectedRevision: policy.revision,
      });
      setToast({
        message:
          waylandClipboardRestricted && (draft || enabled)
            ? t('capture_rules_saved')
            : enabled
              ? t('capture_rules_applied_only_future_copies_will_be_recorded')
              : t('capture_paused'),
      });
    } catch (error) {
      setToast({ message: safeError(error).message });
    }
  }
  function toggleLeftSidebar() {
    clearViPrefix();
    clearPendingTarget();
    setCollectionsOpen((current) => !current);
  }
  function openPreview(clip: Clip) {
    if (!ready || batchLock.current) return;
    setSelectedId(clip.id);
    setDetailSearch(aiSearch);
    setRightTab('detail');
    setRightPanelOpen(true);
    setPreview({
      id: clip.id,
      focus: menu?.anchor ?? (document.activeElement as HTMLElement),
      focusPanel: true,
    });
  }
  function closePreview() {
    const previous = preview?.focus;
    const hadDetailFocus =
      document.activeElement instanceof Node &&
      !!detailPanelRef.current?.contains(document.activeElement);
    setPreview(null);
    if (aiOpenRef.current) {
      closeAi();
      return;
    }
    setRightPanelOpen(false);
    if (compactInspector || hadDetailFocus || preview?.focusPanel) {
      requestAnimationFrame(() => {
        (previous?.getClientRects().length ? previous : list.current)?.focus({
          preventScroll: true,
        });
      });
    }
  }
  function closeRightPanel() {
    if (aiOpenRef.current) {
      closeAi();
      return;
    }
    closePreview();
  }
  function toggleRightPanel() {
    clearViPrefix();
    clearPendingTarget();
    if (rightPanelOpenRef.current) {
      closeRightPanel();
      return;
    }
    setRightTab('detail');
    setRightPanelOpen(true);
    if (selected) {
      setPreview({ id: selected.id, focus: list.current, focusPanel: false });
    }
  }
  function switchRightTab(tab: RightPanelTab) {
    clearViPrefix();
    clearPendingTarget();
    if (tab === 'ai') {
      if (!aiSettings?.enabled) return;
      setMenu(null);
      setDetailSearch(undefined);
      setRightTab('ai');
      setRightPanelOpen(true);
      setAiMounted(true);
      aiOpenRef.current = true;
      setAiOpen(true);
      return;
    }
    setDetailSearch(aiSearch);
    setRightTab('detail');
    setRightPanelOpen(true);
    if (selected && (!preview || preview.id !== selected.id)) {
      setPreview({ id: selected.id, focus: null, focusPanel: false });
    }
  }
  function openMenu(
    anchor: HTMLElement,
    clip?: Clip,
    point?: { x: number; y: number },
    source: 'row' | 'detail' = 'row',
  ) {
    if (clip && !ready) return;
    if (!point && menu?.anchor === anchor) {
      setMenu(null);
      return;
    }
    if (
      clip &&
      preview?.quickClip?.id !== clip.id &&
      !selectedClips.some((item) => item.id === clip.id)
    )
      selectClip(clip.id);
    setMenu({ anchor, point, clipId: clip?.id, source: clip ? source : undefined });
  }
  function menuAction(action: () => void) {
    setMenu(null);
    action();
  }
  function dismissPluginToken(token: string | undefined) {
    if (!token || pluginDismissedToken.current === token) return;
    pluginDismissedToken.current = token;
    void pluginClient.result({ token, operation: 'dismiss' }).catch(() => {});
  }
  function clearPluginCopyBanner(restoreListFocus = true) {
    pluginCopyOpGenRef.current++;
    const active = pluginCopyBannerRef.current;
    const hadFocus =
      restoreListFocus &&
      document.activeElement instanceof Node &&
      !!pluginCopyBannerElRef.current?.contains(document.activeElement);
    if (active) {
      dismissPluginToken(active.receipt.token);
    }
    pluginCopyBannerRef.current = null;
    setPluginCopyBanner(null);
    pluginCopyPreviewRef.current = null;
    setPluginCopyPreview(null);
    if (hadFocus) {
      list.current?.focus({ preventScroll: true });
    }
  }
  function closePluginCopyPreview() {
    pluginCopyPreviewRef.current = null;
    setPluginCopyPreview(null);
  }
  function expirePluginCopyBanner(messageKey = 'plugin_copy_expired') {
    clearPluginCopyBanner();
    setToast({ message: t(messageKey) });
  }
  function clearPluginSession() {
    pluginRunGenRef.current++;
    const activeSession = pluginSessionRef.current;
    if (activeSession?.status === 'success') {
      dismissPluginToken(activeSession.result.token);
    }
    pluginSessionRef.current = null;
    setPluginSession(null);
    setPluginResultBusy(false);
    setPluginResultSaved(false);
    setPluginResultFeedback(null);
  }
  function closeModal() {
    if (settingsWindow) {
      void windowAction(desktop.close);
      return;
    }
    if (modalRef.current === 'transform') setTransform(null);
    if (modalRef.current === 'plugin') {
      clearPluginSession();
    }
    modalRef.current = null;
    setModal(null);
    requestAnimationFrame(() => {
      const previous = modalFocus.current;
      (previous && previous !== document.body && previous.getClientRects().length
        ? previous
        : list.current
      )?.focus({
        preventScroll: true,
      });
    });
  }
  function startPluginRun(plugin: PluginInfo, action: PluginAction, clip: PluginRunClip | null) {
    if (!appearance.native || settingsWindow) return;
    clearPluginCopyBanner(false);
    const previous = pluginSessionRef.current;
    if (previous?.status === 'success') {
      dismissPluginToken(previous.result.token);
    }
    const generation = ++pluginRunGenRef.current;
    const request: PluginRunRequest = { plugin, action, clip };
    const runningSession: PluginSessionState = { status: 'running', request };
    pluginSessionRef.current = runningSession;
    setPluginSession(runningSession);
    setPluginResultBusy(false);
    setPluginResultSaved(false);
    setPluginResultFeedback(null);
    if (modalRef.current !== 'plugin') {
      openModal('plugin');
    }
    const directCopy = isDirectCopyPlugin(plugin);
    void pluginClient
      .run({
        id: plugin.manifest.id,
        digest: plugin.digest,
        action: action.id,
        clip,
      })
      .then(async (runResult) => {
        if (generation !== pluginRunGenRef.current || modalRef.current !== 'plugin') {
          dismissPluginToken(runResult.token);
          return;
        }
        if (directCopy) {
          const receipt = await pluginClient.result({ token: runResult.token, operation: 'copy' });
          if (generation !== pluginRunGenRef.current || modalRef.current !== 'plugin') {
            if (isPluginCopyReceipt(receipt)) {
              dismissPluginToken(receipt.token);
            }
            return;
          }
          closeModal();
          setToast(null);
          if (isPluginCopyReceipt(receipt)) {
            const nextBanner: PluginCopyBannerState = {
              pluginId: plugin.manifest.id,
              pluginDigest: plugin.digest,
              pluginName: plugin.manifest.name,
              actionName: action.name,
              actionId: action.id,
              receipt,
              createdAt: Date.now(),
              busy: false,
              feedback: null,
              revision: 0,
            };
            pluginCopyBannerRef.current = nextBanner;
            setPluginCopyBanner(nextBanner);
          } else {
            setToast({ message: t(pluginCopiedToastKey(runResult.kind)) });
          }
          return;
        }
        const next: PluginSessionState = { status: 'success', request, result: runResult };
        pluginSessionRef.current = next;
        setPluginSession(next);
      })
      .catch((failure) => {
        if (generation !== pluginRunGenRef.current || modalRef.current !== 'plugin') return;
        const next: PluginSessionState = {
          status: 'error',
          request,
          errorKey: pluginErrorMessageKey(failure),
        };
        pluginSessionRef.current = next;
        setPluginSession(next);
      });
  }
  function retryPluginRun() {
    const current = pluginSessionRef.current;
    if (!current || current.status === 'running') return;
    // Keep the reviewed package, action and record revision pinned across retries.
    const { plugin, action, clip } = current.request;
    startPluginRun(plugin, action, clip);
  }
  async function handlePluginResult(token: string, operation: 'copy' | 'save') {
    if (pluginResultBusy) return;
    setPluginResultBusy(true);
    setPluginResultFeedback(null);
    try {
      await pluginClient.result({ token, operation });
      if (pluginSessionRef.current?.status !== 'success') return;
      if (pluginSessionRef.current.result.token !== token) return;
      if (operation === 'save') {
        setPluginResultSaved(true);
        setPluginResultFeedback({ kind: 'ok', message: 'plugin_result_saved' });
      } else {
        setPluginResultFeedback({ kind: 'ok', message: 'plugin_result_copied' });
      }
    } catch (failure) {
      const active = pluginSessionRef.current;
      if (active?.status === 'success' && active.result.token === token) {
        setPluginResultFeedback({ kind: 'error', message: pluginErrorMessageKey(failure) });
      }
    } finally {
      const active = pluginSessionRef.current;
      if (active?.status === 'success' && active.result.token === token) setPluginResultBusy(false);
    }
  }
  async function handlePluginCopyOperation(operation: PluginCopyFollowUpOperation) {
    const current = pluginCopyBannerRef.current;
    if (!current || current.busy) return;
    const { token, kind } = current.receipt;
    const generation = ++pluginCopyOpGenRef.current;
    const update = (changes: Partial<PluginCopyBannerState>) => {
      const next = {
        ...current,
        busy: false,
        feedback: null,
        revision: current.revision + 1,
        ...changes,
      };
      pluginCopyBannerRef.current = next;
      setPluginCopyBanner(next);
    };
    update({ busy: true });
    try {
      const result = await pluginClient.result({ token, operation });
      if (generation !== pluginCopyOpGenRef.current) return;
      switch (operation) {
        case 'preview': {
          if (kind === 'file') throw 'restricted';
          const preview = validatePluginCopyPreview(kind, result);
          if (!preview.ok) throw 'failed';
          const next = { kind, value: preview.value };
          pluginCopyPreviewRef.current = next;
          setPluginCopyPreview(next);
          update({});
          break;
        }
        case 'copyFile':
        case 'copyText': {
          const expected = operation === 'copyFile' ? 'file' : 'text';
          if (!isPluginCopyReceipt(result) || result.kind !== expected || result.token !== token) {
            throw 'failed';
          }
          update({ receipt: result });
          break;
        }
        case 'openFolder':
          update({ feedback: { kind: 'ok', message: 'plugin_copy_opened_folder' } });
          break;
        case 'saveAs':
          update({
            feedback: result === true ? { kind: 'ok', message: 'plugin_copy_saved_as' } : null,
          });
          break;
      }
    } catch (failure) {
      if (generation !== pluginCopyOpGenRef.current) return;
      const code = parsePluginErrorCode(failure);
      if (code === 'changed' || code === 'disabled') {
        expirePluginCopyBanner(
          code === 'changed' ? 'plugin_copy_expired' : 'plugin_error_disabled',
        );
        return;
      }
      update({ feedback: { kind: 'error', message: pluginErrorMessageKey(failure) } });
    }
  }
  function runItemPlugin(clip: Clip, plugin: PluginInfo, action: PluginAction, quick = false) {
    // Quick Panel supplies its own versioned target, independent of the main selection.
    if (
      (!quick && (!ready || selectedClips.length > 1)) ||
      live.mutating ||
      batchLock.current ||
      !clip.revision ||
      clip.deleted
    )
      return;
    const target = { id: clip.id, expectedRevision: clip.revision };
    if (hasTransformChoice(plugin, clip.type)) {
      showTransform({ kind: 'plugin', plugin, clip: target, excerpt: clip.content || clip.title });
    } else {
      menuAction(() => startPluginRun(plugin, action, target));
    }
  }
  function showTransform(input: TransformInput) {
    clearPluginCopyBanner(false);
    setTransform(input);
    openModal('transform');
  }
  const onSelection = useEffectEvent(
    async (payload: TranslateSelectionEvent, isLive: () => boolean) => {
      if (!payload.digest) return;
      const plugin =
        findTranslationPlugin(pluginsState.pluginsRef.current, payload.digest) ??
        findTranslationPlugin(await pluginsState.refresh(), payload.digest);
      if (!isLive() || !plugin) return;
      if (!payload.text?.trim()) {
        setToast({ message: t('translation_empty') });
        return;
      }
      if (
        modalRef.current ||
        pluginCopyPreviewRef.current ||
        batchLock.current ||
        remoteFileBusyRef.current
      ) {
        setToast({ message: t('translation_busy') });
        return;
      }
      showTransform({ kind: 'selection', text: payload.text, plugin });
    },
  );
  useEffect(() => {
    if (!appearance.native || settingsWindow) return;
    let live = true;
    let stop: (() => void) | undefined;
    void transformClient
      .onSelection((payload) => {
        if (live) void onSelection(payload, () => live);
      })
      .then((dispose) => {
        if (live) stop = dispose;
        else dispose();
      })
      .catch(() => {});
    return () => {
      live = false;
      stop?.();
    };
  }, [appearance.native, settingsWindow]);
  useEffect(() => {
    if (modal !== 'transform' || !transform || !isTranslationPlugin(transform.plugin)) return;
    if (!findTranslationPlugin(pluginsState.plugins, transform.plugin.digest)) {
      closeModal();
    }
  }, [pluginsState.plugins, modal, transform]);
  const handlePluginScreen = useEffectEvent((payload: { id: string; digest: string }) => {
    if (!appearance.native || settingsWindow) return;
    if (
      modalRef.current ||
      pluginCopyPreviewRef.current ||
      menuRef.current ||
      previewRef.current ||
      batchLock.current ||
      remoteFileBusyRef.current
    ) {
      setToast({ message: t('plugin_screen_blocked') });
      return;
    }
    void (async () => {
      let currentPlugins = pluginsState.pluginsRef.current;
      let plugin = currentPlugins.find((item) => item.manifest.id === payload.id);
      if (!plugin?.enabled || plugin.digest !== payload.digest) {
        currentPlugins = await pluginsState.refresh();
        plugin = currentPlugins.find((item) => item.manifest.id === payload.id);
      }
      if (
        modalRef.current ||
        pluginCopyPreviewRef.current ||
        menuRef.current ||
        previewRef.current ||
        batchLock.current ||
        remoteFileBusyRef.current
      ) {
        setToast({ message: t('plugin_screen_blocked') });
        return;
      }
      if (
        !plugin ||
        plugin.digest !== payload.digest ||
        !plugin.installed ||
        !plugin.enabled ||
        !supportsScreenShortcut(plugin)
      ) {
        setToast({ message: t('plugin_error_disabled') });
        return;
      }
      const action = primaryPluginAction(plugin);
      if (!action) return;
      startPluginRun(plugin, action, null);
    })();
  });
  useEffect(() => {
    if (!appearance.native || settingsWindow) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void pluginClient
      .onScreen((payload) => {
        if (!disposed) handlePluginScreen(payload);
      })
      .then((stop) => {
        if (disposed) stop();
        else unlisten = stop;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [appearance.native, settingsWindow]);
  useEffect(() => {
    const active = pluginCopyBannerRef.current;
    if (!active) return;
    if (!isPluginStillActive(pluginsState.plugins, active.pluginId, active.pluginDigest)) {
      expirePluginCopyBanner('plugin_error_disabled');
    }
  }, [pluginsState.plugins, pluginCopyBanner?.receipt.token]);
  useEffect(() => {
    if (!pluginCopyBanner) return;
    const remaining = pluginCopyBanner.createdAt + PLUGIN_COPY_TOKEN_TTL_MS - Date.now();
    if (remaining <= 0) {
      expirePluginCopyBanner('plugin_copy_expired');
      return;
    }
    const timer = setTimeout(() => {
      expirePluginCopyBanner('plugin_copy_expired');
    }, remaining);
    return () => clearTimeout(timer);
  }, [pluginCopyBanner?.receipt.token, pluginCopyBanner?.createdAt]);
  useEffect(() => {
    return () => {
      pluginRunGenRef.current++;
      pluginCopyOpGenRef.current++;
      const activeSession = pluginSessionRef.current;
      if (activeSession?.status === 'success') {
        dismissPluginToken(activeSession.result.token);
      }
      const activeCopy = pluginCopyBannerRef.current;
      if (activeCopy) {
        dismissPluginToken(activeCopy.receipt.token);
      }
    };
  }, []);
  function openModal(next: AppModal) {
    clearViPrefix();
    clearPendingTarget();
    if (next === 'settings' && appearance.native && !settingsWindow) {
      setMenu(null);
      void desktop.openSettings().catch((error) => setToast({ message: safeError(error).message }));
      return;
    }
    modalFocus.current = menu?.anchor ?? (document.activeElement as HTMLElement);
    setMenu(null);
    modalRef.current = next;
    setModal(next);
  }
  function canEditClip(clip: Clip | undefined): clip is Clip & { revision: string } {
    return !!(
      appearance.native &&
      ready &&
      !live.mutating &&
      !batchLock.current &&
      !copying.current &&
      !pendingTargetRef.current &&
      selectedClips.length <= 1 &&
      (view !== 'trash' || preview?.quickClip?.id === clip?.id) &&
      clip &&
      !clip.deleted &&
      clip.type !== 'image' &&
      clip.revision
    );
  }
  function openClipEditor(clip: Clip | undefined) {
    if (!canEditClip(clip)) return;
    setEditingClip({ id: clip.id, expectedRevision: clip.revision });
    openModal('edit');
  }
  function openCollectionEditor(collection: CollectionItem | null) {
    setEditingCollection(collection);
    setCollectionName(collection?.name ?? '');
    setCollectionError('');
    openModal('collection');
  }
  function openNoteEditor(clip: Clip) {
    setNoteClip(clip);
    setNoteDraft(clip.note ?? '');
    setNoteError('');
    openModal('note');
  }
  async function saveNote(override?: string | null) {
    if (!noteClip || (appearance.native && (live.mutating || !noteClip.revision))) return;
    const raw = override === undefined ? noteDraft : (override ?? '');
    const normalized = raw.replace(/\r\n?/g, '\n').trim();
    const nextNote = normalized ? normalized : null;
    setNoteError('');
    if (!appearance.native) {
      changeClip(noteClip.id, { note: nextNote ?? undefined });
      closeModal();
      setToast({ message: t(nextNote ? 'note_saved' : 'note_cleared') });
      return;
    }
    try {
      const changed = await live.updateNote({
        id: noteClip.id,
        expectedRevision: noteClip.revision!,
        note: nextNote,
      });
      updateQuickPreview(noteClip, { revision: changed.revision, note: changed.note ?? undefined });
      closeModal();
      setToast({ message: t(nextNote ? 'note_saved' : 'note_cleared') });
    } catch (error) {
      setNoteError(safeError(error).message);
    }
  }
  function collectionActions(collection: CollectionItem, current = false) {
    return (
      <>
        <button
          role="menuitem"
          data-testid="rename-collection"
          disabled={live.mutating}
          onClick={() => openCollectionEditor(collection)}
        >
          <Icon name="folder" size={15} />
          {t(current ? 'rename_current_collection' : 'rename_collection')}
        </button>
        <button
          role="menuitem"
          data-testid="delete-collection"
          className="destructive"
          disabled={live.mutating}
          onClick={() => {
            setEditingCollection(collection);
            setCollectionError('');
            openModal('delete-collection');
          }}
        >
          <Icon name="trash" size={15} />
          {t(current ? 'delete_current_collection' : 'delete_collection')}
        </button>
      </>
    );
  }
  async function saveCollection(event: FormEvent) {
    event.preventDefault();
    if (live.mutating) return;
    setCollectionError('');
    try {
      const saved = editingCollection
        ? await live.renameCollection({
            id: editingCollection.id,
            expectedRevision: editingCollection.revision,
            name: collectionName,
          })
        : await live.createCollection(collectionName);
      if (!editingCollection) {
        setView(`collection:${saved.id}`);
        setQuery('');
        setType('all');
        setRegex(false);
      }
      closeModal();
      setToast({ message: editingCollection ? t('collection_renamed') : t('collection_created') });
    } catch (error) {
      setCollectionError(safeError(error).message);
    }
  }
  async function deleteCollection() {
    if (!editingCollection || live.mutating) return;
    setCollectionError('');
    try {
      const count = await live.deleteCollection({
        id: editingCollection.id,
        expectedRevision: editingCollection.revision,
      });
      if (editingCollection.id === nativeCollectionId) {
        clearFilters();
        setPreview(null);
      }
      closeModal();
      setToast({ message: t('collection_deleted_records', { 0: count }) });
    } catch (error) {
      setCollectionError(safeError(error).message);
    }
  }
  function openTransfer(clip: Clip, mode: TransferMode, single = false) {
    if (batchLock.current || clip.deleted) return;
    const clips =
      !single && selectedClips.some((item) => item.id === clip.id) ? selectedClips : [clip];
    setTransfer({ clips, mode, completed: 0 });
    setTransferTarget(
      live.collections.find(
        (item) => mode === 'copy' || clips.some((clip) => clip.collectionId !== item.id),
      )?.id ?? '',
    );
    setTransferError('');
    setTransferUnknown(false);
    openModal('transfer');
  }
  async function saveTransfer(event: FormEvent) {
    event.preventDefault();
    if (!transfer || live.mutating || transferUnknown) return;
    const destination = transferTarget || null;
    const targets = transfer.clips.filter(
      (clip) => transfer.mode === 'copy' || (clip.collectionId ?? null) !== destination,
    );
    if (!targets.length || targets.some((clip) => !clip.revision)) return;
    setTransferError('');
    try {
      const clips = targets.map((clip) => ({ id: clip.id, expectedRevision: clip.revision! }));
      const request = { collectionId: destination, mode: transfer.mode };
      const outcome =
        clips.length === 1 && !transfer.completed
          ? { completed: [await live.transferClip({ ...request, ...clips[0]! })], failure: null }
          : await live.transferClips({ ...request, clips });
      if (outcome.failure) {
        const completed = transfer.completed + outcome.completed.length;
        setTransfer({ ...transfer, completed, clips: targets.slice(outcome.completed.length) });
        setTransferError(
          t('batch_partial', {
            0: completed,
            1: transfer.completed + targets.length,
            2: t(safeError(outcome.failure).message),
          }),
        );
        return;
      }
      if (transfer.mode === 'copy' || aiSearch) setSelectedId(outcome.completed[0]!.id);
      if (transfer.mode === 'copy' && !aiSearch) {
        setView(transferTarget ? `collection:${transferTarget}` : 'all');
        setQuery('');
        setType('all');
        setRegex(false);
      }
      setPreview(null);
      closeModal();
      setToast({
        message:
          transfer.clips.length > 1 || transfer.completed
            ? t(
                transfer.mode === 'copy'
                  ? 'batch_copied_to_collection'
                  : 'batch_moved_to_collection',
                { 0: transfer.completed + outcome.completed.length },
              )
            : transfer.mode === 'copy'
              ? t('copied_to_collection')
              : transferTarget
                ? t('moved_to_collection')
                : t('removed_from_collection'),
      });
    } catch (error) {
      if (typeof error !== 'object' || error === null || !('code' in error)) {
        setTransferUnknown(true);
        setTransferError(t('transfer_outcome_unknown'));
      } else {
        setTransferError(safeError(error).message);
      }
    }
  }
  function clearFilters() {
    void tools.run('reset');
    setView('all');
    setType('all');
    setQuery('');
    setRegex(false);
  }
  function findRowMain(index: number, id: string) {
    const article = list.current?.querySelector<HTMLElement>(`[data-history-index="${index}"]`);
    if (!article || article.dataset.clipId !== id) return null;
    return article.querySelector<HTMLElement>('[data-row-main]');
  }
  function focusRowOrList(index: number, id: string, focusMode: PendingHistoryFocus) {
    if (focusMode !== 'row') return;
    const row = findRowMain(index, id);
    if (row) {
      pendingRowFocusRef.current = null;
      row.focus({ preventScroll: true });
      return;
    }
    pendingRowFocusRef.current = { index, id, scope: selectionScope };
    transferringToListRef.current = true;
    list.current?.focus({ preventScroll: true });
    transferringToListRef.current = false;
  }
  function navigateToIndex(
    rawIndex: number,
    {
      extend = false,
      focusMode = 'list',
    }: { extend?: boolean; focusMode?: PendingHistoryFocus } = {},
  ) {
    if (!ready || !total || batchLock.current) return;
    const nextIndex = clampHistoryIndex(rawIndex, total);
    if (nextIndex < 0) return;
    const next = itemsByPosition.get(nextIndex);
    if (next) {
      clearPendingTarget();
      viewport.current?.scrollToIndex(nextIndex);
      selectClip(next.id, extend);
      focusRowOrList(nextIndex, next.id, focusMode);
      return;
    }
    if (extend || !viMode) {
      viewport.current?.scrollToIndex(nextIndex);
      return;
    }
    const effectiveFocusMode: PendingHistoryFocus =
      focusMode === 'row' || pendingTargetRef.current?.focusMode === 'row' ? 'row' : focusMode;
    setPendingTarget({
      index: nextIndex,
      scope: selectionScope,
      snapshotKey: currentSnapshotKey,
      focusMode: effectiveFocusMode,
    });
    if (effectiveFocusMode === 'row' && document.activeElement !== list.current) {
      transferringToListRef.current = true;
      list.current?.focus({ preventScroll: true });
      transferringToListRef.current = false;
    }
    viewport.current?.scrollToIndex(nextIndex);
  }
  function aiAttachmentTargets(clip: Clip): Clip[] {
    if (selectedClips.length > 1 && selectedIds.has(clip.id)) {
      return appearance.native && selectionEntries.length <= AI_MAX_ATTACHED_CLIPS
        ? [...selectionEntries].sort((a, b) => a.index - b.index).map(({ clip }) => clip)
        : selectedClips;
    }
    return [clip];
  }
  function addClipToAi() {
    if (!menuAiAttachment || !ready || batchBusy) return;
    if (!menuAiAttachment.ok) {
      setToast({ message: describeAttachmentRejection(menuAiAttachment.reason, t) });
      return;
    }
    setAttachmentRequest(menuAiAttachment.clips);
    if (!aiOpenRef.current || rightTabRef.current !== 'ai' || !rightPanelOpenRef.current) {
      switchRightTab('ai');
    }
  }
  function closeAi() {
    clearViPrefix();
    clearPendingTarget();
    aiOpenRef.current = false;
    setAiOpen(false);
    setDetailSearch(undefined);
    setRightPanelOpen(false);
    setRightTab('detail');
    setAttachmentRequest(null);
    setPreview(null);
    requestAnimationFrame(() => {
      if (searchVisible && !viMode) search.current?.focus({ preventScroll: true });
      else list.current?.focus({ preventScroll: true });
    });
  }
  function toggleAi() {
    if (!aiSettings?.enabled) return;
    if (rightPanelOpenRef.current && rightTabRef.current === 'ai' && aiOpenRef.current) {
      closeAi();
      return;
    }
    switchRightTab('ai');
  }
  function switchFromAiToSearch() {
    clearViPrefix();
    clearPendingTarget();
    if (aiOpenRef.current) closeAi();
    if (searchVisible) {
      requestAnimationFrame(() => search.current?.focus({ preventScroll: true }));
      return;
    }
    explicitSearchFocusRef.current = true;
    setSearchOverride(true);
  }
  function openAiSettings() {
    clearViPrefix();
    clearPendingTarget();
    if (appearance.native && !settingsWindow) {
      setMenu(null);
      void aiClient
        .openSettings()
        .catch((error) => setToast({ message: aiErrorMessageKey(error) }));
      return;
    }
    setSettingsPage('ai');
    openModal('settings');
  }
  async function saveAiResult(text: string) {
    if (!appearance.native || !text || live.mutating) return false;
    try {
      const id = await live.createText(text, nativeCollectionId);
      setSelectedId(id);
      return true;
    } catch (error) {
      setToast({ message: safeError(error).message });
      return false;
    }
  }
  function toggleSearch() {
    if (hideSearchForAi) {
      switchFromAiToSearch();
      return;
    }
    clearViPrefix();
    clearPendingTarget();
    if (narrowOverlayOpen && !searchVisible) {
      closeRightPanel();
    }
    if (searchVisible) {
      explicitSearchFocusRef.current = false;
      setQuery('');
    } else {
      explicitSearchFocusRef.current = true;
    }
    setSearchOverride(!searchVisible);
  }
  function openOrFocusSearch() {
    if (hideSearchForAi) {
      switchFromAiToSearch();
      return;
    }
    clearViPrefix();
    clearPendingTarget();
    if (searchVisible) {
      search.current?.focus({ preventScroll: true });
      return;
    }
    explicitSearchFocusRef.current = true;
    setSearchOverride(true);
  }

  useEffect(() => {
    if (prevShowSearchDefault.current !== appearance.showSearchByDefault) {
      prevShowSearchDefault.current = appearance.showSearchByDefault;
      setSearchOverride(null);
    }
  }, [appearance.showSearchByDefault]);
  useEffect(() => {
    if (!searchVisible) setQuery('');
    if (
      settingsWindow ||
      modalRef.current ||
      menuRef.current ||
      narrowOverlayOpen ||
      (aiOpenRef.current && rightTabRef.current === 'ai' && !explicitSearchFocusRef.current)
    )
      return;
    if (searchVisible) {
      if (explicitSearchFocusRef.current) {
        explicitSearchFocusRef.current = false;
        search.current?.focus({ preventScroll: true });
        return;
      }
      if (!desktopReady) return;
      if (viMode) {
        if (!isViHistoryFocusTarget(document.activeElement, list.current)) {
          list.current?.focus({ preventScroll: true });
        }
        return;
      }
      search.current?.focus({ preventScroll: true });
      return;
    }
    list.current?.focus({ preventScroll: true });
  }, [searchVisible, settingsWindow, desktopReady, viMode]);
  const [pendingQuick, setPendingQuick] = useState<QuickPasteOpen | null>(null);
  const onQuickRequest = useEffectEvent((request: QuickPasteOpen) => {
    if (modalRef.current || tools.panel || batchLock.current) {
      setToast({ message: t('quick_paste_unavailable') });
      return;
    }
    clearPendingTarget();
    setMenu(null);
    setPreview(null);
    setPendingQuick(null);
    if (request.intent === 'edit') {
      setEditingClip(request.clip);
      openModal('edit');
      modalFocus.current = list.current;
      return;
    }
    clearFilters();
    setDetailSearch(undefined);
    setAiPreview(null);
    clearSelection();
    if (request.intent === 'actions' && narrowOverlayOpen) closeRightPanel();
    setPendingQuick(request);
  });
  // A slot's order can differ from the main list, particularly after searching.
  // Never dispatch an action solely by position or on a replacement revision.
  useEffect(() => {
    if (!pendingQuick) return;
    const { clip, intent, position } = pendingQuick;
    const fail = () => {
      setPendingQuick(null);
      setToast({ message: t('quick_paste_unavailable') });
    };
    if (
      modal ||
      menu ||
      result.error ||
      live.moreError ||
      position === null ||
      view !== 'all' ||
      type !== 'all' ||
      query ||
      batchBusy
    ) {
      fail();
      return;
    }
    if (!ready || result.pending) return;
    const index = positions.get(clip.id) ?? position;
    if (index >= total) {
      fail();
      return;
    }
    const target = itemsByPosition.get(index);
    if (target && (target.id !== clip.id || target.revision !== clip.expectedRevision)) {
      fail();
      return;
    }
    viewport.current?.scrollToIndex(index);
    if (!target) return;
    setPendingQuick(null);
    selectClip(target.id);
    if (intent === 'detail') {
      openPreview(target);
    } else if (intent === 'ai') {
      const attachment = evaluateAttachableClips([target], 'all', true);
      if (!aiSettings?.enabled || !attachment.ok) {
        fail();
        return;
      }
      setAttachmentRequest(attachment.clips);
      switchRightTab('ai');
    } else if (intent === 'actions') {
      requestAnimationFrame(() => {
        const rowMain = findRowMain(index, target.id);
        const row = rowMain?.closest<HTMLElement>('.clip-row');
        const trigger = row?.querySelector<HTMLElement>('.row-more') ?? rowMain ?? row;
        if (trigger && !modalRef.current) openMenu(trigger, target, undefined, 'row');
        else fail();
      });
    }
  });

  useEffect(() => {
    if (!appearance.native || settingsWindow) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    const consumePendingEdit = () => {
      void takePendingQuickPasteEdit().then(
        (pending) => {
          if (disposed || !pending) return;
          onQuickRequest(pending);
        },
        () => {
          if (!disposed) setToast({ message: t('quick_paste_unavailable') });
        },
      );
    };
    void onQuickPasteEditRequested(consumePendingEdit).then(
      (stop) => {
        if (disposed) stop();
        else {
          unlisten = stop;
          consumePendingEdit();
        }
      },
      () => consumePendingEdit(),
    );
    window.addEventListener('focus', consumePendingEdit);
    return () => {
      disposed = true;
      window.removeEventListener('focus', consumePendingEdit);
      unlisten?.();
    };
  }, [appearance.native, settingsWindow]);

  function runRecordAction(clip: Clip, action: RecordAction, quick = false) {
    if (!clip.revision) return;
    const version = { id: clip.id, expectedRevision: clip.revision };
    const excerpt = clip.content || clip.title;
    setMenu(null);
    switch (action.kind) {
      case 'preview':
        if (quick) {
          setDetailSearch(undefined);
          setRightTab('detail');
          setRightPanelOpen(true);
          setPreview({ id: clip.id, focus: list.current, focusPanel: true, quickClip: clip });
        } else openPreview(clip);
        return;
      case 'edit':
        if (quick) {
          setEditingClip(version);
          openModal('edit');
        } else openClipEditor(clip);
        return;
      case 'translate': {
        const plugin = findTranslationPlugin(pluginsState.plugins);
        if (!plugin) setToast({ message: t('plugin_error_changed') });
        else showTransform({ kind: 'plugin', plugin, clip: version, excerpt });
        return;
      }
      case 'note':
        openNoteEditor(clip);
        return;
      case 'pin':
        void togglePin(clip, quick);
        return;
      case 'delete':
        void deleteNativeClip(clip, quick);
        return;
      case 'move':
      case 'copyToCollection':
        openTransfer(clip, action.kind === 'move' ? 'move' : 'copy', quick);
        return;
      case 'upload':
      case 'download':
        setRemoteFileBusy(true);
        void transferRemoteFile(version, action.kind === 'upload', setToast).finally(() =>
          setRemoteFileBusy(false),
        );
        return;
      case 'plugin': {
        const entry = enabledPluginActionsForClip(pluginsState.plugins, clip).find(
          ({ plugin, action: command }) =>
            plugin.manifest.id === action.plugin &&
            plugin.digest === action.digest &&
            command.id === action.action,
        );
        if (!entry) {
          setToast({ message: t('plugin_error_changed') });
        } else {
          runItemPlugin(clip, entry.plugin, entry.action, quick);
        }
        return;
      }
    }
  }

  const handleQuickPasteAction = useEffectEvent(({ item, action }: PendingQuickPasteAction) => {
    if (
      modalRef.current ||
      tools.panel ||
      batchLock.current ||
      live.mutating ||
      remoteFileBusyRef.current ||
      pluginCopyPreviewRef.current
    ) {
      setToast({ message: t('quick_paste_unavailable') });
      return;
    }
    clearPendingTarget();
    setPendingQuick(null);
    clearSelection();
    setPreview(null);
    runRecordAction(historyClip(item), action, true);
    modalFocus.current = list.current;
  });
  useEffect(() => {
    if (!appearance.native || settingsWindow) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    const consumePendingAction = () => {
      void takePendingQuickPasteAction().then(
        (pending) => {
          if (disposed || !pending) return;
          handleQuickPasteAction(pending);
        },
        () => {
          if (!disposed) setToast({ message: t('quick_paste_unavailable') });
        },
      );
    };
    void onQuickPasteActionRequested(consumePendingAction).then(
      (stop) => {
        if (disposed) stop();
        else {
          unlisten = stop;
          consumePendingAction();
        }
      },
      () => consumePendingAction(),
    );
    window.addEventListener('focus', consumePendingAction);
    return () => {
      disposed = true;
      window.removeEventListener('focus', consumePendingAction);
      unlisten?.();
    };
  }, [appearance.native, settingsWindow]);

  useEffect(() => {
    if (!viMode || settingsWindow) return;
    const focusHistoryOnWake = () => {
      if (modalRef.current || menuRef.current || previewRef.current || aiOpenRef.current) return;
      const active = document.activeElement;
      if (isViHistoryFocusTarget(active, list.current)) {
        wasHiddenRef.current = false;
        return;
      }
      if (wasHiddenRef.current || active !== search.current || !searchQueryRef.current) {
        list.current?.focus({ preventScroll: true });
      }
      wasHiddenRef.current = false;
    };
    const onVisibilityChange = () => {
      if (document.visibilityState === 'hidden') {
        wasHiddenRef.current = true;
        clearViPrefix();
        clearPendingTarget();
      } else if (document.visibilityState === 'visible' && document.hasFocus()) {
        focusHistoryOnWake();
      }
    };
    window.addEventListener('focus', focusHistoryOnWake);
    document.addEventListener('visibilitychange', onVisibilityChange);
    return () => {
      window.removeEventListener('focus', focusHistoryOnWake);
      document.removeEventListener('visibilitychange', onVisibilityChange);
    };
  }, [viMode, settingsWindow]);
  useEffect(() => {
    clearViPrefix();
  }, [selectionScope, currentSnapshotKey, modal, menu, preview, settingsWindow, viMode]);
  useEffect(() => {
    if (!viMode) clearPendingTarget();
  }, [viMode]);
  useEffect(() => {
    const onBlur = () => {
      clearViPrefix();
      clearPendingTarget();
    };
    const onPointerDown = () => {
      clearViPrefix();
      clearPendingTarget();
    };
    const onCompositionStart = () => {
      clearViPrefix();
    };
    const onSelectionChange = () => {
      if (window.getSelection()?.isCollapsed === false) clearViPrefix();
    };
    const onFocusOut = (event: FocusEvent) => {
      if (transferringToListRef.current) return;
      if (
        !(event.target instanceof Node) ||
        !list.current ||
        (event.target !== list.current && !list.current.contains(event.target))
      )
        return;
      if (!isViHistoryFocusTarget(event.relatedTarget, list.current)) {
        clearViPrefix();
        clearPendingTarget();
      }
    };
    window.addEventListener('blur', onBlur);
    window.addEventListener('pointerdown', onPointerDown, true);
    document.addEventListener('compositionstart', onCompositionStart, true);
    document.addEventListener('selectionchange', onSelectionChange);
    document.addEventListener('focusout', onFocusOut);
    return () => {
      clearViPrefix();
      window.removeEventListener('blur', onBlur);
      window.removeEventListener('pointerdown', onPointerDown, true);
      document.removeEventListener('compositionstart', onCompositionStart, true);
      document.removeEventListener('selectionchange', onSelectionChange);
      document.removeEventListener('focusout', onFocusOut);
    };
  }, []);
  useEffect(() => {
    if (!pendingTarget || pendingTargetRef.current !== pendingTarget) return;
    const resolution = resolvePendingHistoryTarget(pendingTarget, {
      scope: selectionScope,
      snapshotKey: currentSnapshotKey,
      total,
      ready,
      blocked: !!(
        modal ||
        menu ||
        narrowOverlayOpen ||
        aiTrashActive ||
        settingsWindow ||
        live.mutating ||
        batchBusy
      ),
      failed: !!(result.error || live.moreError),
      itemsByPosition,
    });
    if (resolution.status === 'idle' || resolution.status === 'waiting') return;
    if (resolution.status === 'discard') {
      clearPendingTarget();
      return;
    }
    const active = document.activeElement;
    const hasExpectedFocus =
      resolution.focusMode === 'keep'
        ? active === search.current
        : active === list.current || (active instanceof Node && !!list.current?.contains(active));
    clearPendingTarget();
    if (!hasExpectedFocus) return;
    setSelectedId(resolution.clip.id);
    if (rightPanelOpenRef.current && rightTabRef.current === 'detail') {
      setPreview({ id: resolution.clip.id, focus: null, focusPanel: false });
    }
    anchorIndex.current = resolution.index;
    replaceSelection([{ clip: resolution.clip, index: resolution.index }]);
    viewport.current?.scrollToIndex(resolution.index);
    focusRowOrList(resolution.index, resolution.clip.id, resolution.focusMode);
  }, [
    pendingTarget,
    selectionScope,
    currentSnapshotKey,
    total,
    ready,
    modal,
    menu,
    narrowOverlayOpen,
    aiTrashActive,
    settingsWindow,
    live.mutating,
    batchBusy,
    result.error,
    live.moreError,
    itemsByPosition,
  ]);
  useEffect(() => {
    if (!pendingRemoval) return;
    if (
      pendingRemoval.query !== selectionQuery ||
      result.error ||
      live.moreError ||
      modal ||
      menu ||
      narrowOverlayOpen ||
      aiTrashActive ||
      settingsWindow ||
      (document.activeElement !== list.current && document.activeElement !== document.body)
    ) {
      setPendingRemoval(null);
      return;
    }
    if (!pendingRemoval.confirmed || !ready || searching || batchBusy) return;
    if (!total) {
      clearSelection();
      setSelectedId('');
      list.current?.focus({ preventScroll: true });
      return;
    }
    const index =
      (pendingRemoval.id ? positions.get(pendingRemoval.id) : undefined) ??
      clampHistoryIndex(pendingRemoval.index, total);
    if (!itemsByPosition.has(index)) {
      viewport.current?.scrollToIndex(index);
      return;
    }
    navigateToIndex(index, { focusMode: 'row' });
  });
  useEffect(() => {
    const wanted = pendingRowFocusRef.current;
    if (!wanted) return;
    if (
      wanted.scope !== selectionScope ||
      modal ||
      menu ||
      narrowOverlayOpen ||
      aiTrashActive ||
      settingsWindow
    ) {
      pendingRowFocusRef.current = null;
      return;
    }
    const active = document.activeElement;
    if (active !== list.current && !(active instanceof Node && list.current?.contains(active))) {
      pendingRowFocusRef.current = null;
      return;
    }
    const row = findRowMain(wanted.index, wanted.id);
    if (row) {
      pendingRowFocusRef.current = null;
      row.focus({ preventScroll: true });
    }
  });
  useEffect(() => {
    if (!toast || toast.persistent) return;
    const timer = setTimeout(() => setToast(null), toast.undo ? 6000 : 4000);
    return () => clearTimeout(timer);
  }, [toast]);
  useEffect(() => {
    if (
      preview &&
      !preview.quickClip &&
      !result.items.some((clip) => clip.id === preview.id) &&
      !result.pending
    ) {
      setPreview(null);
    }
    if ((menu?.clipId && (!ready || !menuClip)) || (menu?.collectionId && !menuCollection))
      setMenu(null);
  });
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (settingsWindow || tools.panel || event.defaultPrevented || menu) return;
      if (event.isComposing || event.keyCode === 229 || event.key === 'Process') {
        clearViPrefix();
        return;
      }
      const keys = appearance.native ? desktop.status?.keyboard.bindings : DEFAULT_KEYS;
      if (!keys) return;
      const inListMovement = (action: string) =>
        (action === 'up' || action === 'down') && event.target !== search.current && event.shiftKey;
      const is = (action: keyof typeof keys) =>
        matchesKey(
          inListMovement(action)
            ? {
                ...event,
                code: event.code,
                ctrlKey: event.ctrlKey,
                metaKey: event.metaKey,
                altKey: event.altKey,
                shiftKey: keys[action].shift,
                isComposing: event.isComposing,
                repeat: event.repeat,
              }
            : event,
          keys[action],
          modifier === '⌘',
          action === 'search' || action === 'up' || action === 'down',
        );
      const target = event.target;
      const inAiPanel = target instanceof Node && !!aiPanelRef.current?.contains(target);
      const inDetailPanel = target instanceof Node && !!detailPanelRef.current?.contains(target);
      const inAiEditable =
        inAiPanel &&
        (target instanceof HTMLTextAreaElement ||
          target instanceof HTMLInputElement ||
          target instanceof HTMLSelectElement);
      if (
        is('settings') &&
        !modal &&
        !modalRef.current &&
        !pluginCopyPreviewRef.current &&
        (!inAiEditable || keys.settings.primary || keys.settings.alt)
      ) {
        clearViPrefix();
        clearPendingTarget();
        event.preventDefault();
        openModal('settings');
        return;
      }
      if (modal || modalRef.current || pluginCopyPreviewRef.current) {
        clearViPrefix();
        if (pluginCopyPreviewRef.current && !modal && !modalRef.current && event.key === 'Escape') {
          event.preventDefault();
          closePluginCopyPreview();
        }
        return;
      }
      if (event.key === 'Escape' && pluginCopyBannerRef.current) {
        clearViPrefix();
        clearPendingTarget();
        event.preventDefault();
        if (!event.repeat) {
          clearPluginCopyBanner();
        }
        return;
      }
      if (target instanceof Node && pluginCopyBannerElRef.current?.contains(target)) return;
      const dismissMatched =
        event.key === 'Escape' ||
        (is('dismiss') && (!inAiEditable || keys.dismiss.primary || keys.dismiss.alt));
      if (dismissMatched) {
        if (viMode && event.repeat) {
          event.preventDefault();
          return;
        }
        clearViPrefix();
        clearPendingTarget();
        if (inDetailPanel) {
          event.preventDefault();
          closeRightPanel();
        } else if (aiTabActive && (inAiPanel || aiTrashActive)) {
          event.preventDefault();
          closeAi();
        } else if (narrowOverlayOpen) {
          event.preventDefault();
          closeRightPanel();
        } else if (
          viMode &&
          event.target === search.current &&
          event.key === 'Escape' &&
          !event.ctrlKey &&
          !event.metaKey &&
          !event.altKey &&
          !event.shiftKey
        ) {
          event.preventDefault();
          list.current?.focus({ preventScroll: true });
        } else if (
          selectedClips.length > 1 ||
          (selectedClips.length === 1 &&
            !result.items.some((clip) => clip.id === selectedClips[0]!.id))
        ) {
          event.preventDefault();
          clearSelection();
        } else if (rightPanelOpenRef.current) {
          event.preventDefault();
          closeRightPanel();
        } else if (searchVisible) {
          event.preventDefault();
          toggleSearch();
        } else if (appearance.native) {
          event.preventDefault();
          void desktop.hide().catch((error) => setToast({ message: safeError(error).message }));
        }
        return;
      }
      const inList = isViHistoryFocusTarget(target, list.current);
      const mappedAction =
        historyKeymap &&
        !inDetailPanel &&
        !narrowOverlayOpen &&
        inList &&
        !event.ctrlKey &&
        !event.metaKey &&
        !event.altKey &&
        window.getSelection()?.isCollapsed !== false
          ? historyKeymap(event)
          : undefined;
      const isHistoryAction = (action: HistoryKeyAction) =>
        mappedAction !== undefined
          ? mappedAction === action
          : action === 'remove'
            ? matchesRemovalKey(event, keys, modifier === '⌘')
            : is(action);
      if (isHistoryAction('search') && (!inAiEditable || keys.search.primary || keys.search.alt)) {
        clearViPrefix();
        clearPendingTarget();
        event.preventDefault();
        if (!event.repeat) toggleSearch();
        return;
      }
      if (
        inAiPanel ||
        inDetailPanel ||
        narrowOverlayOpen ||
        aiTrashActive ||
        !(target instanceof HTMLElement)
      ) {
        clearViPrefix();
        return;
      }
      const withinList = target === list.current || !!list.current?.contains(target);
      if (
        view !== 'trash' &&
        event.shiftKey &&
        !event.altKey &&
        !event.ctrlKey &&
        !event.metaKey &&
        (target === search.current || withinList)
      ) {
        const index = quickPasteDigitSlot(event.code);
        if (index !== null) {
          clearViPrefix();
          event.preventDefault();
          if (pendingTargetRef.current) return;
          const clip = itemsByPosition.get(index);
          if (!event.repeat && ready && clip && !clip.deleted)
            void copyClip(clip, { paste: true, fallbackToCopy: true, numberedShortcut: true });
          return;
        }
      }
      if (
        withinList &&
        event.code === 'KeyC' &&
        !event.altKey &&
        !event.shiftKey &&
        (modifier === '⌘' ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey)
      ) {
        clearViPrefix();
        // Let the system copy an explicit text selection, and keep input editing native.
        if (window.getSelection()?.isCollapsed === false) return;
        if (pendingTargetRef.current) {
          event.preventDefault();
          return;
        }
        if (selectedClips.length && view !== 'trash') {
          event.preventDefault();
          if (!event.repeat) void copySelected();
        }
        return;
      }
      if (inList && isHistoryAction('remove') && view !== 'trash') {
        clearViPrefix();
        event.preventDefault();
        if (pendingTargetRef.current) return;
        if (!event.repeat) void removeSelected();
        return;
      }
      if (target !== search.current && !inList) {
        clearViPrefix();
        return;
      }
      // Option/Alt character entry in the search field keeps its native editing behavior.
      if (
        target === search.current &&
        event.altKey &&
        !event.ctrlKey &&
        !event.metaKey &&
        /^(Key|Digit|Comma|Period|Slash)/.test(event.code)
      )
        return;
      if (inList && (event.ctrlKey || event.metaKey) && !event.altKey && event.code === 'KeyA') {
        clearViPrefix();
        event.preventDefault();
        if (pendingTargetRef.current) return;
        if (ready && !batchLock.current) {
          if (canExclude) {
            if (!searching && total) selectResultRange(0, total - 1);
          } else replaceSelection([...itemsByPosition].map(([index, clip]) => ({ clip, index })));
        }
        return;
      }
      const focusedRow = inList && target !== list.current;
      const focusedId = focusedRow
        ? target.closest('[data-clip-id]')?.getAttribute('data-clip-id')
        : null;
      const focusedPosition = focusedId ? positions.get(focusedId) : undefined;
      const selectedPosition = selected ? positions.get(selected.id) : undefined;
      const stepIndex = (direction: 1 | -1) => {
        if (pendingTargetRef.current) return pendingTargetRef.current.index + direction;
        const position = focusedPosition ?? selectedPosition;
        return position !== undefined &&
          (target === search.current || viewport.current?.isRendered(position))
          ? position + direction
          : (viewport.current?.firstVisible() ?? 0);
      };
      if (isHistoryAction('down') || isHistoryAction('up')) {
        clearViPrefix();
        if (!ready || !total) return;
        event.preventDefault();
        const direction = isHistoryAction('down') ? 1 : -1;
        navigateToIndex(stepIndex(direction), {
          extend: event.shiftKey,
          focusMode: !inList ? 'keep' : target !== list.current ? 'row' : 'list',
        });
        return;
      }
      if (
        appearance.native &&
        event.shiftKey &&
        event.key === 'Enter' &&
        !event.ctrlKey &&
        !event.altKey &&
        !event.metaKey &&
        view !== 'trash' &&
        selectedClips.length <= 1
      ) {
        const clip =
          focusedPosition === undefined ? selected : itemsByPosition.get(focusedPosition);
        if (clip && !clip.deleted && (clip.type === 'text' || clip.type === 'link')) {
          event.preventDefault();
          if (!event.repeat && ready && !pendingTargetRef.current)
            void tools.run('plain', undefined, clip);
          return;
        }
      }
      if (isHistoryAction('copy')) {
        clearViPrefix();
        event.preventDefault();
        if (pendingTargetRef.current) return;
        if (!event.repeat && ready && selected) {
          if (selectedClips.length && view === 'trash') void removeSelected();
          else if (selectedClips.length === 1) void copySelected(true, true);
          else if (selectedClips.length) void copySelected();
          else if (target === search.current && !selected.deleted) void copyClip(selected);
        }
        return;
      }
      if (isHistoryAction('preview') && inList) {
        clearViPrefix();
        event.preventDefault();
        if (pendingTargetRef.current) return;
        if (!event.repeat && ready && selectedClips.length === 1) openPreview(selectedClips[0]!);
        return;
      }
      if (
        appearance.native &&
        inList &&
        (!aiTabActiveRef.current || aiSearch) &&
        window.getSelection()?.isCollapsed !== false
      ) {
        const matchedPlugin = matchPluginItemShortcut(
          event,
          pluginsState.pluginsRef.current,
          modifier === '⌘',
        );
        if (matchedPlugin) {
          clearViPrefix();
          event.preventDefault();
          if (
            event.repeat ||
            pendingTargetRef.current ||
            !ready ||
            live.pending ||
            live.mutating ||
            batchLock.current
          ) {
            return;
          }
          const singleClip =
            view !== 'trash' && selectedClips.length === 1 ? selectedClips[0] : undefined;
          const action = primaryPluginAction(matchedPlugin);
          const expectedInput = action
            ? actionInputFor(matchedPlugin, action)
            : matchedPlugin.manifest.input;
          if (
            !singleClip ||
            singleClip.deleted ||
            !singleClip.revision ||
            !action ||
            !clipMatchesInput(singleClip.type, expectedInput)
          ) {
            setToast({
              message: t(pluginSelectClipMessageKey(expectedInput)),
            });
            return;
          }
          if (isTranslationPlugin(matchedPlugin)) {
            runItemPlugin(singleClip, matchedPlugin, action);
            return;
          }
          startPluginRun(matchedPlugin, action, {
            id: singleClip.id,
            expectedRevision: singleClip.revision,
          });
          return;
        }
      }
      if (
        !viMode &&
        appearance.native &&
        inList &&
        !aiSearch &&
        !event.ctrlKey &&
        !event.metaKey &&
        !event.altKey &&
        !event.defaultPrevented &&
        event.key.length === 1 &&
        event.key.trim()
      ) {
        event.preventDefault();
        openOrFocusSearch();
        setQuery((q) => (searchVisible ? q : '') + event.key);
        return;
      }
      if (!viMode) return;
      if (
        !inList ||
        event.ctrlKey ||
        event.metaKey ||
        event.altKey ||
        window.getSelection()?.isCollapsed === false
      ) {
        clearViPrefix();
        return;
      }
      const decoded = decodeViHistoryKey(viPrefixRef.current, event, performance.now());
      viPrefixRef.current = decoded.state;
      if (decoded.consumed) event.preventDefault();
      if (!decoded.action) return;
      if (decoded.action === 'search') {
        openOrFocusSearch();
        return;
      }
      if (decoded.action === 'down' || decoded.action === 'up') {
        navigateToIndex(stepIndex(decoded.action === 'down' ? 1 : -1), {
          focusMode: target !== list.current ? 'row' : 'list',
        });
        return;
      }
      if (decoded.action === 'top') {
        navigateToIndex(0, { focusMode: target !== list.current ? 'row' : 'list' });
        return;
      }
      if (decoded.action === 'bottom') {
        if (live.partial) return;
        navigateToIndex(total - 1, { focusMode: target !== list.current ? 'row' : 'list' });
        return;
      }
      if (
        pendingTargetRef.current ||
        !ready ||
        live.pending ||
        live.mutating ||
        batchLock.current ||
        copying.current ||
        view === 'trash'
      )
        return;
      if (selectedClips.length > 1) {
        if (decoded.action === 'yank') void copySelected();
        return;
      }
      const explicitlySelected = selectedClips[0];
      const current = focusedRow
        ? focusedPosition === undefined
          ? undefined
          : itemsByPosition.get(focusedPosition)
        : (explicitlySelected ??
          (selectedPosition !== undefined && viewport.current?.isRendered(selectedPosition)
            ? selected
            : undefined));
      if (!current || current.deleted) return;
      switch (decoded.action) {
        case 'yank':
          void copyClip(current);
          break;
        case 'paste':
          void copyClip(current, { paste: true, fallbackToCopy: true });
          break;
        case 'delete':
          if (explicitlySelected?.id === current.id) void removeSelected();
          break;
        case 'edit':
          openClipEditor(current);
          break;
      }
    };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  });

  function createClip(event: FormEvent) {
    event.preventDefault();
    if (!newContent) return;
    if (appearance.native) {
      void (async () => {
        try {
          const id = await live.createText(newContent, nativeCollectionId);
          setSelectedId(id);
          if (!nativeCollectionId) setView('all');
          setQuery('');
          setType('all');
          setRegex(false);
          setNewContent('');
          closeModal();
          setToast({ message: t('text_saved') });
        } catch (error) {
          setToast({ message: safeError(error).message });
        }
      })();
      return;
    }
    const clip: Clip = {
      id: `preview-${Date.now()}`,
      type: 'text',
      title: newTitle.trim(),
      content: newContent,
      source: t('manually_created'),
      time: formatHistoryTime(Date.now()),
      day: 'today',
      savedAt: String(Date.now()),
      pinned: false,
      collection: ['work', 'inspiration', 'later'].includes(view) ? (view as Collection) : null,
    };
    setClips((current) => [clip, ...current]);
    setSelectedId(clip.id);
    setView('all');
    setType('all');
    setQuery('');
    setOldest(false);
    setNewTitle('');
    setNewContent('');
    setModal(null);
    setToast({ message: t('sample_added_reloading_will_reset_it') });
    requestAnimationFrame(() => {
      if (list.current) {
        list.current.scrollTop = 0;
        list.current.focus();
      }
    });
  }
  async function saveDesktop(
    update: Partial<
      Pick<
        import('./generated/contracts').UpdateDesktopPreferences,
        'closeToTray' | 'autoHide' | 'shortcut' | 'nativeTitlebar'
      >
    >,
  ) {
    if (!desktop.status) return;
    const p = desktop.status.preferences;
    try {
      await desktop.save({
        closeToTray: p.closeToTray,
        autoHide: p.autoHide,
        nativeTitlebar: p.nativeTitlebar,
        shortcut: p.shortcut,
        expectedRevision: p.revision,
        ...update,
      });
      setToast({ message: t('desktop_settings_saved') });
    } catch (error) {
      const message = safeError(error).message;
      setToast({ message });
      return message;
    }
  }
  async function chooseTheme(theme: Theme) {
    if (await appearance.saveTheme(theme))
      setToast({
        message: appearance.native ? t('appearance_saved') : t('preview_appearance_updated'),
      });
  }
  async function chooseLanguage(language: Language) {
    if (await appearance.saveLanguage(language)) setToast(null);
  }
  async function windowAction(action: () => Promise<unknown>) {
    try {
      await action();
    } catch (error) {
      setToast({ message: safeError(error).message });
    }
  }

  const captureLabel = !appearance.native
    ? t('browser_demo_capture_requires_the_desktop_app')
    : !live.status
      ? t('connecting_to_capture_service')
      : live.mutating
        ? t('saving')
        : waylandClipboardRestricted
          ? t('wayland_allow_import')
          : !live.status.available
            ? live.status.policy.enabled
              ? t('capture_unavailable_click_to_pause')
              : t('capture_service_unavailable')
            : live.status.policy.enabled
              ? t('capturing_click_to_pause')
              : t('paused_click_to_capture_future_copies');

  const captureShortLabel = !appearance.native
    ? t('browser_preview_badge')
    : !live.status
      ? t('connecting_to_capture_service')
      : live.mutating
        ? t('saving')
        : !live.status.available
          ? t('capture_service_unavailable')
          : live.status.policy.enabled
            ? t('monitoring_on')
            : t('monitoring_off');

  const currentViewLabel = aiSearch
    ? t('ai_local_results')
    : currentCollection
      ? currentCollection.name
      : t(viewTitles[view as View] ?? 'all_history');
  const historySummary = live.savingDeletions
    ? t('saving_history_changes')
    : showSearchProgress
      ? t('searching_2')
      : t('0_records', { 0: recordCount });

  const searchBox = (
    <div className={`search-box ${result.error ? 'has-error' : ''}`}>
      <Icon name="search" size={16} />
      <label className="sr-only" htmlFor="history-search">
        {t('search_history')}
      </label>
      <input
        ref={search}
        id="history-search"
        value={query}
        placeholder={t('search_history_2')}
        onChange={(event) => setQuery(event.target.value)}
        autoComplete="off"
        spellCheck={false}
        aria-invalid={!!result.error}
        aria-describedby={result.error ? 'search-error' : undefined}
      />
      {query && (
        <button
          type="button"
          className="search-clear-btn"
          aria-label={t('clear_search')}
          title={t('clear_search')}
          onClick={() => {
            setQuery('');
            search.current?.focus({ preventScroll: true });
          }}
        >
          <Icon name="close" size={12} />
        </button>
      )}
      <button
        type="button"
        className={`regex-toggle ${regex ? 'active' : ''}`}
        aria-label={t('regular_expression_search')}
        aria-pressed={regex}
        onClick={() => setRegex(!regex)}
      >
        .*
      </button>
      {appearance.native && !settingsWindow && (
        <button
          type="button"
          className={`ht-search-filter-btn ${tools.filtered ? 'is-active' : ''}`}
          data-testid="search-filters-button"
          aria-label={t('history_tools_search_filters')}
          title={t('history_tools_search_filters')}
          aria-pressed={tools.filtered}
          onClick={() => tools.open('search')}
        >
          <Icon name="sort" size={13} />
          <span>{t('history_tools_filters_short')}</span>
        </button>
      )}
    </div>
  );

  const titlebar = {
    onDrag: () => void windowAction(desktop.startDrag),
    onMinimize: () => void windowAction(desktop.minimize),
    onToggleMaximized: () => void windowAction(desktop.toggleMaximized),
  };

  // With custom decorations the toolbar lives outside the main content.
  const contentGuard = {
    inert: modal || tools.panel || settingsWindow ? true : undefined,
  };
  const toolbar = (
    <header
      className={customChrome ? 'uc-header' : 'uc-header uc-header--standalone'}
      {...(customChrome ? contentGuard : undefined)}
    >
      {!appearance.native && (
        <div className="uc-brand">
          <img
            className="window-titlebar-icon"
            src={appIcon}
            width={20}
            height={20}
            alt=""
            draggable={false}
          />
          <span className="uc-brand-name">UClip</span>
        </div>
      )}
      <div className="uc-header-left-tools">
        <button
          type="button"
          className={`uc-capture-btn ${live.status?.policy.enabled && live.status.available ? 'active' : ''} ${live.status && !live.status.available ? 'unavailable' : ''}`}
          disabled={
            !appearance.native ||
            !live.status ||
            live.mutating ||
            (!waylandClipboardRestricted && !live.status.available && !live.status.policy.enabled)
          }
          aria-pressed={appearance.native ? !!live.status?.policy.enabled : undefined}
          aria-label={`${historySummary} · ${captureLabel}`}
          title={captureLabel}
          onClick={() => void saveCapture(!live.status?.policy.enabled)}
        >
          <span className="uc-pulse-dot" aria-hidden="true" />
          <span className="uc-capture-label">{captureShortLabel}</span>
        </button>
        <button
          type="button"
          className="uc-icon-btn"
          aria-label={t('collections_sidebar')}
          title={t('collections_sidebar')}
          aria-expanded={sidebarVisible}
          aria-controls={sidebarVisible ? 'collection-sidebar' : undefined}
          onClick={toggleLeftSidebar}
        >
          <Icon name="panel-left" size={15} />
        </button>
      </div>
      {customChrome && <div className="window-titlebar-spacer" title={t('drag_window')} />}
      <div className="uc-header-controls">
        <div className="uc-header-group">
          <button
            type="button"
            className={`uc-icon-btn search-toggle ${filtersActive || (hideSearchForAi && searchVisible && !!searchQuery) ? 'has-filters' : ''}`}
            aria-label={searchToggleLabel}
            aria-controls="history-search-panel"
            aria-expanded={searchVisible && !hideSearchForAi}
            title={`${searchToggleLabel} (${formatKey(activeKeys.search, modifier)})`}
            onClick={toggleSearch}
          >
            <Icon name="search" size={15} />
          </button>
          {aiSettings?.enabled && (
            <button
              type="button"
              className={`uc-icon-btn uc-ai-entry-btn ai-toggle ${aiTabActive ? 'is-active' : ''}`}
              data-testid="footer-ai"
              aria-label={t('ai_toggle')}
              aria-controls="right-inspector-panel"
              aria-expanded={aiTabActive}
              title={t('ai_assistant')}
              onClick={toggleAi}
            >
              <Icon name="sparkles" size={14} />
              <span>AI</span>
            </button>
          )}
          <button
            type="button"
            className={`uc-icon-btn ${detailTabActive ? 'is-active' : ''}`}
            aria-label={t('toggle_inspector_panel')}
            title={t('inspector_panel')}
            aria-controls="right-inspector-panel"
            aria-expanded={rightPanelOpen}
            onClick={toggleRightPanel}
          >
            <Icon name="panel-right" size={15} />
          </button>
        </div>

        <span className="uc-header-sep" aria-hidden="true" />

        <div className="uc-header-group">
          <button
            type="button"
            className="uc-icon-btn"
            aria-label={appearance.dark ? t('switch_to_light_theme') : t('switch_to_dark_theme')}
            title={appearance.dark ? t('switch_to_light_theme') : t('switch_to_dark_theme')}
            disabled={
              appearance.loading || appearance.saving || (appearance.native && !appearance.snapshot)
            }
            onClick={() => void chooseTheme(appearance.dark ? 'light' : 'dark')}
          >
            <Icon name={appearance.dark ? 'moon' : 'sun'} size={15} />
          </button>
          {appearance.native && (
            <button
              type="button"
              className="uc-icon-btn uc-pin-window-btn"
              aria-label={t('keep_window_visible')}
              title={
                waylandWindowFixed
                  ? t('wayland_window_behavior_fixed')
                  : desktop.status?.preferences.autoHide
                    ? t('hide_on_blur_click_to_keep_visible')
                    : t('window_fixed_click_to_hide_on_blur')
              }
              aria-pressed={keepWindowVisible}
              disabled={!desktop.status || desktop.busy || waylandWindowFixed}
              onClick={() => void saveDesktop({ autoHide: !desktop.status?.preferences.autoHide })}
            >
              <Icon name="pin" size={15} />
            </button>
          )}
          <button
            type="button"
            className="uc-icon-btn"
            aria-label={t('settings')}
            title={t('settings_0', { 0: formatKey(activeKeys.settings, modifier) })}
            data-testid="footer-settings"
            onClick={() => openModal('settings')}
          >
            <Icon name="settings" size={15} />
          </button>
          <button
            type="button"
            className="uc-icon-btn app-more"
            aria-label={t('more_options')}
            title={t('more_options')}
            aria-haspopup="menu"
            aria-expanded={!!menu && !menu.clipId && !menu.collectionId}
            onClick={(event) => openMenu(event.currentTarget)}
          >
            <Icon name="more" size={15} />
          </button>
        </div>
      </div>
    </header>
  );

  return (
    <>
      {customChrome && (
        <WindowTitlebar {...titlebar} onClose={() => void windowAction(desktop.close)}>
          {toolbar}
        </WindowTitlebar>
      )}
      {os === 'windows' && (
        <WindowResizeHandles os={os} onError={(message) => setToast({ message })} />
      )}
      <div className="app-shell" hidden={settingsWindow} {...contentGuard} data-testid="app-ready">
        {!customChrome && toolbar}

        <div
          className="topbar uc-search-bar"
          id="history-search-panel"
          hidden={!searchVisible || hideSearchForAi}
        >
          {searchBox}
          {searchVisible && !hideSearchForAi && (
            <div className="filter-bar">
              <div className="scope-control">
                <Icon
                  name={view === 'trash' ? 'trash' : view === 'pinned' ? 'pin' : 'history'}
                  size={14}
                />
                <FilterMenu
                  label={t('history_scope')}
                  value={view}
                  onChange={(value) => setView(value as AppView)}
                  options={scopeOptions}
                />
                <Icon name="chevron" size={12} />
              </div>
              <div className="type-control">
                <FilterMenu
                  label={t('content_type')}
                  value={type}
                  onChange={(value) => setType(value as ClipType | 'all')}
                  options={[
                    { value: 'all', label: t('all_types') },
                    ...Object.entries(typeNames).map(([key, label]) => ({
                      value: key,
                      label: t(label),
                      disabled: appearance.native && key === 'link',
                    })),
                  ]}
                />
                <Icon name="chevron" size={12} />
              </div>
              <button
                type="button"
                className="uc-icon-btn uc-search-close-btn"
                aria-label={t('close_search')}
                title={t('close_search')}
                onClick={toggleSearch}
              >
                <Icon name="close" size={14} />
              </button>
            </div>
          )}
        </div>

        {(statusError || waylandClipboardRestricted) && (
          <div className="service-error" role="alert" data-testid="service-error">
            <Icon name="info" size={16} />
            <span>
              {t('local_service_status')} {t(statusError || 'wayland_clipboard_unavailable')}
            </span>
            {waylandClipboardRestricted && !settingsWindow && (
              <button
                className="text-button"
                disabled={live.mutating || !live.status?.policy.enabled}
                onClick={() =>
                  void live
                    .importCurrentClipboard()
                    .then((saved) =>
                      setToast({ message: t(saved ? 'wayland_imported' : 'wayland_skipped') }),
                    )
                    .catch((error) => setToast({ message: safeError(error).message }))
                }
              >
                {t('wayland_read_current')}
              </button>
            )}
            <button
              className="text-button"
              onClick={() => {
                void appearance.refresh();
                void live.refresh();
              }}
            >
              {t('refresh_status')}
            </button>
          </div>
        )}
        <main
          ref={workspaceRef}
          className={`content-workspace ${sidebarVisible ? 'workspace-with-collections' : ''} ${aiVisible ? 'workspace-with-ai' : ''} ${rightPanelOpen ? 'workspace-with-right' : ''}`}
          data-left={sidebarVisible ? 'open' : 'closed'}
          data-right={rightPanelOpen ? 'open' : 'closed'}
          data-right-tab={rightTab}
          data-overlay={narrowOverlayOpen || undefined}
        >
          {sidebarVisible && (
            <nav
              ref={sidebarRef}
              id="collection-sidebar"
              aria-label={t('collections_sidebar')}
              className="collection-sidebar"
            >
              <div className="uc-rail-top">
                <span className="uc-rail-top-title">{t('navigation_and_filters')}</span>
                <button
                  type="button"
                  className="uc-panel-close-btn"
                  aria-label={t('close_sidebar')}
                  title={t('close_sidebar')}
                  onClick={() => setCollectionsOpen(false)}
                >
                  <Icon name="close" size={14} />
                </button>
              </div>
              <div className="uc-rail-section">
                {(['all', 'pinned', 'trash'] as const).map((viewId) => (
                  <button
                    key={viewId}
                    className="collection-sidebar-link"
                    type="button"
                    aria-current={view === viewId ? 'page' : undefined}
                    onClick={() => setView(viewId)}
                  >
                    <Icon
                      name={viewId === 'all' ? 'history' : viewId === 'trash' ? 'trash' : 'pin'}
                      size={15}
                    />
                    <span className="collection-sidebar-name">{t(viewTitles[viewId])}</span>
                  </button>
                ))}
              </div>
              <div className="uc-rail-section">
                <div className="collection-sidebar-heading">
                  <span>{t('content_type')}</span>
                </div>
                <div className="uc-type-grid">
                  <button
                    type="button"
                    className={`uc-type-chip is-full ${type === 'all' ? 'is-active' : ''}`}
                    aria-pressed={type === 'all'}
                    onClick={() => setType('all')}
                  >
                    <span>{t('all_types')}</span>
                  </button>
                  {(Object.entries(typeNames) as [ClipType, string][]).map(([key, label]) => (
                    <button
                      key={key}
                      type="button"
                      className={`uc-type-chip ${type === key ? 'is-active' : ''}`}
                      disabled={appearance.native && key === 'link'}
                      aria-pressed={type === key}
                      onClick={() => setType(key)}
                    >
                      <Icon name={key} size={13} />
                      <span>{t(label)}</span>
                    </button>
                  ))}
                </div>
              </div>
              <div className="uc-rail-section uc-rail-section--collections">
                <div className="collection-sidebar-heading">
                  <span>{t('collections')}</span>
                  {appearance.native && (
                    <button
                      className="icon-button collection-sidebar-action"
                      type="button"
                      aria-label={t('new_collection')}
                      title={t('new_collection')}
                      disabled={live.mutating}
                      onClick={() => openCollectionEditor(null)}
                    >
                      <Icon name="plus" size={14} />
                    </button>
                  )}
                </div>
                <div className="collection-sidebar-items">
                  {appearance.native
                    ? live.collections.map((collection) => {
                        const value = `collection:${collection.id}`;
                        const count = collectionCounts?.[collection.id];
                        return (
                          <div className="collection-sidebar-row" key={collection.id}>
                            <button
                              className="collection-sidebar-link"
                              type="button"
                              aria-current={view === value ? 'page' : undefined}
                              title={collection.name}
                              onClick={() => setView(value as AppView)}
                            >
                              <Icon name="folder" size={14} />
                              <span className="collection-sidebar-name">{collection.name}</span>
                              <span className="collection-sidebar-count" aria-hidden="true">
                                {count?.toLocaleString(getLocale()) ?? '…'}
                              </span>
                              {count !== undefined && (
                                <span className="sr-only">{t('0_records', { 0: count })}</span>
                              )}
                            </button>
                            <button
                              className="icon-button collection-sidebar-action"
                              type="button"
                              aria-label={t('collection_options_0', { 0: collection.name })}
                              title={t('collection_options_0', { 0: collection.name })}
                              aria-haspopup="menu"
                              aria-expanded={menu?.collectionId === collection.id}
                              disabled={live.mutating}
                              onClick={(event) =>
                                setMenu(
                                  menu?.anchor === event.currentTarget
                                    ? null
                                    : { anchor: event.currentTarget, collectionId: collection.id },
                                )
                              }
                            >
                              <Icon name="more" size={15} />
                            </button>
                          </div>
                        );
                      })
                    : (Object.entries(collectionNames) as [Collection, string][]).map(
                        ([key, label]) => (
                          <div className="collection-sidebar-row" key={key}>
                            <button
                              className="collection-sidebar-link"
                              type="button"
                              aria-current={view === key ? 'page' : undefined}
                              title={t(label)}
                              onClick={() => setView(key)}
                            >
                              <Icon name="folder" size={14} />
                              <span className="collection-sidebar-name">{t(label)}</span>
                            </button>
                          </div>
                        ),
                      )}
                </div>
              </div>
            </nav>
          )}
          {sidebarVisible && (
            <PanelResizer
              panel="collection-sidebar"
              side="left"
              label={t('collection_sidebar_width')}
              preferred={collectionWidth}
              getBounds={collectionSidebarWidthBounds}
              resolveWidth={resolveCollectionSidebarWidth}
              onChange={setCollectionWidth}
            />
          )}
          <section
            className="history-panel"
            inert={narrowOverlayOpen}
            hidden={aiTrashActive}
            data-multi-select={selectedClips.length > 1 ? 'true' : undefined}
            data-testid={aiSearch ? 'ai-search-results' : undefined}
            aria-label={t(aiSearch ? 'ai_local_results' : 'clipboard_history')}
            onClick={(event) => {
              const target = event.target as HTMLElement;
              if (target.closest('.clip-row, .ai-temp-preview, button, input, a')) return;
              clearSelection();
              list.current?.focus({ preventScroll: true });
            }}
          >
            {aiSearch && (
              <AiHistoryHeader
                result={aiSearch}
                total={live.hasSnapshot ? total : aiSearch.total}
                dismiss={() => {
                  clearPendingTarget();
                  setDetailSearch(undefined);
                  if (aiSearch === aiPreview) setAiPreview(null);
                  list.current?.focus({ preventScroll: true });
                }}
              />
            )}
            {aiTabActive && aiPreview?.kind === 'text' && (
              <div className="ai-temp-preview" data-testid="ai-processed-preview">
                <div className="ai-temp-preview-header">
                  <Icon name="robot" size={14} className="ai-target-icon" />
                  <strong>{t('ai_temp_preview_title')}</strong>
                  <span className="ai-temp-preview-badge">{t('ai_temp_preview_unsaved')}</span>
                  <button
                    type="button"
                    className="icon-button ai-header-button"
                    aria-label={t('ai_temp_preview_dismiss')}
                    title={t('ai_temp_preview_dismiss')}
                    onClick={() => setAiPreview(null)}
                  >
                    <Icon name="close" size={13} />
                  </button>
                </div>
                <pre className="ai-temp-preview-body">{aiPreview.text}</pre>
              </div>
            )}
            {canExclude && (excluded.length > 0 || selectedClips.length > 1) && (
              <SearchExclusionBar
                key={exclusionScope}
                excluded={excluded}
                selectedCount={selectedClips.length}
                busy={exclusionBusy}
                onUndo={undoExclusion}
                onRestore={restoreExcluded}
                onExcludeSelected={() => {
                  const first = selectedClips[0];
                  if (first) excludeFromResults(first);
                }}
              />
            )}
            <HistoryViewport
              listRef={list}
              viewportRef={viewport}
              resetKey={JSON.stringify([
                appearance.native ? live.displayedScope : selectionQuery,
                grid,
              ])}
              grid={grid}
              pending={searching}
              hidden={aiTrashActive}
              total={total}
              revision={live.viewportRevision}
              items={itemsByPosition}
              onRangeChange={appearance.native ? live.requestRange : undefined}
              onVisibleImages={appearance.native ? live.setVisibleImages : undefined}
              renderRow={(clip, index) => {
                const sourceIcon = metadata.icon(clip);
                const lineCount = metadata.lines(clip);
                const lineLabel =
                  lineCount === undefined
                    ? ''
                    : lineCount === 1
                      ? t('single_text_line')
                      : t('text_line_count', { 0: lineCount });
                const sourceName = clip.source === t('unknown_source') ? '' : clip.source.trim();
                const hostName = clip.sourceHost?.trim();
                const badgeKind = clip.language ? 'code' : clip.type;
                const badgeLabel = clip.language ?? t(typeNames[clip.type]);
                const clipCollectionLabel = clip.collectionId
                  ? (live.collections.find((item) => item.id === clip.collectionId)?.name ??
                    t('collection_unavailable'))
                  : !appearance.native && clip.collection
                    ? t(collectionNames[clip.collection])
                    : undefined;
                const rowActionVisibility = inlineRowActions(rowPreferences.display, {
                  deleted: clip.deleted,
                  multi: selectedClips.length > 1,
                });
                const rowPluginActions =
                  selectedClips.length <= 1 && rowPlugins.length
                    ? inlinePluginActionsForClip(rowPlugins, clip)
                    : [];
                const actionCount =
                  rowActionVisibility.count + Number(canExclude) + rowPluginActions.length;
                return (
                  <article
                    key={clip.id}
                    data-clip-id={clip.id}
                    data-history-index={index}
                    data-clip-type={clip.type}
                    data-clip-revision={clip.revision}
                    data-deleted={clip.deleted ? 'true' : undefined}
                    data-inline-actions={actionCount}
                    style={{ '--inline-action-count': actionCount } as CSSProperties}
                    className={`clip-row ${selectedIds.has(clip.id) ? 'selected' : ''} ${menu?.clipId === clip.id ? 'is-menu-open' : ''}`}
                    onContextMenu={(event) => {
                      event.preventDefault();
                      const anchor =
                        event.currentTarget.querySelector<HTMLElement>('.row-more') ??
                        event.currentTarget.querySelector<HTMLElement>('[data-row-main]') ??
                        event.currentTarget;
                      const hasPointer = event.clientX !== 0 || event.clientY !== 0;
                      openMenu(
                        anchor,
                        clip,
                        hasPointer ? { x: event.clientX, y: event.clientY } : undefined,
                        'row',
                      );
                    }}
                    onKeyDown={(event) => {
                      if (
                        (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10')) &&
                        !event.ctrlKey &&
                        !event.metaKey &&
                        !event.altKey
                      ) {
                        event.preventDefault();
                        event.stopPropagation();
                        const anchor =
                          event.currentTarget.querySelector<HTMLElement>('.row-more') ??
                          event.currentTarget.querySelector<HTMLElement>('[data-row-main]') ??
                          event.currentTarget;
                        openMenu(anchor, clip, undefined, 'row');
                      }
                    }}
                  >
                    <button
                      className="row-main"
                      data-row-main
                      draggable={
                        appearance.native &&
                        !clip.deleted &&
                        (clip.type === 'text' || clip.type === 'link')
                      }
                      onMouseDownCapture={(e) => tools.prepareDrag(e, clip)}
                      onMouseMove={(e) => tools.moveDrag(e, clip)}
                      onPointerCancel={tools.clearDrag}
                      onMouseUpCapture={tools.clearDrag}
                      onDragStart={(e) => tools.drag(e, clip)}
                      onDragEnd={tools.clearDrag}
                      aria-pressed={selectedIds.has(clip.id)}
                      aria-keyshortcuts={
                        !clip.deleted && index < 9 ? `Shift+${index + 1}` : undefined
                      }
                      aria-label={[
                        t('history_item_label', {
                          0: index + 1,
                          1: t(typeNames[clip.type]),
                          2:
                            clip.matchPreview?.slice(0, 60) ??
                            (clip.type === 'text'
                              ? clip.content.slice(0, 60)
                              : clip.type === 'image'
                                ? (clip.size ?? '')
                                : clip.title),
                        }),
                        clip.language,
                        lineLabel,
                        sourceName,
                        hostName,
                        clip.originalPosition &&
                          t('original_item_number', { 0: clip.originalPosition }),
                      ]
                        .filter(Boolean)
                        .join(' · ')}
                      onFocus={() => {
                        clearPendingTarget();
                        setSelectedId(clip.id);
                      }}
                      onClick={(event) => {
                        event.currentTarget.focus({ preventScroll: true });
                        selectClip(clip.id, event.shiftKey, event.ctrlKey || event.metaKey);
                      }}
                      onDoubleClick={(event) => {
                        if (
                          (!appearance.native || !clip.deleted) &&
                          !event.ctrlKey &&
                          !event.metaKey &&
                          !event.shiftKey
                        )
                          void copyClip(clip, { paste: true, fallbackToCopy: true });
                      }}
                    >
                      <span className="row-type-col" aria-hidden="true">
                        {rowPreferences.display.rowNumbers && (
                          <span
                            className="row-leading"
                            style={{ minInlineSize: `${Math.max(2, String(total).length)}ch` }}
                          >
                            <span className="row-numbers">
                              <span className="row-position">{index + 1}</span>
                              {clip.originalPosition !== undefined && (
                                <span
                                  className="original-position"
                                  title={t('original_item_number', { 0: clip.originalPosition })}
                                >
                                  #{clip.originalPosition}
                                </span>
                              )}
                            </span>
                          </span>
                        )}
                        <span
                          className={`row-type-badge row-type-badge--${badgeKind}`}
                          title={badgeLabel}
                        >
                          <Icon name={badgeKind} size={14} />
                        </span>
                      </span>

                      <span className="row-body-line">
                        {clip.type === 'image' &&
                          (clip.image ? (
                            <img
                              className="row-thumbnail"
                              draggable={false}
                              src={clip.image}
                              width={54}
                              height={38}
                              loading="lazy"
                              decoding="async"
                              alt=""
                            />
                          ) : (
                            <span
                              className="row-thumbnail row-thumbnail-placeholder"
                              aria-hidden="true"
                            >
                              <Icon name="image" size={18} />
                            </span>
                          ))}
                        <span className="row-body-stack">
                          {clip.customTitle && (
                            <span className="clip-custom-title" title={clip.customTitle}>
                              {clip.customTitle}
                            </span>
                          )}
                          <span
                            className={`clip-excerpt ${clip.matchPreview ? 'clip-excerpt--matched' : ''} ${clip.language ? 'clip-excerpt--code' : ''} ${clip.type === 'link' ? 'clip-excerpt--link' : ''}`}
                          >
                            {clip.matchPreview ? (
                              <Highlighted text={clip.matchPreview} ranges={clip.matchRanges} />
                            ) : clip.type === 'image' ? (
                              clip.size || clip.title || t('image')
                            ) : appearance.native ? (
                              <Highlighted
                                text={clip.type === 'file' ? clip.title : clip.content}
                                ranges={clip.matchRanges}
                              />
                            ) : clip.type === 'file' ? (
                              clip.title
                            ) : (
                              clip.content.replace(/\n\s*\n/g, '\n')
                            )}
                          </span>
                          {clip.tags && clip.tags.length > 0 && (
                            <span className="clip-tags" title={clip.tags.join(' · ')}>
                              {clip.tags.join(' · ')}
                            </span>
                          )}
                        </span>
                      </span>
                      <span className="row-footer">
                        <span
                          className="clip-row-meta"
                          title={[clip.time, lineLabel, sourceName, hostName]
                            .filter(Boolean)
                            .join(' · ')}
                        >
                          <span className="row-time">{clip.time}</span>
                          {lineLabel && <span className="row-line-count">{lineLabel}</span>}
                          {sourceName && (
                            <span className="row-meta-primary">
                              {sourceIcon && (
                                <img
                                  className="row-source-icon"
                                  alt=""
                                  src={sourceIcon}
                                  width={13}
                                  height={13}
                                />
                              )}
                              <span className="row-source-name">{sourceName}</span>
                            </span>
                          )}
                          {hostName && (
                            <span className="row-meta-host">
                              <Icon name="monitor" size={11} className="source-host-icon" />
                              <span className="source-host-name">{hostName}</span>
                            </span>
                          )}
                        </span>
                        {(clipCollectionLabel || clip.note || clip.pinned) && (
                          <span className="row-tags-line">
                            {clipCollectionLabel && (
                              <span className="clip-collection" title={clipCollectionLabel}>
                                {clipCollectionLabel}
                              </span>
                            )}
                            {clip.note && (
                              <span className="clip-note-badge" title={clip.note}>
                                <Icon name="note" size={11} />
                                <span>{clip.note.replace(/\s+/g, ' ')}</span>
                              </span>
                            )}
                            {clip.pinned && (
                              <span className="row-pinned-indicator">
                                <Icon name="pin" size={11} />
                                <span className="sr-only">{t('pinned')}</span>
                              </span>
                            )}
                          </span>
                        )}
                      </span>
                    </button>
                    <ClipRowActions
                      onExclude={canExclude ? () => excludeFromResults(clip) : undefined}
                      excludeCount={selectedIds.has(clip.id) ? selectedClips.length : 1}
                      pluginButtons={
                        rowPluginActions.length ? (
                          <RowPluginButtons
                            clip={clip}
                            actions={rowPluginActions}
                            locale={appearance.locale}
                            run={runItemPlugin}
                            disabled={!ready || batchBusy || live.mutating}
                          />
                        ) : null
                      }
                      pinned={clip.pinned}
                      deleted={clip.deleted}
                      expanded={menu?.clipId === clip.id}
                      label={t('more_actions_0', {
                        0: clip.title || clip.content.slice(0, 20),
                      })}
                      disabled={!ready || batchBusy || live.mutating}
                      deleteDisabled={!canRemoveRow || batchBusy}
                      singleDisabled={selectedClips.length > 1}
                      showCopy={rowPreferences.display.inlineCopy}
                      showPin={rowPreferences.display.inlinePin}
                      showDelete={rowPreferences.display.inlineDelete}
                      showMore={rowPreferences.display.inlineMore}
                      onCopy={() => void copyClip(clip)}
                      onPin={() => void togglePin(clip)}
                      onDelete={() => removeClip(clip)}
                      onMore={(anchor) => openMenu(anchor, clip, undefined, 'row')}
                    />
                  </article>
                );
              }}
            >
              {result.pending && !result.items.length && !live.hasSnapshot ? (
                <div className="empty-state history-searching" role="status">
                  <Icon name="search" size={24} />
                  <strong>{t('searching')}</strong>
                </div>
              ) : result.error ? (
                <div className="empty-state" role="alert" id="search-error">
                  <Icon name="info" size={24} />
                  <strong>{t('search_incomplete')}</strong>
                  <p>{t(result.error)}</p>
                  {regex && (
                    <button className="secondary-button" onClick={() => setRegex(false)}>
                      {t('use_plain_search')}
                    </button>
                  )}
                  {appearance.native && (
                    <button className="secondary-button" onClick={live.retryQuery}>
                      {t('retry_search')}
                    </button>
                  )}
                </div>
              ) : !result.items.length ? (
                <div className="empty-state">
                  <Icon name={view === 'trash' ? 'trash' : 'search'} size={26} />
                  <strong>
                    {view === 'trash' && !query && type === 'all' && !tools.filtered
                      ? t('trash_is_empty')
                      : aiSearch || query || type !== 'all' || tools.filtered
                        ? t('no_matching_records')
                        : t('no_history_yet')}
                  </strong>
                  {(query || view !== 'all' || type !== 'all' || tools.filtered) && (
                    <button className="text-button" onClick={clearFilters}>
                      {t('clear_filters')}
                    </button>
                  )}
                </div>
              ) : null}
            </HistoryViewport>
            {live.savingDeletions && (
              <span className="sr-only" role="status">
                {t('saving_history_changes')}
              </span>
            )}
            {live.loadingWindow && (
              <span className="sr-only" role="status">
                {t('loading_more_history')}
              </span>
            )}
            {!!total && (live.moreError || result.error) && (
              <div
                className="history-load-error"
                role="alert"
                id={result.error ? 'search-error' : undefined}
              >
                <span>{t(live.moreError || result.error)}</span>
                <button
                  className="text-button"
                  onClick={result.error ? live.retryQuery : live.retryMore}
                >
                  {t('retry_loading_history')}
                </button>
              </div>
            )}
          </section>
          {rightPanelOpen && !narrowOverlayOpen && <AiPanelResizer reservedWidth={sidebarWidth} />}
          {rightPanelOpen && (
            <div className="right-inspector-topbar" id="right-inspector-panel">
              <div
                className="uc-tablist"
                role="tablist"
                aria-label={t('inspector_views')}
                onKeyDown={(event) => {
                  if (!aiSettings?.enabled) return;
                  if (event.key === 'ArrowRight' || event.key === 'ArrowLeft') {
                    event.preventDefault();
                    event.stopPropagation();
                    const next = rightTab === 'detail' ? 'ai' : 'detail';
                    switchRightTab(next);
                    event.currentTarget
                      .querySelectorAll<HTMLButtonElement>('[role="tab"]')
                      [next === 'ai' ? 1 : 0]?.focus();
                  }
                }}
              >
                <button
                  type="button"
                  role="tab"
                  className="uc-tab-btn"
                  aria-selected={rightTab === 'detail'}
                  tabIndex={rightTab === 'detail' ? 0 : -1}
                  onClick={() => switchRightTab('detail')}
                >
                  <Icon name="detail" size={13} />
                  <span>{t('detail_tab')}</span>
                </button>
                {aiSettings?.enabled && (
                  <button
                    type="button"
                    role="tab"
                    className="uc-tab-btn"
                    aria-selected={rightTab === 'ai'}
                    tabIndex={rightTab === 'ai' ? 0 : -1}
                    onClick={() => switchRightTab('ai')}
                  >
                    <Icon name="sparkles" size={13} />
                    <span>{t('ai_assistant')}</span>
                  </button>
                )}
              </div>
              <button
                type="button"
                className="uc-panel-close-btn"
                aria-label={t('close_inspector_panel')}
                title={`${t('close_inspector_panel')} (Esc)`}
                onClick={closeRightPanel}
              >
                <Icon name="close" size={15} />
              </button>
            </div>
          )}
          {detailTabActive &&
            (previewClip ? (
              <ClipPreview
                embedded
                panelRef={detailPanelRef}
                autoFocus={!!preview?.focusPanel}
                deletedPreviewUnavailable={previewDeletedUnavailable}
                clip={previewClip}
                onBack={closeRightPanel}
                onCopy={() => void copyClip(previewClip)}
                onPin={() => void togglePin(previewClip)}
                onNote={() => openNoteEditor(previewClip)}
                onEdit={canEditClip(previewClip) ? () => openClipEditor(previewClip) : undefined}
                onDelete={!previewClip.deleted ? () => removeClip(previewClip) : undefined}
                pinDisabled={!ready || live.mutating}
                noteDisabled={!ready || live.mutating}
                editDisabled={!canEditClip(previewClip)}
                deleteDisabled={!ready || live.mutating || batchBusy}
                collectionName={
                  previewClip.collectionId
                    ? (live.collections.find((item) => item.id === previewClip.collectionId)
                        ?.name ?? t('collection_unavailable'))
                    : undefined
                }
                error={
                  appearance.native && !previewDeletedUnavailable ? t(live.detailError) : undefined
                }
                remoteFile={!menuClip || menuClip.id === previewClip.id ? remoteFile : undefined}
                onMore={(anchor) => openMenu(anchor, previewClip, undefined, 'detail')}
              />
            ) : (
              <section
                ref={detailPanelRef}
                className="detail-panel detail-panel--embedded detail-panel--empty"
                aria-label={t('content_preview')}
              >
                <div className="empty-state">
                  <Icon name="detail" size={24} />
                  <strong>{t('select_record_to_preview')}</strong>
                </div>
              </section>
            ))}
          {aiMounted && aiSettings?.enabled && (
            <Suspense fallback={null}>
              <AiAssistantBar
                visible={aiTabActive}
                exclusions={mask}
                settings={aiSettings}
                refreshSettings={refreshAiSettings}
                panelRef={aiPanelRef}
                attachmentRequest={attachmentRequest}
                thumbnails={live.thumbnails}
                onAttachmentHandled={() =>
                  setAttachmentRequest((current) =>
                    current === attachmentRequest ? null : current,
                  )
                }
                savingDisabled={live.mutating}
                preview={aiPreview}
                onPreviewChange={(next) => {
                  if (aiTabActiveRef.current && (next || aiSearchRef.current)) {
                    clearPendingTarget();
                    setPreview(null);
                    setMenu(null);
                  }
                  setAiPreview(next);
                }}
                onOpenSettings={openAiSettings}
                onSaveResult={saveAiResult}
                onNotify={(message) => setToast({ message })}
              />
            </Suspense>
          )}
          {ready &&
            !modal &&
            !menu &&
            !narrowOverlayOpen &&
            !aiTrashActive &&
            !settingsWindow &&
            (!appearance.native || view !== 'trash') && (
              <HoverPreview
                key={JSON.stringify([selectionQuery, grid])}
                listRef={list}
                clips={result.items}
                native={appearance.native}
                onError={(message) => setToast({ message: t(message) })}
              />
            )}
        </main>
        <footer
          className="statusbar uc-statusbar"
          inert={narrowOverlayOpen}
          aria-label={t('bottom_toolbar')}
        >
          <div className="uc-status-left">
            {!aiTrashActive && (
              <span className="uc-status-view" title={currentViewLabel}>
                {currentViewLabel}
              </span>
            )}
            <span className="uc-status-summary" aria-live="polite" title={historySummary}>
              {historySummary}
            </span>
            {!aiTrashActive && (
              <>
                {type !== 'all' && !aiSearch && (
                  <button
                    type="button"
                    className="uc-active-filter-chip"
                    aria-label={`${t('clear_filters')} · ${t(typeNames[type])}`}
                    onClick={() => setType('all')}
                  >
                    <span>{t(typeNames[type])}</span>
                    <Icon name="close" size={11} />
                  </button>
                )}
                {selectedClips.length > 1 ? (
                  <span className="history-selection-count" aria-live="polite">
                    <span>{t('selected_count', { 0: selectedClips.length })}</span>
                    <button
                      type="button"
                      className="uc-selection-clear"
                      aria-label={t('clear_selection')}
                      title={t('clear_selection')}
                      onClick={clearSelection}
                    >
                      <Icon name="close" size={11} />
                    </button>
                  </span>
                ) : (
                  <span className="sr-only" aria-live="polite">
                    {t('selected_count', { 0: selectedClips.length })}
                  </span>
                )}
              </>
            )}
            <span className="uc-shortcuts" aria-hidden="true">
              <span className="uc-shortcut-item">
                <kbd>{formatKey(activeKeys.search, modifier)}</kbd>
                <span>{t('shortcut_hint_search')}</span>
              </span>
              <span className="uc-shortcut-item">
                <kbd>↑</kbd>
                <kbd>↓</kbd>
                <span>{t('shortcut_hint_move')}</span>
              </span>
              <span className="uc-shortcut-item">
                <kbd>{formatKey(activeKeys.copy, modifier)}</kbd>
                <span>{t('copy')}</span>
              </span>
              <span className="uc-shortcut-item">
                <kbd>{formatKey(activeKeys.preview, modifier)}</kbd>
                <span>{t('detail_tab')}</span>
              </span>
              <span className="uc-shortcut-item">
                <kbd>{formatKey(activeKeys.dismiss, modifier)}</kbd>
                <span>{t('close')}</span>
              </span>
            </span>
          </div>
          <div className="uc-status-right">
            {viMode && <span className="uc-status-pill">VI</span>}
            {!appearance.native && (
              <span className="uc-status-badge">{t('browser_preview_badge')}</span>
            )}
            {!aiTrashActive && (
              <>
                {appearance.native && view === 'trash' && total > 0 && (
                  <button
                    type="button"
                    className="uc-danger-pill"
                    disabled={!historyReady || batchBusy || live.mutating || !live.revision}
                    onClick={() => confirmTrashPurge()}
                  >
                    <Icon name="trash" size={12} />
                    <span>{t('empty_trash')}</span>
                  </button>
                )}
                <button
                  type="button"
                  className={`uc-stream-view-btn ${grid ? 'is-active' : ''}`}
                  aria-label={grid ? t('switch_to_list_view') : t('switch_to_grid_view')}
                  title={grid ? t('switch_to_list_view') : t('switch_to_grid_view')}
                  aria-pressed={grid}
                  onClick={() => setGrid(!grid)}
                >
                  <Icon name={grid ? 'list' : 'grid'} size={14} />
                </button>
              </>
            )}
          </div>
        </footer>
      </div>
      {menu && (!menu.collectionId || menuCollection) && (
        <ActionMenu anchor={menu.anchor} point={menu.point} onClose={() => setMenu(null)}>
          {menuCollection ? (
            collectionActions(menuCollection)
          ) : menuClip ? (
            <>
              <ClipMenuActions
                pinned={menuClip.pinned}
                deleted={menuClip.deleted}
                count={selectedClips.length}
                disabled={!ready || batchBusy || live.mutating}
                showCopy={menuActionsVisibility.copy}
                showPin={menuActionsVisibility.pin}
                showDelete={menuActionsVisibility.delete}
                onCopy={() =>
                  menuAction(() => {
                    if (selectedClips.length > 1 && selectedIds.has(menuClip.id))
                      void copySelected();
                    else void copyClip(menuClip);
                  })
                }
                onPin={() => menuAction(() => void togglePin(menuClip))}
                onDetail={() =>
                  menuAction(() => {
                    if (!preview?.quickClip || preview.id !== menuClip.id) openPreview(menuClip);
                  })
                }
                onAi={showMenuAddToAi ? () => menuAction(addClipToAi) : undefined}
                aiTitle={
                  menuAiAttachment && !menuAiAttachment.ok
                    ? describeAttachmentRejection(menuAiAttachment.reason, t)
                    : undefined
                }
                onDelete={() =>
                  menuAction(() =>
                    selectedClips.length > 1 ? void removeSelected() : removeClip(menuClip),
                  )
                }
              >
                {selectedClips.length <= 1 && (
                  <>
                    {appearance.native && !menuClip.deleted && menuClip.type === 'image' && (
                      <button
                        data-testid="pin-image"
                        role="menuitem"
                        disabled={!ready}
                        onClick={() =>
                          menuAction(() => void windowAction(() => desktop.pinImage(menuClip.id)))
                        }
                      >
                        <Icon name="pin" size={15} />
                        {t('pin_image_to_desktop')}
                      </button>
                    )}
                    {remoteFile && (
                      <RemoteFileButton
                        state={remoteFile}
                        disabled={!ready}
                        menuAction={menuAction}
                      />
                    )}
                    {appearance.native && !menuClip.deleted && menuClip.type !== 'image' && (
                      <button
                        role="menuitem"
                        data-testid="edit-clip"
                        disabled={!canEditClip(menuClip)}
                        onClick={() => openClipEditor(menuClip)}
                      >
                        <Icon name="text" size={15} />
                        {t('edit_record')}
                      </button>
                    )}
                    {!menuClip.deleted && (
                      <button
                        role="menuitem"
                        data-testid="edit-note"
                        disabled={!ready || live.mutating}
                        onClick={() => openNoteEditor(menuClip)}
                      >
                        <Icon name="note" size={15} />
                        {t(menuClip.note ? 'edit_note' : 'add_note')}
                      </button>
                    )}
                    {appearance.native && !menuClip.deleted && menuClipPluginActions.length > 0 && (
                      <>
                        <div className="menu-separator" />
                        {menuClipPluginActions.map(({ plugin, action, isPrimary }) => {
                          if (hasTransformChoice(plugin, menuClip.type)) {
                            const translate = isTranslationPlugin(plugin);
                            return (
                              <button
                                key={plugin.manifest.id}
                                role="menuitem"
                                data-testid={`transform-${plugin.manifest.id}`}
                                disabled={!ready || live.mutating || !menuClip.revision}
                                onClick={() => runItemPlugin(menuClip, plugin, action)}
                              >
                                <Icon name={translate ? 'translate' : 'puzzle'} size={15} />
                                <span>
                                  {localizedPluginLabel(plugin.manifest.name, appearance.locale)}…
                                </span>
                                {translate ? (
                                  plugin.itemShortcut ? (
                                    <span className="menu-shortcut">
                                      {formatKey(plugin.itemShortcut, modifier)}
                                    </span>
                                  ) : null
                                ) : (
                                  <span className="menu-shortcut">{t('transform_choice')}</span>
                                )}
                              </button>
                            );
                          }
                          const directCopy = isDirectCopyPlugin(plugin);
                          const pluginName = localizedPluginLabel(
                            plugin.manifest.name,
                            appearance.locale,
                          );
                          return (
                            <button
                              key={`${plugin.manifest.id}:${action.id}`}
                              role="menuitem"
                              data-testid={`clip-plugin-action-${plugin.manifest.id}-${action.id}`}
                              disabled={!ready || live.mutating}
                              title={
                                directCopy
                                  ? t('plugin_menu_copy_title_0', { 0: pluginName })
                                  : pluginName
                              }
                              onClick={() => runItemPlugin(menuClip, plugin, action)}
                            >
                              <Icon name="puzzle" size={15} />
                              <span>{pluginActionLabel(plugin, action, appearance.locale)}</span>
                              {isPrimary && plugin.itemShortcut ? (
                                <span className="menu-shortcut">
                                  {directCopy
                                    ? t('plugin_menu_copy_shortcut_0', {
                                        0: formatKey(plugin.itemShortcut, modifier),
                                      })
                                    : formatKey(plugin.itemShortcut, modifier)}
                                </span>
                              ) : directCopy ? (
                                <span className="menu-shortcut">{t('plugin_menu_copy_hint')}</span>
                              ) : null}
                            </button>
                          );
                        })}
                      </>
                    )}
                    {!appearance.native && !menuClip.deleted && (
                      <>
                        <div className="menu-separator" />
                        <p className="menu-label">{t('move_to_collection_2')}</p>
                        {(Object.keys(collectionNames) as Collection[]).map((key) => (
                          <button
                            role="menuitem"
                            key={key}
                            onClick={() =>
                              menuAction(() => {
                                changeClip(menuClip.id, { collection: key });
                                setToast({
                                  message: t('sample_moved_to_0', { 0: t(collectionNames[key]) }),
                                });
                              })
                            }
                          >
                            <Icon name="folder" size={15} />
                            {t(collectionNames[key])}
                            {menuClip.collection === key && <Icon name="check" size={14} />}
                          </button>
                        ))}
                      </>
                    )}
                  </>
                )}
                {appearance.native && !menuClip.deleted && (
                  <>
                    <button
                      role="menuitem"
                      disabled={!ready || batchBusy || live.mutating}
                      data-testid="move-to-collection"
                      onClick={() => openTransfer(menuClip, 'move')}
                    >
                      <Icon name="folder" size={15} />
                      {t(
                        selectedClips.length > 1
                          ? 'move_selected_to_collection'
                          : 'move_to_collection',
                      )}
                    </button>
                    <button
                      role="menuitem"
                      disabled={!ready || batchBusy || live.mutating || !live.collections.length}
                      data-testid="copy-to-collection"
                      onClick={() => openTransfer(menuClip, 'copy')}
                    >
                      <Icon name="copy" size={15} />
                      {t(
                        selectedClips.length > 1
                          ? 'copy_selected_to_collection'
                          : 'copy_to_collection',
                      )}
                    </button>
                  </>
                )}
                {appearance.native && !settingsWindow && !menuClip.deleted && (
                  <>
                    <button
                      role="menuitem"
                      hidden={selectedClips.length > 1}
                      data-testid="clip-tools"
                      disabled={!ready || live.mutating}
                      onClick={() => {
                        setMenu(null);
                        tools.open('item', menuClip);
                      }}
                    >
                      <Icon name="edit" size={15} />
                      {t('clip_tools')}
                    </button>
                    <button
                      role="menuitem"
                      data-testid="add-to-queue"
                      disabled={!ready || live.mutating}
                      onClick={() => {
                        setMenu(null);
                        tools.add(selectedIds.has(menuClip.id) ? selectedClips : [menuClip]);
                      }}
                    >
                      <Icon name="plus" size={15} />
                      {t('add_to_paste_queue')}
                    </button>
                  </>
                )}
              </ClipMenuActions>
              {appearance.native && menuClip.deleted && (
                <button
                  role="menuitem"
                  className="destructive"
                  data-testid="purge-trash-selected"
                  disabled={!historyReady || batchBusy || live.mutating || !live.revision}
                  onClick={() =>
                    confirmTrashPurge(
                      selectedClips.some((clip) => clip.id === menuClip.id)
                        ? selectedClips.map((clip) => clip.id)
                        : [menuClip.id],
                    )
                  }
                >
                  <Icon name="trash" size={15} />
                  {t('permanently_delete')}
                </button>
              )}
            </>
          ) : (
            <>
              <button
                role="menuitem"
                data-testid="new-text"
                onClick={() => menuAction(() => openModal('new'))}
              >
                <Icon name="plus" size={15} />
                {appearance.native ? t('new_text') : t('new_sample')}
              </button>
              {appearance.native && (
                <>
                  <button
                    role="menuitem"
                    data-testid="new-collection"
                    disabled={live.mutating}
                    onClick={() => menuAction(() => openCollectionEditor(null))}
                  >
                    <Icon name="folder" size={15} />
                    {t('new_collection')}
                  </button>
                  {currentCollection && collectionActions(currentCollection, true)}
                </>
              )}
              {appearance.native && !settingsWindow && (
                <>
                  <button
                    role="menuitem"
                    data-testid="history-tools"
                    onClick={() => {
                      setMenu(null);
                      tools.open('search');
                    }}
                  >
                    <Icon name="history" size={15} />
                    {t('history_tools')}
                  </button>
                  <button
                    role="menuitem"
                    data-testid="paste-queue"
                    title={tools.queue.length > 0 ? t('ht_queue_open_hint') : undefined}
                    onClick={() => {
                      setMenu(null);
                      tools.open('queue');
                    }}
                  >
                    <Icon name="list" size={15} />
                    {t('paste_queue_count_0', { 0: tools.queue.length })}
                  </button>
                </>
              )}
              {appearance.native && view === 'pinned' && (
                <button
                  role="menuitem"
                  disabled={!historyReady || live.mutating || !live.revision}
                  onClick={() => {
                    setMenu(null);
                    setDedupRevision(live.revision!);
                    setDedupError('');
                    openModal('deduplicate');
                  }}
                  aria-label={t('deduplicate_pinned_history')}
                >
                  {t('deduplicate_pinned_history')}
                </button>
              )}
              {appearance.native && view === 'trash' && (
                <button
                  role="menuitem"
                  className="destructive"
                  data-testid="empty-trash"
                  disabled={!historyReady || batchBusy || live.mutating || !live.revision}
                  onClick={() => confirmTrashPurge()}
                >
                  <Icon name="trash" size={15} />
                  {t('empty_trash')}
                </button>
              )}
              <button role="menuitem" onClick={() => menuAction(() => setGrid(!grid))}>
                <Icon name={grid ? 'list' : 'grid'} size={15} />
                {grid ? t('switch_to_list_view') : t('switch_to_grid_view')}
              </button>
              <button
                role="menuitem"
                disabled={appearance.native}
                onClick={() => menuAction(() => setOldest(!oldest))}
              >
                <Icon name="sort" size={15} />
                {oldest ? t('show_newest_first') : t('show_oldest_first')}
              </button>
              {appearance.native && screenPlugins.length > 0 && (
                <>
                  <div className="menu-separator" />
                  {screenPlugins.map((plugin) => {
                    const action = primaryPluginAction(plugin);
                    if (!action) return null;
                    return (
                      <button
                        key={plugin.manifest.id}
                        role="menuitem"
                        data-testid={`more-plugin-screen-${plugin.manifest.id}`}
                        title={localizedPluginLabel(plugin.manifest.name, appearance.locale)}
                        onClick={() => menuAction(() => startPluginRun(plugin, action, null))}
                      >
                        <Icon name="puzzle" size={15} />
                        <span>
                          {t('plugin_screen_action_0', {
                            0: pluginActionLabel(plugin, action, appearance.locale),
                          })}
                        </span>
                        {plugin.screenShortcut && (
                          <span className="menu-shortcut">
                            {formatGlobalShortcut(plugin.screenShortcut, os ?? '')}
                          </span>
                        )}
                      </button>
                    );
                  })}
                </>
              )}
              <div className="menu-separator" />
              <button
                role="menuitem"
                data-testid="open-settings"
                aria-label={t('settings')}
                onClick={() => menuAction(() => openModal('settings'))}
              >
                <Icon name="settings" size={15} />
                {t('settings')}
                <span className="menu-shortcut">{formatKey(activeKeys.settings, modifier)}</span>
              </button>
              <button role="menuitem" onClick={() => menuAction(() => openModal('shortcuts'))}>
                <Icon name="keyboard" size={15} />
                {t('keyboard_shortcuts')}
              </button>
              {appearance.native && (
                <button
                  role="menuitem"
                  onClick={() =>
                    menuAction(() => {
                      void desktop.quit();
                    })
                  }
                >
                  <Icon name="close" size={15} />
                  {t('quit_app')}
                </button>
              )}
            </>
          )}
        </ActionMenu>
      )}
      {toast && (
        <div
          className={
            pluginCopyBanner
              ? 'toast toast-above-banner'
              : remoteFile
                ? 'toast toast-above-actions'
                : 'toast'
          }
          role="status"
        >
          <span>{t(toast.message)}</span>
          {toast.undo && (
            <button
              className="text-button"
              onClick={() => {
                toast.undo?.();
                setToast(null);
              }}
            >
              {t('undo')}
            </button>
          )}
          <button
            className="icon-button"
            aria-label={t('dismiss_notification')}
            onClick={() => setToast(null)}
          >
            <Icon name="close" size={14} />
          </button>
        </div>
      )}
      {pluginCopyBanner && (
        <PluginCopyOverlay
          key={pluginCopyBanner.receipt.token}
          banner={pluginCopyBanner}
          preview={pluginCopyPreview}
          bannerRef={pluginCopyBannerElRef}
          aboveActions={!!remoteFile}
          onOperation={(operation) => void handlePluginCopyOperation(operation)}
          onDismiss={() => clearPluginCopyBanner()}
          onClosePreview={closePluginCopyPreview}
        />
      )}
      {modal === 'collection' && (
        <Modal
          title={editingCollection ? t('rename_collection') : t('new_collection')}
          onClose={() => {
            if (!live.mutating) closeModal();
          }}
          description={t('names_can_contain_up_to_64_characters_collection_names_must_be_unique')}
        >
          <form className="new-form" onSubmit={saveCollection}>
            <label htmlFor="collection-name">{t('collection_name')}</label>
            <input
              id="collection-name"
              data-autofocus
              value={collectionName}
              onChange={(event) => setCollectionName(event.target.value)}
              maxLength={128}
              required
            />
            {collectionError && (
              <p role="alert" className="settings-feedback">
                {t(collectionError)}
              </p>
            )}
            <div className="form-actions">
              <button
                type="button"
                className="secondary-button"
                disabled={live.mutating}
                onClick={closeModal}
              >
                {t('cancel')}
              </button>
              <button
                className="primary-button"
                disabled={
                  live.mutating ||
                  !collectionName.trim() ||
                  collectionName.trim() === editingCollection?.name
                }
              >
                {t('save_collection')}
              </button>
            </div>
          </form>
        </Modal>
      )}
      {modal === 'delete-collection' && editingCollection && (
        <Modal
          title={t('delete_collection')}
          description={t('collection_delete_confirmation', { 0: editingCollection.name })}
          onClose={() => {
            if (!live.mutating) closeModal();
          }}
        >
          {collectionError && (
            <p role="alert" className="settings-feedback">
              {t(collectionError)}
            </p>
          )}
          <div className="form-actions">
            <button
              className="secondary-button"
              data-autofocus
              disabled={live.mutating}
              onClick={closeModal}
            >
              {t('cancel')}
            </button>
            <button
              className="primary-button"
              disabled={live.mutating}
              onClick={() => void deleteCollection()}
            >
              {t('delete')}
            </button>
          </div>
        </Modal>
      )}
      {modal === 'edit' && editingClip && (
        <ClipEditor
          key={editingClip.id}
          clip={editingClip}
          viMode={viMode}
          load={live.editableContent}
          save={live.editClip}
          onClose={closeModal}
          onSaved={() => {
            setPreview(null);
            closeModal();
            setToast({ message: t('record_edited') });
          }}
        />
      )}
      {modal === 'note' && noteClip && (
        <Modal
          title={t(noteClip.note ? 'edit_note' : 'add_note')}
          description={t('note_hint')}
          onClose={() => {
            if (!live.mutating) closeModal();
          }}
        >
          <form
            className="new-form"
            onSubmit={(event) => {
              event.preventDefault();
              void saveNote();
            }}
          >
            <label htmlFor="clip-note-input">{t('note')}</label>
            <textarea
              id="clip-note-input"
              data-autofocus
              rows={4}
              maxLength={MAX_CLIP_NOTE_CHARS}
              placeholder={t('note_placeholder')}
              value={noteDraft}
              readOnly={live.mutating}
              onChange={(event) => {
                setNoteDraft(event.target.value);
                setNoteError('');
              }}
              onKeyDown={(event) => {
                if (
                  (event.ctrlKey || event.metaKey) &&
                  event.key === 'Enter' &&
                  !event.nativeEvent.isComposing &&
                  event.keyCode !== 229
                ) {
                  event.preventDefault();
                  void saveNote();
                }
              }}
            />
            <div className="note-meta">
              <span>{`${noteDraft.length} / ${MAX_CLIP_NOTE_CHARS}`}</span>
            </div>
            {noteError && (
              <p role="alert" className="settings-feedback">
                {t(noteError)}
              </p>
            )}
            <div className="form-actions">
              {noteClip.note && (
                <button
                  type="button"
                  className="text-button"
                  disabled={live.mutating}
                  onClick={() => void saveNote(null)}
                >
                  {t('clear_note')}
                </button>
              )}
              <button
                type="button"
                className="secondary-button"
                disabled={live.mutating}
                onClick={closeModal}
              >
                {t('cancel')}
              </button>
              <button
                type="submit"
                className="primary-button"
                disabled={
                  live.mutating ||
                  noteDraft.replace(/\r\n?/g, '\n').trim() === (noteClip.note ?? '')
                }
              >
                {t(live.mutating ? 'saving' : 'save_note')}
              </button>
            </div>
          </form>
        </Modal>
      )}
      {modal === 'transfer' && transfer && (
        <Modal
          title={transfer.mode === 'copy' ? t('copy_to_collection_2') : t('move_to_collection_3')}
          onClose={() => {
            if (!live.mutating) closeModal();
          }}
          description={
            transfer.mode === 'copy'
              ? t(
                  'keep_the_original_and_create_an_independent_unpinned_copy_in_the_target_collection',
                )
              : t('keep_the_record_identity_and_pin_status_and_change_its_collection')
          }
        >
          <form className="new-form" onSubmit={saveTransfer}>
            <label htmlFor="transfer-collection">{t('target_collection')}</label>
            <select
              id="transfer-collection"
              data-autofocus
              value={transferTarget}
              disabled={live.mutating || transfer.completed > 0 || transferUnknown}
              onChange={(event) => setTransferTarget(event.target.value)}
            >
              {transfer.mode === 'move' && <option value="">{t('uncategorized')}</option>}
              {transfer.mode === 'copy' && !transferTarget && (
                <option value="" disabled>
                  {t('select_collection')}
                </option>
              )}
              {live.collections.map((item) => (
                <option key={item.id} value={item.id}>
                  {item.name}
                </option>
              ))}
            </select>
            {!live.collections.length && (
              <p className="settings-feedback">
                {t('create_a_collection_first_using_more_options')}
              </p>
            )}
            {transferError && (
              <p role="alert" className="settings-feedback">
                {t(transferError)}
              </p>
            )}
            <div className="form-actions">
              <button
                type="button"
                className="secondary-button"
                disabled={live.mutating}
                onClick={closeModal}
              >
                {t('cancel')}
              </button>
              <button
                className="primary-button"
                disabled={
                  live.mutating ||
                  transferUnknown ||
                  (transfer.mode === 'copy'
                    ? !transferTarget
                    : transfer.clips.every((clip) => (clip.collectionId ?? '') === transferTarget))
                }
              >
                {transfer.clips.length > 1
                  ? t(
                      transfer.mode === 'copy' ? 'copy_selected_records' : 'move_selected_records',
                      {
                        0: transfer.clips.filter(
                          (clip) =>
                            transfer.mode === 'copy' ||
                            (clip.collectionId ?? '') !== transferTarget,
                        ).length,
                      },
                    )
                  : t(transfer.mode === 'copy' ? 'copy_record' : 'move_record')}
              </button>
            </div>
          </form>
        </Modal>
      )}
      {modal === 'deduplicate' && (
        <Modal
          title={t('deduplicate_pinned_history')}
          onClose={() => {
            if (!live.mutating) closeModal();
          }}
          description={t(
            'delete_unpinned_records_whose_content_exactly_matches_any_pinned_record_across_all_history_all_pinned_records_are_kept_search_and_type_filters_do_not_limit_the_scope',
          )}
        >
          {dedupError && (
            <p role="alert" className="settings-feedback">
              {t(dedupError)}
              {t('close_this_panel_refresh_and_check_the_scope_again')}
            </p>
          )}
          <div className="form-actions">
            <button
              className="secondary-button"
              data-autofocus
              disabled={live.mutating}
              onClick={closeModal}
            >
              {t('cancel')}
            </button>
            <button
              className="primary-button"
              disabled={live.mutating || !!dedupError}
              onClick={() => void deduplicatePinned()}
            >
              {live.mutating ? t('deduplicating') : t('delete_unpinned_duplicates')}
            </button>
          </div>
        </Modal>
      )}
      {modal === 'purge-trash' && trashPurge && (
        <Modal
          title={t(trashPurge.scope === 'all' ? 'empty_trash' : 'permanently_delete')}
          description={
            trashPurge.scope === 'all'
              ? t('empty_trash_confirmation')
              : t('purge_selected_confirmation', { 0: trashPurge.ids.length })
          }
          onClose={() => {
            if (!live.mutating) closeModal();
          }}
        >
          {trashPurgeError && (
            <p role="alert" className="settings-feedback">
              {t(trashPurgeError)} {t('close_this_panel_refresh_and_check_the_scope_again')}
            </p>
          )}
          <div className="form-actions">
            <button
              className="secondary-button"
              data-autofocus
              disabled={live.mutating}
              onClick={closeModal}
            >
              {t('cancel')}
            </button>
            <button
              className="primary-button"
              data-testid="confirm-trash-purge"
              disabled={live.mutating || !!trashPurgeError}
              onClick={() => void purgeTrash()}
            >
              {t(trashPurge.scope === 'all' ? 'empty_trash' : 'permanently_delete')}
            </button>
          </div>
        </Modal>
      )}
      {modal === 'delete-remote-file' && remoteFileDelete && (
        <Modal
          title={t('delete_from_server')}
          description={t('delete_server_file_confirmation', { 0: remoteFileDelete.title })}
          onClose={() => {
            if (!remoteFileDelete.busy) remoteFileDelete.cancel();
          }}
        >
          {remoteFileDelete.error && (
            <p role="alert" className="settings-feedback">
              {t(remoteFileDelete.error)}
            </p>
          )}
          <div className="form-actions">
            <button
              className="secondary-button"
              data-autofocus
              disabled={remoteFileDelete.busy}
              onClick={remoteFileDelete.cancel}
            >
              {t('cancel')}
            </button>
            <button
              className="primary-button"
              data-testid="confirm-remote-file-delete"
              disabled={remoteFileDelete.busy || !remoteFileDelete.retryable}
              onClick={remoteFileDelete.confirm}
            >
              {t(
                remoteFileDelete.busy
                  ? 'deleting_from_server'
                  : remoteFileDelete.error
                    ? 'retry_delete_from_server'
                    : 'delete_from_server',
              )}
            </button>
          </div>
        </Modal>
      )}
      {(modal === 'settings' || settingsWindow) && (
        <Modal
          title={t('settings')}
          onClose={closeModal}
          showCloseButton={!settingsWindow}
          titlebar={customSettingsChrome ? titlebar : undefined}
        >
          {settingsWindow && os === 'linux' && (
            <>
              <WindowResizeGrip os={os} onError={(message) => setToast({ message })} />
              <WindowResizeHandles os={os} onError={(message) => setToast({ message })} />
            </>
          )}
          {settingsWindow && settingsPage !== 'about' && statusError && (
            <p className="settings-feedback" role="alert">
              {t(statusError)}
              <button
                className="text-button"
                onClick={() => {
                  void appearance.refresh();
                  void live.refresh();
                }}
              >
                {t('refresh_status')}
              </button>
            </p>
          )}
          <div className={settingsWindow ? 'settings-layout' : undefined}>
            {settingsWindow && (
              <nav className="settings-nav" aria-label={t('settings_categories')}>
                {(
                  [
                    ['capture', t('capture'), 'history'],
                    ...(appearance.native ? ([['sync', t('sync_settings'), 'sync']] as const) : []),
                    ...(appearance.native ? ([['ai', t('ai_settings'), 'sparkles']] as const) : []),
                    ...(appearance.native
                      ? ([['plugins', t('plugin_market'), 'puzzle']] as const)
                      : []),
                    ['desktop', t('desktop'), 'monitor'],
                    ['keyboard', t('shortcuts'), 'keyboard'],
                    ['appearance', t('appearance'), 'sun'],
                    ['about', t('about'), 'info'],
                  ] as const
                ).map(([id, label, icon]) => (
                  <button
                    key={id}
                    data-settings-page={id}
                    data-autofocus={customSettingsChrome && settingsPage === id ? '' : undefined}
                    aria-current={settingsPage === id ? 'page' : undefined}
                    onClick={() => setSettingsPage(id)}
                  >
                    <Icon name={icon} size={17} />
                    <span>{label}</span>
                  </button>
                ))}
              </nav>
            )}
            <div className={settingsWindow ? 'settings-content' : undefined}>
              {appearance.native && (
                <section
                  className="capture-settings"
                  hidden={settingsWindow && settingsPage !== 'capture'}
                >
                  <h3>{t('capture')}</h3>
                  <div className="settings-card">
                    <label className="setting-row">
                      {t(
                        waylandClipboardRestricted
                          ? 'wayland_allow_import'
                          : 'record_future_copies',
                      )}
                      <input
                        type="checkbox"
                        checked={!!live.status?.policy.enabled}
                        disabled={
                          !live.status ||
                          live.mutating ||
                          (!waylandClipboardRestricted &&
                            !live.status.available &&
                            !live.status.policy.enabled)
                        }
                        onChange={(event) => void saveCapture(event.target.checked)}
                      />
                    </label>
                  </div>
                  <p className="settings-feedback">
                    {t(
                      waylandClipboardRestricted
                        ? 'wayland_capture_preference_hint'
                        : 'only_copies_made_after_enabling_capture_are_recorded_existing_clipboard_content_is_not_imported_unreliable_sources_are_marked_unknown',
                    )}
                  </p>
                  <div className="settings-card settings-card--padded">
                    <label className="policy-field">
                      {t('exclude_regex_text_and_file_paths')}
                      <input
                        aria-label={t('exclude_regex')}
                        value={policyPattern}
                        maxLength={4096}
                        onChange={(event) => setPolicyPattern(event.target.value)}
                      />
                    </label>
                    <div className="policy-group">
                      <label className="policy-toggle-row">
                        <span>{t('short_text_filter')}</span>
                        <input
                          type="checkbox"
                          checked={shortTextFilterEnabled}
                          disabled={!live.status || live.mutating}
                          aria-controls={
                            shortTextFilterEnabled ? 'short-text-filter-fields' : undefined
                          }
                          aria-describedby="short-text-filter-hint"
                          onChange={(event) =>
                            setShortTextFilterEnabled(event.currentTarget.checked)
                          }
                        />
                      </label>
                      {shortTextFilterEnabled && (
                        <div id="short-text-filter-fields" className="policy-number-grid">
                          {(
                            [
                              [
                                'short_text_min_chars',
                                shortTextMinChars,
                                setShortTextMinChars,
                                shortTextMinCharsInvalid,
                              ],
                              [
                                'short_text_min_word_chars',
                                shortTextMinWordChars,
                                setShortTextMinWordChars,
                                shortTextMinWordCharsInvalid,
                              ],
                            ] as const
                          ).map(([label, value, setValue, invalid]) => (
                            <label key={label} className="policy-field">
                              <span>{t(label)}</span>
                              <input
                                type="number"
                                inputMode="numeric"
                                min={0}
                                max={SHORT_TEXT_FILTER_MAX}
                                step={1}
                                dir="ltr"
                                value={value}
                                disabled={!live.status || live.mutating}
                                aria-invalid={invalid || undefined}
                                aria-describedby={
                                  invalid
                                    ? 'short-text-filter-error short-text-filter-hint'
                                    : 'short-text-filter-hint'
                                }
                                onChange={(event) => setValue(event.currentTarget.value)}
                              />
                            </label>
                          ))}
                        </div>
                      )}
                      {shortTextFilterInvalid && (
                        <p
                          id="short-text-filter-error"
                          className="settings-feedback policy-field-error"
                          role="alert"
                        >
                          {t('short_text_threshold_invalid', {
                            0: 0,
                            1: SHORT_TEXT_FILTER_MAX,
                          })}
                        </p>
                      )}
                      <p
                        id="short-text-filter-hint"
                        className="settings-feedback policy-group-hint"
                      >
                        {t('short_text_filter_hint')}
                      </p>
                    </div>
                    <label className="policy-field">
                      {t('maximum_records')}
                      <input
                        aria-label={t('maximum_records')}
                        aria-describedby="history-tab-capacity-hint"
                        type="number"
                        min={1}
                        max={MAX_HISTORY_ITEMS_PER_TAB}
                        step={1}
                        value={policyMax}
                        onChange={(event) => {
                          const { value, valueAsNumber } = event.currentTarget;
                          if (value === '' || Number.isNaN(valueAsNumber)) {
                            setPolicyMax('');
                            setPolicyMaxAdjusted(false);
                            return;
                          }
                          const clamped = Math.min(
                            MAX_HISTORY_ITEMS_PER_TAB,
                            Math.max(1, Math.trunc(valueAsNumber)),
                          );
                          setPolicyMax(clamped);
                          setPolicyMaxAdjusted(clamped !== valueAsNumber);
                        }}
                      />
                    </label>
                    <p id="history-tab-capacity-hint" className="settings-feedback" role="status">
                      {policyMaxAdjusted && policyMax !== ''
                        ? t('history_tab_capacity_adjusted', {
                            0: new Intl.NumberFormat(appearance.locale).format(policyMax),
                          })
                        : t('history_tab_capacity_hint', {
                            0: new Intl.NumberFormat(appearance.locale).format(
                              MAX_HISTORY_ITEMS_PER_TAB,
                            ),
                          })}
                    </p>
                    <div className="settings-card-actions">
                      <button
                        className="primary-button"
                        disabled={
                          !live.status ||
                          live.mutating ||
                          policyMax === '' ||
                          shortTextFilterInvalid
                        }
                        onClick={() => void saveCapture(!!live.status?.policy.enabled, true)}
                      >
                        {t('save_capture_rules')}
                      </button>
                    </div>
                  </div>
                  <p className="settings-feedback">
                    {t('capture_payload_limits')}
                    {desktop.status?.shortcutAvailable
                      ? t('0_to_show_the_window', { 0: desktop.status.preferences.shortcut })
                      : ''}
                  </p>
                </section>
              )}
              {appearance.native && (
                <section
                  className="settings-section"
                  hidden={settingsWindow && settingsPage !== 'desktop'}
                >
                  <h3>{t('desktop')}</h3>
                  <div className="settings-card">
                    <label className="setting-row">
                      {t('keep_running_after_closing')}
                      <input
                        type="checkbox"
                        checked={!waylandWindowFixed && !!desktop.status?.preferences.closeToTray}
                        disabled={!desktop.status || desktop.busy || waylandWindowFixed}
                        onChange={(event) =>
                          void saveDesktop({ closeToTray: event.target.checked })
                        }
                      />
                    </label>
                    <label className="setting-row">
                      {t('keep_window_visible')}
                      <input
                        type="checkbox"
                        checked={keepWindowVisible}
                        disabled={!desktop.status || desktop.busy || waylandWindowFixed}
                        onChange={(event) => void saveDesktop({ autoHide: !event.target.checked })}
                      />
                    </label>
                    <label className="setting-row">
                      {t('launch_at_login')}
                      <input
                        type="checkbox"
                        checked={!!desktop.status?.autostartEnabled}
                        disabled={
                          !desktop.status ||
                          desktop.status.autostartEnabled === null ||
                          desktop.busy
                        }
                        onChange={(event) => {
                          void desktop
                            .autostart(event.target.checked)
                            .then(() => setToast({ message: t('autostart_setting_applied') }))
                            .catch((error) => setToast({ message: safeError(error).message }));
                        }}
                      />
                    </label>
                  </div>
                  <p className="settings-feedback">
                    {waylandWindowFixed
                      ? t('wayland_window_behavior_fixed')
                      : t('window_pin_behavior')}
                  </p>
                  <div className="settings-card">
                    <label className="setting-row">
                      {t('quick_paste_include_pinned')}
                      <input
                        id="quick-paste-include-pinned"
                        type="checkbox"
                        checked={quickPaste.snapshot?.preferences.includePinned ?? false}
                        disabled={!quickPaste.snapshot || quickPaste.busy || desktop.busy}
                        onChange={(event) => {
                          const includePinned = event.target.checked;
                          void windowAction(() => quickPaste.save({ includePinned }));
                        }}
                      />
                    </label>
                    <label className="setting-row" htmlFor="quick-paste-item-count">
                      {t('quick_paste_item_count')}
                      <select
                        id="quick-paste-item-count"
                        value={
                          quickPaste.snapshot?.preferences.itemCount ?? QUICK_PASTE_DEFAULT_ITEMS
                        }
                        disabled={!quickPaste.snapshot || quickPaste.busy || desktop.busy}
                        onChange={(event) => {
                          const itemCount = Number(event.currentTarget.value);
                          void windowAction(() => quickPaste.save({ itemCount }));
                        }}
                      >
                        {Array.from(
                          { length: QUICK_PASTE_MAX_ITEMS - QUICK_PASTE_MIN_ITEMS + 1 },
                          (_, index) => QUICK_PASTE_MIN_ITEMS + index,
                        ).map((count) => (
                          <option key={count} value={count}>
                            {count}
                          </option>
                        ))}
                      </select>
                    </label>
                  </div>
                </section>
              )}
              {appearance.native && (
                <div
                  className="shortcut-settings"
                  hidden={settingsWindow && settingsPage !== 'keyboard'}
                >
                  <GlobalShortcutSettings
                    desktop={desktop}
                    quickPaste={quickPaste}
                    os={appearance.snapshot?.platform.os ?? ''}
                    saveMainShortcut={(shortcut) => saveDesktop({ shortcut })}
                  />
                  {wayland && <p className="settings-feedback">{t('wayland_shortcut_hint')}</p>}
                  <KeyboardSettings
                    snapshot={desktop.status?.keyboard}
                    busy={desktop.busy || quickPaste.busy}
                    primary={modifier}
                    save={desktop.saveKeys}
                  />
                </div>
              )}
              <section
                className="settings-section"
                hidden={settingsWindow && settingsPage !== 'appearance'}
              >
                <h3>{t('appearance')}</h3>
                <div className="settings-card">
                  <label className="setting-row" htmlFor="language">
                    {t('language')}
                    <select
                      id="language"
                      value={appearance.language}
                      disabled={
                        appearance.saving ||
                        appearance.loading ||
                        (appearance.native && !appearance.snapshot)
                      }
                      onChange={(event) => void chooseLanguage(event.target.value as Language)}
                    >
                      <option value="system">{t('follow_system')}</option>
                      <option value="zh-CN" lang="zh-CN">
                        {t('simplified_chinese')}
                      </option>
                      <option value="en" lang="en">
                        English
                      </option>
                    </select>
                  </label>
                  <label className="setting-row" htmlFor="theme">
                    {t('theme')}
                    <select
                      id="theme"
                      value={appearance.theme}
                      disabled={
                        appearance.saving ||
                        appearance.loading ||
                        (appearance.native && !appearance.snapshot)
                      }
                      onChange={(event) => void chooseTheme(event.target.value as Theme)}
                    >
                      <option value="system">{t('follow_system')}</option>
                      <option value="light">{t('light')}</option>
                      <option value="dark">{t('dark')}</option>
                    </select>
                  </label>
                  <label className="setting-row">
                    {t('show_search_by_default')}
                    <input
                      type="checkbox"
                      id="show-search-by-default"
                      checked={appearance.showSearchByDefault}
                      disabled={
                        appearance.saving ||
                        (appearance.native && (appearance.loading || !appearance.snapshot))
                      }
                      onChange={(event) =>
                        void appearance.saveShowSearchByDefault(event.target.checked)
                      }
                    />
                  </label>
                  {appearance.native && canUseNativeTitlebar && (
                    <label className="setting-row">
                      {t('use_system_title_bar')}
                      <input
                        type="checkbox"
                        aria-label={t('use_system_title_bar')}
                        checked={desktop.status?.preferences.nativeTitlebar ?? false}
                        disabled={!desktop.status || desktop.busy}
                        onChange={(event) =>
                          void saveDesktop({ nativeTitlebar: event.target.checked })
                        }
                      />
                    </label>
                  )}
                  {settingsWindow && hardwareAcceleration && (
                    <label className="setting-row">
                      {t('hardware_acceleration')}
                      <input
                        id="hardware-acceleration"
                        type="checkbox"
                        aria-describedby="hardware-acceleration-hint"
                        checked={hardwareAcceleration.enabled}
                        disabled={desktop.busy}
                        onChange={(event) => {
                          const enabled = event.currentTarget.checked;
                          void windowAction(() => desktop.saveHardwareAcceleration(enabled));
                        }}
                      />
                    </label>
                  )}
                  {settingsWindow && appearance.snapshot?.platform.os === 'macos' && (
                    <div className="setting-row">
                      <span>{t('hardware_acceleration')}</span>
                      <span className="setting-row-value">
                        {t('hardware_acceleration_system_managed')}
                      </span>
                    </div>
                  )}
                </div>
                <p className="settings-feedback" role="status">
                  {appearance.saving
                    ? t('saving')
                    : t(appearance.error) ||
                      (appearance.native
                        ? t('language_and_appearance_preferences_are_saved_on_this_device')
                        : t('the_browser_remembers_language_and_appearance_preferences'))}
                </p>
                {appearance.native && canUseNativeTitlebar && (
                  <p className="settings-feedback">{t('main_window_titlebar_hint')}</p>
                )}
                {settingsWindow && hardwareAcceleration && (
                  <p id="hardware-acceleration-hint" className="settings-feedback" role="status">
                    {t(
                      hardwareAcceleration.enabled === hardwareAcceleration.enabledAtStartup
                        ? 'hardware_acceleration_hint'
                        : 'hardware_acceleration_restart',
                    )}
                  </p>
                )}
                <HistoryDisplaySettings
                  preferences={rowPreferences}
                  plugins={pluginsState.plugins}
                  locale={appearance.locale}
                  native={appearance.native}
                />
              </section>
              {settingsWindow && (
                <Suspense fallback={null}>
                  <SyncSettings active={settingsPage === 'sync'} />
                </Suspense>
              )}
              {(settingsWindow || !appearance.native) && (
                <Suspense fallback={null}>
                  <AiSettings
                    active={!settingsWindow || settingsPage === 'ai'}
                    native={appearance.native}
                  />
                </Suspense>
              )}
              {settingsWindow && (
                <Suspense fallback={null}>
                  <PluginSettings
                    onOpenAiSettings={() => setSettingsPage('ai')}
                    active={settingsPage === 'plugins'}
                    os={os ?? ''}
                    primary={modifier}
                    windowKeys={activeKeys}
                    mainShortcut={desktop.status?.preferences.shortcut ?? null}
                    quickPasteShortcut={quickPaste.snapshot?.preferences.shortcut ?? null}
                  />
                </Suspense>
              )}
              {settingsWindow ? (
                settingsPage === 'about' && (
                  <AboutSettings native version={appearance.snapshot?.appVersion} />
                )
              ) : (
                <details className="about-section">
                  <summary>{t('about')}</summary>
                  <AboutSettings native={false} />
                </details>
              )}
            </div>
          </div>
        </Modal>
      )}
      {modal === 'new' && (
        <Modal
          title={appearance.native ? t('new_text') : t('new_sample')}
          description={
            appearance.native
              ? t(
                  'saved_on_this_device_even_while_capture_is_paused_exclusion_and_capacity_rules_still_apply',
                )
              : t('saved_only_for_this_preview_reloading_resets_it')
          }
          onClose={closeModal}
        >
          <form className="new-form" onSubmit={createClip}>
            {!appearance.native && (
              <>
                <label htmlFor="clip-title">{t('title_optional')}</label>
                <input
                  id="clip-title"
                  data-autofocus
                  value={newTitle}
                  onChange={(event) => setNewTitle(event.target.value)}
                  maxLength={96}
                />
              </>
            )}
            <label htmlFor="clip-content">{t('content')}</label>
            <textarea
              id="clip-content"
              value={newContent}
              onChange={(event) => setNewContent(event.target.value)}
              rows={6}
              maxLength={appearance.native ? 22 * 1024 * 1024 : 8000}
              data-autofocus={appearance.native ? true : undefined}
              required
            />
            <div className="form-actions">
              <button className="secondary-button" type="button" onClick={closeModal}>
                {t('cancel')}
              </button>
              <button className="primary-button" disabled={!newContent || live.mutating}>
                {appearance.native ? t('save_text') : t('add_sample')}
              </button>
            </div>
          </form>
        </Modal>
      )}
      {modal === 'shortcuts' && (
        <Modal title={t('shortcuts')} onClose={closeModal}>
          <div className="shortcut-list">
            <div>
              <span>{t('toggle_search')}</span>
              <kbd>{formatKey(activeKeys.search, modifier)}</kbd>
            </div>
            <div>
              <span>{t('select_record')}</span>
              <kbd>
                {formatKey(activeKeys.up, modifier)} / {formatKey(activeKeys.down, modifier)}
              </kbd>
            </div>
            <div>
              <span>
                {t(
                  appearance.native
                    ? 'paste_or_copy_restore_from_trash'
                    : 'copy_restore_from_trash',
                )}
              </span>
              <kbd>{formatKey(activeKeys.copy, modifier)}</kbd>
            </div>
            <div>
              <span>{t(appearance.native ? 'paste_numbered_record' : 'copy_numbered_record')}</span>
              <kbd>Shift + 1–9</kbd>
            </div>
            <div>
              <span>{t('view_full_content_list_focus')}</span>
              <kbd>{formatKey(activeKeys.preview, modifier)}</kbd>
            </div>
            <div>
              <span>{t('delete_record_list_focus')}</span>
              <kbd>{formatRemovalKey(activeKeys, modifier)}</kbd>
            </div>
            <div>
              <span>{t('close_panel_or_hide_search')}</span>
              <kbd>{formatKey(activeKeys.dismiss, modifier)}</kbd>
            </div>
            <div>
              <span>{t('settings')}</span>
              <kbd>{formatKey(activeKeys.settings, modifier)}</kbd>
            </div>
          </div>
          {appearance.native && viMode && (
            <div className="shortcut-list">
              <div>
                <span>{t('history_vi_mode_move')}</span>
                <kbd>j / k</kbd>
              </div>
              <div>
                <span>{t('history_vi_mode_jump')}</span>
                <kbd>gg / G</kbd>
              </div>
              <div>
                <span>{t('history_vi_mode_search')}</span>
                <kbd>/ · Esc</kbd>
              </div>
              <div>
                <span>{t('history_vi_mode_copy_paste')}</span>
                <kbd>yy / p</kbd>
              </div>
              <div>
                <span>{t('history_vi_mode_delete_edit')}</span>
                <kbd>dd / i</kbd>
              </div>
            </div>
          )}
          {appearance.native &&
            pluginsState.plugins.some(
              (plugin) =>
                plugin.installed &&
                plugin.enabled &&
                (plugin.itemShortcut ||
                  (plugin.manifest.input === 'image' && plugin.screenShortcut)),
            ) && (
              <div className="shortcut-list">
                {pluginsState.plugins.flatMap((plugin) => {
                  if (!plugin.installed || !plugin.enabled) return [];
                  const action = primaryPluginAction(plugin);
                  if (!action) return [];
                  const actionLabel = pluginActionLabel(plugin, action, appearance.locale);
                  const rows = [];
                  if (plugin.itemShortcut) {
                    const shortcutLabel = isTranslationPlugin(plugin)
                      ? localizedPluginLabel(plugin.manifest.name, appearance.locale)
                      : actionLabel;
                    rows.push(
                      <div key={`${plugin.manifest.id}:item`}>
                        <span>{shortcutLabel}</span>
                        <kbd>{formatKey(plugin.itemShortcut, modifier)}</kbd>
                      </div>,
                    );
                  }
                  if (plugin.manifest.input === 'image' && plugin.screenShortcut) {
                    rows.push(
                      <div key={`${plugin.manifest.id}:screen`}>
                        <span>{t('plugin_screen_action_0', { 0: actionLabel })}</span>
                        <kbd>{formatGlobalShortcut(plugin.screenShortcut, os ?? '')}</kbd>
                      </div>,
                    );
                  }
                  return rows;
                })}
              </div>
            )}
          <p className="settings-feedback">
            {t('these_shortcuts_apply_only_in_the_current_window')}
            {appearance.native
              ? t('single_record_paste_hint')
              : t('the_browser_can_only_copy_sample_text')}
          </p>
        </Modal>
      )}
      {modal === 'transform' && transform && (
        <TransformModal
          input={transform}
          onClose={closeModal}
          onSettings={openAiSettings}
          onLocal={(plugin, action, clip) => {
            setTransform(null);
            startPluginRun(plugin, action, clip);
          }}
        />
      )}
      {modal === 'plugin' && pluginSession && (
        <PluginResultModal
          session={pluginSession}
          busy={pluginResultBusy}
          saved={pluginResultSaved}
          feedback={pluginResultFeedback}
          onCopy={(token) => void handlePluginResult(token, 'copy')}
          onSave={(token) => void handlePluginResult(token, 'save')}
          onRetry={retryPluginRun}
          onClose={closeModal}
        />
      )}
      {appearance.native && !settingsWindow && tools.panel && <HistoryTools tools={tools} />}
    </>
  );
}
