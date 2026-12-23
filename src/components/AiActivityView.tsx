import { t } from '../i18n';
import type { AiActivity } from '../platform/aiActivity';
import './aiActivity.css';

export interface AiActivityViewProps {
  activity: AiActivity;
  running: boolean;
  now: number;
}

function formatElapsed(ms: number): string {
  const totalSeconds = Math.max(0, Math.floor(ms / 1000));
  if (totalSeconds < 60) return `${totalSeconds}s`;
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  return `${minutes}m ${seconds}s`;
}

export function AiActivityView({ activity, running, now }: AiActivityViewProps) {
  if (!activity.steps.length) return null;
  const lastStep = activity.steps[activity.steps.length - 1]!;
  const endTime = running ? now : (activity.finishedAt ?? now);
  const elapsed = formatElapsed(endTime - activity.startedAt);

  return (
    <details className="ai-activity-details" data-testid="ai-activity">
      <summary aria-busy={running ? 'true' : undefined}>
        {running && <span className="ai-spinner ai-activity-spinner" aria-hidden="true" />}
        <span className="ai-activity-title" dir="auto" title={lastStep.title}>
          {running ? lastStep.title : t('ai_activity_title')}
        </span>
        <span className="ai-activity-meta">
          <span>{elapsed}</span>
          <span className="ai-activity-state">
            {t(running ? 'ai_activity_running' : 'ai_activity_done')}
          </span>
        </span>
      </summary>
      <div className="ai-activity-body">
        {activity.steps.map((step, index) => (
          <div className="ai-activity-step" key={`${index}-${step.title}`}>
            <div className="ai-activity-step-title" dir="auto">
              {step.title}
            </div>
            {step.text && (
              <pre className="ai-activity-step-text" dir="auto">
                {step.text}
              </pre>
            )}
          </div>
        ))}
      </div>
    </details>
  );
}
