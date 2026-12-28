import type { ReactNode } from 'react';
import type { ClipType } from '../demo/clips';
import { getLocale, t } from '../i18n';
import { formatKey } from '../platform/keyboard';
import {
  isDirectCopyPlugin,
  localizedPluginLabel,
  pluginActionLabel,
  pluginActionsForType,
  type MenuPlugin,
} from '../platform/plugins';
import type { RecordAction } from '../platform/quickPaste';
import { hasTransformChoice, isTranslationPlugin } from '../platform/transforms';
import { Icon } from './Icon';

/** Shared actions for one active native record. Each window owns its action targets. */
export function RecordMenuItems({
  type,
  pinned,
  hasNote,
  hasCollections,
  plugins,
  modifier,
  disabled,
  busy,
  canEdit,
  remoteFile,
  showPin = true,
  showDelete = true,
  onAi,
  onMore,
  onPinImage,
  onAction,
}: {
  type: ClipType;
  pinned: boolean;
  hasNote: boolean;
  hasCollections: boolean;
  plugins: MenuPlugin[];
  modifier: string;
  disabled?: boolean;
  busy?: boolean;
  canEdit: boolean;
  remoteFile?: ReactNode;
  showPin?: boolean;
  showDelete?: boolean;
  onAi?: () => void;
  onMore?: () => void;
  onPinImage: () => void;
  onAction: (action: RecordAction) => void;
}) {
  const actions = pluginActionsForType(plugins, type).filter(
    ({ plugin }) => !isTranslationPlugin(plugin),
  );
  const locked = disabled || busy;
  const locale = getLocale();
  return (
    <>
      <button
        role="menuitem"
        data-testid="view-history-item"
        disabled={disabled}
        onClick={() => onAction({ kind: 'preview' })}
      >
        <Icon name="text" size={15} />
        {t('view_full_content')}
      </button>
      {onAi && (
        <button role="menuitem" data-testid="add-to-ai" disabled={disabled} onClick={onAi}>
          <Icon name="robot" size={15} />
          {t('ai_add_to_chat')}
        </button>
      )}
      {type === 'text' && plugins.some(isTranslationPlugin) && (
        <button
          role="menuitem"
          data-testid="translate-item"
          disabled={locked}
          onClick={() => onAction({ kind: 'translate' })}
        >
          <Icon name="translate" size={15} />
          {t('translate_item')}
        </button>
      )}
      {type === 'image' && (
        <button role="menuitem" data-testid="pin-image" disabled={disabled} onClick={onPinImage}>
          <Icon name="pin" size={15} />
          {t('pin_image_to_desktop')}
        </button>
      )}
      {remoteFile}
      {type !== 'image' && (
        <button
          role="menuitem"
          data-testid="edit-clip"
          disabled={!canEdit}
          onClick={() => onAction({ kind: 'edit' })}
        >
          <Icon name="text" size={15} />
          {t('edit_record')}
        </button>
      )}
      <button
        role="menuitem"
        data-testid="edit-note"
        disabled={locked}
        onClick={() => onAction({ kind: 'note' })}
      >
        <Icon name="note" size={15} />
        {t(hasNote ? 'edit_note' : 'add_note')}
      </button>
      {showPin && (
        <button
          role="menuitem"
          data-testid="toggle-pin"
          disabled={locked}
          onClick={() => onAction({ kind: 'pin' })}
        >
          <Icon name="pin" size={15} />
          {t(pinned ? 'unpin' : 'pin')}
        </button>
      )}
      {actions.length > 0 && <div className="menu-separator" />}
      {actions.map(({ plugin, action, isPrimary }) => {
        const choice = hasTransformChoice(plugin, type);
        if (choice && !isPrimary) return null;
        const directCopy = isDirectCopyPlugin(plugin);
        const pluginName = localizedPluginLabel(plugin.manifest.name, locale);
        const shortcut =
          isPrimary && plugin.itemShortcut ? formatKey(plugin.itemShortcut, modifier) : null;
        const hint = choice
          ? t('transform_choice')
          : directCopy
            ? shortcut
              ? t('plugin_menu_copy_shortcut_0', { 0: shortcut })
              : t('plugin_menu_copy_hint')
            : shortcut;
        return (
          <button
            key={`${plugin.manifest.id}:${action.id}`}
            role="menuitem"
            data-testid={
              choice
                ? `transform-${plugin.manifest.id}`
                : `clip-plugin-action-${plugin.manifest.id}-${action.id}`
            }
            disabled={locked}
            title={directCopy ? t('plugin_menu_copy_title_0', { 0: pluginName }) : pluginName}
            onClick={() =>
              onAction({
                kind: 'plugin',
                plugin: plugin.manifest.id,
                digest: plugin.digest,
                action: action.id,
              })
            }
          >
            <Icon name="puzzle" size={15} />
            <span>{choice ? pluginName + '…' : pluginActionLabel(plugin, action, locale)}</span>
            {hint && <span className="menu-shortcut">{hint}</span>}
          </button>
        );
      })}
      <button
        role="menuitem"
        disabled={locked}
        data-testid="move-to-collection"
        onClick={() => onAction({ kind: 'move' })}
      >
        <Icon name="folder" size={15} />
        {t('move_to_collection')}
      </button>
      <button
        role="menuitem"
        disabled={locked || !hasCollections}
        data-testid="copy-to-collection"
        onClick={() => onAction({ kind: 'copyToCollection' })}
      >
        <Icon name="copy" size={15} />
        {t('copy_to_collection')}
      </button>
      {onMore && (
        <button role="menuitem" data-testid="quick-main-actions" onClick={onMore}>
          <Icon name="more" size={15} />
          {t('more_content_actions')}
        </button>
      )}
      {showDelete && (
        <>
          <div className="menu-separator" />
          <button
            role="menuitem"
            className="destructive"
            data-testid="delete-history-item"
            disabled={locked}
            onClick={() => onAction({ kind: 'delete' })}
          >
            <Icon name="trash" size={15} />
            {t('move_to_trash')}
          </button>
        </>
      )}
    </>
  );
}
