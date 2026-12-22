import { t } from '../i18n';
import type { RemoteFilePanelState } from '../platform/useRemoteFileTransfer';
import { Icon, type IconName } from './Icon';

export function RemoteFileButton({
  state,
  menuAction,
  disabled,
}: {
  state: RemoteFilePanelState;
  menuAction?: (action: () => void) => void;
  disabled?: boolean;
}) {
  const { status, busy, pending, recheck, transfer, requestDelete } = state;
  let icon: IconName = 'sync';
  let label: string;
  let action: (() => void) | undefined;
  let testId: string | undefined;
  if (state.checkError) {
    label = t('retry_check_server_file');
    action = recheck;
  } else if (!status) {
    label = t('checking_server_file');
  } else if (status.role === 'source') {
    if (status.uploaded) {
      icon = 'trash';
      testId = 'remote-file-delete';
      label = t(pending ? 'deleting_from_server' : 'delete_from_server');
      action = requestDelete;
    } else {
      icon = 'upload';
      testId = 'remote-file-upload';
      label = t(pending ? 'uploading_to_server' : 'upload_to_server');
      action = transfer;
    }
  } else if (status.uploaded) {
    icon = 'download';
    testId = 'remote-file-download';
    label = t(pending ? 'downloading_from_server' : 'download_from_server');
    action = transfer;
  } else {
    label = t('not_uploaded_to_server');
    action = recheck;
  }
  const buttonClass = menuAction ? '' : 'secondary-button';
  return (
    <button
      type="button"
      className={action === requestDelete ? `${buttonClass} destructive` : buttonClass}
      role={menuAction ? 'menuitem' : undefined}
      data-testid={menuAction && testId ? 'menu-' + testId : testId}
      disabled={disabled || busy || !action}
      title={action === recheck ? t('retry_check_server_file') : undefined}
      onClick={() => {
        if (action === transfer && menuAction) menuAction(transfer);
        else action?.();
      }}
    >
      <Icon name={icon} size={15} />
      {label}
    </button>
  );
}
