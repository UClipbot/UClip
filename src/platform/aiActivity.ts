import { t } from '../i18n';
import type { AiStatus } from './aiStream';

export type AiActivity = {
  startedAt: number;
  finishedAt?: number;
  steps: { title: string; text?: string }[];
};

export function beginActivity(title: string): AiActivity {
  return { startedAt: Date.now(), steps: [{ title }] };
}

export function recordActivity(
  activity: AiActivity | undefined,
  title: string,
  delta = '',
): AiActivity {
  const current = activity ?? beginActivity(title);
  const last = current.steps[current.steps.length - 1];
  if (last?.title === title && !delta) return current;
  const same = last?.title === title;
  const text = ((same ? (last.text ?? '') : '') + delta).slice(0, 32000);
  const steps = same ? current.steps.slice(0, -1) : current.steps.slice(-63);
  steps.push(text ? { title, text } : { title });
  return { startedAt: current.startedAt, steps };
}

export function recordStatus(activity: AiActivity | undefined, event: AiStatus) {
  return recordActivity(
    activity,
    t(`ai_step_${event.stage}`),
    event.stage === 'thinking' ? event.delta : undefined,
  );
}
