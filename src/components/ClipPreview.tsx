import { t } from '../i18n';
import { MAX_REMOTE_FILE_BYTES } from '../generated/contracts';
import { useEffect, useRef, type RefObject } from 'react';
import { Icon } from './Icon';
import { ImagePreview } from './ImagePreview';
import { ImageInsightPanel } from './AiImages';
import { collectionNames, typeNames, type Clip } from '../demo/clips';
import { RemoteFileButton } from './RemoteFileButton';
import type { RemoteFilePanelState } from '../platform/useRemoteFileTransfer';

export function ClipPreview({
  clip,
  onBack,
  onCopy,
  onPin,
  onNote,
  onEdit,
  onDelete,
  onMore,
  error,
  pinDisabled = false,
  noteDisabled = false,
  editDisabled = false,
  deleteDisabled = false,
  collectionName,
  remoteFile,
  embedded = false,
  autoFocus = !embedded,
  deletedPreviewUnavailable = false,
  panelRef,
}: {
  clip: Clip;
  error?: string;
  pinDisabled?: boolean;
  noteDisabled?: boolean;
  editDisabled?: boolean;
  deleteDisabled?: boolean;
  collectionName?: string;
  remoteFile?: RemoteFilePanelState;
  embedded?: boolean;
  autoFocus?: boolean;
  deletedPreviewUnavailable?: boolean;
  panelRef?: RefObject<HTMLElement | null>;
  onBack: () => void;
  onCopy: () => void;
  onPin: () => void;
  onNote?: () => void;
  onEdit?: () => void;
  onDelete?: () => void;
  onMore: (anchor: HTMLElement) => void;
}) {
  const transferError = remoteFile?.actionError || remoteFile?.checkError;
  const primaryFocusRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (autoFocus) primaryFocusRef.current?.focus({ preventScroll: true });
  }, [autoFocus, clip.id]);

  const hostName = clip.sourceHost?.trim() || t('unknown_host');
  const resolvedCollection =
    collectionName ?? (clip.collection ? t(collectionNames[clip.collection]) : undefined);
  const badgeKind = clip.language ? 'code' : clip.type;
  const badgeIcon = clip.language ? 'code' : clip.type;
  const badgeLabel = clip.language ?? t(typeNames[clip.type]);
  const showTitle =
    clip.type === 'file' ||
    clip.type === 'link' ||
    (!!clip.title && clip.title.trim() !== clip.content.trim().slice(0, clip.title.trim().length));

  return (
    <section
      ref={panelRef}
      className={`detail-panel ${embedded ? 'detail-panel--embedded' : ''}`}
      aria-label={t('content_preview')}
    >
      <header className="detail-toolbar">
        {!embedded && (
          <button
            ref={primaryFocusRef}
            type="button"
            className="text-button"
            onClick={onBack}
            aria-label={t('back_to_history')}
          >
            <Icon name="back" size={16} />
            {t('back')}
          </button>
        )}
        <span className={`row-type-badge row-type-badge--${badgeKind}`}>
          <Icon name={badgeIcon} size={12} />
          <span>{badgeLabel}</span>
        </span>
        <div className="detail-toolbar-actions">
          <button
            ref={embedded ? primaryFocusRef : undefined}
            type="button"
            className="primary-button detail-copy-btn"
            onClick={onCopy}
          >
            <Icon name={clip.deleted ? 'restore' : 'copy'} size={14} />
            <span>{clip.deleted ? t('restore') : t('copy')}</span>
          </button>
          {!clip.deleted && (
            <button
              type="button"
              className={`icon-button detail-action-btn ${clip.pinned ? 'is-active' : ''}`}
              onClick={onPin}
              disabled={pinDisabled}
              aria-label={clip.pinned ? t('unpin') : t('pin_content')}
              title={clip.pinned ? t('unpin') : t('pin_content')}
              aria-pressed={clip.pinned}
            >
              <Icon name="pin" size={15} />
            </button>
          )}
          {onNote && !clip.deleted && (
            <button
              type="button"
              className={`icon-button detail-action-btn ${clip.note ? 'is-active' : ''}`}
              onClick={onNote}
              disabled={noteDisabled}
              aria-label={clip.note ? t('edit_note') : t('add_note')}
              title={clip.note ? t('edit_note') : t('add_note')}
            >
              <Icon name="note" size={15} />
            </button>
          )}
          {onEdit && !clip.deleted && (
            <button
              type="button"
              className="icon-button detail-action-btn"
              onClick={onEdit}
              disabled={editDisabled}
              aria-label={t('edit_record')}
              title={t('edit_record')}
            >
              <Icon name="edit" size={15} />
            </button>
          )}
          {onDelete && !clip.deleted && (
            <button
              type="button"
              className="icon-button detail-action-btn detail-action-btn--danger"
              onClick={onDelete}
              disabled={deleteDisabled}
              aria-label={t('delete')}
              title={t('delete')}
            >
              <Icon name="trash" size={15} />
            </button>
          )}
          <button
            type="button"
            className="icon-button detail-action-btn"
            aria-label={t('more_content_actions')}
            title={t('more_content_actions')}
            onClick={(event) => onMore(event.currentTarget)}
          >
            <Icon name="more" size={15} />
          </button>
        </div>
      </header>

      <div className="detail-scroll">
        {error && (
          <p role="alert" className="detail-error">
            {t(error)}
          </p>
        )}
        {transferError && (
          <p role="alert" className="detail-error">
            {t(transferError)}
          </p>
        )}
        {remoteFile?.status?.role === 'source' && (
          <p className="remote-file-hint">
            {remoteFile.status.uploaded
              ? t('server_file_snapshot_hint')
              : t('server_file_upload_hint', { 0: MAX_REMOTE_FILE_BYTES / 1024 / 1024 })}
          </p>
        )}
        {remoteFile?.status?.role === 'receiver' && !remoteFile.status.uploaded && (
          <p role="status" className="remote-file-hint">
            {t('not_uploaded_to_server_hint')}
          </p>
        )}

        {showTitle && <h2 className="record-title">{clip.title}</h2>}

        {clip.note && (
          <div className="clip-note-card" aria-label={t('note')}>
            <div className="clip-note-card-header">
              <Icon name="note" size={13} />
              <span>{t('note')}</span>
              {onNote && !clip.deleted && (
                <button
                  type="button"
                  className="text-button"
                  disabled={noteDisabled}
                  onClick={onNote}
                >
                  {t('edit_note')}
                </button>
              )}
            </div>
            <p className="clip-note-card-body">{clip.note}</p>
          </div>
        )}

        <div className="detail-stage">
          {deletedPreviewUnavailable ? (
            <div className="detail-stage-body">
              <p className="detail-unavailable-hint">{t('deleted_record_preview_unavailable')}</p>
              {clip.content && <pre className="full-content">{clip.content}</pre>}
            </div>
          ) : clip.type === 'image' ? (
            <>
              <div className="detail-img-stage">
                <ImagePreview
                  key={clip.id}
                  className="preview-image"
                  src={clip.image}
                  alt={clip.content || t('image')}
                  pinTarget={clip.native && !clip.deleted ? { id: clip.id } : undefined}
                />
              </div>
              {clip.size && <p className="detail-stage-caption">{clip.size}</p>}
            </>
          ) : clip.type === 'link' ? (
            <div className="detail-link-stage">
              <pre className="full-content detail-link-url">{clip.content}</pre>
            </div>
          ) : clip.language ? (
            <>
              <div className="detail-code-head">
                <span>{clip.language}</span>
              </div>
              <pre className="full-content code-content detail-code-block">{clip.content}</pre>
            </>
          ) : clip.type === 'file' ? (
            <div className="detail-file-stage">
              <pre className="full-content code-content">{clip.content}</pre>
            </div>
          ) : (
            <pre className="full-content detail-text-block">{clip.content}</pre>
          )}
        </div>

        {clip.type === 'image' && clip.native && !clip.deleted && !deletedPreviewUnavailable && (
          <ImageInsightPanel key={clip.id} id={clip.id} />
        )}

        <dl className="detail-meta-card">
          <div className="detail-meta-item">
            <dt>{t('detail_source')}</dt>
            <dd title={clip.source}>{clip.source}</dd>
          </div>
          <div className="detail-meta-item">
            <dt>{t('detail_source_host')}</dt>
            <dd>
              <span className="detail-meta-host" title={hostName}>
                <Icon name="monitor" size={12} className="source-host-icon" />
                <span className="source-host-name">{hostName}</span>
              </span>
            </dd>
          </div>
          <div className="detail-meta-item">
            <dt>{t('detail_time')}</dt>
            <dd>{`${t(clip.day)} ${clip.time}`}</dd>
          </div>
          <div className="detail-meta-item">
            <dt>{t('collections')}</dt>
            <dd title={resolvedCollection ?? t('uncategorized')}>
              {resolvedCollection ?? t('uncategorized')}
            </dd>
          </div>
          {clip.size && (
            <div className="detail-meta-item">
              <dt>{t('detail_size')}</dt>
              <dd>{clip.size}</dd>
            </div>
          )}
        </dl>
      </div>

      {(remoteFile || !embedded) && (
        <footer className="detail-footer">
          <span>
            {clip.type === 'file'
              ? t(clip.native ? 'file_references' : 'file_reference_sample')
              : t(typeNames[clip.type])}
          </span>
          <div className="detail-footer-actions">
            {remoteFile && <RemoteFileButton state={remoteFile} />}
            {!embedded && (
              <button type="button" className="primary-button" onClick={onCopy}>
                <Icon name={clip.deleted ? 'restore' : 'copy'} size={15} />
                {clip.deleted ? t('restore') : t('copy')}
              </button>
            )}
          </div>
        </footer>
      )}
    </section>
  );
}
