import { describe, expect, test } from 'vitest';
import type { Clip } from '../demo/clips';
import { translate } from '../i18n';
import {
  AI_CLI_PROVIDERS,
  AI_DEFAULT_BASE_URLS,
  AI_DEFAULT_PROVIDER,
  AI_ERROR_CODES,
  aiErrorMessageKey,
  aiModelEfforts,
  aiModelOptions,
  aiProviderLabelKey,
  buildAiSettingsRequest,
  canReuseSavedKey,
  clipExcerpt,
  createRequestId,
  describeAiTarget,
  draftFromAiSettingsSnapshot,
  formatAiEndpoint,
  getAiConnectionMode,
  getAiReadiness,
  getDefaultBaseUrl,
  isAttachableClip,
  isCliProvider,
  listedAiQuestion,
  normalizeAiSettingsSnapshot,
  normalizeEndpoint,
  parseAiErrorCode,
  switchAiConnectionModeDraft,
  switchAiProviderDraft,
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
  cliPath: '',
  model: 'gpt-4o-mini',
  hasKey: true,
  revision: 'ai-rev-1',
};

const savedCodex: AiSettingsSnapshot = {
  enabled: true,
  provider: 'codex',
  baseUrl: '',
  cliPath: '/Users/alice/private/bin/codex',
  model: '',
  hasKey: false,
  revision: 'ai-rev-cli-1',
};

describe('AI error mapping', () => {
  test('maps all fixed error codes to translated bilingual messages', () => {
    expect(AI_ERROR_CODES).toContain('cliNotFound');
    expect(AI_ERROR_CODES).toContain('cliFailed');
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

describe('provider modes, defaults, and snapshot compatibility', () => {
  test('model choices respect client levels and preserve only model settings in a turn', () => {
    const catalog = [{ model: 'fixture', efforts: ['low', 'high'] }];
    expect(aiModelEfforts('codex', ' fixture ', catalog)).toEqual(['low', 'high']);
    expect(aiModelEfforts('codex', 'custom', catalog)).toContain('xhigh');
    expect(aiModelEfforts('ollama', 'custom', [])).not.toContain('xhigh');
    expect(aiModelEfforts('ollama', 'qwen3:4b', [])).toEqual(['none', 'on']);
    expect(aiModelEfforts('ollama', 'gpt-oss:20b', [])).toEqual(['low', 'medium', 'high']);
    expect(aiModelEfforts('openai', 'gpt-4o-mini', [])).toEqual([]);
    expect(aiModelEfforts('workbuddy', 'default-model', [])).toContain('enabled');
    const saved = { ...savedCodex, model: ' fixture ', reasoningEffort: 'high' };
    expect(aiModelOptions(saved)).toEqual({ model: 'fixture', reasoningEffort: 'high' });
    const draft = draftFromAiSettingsSnapshot(saved);
    for (const mode of ['test', 'save'] as const) {
      expect(buildAiSettingsRequest(draft, saved, mode)).toMatchObject({
        ok: true,
        request: { model: 'fixture', reasoningEffort: 'high' },
      });
    }
    const other = switchAiProviderDraft(draft, 'ollama', saved);
    expect(other.reasoningEffort).toBeUndefined();
    expect(switchAiProviderDraft(other, 'codex', saved).reasoningEffort).toBe('high');
  });

  test('defaults to local CLI codex and classifies CLI vs API providers', () => {
    expect(AI_DEFAULT_PROVIDER).toBe('codex');
    for (const cli of AI_CLI_PROVIDERS) {
      expect(isCliProvider(cli)).toBe(true);
      expect(getAiConnectionMode(cli)).toBe('cli');
      expect(getDefaultBaseUrl(cli)).toBe('');
      const labelKey = aiProviderLabelKey(cli);
      expect(translate('en', labelKey)).not.toBe(labelKey);
      expect(translate('zh-CN', labelKey)).not.toBe(labelKey);
    }
    expect(isCliProvider('openai')).toBe(false);
    expect(isCliProvider('ollama')).toBe(false);
    expect(getAiConnectionMode('openai')).toBe('api');
    expect(getAiConnectionMode('ollama')).toBe('api');
    expect(getDefaultBaseUrl('openai')).toBe(AI_DEFAULT_BASE_URLS.openai);
    expect(getDefaultBaseUrl('ollama')).toBe(AI_DEFAULT_BASE_URLS.ollama);
  });

  test('normalizes legacy snapshots missing cliPath to empty string', () => {
    const legacy = normalizeAiSettingsSnapshot({
      enabled: true,
      provider: 'openai',
      baseUrl: AI_DEFAULT_BASE_URLS.openai,
      model: 'gpt-4o-mini',
      hasKey: true,
      revision: 'legacy-1',
    });
    expect(legacy.cliPath).toBe('');

    const withPath = normalizeAiSettingsSnapshot({
      ...savedCodex,
      cliPath: '/opt/bin/codex',
    });
    expect(withPath.cliPath).toBe('/opt/bin/codex');
  });
});

describe('endpoint, CLI, and API key reuse rules', () => {
  test('normalizes trailing slashes and formats compact host display', () => {
    expect(normalizeEndpoint(' https://api.openai.com/v1/// ')).toBe('https://api.openai.com/v1');
    expect(formatAiEndpoint('https://api.openai.com/v1')).toBe('api.openai.com');
    expect(formatAiEndpoint('http://127.0.0.1:11434')).toBe('127.0.0.1:11434');
    expect(formatAiEndpoint('https://gateway.example.com/custom/v2/')).toBe(
      'gateway.example.com/custom/v2',
    );
    expect(formatAiEndpoint('not-a-url')).toBe('not-a-url');
  });

  test('reuses saved OpenAI key only for the same OpenAI endpoint and never for CLI or Ollama', () => {
    expect(canReuseSavedKey(savedOpenAi, 'openai', 'https://api.openai.com/v1/')).toBe(true);
    expect(canReuseSavedKey(savedOpenAi, 'openai', 'https://api.deepseek.com/v1')).toBe(false);
    expect(canReuseSavedKey(savedOpenAi, 'ollama', 'https://api.openai.com/v1')).toBe(false);
    for (const cli of AI_CLI_PROVIDERS) {
      expect(canReuseSavedKey(savedOpenAi, cli, 'https://api.openai.com/v1')).toBe(false);
      expect(canReuseSavedKey(savedCodex, cli, '')).toBe(false);
    }
    expect(
      canReuseSavedKey({ ...savedOpenAi, hasKey: false }, 'openai', 'https://api.openai.com/v1'),
    ).toBe(false);
    expect(canReuseSavedKey(null, 'openai', 'https://api.openai.com/v1')).toBe(false);
  });

  test('CLI accepts optional path and model and never sends API settings', () => {
    const stale = { ...draftFromAiSettingsSnapshot(savedOpenAi), apiKey: 'sk-must-not-leak' };
    for (const provider of AI_CLI_PROVIDERS) {
      const input = { ...stale, provider, cliPath: '  ', model: '  ' };
      expect(buildAiSettingsRequest(input, savedOpenAi, 'save')).toEqual({
        ok: true,
        request: { enabled: true, provider, baseUrl: '', cliPath: '', model: '', apiKey: null },
      });
    }
    const cliPath = 'C:\\Program Files\\Claude Code\\claude.exe';
    const draft = {
      ...stale,
      enabled: false,
      provider: 'claude-code' as const,
      cliPath: '  ' + cliPath,
      model: ' sonnet ',
    };
    for (const mode of ['save', 'test'] as const) {
      expect(buildAiSettingsRequest(draft, savedOpenAi, mode)).toEqual({
        ok: true,
        request: {
          enabled: mode === 'test',
          provider: draft.provider,
          baseUrl: '',
          cliPath,
          model: 'sonnet',
          apiKey: null,
        },
      });
    }
    for (const bad of [
      { cliPath: '/usr/bin/agy\n--extra' },
      { cliPath: 'relative/command' },
      { model: '--flag' },
    ]) {
      expect(buildAiSettingsRequest({ ...draft, ...bad }, null, 'test')).toEqual({
        ok: false,
        code: 'config',
      });
    }
  });

  test('builds API save and test requests with strict key semantics and no cliPath leak', () => {
    // Disabling AI clears key by sending null even when provider is openai and model is blank.
    expect(
      buildAiSettingsRequest(
        {
          enabled: false,
          provider: 'openai',
          baseUrl: AI_DEFAULT_BASE_URLS.openai,
          cliPath: '/usr/local/bin/codex',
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
          cliPath: '/should/not/be/sent',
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
          cliPath: '',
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

    // Switching from saved CLI to OpenAI requires entering an API key.
    expect(
      buildAiSettingsRequest(
        {
          cliPath: '',
          enabled: true,
          provider: 'openai',
          baseUrl: AI_DEFAULT_BASE_URLS.openai,
          model: 'gpt-4o-mini',
          apiKey: '',
        },
        savedCodex,
        'save',
      ),
    ).toEqual({ ok: false, code: 'key' });

    // Providing a new key for a changed endpoint succeeds.
    expect(
      buildAiSettingsRequest(
        {
          cliPath: '',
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

    // Ollama never requires or sends an API key or cliPath, even when testing while disabled.
    expect(
      buildAiSettingsRequest(
        {
          enabled: false,
          provider: 'ollama',
          baseUrl: AI_DEFAULT_BASE_URLS.ollama,
          cliPath: '/opt/codex',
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
          cliPath: '',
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

describe('connection switching', () => {
  test('switching discards drafts and only restores the saved provider’s own settings', () => {
    const api = draftFromAiSettingsSnapshot(savedOpenAi);
    const cli = switchAiConnectionModeDraft({ ...api, apiKey: 'secret' }, 'cli', savedOpenAi);
    expect(cli).toEqual({
      enabled: true,
      provider: 'codex',
      baseUrl: '',
      cliPath: '',
      model: '',
      apiKey: '',
    });
    const edited = { ...cli, cliPath: '/usr/local/bin/codex', model: 'custom' };
    const claude = switchAiProviderDraft(edited, 'claude-code', savedOpenAi);
    expect(claude).toEqual({ ...cli, provider: 'claude-code' });
    expect(switchAiConnectionModeDraft(edited, 'api', savedOpenAi)).toEqual(api);

    const saved = {
      ...savedCodex,
      provider: 'claude-code' as const,
      cliPath: '/opt/claude',
      model: 'sonnet',
    };
    const original = draftFromAiSettingsSnapshot(saved);
    const fresh = switchAiConnectionModeDraft(original, 'api', saved);
    expect(fresh).toEqual({ ...api, model: '' });
    expect(
      switchAiConnectionModeDraft({ ...fresh, enabled: false, apiKey: 'secret' }, 'cli', saved),
    ).toEqual({ ...original, enabled: false });
  });
});

describe('readiness, target display, attachment rules, and request IDs', () => {
  test('computes AI readiness accurately across CLI and API states', () => {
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
          cliPath: '',
          model: 'qwen3:4b',
          hasKey: false,
          revision: 'ai-rev-2',
        },
        true,
      ),
    ).toBe('ready');

    for (const provider of AI_CLI_PROVIDERS) {
      const cli = { ...savedCodex, provider, cliPath: '' };
      expect(getAiReadiness({ ...cli, enabled: false }, true)).toBe('disabled');
      expect(getAiReadiness(cli, true)).toBe('ready');
    }
  });

  test('CLI disclosures show the provider and model without paths or stale URLs', () => {
    for (const locale of ['en', 'zh-CN'] as const) {
      const tr = (key: string, params?: Record<string, string | number>) =>
        translate(locale, key, params);
      const target = describeAiTarget({ ...savedCodex, baseUrl: 'https://stale.example.com' }, tr);
      expect(target.summary).toBe('Codex · ' + tr('ai_cli_default_model'));
      expect(target.usesDefaultModel).toBe(true);
      expect(JSON.stringify(target)).not.toMatch(/private|stale/);
      for (const key of [
        'transform_disclosure',
        'redact_disclosure',
        'image_disclosure',
        'guide_disclosure',
      ]) {
        expect(tr(key, { 0: target.destination, 1: target.modelLabel })).toContain('Codex');
      }
      const custom = describeAiTarget(
        { ...savedCodex, provider: 'claude-code', model: 'sonnet' },
        tr,
      );
      expect(custom.summary).toBe('Claude Code · sonnet');
      expect(custom.usesDefaultModel).toBe(false);
      expect(describeAiTarget(savedOpenAi, tr).summary).toBe('gpt-4o-mini · api.openai.com');
    }
  });

  test('allows one versioned text or image attachment outside Trash', () => {
    expect(isAttachableClip(baseClip, 1, 'all', true)).toBe(true);
    expect(isAttachableClip(baseClip, 0, 'all', true)).toBe(false);
    expect(isAttachableClip(baseClip, 2, 'all', true)).toBe(false);
    expect(isAttachableClip({ ...baseClip, deleted: true }, 1, 'all', true)).toBe(false);
    expect(isAttachableClip(baseClip, 1, 'trash', true)).toBe(false);
    const image = { ...baseClip, type: 'image' as const, image: 'thumbnail' };
    expect(isAttachableClip(image, 1, 'all', true)).toBe(true);
    expect(isAttachableClip(image, 1, 'trash', true)).toBe(false);
    expect(isAttachableClip(image, 2, 'all', true)).toBe(false);
    expect(isAttachableClip({ ...image, revision: undefined }, 1, 'all', true)).toBe(false);
    expect(toAttachedClip(image).thumbnail).toBe('thumbnail');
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

describe('listedAiQuestion', () => {
  test('offers only the actual choices for short, complete lists', () => {
    expect(listedAiQuestion('选哪一种？\n\n1. 表格\n2. 列表\n3. 其他')).toEqual({
      title: '选哪一种？',
      options: ['表格', '列表'],
    });
    expect(listedAiQuestion('Which one?\r\n- Red\r\n- Blue\r\n- Other')?.options).toEqual([
      'Red',
      'Blue',
    ]);
    expect(listedAiQuestion('选一个？\nA、现在\nB、明天')?.options).toEqual(['现在', '明天']);
  });
  test('keeps ordinary answers, incomplete questions and ambiguous lists as text', () => {
    for (const text of [
      '购物清单\n1. 鸡蛋\n2. 牛奶',
      '什么时候？',
      '这是什么？\n以下是两个例子\n- A\n- B',
      '选哪个？\n- A\n- A',
      '选择？\n- 1\n- 其他',
      '选哪个？\n- A\n- B\n结束。',
      '选哪个？\n- A\n- B\n- C\n- D\n- E\n- F\n- G',
    ])
      expect(listedAiQuestion(text)).toBeNull();
  });
});
