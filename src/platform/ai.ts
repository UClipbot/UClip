import type { ClipKind, HistoryPage } from '../generated/contracts';
import { Channel, invoke, isTauri } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { Clip, ClipType } from '../demo/clips';

export const AI_CLI_PROVIDERS = ['codex', 'claude-code', 'antigravity', 'workbuddy'] as const;
export type AiCliProvider = (typeof AI_CLI_PROVIDERS)[number];

export const AI_API_PROVIDERS = ['openai', 'ollama'] as const;
export type AiApiProvider = (typeof AI_API_PROVIDERS)[number];

export type AiProvider = AiCliProvider | AiApiProvider;
export type AiConnectionMode = 'cli' | 'api';

export const AI_DEFAULT_PROVIDER = AI_CLI_PROVIDERS[0];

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
  provider: AiProvider;
  baseUrl: string;
  cliPath: string;
  hasKey: boolean;
  revision: string;
}

type RawAiSettingsSnapshot = Omit<AiSettingsSnapshot, 'cliPath'> & {
  cliPath?: string | null;
};

export function normalizeAiSettingsSnapshot(raw: RawAiSettingsSnapshot): AiSettingsSnapshot {
  return {
    ...raw,
    cliPath: typeof raw.cliPath === 'string' ? raw.cliPath : '',
  };
}

export interface SaveAiSettingsRequest extends AiModelOptions {
  enabled: boolean;
  provider: AiProvider;
  baseUrl: string;
  cliPath?: string;
  apiKey: string | null;
}

export interface AiSettingsDraft extends AiModelOptions {
  enabled: boolean;
  provider: AiProvider;
  baseUrl: string;
  cliPath: string;
  apiKey: string;
}

export interface AiClipRef {
  id: string;
  revision: string;
  kind?: 'image' | 'text';
}

export type ImageSearch = 'object' | 'text';
export type ImageInsight = { description: string; tags: string[]; visibleText: string };
export type ScanOffer = { token: string; remaining: number };

export type HistoryContentFormat = 'base64' | 'json';

export type HistoryResult = HistoryPage & {
  kind: 'history';
  trash: boolean;
  token: string | null;
  scan?: ScanOffer;
  filters: {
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

type AiText = { kind: 'text'; text: string };
export type AiPreview = AiText | (HistoryResult & { requestId: string });
export type AiOutput = AiText | HistoryResult | { kind: 'questions'; questions: AiQuestion[] };

export interface AiGenerateRequest {
  requestId: string;
  revision: string;
  prompt: string;
  clip: AiClipRef | null;
  imageSearch?: ImageSearch;
  clarifications?: AiClarification[];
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
    provider: snapshot.provider,
    baseUrl: cli ? '' : snapshot.baseUrl || getDefaultBaseUrl(snapshot.provider),
    cliPath: cli ? snapshot.cliPath : '',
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
    return { ...draftFromAiSettingsSnapshot(snapshot), enabled: current.enabled };
  }
  return {
    enabled: current.enabled,
    provider: next,
    baseUrl: getDefaultBaseUrl(next),
    cliPath: '',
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

export type AiSettingsRequestResult =
  { ok: true; request: SaveAiSettingsRequest } | { ok: false; code: 'config' | 'key' };

export function buildAiSettingsRequest(
  input: AiSettingsDraft,
  snapshot: AiSettingsSnapshot | null,
  mode: 'save' | 'test',
): AiSettingsRequestResult {
  const model = input.model.trim();
  const effectiveEnabled = mode === 'test' ? true : input.enabled;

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
        provider: input.provider,
        baseUrl: '',
        cliPath,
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
      provider: input.provider,
      baseUrl,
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

export function clipExcerpt(text: string, maxChars = 68): string {
  const compact = text.replace(/\s+/g, ' ').trim();
  if (compact.length <= maxChars) return compact;
  return `${compact.slice(0, Math.max(1, maxChars - 1))}…`;
}

export function isAttachableClip(
  clip: Clip | undefined,
  selectedCount: number,
  view: string,
  native: boolean,
): clip is Clip {
  if (!clip || selectedCount !== 1 || view === 'trash' || clip.deleted) return false;
  if (native) return (clip.type === 'text' || clip.type === 'image') && !!clip.revision;
  return clip.type === 'text' || clip.type === 'link';
}

export function toAttachedClip(clip: Clip): AttachedClip {
  return {
    id: clip.id,
    revision: clip.revision ?? 'demo',
    excerpt: clipExcerpt(clip.content || clip.title),
    source: clip.source,
    type: clip.type,
    thumbnail: clip.type === 'image' ? clip.image : undefined,
  };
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
  setPanelOpen: (open: boolean) => invokeAi<void>('set_ai_panel_open', { open }),
  generate: (request: AiGenerateRequest) => invokeAi<AiOutput>('ai_generate', { request }),
  scanImages(requestId: string, token: string, count: number, update: (done: number) => void) {
    const progress = new Channel<number>();
    progress.onmessage = update;
    return invokeAi<HistoryResult>('ai_scan_images', { requestId, token, count, progress });
  },
  imageInsight: (id: string) => invokeAi<ImageInsight | null>('image_insight', { id }),
  clearImageInsight: (id: string) => invokeAi<void>('clear_image_insight', { id }),
  confirmTrash: (token: string) => invokeAi<number>('confirm_ai_trash', { token }),
  cancel: (requestId: string) => invokeAi<void>('cancel_ai', { requestId }),
  copyResult: (text: string) => invokeAi<void>('copy_ai_result', { text }),
  onSettingsChanged: (handler: () => void) =>
    isTauri() ? listen('ai-settings-changed', () => handler()) : Promise.resolve(() => {}),
  onOpenSettings: (handler: () => void) =>
    isTauri() ? listen('open-ai-settings', () => handler()) : Promise.resolve(() => {}),
};
