import { useEffect, useRef, useState } from 'react';
import { t } from '../i18n';
import {
  aiClient,
  aiModelEfforts,
  isCliProvider,
  type AiModelChoice,
  type AiModelOptions,
  type AiProvider,
} from '../platform/ai';
import { Icon } from './Icon';
import './aiModelControls.css';

// Model IDs are trimmed. Keep this distinct from the empty CLI default.
const CUSTOM_MODEL = ' ';

// These are suggestions. A custom endpoint or CLI can use any valid model ID.
const suggestions: Record<AiProvider, string[]> = {
  codex: ['gpt-5.5', 'gpt-5.4', 'gpt-5.4-mini'],
  'claude-code': ['sonnet', 'opus', 'haiku'],
  antigravity: ['gemini-4-neon', 'gemini-4-carbon', 'gemini-helium', 'gemini-4-hydrogen'],
  workbuddy: ['default-model', 'fast-model', 'balanced-model', 'primary-model'],
  openai: ['gpt-5.5', 'gpt-5.4', 'gpt-5.4-mini', 'gpt-4o-mini'],
  ollama: ['qwen3:4b', 'gpt-oss:20b'],
};

interface Props {
  provider: AiProvider;
  value: AiModelOptions;
  savedModel?: string;
  disabled: boolean;
  compact?: boolean;
  onChange: (options: AiModelOptions) => void;
}

export function AiModelControls({
  provider,
  value,
  savedModel,
  disabled,
  compact,
  onChange,
}: Props) {
  const [catalog, setCatalog] = useState<AiModelChoice[]>([]);
  const [custom, setCustom] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const cli = isCliProvider(provider);
  const id = compact ? 'ai-chat' : 'ai';
  const { model, reasoningEffort } = value;
  useEffect(() => {
    if (provider !== 'codex') return;
    let current = true;
    void aiClient
      .codexModels()
      .then((models) => {
        if (current) setCatalog(models);
      })
      .catch(() => {});
    return () => {
      current = false;
    };
  }, [provider]);
  const choices = catalog.length ? catalog.map((option) => option.model) : suggestions[provider];
  const models = new Set([savedModel, ...choices].filter((name): name is string => !!name));
  const efforts = aiModelEfforts(provider, model, catalog);
  const editing = !compact || custom || (!!model && !models.has(model));
  const selectedModel = custom && compact ? CUSTOM_MODEL : model;
  const modelLabel = t(cli && !compact ? 'ai_model_optional' : 'ai_model');
  const levelLabel = (level?: string) => t(`ai_effort_${level || 'default'}`);

  function changeModel(next: string) {
    const levels = aiModelEfforts(provider, next, catalog);
    onChange({
      model: next,
      reasoningEffort:
        reasoningEffort && levels.includes(reasoningEffort) ? reasoningEffort : undefined,
    });
  }

  return (
    <div className={`ai-model-controls ${compact ? 'ai-model-controls--compact' : 'policy-field'}`}>
      <div>
        {!compact && <label htmlFor={`${id}-model`}>{modelLabel}</label>}
        <div className="ai-model-select">
          {editing && (
            <input
              id={`${id}-model`}
              ref={input}
              type="text"
              dir="ltr"
              className="ai-mono-input"
              value={model}
              placeholder={t(cli ? 'ai_model_placeholder_cli' : `ai_model_placeholder_${provider}`)}
              aria-label={modelLabel}
              disabled={disabled}
              autoComplete="off"
              spellCheck={false}
              onChange={(event) => changeModel(event.target.value)}
            />
          )}
          <select
            id={`${id}-model-select`}
            aria-label={t('ai_choose_model')}
            title={t('ai_choose_model')}
            disabled={disabled}
            value={
              models.has(selectedModel) || (cli && !selectedModel) ? selectedModel : CUSTOM_MODEL
            }
            onChange={(event) => {
              const next = event.target.value;
              if (next === CUSTOM_MODEL) {
                setCustom(true);
                requestAnimationFrame(() => input.current?.select());
              } else {
                setCustom(false);
                changeModel(next);
              }
            }}
          >
            {cli && <option value="">{t('ai_cli_default_model')}</option>}
            {[...models].map((name) => (
              <option key={name} value={name}>
                {name}
              </option>
            ))}
            <option value={CUSTOM_MODEL}>{t('ai_custom_model')}</option>
          </select>
          <Icon name="chevron" size={14} />
        </div>
      </div>
      <div>
        {!compact && <label htmlFor={`${id}-effort`}>{t('ai_thinking')}</label>}
        <div className="ai-model-select">
          <select
            id={`${id}-effort`}
            aria-label={t('ai_thinking')}
            title={t('ai_thinking_hint')}
            value={reasoningEffort ?? ''}
            disabled={disabled || (!efforts.length && !reasoningEffort)}
            onChange={(event) =>
              onChange({ model, reasoningEffort: event.target.value || undefined })
            }
          >
            {['', ...new Set([...efforts, ...(reasoningEffort ? [reasoningEffort] : [])])].map(
              (level) => (
                <option key={level} value={level}>
                  {compact ? t('ai_thinking_level', { 0: levelLabel(level) }) : levelLabel(level)}
                </option>
              ),
            )}
          </select>
          <Icon name="chevron" size={14} />
        </div>
      </div>
    </div>
  );
}
