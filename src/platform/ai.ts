import type { ClipKind, HistoryPage } from '../generated/contracts';
import { Channel, invoke, isTauri } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { Clip, ClipType } from '../demo/clips';
import { AI_PANEL_MIN_WIDTH, readStoredAiPanelWidth } from './aiPanelWidth';
import { invokeWithPreview, type AiStatus } from './aiStream';

export const AI_CLI_PROVIDERS = ['codex', 'claude-code', 'antigravity', 'workbuddy'] as const;
export type AiCliProvider = (typeof AI_CLI_PROVIDERS)[number];

export const AI_API_PROVIDERS = ['openai', 'ollama'] as const;
export type AiApiProvider = (typeof AI_API_PROVIDERS)[number];

export type AiProvider = AiCliProvider | AiApiProvider;
export type AiConnectionMode = 'cli' | 'api';

export const AI_DEFAULT_PROVIDER = AI_CLI_PROVIDERS[0];
export const AI_DEFAULT_TEST_TIMEOUT_SECONDS = 180;
export const AI_MIN_TEST_TIMEOUT_SECONDS = 1;
export const AI_MAX_TEST_TIMEOUT_SECONDS = 300;

function isValidTestTimeout(value: number | null | undefined): value is number {
  return (
    typeof value === 'number' &&
    Number.isInteger(value) &&
    value >= AI_MIN_TEST_TIMEOUT_SECONDS &&
    value <= AI_MAX_TEST_TIMEOUT_SECONDS
  );
}

export function isCliProvider(provider: AiProvider): provider is AiCliProvider {
  return AI_CLI_PROVIDERS.some((value) => value === provider);
}

export function getAiConnectionMode(provider: AiProvider): AiConnectionMode {
  return isCliProvider(provider) ? 'cli' : 'api';
}

export interface AiModelOptions {
  model: string;
  reasoningEffort?: string;
}

export interface AiModelChoice {
  model: string;
  efforts: string[];
}

const providerEfforts: Record<AiProvider, string[]> = {
  codex: ['low', 'medium', 'high', 'xhigh', 'max', 'ultra'],
  'claude-code': ['low', 'medium', 'high', 'xhigh', 'max'],
  antigravity: ['low', 'medium', 'high', 'xhigh'],
  workbuddy: ['disabled', 'enabled', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'],
  openai: ['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'],
  ollama: ['none', 'on', 'low', 'medium', 'high'],
};

export function aiModelEfforts(provider: AiProvider, model: string, catalog: AiModelChoice[]) {
  const id = model.trim();
  if (provider === 'openai' && /^gpt-4o(?:-|$)/.test(id)) return [];
  if (provider === 'ollama') {
    if (/^gpt-oss(?:-|:|$)/.test(id)) return ['low', 'medium', 'high'];
    if (/^qwen3(?:-|:|$)/.test(id)) return ['none', 'on'];
  }
  if (provider === 'antigravity' && id === 'gemini-4-carbon') return ['low', 'medium', 'high'];
  return catalog.find((choice) => choice.model === id)?.efforts ?? providerEfforts[provider];
}

export function aiModelOptions({ model, reasoningEffort }: AiModelOptions): AiModelOptions {
  return { model: model.trim(), reasoningEffort };
}

export interface AiSettingsSnapshot extends AiModelOptions {
  enabled: boolean;
  allowScripts: boolean;
  provider: AiProvider;
  baseUrl: string;
  cliPath: string;
  testTimeoutSeconds: number;
  hasKey: boolean;
  revision: string;
}

type RawAiSettingsSnapshot = Omit<
  AiSettingsSnapshot,
  'cliPath' | 'testTimeoutSeconds' | 'allowScripts'
> & {
  allowScripts?: boolean;
  cliPath?: string | null;
  testTimeoutSeconds?: number | null;
};

export function normalizeAiSettingsSnapshot(raw: RawAiSettingsSnapshot): AiSettingsSnapshot {
  const { testTimeoutSeconds } = raw;
  return {
    ...raw,
    allowScripts: raw.allowScripts === true,
    cliPath: typeof raw.cliPath === 'string' ? raw.cliPath : '',
    testTimeoutSeconds: isValidTestTimeout(testTimeoutSeconds)
      ? testTimeoutSeconds
      : AI_DEFAULT_TEST_TIMEOUT_SECONDS,
  };
}

export interface SaveAiSettingsRequest extends AiModelOptions {
  enabled: boolean;
  allowScripts: boolean;
  provider: AiProvider;
  baseUrl: string;
  cliPath?: string;
  testTimeoutSeconds: number;
  apiKey: string | null;
}

export interface AiSettingsDraft extends AiModelOptions {
  enabled: boolean;
  allowScripts: boolean;
  provider: AiProvider;
  baseUrl: string;
  cliPath: string;
  testTimeoutSeconds: string;
  apiKey: string;
}

export interface AiClipRef {
  id: string;
  revision: string;
  kind?: 'image' | 'text';
}

export type ImageSearch = 'object' | 'text';
export type ImageInsight = { description: string; tags: string[]; visibleText: string };
export type ScanOffer = {
  interrupted?: string;
  kind?: 'text' | 'image';
  token: string;
  total: number;
  remaining: number;
};

export type HistoryContentFormat = 'base64' | 'json';

export type HistoryResult = HistoryPage & {
  kind: 'history';
  trash: boolean;
  token: string | null;
  scan?: ScanOffer;
  filters: {
    semantic?: string;
    scope?: 'previous' | 'previous_all';
    visual?: string;
    image_text?: string;
    has_text?: boolean;
    kind: ClipKind | null;
    query: string | null;
    regex: boolean | null;
    field: 'any' | 'content' | 'note' | null;
    format: HistoryContentFormat | null;
    source: string | null;
    collection: string | null;
    pinned: boolean | null;
    from: string | null;
    before: string | null;
  };
};

// Only the public search criteria and counts belong in planning history.
// Even zero matches is useful context while there are unchecked candidates.
export function summarizeAiSearch({
  filters,
  total,
  scan,
  trash,
}: Pick<HistoryResult, 'filters' | 'total' | 'scan' | 'trash'>): string | undefined {
  if (trash) return undefined;
  return JSON.stringify({
    search_history: Object.fromEntries(
      Object.entries(filters).filter(([, value]) => value != null),
    ),
    matches: total,
    ...(scan && {
      status: scan.interrupted ? 'interrupted' : 'incomplete',
      checked: scan.total - scan.remaining,
      remaining: scan.remaining,
    }),
  });
}

export function isAiContinuation(prompt: string): boolean {
  const text = prompt
    .trim()
    .replace(/[。.!！?？]+$/, '')
    .trim();
  return (
    /^(?:请)?(?:继续|接着)(?:上次的?|刚才的?)?(?:搜(?:索)?|找|查(?:找|询)?|扫描|检查)?(?:吧)?$/.test(
      text,
    ) ||
    /^(?:please )?(?:continue|resume)(?: (?:the )?(?:search|scan|searching|scanning))?$/i.test(text)
  );
}

export interface AiQuestion {
  title: string;
  options: string[];
}

// Some models answer with a short Markdown list even when ask_user is available.
// Only offer choices for a complete question followed exclusively by list items.
export function listedAiQuestion(text: string): AiQuestion | null {
  if (text.length > 2048) return null;
  const [title, ...lines] = text
    .trim()
    .split(/\n+/)
    .map((line) => line.trim())
    .filter(Boolean);
  if (!title || !/[?？]$/.test(title) || lines.length < 2 || lines.length > 7) return null;
  const options: string[] = [];
  for (const line of lines) {
    const match = /^(?:[-*•]\s+|[1-7A-Ga-g][.)、）]\s*)(.+)$/.exec(line);
    const option = match?.[1]?.trim();
    if (!option || option.length > 128 || options.includes(option)) return null;
    if (!/^(?:other|其他|其它)$/i.test(option)) options.push(option);
  }
  return options.length >= 2 && options.length <= 6 ? { title, options } : null;
}

export interface AiClarification {
  question: string;
  answer: string;
}

export interface AiConversationTurn {
  user: string;
  assistant: string;
}

export interface AiHistoryCandidateTurn {
  prompt: string;
  restored?: boolean;
  localCommand?: boolean;
  clarifications?: AiClarification[];
  reply: { kind: string; text?: string; searchSummary?: string };
}

type AiText = { kind: 'text'; text: string };
export type AiPreview = AiText | (HistoryResult & { requestId: string; resultId?: string });
export type AiScriptOffer = {
  kind: 'script';
  language: 'javascript' | 'python' | 'shell';
  interpreter: string;
  code: string;
  purpose: string;
  token: string;
};
export type AiScriptResult = { kind: 'scriptResult'; interpreter: string; text: string };
export type AiOutput =
  | AiText
  | HistoryResult
  | AiScriptOffer
  | AiScriptResult
  | { kind: 'questions'; questions: AiQuestion[] };

export const AI_MAX_ATTACHED_CLIPS = 12;
export const AI_MAX_HISTORY_TURNS = 12;
export const AI_MAX_HISTORY_BYTES = 32 * 1024;

const utf8Encoder = new TextEncoder();

export function extractAiConversationHistory(
  turns: readonly AiHistoryCandidateTurn[],
  maxTurns = AI_MAX_HISTORY_TURNS,
  maxBytes = AI_MAX_HISTORY_BYTES,
): AiConversationTurn[] {
  if (maxTurns <= 0 || maxBytes <= 0 || turns.length === 0) return [];
  const selected: AiConversationTurn[] = [];
  let usedBytes = 0;
  for (let index = turns.length - 1; index >= 0; index--) {
    const turn = turns[index]!;
    if (turn.restored || turn.localCommand) continue;
    const answer =
      turn.reply.kind === 'text'
        ? turn.reply.text
        : turn.reply.kind === 'history'
          ? turn.reply.searchSummary
          : undefined;
    if (typeof answer !== 'string') continue;
    const user = [
      turn.prompt.trim(),
      ...(turn.clarifications ?? []).map(({ question, answer }) => question + '\n' + answer),
    ]
      .join('\n')
      .trim();
    const assistant = answer.trim();
    if (!user || !assistant || user.includes('\0') || assistant.includes('\0')) continue;
    const bytes = utf8Encoder.encode(user).length + utf8Encoder.encode(assistant).length;
    if (usedBytes + bytes > maxBytes) break;
    selected.push({ user, assistant });
    usedBytes += bytes;
    if (selected.length >= maxTurns) break;
  }
  selected.reverse();
  return selected;
}

export interface RecentSearch {
  id: string;
  filters: HistoryResult['filters'];
}

export type LocalSearch =
  { kind: 'list' } | { kind: 'search'; query: string } | { kind: 'recent'; id: string };
export interface ScanProgress {
  checked: number;
  batch: number;
  preview?: { id: string; page: HistoryPage };
}

export interface AiGenerateRequest {
  requestId: string;
  exclusionGeneration?: number;
  previousResult?: { id: string; generation?: number };
  revision: string;
  prompt: string;
  clip: AiClipRef | null;
  clips?: AiClipRef[];
  imageSearch?: ImageSearch;
  clarifications?: AiClarification[];
  history?: AiConversationTurn[];
  options?: AiModelOptions;
}

export interface AttachedClip {
  id: string;
  revision: string;
  excerpt: string;
  source: string;
  type: ClipType;
  thumbnail?: string;
}

export type AiAttachmentKind = 'text' | 'image';

export type AiAttachmentRejection =
  'empty' | 'trash' | 'file' | 'mixed' | 'missing_revision' | 'duplicate' | 'limit';

export type AttachableSelection =
  | {
      ok: true;
      kind: AiAttachmentKind;
      clips: AttachedClip[];
    }
  | {
      ok: false;
      reason: AiAttachmentRejection;
      count: number;
    };

export interface AttachedClipsSummary {
  messageLabel: string;
  title: string;
}

export const AI_DEFAULT_BASE_URLS: Readonly<Record<AiApiProvider, string>> = {
  openai: 'https://api.openai.com/v1',
  ollama: 'http://127.0.0.1:11434',
};

export function getDefaultBaseUrl(provider: AiProvider): string {
  return isCliProvider(provider) ? '' : AI_DEFAULT_BASE_URLS[provider];
}

const AI_PROVIDER_LABEL_KEYS: Readonly<Record<AiProvider, string>> = {
  codex: 'ai_provider_codex',
  'claude-code': 'ai_provider_claude_code',
  antigravity: 'ai_provider_antigravity',
  workbuddy: 'ai_provider_workbuddy',
  openai: 'ai_provider_openai',
  ollama: 'ai_provider_ollama',
};

export function aiProviderLabelKey(provider: AiProvider): string {
  return AI_PROVIDER_LABEL_KEYS[provider];
}

export const AI_ERROR_CODES = [
  'disabled',
  'config',
  'key',
  'changed',
  'clip',
  'vision',
  'scanChanged',
  'limit',
  'busy',
  'cancelled',
  'network',
  'timeout',
  'auth',
  'rate',
  'response',
  'truncated',
  'storage',
  'clipboard',
  'cliNotFound',
  'cliFailed',
  'scriptFailed',
  'scriptUnavailable',
  'scriptExpired',
  'scriptTimeout',
] as const;

export type AiErrorCode = (typeof AI_ERROR_CODES)[number];

const AI_ERROR_SET: ReadonlySet<string> = new Set(AI_ERROR_CODES);

export function parseAiErrorCode(error: unknown): AiErrorCode | 'unknown' {
  if (typeof error === 'string' && AI_ERROR_SET.has(error)) {
    return error as AiErrorCode;
  }
  return 'unknown';
}

export function aiErrorMessageKey(error: unknown): string {
  return `ai_error_${parseAiErrorCode(error)}`;
}

export function normalizeEndpoint(url: string): string {
  return url.trim().replace(/\/+$/, '');
}

export function formatAiEndpoint(baseUrl: string): string {
  const trimmed = baseUrl.trim();
  if (!trimmed) return '';
  try {
    const parsed = new URL(trimmed);
    const path = parsed.pathname.replace(/\/+$/, '');
    if (!path || path === '/v1') return parsed.host;
    return `${parsed.host}${path}`;
  } catch {
    return trimmed;
  }
}

export function canReuseSavedKey(
  snapshot: AiSettingsSnapshot | null,
  provider: AiProvider,
  baseUrl: string,
): boolean {
  if (!snapshot || !snapshot.hasKey) return false;
  if (provider !== 'openai' || snapshot.provider !== 'openai') return false;
  return normalizeEndpoint(baseUrl) === normalizeEndpoint(snapshot.baseUrl);
}

export function draftFromAiSettingsSnapshot(snapshot: AiSettingsSnapshot): AiSettingsDraft {
  const cli = isCliProvider(snapshot.provider);
  return {
    enabled: snapshot.enabled,
    allowScripts: snapshot.allowScripts,
    provider: snapshot.provider,
    baseUrl: cli ? '' : snapshot.baseUrl || getDefaultBaseUrl(snapshot.provider),
    cliPath: cli ? snapshot.cliPath : '',
    testTimeoutSeconds: String(snapshot.testTimeoutSeconds),
    ...aiModelOptions(snapshot),
    apiKey: '',
  };
}

export function switchAiProviderDraft(
  current: AiSettingsDraft,
  next: AiProvider,
  snapshot: AiSettingsSnapshot | null,
): AiSettingsDraft {
  if (next === current.provider) return current;
  if (snapshot?.provider === next) {
    return {
      ...draftFromAiSettingsSnapshot(snapshot),
      enabled: current.enabled,
      allowScripts: current.allowScripts,
      testTimeoutSeconds: current.testTimeoutSeconds,
    };
  }
  return {
    enabled: current.enabled,
    allowScripts: current.allowScripts,
    provider: next,
    baseUrl: getDefaultBaseUrl(next),
    cliPath: '',
    testTimeoutSeconds: current.testTimeoutSeconds,
    model: '',
    apiKey: '',
  };
}

export function switchAiConnectionModeDraft(
  current: AiSettingsDraft,
  mode: AiConnectionMode,
  snapshot: AiSettingsSnapshot | null,
): AiSettingsDraft {
  if (getAiConnectionMode(current.provider) === mode) return current;
  const defaultProvider = mode === 'cli' ? AI_DEFAULT_PROVIDER : AI_API_PROVIDERS[0];
  const next =
    snapshot && getAiConnectionMode(snapshot.provider) === mode
      ? snapshot.provider
      : defaultProvider;
  return switchAiProviderDraft(current, next, snapshot);
}

export type AiSettingsValidationError = 'config' | 'key' | 'testTimeout';

export type AiSettingsRequestResult =
  { ok: true; request: SaveAiSettingsRequest } | { ok: false; code: AiSettingsValidationError };

export function aiSettingsValidationMessageKey(code: AiSettingsValidationError): string {
  return code === 'testTimeout' ? 'ai_test_timeout_invalid' : aiErrorMessageKey(code);
}

export function buildAiSettingsRequest(
  input: AiSettingsDraft,
  snapshot: AiSettingsSnapshot | null,
  mode: 'save' | 'test',
): AiSettingsRequestResult {
  const timeout = input.testTimeoutSeconds.trim();
  const testTimeoutSeconds = Number(timeout);
  if (!/^\d+$/.test(timeout) || !isValidTestTimeout(testTimeoutSeconds)) {
    return { ok: false, code: 'testTimeout' };
  }

  const model = input.model.trim();
  const effectiveEnabled = mode === 'test' ? true : input.enabled;
  const allowScripts = mode === 'save' && input.enabled && input.allowScripts;

  if (isCliProvider(input.provider)) {
    const cliPath = input.cliPath.trim();
    if (
      /[\x00-\x1f\x7f]/.test(input.cliPath) ||
      (cliPath && !/^(?:\/|[A-Za-z]:[\\/]|\\\\)/.test(cliPath)) ||
      /(^-|\s)/.test(model)
    ) {
      return { ok: false, code: 'config' };
    }
    return {
      ok: true,
      request: {
        enabled: effectiveEnabled,
        allowScripts,
        provider: input.provider,
        baseUrl: '',
        cliPath,
        testTimeoutSeconds,
        ...aiModelOptions(input),
        apiKey: null,
      },
    };
  }

  const baseUrl = input.baseUrl.trim();
  const trimmedKey = input.apiKey.trim();

  if (effectiveEnabled && (!baseUrl || !model)) {
    return { ok: false, code: 'config' };
  }

  let apiKey: string | null = null;
  if (input.provider === 'openai' && effectiveEnabled) {
    if (trimmedKey) {
      apiKey = trimmedKey;
    } else if (canReuseSavedKey(snapshot, input.provider, baseUrl)) {
      apiKey = null;
    } else {
      return { ok: false, code: 'key' };
    }
  }

  return {
    ok: true,
    request: {
      enabled: effectiveEnabled,
      allowScripts,
      provider: input.provider,
      baseUrl,
      testTimeoutSeconds,
      ...aiModelOptions(input),
      apiKey,
    },
  };
}

export type AiReadiness =
  'demo' | 'loading' | 'error' | 'disabled' | 'unconfigured' | 'missing_key' | 'ready';

export function getAiReadiness(
  snapshot: AiSettingsSnapshot | null,
  native: boolean,
  loadError = '',
): AiReadiness {
  if (!native) return 'demo';
  if (loadError) return 'error';
  if (!snapshot) return 'loading';
  if (!snapshot.enabled) return 'disabled';
  if (isCliProvider(snapshot.provider)) return 'ready';
  if (!snapshot.baseUrl.trim() || !snapshot.model.trim()) return 'unconfigured';
  if (snapshot.provider === 'openai' && !snapshot.hasKey) return 'missing_key';
  return 'ready';
}

export interface AiTargetDisplay {
  primary: string;
  secondary: string;
  summary: string;
  destination: string;
  modelLabel: string;
  usesDefaultModel: boolean;
}

export function describeAiTarget(
  snapshot: AiSettingsSnapshot,
  translateFn: (key: string, params?: Record<string, string | number>) => string,
): AiTargetDisplay {
  if (isCliProvider(snapshot.provider)) {
    const providerName = translateFn(aiProviderLabelKey(snapshot.provider));
    const trimmedModel = snapshot.model.trim();
    const usesDefaultModel = !trimmedModel;
    const modelLabel = trimmedModel || translateFn('ai_cli_default_model');
    return {
      primary: providerName,
      secondary: modelLabel,
      summary: `${providerName} · ${modelLabel}`,
      destination: translateFn('ai_cli_target_0', { 0: providerName }),
      modelLabel,
      usesDefaultModel,
    };
  }

  const endpointHost = formatAiEndpoint(snapshot.baseUrl);
  const trimmedModel = snapshot.model.trim();
  return {
    primary: trimmedModel,
    secondary: endpointHost,
    summary: [trimmedModel, endpointHost].filter(Boolean).join(' · '),
    destination: endpointHost || translateFn(aiProviderLabelKey(snapshot.provider)),
    modelLabel: trimmedModel,
    usesDefaultModel: false,
  };
}

function truncateExcerpt(text: string, maxChars: number): string {
  if (text.length <= maxChars) return text;
  // Bound the work and keep both halves of supplementary characters together.
  const chars = Array.from(text.slice(0, maxChars * 2 + 1));
  return chars.length <= maxChars ? text : chars.slice(0, maxChars - 1).join('') + '…';
}

export function clipExcerpt(text: string, maxChars = 68): string {
  return truncateExcerpt(text.replace(/\s+/g, ' ').trim(), maxChars);
}

export function toAttachedClip(clip: Clip): AttachedClip {
  return {
    id: clip.id,
    revision: clip.revision ?? 'demo',
    excerpt: truncateExcerpt(
      (clip.content || clip.title)
        .trim()
        .replace(/\s+/g, (space) => (/[\r\n]/.test(space) ? '\n' : ' ')),
      160,
    ),
    source: clip.source,
    type: clip.type,
    thumbnail: clip.type === 'image' ? clip.image : undefined,
  };
}

function clipAttachmentKind(clip: Clip, native: boolean): AiAttachmentKind | null {
  if (clip.type === 'text') return 'text';
  if (clip.type === 'image') return native ? 'image' : null;
  if (!native && clip.type === 'link') return 'text';
  return null;
}

export function evaluateAttachableClips(
  clips: readonly Clip[],
  view: string,
  native: boolean,
): AttachableSelection {
  const reject = (reason: AiAttachmentRejection): AttachableSelection => ({
    ok: false,
    reason,
    count: clips.length,
  });
  if (!clips.length) return reject('empty');
  if (clips.length > AI_MAX_ATTACHED_CLIPS) return reject('limit');
  if (view === 'trash') return reject('trash');
  const kind = clipAttachmentKind(clips[0]!, native);
  if (!kind) return reject('file');
  const seen = new Set<string>();
  for (const clip of clips) {
    if (clip.deleted) return reject('trash');
    const current = clipAttachmentKind(clip, native);
    if (!current) return reject('file');
    if (current !== kind) return reject('mixed');
    if (native && (!clip.revision?.trim() || !clip.id)) return reject('missing_revision');
    if (seen.has(clip.id)) return reject('duplicate');
    seen.add(clip.id);
  }
  return { ok: true, kind, clips: clips.map(toAttachedClip) };
}

function attachedClipKind(clip: AttachedClip): AiAttachmentKind | null {
  if (clip.type === 'text' || clip.type === 'link') return 'text';
  if (clip.type === 'image') return 'image';
  return null;
}

export function mergeAiAttachments(
  current: readonly AttachedClip[],
  incoming: readonly AttachedClip[],
): AttachableSelection {
  const all = [...current, ...incoming];
  if (!all.length) return { ok: false, reason: 'empty', count: 0 };
  const kind = attachedClipKind(all[0]!);
  if (!kind) return { ok: false, reason: 'file', count: all.length };

  // Updating a Map entry refreshes its revision without moving it to the end.
  const byId = new Map<string, AttachedClip>();
  for (const clip of all) {
    const next = attachedClipKind(clip);
    if (!next) return { ok: false, reason: 'file', count: all.length };
    if (next !== kind) return { ok: false, reason: 'mixed', count: all.length };
    if (!clip.id || !clip.revision.trim()) {
      return { ok: false, reason: 'missing_revision', count: all.length };
    }
    byId.set(clip.id, clip);
  }
  if (byId.size > AI_MAX_ATTACHED_CLIPS) return { ok: false, reason: 'limit', count: byId.size };
  return { ok: true, kind, clips: [...byId.values()] };
}

function toAiClipRef(clip: AttachedClip): AiClipRef {
  return {
    id: clip.id,
    revision: clip.revision,
    kind: clip.type === 'image' ? 'image' : 'text',
  };
}

export function buildAiAttachmentPayload(
  clips: readonly AttachedClip[],
): Pick<AiGenerateRequest, 'clip' | 'clips'> {
  if (clips.length === 0) return { clip: null };
  if (clips.length === 1) return { clip: toAiClipRef(clips[0]!) };
  return { clip: null, clips: clips.map(toAiClipRef) };
}

export function formatAttachedClipsTitle(clips: readonly AttachedClip[]): string {
  if (clips.length === 0) return '';
  if (clips.length === 1) return clips[0]!.excerpt || clips[0]!.source;
  return clips.map((clip, index) => `${index + 1}. ${clip.excerpt || clip.source}`).join('\n');
}

export function describeAttachedClips(
  clips: readonly AttachedClip[],
  translateFn: (key: string, params?: Record<string, string | number>) => string,
): AttachedClipsSummary | null {
  if (clips.length === 0) return null;
  if (clips.length === 1) {
    const clip = clips[0]!;
    const text = clip.excerpt || clip.source;
    return {
      messageLabel: clipExcerpt(text),
      title: text,
    };
  }
  const isImage = clips[0]!.type === 'image';
  const countLabel = translateFn(isImage ? 'ai_attached_images' : 'ai_attached_texts', {
    0: clips.length,
  });
  const previewParts = clips
    .slice(0, 2)
    .map((clip) => clipExcerpt(clip.excerpt || clip.source, 28))
    .filter(Boolean);
  const brief = previewParts.join(' · ') + (clips.length > 2 ? ' …' : '');
  return {
    messageLabel: brief ? `${countLabel} · ${brief}` : countLabel,
    title: formatAttachedClipsTitle(clips),
  };
}

export function describeAttachmentRejection(
  reason: AiAttachmentRejection,
  translateFn: (key: string, params?: Record<string, string | number>) => string,
): string {
  return reason === 'empty'
    ? translateFn('ai_attach_selected_hint')
    : translateFn(`ai_attach_error_${reason}`, { 0: AI_MAX_ATTACHED_CLIPS });
}

export function createRequestId(): string {
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
    return crypto.randomUUID();
  }
  const bytes = new Uint8Array(16);
  if (typeof crypto !== 'undefined' && typeof crypto.getRandomValues === 'function') {
    crypto.getRandomValues(bytes);
  } else {
    for (let index = 0; index < bytes.length; index++) {
      bytes[index] = Math.floor(Math.random() * 256);
    }
  }
  bytes[6] = (bytes[6]! & 0x0f) | 0x40;
  bytes[8] = (bytes[8]! & 0x3f) | 0x80;
  const hex = [...bytes].map((byte) => byte.toString(16).padStart(2, '0')).join('');
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

async function invokeAi<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauri()) throw 'disabled';
  return invoke<T>(command, args);
}

export const aiClient = {
  codexModels: () => invokeAi<AiModelChoice[]>('ai_codex_models'),
  getSettings: () =>
    invokeAi<RawAiSettingsSnapshot>('ai_settings').then(normalizeAiSettingsSnapshot),
  saveSettings: (request: SaveAiSettingsRequest) =>
    invokeAi<RawAiSettingsSnapshot>('save_ai_settings', { request }).then(
      normalizeAiSettingsSnapshot,
    ),
  testConnection: (request: SaveAiSettingsRequest) =>
    invokeAi<void>('test_ai_connection', { request }),
  openSettings: () => invokeAi<void>('open_ai_settings'),
  setPanelOpen: (open: boolean) => {
    const preferred = open ? readStoredAiPanelWidth() : null;
    const width = preferred === null ? null : Math.max(preferred, AI_PANEL_MIN_WIDTH);
    return invokeAi<void>('set_ai_panel_open', { open, width });
  },
  generate(
    request: AiGenerateRequest,
    onDelta?: (delta: string) => void,
    onStatus?: (event: AiStatus) => void,
  ) {
    return invokeWithPreview<AiOutput>('ai_generate', request, onDelta, onStatus);
  },
  recentSearches: () => invokeAi<RecentSearch[]>('ai_recent_searches'),
  clearSearches: () => invokeAi<void>('clear_ai_searches'),
  localSearch: (
    requestId: string,
    revision: string,
    options: AiModelOptions,
    search: LocalSearch,
  ) => invokeAi<HistoryResult>('ai_local_search', { requestId, revision, options, search }),
  scanImages(
    requestId: string,
    token: string,
    count: number,
    update: (progress: ScanProgress) => void,
  ) {
    const progress = new Channel<ScanProgress>();
    progress.onmessage = update;
    return invokeAi<HistoryResult>('ai_scan_images', { requestId, token, count, progress });
  },
  imageInsight: (id: string) => invokeAi<ImageInsight | null>('image_insight', { id }),
  clearImageInsight: (id: string) => invokeAi<void>('clear_image_insight', { id }),
  confirmScript: (requestId: string, token: string) =>
    invokeAi<AiScriptResult>('confirm_ai_script', { requestId, token }),
  confirmTrash: (token: string) => invokeAi<number>('confirm_ai_trash', { token }),
  cancel: (requestId: string) => invokeAi<void>('cancel_ai', { requestId }),
  pauseScan: (requestId: string) => invokeAi<void>('cancel_ai', { requestId, pauseScan: true }),
  copyResult: (text: string) => invokeAi<void>('copy_ai_result', { text }),
  onSettingsChanged: (handler: () => void) =>
    isTauri() ? listen('ai-settings-changed', () => handler()) : Promise.resolve(() => {}),
  onOpenSettings: (handler: () => void) =>
    isTauri() ? listen('open-ai-settings', () => handler()) : Promise.resolve(() => {}),
};
