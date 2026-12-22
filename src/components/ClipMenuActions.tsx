import { type ReactNode } from 'react';
import { t } from '../i18n';
import { Icon } from './Icon';

// Keep these controls in the same relative order in the main and quick windows.
// Window-specific tools live between the common actions and the destructive one.
type Props = {
  pinned: boolean;
  disabled: boolean;
  count?: number;
  deleted?: boolean;
  aiTitle?: string;
  onCopy: () => void;
  onPin: () => void;
  onDetail: () => void;
  onAi?: () => void;
  onDelete: () => void;
  children?: ReactNode;
};

export function ClipMenuActions({
  pinned,
  disabled,
  count = 1,
  deleted = false,
  aiTitle,
  onCopy,
  onPin,
  onDetail,
  onAi,
  onDelete,
  children,
}: Props) {
  const multi = count > 1;
  return (
    <>
      {!deleted && (
        <>
          <button
            type="button"
            role="menuitem"
            data-testid="copy-history-item"
            disabled={disabled}
            onClick={onCopy}
          >
            <Icon name="copy" size={15} />
            {t('copy')}
          </button>
          {!multi && (
            <>
              <button
                type="button"
                role="menuitem"
                data-testid="toggle-pin"
                disabled={disabled}
                onClick={onPin}
              >
                <Icon name="pin" size={15} />
                {t(pinned ? 'unpin' : 'pin')}
              </button>
              <div className="menu-separator" />
              <button
                type="button"
                role="menuitem"
                data-testid="view-history-item"
                disabled={disabled}
                onClick={onDetail}
              >
                <Icon name="text" size={15} />
                {t('view_full_content')}
              </button>
            </>
          )}
          {onAi && (
            <button
              type="button"
              role="menuitem"
              data-testid="add-to-ai"
              title={aiTitle}
              disabled={disabled}
              onClick={onAi}
            >
              <Icon name="robot" size={15} />
              {multi ? t('ai_add_selected_to_chat', { 0: count }) : t('ai_add_to_chat')}
            </button>
          )}
        </>
      )}
      {children}
      {!deleted && <div className="menu-separator" />}
      <button
        type="button"
        role="menuitem"
        className={deleted ? undefined : 'destructive'}
        data-testid="delete-history-item"
        disabled={disabled}
        onClick={onDelete}
      >
        <Icon name={deleted ? 'restore' : 'trash'} size={15} />
        {t(deleted ? 'restore' : multi ? 'delete_selected' : 'move_to_trash')}
      </button>
    </>
  );
}
