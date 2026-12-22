import { t } from '../i18n';
import { Icon } from './Icon';

type RowActions = {
  pinned: boolean;
  deleted?: boolean;
  expanded: boolean;
  label: string;
  disabled?: boolean;
  singleDisabled?: boolean;
  onCopy: () => void;
  onPin: () => void;
  onDelete: () => void;
  onMore: (anchor: HTMLButtonElement) => void;
};

export function ClipRowActions({
  pinned,
  deleted,
  expanded,
  label,
  disabled,
  singleDisabled,
  onCopy,
  onPin,
  onDelete,
  onMore,
}: RowActions) {
  const pin = t(pinned ? 'unpin' : 'pin');
  const remove = t(deleted ? 'restore' : 'move_to_trash');
  return (
    <div className="row-actions">
      {!deleted && (
        <>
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
        </>
      )}
      <button
        type="button"
        className="icon-button row-delete"
        disabled={disabled || singleDisabled}
        title={remove}
        aria-label={remove}
        onClick={onDelete}
      >
        <Icon name={deleted ? 'restore' : 'trash'} size={15} />
      </button>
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
    </div>
  );
}
