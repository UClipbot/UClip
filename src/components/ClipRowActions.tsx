import type { ReactNode } from 'react';
import { t } from '../i18n';
import { Icon } from './Icon';

type RowActions = {
  pinned: boolean;
  deleted?: boolean;
  expanded: boolean;
  label: string;
  disabled?: boolean;
  deleteDisabled?: boolean;
  singleDisabled?: boolean;
  showCopy?: boolean;
  showPin?: boolean;
  showDelete?: boolean;
  showMore?: boolean;
  pluginButtons?: ReactNode;
  onCopy: () => void;
  onPin: () => void;
  onDelete: () => void;
  onMore: (anchor: HTMLButtonElement) => void;
  onExclude?: () => void;
  excludeCount?: number;
};

export function ClipRowActions({
  pinned,
  deleted,
  expanded,
  label,
  disabled,
  deleteDisabled = disabled,
  singleDisabled,
  showCopy = true,
  showPin = true,
  showDelete = true,
  showMore = true,
  pluginButtons,
  onCopy,
  onPin,
  onDelete,
  onMore,
  onExclude,
  excludeCount,
}: RowActions) {
  const canCopy = !deleted && showCopy;
  const canPin = !deleted && showPin;
  const canDelete = showDelete;
  const canMore = showMore;
  if (
    !onExclude &&
    !pluginButtons &&
    !canMore &&
    (singleDisabled || (!canCopy && !canPin && !canDelete))
  ) {
    return null;
  }

  const excludeLabel =
    excludeCount && excludeCount > 1
      ? t('result_exclusion_selected', { 0: excludeCount })
      : t('result_exclusion_one');

  const pin = t(pinned ? 'unpin' : 'pin');
  const remove = t(deleted ? 'restore' : 'move_to_trash');
  return (
    <div className="row-actions">
      {onExclude && (
        <button
          type="button"
          className="icon-button row-exclude"
          disabled={disabled}
          title={excludeLabel}
          aria-label={excludeLabel}
          onClick={onExclude}
        >
          <svg
            width="15"
            height="15"
            viewBox="0 0 16 16"
            fill="none"
            aria-hidden="true"
            className="row-exclude-icon"
          >
            <circle cx="8" cy="8" r="6" stroke="currentColor" strokeWidth="1.35" />
            <path d="M5.25 8h5.5" stroke="currentColor" strokeWidth="1.35" strokeLinecap="round" />
          </svg>
        </button>
      )}
      {pluginButtons}
      {canCopy && (
        <button
          type="button"
          className="icon-button row-copy"
          disabled={disabled || singleDisabled}
          title={t('copy')}
          aria-label={t('copy')}
          onClick={onCopy}
        >
          <Icon name="copy" size={15} />
        </button>
      )}
      {canPin && (
        <button
          type="button"
          className="icon-button row-pin"
          disabled={disabled || singleDisabled}
          title={pin}
          aria-label={pin}
          aria-pressed={pinned}
          onClick={onPin}
        >
          <Icon name="pin" size={15} />
        </button>
      )}
      {canDelete && (
        <button
          type="button"
          className="icon-button row-delete"
          disabled={deleteDisabled || singleDisabled}
          title={remove}
          aria-label={remove}
          onClick={onDelete}
        >
          <Icon name={deleted ? 'restore' : 'trash'} size={15} />
        </button>
      )}
      {canMore && (
        <button
          type="button"
          className="icon-button row-more"
          disabled={disabled}
          aria-label={label}
          aria-haspopup="menu"
          aria-expanded={expanded}
          title={t('more_content_actions')}
          onClick={(event) => onMore(event.currentTarget)}
        >
          <Icon name="more" size={16} />
        </button>
      )}
    </div>
  );
}
