import { t } from '../i18n';
import { MAX_REMOTE_FILE_BYTES } from '../generated/contracts';
import { useEffect, useRef } from 'react';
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
  onMore,
  error,
  pinDisabled = false,
  noteDisabled = false,
  collectionName,
  remoteFile,
}: {
  clip: Clip;
  error?: string;
  pinDisabled?: boolean;
  noteDisabled?: boolean;
  collectionName?: string;
  remoteFile?: RemoteFilePanelState;
  onBack: () => void;
  onCopy: () => void;
  onPin: () => void;
  onNote?: () => void;
  onMore: (anchor: HTMLElement) => void;
}) {
  const transferError = remoteFile?.actionError || remoteFile?.checkError;
  const back = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    back.current?.focus();
  }, []);
  return (
    <section className="detail-panel" aria-label={t('content_preview')}>
      <header className="detail-toolbar">
        <button
          ref={back}
          className="text-button"
          onClick={onBack}
          aria-label={t('back_to_history')}
        >
          <Icon name="back" size={16} />
          {t('back')}
        </button>
        <span className="preview-type">{clip.language ?? t(typeNames[clip.type])}</span>
        {onNote && !clip.deleted && (
          <button
            className="icon-button"
            onClick={onNote}
            disabled={noteDisabled}
            aria-label={clip.note ? t('edit_note') : t('add_note')}
            title={clip.note ? t('edit_note') : t('add_note')}
          >
            <Icon name="note" size={17} />
          </button>
        )}
        <button
          className="icon-button"
          onClick={onPin}
          disabled={pinDisabled || clip.deleted}
          aria-label={clip.pinned ? t('unpin') : t('pin_content')}
          aria-pressed={clip.pinned}
        >
          <Icon name="pin" size={17} />
        </button>
        <button
          className="icon-button"
          aria-label={t('more_content_actions')}
          onClick={(event) => onMore(event.currentTarget)}
        >
          <Icon name="more" />
        </button>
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
        <p className="record-context">
          {clip.source} · {t(clip.day)} {clip.time}
          {collectionName
            ? ` · ${collectionName}`
            : clip.collection
              ? ` · ${t(collectionNames[clip.collection])}`
              : ''}
        </p>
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
        {clip.type === 'file' && <h2 className="record-title">{clip.title}</h2>}
        {clip.type === 'image' ? (
          <>
            <ImagePreview
              key={clip.id}
              className="preview-image"
              src={clip.image}
              alt={clip.content || t('image')}
              pinTarget={clip.native && !clip.deleted ? { id: clip.id } : undefined}
            />
            <p className="record-context">{clip.size}</p>
            {clip.native && !clip.deleted && <ImageInsightPanel key={clip.id} id={clip.id} />}
          </>
        ) : (
          <pre className={`full-content ${clip.language ? 'code-content' : ''}`}>
            {clip.content}
          </pre>
        )}
      </div>
      <footer className="detail-footer">
        <span>
          {clip.type === 'file'
            ? t(clip.native ? 'file_references' : 'file_reference_sample')
            : t(typeNames[clip.type])}
        </span>
        <div className="detail-footer-actions">
          {remoteFile && <RemoteFileButton state={remoteFile} />}
          <button className="primary-button" onClick={onCopy}>
            <Icon name={clip.deleted ? 'restore' : 'copy'} size={15} />
            {clip.deleted ? t('restore') : t('copy')}
          </button>
        </div>
      </footer>
    </section>
  );
}
