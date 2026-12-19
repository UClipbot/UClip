import { Fragment, useEffect, useRef, useState, type KeyboardEvent, type RefObject } from 'react';
import type { Clip } from '../demo/clips';
import { t } from '../i18n';
import {
  aiClient,
  aiErrorMessageKey,
  aiModelOptions,
  createRequestId,
  describeAiTarget,
  getAiReadiness,
  listedAiQuestion,
  parseAiErrorCode,
  toAttachedClip,
  type AiClarification,
  type AiModelOptions,
  type AiPreview,
  type AiQuestion,
  type AiSettingsSnapshot,
  type AttachedClip,
  type HistoryResult,
  type ImageSearch,
  type ScanOffer,
} from '../platform/ai';
import { AiHistoryResult, formatAiHistoryFilters } from './AiHistoryResult';
import { AiQuestions } from './AiQuestions';
import { AiModelControls } from './AiModelControls';
import { ImageScanOffer } from './AiImages';
import { Icon } from './Icon';

// Keep only a summary of previous tool calls. Only the active preview needs the items and token.
type Reply =
  | { kind: 'pending'; progress?: string }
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
      total: number;
      filters: HistoryResult['filters'];
      feedback?: string;
      scan?: ScanOffer;
    };

interface AiTurn {
  id: string;
  prompt: string;
  options: AiModelOptions;
  clarifications: AiClarification[];
  attachedClip: AttachedClip | null;
  reply: Reply;
}

function UserMessage({ text, clip }: { text: string; clip?: AttachedClip | null }) {
  return (
    <div className="ai-message ai-message--user" data-role="user">
      <div className="ai-message-role">
        <strong>{t('ai_role_user')}</strong>
      </div>
      <p className="ai-message-text">{text}</p>
      {clip && (
        <span className="ai-message-attached" title={clip.excerpt}>
          <Icon name="paperclip" size={11} />
          <span>{clip.excerpt}</span>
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

export interface AiAssistantBarProps {
  settings: AiSettingsSnapshot;
  refreshSettings: () => Promise<void>;
  panelRef?: RefObject<HTMLElement | null>;
  attachableClip: Clip | null;
  savingDisabled?: boolean;
  preview: AiPreview | null;
  onPreviewChange: (preview: AiPreview | null) => void;
  onClose: () => void;
  onOpenSettings: () => void;
  onSaveResult: (text: string) => Promise<boolean>;
  onNotify: (message: string) => void;
}

export default function AiAssistantBar({
  settings,
  refreshSettings,
  panelRef,
  attachableClip: selectedClip,
  savingDisabled = false,
  preview,
  onPreviewChange,
  onClose,
  onOpenSettings,
  onSaveResult,
  onNotify,
}: AiAssistantBarProps) {
  const [prompt, setPrompt] = useState('');
  const [imageSearch, setImageSearch] = useState<ImageSearch | ''>('');
  const [selection, setSelection] = useState(() => aiModelOptions(settings));
  const [attachedClip, setAttachedClip] = useState<AttachedClip | null>(null);
  const [expandedId, setExpandedId] = useState<string>();
  const [turns, setTurns] = useState<AiTurn[]>([]);
  const [copying, setCopying] = useState(false);
  const [saving, setSaving] = useState(false);
  const latest = turns[turns.length - 1];
  const generating = latest?.reply.kind === 'pending';
  const awaitingAnswers = latest?.reply.kind === 'questions';
  const history = preview?.kind === 'history' ? preview : null;
  const searchId = history && !history.trash ? history.requestId : undefined;
  const attachableClip = selectedClip && toAttachedClip(selectedClip);

  const inputRef = useRef<HTMLTextAreaElement>(null);
  const threadRef = useRef<HTMLDivElement>(null);
  const questionRef = useRef<HTMLDivElement>(null);
  const composingRef = useRef(false);
  const mountedRef = useRef(true);
  // The desktop also holds the last completed reply for copy or Trash approval.
  const active = useRef<{ id: string; pending: boolean; retry?: AiTurn; checked?: number } | null>(
    null,
  );
  const settingsRevision = useRef(settings.revision);

  function releaseRequest() {
    const request = active.current;
    active.current = null;
    if (request) void aiClient.cancel(request.id).catch(() => {});
  }

  // Paging follows the visible search, even across a pending or cancelled turn.
  useEffect(() => {
    if (!searchId) return;
    return () => {
      void aiClient.cancel(searchId).catch(() => {});
    };
  }, [searchId]);

  useEffect(() => {
    if (settingsRevision.current === settings.revision) return;
    settingsRevision.current = settings.revision;
    releaseRequest();
    setSelection(aiModelOptions(settings));
    setImageSearch('');
    setTurns([]);
    setAttachedClip(null);
    onPreviewChange(null);
  }, [settings.revision, onPreviewChange]);

  useEffect(() => {
    mountedRef.current = true;
    const frame = requestAnimationFrame(() => inputRef.current?.focus({ preventScroll: true }));
    return () => {
      cancelAnimationFrame(frame);
      mountedRef.current = false;
      releaseRequest();
    };
  }, []);

  useEffect(() => {
    const element = inputRef.current;
    if (!element || awaitingAnswers) return;
    element.style.height = 'auto';
    element.style.height = `${Math.min(element.scrollHeight, 84)}px`;
  }, [prompt, awaitingAnswers]);

  useEffect(() => {
    const element = threadRef.current;
    if (!element) return;
    if (questionRef.current) {
      // A long form should open at the first question, even in the smallest window.
      questionRef.current.scrollIntoView({ block: 'start' });
      if (document.activeElement === document.body)
        questionRef.current.focus({ preventScroll: true });
      return;
    }
    const scrollToEnd = () => {
      element.scrollTop = element.scrollHeight;
    };
    scrollToEnd();
    let atEnd = true;
    const trackScroll = () => {
      atEnd = element.scrollHeight - element.scrollTop - element.clientHeight < 2;
    };
    const observer = new ResizeObserver(() => {
      if (atEnd) scrollToEnd();
    });
    observer.observe(element);
    element.addEventListener('scroll', trackScroll);
    return () => {
      observer.disconnect();
      element.removeEventListener('scroll', trackScroll);
    };
  }, [turns]);

  const targetSettings = { ...settings, ...aiModelOptions(selection) };
  const readiness = getAiReadiness(settings, true);
  const localOnly = !!imageSearch && readiness === 'missing_key';
  const canSubmit =
    (localOnly || (readiness === 'ready' && getAiReadiness(targetSettings, true) === 'ready')) &&
    !generating &&
    !awaitingAnswers &&
    (imageSearch === 'text' || prompt.trim().length > 0);
  const target = describeAiTarget(targetSettings, t);
  const attachableDiffers = !!(
    attachedClip &&
    attachableClip &&
    (attachableClip.id !== attachedClip.id || attachableClip.revision !== attachedClip.revision)
  );

  function focusInputEnd() {
    requestAnimationFrame(() => {
      const element = inputRef.current;
      if (!element) return;
      element.focus({ preventScroll: true });
      const length = element.value.length;
      element.setSelectionRange(length, length);
    });
  }

  function applyQuickPrompt(promptKey: string) {
    if (generating) return;
    revokeApproval();
    setPrompt(t(promptKey));
    focusInputEnd();
  }

  function attachCurrentClip() {
    if (generating || !attachableClip) return;
    revokeApproval();
    setImageSearch('');
    setAttachedClip(attachableClip);
    focusInputEnd();
  }

  function removeAttachedClip() {
    if (generating) return;
    revokeApproval();
    setAttachedClip(null);
    focusInputEnd();
  }

  function finishTurn(id: string, reply: Reply) {
    setTurns((current) => current.map((turn) => (turn.id === id ? { ...turn, reply } : turn)));
  }

  function finishHistory(message?: string, keepPreview = false) {
    if (!history) return;
    if (message && latest?.id === history.requestId && latest.reply.kind === 'history')
      finishTurn(latest.id, { ...latest.reply, feedback: message });
    // A late confirmation can update its turn, but cannot dismiss a newer preview.
    if (keepPreview || (message && active.current?.id !== history.requestId)) return;
    if (active.current?.id === history.requestId) releaseRequest();
    onPreviewChange(null);
    if (document.activeElement !== inputRef.current) focusInputEnd();
  }

  function revokeApproval() {
    if (latest?.reply.kind === 'history' && latest.reply.scan) {
      if (active.current?.id === latest.id) releaseRequest();
      finishTurn(latest.id, {
        ...latest.reply,
        scan: undefined,
        feedback: t('ai_scan_stopped', { 0: latest.reply.total }),
      });
    }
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
      finishTurn(id, { kind: 'error', key, checked: request.checked });
      focusInputEnd();
    }
  }

  function skipQuestions() {
    if (!latest || latest.reply.kind !== 'questions' || active.current?.pending) return;
    if (latest.reply.originalText && active.current?.id === latest.id) {
      const reply = { kind: 'text', text: latest.reply.originalText } as const;
      finishTurn(latest.id, reply);
      if (latest.attachedClip) onPreviewChange(reply);
    } else {
      releaseRequest();
      finishTurn(latest.id, { kind: 'skipped', questions: latest.reply.questions });
    }
    focusInputEnd();
  }

  function showHistory(id: string, output: HistoryResult) {
    const { filters, total, scan } = output;
    active.current = output.trash || scan ? { id, pending: false } : null;
    finishTurn(id, { kind: 'history', filters, total, scan });
    // Waiting for permission to check uncached images is not a new result.
    if (scan && !total) return;
    setExpandedId(undefined);
    onPreviewChange({ ...output, requestId: scan?.token ?? id });
  }

  async function scanImages(count: number) {
    if (
      latest?.reply.kind !== 'history' ||
      !latest.reply.scan ||
      active.current?.id !== latest.id ||
      active.current.pending
    )
      return;
    const { token } = latest.reply.scan;
    const id = createRequestId();
    const pending = (done: number) => ({
      kind: 'pending' as const,
      progress: t('ai_scan_progress', { 0: done, 1: count }),
    });
    active.current = { id, pending: true };
    setTurns((current) => [...current.slice(0, -1), { ...latest, id, reply: pending(0) }]);
    try {
      const result = await aiClient.scanImages(id, token, count, (done) => {
        if (active.current?.id === id && active.current.pending) {
          active.current.checked = done;
          finishTurn(id, pending(done));
        }
      });
      if (active.current?.id === id && settingsRevision.current === settings.revision)
        showHistory(id, result);
    } catch (failure) {
      if (active.current?.id !== id) return;
      failRequest(aiErrorMessageKey(failure));
      setPrompt(latest.prompt);
    }
  }

  async function handleSubmit(answers?: string[]) {
    if (active.current?.pending || (!localOnly && readiness !== 'ready')) return;
    const id = createRequestId();
    let retry: AiTurn | undefined;
    let question = prompt.trim();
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
    revokeApproval();
    releaseRequest();
    active.current = { id, pending: true, retry };
    if (!answers) setPrompt('');
    setTurns((current) => [
      ...(answers ? current.slice(0, -1) : current),
      { id, prompt: question, options, clarifications, attachedClip, reply: { kind: 'pending' } },
    ]);
    focusInputEnd();
    try {
      const output = await aiClient.generate({
        requestId: id,
        revision: settings.revision,
        options,
        prompt: question,
        clarifications,
        clip: attachedClip
          ? {
              id: attachedClip.id,
              revision: attachedClip.revision,
              kind: attachedClip.type === 'image' ? 'image' : 'text',
            }
          : null,
        imageSearch: imageSearch || undefined,
      });
      if (active.current?.id !== id || settingsRevision.current !== settings.revision) return;
      active.current = { id, pending: false };
      if (output.kind === 'history') {
        showHistory(id, output);
      } else if (output.kind === 'text') {
        const question = listedAiQuestion(output.text);
        if (question) {
          finishTurn(id, { kind: 'questions', questions: [question], originalText: output.text });
        } else {
          finishTurn(id, output);
          onPreviewChange(attachedClip ? output : null);
        }
      } else {
        finishTurn(id, output);
      }
    } catch (failure) {
      if (active.current?.id !== id) return;
      failRequest(aiErrorMessageKey(failure));
      if (!answers) setPrompt(question);
      const code = parseAiErrorCode(failure);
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
    if (turn.reply.kind !== 'text' || saving || savingDisabled) return;
    setSaving(true);
    try {
      const saved = await onSaveResult(turn.reply.text);
      if (mountedRef.current && saved) {
        onNotify(t('ai_result_saved'));
        if (active.current?.id === turn.id) onPreviewChange(null);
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
      className="ai-panel"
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
          <button
            type="button"
            className="icon-button ai-header-button"
            aria-label={t('ai_close')}
            title={`${t('ai_close')} (Esc)`}
            onClick={onClose}
          >
            <Icon name="close" size={14} />
          </button>
        </div>
      </div>

      <div
        ref={threadRef}
        className="ai-thread"
        role="log"
        tabIndex={0}
        aria-live="polite"
        aria-label={t('ai_thread_region')}
        data-testid="ai-thread"
      >
        {turns.length === 0 ? (
          <div className="ai-thread-empty">
            <Icon name="robot" size={20} className="ai-target-icon" />
            <p>{t('ai_thread_empty')}</p>
          </div>
        ) : (
          turns.map((turn) => {
            const { reply } = turn;
            const isLatest = turn === latest;
            const currentHistory = isLatest ? history : null;
            const cancelled = reply.kind === 'error' && reply.key === 'ai_error_cancelled';
            return (
              <div className="ai-turn" key={turn.id}>
                <UserMessage
                  text={turn.prompt || t('ai_image_any_text')}
                  clip={turn.attachedClip}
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
                ) : (
                  <div
                    ref={reply.kind === 'questions' ? questionRef : undefined}
                    tabIndex={reply.kind === 'questions' ? -1 : undefined}
                    className="ai-message ai-message--assistant"
                    data-role="assistant"
                    data-testid={isLatest && reply.kind === 'text' ? 'ai-result' : undefined}
                  >
                    <AssistantLabel />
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
                    {reply.kind === 'pending' && (
                      <div className="ai-status-line" role="status">
                        <span className="ai-spinner" aria-hidden="true" />
                        <span>{reply.progress ?? t('ai_generating')}</span>
                      </div>
                    )}
                    {reply.kind === 'history' && (
                      <>
                        <div className="ai-message-text">
                          {reply.feedback ||
                            t(
                              reply.scan
                                ? 'ai_scan_hits'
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
                            {t('ai_scan_local_only', { 0: reply.scan.remaining })}
                          </span>
                        )}
                        {isLatest && reply.scan && readiness === 'ready' && (
                          <ImageScanOffer
                            key={reply.scan.token}
                            offer={reply.scan}
                            destination={target.summary}
                            onConfirm={(count) => void scanImages(count)}
                            onSkip={revokeApproval}
                          />
                        )}
                      </>
                    )}
                    {reply.kind === 'text' && (
                      <pre className="ai-message-text ai-result-text">{reply.text}</pre>
                    )}
                    {reply.kind === 'text' && isLatest && (
                      <div className="ai-result-actions">
                        {turn.attachedClip?.id === attachedClip?.id &&
                          turn.attachedClip?.revision === attachedClip?.revision &&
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

      <div className="ai-composer" hidden={awaitingAnswers}>
        {attachedClip && (
          <div className="ai-attached-clip" data-testid="ai-attached-clip">
            {attachedClip.thumbnail ? (
              <img
                className="ai-attachment-thumbnail"
                src={attachedClip.thumbnail}
                alt={t('image')}
              />
            ) : (
              <Icon name="paperclip" size={12} />
            )}
            <span className="ai-attached-tag">{t('ai_attached_label')}</span>
            <span className="ai-attached-excerpt" title={attachedClip.excerpt}>
              {attachedClip.excerpt}
            </span>
            <button
              type="button"
              className="ai-attached-remove"
              aria-label={t('ai_remove_attached')}
              title={t('ai_remove_attached')}
              data-testid="ai-remove-attached"
              disabled={generating}
              onClick={removeAttachedClip}
            >
              <Icon name="close" size={12} />
            </button>
          </div>
        )}

        <div className="ai-toolbar">
          {attachedClip ? (
            <div className="ai-quick-chips" role="group" aria-label={t('ai_assistant')}>
              {(attachedClip.type === 'image' ? IMAGE_PROMPTS : QUICK_PROMPTS).map((item) => (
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
          ) : (
            <select
              id="ai-search-mode"
              className="ai-chip"
              aria-label={t('ai_search_mode')}
              value={imageSearch}
              disabled={generating}
              onChange={(event) => {
                revokeApproval();
                setImageSearch(event.target.value as ImageSearch | '');
                focusInputEnd();
              }}
            >
              <option value="">{t('ai_ask')}</option>
              <option value="object">{t('ai_search_object')}</option>
              <option value="text">{t('ai_search_writing')}</option>
            </select>
          )}
          {!attachedClip ? (
            <button
              type="button"
              className="ai-chip ai-chip--attach"
              data-testid="ai-attach-selected"
              disabled={generating || !attachableClip}
              title={attachableClip?.excerpt ?? t('ai_attach_selected_hint')}
              onClick={attachCurrentClip}
            >
              <Icon name="paperclip" size={12} />
              <span>
                {t(attachableClip?.type === 'image' ? 'ai_attach_image' : 'ai_attach_selected')}
              </span>
            </button>
          ) : attachableDiffers ? (
            <button
              type="button"
              className="ai-chip ai-chip--attach"
              data-testid="ai-replace-attached"
              disabled={generating}
              title={attachableClip.excerpt}
              onClick={attachCurrentClip}
            >
              <Icon name="paperclip" size={12} />
              <span>{t('ai_replace_attached')}</span>
            </button>
          ) : null}
        </div>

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
            readOnly={generating}
            placeholder={t(
              imageSearch === 'object'
                ? 'ai_search_object_hint'
                : imageSearch === 'text'
                  ? 'ai_search_writing_hint'
                  : 'ai_prompt_placeholder',
            )}
            aria-label={t('ai_prompt_label')}
            onChange={(event) => {
              revokeApproval();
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
              onClick={() => failRequest('ai_error_cancelled')}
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
          expanded={expandedId}
          onExpand={setExpandedId}
          dismiss={dismissHistory}
          onTrashConfirmed={(count) => finishHistory(t('ai_trashed', { 0: count }))}
          onTrashFailed={(message) => finishHistory(message, true)}
        />
      )}
      {panel}
    </>
  );
}
