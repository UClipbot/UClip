import {
  Fragment,
  useEffect,
  useEffectEvent,
  useRef,
  useState,
  type KeyboardEvent,
  type RefObject,
} from 'react';
import { t } from '../i18n';
import { matchingAiCommands, parseAiCommand, type AiCommandName } from '../platform/aiCommands';
import { AiInputHistory } from '../platform/aiInputHistory';
import { AiAttachmentCards } from './AiAttachmentCards';
import { AiCommandMenu } from './AiCommandMenu';
import { AiRecentSearches } from './AiRecentSearches';
import {
  aiClient,
  aiErrorMessageKey,
  aiModelOptions,
  buildAiAttachmentPayload,
  createRequestId,
  describeAiTarget,
  describeAttachedClips,
  describeAttachmentRejection,
  extractAiConversationHistory,
  isAiContinuation,
  summarizeAiSearch,
  mergeAiAttachments,
  getAiReadiness,
  listedAiQuestion,
  parseAiErrorCode,
  type AiClarification,
  type AiModelOptions,
  type AiPreview,
  type AiQuestion,
  type AiScriptOffer,
  type AiScriptResult,
  type AiSettingsSnapshot,
  type AttachedClip,
  type HistoryResult,
  type ImageSearch,
  type LocalSearch,
  type ScanOffer,
} from '../platform/ai';
import { AiHistoryResult, formatAiHistoryFilters } from './AiHistoryResult';
import { AiActivityView } from './AiActivityView';
import { AiQuestions } from './AiQuestions';
import { AiScriptDialog } from './AiScriptDialog';
import { AiModelControls } from './AiModelControls';
import { ImageScanOffer } from './AiImages';
import type { ResultMask } from '../platform/resultExclusions';
import { ChatScroll } from '../platform/chatScroll';
import {
  beginActivity,
  recordActivity,
  recordStatus,
  type AiActivity,
} from '../platform/aiActivity';
import { Icon } from './Icon';

// Keep only a summary of previous tool calls. Only the active preview needs the items and token.
type Reply =
  | { kind: 'pending'; progress?: string; draft?: string }
  | AiScriptOffer
  | AiScriptResult
  | { kind: 'scriptDeclined' }
  | { kind: 'text'; text: string }
  | {
      kind: 'questions';
      questions: AiQuestion[];
      initialAnswers?: string[];
      error?: string;
      originalText?: string;
    }
  | { kind: 'skipped'; questions: AiQuestion[] }
  | { kind: 'error'; key: string; checked?: number }
  | {
      kind: 'history';
      resultId: string;
      searchSummary?: string;
      total: number;
      filters: HistoryResult['filters'];
      feedback?: string;
      scan?: ScanOffer;
    };

interface AiTurn {
  activity?: AiActivity;
  id: string;
  prompt: string;
  restored?: boolean;
  localCommand?: boolean;
  options: AiModelOptions;
  clarifications: AiClarification[];
  attachedClips: AttachedClip[];
  reply: Reply;
}

function fitPromptHeight(element: HTMLTextAreaElement) {
  element.style.height = 'auto';
  element.style.height = `${Math.min(element.scrollHeight, 84)}px`;
}

function UserMessage({ text, clips }: { text: string; clips?: readonly AttachedClip[] }) {
  const summary = clips && clips.length > 0 ? describeAttachedClips(clips, t) : null;
  return (
    <div className="ai-message ai-message--user" data-role="user">
      <div className="ai-message-role">
        <strong>{t('ai_role_user')}</strong>
      </div>
      <p className="ai-message-text">{text}</p>
      {summary && (
        <span className="ai-message-attached" title={summary.title}>
          <Icon name="paperclip" size={11} />
          <span>{summary.messageLabel}</span>
        </span>
      )}
    </div>
  );
}

function AssistantLabel() {
  return (
    <div className="ai-message-role">
      <Icon name="robot" size={13} className="ai-target-icon" />
      <strong>{t('ai_role_assistant')}</strong>
    </div>
  );
}

const QUICK_PROMPTS = [
  { id: 'translate', labelKey: 'ai_quick_translate', promptKey: 'ai_prompt_translate' },
  { id: 'summarize', labelKey: 'ai_quick_summarize', promptKey: 'ai_prompt_summarize' },
  { id: 'polish', labelKey: 'ai_quick_polish', promptKey: 'ai_prompt_polish' },
] as const;
const IMAGE_PROMPTS = [
  { id: 'read', labelKey: 'ai_quick_read', promptKey: 'ai_prompt_read' },
  { id: 'translate', labelKey: 'ai_quick_translate', promptKey: 'ai_prompt_image_translate' },
  { id: 'describe', labelKey: 'ai_quick_describe', promptKey: 'ai_prompt_describe' },
] as const;
const IMAGE_PROMPTS_MANY = [
  { id: 'read', labelKey: 'ai_quick_read', promptKey: 'ai_prompt_read_many' },
  {
    id: 'translate',
    labelKey: 'ai_quick_translate',
    promptKey: 'ai_prompt_image_translate_many',
  },
  { id: 'describe', labelKey: 'ai_quick_describe', promptKey: 'ai_prompt_describe_many' },
] as const;

export interface AiAssistantBarProps {
  exclusions?: ResultMask;
  visible?: boolean;
  settings: AiSettingsSnapshot;
  refreshSettings: () => Promise<void>;
  panelRef?: RefObject<HTMLElement | null>;
  attachmentRequest: AttachedClip[] | null;
  thumbnails: Readonly<Record<string, string>>;
  onAttachmentHandled: () => void;
  savingDisabled?: boolean;
  preview: AiPreview | null;
  onPreviewChange: (preview: AiPreview | null) => void;
  onOpenSettings: () => void;
  onSaveResult: (text: string) => Promise<boolean>;
  onNotify: (message: string) => void;
}

export default function AiAssistantBar({
  exclusions,
  visible = true,
  settings,
  refreshSettings,
  panelRef,
  attachmentRequest,
  thumbnails,
  onAttachmentHandled,
  savingDisabled = false,
  preview,
  onPreviewChange,
  onOpenSettings,
  onSaveResult,
  onNotify,
}: AiAssistantBarProps) {
  const [prompt, updatePrompt] = useState('');
  const [inputHistory] = useState(() => new AiInputHistory());
  const [recalling, setRecalling] = useState(false);

  function setPrompt(value: string) {
    inputHistory.reset();
    setRecalling(false);
    updatePrompt(value);
  }

  const [recentOpen, setRecentOpen] = useState(false);
  const [commandIndex, setCommandIndex] = useState(0);
  const [inputFocused, setInputFocused] = useState(false);
  const [selection, setSelection] = useState(() => aiModelOptions(settings));
  const [attachedClips, setAttachedClips] = useState<AttachedClip[]>([]);
  useEffect(() => {
    if (!exclusions) return;
    const hidden = new Set(exclusions.ids);
    setAttachedClips((current) => current.filter((clip) => !hidden.has(clip.id)));
  }, [exclusions]);
  const [expandedId, setExpandedId] = useState<string>();
  const [turns, setTurns] = useState<AiTurn[]>([]);
  const [copying, setCopying] = useState(false);
  const [saving, setSaving] = useState(false);
  const latest = turns[turns.length - 1];
  const generating = latest?.reply.kind === 'pending';
  const [now, setNow] = useState(Date.now);
  const [showJump, setShowJump] = useState(false);
  const scroll = useRef<ChatScroll | null>(null);
  const jumpToLatest = () => scroll.current?.jumpToLatest();
  useEffect(() => {
    if (!visible || !generating) return;
    setNow(Date.now());
    const interval = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(interval);
  }, [visible, generating]);
  const awaitingAnswers = latest?.reply.kind === 'questions';
  const history = preview?.kind === 'history' ? preview : null;
  const previousResult = useRef<{ id: string; generation?: number } | null>(null);
  // Closing the preview or receiving an intervening text reply must not release
  // the last searchable snapshot. It belongs to the conversation, not the panel.
  function releasePreviousResult() {
    const previous = previousResult.current;
    previousResult.current = null;
    if (previous) void aiClient.cancel(previous.id).catch(() => {});
  }
  useEffect(() => {
    if (history && !history.trash && visible) {
      if (previousResult.current?.id !== history.requestId) releasePreviousResult();
      previousResult.current = { id: history.requestId, generation: exclusions?.generation };
    }
  }, [history, visible, exclusions]);
  const attachedKind =
    attachedClips.length > 0 ? (attachedClips[0]!.type === 'image' ? 'image' : 'text') : null;

  const inputRef = useRef<HTMLTextAreaElement>(null);
  const threadRef = useRef<HTMLDivElement>(null);
  const scanConfirmRef = useRef<HTMLButtonElement>(null);
  const questionRef = useRef<HTMLDivElement>(null);
  const composingRef = useRef(false);
  const mountedRef = useRef(true);
  const visibleRef = useRef(visible);
  visibleRef.current = visible;
  const sessionEpochRef = useRef(0);
  const lastTrashIdRef = useRef<string | null>(null);
  // The desktop also holds the last completed reply for copy or Trash approval.
  const active = useRef<{
    id: string;
    pending: boolean;
    retry?: AiTurn;
    checked?: number;
    scan?: 'running' | 'pausing';
    sentClips?: AttachedClip[];
  } | null>(null);
  const settingsRevision = useRef(settings.revision);

  function releaseRequest() {
    const request = active.current;
    active.current = null;
    if (request) void aiClient.cancel(request.id).catch(() => {});
  }

  function resetConversation() {
    releasePreviousResult();
    sessionEpochRef.current += 1;
    releaseRequest();
    inputHistory.clear();
    setPrompt('');
    setCommandIndex(0);
    setRecentOpen(false);
    setAttachedClips([]);
    setExpandedId(undefined);
    setTurns([]);
    onPreviewChange(null);
  }

  function startNewConversation() {
    resetConversation();
    focusInput();
  }

  const activeTrashId = history?.trash && history.token ? history.requestId : null;
  useEffect(() => {
    const previous = lastTrashIdRef.current;
    lastTrashIdRef.current = activeTrashId;
    if (previous && !activeTrashId && active.current?.id === previous && !active.current.pending) {
      releaseRequest();
      setTurns((current) => {
        const last = current[current.length - 1];
        if (!last || last.id !== previous || last.reply.kind !== 'history' || last.reply.feedback)
          return current;
        return [
          ...current.slice(0, -1),
          { ...last, reply: { ...last.reply, feedback: t('ai_trash_cancelled') } },
        ];
      });
    }
  }, [activeTrashId]);

  const resetForSettings = useEffectEvent(() => {
    resetConversation();
    setSelection(aiModelOptions(settings));
  });
  useEffect(() => {
    if (settingsRevision.current === settings.revision) return;
    settingsRevision.current = settings.revision;
    resetForSettings();
  }, [settings.revision]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      releaseRequest();
      releasePreviousResult();
    };
  }, []);

  const dismissScript = useEffectEvent(() => declineScript());
  useEffect(() => {
    if (!visible) {
      dismissScript();
      setInputFocused(false);
      return;
    }
    const frame = requestAnimationFrame(() => {
      if (
        !visibleRef.current ||
        questionRef.current ||
        document.activeElement?.matches('[role="tab"]')
      )
        return;
      inputRef.current?.focus({ preventScroll: true });
    });
    return () => cancelAnimationFrame(frame);
  }, [visible]);

  useEffect(() => {
    const element = inputRef.current;
    if (!visible || !element || awaitingAnswers) return;
    fitPromptHeight(element);
  }, [prompt, awaitingAnswers, visible]);

  useEffect(() => {
    const panel = panelRef?.current;
    const element = inputRef.current;
    if (!visible || !panel || !element || awaitingAnswers) return;
    // Observe the fixed panel bounds so wrapping the draft can't trigger a resize loop.
    const observer = new ResizeObserver(() => fitPromptHeight(element));
    observer.observe(panel);
    return () => observer.disconnect();
  }, [panelRef, awaitingAnswers, visible]);

  useEffect(() => {
    if (!visible) return;
    const element = threadRef.current;
    if (!element) return;
    if (questionRef.current) {
      // A long form should open at the first question, even in the smallest window.
      questionRef.current.scrollIntoView({ block: 'start' });
      if (document.activeElement === document.body && document.hasFocus())
        questionRef.current.focus({ preventScroll: true });
      return;
    }
    const controller = new ChatScroll(element, element, setShowJump);
    scroll.current = controller;
    setShowJump(false);
    return () => {
      controller.destroy();
      scroll.current = null;
    };
  }, [visible, awaitingAnswers, latest?.id]);

  const targetSettings = { ...settings, ...aiModelOptions(selection) };
  const readiness = getAiReadiness(settings, true);
  const command = parseAiCommand(prompt);
  const imageSearch: ImageSearch | undefined =
    command?.name === 'image' ? 'object' : command?.name === 'ocr' ? 'text' : undefined;
  const localOnly = !!imageSearch && readiness === 'missing_key';
  const commandChoices =
    command && !recalling && inputFocused && !generating && !awaitingAnswers && !recentOpen
      ? matchingAiCommands(prompt)
      : [];
  const activeCommand = commandIndex < commandChoices.length ? commandIndex : 0;
  const canSubmit =
    (!!command ||
      localOnly ||
      (readiness === 'ready' && getAiReadiness(targetSettings, true) === 'ready')) &&
    (!generating || command?.name === 'new' || command?.name === 'clear') &&
    !awaitingAnswers &&
    prompt.trim().length > 0;
  const target = describeAiTarget(targetSettings, t);

  function focusInput(caret: 'end' | 'preserve' = 'end', requireWindowFocus = false) {
    if (!visibleRef.current) return;
    if (requireWindowFocus && (document.visibilityState === 'hidden' || !document.hasFocus()))
      return;
    requestAnimationFrame(() => {
      if (!visibleRef.current) return;
      if (requireWindowFocus && (document.visibilityState === 'hidden' || !document.hasFocus()))
        return;
      const element = inputRef.current;
      if (!element) return;
      element.focus({ preventScroll: true });
      if (caret === 'end') element.setSelectionRange(element.value.length, element.value.length);
    });
  }

  function applyQuickPrompt(promptKey: string) {
    if (generating) return;
    revokeApproval();
    setPrompt(t(promptKey));
    focusInput();
  }

  const receiveAttachments = useEffectEvent((incoming: AttachedClip[]) => {
    onAttachmentHandled();
    const next = mergeAiAttachments(attachedClips, incoming);
    if (!next.ok) return onNotify(describeAttachmentRejection(next.reason, t));
    if (!generating && !awaitingAnswers) revokeApproval();
    setRecentOpen(false);
    setAttachedClips(next.clips);
    if (!awaitingAnswers) focusInput('preserve');
  });

  useEffect(() => {
    if (attachmentRequest) receiveAttachments(attachmentRequest);
  }, [attachmentRequest]);

  function removeAttachment(id: string) {
    if (!generating && !awaitingAnswers) revokeApproval();
    setAttachedClips((current) => current.filter((clip) => clip.id !== id));
    if (!awaitingAnswers) focusInput('preserve');
  }

  function finishTurn(id: string, reply: Reply) {
    const finishedAt = Date.now();
    setTurns((current) =>
      current.map((turn) => {
        if (turn.id !== id) return turn;
        let activity = turn.activity;
        if (reply.kind === 'pending' && reply.progress) {
          activity = recordActivity(activity, reply.progress);
        } else if (activity && !activity.finishedAt) {
          activity = { ...activity, finishedAt };
        }
        return { ...turn, reply, activity };
      }),
    );
  }

  function finishHistory(message?: string, keepPreview = false) {
    if (!history) return;
    if (message && latest?.id === history.requestId && latest.reply.kind === 'history')
      finishTurn(latest.id, { ...latest.reply, feedback: message });
    // A late confirmation can update its turn, but cannot dismiss a newer preview.
    if (keepPreview || (message && active.current?.id !== history.requestId)) return;
    if (active.current?.id === history.requestId) releaseRequest();
    onPreviewChange(null);
    if (document.activeElement !== inputRef.current) focusInput('end', true);
  }

  function revokeApproval() {
    if (latest?.reply.kind === 'script') declineScript();
    if (latest?.reply.kind === 'history' && latest.reply.scan) {
      if (active.current?.id === latest.id) releaseRequest();
      finishTurn(latest.id, {
        ...latest.reply,
        scan: undefined,
        feedback: t(
          latest.reply.scan.kind === 'text' ? 'ai_text_scan_stopped' : 'ai_scan_stopped',
          { 0: latest.reply.total },
        ),
      });
    }
    revokeTrashApproval();
  }

  function revokeTrashApproval() {
    if (!history?.token) return;
    if (active.current?.id === history.requestId) releaseRequest();
    if (latest?.reply.kind === 'history' && !latest.reply.feedback)
      finishHistory(t('ai_trash_cancelled'), true);
    // Keep the rows in place, but editing the prompt permanently revokes approval.
    onPreviewChange({ ...history, token: null });
  }

  function dismissHistory() {
    const failed = latest?.reply.kind === 'history' && latest.reply.feedback;
    finishHistory(history?.token && !failed ? t('ai_trash_cancelled') : undefined);
  }

  function failRequest(key: string) {
    const request = active.current;
    if (!request?.pending) return;
    releaseRequest();
    const { retry, id } = request;
    if (retry?.reply.kind === 'questions') {
      const restored: AiTurn = { ...retry, id, reply: { ...retry.reply, error: key } };
      setTurns((current) => current.map((turn) => (turn.id === id ? restored : turn)));
    } else {
      // Never replace a new draft queued from the context menu while this turn was running.
      const sent = request.sentClips;
      if (sent?.length) setAttachedClips((current) => (current.length ? current : sent));
      finishTurn(id, { kind: 'error', key, checked: request.checked });
      focusInput('end', true);
    }
  }

  function stopRequest() {
    const request = active.current;
    if (!request?.pending) return;
    if (!request.scan) return failRequest('ai_error_cancelled');
    if (request.scan === 'pausing') return;
    // The in-flight call returns the matches and a new offer after cancellation.
    request.scan = 'pausing';
    void aiClient.pauseScan(request.id).catch((error) => {
      if (active.current === request) failRequest(aiErrorMessageKey(error));
    });
  }

  function skipQuestions() {
    if (!latest || latest.reply.kind !== 'questions' || active.current?.pending) return;
    if (latest.reply.originalText && active.current?.id === latest.id) {
      const reply = { kind: 'text', text: latest.reply.originalText } as const;
      finishTurn(latest.id, reply);
      if (latest.attachedClips.length > 0) onPreviewChange(reply);
    } else {
      releaseRequest();
      finishTurn(latest.id, { kind: 'skipped', questions: latest.reply.questions });
    }
    focusInput();
  }

  function declineScript() {
    if (
      latest?.reply.kind !== 'script' ||
      active.current?.id !== latest.id ||
      active.current.pending
    )
      return;
    releaseRequest();
    finishTurn(latest.id, { kind: 'scriptDeclined' });
    focusInput();
  }

  function showScriptResult(id: string, result: AiScriptResult, hasAttachments: boolean) {
    active.current = { id, pending: false };
    // Keep local output out of the history sent to the model on the next turn.
    finishTurn(id, result);
    onPreviewChange(hasAttachments ? { kind: 'text', text: result.text } : null);
  }

  async function confirmScript() {
    if (
      !visibleRef.current ||
      latest?.reply.kind !== 'script' ||
      active.current?.id !== latest.id ||
      active.current.pending
    )
      return;
    const request = { id: latest.id, pending: true };
    active.current = request;
    finishTurn(request.id, { kind: 'pending', progress: t('ai_script_running') });
    focusInput();
    try {
      const result = await aiClient.confirmScript(request.id, latest.reply.token);
      if (active.current !== request || settingsRevision.current !== settings.revision) return;
      showScriptResult(request.id, result, latest.attachedClips.length > 0);
    } catch (failure) {
      if (active.current === request) failRequest(aiErrorMessageKey(failure));
    }
  }

  function showHistory(id: string, output: HistoryResult, resultId = id) {
    const { filters, total, scan } = output;
    active.current = output.trash || scan ? { id, pending: false } : null;
    const searchSummary = summarizeAiSearch(output);
    finishTurn(id, { kind: 'history', resultId, filters, total, scan, searchSummary });
    // Before consent, keep the prior view. Once a scan has run, even an
    // empty partial result must not accidentally refine an older search.
    if (scan && !total && !scan.interrupted && scan.remaining === scan.total) return;
    setExpandedId(undefined);
    onPreviewChange({ ...output, requestId: scan?.token ?? id, resultId });
  }

  async function scanImages(count: number) {
    if (
      latest?.reply.kind !== 'history' ||
      !latest.reply.scan ||
      active.current?.id !== latest.id ||
      active.current.pending
    )
      return;
    const { token, kind } = latest.reply.scan;
    const { filters, resultId } = latest.reply;
    const id = createRequestId();
    const epoch = sessionEpochRef.current;
    let hits = latest.reply.total;
    const pending = (done: number, batch = 0) => ({
      kind: 'pending' as const,
      progress:
        t(
          kind === 'text'
            ? batch
              ? 'ai_text_scan_batch'
              : 'ai_text_scan_progress'
            : batch
              ? 'ai_scan_batch'
              : 'ai_scan_progress',
          { 0: done, 1: count, 2: batch },
        ) +
        ' · ' +
        t('ai_step_found', { 0: hits }),
    });
    active.current = { id, pending: true, scan: 'running' };
    const activity = beginActivity(pending(0).progress);
    setTurns((current) => [
      ...current.slice(0, -1),
      { ...latest, id, activity, reply: pending(0) },
    ]);
    try {
      const result = await aiClient.scanImages(id, token, count, ({ checked, batch, preview }) => {
        if (
          active.current?.id === id &&
          active.current.pending &&
          sessionEpochRef.current === epoch
        ) {
          if (kind !== 'text') active.current.checked = checked;
          if (preview) hits = preview.page.total;
          finishTurn(id, pending(checked, batch));
          if (preview && settingsRevision.current === settings.revision) {
            onPreviewChange({
              kind: 'history',
              trash: false,
              token: null,
              filters,
              requestId: preview.id,
              resultId,
              ...preview.page,
            });
          }
        }
      });
      if (
        active.current?.id === id &&
        sessionEpochRef.current === epoch &&
        settingsRevision.current === settings.revision
      )
        showHistory(id, result, resultId);
    } catch (failure) {
      if (active.current?.id !== id || sessionEpochRef.current !== epoch) return;
      failRequest(aiErrorMessageKey(failure));
      if (!latest.restored) updatePrompt((current) => current || latest.prompt);
    }
  }

  async function runLocalSearch(search: LocalSearch, label: string) {
    if (active.current?.pending || awaitingAnswers) return;
    setRecentOpen(false);
    revokeApproval();
    releaseRequest();
    const id = createRequestId();
    const epoch = sessionEpochRef.current;
    active.current = { id, pending: true };
    const options = aiModelOptions(selection);
    setTurns((current) => [
      ...current,
      {
        id,
        prompt: label,
        restored: search.kind === 'recent',
        localCommand: true,
        options,
        clarifications: [],
        attachedClips: [],
        reply: { kind: 'pending' },
      },
    ]);
    try {
      const result = await aiClient.localSearch(id, settings.revision, options, search);
      if (
        active.current?.id !== id ||
        sessionEpochRef.current !== epoch ||
        settingsRevision.current !== settings.revision
      )
        return;
      if (search.kind === 'recent' && result.scan && !result.total) onPreviewChange(null);
      showHistory(id, result);
    } catch (failure) {
      if (active.current?.id === id && sessionEpochRef.current === epoch)
        failRequest(aiErrorMessageKey(failure));
    }
  }

  function runCommand(name: AiCommandName | 'unknown', argument = '') {
    if (name === 'new' || name === 'clear') {
      if (argument) {
        onNotify(t('ai_command_invalid'));
        return;
      }
      startNewConversation();
      return;
    }
    if (active.current?.pending || awaitingAnswers) return;
    if (name === 'unknown' || (argument && !['search', 'model', 'effort'].includes(name))) {
      onNotify(t('ai_command_invalid'));
      return;
    }
    revokeApproval();
    setCommandIndex(0);
    setPrompt('');
    if (name === 'help' || name === 'image' || name === 'ocr' || (name === 'search' && !argument)) {
      setPrompt(name === 'help' ? '/' : '/' + name + ' ');
      focusInput();
    } else if (name === 'history') {
      inputHistory.submit('/history');
      setRecentOpen(true);
    } else if (name === 'list' || name === 'search') {
      const label = name === 'list' ? '/list' : '/search ' + argument;
      inputHistory.submit(label);
      void runLocalSearch(
        name === 'list' ? { kind: 'list' } : { kind: 'search', query: argument },
        label,
      );
    } else if (name === 'status') {
      inputHistory.submit('/status');
      onNotify(
        target.summary +
          ' · ' +
          t('ai_thinking_level', { 0: t('ai_effort_' + (selection.reasoningEffort || 'default')) }),
      );
    } else {
      const select = document.getElementById(
        name === 'model' ? 'ai-chat-model-select' : 'ai-chat-effort',
      ) as HTMLSelectElement | null;
      if (!select) return onNotify(t(setupStatusKey));
      if (!argument) {
        if (select.disabled) return onNotify(t('ai_command_no_effort'));
        select.focus();
        try {
          select.showPicker?.();
        } catch {
          /* Keyboard selection still works. */
        }
      } else if (name === 'model') {
        if (
          new TextEncoder().encode(argument).length > 256 ||
          /[\r\n\t]/.test(argument) ||
          argument.startsWith('-')
        ) {
          setPrompt('/model ' + argument);
          return onNotify(t('ai_command_invalid'));
        }
        inputHistory.submit('/model ' + argument);
        // A new model may have different supported reasoning levels.
        setSelection({ model: argument === 'default' ? settings.model : argument });
      } else {
        const level = argument === 'default' ? '' : argument.toLowerCase();
        if (![...select.options].some((o) => o.value === level)) {
          setPrompt('/effort ' + argument);
          return onNotify(t('ai_command_invalid'));
        }
        inputHistory.submit('/effort ' + argument);
        setSelection({ ...selection, reasoningEffort: level || undefined });
      }
    }
  }

  async function handleSubmit(answers?: string[]) {
    if (!answers && command && (!imageSearch || (imageSearch === 'object' && !command.argument)))
      return runCommand(command.name, command.argument);
    if (active.current?.pending || (!localOnly && readiness !== 'ready')) return;
    const id = createRequestId();
    let retry: AiTurn | undefined;
    let question = imageSearch && command ? command.argument : prompt.trim();
    if (!imageSearch && question.startsWith('//')) question = question.slice(1);
    let clarifications: AiClarification[] = [];
    if (answers) {
      if (!latest || latest.reply.kind !== 'questions') return;
      const { questions } = latest.reply;
      if (questions.length !== answers.length || answers.some((answer) => !answer.trim())) return;
      question = latest.prompt;
      clarifications = [
        ...latest.clarifications,
        ...questions.map(({ title }, index) => ({
          question: title,
          answer: answers[index]!.trim(),
        })),
      ];
      retry = { ...latest, reply: { ...latest.reply, initialAnswers: answers } };
    } else if (!canSubmit) return;
    const options = retry?.options ?? aiModelOptions(selection);
    // Only an ordinary new chat message consumes the queue. Follow-ups reuse their own snapshot.
    const turnAttachments = (retry?.attachedClips ?? (imageSearch ? [] : attachedClips)).filter(
      (clip) => !exclusions?.ids.includes(clip.id),
    );
    if (!answers && !turnAttachments.length) {
      const continuing = isAiContinuation(question);
      if (
        latest?.reply.kind === 'history' &&
        latest.reply.scan &&
        active.current?.id === latest.id &&
        ((!imageSearch && continuing) ||
          (latest.reply.scan.interrupted && prompt.trim() === latest.prompt))
      ) {
        // The user can continue locally without a fresh planning request. Sending
        // the next batch still requires the separate, explicit confirmation.
        inputHistory.submit(prompt);
        setPrompt('');
        setRecentOpen(false);
        jumpToLatest();
        scanConfirmRef.current?.focus();
        return;
      }
    }
    const historyTurns =
      !answers && imageSearch
        ? []
        : extractAiConversationHistory(answers ? turns.slice(0, -1) : turns);
    const epoch = sessionEpochRef.current;
    revokeApproval();
    releaseRequest();
    active.current = { id, pending: true, retry, sentClips: retry ? undefined : turnAttachments };
    const activity = beginActivity(t(imageSearch ? 'ai_step_searching' : 'ai_step_preparing'));
    if (!answers) {
      if (turnAttachments.length) setAttachedClips([]);
      inputHistory.submit(prompt);
      setPrompt('');
    }
    setTurns((current) => [
      ...(answers ? current.slice(0, -1) : current),
      {
        id,
        prompt: imageSearch && !answers ? prompt.trim() : question,
        localCommand: !answers && !!imageSearch,
        options,
        clarifications,
        attachedClips: turnAttachments,
        activity,
        reply: { kind: 'pending' },
      },
    ]);
    focusInput();
    try {
      const output = await aiClient.generate(
        {
          requestId: id,
          exclusionGeneration: turnAttachments.length ? exclusions?.generation : undefined,
          previousResult: previousResult.current ?? undefined,
          revision: settings.revision,
          options,
          prompt: question,
          clarifications,
          history: historyTurns.length ? historyTurns : undefined,
          ...buildAiAttachmentPayload(turnAttachments),
          imageSearch: answers ? undefined : imageSearch,
        },
        (delta) => {
          if (
            !delta ||
            active.current?.id !== id ||
            !active.current.pending ||
            sessionEpochRef.current !== epoch ||
            settingsRevision.current !== settings.revision
          )
            return;
          setTurns((current) =>
            current.map((turn) =>
              turn.id === id && turn.reply.kind === 'pending'
                ? {
                    ...turn,
                    activity: recordActivity(turn.activity, t('ai_step_writing')),
                    reply: { ...turn.reply, draft: (turn.reply.draft ?? '') + delta },
                  }
                : turn,
            ),
          );
        },
        (event) => {
          if (
            active.current?.id !== id ||
            !active.current.pending ||
            sessionEpochRef.current !== epoch ||
            settingsRevision.current !== settings.revision
          )
            return;
          setTurns((current) =>
            current.map((turn) =>
              turn.id === id && turn.reply.kind === 'pending'
                ? { ...turn, activity: recordStatus(turn.activity, event) }
                : turn,
            ),
          );
        },
      );
      if (
        active.current?.id !== id ||
        sessionEpochRef.current !== epoch ||
        settingsRevision.current !== settings.revision
      )
        return;
      active.current = { id, pending: false };
      if (output.kind === 'history') {
        showHistory(id, output);
      } else if (output.kind === 'scriptResult') {
        showScriptResult(id, output, turnAttachments.length > 0);
      } else if (output.kind === 'script' && !visibleRef.current) {
        releaseRequest();
        finishTurn(id, { kind: 'scriptDeclined' });
      } else if (output.kind === 'text') {
        const question = listedAiQuestion(output.text);
        if (question) {
          finishTurn(id, { kind: 'questions', questions: [question], originalText: output.text });
        } else {
          finishTurn(id, output);
          onPreviewChange(turnAttachments.length > 0 ? output : null);
        }
      } else {
        finishTurn(id, output);
      }
    } catch (failure) {
      if (active.current?.id !== id || sessionEpochRef.current !== epoch) return;
      const code = parseAiErrorCode(failure);
      failRequest(
        code === 'limit' && turnAttachments.length > 1
          ? 'ai_batch_limit'
          : aiErrorMessageKey(failure),
      );
      if (!answers) updatePrompt((current) => current || prompt);
      if (code === 'changed' || code === 'disabled' || code === 'key' || code === 'config') {
        void refreshSettings();
      }
    }
  }

  function handleKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (
      event.nativeEvent.isComposing ||
      event.keyCode === 229 ||
      event.key === 'Process' ||
      composingRef.current
    ) {
      return;
    }
    const plain = !event.shiftKey && !event.altKey && !event.metaKey && !event.ctrlKey;
    if (commandChoices.length && plain) {
      if (event.key === 'Escape') {
        event.stopPropagation();
        event.preventDefault();
        setPrompt('');
        return;
      }
      if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
        event.preventDefault();
        setCommandIndex(
          (activeCommand + (event.key === 'ArrowDown' ? 1 : -1) + commandChoices.length) %
            commandChoices.length,
        );
        return;
      }
      if (
        event.key === 'Tab' ||
        (event.key === 'Enter' && !['/help', '/ocr'].includes(prompt.trim().toLowerCase()))
      ) {
        event.preventDefault();
        if (event.repeat) return;
        const choice = commandChoices[activeCommand]!;
        if (
          event.key === 'Tab' ||
          ((choice === 'clear' || choice === 'new') && prompt.trim().toLowerCase() !== '/' + choice)
        ) {
          setPrompt('/' + choice + ' ');
          setCommandIndex(0);
        } else runCommand(choice);
        return;
      }
    }
    if (plain && !generating && (event.key === 'ArrowUp' || event.key === 'ArrowDown')) {
      const { selectionStart, selectionEnd } = event.currentTarget;
      const up = event.key === 'ArrowUp';
      // Let the textarea navigate within multiline text and collapse selections normally.
      if (
        selectionStart !== selectionEnd ||
        (up ? prompt.slice(0, selectionStart) : prompt.slice(selectionEnd)).includes('\n')
      )
        return;
      const value = inputHistory.move(up ? -1 : 1, prompt);
      if (value === undefined) return;
      event.preventDefault();
      revokeTrashApproval();
      setRecalling(true);
      updatePrompt(value);
      setCommandIndex(0);
      focusInput();
      return;
    }
    if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault();
      if (!event.repeat && canSubmit) void handleSubmit();
    }
  }

  async function handleCopy(text: string) {
    if (copying) return;
    setCopying(true);
    try {
      await aiClient.copyResult(text);
      if (mountedRef.current) onNotify(t('ai_result_copied'));
    } catch (failure) {
      if (mountedRef.current) onNotify(t(aiErrorMessageKey(failure)));
    } finally {
      if (mountedRef.current) setCopying(false);
    }
  }

  async function handleSave(turn: AiTurn) {
    if (
      (turn.reply.kind !== 'text' && turn.reply.kind !== 'scriptResult') ||
      saving ||
      savingDisabled
    )
      return;
    const epoch = sessionEpochRef.current;
    setSaving(true);
    try {
      const saved = await onSaveResult(turn.reply.text);
      if (mountedRef.current && saved) {
        onNotify(t('ai_result_saved'));
        if (active.current?.id === turn.id && sessionEpochRef.current === epoch)
          onPreviewChange(null);
      }
    } finally {
      if (mountedRef.current) setSaving(false);
    }
  }

  const setupStatusKey =
    readiness === 'disabled'
      ? 'ai_disabled_status'
      : readiness === 'missing_key'
        ? 'ai_key_required_status'
        : 'ai_not_configured_status';

  const panel = (
    <section
      ref={panelRef}
      id="ai-assistant-panel"
      data-preserve-session={!!(turns.length || prompt || attachedClips.length || preview)}
      className="ai-panel"
      hidden={!visible}
      aria-hidden={!visible || undefined}
      aria-label={t('ai_assistant')}
      data-testid="ai-assistant-panel"
    >
      <div className="ai-panel-header">
        <div className={`ai-target-info ${readiness === 'ready' ? '' : 'ai-target-setup'}`}>
          <Icon name="robot" size={14} className="ai-target-icon" />
          {readiness === 'ready' ? (
            <span className="ai-target-text" title={target.summary}>
              <strong>{target.primary}</strong>
              {target.secondary && (
                <span className={target.usesDefaultModel ? 'ai-target-detail' : 'ai-target-host'}>
                  {target.secondary}
                </span>
              )}
            </span>
          ) : (
            <>
              <span className="ai-status-pill ai-status-pill--warn">{t(setupStatusKey)}</span>
              {target.summary && (
                <span className="ai-target-host" title={target.summary}>
                  {target.summary}
                </span>
              )}
              <button
                type="button"
                className="ai-inline-link"
                data-testid="ai-guide-settings"
                onClick={onOpenSettings}
              >
                {t('ai_open_settings')}
              </button>
            </>
          )}
        </div>
        <div className="ai-header-actions">
          <button
            type="button"
            className="icon-button ai-header-button"
            aria-label={t('ai_new_conversation')}
            title={t('ai_new_conversation')}
            disabled={!turns.length && !prompt && !attachedClips.length && !preview}
            data-testid="ai-new"
            onClick={startNewConversation}
          >
            <Icon name="plus" size={14} />
          </button>
          <button
            type="button"
            className="icon-button ai-header-button"
            aria-label={t('ai_recent')}
            title={t('ai_recent')}
            disabled={generating || awaitingAnswers}
            aria-expanded={recentOpen}
            data-testid="ai-recent"
            onClick={() => setRecentOpen(!recentOpen)}
          >
            <Icon name="history" size={14} />
          </button>
          {readiness === 'ready' && (
            <button
              type="button"
              className="icon-button ai-header-button"
              aria-label={t('ai_open_settings')}
              title={t('ai_open_settings')}
              onClick={onOpenSettings}
            >
              <Icon name="settings" size={14} />
            </button>
          )}
        </div>
      </div>

      {recentOpen && (
        <AiRecentSearches
          onClose={() => setRecentOpen(false)}
          onOpen={({ id, filters }) =>
            void runLocalSearch({ kind: 'recent', id }, formatAiHistoryFilters(filters))
          }
        />
      )}
      <div className="ai-thread-wrap">
        <div
          ref={threadRef}
          className="ai-thread"
          role="log"
          tabIndex={0}
          aria-live="polite"
          aria-label={t('ai_thread_region')}
          data-testid="ai-thread"
        >
          {turns.length === 0 && attachedClips.length === 0 ? (
            <div className="ai-thread-empty">
              <Icon name="robot" size={20} className="ai-target-icon" />
              <p>{t('ai_thread_empty')}</p>
            </div>
          ) : (
            turns.map((turn) => {
              const { reply } = turn;
              const hasText = reply.kind === 'text' || reply.kind === 'scriptResult';
              const isLatest = turn === latest;
              const currentHistory = isLatest ? history : null;
              const cancelled = reply.kind === 'error' && reply.key === 'ai_error_cancelled';
              return (
                <div className="ai-turn" key={turn.id}>
                  <UserMessage
                    text={turn.prompt || t('ai_image_any_text')}
                    clips={turn.attachedClips}
                  />
                  {turn.clarifications.map(({ question, answer }, index) => (
                    <Fragment key={index}>
                      <div className="ai-message ai-message--assistant" data-role="assistant">
                        <AssistantLabel />
                        <p className="ai-message-text">{question}</p>
                      </div>
                      <UserMessage text={answer} />
                    </Fragment>
                  ))}
                  {reply.kind === 'error' ? (
                    <>
                      {turn.activity && turn.activity.steps.length > 0 && (
                        <AiActivityView activity={turn.activity} running={false} now={now} />
                      )}
                      <div
                        className={`ai-feedback ${cancelled ? 'ai-feedback--muted' : 'ai-feedback--error'}`}
                        role={cancelled ? 'status' : 'alert'}
                        data-testid={isLatest ? 'ai-error' : undefined}
                      >
                        <span>
                          {t(reply.key)}
                          {reply.checked ? ' ' + t('ai_scan_saved', { 0: reply.checked }) : ''}
                        </span>
                      </div>
                    </>
                  ) : (
                    <div
                      ref={reply.kind === 'questions' ? questionRef : undefined}
                      tabIndex={reply.kind === 'questions' ? -1 : undefined}
                      className="ai-message ai-message--assistant"
                      data-role="assistant"
                      data-testid={isLatest && hasText ? 'ai-result' : undefined}
                    >
                      <AssistantLabel />
                      {turn.activity && turn.activity.steps.length > 0 ? (
                        <AiActivityView
                          activity={turn.activity}
                          running={reply.kind === 'pending'}
                          now={now}
                        />
                      ) : (
                        reply.kind === 'pending' && (
                          <div className="ai-status-line" role="status">
                            <span className="ai-spinner" aria-hidden="true" />
                            <span>{reply.progress ?? t('ai_generating')}</span>
                          </div>
                        )
                      )}
                      {reply.kind === 'questions' && isLatest && (
                        <>
                          {reply.error && (
                            <div
                              role="alert"
                              className="ai-feedback ai-feedback--error"
                              data-testid="ai-error"
                            >
                              <span>{t(reply.error)}</span>
                            </div>
                          )}
                          <AiQuestions
                            questions={reply.questions}
                            initialAnswers={reply.initialAnswers}
                            onSubmit={(answers) => void handleSubmit(answers)}
                            onSkip={skipQuestions}
                          />
                        </>
                      )}
                      {reply.kind === 'skipped' && (
                        <>
                          <p className="ai-message-text">
                            {reply.questions.map(({ title }) => title).join('\n')}
                          </p>
                          <span className="ai-field-hint">{t('ai_questions_skipped')}</span>
                        </>
                      )}
                      {reply.kind === 'pending' && reply.draft && (
                        <pre className="ai-message-text ai-result-text">{reply.draft}</pre>
                      )}
                      {reply.kind === 'history' && (
                        <>
                          <div className="ai-message-text">
                            {reply.feedback ||
                              t(
                                reply.scan
                                  ? reply.scan.kind === 'text'
                                    ? 'ai_text_scan_hits'
                                    : 'ai_scan_hits'
                                  : currentHistory?.token
                                    ? 'ai_trash_preview'
                                    : 'ai_local_results_count',
                                { 0: reply.total },
                              )}
                          </div>
                          <div className="ai-summary-filters">
                            {formatAiHistoryFilters(reply.filters)}
                          </div>
                          {isLatest && reply.scan && readiness !== 'ready' && (
                            <span className="ai-field-hint">
                              {t(
                                reply.scan.kind === 'text'
                                  ? 'ai_text_scan_local_only'
                                  : 'ai_scan_local_only',
                                { 0: reply.scan.remaining },
                              )}
                            </span>
                          )}
                          {isLatest && reply.scan && readiness === 'ready' && (
                            <ImageScanOffer
                              key={reply.scan.token}
                              offer={reply.scan}
                              destination={target.summary}
                              confirmRef={scanConfirmRef}
                              onConfirm={(count) => void scanImages(count)}
                              onSkip={revokeApproval}
                            />
                          )}
                        </>
                      )}
                      {reply.kind === 'script' && (
                        <span role="status">{t('ai_script_pending')}</span>
                      )}
                      {reply.kind === 'scriptDeclined' && <span>{t('ai_script_declined')}</span>}
                      {reply.kind === 'scriptResult' && (
                        <span className="ai-field-hint">
                          {t('ai_script_result', { 0: reply.interpreter })}
                        </span>
                      )}
                      {hasText && (
                        <pre className="ai-message-text ai-result-text">{reply.text}</pre>
                      )}
                      {hasText && isLatest && (
                        <div className="ai-result-actions">
                          {reply.kind === 'text' &&
                            attachedClips.length === 0 &&
                            reply.text.length <= 512 &&
                            /[?？]\s*$/.test(reply.text) && (
                              <button
                                type="button"
                                className="secondary-button ai-result-btn"
                                data-testid="ai-answer-question"
                                onClick={() => {
                                  onPreviewChange(null);
                                  finishTurn(turn.id, {
                                    kind: 'questions',
                                    questions: [{ title: reply.text.trim(), options: [] }],
                                    originalText: reply.text,
                                  });
                                }}
                              >
                                {t('ai_answer_question')}
                              </button>
                            )}
                          <button
                            type="button"
                            className="secondary-button ai-result-btn"
                            disabled={copying}
                            title={t('ai_result_copy')}
                            aria-label={t('ai_result_copy')}
                            data-testid="ai-copy-result"
                            onClick={() => void handleCopy(reply.text)}
                          >
                            <Icon name="copy" size={12} />
                            <span>{t('ai_result_copy')}</span>
                          </button>
                          <button
                            type="button"
                            className="primary-button ai-result-btn"
                            disabled={saving || savingDisabled}
                            data-testid="ai-save-result"
                            onClick={() => void handleSave(turn)}
                          >
                            <Icon name="plus" size={12} />
                            <span>{t(saving ? 'ai_result_saving' : 'ai_result_save_new')}</span>
                          </button>
                        </div>
                      )}
                    </div>
                  )}
                </div>
              );
            })
          )}
        </div>
        {showJump && (
          <button
            type="button"
            className="ai-jump-latest"
            aria-label={t('ai_activity_jump_latest_label')}
            title={t('ai_activity_jump_latest_label')}
            data-testid="ai-jump-latest"
            onClick={jumpToLatest}
          >
            <span aria-hidden="true">↓</span>
            <span>{t('ai_activity_jump_latest')}</span>
          </button>
        )}
      </div>

      <AiAttachmentCards
        clips={attachedClips}
        thumbnails={thumbnails}
        onRemove={removeAttachment}
      />
      <div className="ai-composer" hidden={awaitingAnswers}>
        <AiCommandMenu commands={commandChoices} active={activeCommand} onChoose={runCommand} />
        {attachedClips.length > 0 && (
          <div className="ai-quick-chips" role="group" aria-label={t('ai_assistant')}>
            {(attachedKind === 'image'
              ? attachedClips.length > 1
                ? IMAGE_PROMPTS_MANY
                : IMAGE_PROMPTS
              : QUICK_PROMPTS
            ).map((item) => (
              <button
                key={item.id}
                data-testid={`ai-quick-${item.id}`}
                type="button"
                className="ai-chip"
                disabled={generating}
                onClick={() => applyQuickPrompt(item.promptKey)}
              >
                {t(item.labelKey)}
              </button>
            ))}
          </div>
        )}
        {readiness === 'ready' && (
          <AiModelControls
            key={settings.revision}
            compact
            provider={settings.provider}
            savedModel={settings.model}
            value={selection}
            disabled={generating}
            onChange={(next) => {
              revokeApproval();
              setSelection(next);
            }}
          />
        )}
        <div className={`ai-input-box ${generating ? 'is-busy' : ''}`}>
          <label className="sr-only" htmlFor="ai-prompt-input">
            {t('ai_prompt_label')}
          </label>
          <textarea
            ref={inputRef}
            id="ai-prompt-input"
            rows={1}
            autoComplete="off"
            spellCheck={false}
            value={prompt}
            onFocus={() => setInputFocused(true)}
            onBlur={() => setInputFocused(false)}
            placeholder={t('ai_prompt_placeholder')}
            aria-label={t('ai_prompt_label')}
            onChange={(event) => {
              if (!generating) revokeTrashApproval();
              setCommandIndex(0);
              setPrompt(event.target.value);
            }}
            onCompositionStart={() => {
              composingRef.current = true;
            }}
            onCompositionEnd={() => {
              composingRef.current = false;
            }}
            onKeyDown={handleKeyDown}
          />
          {generating ? (
            <button
              type="button"
              className="ai-action-btn ai-action-btn--cancel"
              aria-label={t('ai_cancel')}
              title={t('ai_cancel')}
              data-testid="ai-cancel"
              onClick={stopRequest}
            >
              <Icon name="stop" size={13} />
              <span>{t('ai_cancel')}</span>
            </button>
          ) : (
            <button
              type="button"
              className="ai-action-btn ai-action-btn--send"
              aria-label={t('ai_send')}
              title={t('ai_send')}
              data-testid="ai-send"
              disabled={!canSubmit}
              onClick={() => void handleSubmit()}
            >
              <Icon name="send" size={14} />
            </button>
          )}
        </div>
      </div>
    </section>
  );

  return (
    <>
      {history?.trash && (
        <AiHistoryResult
          key={history.requestId}
          result={history}
          hidden={!visible}
          expanded={expandedId}
          onExpand={setExpandedId}
          dismiss={dismissHistory}
          onTrashConfirmed={(count) => finishHistory(t('ai_trashed', { 0: count }))}
          onTrashFailed={(message) => finishHistory(message, true)}
        />
      )}
      {panel}
      {visible && latest?.reply.kind === 'script' && (
        <AiScriptDialog
          key={latest.id}
          offer={latest.reply}
          enabled={settings.allowScripts}
          onCancel={declineScript}
          onConfirm={() => void confirmScript()}
          onSettings={() => {
            declineScript();
            onOpenSettings();
          }}
        />
      )}
    </>
  );
}
