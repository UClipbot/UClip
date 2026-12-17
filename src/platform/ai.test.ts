import { describe, expect, test } from 'vitest';
import type { Clip } from '../demo/clips';
import { translate } from '../i18n';
import {
  AI_DEFAULT_BASE_URLS,
  AI_ERROR_CODES,
  aiErrorMessageKey,
  buildAiSettingsRequest,
  canReuseSavedKey,
  clipExcerpt,
  createRequestId,
  formatAiEndpoint,
  getAiReadiness,
  isAttachableClip,
  normalizeEndpoint,
  parseAiErrorCode,
  toAttachedClip,
  type AiSettingsSnapshot,
} from './ai';

const baseClip: Clip = {
  id: 'clip-1',
  revision: 'rev-1',
  type: 'text',
  title: '',
  content: 'Hello\n\nworld   from UClip',
  source: 'Editor',
  time: '12:00',
  day: 'Today',
  savedAt: '1700000000000',
  pinned: false,
  collection: null,
  deleted: false,
};

const savedOpenAi: AiSettingsSnapshot = {
  enabled: true,
  provider: 'openai',
  baseUrl: 'https://api.openai.com/v1',
  model: 'gpt-4o-mini',
  hasKey: true,
  revision: 'ai-rev-1',
};

describe('AI error mapping', () => {
  test('maps all 16 fixed error codes to translated bilingual messages', () => {
    for (const code of AI_ERROR_CODES) {
      expect(parseAiErrorCode(code)).toBe(code);
      const key = aiErrorMessageKey(code);
      expect(key).toBe(`ai_error_${code}`);
      expect(translate('en', key)).not.toBe(key);
      expect(translate('zh-CN', key)).not.toBe(key);
    }
  });

  test('never exposes raw error messages or unknown objects', () => {
    for (const bad of [
      'secret stack trace /private/token',
      '',
      null,
      undefined,
      42,
      new Error('raw internal failure'),
      { code: 'auth', message: 'Bearer sk-secret' },
    ]) {
      expect(parseAiErrorCode(bad)).toBe('unknown');
      const key = aiErrorMessageKey(bad);
      expect(key).toBe('ai_error_unknown');
      expect(translate('en', key)).not.toContain('secret');
      expect(translate('zh-CN', key)).not.toContain('secret');
    }
  });
});

describe('endpoint and API key reuse rules', () => {
  test('normalizes trailing slashes and formats compact host display', () => {
    expect(normalizeEndpoint(' https://api.openai.com/v1/// ')).toBe('https://api.openai.com/v1');
    expect(formatAiEndpoint('https://api.openai.com/v1')).toBe('api.openai.com');
    expect(formatAiEndpoint('http://127.0.0.1:11434')).toBe('127.0.0.1:11434');
    expect(formatAiEndpoint('https://gateway.example.com/custom/v2/')).toBe(
      'gateway.example.com/custom/v2',
    );
    expect(formatAiEndpoint('not-a-url')).toBe('not-a-url');
  });

  test('reuses saved OpenAI key only for the same endpoint', () => {
    expect(canReuseSavedKey(savedOpenAi, 'openai', 'https://api.openai.com/v1/')).toBe(true);
    expect(canReuseSavedKey(savedOpenAi, 'openai', 'https://api.deepseek.com/v1')).toBe(false);
    expect(canReuseSavedKey(savedOpenAi, 'ollama', 'https://api.openai.com/v1')).toBe(false);
    expect(
      canReuseSavedKey({ ...savedOpenAi, hasKey: false }, 'openai', 'https://api.openai.com/v1'),
    ).toBe(false);
    expect(canReuseSavedKey(null, 'openai', 'https://api.openai.com/v1')).toBe(false);
  });

  test('builds save and test requests with strict key semantics', () => {
    // Disabling AI clears key by sending null even when provider is openai and model is blank.
    expect(
      buildAiSettingsRequest(
        {
          enabled: false,
          provider: 'openai',
          baseUrl: AI_DEFAULT_BASE_URLS.openai,
          model: '',
          apiKey: 'sk-ignored-when-disabled',
        },
        savedOpenAi,
        'save',
      ),
    ).toEqual({
      ok: true,
      request: {
        enabled: false,
        provider: 'openai',
        baseUrl: AI_DEFAULT_BASE_URLS.openai,
        model: '',
        apiKey: null,
      },
    });

    // Keeping existing OpenAI endpoint with blank key passes null to retain saved key.
    expect(
      buildAiSettingsRequest(
        {
          enabled: true,
          provider: 'openai',
          baseUrl: 'https://api.openai.com/v1/',
          model: 'gpt-4o-mini',
          apiKey: '',
        },
        savedOpenAi,
        'save',
      ),
    ).toEqual({
      ok: true,
      request: {
        enabled: true,
        provider: 'openai',
        baseUrl: 'https://api.openai.com/v1/',
        model: 'gpt-4o-mini',
        apiKey: null,
      },
    });

    // Changing OpenAI endpoint requires re-entering key.
    expect(
      buildAiSettingsRequest(
        {
          enabled: true,
          provider: 'openai',
          baseUrl: 'https://other.example.com/v1',
          model: 'gpt-4o-mini',
          apiKey: '   ',
        },
        savedOpenAi,
        'save',
      ),
    ).toEqual({ ok: false, code: 'key' });

    // Providing a new key for a changed endpoint succeeds.
    expect(
      buildAiSettingsRequest(
        {
          enabled: true,
          provider: 'openai',
          baseUrl: 'https://other.example.com/v1',
          model: 'gpt-4o-mini',
          apiKey: '  sk-new-key  ',
        },
        savedOpenAi,
        'test',
      ),
    ).toEqual({
      ok: true,
      request: {
        enabled: true,
        provider: 'openai',
        baseUrl: 'https://other.example.com/v1',
        model: 'gpt-4o-mini',
        apiKey: 'sk-new-key',
      },
    });

    // Ollama never requires or sends an API key, even when testing while disabled.
    expect(
      buildAiSettingsRequest(
        {
          enabled: false,
          provider: 'ollama',
          baseUrl: AI_DEFAULT_BASE_URLS.ollama,
          model: 'qwen3:4b',
          apiKey: 'should-not-send',
        },
        null,
        'test',
      ),
    ).toEqual({
      ok: true,
      request: {
        enabled: true,
        provider: 'ollama',
        baseUrl: AI_DEFAULT_BASE_URLS.ollama,
        model: 'qwen3:4b',
        apiKey: null,
      },
    });

    // Missing model or URL fails with config code.
    expect(
      buildAiSettingsRequest(
        {
          enabled: true,
          provider: 'ollama',
          baseUrl: AI_DEFAULT_BASE_URLS.ollama,
          model: '   ',
          apiKey: '',
        },
        null,
        'save',
      ),
    ).toEqual({ ok: false, code: 'config' });
  });
});

describe('readiness, attachment rules, and request IDs', () => {
  test('computes AI readiness accurately across states', () => {
    expect(getAiReadiness(null, false)).toBe('demo');
    expect(getAiReadiness(null, true)).toBe('loading');
    expect(getAiReadiness(null, true, 'ai_error_storage')).toBe('error');
    expect(getAiReadiness({ ...savedOpenAi, enabled: false }, true)).toBe('disabled');
    expect(getAiReadiness({ ...savedOpenAi, model: '' }, true)).toBe('unconfigured');
    expect(getAiReadiness({ ...savedOpenAi, hasKey: false }, true)).toBe('missing_key');
    expect(getAiReadiness(savedOpenAi, true)).toBe('ready');
    expect(
      getAiReadiness(
        {
          enabled: true,
          provider: 'ollama',
          baseUrl: AI_DEFAULT_BASE_URLS.ollama,
          model: 'qwen3:4b',
          hasKey: false,
          revision: 'ai-rev-2',
        },
        true,
      ),
    ).toBe('ready');
  });

  test('allows attaching only a single non-deleted text clip', () => {
    expect(isAttachableClip(baseClip, 1, 'all', true)).toBe(true);
    expect(isAttachableClip(baseClip, 0, 'all', true)).toBe(false);
    expect(isAttachableClip(baseClip, 2, 'all', true)).toBe(false);
    expect(isAttachableClip({ ...baseClip, deleted: true }, 1, 'all', true)).toBe(false);
    expect(isAttachableClip(baseClip, 1, 'trash', true)).toBe(false);
    expect(isAttachableClip({ ...baseClip, type: 'image' }, 1, 'all', true)).toBe(false);
    expect(isAttachableClip({ ...baseClip, type: 'file' }, 1, 'all', true)).toBe(false);
    expect(isAttachableClip({ ...baseClip, revision: undefined }, 1, 'all', true)).toBe(false);
    expect(
      isAttachableClip({ ...baseClip, type: 'link', revision: undefined }, 1, 'all', false),
    ).toBe(true);
  });

  test('formats clip excerpts and creates attached clip snapshot', () => {
    expect(clipExcerpt('  line 1\n\n  line 2  ')).toBe('line 1 line 2');
    expect(clipExcerpt('abcdefghij', 6)).toBe('abcde…');
    expect(toAttachedClip(baseClip)).toEqual({
      id: 'clip-1',
      revision: 'rev-1',
      excerpt: 'Hello world from UClip',
      source: 'Editor',
      type: 'text',
    });
  });

  test('generates unique UUID v4 request IDs', () => {
    const first = createRequestId();
    const second = createRequestId();
    expect(first).not.toBe(second);
    expect(first).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i);
  });
});
