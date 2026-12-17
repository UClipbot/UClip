import type { ClipKind, HistoryItem } from '../generated/contracts';
import { invoke, isTauri } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { Clip, ClipType } from '../demo/clips';

export type AiProvider = 'openai' | 'ollama';

export interface AiSettingsSnapshot {
  enabled: boolean;
  provider: AiProvider;
  baseUrl: string;
  model: string;
  hasKey: boolean;
  revision: string;
}

export interface SaveAiSettingsRequest {
  enabled: boolean;
  provider: AiProvider;
  baseUrl: string;
  model: string;
  apiKey: string | null;
}

export interface AiClipRef {
  id: string;
  revision: string;
}

export type HistoryResult = {
  kind: 'history';
  trash: boolean;
  total: number;
  items: HistoryItem[];
  token: string | null;
  filters: {
    kind: ClipKind | null;
    query: string | null;
    field: 'any' | 'content' | 'note' | null;
    source: string | null;
    collection: string | null;
    pinned: boolean | null;
    from: string | null;
    before: string | null;
  };
};

export type AiOutput = { kind: 'text'; text: string } | HistoryResult;

export interface AiGenerateRequest {
  requestId: string;
  revision: string;
  prompt: string;
  clip: AiClipRef | null;
}

export interface AttachedClip {
  id: string;
  revision: string;
  excerpt: string;
  source: string;
  type: ClipType;
}

export const AI_DEFAULT_BASE_URLS: Readonly<Record<AiProvider, string>> = {
  openai: 'https://api.openai.com/v1',
  ollama: 'http://127.0.0.1:11434',
};

export const AI_ERROR_CODES = [
  'disabled',
  'config',
  'key',
  'changed',
  'clip',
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

export type AiSettingsRequestResult =
  { ok: true; request: SaveAiSettingsRequest } | { ok: false; code: 'config' | 'key' };

export function buildAiSettingsRequest(
  input: {
    enabled: boolean;
    provider: AiProvider;
    baseUrl: string;
    model: string;
    apiKey: string;
  },
  snapshot: AiSettingsSnapshot | null,
  mode: 'save' | 'test',
): AiSettingsRequestResult {
  const baseUrl = input.baseUrl.trim();
  const model = input.model.trim();
  const trimmedKey = input.apiKey.trim();
  const effectiveEnabled = mode === 'test' ? true : input.enabled;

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
      model,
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
  if (!snapshot.baseUrl.trim() || !snapshot.model.trim()) return 'unconfigured';
  if (snapshot.provider === 'openai' && !snapshot.hasKey) return 'missing_key';
  return 'ready';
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
  if (native) return clip.type === 'text' && !!clip.revision;
  return clip.type === 'text' || clip.type === 'link';
}

export function toAttachedClip(clip: Clip): AttachedClip {
  return {
    id: clip.id,
    revision: clip.revision ?? 'demo',
    excerpt: clipExcerpt(clip.content || clip.title),
    source: clip.source,
    type: clip.type,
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
  getSettings: () => invokeAi<AiSettingsSnapshot>('ai_settings'),
  saveSettings: (request: SaveAiSettingsRequest) =>
    invokeAi<AiSettingsSnapshot>('save_ai_settings', { request }),
  testConnection: (request: SaveAiSettingsRequest) =>
    invokeAi<void>('test_ai_connection', { request }),
  openSettings: () => invokeAi<void>('open_ai_settings'),
  generate: (request: AiGenerateRequest) => invokeAi<AiOutput>('ai_generate', { request }),
  confirmTrash: (token: string) => invokeAi<number>('confirm_ai_trash', { token }),
  cancel: (requestId: string) => invokeAi<void>('cancel_ai', { requestId }),
  copyResult: (text: string) => invokeAi<void>('copy_ai_result', { text }),
  onSettingsChanged: (handler: () => void) =>
    isTauri() ? listen('ai-settings-changed', () => handler()) : Promise.resolve(() => {}),
  onOpenSettings: (handler: () => void) =>
    isTauri() ? listen('open-ai-settings', () => handler()) : Promise.resolve(() => {}),
};
