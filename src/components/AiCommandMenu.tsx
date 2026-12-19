import { useEffect, useRef } from 'react';
import { t } from '../i18n';
import type { AiCommandName } from '../platform/aiCommands';
import './aiCommands.css';

type Props = { commands: AiCommandName[]; active: number; onChoose: (name: AiCommandName) => void };

export function AiCommandMenu({ commands, active, onChoose }: Props) {
  const activeRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    activeRef.current?.scrollIntoView?.({ block: 'nearest' });
  }, [active, commands]);
  if (!commands.length) return null;
  return (
    <div className="ai-command-menu" role="listbox" aria-label={t('ai_commands')}>
      {commands.map((name, index) => (
        <button
          key={name}
          ref={index === active ? activeRef : undefined}
          type="button"
          role="option"
          aria-selected={index === active}
          tabIndex={-1}
          className={`ai-command-item${index === active ? ' is-active' : ''}`}
          data-testid={`ai-command-${name}`}
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => onChoose(name)}
        >
          <span className="ai-command-name">/{name}</span>
          <span className="ai-command-desc">{t(`ai_command_${name}`)}</span>
        </button>
      ))}
    </div>
  );
}
