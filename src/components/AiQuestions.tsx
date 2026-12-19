import { useId, useRef, useState, type KeyboardEvent } from 'react';
import type { AiQuestion } from '../platform/ai';
import { t } from '../i18n';
import './aiQuestions.css';

interface AiQuestionsProps {
  questions: AiQuestion[];
  onSubmit: (answers: string[]) => void;
  onSkip: () => void;
  initialAnswers?: string[];
}

interface Answer {
  // null selects free text. Keep its draft when switching back to a listed choice.
  choice?: string | null;
  draft: string;
}

export function AiQuestions({ questions, onSubmit, onSkip, initialAnswers }: AiQuestionsProps) {
  const baseId = useId();
  const composing = useRef(false);
  const [entries, setEntries] = useState<Answer[]>(() =>
    questions.map(({ options }, index) => {
      const answer = initialAnswers?.[index];
      if (answer && options.includes(answer)) return { choice: answer, draft: '' };
      if (answer || !options.length) return { choice: null, draft: answer ?? '' };
      return { draft: '' };
    }),
  );
  const answers = entries.map(({ choice, draft }) =>
    choice === null ? draft.trim() : (choice ?? ''),
  );
  const canSubmit = answers.length > 0 && answers.every(Boolean);

  function update(index: number, patch: Partial<Answer>) {
    setEntries((current) =>
      current.map((entry, i) => (i === index ? { ...entry, ...patch } : entry)),
    );
  }

  function handleKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.nativeEvent.isComposing || event.keyCode === 229 || composing.current) return;
    if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault();
      if (!event.repeat && canSubmit) onSubmit(answers);
    }
  }

  return (
    <form
      className="ai-questions"
      aria-label={t('ai_questions_region')}
      data-testid="ai-questions"
      onSubmit={(event) => {
        event.preventDefault();
        if (canSubmit) onSubmit(answers);
      }}
    >
      {questions.map(({ title, options }, index) => {
        const entry = entries[index]!;
        const name = `${baseId}-q-${index}`;
        const inputId = `${name}-input`;
        return (
          <fieldset className="ai-question" key={name}>
            <legend className="ai-question-title">{title}</legend>
            {options.length > 0 && (
              <div className="ai-question-options">
                {[...options, null].map((option) => (
                  <label
                    key={option ?? ''}
                    className="ai-question-option"
                    data-testid={option === null ? 'ai-other' : 'ai-option'}
                  >
                    <input
                      type="radio"
                      name={name}
                      checked={entry.choice === option}
                      onChange={() => update(index, { choice: option })}
                      onClick={() => {
                        if (option === null)
                          requestAnimationFrame(() => document.getElementById(inputId)?.focus());
                      }}
                    />
                    <span>{option ?? t('ai_question_other')}</span>
                  </label>
                ))}
              </div>
            )}
            {entry.choice === null && (
              <textarea
                id={inputId}
                className="ai-question-input"
                rows={2}
                autoComplete="off"
                spellCheck={false}
                value={entry.draft}
                aria-label={t('ai_question_answer_label')}
                placeholder={t('ai_question_answer_placeholder')}
                data-testid="ai-answer-input"
                onChange={(event) => update(index, { draft: event.target.value })}
                onCompositionStart={() => {
                  composing.current = true;
                }}
                onCompositionEnd={() => {
                  composing.current = false;
                }}
                onBlur={() => {
                  composing.current = false;
                }}
                onKeyDown={handleKeyDown}
              />
            )}
          </fieldset>
        );
      })}
      <div className="ai-questions-actions">
        <button
          type="button"
          className="text-button"
          data-testid="ai-skip-questions"
          onClick={onSkip}
        >
          {t('ai_questions_skip')}
        </button>
        <button
          type="submit"
          className="primary-button"
          data-testid="ai-submit-answers"
          disabled={!canSubmit}
        >
          {t('ai_questions_submit')}
        </button>
      </div>
    </form>
  );
}
