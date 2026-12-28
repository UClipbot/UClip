import { useEffect, useState } from 'react';
import type { QuickPasteItem, RemoteFileStatus } from '../generated/contracts';
import { t } from '../i18n';
import { safeError } from '../platform/client';
import {
  quickPasteFileStatus,
  readQuickPasteMenu,
  type QuickPasteMenu,
  type QuickPasteTarget,
  type RecordAction,
} from '../platform/quickPaste';
import { ActionMenu } from './ActionMenu';
import { Icon } from './Icon';
import { RecordMenuItems } from './RecordMenuItems';
import { RemoteFileButton } from './RemoteFileButton';

export type ItemMenu = QuickPasteTarget & {
  anchor: HTMLButtonElement;
  point?: { x: number; y: number };
};

export function QuickPasteItemMenu({
  menu,
  item,
  copyOnly,
  mac,
  visibility,
  onAi,
  onMore,
  onClose,
  onSelect,
  onPinImage,
  onAction,
}: {
  menu: ItemMenu;
  item: QuickPasteItem;
  copyOnly: boolean;
  mac: boolean;
  visibility: { copy: boolean; pin: boolean; delete: boolean };
  onAi?: () => void;
  onMore: () => void;
  onClose: () => void;
  onSelect: (paste: boolean) => void;
  onPinImage: () => void;
  onAction: (action: RecordAction) => void;
}) {
  const [info, setInfo] = useState<QuickPasteMenu>();
  const [failure, setFailure] = useState('');
  const [remote, setRemote] = useState<{ status?: RemoteFileStatus; checkError?: string }>({});
  const [retry, setRetry] = useState(0);
  const { token, slot, search } = menu;
  useEffect(() => {
    let current = true;
    void readQuickPasteMenu({ token, slot, search }).then(
      (data) => {
        if (current) setInfo(data);
      },
      (error) => {
        if (current) setFailure(safeError(error).message);
      },
    );
    return () => {
      current = false;
    };
  }, [token, slot, search]);
  useEffect(() => {
    if (item.kind !== 'files') return;
    let current = true;
    setRemote({});
    void quickPasteFileStatus({ token, slot, search }).then(
      (status) => {
        if (current) setRemote({ status });
      },
      (error) => {
        if (current) setRemote({ checkError: safeError(error).message });
      },
    );
    return () => {
      current = false;
    };
  }, [token, slot, search, item.kind, retry]);
  return (
    <ActionMenu anchor={menu.anchor} point={menu.point} onClose={onClose}>
      {!copyOnly && (
        <button role="menuitem" data-testid="paste-quick-item" onClick={() => onSelect(true)}>
          <Icon name="copy" size={15} />
          {t('paste')}
        </button>
      )}
      {visibility.copy && (
        <button role="menuitem" data-testid="copy-history-item" onClick={() => onSelect(false)}>
          <Icon name="copy" size={15} />
          {t('copy')}
        </button>
      )}
      {!info && !failure && (
        <p role="status" className="menu-label quick-menu-loading">
          {t('plugin_loading')}
        </p>
      )}
      {failure && (
        <p role="status" className="menu-label">
          {t(failure)}
        </p>
      )}
      {info?.plugins === null && (
        <p role="status" className="menu-label">
          {t('plugin_error_storage')}
        </p>
      )}
      {info && (
        <RecordMenuItems
          {...info}
          showPin={visibility.pin}
          showDelete={visibility.delete}
          onAi={onAi}
          onMore={onMore}
          plugins={info.plugins ?? []}
          type={item.kind === 'files' ? 'file' : item.kind}
          modifier={mac ? '⌘' : 'Ctrl'}
          canEdit={true}
          onAction={onAction}
          onPinImage={onPinImage}
          remoteFile={
            item.kind === 'files' &&
            remote.status?.role !== 'unavailable' &&
            !(remote.status?.role === 'source' && remote.status.uploaded) && (
              <RemoteFileButton
                menuAction={(run) => run()}
                state={{
                  ...remote,
                  key: String(slot),
                  busy: false,
                  pending: false,
                  recheck: () => setRetry((n) => n + 1),
                  transfer: () =>
                    onAction({ kind: remote.status?.role === 'source' ? 'upload' : 'download' }),
                }}
              />
            )
          }
        />
      )}
    </ActionMenu>
  );
}
