import { describe, expect, test } from 'vitest';
import type { Clip } from '../demo/clips';
import { translate } from '../i18n';
import {
  AI_CLI_PROVIDERS,
  AI_DEFAULT_BASE_URLS,
  AI_DEFAULT_PROVIDER,
  AI_DEFAULT_TEST_TIMEOUT_SECONDS,
  AI_ERROR_CODES,
  AI_MAX_ATTACHED_CLIPS,
  AI_MAX_HISTORY_BYTES,
  AI_MAX_HISTORY_TURNS,
  aiErrorMessageKey,
  aiModelEfforts,
  aiModelOptions,
  aiProviderLabelKey,
  aiSettingsValidationMessageKey,
  buildAiAttachmentPayload,
  buildAiSettingsRequest,
  canReuseSavedKey,
  clipExcerpt,
  createRequestId,
  describeAiTarget,
  describeAttachedClips,
  describeAttachmentRejection,
  draftFromAiSettingsSnapshot,
  evaluateAttachableClips,
  extractAiConversationHistory,
  isAiContinuation,
  summarizeAiSearch,
  formatAiEndpoint,
  formatAttachedClipsTitle,
  getAiConnectionMode,
  getAiReadiness,
  getDefaultBaseUrl,
  isCliProvider,
  listedAiQuestion,
  mergeAiAttachments,
  normalizeAiSettingsSnapshot,
  normalizeEndpoint,
  parseAiErrorCode,
  switchAiConnectionModeDraft,
  switchAiProviderDraft,
  toAttachedClip,
  type AiAttachmentRejection,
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
  allowScripts: false,
  provider: 'openai',
  baseUrl: 'https://api.openai.com/v1',
  cliPath: '',
  testTimeoutSeconds: AI_DEFAULT_TEST_TIMEOUT_SECONDS,
  model: 'gpt-4o-mini',
  hasKey: true,
  revision: 'ai-rev-1',
};

const savedCodex: AiSettingsSnapshot = {
  enabled: true,
  allowScripts: false,
  provider: 'codex',
  baseUrl: '',
  cliPath: '/Users/alice/private/bin/codex',
  testTimeoutSeconds: AI_DEFAULT_TEST_TIMEOUT_SECONDS,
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

  test('normalizes legacy snapshots with script automation off by default', () => {
    const legacy = normalizeAiSettingsSnapshot({
      enabled: true,
      provider: 'openai',
      baseUrl: AI_DEFAULT_BASE_URLS.openai,
      model: 'gpt-4o-mini',
      hasKey: true,
      revision: 'legacy-1',
    });
    expect(legacy.cliPath).toBe('');
    expect(legacy.allowScripts).toBe(false);
    expect(legacy.testTimeoutSeconds).toBe(180);

    for (const invalidTimeout of [null, 0, -5, 301, 1.5, Number.NaN]) {
      expect(
        normalizeAiSettingsSnapshot({
          ...savedCodex,
          testTimeoutSeconds: invalidTimeout,
        }).testTimeoutSeconds,
      ).toBe(AI_DEFAULT_TEST_TIMEOUT_SECONDS);
    }

    const withPath = normalizeAiSettingsSnapshot({
      ...savedCodex,
      cliPath: '/opt/bin/codex',
      testTimeoutSeconds: 45,
    });
    expect(withPath.cliPath).toBe('/opt/bin/codex');
    expect(withPath.testTimeoutSeconds).toBe(45);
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
        request: {
          enabled: true,
          allowScripts: false,
          provider,
          baseUrl: '',
          cliPath: '',
          testTimeoutSeconds: AI_DEFAULT_TEST_TIMEOUT_SECONDS,
          model: '',
          apiKey: null,
        },
      });
    }
    const cliPath = 'C:\\Program Files\\Claude Code\\claude.exe';
    const draft = {
      ...stale,
      enabled: false,
      allowScripts: false,
      provider: 'claude-code' as const,
      cliPath: '  ' + cliPath,
      testTimeoutSeconds: ' 45 ',
      model: ' sonnet ',
    };
    for (const mode of ['save', 'test'] as const) {
      expect(buildAiSettingsRequest(draft, savedOpenAi, mode)).toEqual({
        ok: true,
        request: {
          enabled: mode === 'test',
          allowScripts: false,
          provider: draft.provider,
          baseUrl: '',
          cliPath,
          testTimeoutSeconds: 45,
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

  test('validates testTimeoutSeconds boundaries for both CLI and API on test and save', () => {
    for (const saved of [savedCodex, savedOpenAi]) {
      const draft = draftFromAiSettingsSnapshot(saved);
      for (const mode of ['save', 'test'] as const) {
        for (const valid of ['1', '180', '300']) {
          expect(
            buildAiSettingsRequest({ ...draft, testTimeoutSeconds: valid }, saved, mode),
          ).toMatchObject({
            ok: true,
            request: { testTimeoutSeconds: Number(valid) },
          });
        }
        for (const invalid of ['', '0', '301', '-5', '1.5', '1e2', 'abc']) {
          expect(
            buildAiSettingsRequest({ ...draft, testTimeoutSeconds: invalid }, saved, mode),
          ).toEqual({
            ok: false,
            code: 'testTimeout',
          });
        }
      }
    }

    const validationKey = aiSettingsValidationMessageKey('testTimeout');
    expect(validationKey).toBe('ai_test_timeout_invalid');
    for (const key of [
      'ai_test_timeout',
      'ai_test_timeout_hint',
      'ai_test_timed_out',
      validationKey,
    ]) {
      expect(translate('en', key)).not.toBe(key);
      expect(translate('zh-CN', key)).not.toBe(key);
    }
    expect(aiSettingsValidationMessageKey('config')).toBe('ai_error_config');
    expect(aiSettingsValidationMessageKey('key')).toBe('ai_error_key');
  });

  test('only saving enabled AI settings opts into script automation for CLI and API', () => {
    for (const saved of [savedOpenAi, savedCodex]) {
      const draft = draftFromAiSettingsSnapshot({ ...saved, allowScripts: true });
      expect(buildAiSettingsRequest(draft, saved, 'save')).toMatchObject({
        ok: true,
        request: { allowScripts: true },
      });
      expect(buildAiSettingsRequest(draft, saved, 'test')).toMatchObject({
        ok: true,
        request: { allowScripts: false },
      });
      expect(buildAiSettingsRequest({ ...draft, enabled: false }, saved, 'save')).toMatchObject({
        ok: true,
        request: { allowScripts: false },
      });
    }
  });

  test('builds API save and test requests with strict key semantics and no cliPath leak', () => {
    // Disabling AI clears key by sending null even when provider is openai and model is blank.
    expect(
      buildAiSettingsRequest(
        {
          enabled: false,
          allowScripts: false,
          provider: 'openai',
          baseUrl: AI_DEFAULT_BASE_URLS.openai,
          cliPath: '/usr/local/bin/codex',
          testTimeoutSeconds: '60',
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
        allowScripts: false,
        provider: 'openai',
        baseUrl: AI_DEFAULT_BASE_URLS.openai,
        testTimeoutSeconds: 60,
        model: '',
        apiKey: null,
      },
    });

    // Keeping existing OpenAI endpoint with blank key passes null to retain saved key.
    expect(
      buildAiSettingsRequest(
        {
          enabled: true,
          allowScripts: false,
          provider: 'openai',
          baseUrl: 'https://api.openai.com/v1/',
          cliPath: '/should/not/be/sent',
          testTimeoutSeconds: '60',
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
        allowScripts: false,
        provider: 'openai',
        baseUrl: 'https://api.openai.com/v1/',
        testTimeoutSeconds: 60,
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
          allowScripts: false,
          provider: 'openai',
          baseUrl: 'https://other.example.com/v1',
          testTimeoutSeconds: '60',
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
          allowScripts: false,
          provider: 'openai',
          baseUrl: AI_DEFAULT_BASE_URLS.openai,
          testTimeoutSeconds: '60',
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
          allowScripts: false,
          provider: 'openai',
          baseUrl: 'https://other.example.com/v1',
          testTimeoutSeconds: '90',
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
        allowScripts: false,
        provider: 'openai',
        baseUrl: 'https://other.example.com/v1',
        testTimeoutSeconds: 90,
        model: 'gpt-4o-mini',
        apiKey: 'sk-new-key',
      },
    });

    // Ollama never requires or sends an API key or cliPath, even when testing while disabled.
    expect(
      buildAiSettingsRequest(
        {
          enabled: false,
          allowScripts: false,
          provider: 'ollama',
          baseUrl: AI_DEFAULT_BASE_URLS.ollama,
          cliPath: '/opt/codex',
          testTimeoutSeconds: '60',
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
        allowScripts: false,
        provider: 'ollama',
        baseUrl: AI_DEFAULT_BASE_URLS.ollama,
        testTimeoutSeconds: 60,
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
          allowScripts: false,
          provider: 'ollama',
          baseUrl: AI_DEFAULT_BASE_URLS.ollama,
          testTimeoutSeconds: '60',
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
  test('switching preserves timeout draft and only restores the saved provider’s own settings', () => {
    const api = draftFromAiSettingsSnapshot(savedOpenAi);
    const cli = switchAiConnectionModeDraft(
      { ...api, apiKey: 'secret', testTimeoutSeconds: '120' },
      'cli',
      savedOpenAi,
    );
    expect(cli).toEqual({
      enabled: true,
      allowScripts: false,
      provider: 'codex',
      baseUrl: '',
      cliPath: '',
      testTimeoutSeconds: '120',
      model: '',
      apiKey: '',
    });
    const edited = { ...cli, cliPath: '/usr/local/bin/codex', model: 'custom' };
    const claude = switchAiProviderDraft(edited, 'claude-code', savedOpenAi);
    expect(claude).toEqual({ ...cli, provider: 'claude-code' });
    expect(switchAiConnectionModeDraft(edited, 'api', savedOpenAi)).toEqual({
      ...api,
      testTimeoutSeconds: '120',
    });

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
      switchAiConnectionModeDraft(
        { ...fresh, enabled: false, apiKey: 'secret', testTimeoutSeconds: '90' },
        'cli',
        saved,
      ),
    ).toEqual({ ...original, enabled: false, testTimeoutSeconds: '90' });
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
          allowScripts: false,
          provider: 'ollama',
          baseUrl: AI_DEFAULT_BASE_URLS.ollama,
          cliPath: '',
          testTimeoutSeconds: AI_DEFAULT_TEST_TIMEOUT_SECONDS,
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

  test('keeps the legacy single attachment rules for native and demo records', () => {
    const image = { ...baseClip, type: 'image' as const, image: 'thumbnail' };
    expect(evaluateAttachableClips([image], 'all', true).ok).toBe(true);
    expect(evaluateAttachableClips([image], 'trash', true).ok).toBe(false);
    expect(evaluateAttachableClips([{ ...image, revision: undefined }], 'all', true).ok).toBe(
      false,
    );
    expect(
      evaluateAttachableClips([{ ...baseClip, type: 'link', revision: undefined }], 'all', false)
        .ok,
    ).toBe(true);
  });

  test('formats clip excerpts and creates attached clip snapshot', () => {
    expect(clipExcerpt('  line 1\n\n  line 2  ')).toBe('line 1 line 2');
    expect(clipExcerpt('abcdefghij', 6)).toBe('abcde…');
    expect(toAttachedClip(baseClip)).toEqual({
      id: 'clip-1',
      revision: 'rev-1',
      excerpt: 'Hello\nworld from UClip',
      source: 'Editor',
      type: 'text',
    });
  });

  test('keeps a bounded multiline preview separate from the sent label and clip reference', () => {
    const content = 'First line\n' + '🍊'.repeat(180);
    const clip = toAttachedClip({ ...baseClip, content });
    expect(clip.excerpt).toBe('First line\n' + '🍊'.repeat(148) + '…');
    const summary = describeAttachedClips([clip], (key) => key);
    expect(summary?.messageLabel).toBe('First line ' + '🍊'.repeat(56) + '…');
    expect(buildAiAttachmentPayload([clip])).toEqual({
      clip: { id: 'clip-1', revision: 'rev-1', kind: 'text' },
    });
  });

  test('uses the available image thumbnail for the card without including it in the request', () => {
    const image = 'data:image/png;base64,AA==';
    const clip = toAttachedClip({ ...baseClip, type: 'image', image, content: '800 × 600' });
    expect(clip).toMatchObject({ thumbnail: image, excerpt: '800 × 600' });
    expect(buildAiAttachmentPayload([clip])).toEqual({
      clip: { id: 'clip-1', revision: 'rev-1', kind: 'image' },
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

describe('multi-clip attachment rules, snapshots, and IPC payloads', () => {
  const makeText = (index: number, overrides: Partial<Clip> = {}): Clip => ({
    ...baseClip,
    id: `text-${index}`,
    revision: `rev-${index}`,
    content: `Text clip #${index}`,
    ...overrides,
  });

  const makeImage = (index: number, overrides: Partial<Clip> = {}): Clip => ({
    ...baseClip,
    id: `img-${index}`,
    revision: `irev-${index}`,
    type: 'image',
    title: `Screenshot ${index}`,
    content: '',
    image: `thumb-${index}`,
    ...overrides,
  });

  test('allows 1 to 12 homogeneous text or image clips in display order', () => {
    const texts = [makeText(3), makeText(1), makeText(2)];
    const evaluatedTexts = evaluateAttachableClips(texts, 'all', true);
    expect(evaluatedTexts.ok).toBe(true);
    if (evaluatedTexts.ok) {
      expect(evaluatedTexts.kind).toBe('text');
      expect(evaluatedTexts.clips.map((c) => c.id)).toEqual(['text-3', 'text-1', 'text-2']);
    }

    const twelveImages = Array.from({ length: AI_MAX_ATTACHED_CLIPS }, (_, i) => makeImage(i + 1));
    const evaluatedImages = evaluateAttachableClips(twelveImages, 'all', true);
    expect(evaluatedImages.ok).toBe(true);
    if (evaluatedImages.ok) {
      expect(evaluatedImages.kind).toBe('image');
      expect(evaluatedImages.clips).toHaveLength(12);
      expect(evaluatedImages.clips[0]?.thumbnail).toBe('thumb-1');
    }
  });

  test('rejects invalid selections without silent filtering', () => {
    expect(evaluateAttachableClips([], 'all', true)).toEqual({
      ok: false,
      reason: 'empty',
      count: 0,
    });
    expect(evaluateAttachableClips([makeText(1), makeText(2)], 'trash', true)).toEqual({
      ok: false,
      reason: 'trash',
      count: 2,
    });
    expect(
      evaluateAttachableClips([makeText(1), makeText(2, { deleted: true })], 'all', true),
    ).toEqual({
      ok: false,
      reason: 'trash',
      count: 2,
    });
    expect(
      evaluateAttachableClips([makeText(1), makeText(2, { type: 'file' })], 'all', true),
    ).toEqual({
      ok: false,
      reason: 'file',
      count: 2,
    });
    expect(evaluateAttachableClips([makeText(1), makeImage(2)], 'all', true)).toEqual({
      ok: false,
      reason: 'mixed',
      count: 2,
    });
    expect(
      evaluateAttachableClips([makeText(1), makeText(2, { revision: undefined })], 'all', true),
    ).toEqual({
      ok: false,
      reason: 'missing_revision',
      count: 2,
    });
    expect(
      evaluateAttachableClips([makeText(1), makeText(2, { id: 'text-1' })], 'all', true),
    ).toEqual({
      ok: false,
      reason: 'duplicate',
      count: 2,
    });
    const thirteen = Array.from({ length: AI_MAX_ATTACHED_CLIPS + 1 }, (_, i) => makeText(i + 1));
    expect(evaluateAttachableClips(thirteen, 'all', true)).toEqual({
      ok: false,
      reason: 'limit',
      count: 13,
    });
  });

  test('preserves single clip IPC compatibility and sends only id/revision/kind for multi-clip', () => {
    expect(buildAiAttachmentPayload([])).toEqual({ clip: null });
    expect(buildAiAttachmentPayload([toAttachedClip(makeText(1))])).toEqual({
      clip: { id: 'text-1', revision: 'rev-1', kind: 'text' },
    });
    const multi = buildAiAttachmentPayload([
      toAttachedClip(makeImage(2)),
      toAttachedClip(makeImage(1)),
    ]);
    expect(multi).toEqual({
      clip: null,
      clips: [
        { id: 'img-2', revision: 'irev-2', kind: 'image' },
        { id: 'img-1', revision: 'irev-1', kind: 'image' },
      ],
    });
    expect(JSON.stringify(multi)).not.toContain('Screenshot');
    expect(JSON.stringify(multi)).not.toContain('thumb-');
  });

  test('formats multi-clip summaries, numbered titles, and bilingual rejection hints', () => {
    const attached = [
      toAttachedClip(makeText(1)),
      toAttachedClip(makeText(2)),
      toAttachedClip(makeText(3)),
    ];
    expect(formatAttachedClipsTitle(attached)).toBe(
      '1. Text clip #1\n2. Text clip #2\n3. Text clip #3',
    );
    for (const locale of ['en', 'zh-CN'] as const) {
      const tr = (key: string, params?: Record<string, string | number>) =>
        translate(locale, key, params);
      const summary = describeAttachedClips(attached, tr);
      expect(summary?.messageLabel).toContain('3');
      expect(summary?.messageLabel).toContain('Text clip #1');
      expect(summary?.title).toBe('1. Text clip #1\n2. Text clip #2\n3. Text clip #3');

      const reasons: AiAttachmentRejection[] = [
        'empty',
        'trash',
        'file',
        'mixed',
        'missing_revision',
        'duplicate',
        'limit',
      ];
      for (const reason of reasons) {
        const message = describeAttachmentRejection(reason, tr);
        expect(message).not.toMatch(/^ai_/);
        expect(message.length).toBeGreaterThan(0);
      }
      expect(describeAttachmentRejection('limit', tr)).toContain('12');
    }
  });

  test('merges attachments in add order, refreshes same id in place, and rejects limit/mixed without partial append', () => {
    const t1 = toAttachedClip(makeText(1));
    const t2 = toAttachedClip(makeText(2));
    const t3 = toAttachedClip(makeText(3));
    const t1Updated = toAttachedClip(makeText(1, { revision: 'rev-1b', content: 'Updated #1' }));
    const img1 = toAttachedClip(makeImage(1));
    const img2 = toAttachedClip(makeImage(2));
    const file1 = toAttachedClip(makeText(99, { type: 'file', title: 'report.pdf', content: '' }));

    expect(mergeAiAttachments([], [])).toEqual({ ok: false, reason: 'empty', count: 0 });

    const appended = mergeAiAttachments([t1], [t3, t2]);
    expect(appended).toEqual({ ok: true, kind: 'text', clips: [t1, t3, t2] });

    const refreshed = mergeAiAttachments([t1, t2], [t3, t1Updated]);
    expect(refreshed).toEqual({ ok: true, kind: 'text', clips: [t1Updated, t2, t3] });

    const images = mergeAiAttachments([img1], [img2]);
    expect(images).toEqual({ ok: true, kind: 'image', clips: [img1, img2] });

    const currentCopy = [t1, t2];
    const mixed = mergeAiAttachments(currentCopy, [t3, img1]);
    expect(mixed).toEqual({ ok: false, reason: 'mixed', count: 4 });
    expect(mergeAiAttachments([img1], [t1])).toEqual({ ok: false, reason: 'mixed', count: 2 });
    expect(mergeAiAttachments([t1], [file1])).toEqual({ ok: false, reason: 'file', count: 2 });
    expect(mergeAiAttachments([t1], [{ ...t2, revision: '   ' }])).toEqual({
      ok: false,
      reason: 'missing_revision',
      count: 2,
    });
    expect(currentCopy).toEqual([t1, t2]);

    const twelve = Array.from({ length: AI_MAX_ATTACHED_CLIPS }, (_, i) =>
      toAttachedClip(makeText(i + 1)),
    );
    const refreshedAtLimit = mergeAiAttachments(twelve, [t1Updated]);
    expect(refreshedAtLimit.ok).toBe(true);
    if (refreshedAtLimit.ok) {
      expect(refreshedAtLimit.clips).toHaveLength(AI_MAX_ATTACHED_CLIPS);
      expect(refreshedAtLimit.clips[0]).toEqual(t1Updated);
    }

    const eleven = twelve.slice(0, AI_MAX_ATTACHED_CLIPS - 1);
    const thirteenth = toAttachedClip(makeText(13));
    expect(mergeAiAttachments(eleven, [twelve[11]!, thirteenth])).toEqual({
      ok: false,
      reason: 'limit',
      count: 13,
    });
    expect(mergeAiAttachments(twelve, [t1Updated, thirteenth])).toEqual({
      ok: false,
      reason: 'limit',
      count: 13,
    });
    expect(mergeAiAttachments(twelve, [img1])).toEqual({
      ok: false,
      reason: 'mixed',
      count: 13,
    });
  });
});

describe('multi-turn conversation history extraction', () => {
  test('reports unfinished searches with zero hits without exposing private scan data', () => {
    const search = {
      filters: {
        semantic: '查找失败日志',
        kind: 'text' as const,
        query: null,
        regex: null,
        field: null,
        format: null,
        source: null,
        collection: null,
        pinned: false,
        from: null,
        before: null,
      },
      scan: { token: 'private-token', total: 13, remaining: 1, interrupted: 'network' },
      trash: false,
      total: 0,
      items: ['private-data'],
      revision: 'private-revision',
    };
    const searchSummary = summarizeAiSearch(search);
    expect(JSON.parse(searchSummary!)).toEqual({
      search_history: { semantic: '查找失败日志', kind: 'text', pinned: false },
      matches: 0,
      status: 'interrupted',
      checked: 12,
      remaining: 1,
    });
    expect(summarizeAiSearch({ ...search, trash: true })).toBeUndefined();
    const turn = { prompt: '查找失败日志', reply: { kind: 'history', searchSummary } };
    expect(extractAiConversationHistory([turn])).toEqual([
      { user: turn.prompt, assistant: searchSummary },
    ]);
    expect(
      extractAiConversationHistory([
        { ...turn, localCommand: true },
        { ...turn, restored: true },
      ]),
    ).toEqual([]);
  });

  test('recognizes a request to continue without swallowing additional conditions', () => {
    for (const text of [
      '继续',
      '请继续搜索。',
      '接着找',
      '继续刚才的扫描',
      'continue',
      'Resume the scan!',
    ]) {
      expect(isAiContinuation(text)).toBe(true);
    }
    for (const text of [
      '只要昨天的',
      '继续找报错',
      'continue with yesterday only',
      '不继续',
      '/search continue',
    ]) {
      expect(isAiContinuation(text)).toBe(false);
    }
  });

  test('keeps question clarifications and search summaries across intervening chat', () => {
    const searchSummary = JSON.stringify({ search_history: { semantic: '错误信息' }, matches: 5 });
    const turns = [
      {
        prompt: '找一下昨天的记录',
        clarifications: [{ question: '哪种内容？', answer: '错误信息' }],
        reply: { kind: 'history', searchSummary, token: 'private', items: ['private'] },
      },
      { prompt: '解释一下这个术语', reply: { kind: 'text', text: '说明' } },
    ];
    expect(extractAiConversationHistory(turns)).toEqual([
      { user: '找一下昨天的记录\n哪种内容？\n错误信息', assistant: searchSummary },
      { user: '解释一下这个术语', assistant: '说明' },
    ]);
  });

  test('extracts only completed plain-text Q&A turns without attachments, errors, searches, or commands', () => {
    const turns = [
      {
        prompt: '  First question  ',
        attachedClips: [toAttachedClip(baseClip)],
        reply: { kind: 'text', text: '  First answer  ' },
      },
      {
        prompt: '/search invoice',
        localCommand: true,
        reply: { kind: 'history', total: 3 },
      },
      {
        prompt: '/list',
        localCommand: true,
        reply: { kind: 'text', text: 'should be skipped as command' },
      },
      {
        prompt: 'Recent search label',
        restored: true,
        reply: { kind: 'text', text: 'should be skipped as restored' },
      },
      {
        prompt: 'Delete old drafts',
        reply: { kind: 'history', total: 2 },
      },
      {
        prompt: 'Failed prompt',
        reply: { kind: 'error', key: 'ai_error_cancelled' },
      },
      {
        prompt: 'Clarify me',
        reply: { kind: 'questions', questions: [{ title: 'Which?', options: ['A', 'B'] }] },
      },
      {
        prompt: 'Skipped me',
        reply: { kind: 'skipped', questions: [] },
      },
      {
        prompt: 'Still running',
        reply: { kind: 'pending' },
      },
      {
        prompt: 'Review a script',
        reply: { kind: 'script', code: 'print(123)', token: 'private' },
      },
      {
        prompt: 'Run a script',
        reply: { kind: 'scriptResult', text: 'private local output' },
      },
      {
        prompt: 'Bad\0nul',
        reply: { kind: 'text', text: 'Answer' },
      },
      {
        prompt: 'Second question',
        attachedClips: [
          toAttachedClip({
            ...baseClip,
            id: 'img-9',
            type: 'image',
            image: 'data:image/png;base64,SECRET',
          }),
        ],
        reply: { kind: 'text', text: 'Second answer' },
      },
    ];

    const history = extractAiConversationHistory(turns);
    expect(history).toEqual([
      { user: 'First question', assistant: 'First answer' },
      { user: 'Second question', assistant: 'Second answer' },
    ]);
    const serialized = JSON.stringify(history);
    expect(serialized).not.toContain('clip-1');
    expect(serialized).not.toContain('rev-1');
    expect(serialized).not.toContain('Hello');
    expect(serialized).not.toContain('SECRET');
    expect(serialized).not.toContain('img-9');
  });

  test('bounds history by max turn count and exact UTF-8 byte budget keeping the newest contiguous suffix', () => {
    const many = Array.from({ length: AI_MAX_HISTORY_TURNS + 4 }, (_, index) => ({
      prompt: `Q${index + 1}`,
      reply: { kind: 'text' as const, text: `A${index + 1}` },
    }));
    const capped = extractAiConversationHistory(many);
    expect(capped).toHaveLength(AI_MAX_HISTORY_TURNS);
    expect(capped[0]).toEqual({ user: 'Q5', assistant: 'A5' });
    expect(capped[capped.length - 1]).toEqual({
      user: `Q${AI_MAX_HISTORY_TURNS + 4}`,
      assistant: `A${AI_MAX_HISTORY_TURNS + 4}`,
    });

    // Multi-byte Chinese characters are 3 UTF-8 bytes each.
    const cjkTurns = [
      { prompt: '一', reply: { kind: 'text' as const, text: '二' } }, // 6 bytes
      { prompt: '三四', reply: { kind: 'text' as const, text: '五六' } }, // 12 bytes
      { prompt: '七八', reply: { kind: 'text' as const, text: '九十' } }, // 12 bytes
    ];
    // Budget 24 bytes fits the last two turns (12 + 12 = 24), dropping the oldest.
    expect(extractAiConversationHistory(cjkTurns, AI_MAX_HISTORY_TURNS, 24)).toEqual([
      { user: '三四', assistant: '五六' },
      { user: '七八', assistant: '九十' },
    ]);
    // Budget 23 bytes fits only the newest turn (12 bytes) and stops without skipping over a gap.
    expect(extractAiConversationHistory(cjkTurns, AI_MAX_HISTORY_TURNS, 23)).toEqual([
      { user: '七八', assistant: '九十' },
    ]);
    // Oversized newest turn alone returns empty safely.
    expect(
      extractAiConversationHistory([
        { prompt: 'ok', reply: { kind: 'text', text: 'ok' } },
        { prompt: '中'.repeat(AI_MAX_HISTORY_BYTES), reply: { kind: 'text', text: '文' } },
      ]),
    ).toEqual([]);
  });
});
