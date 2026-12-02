import { t } from '../i18n';
import { useEffect, useRef } from 'react';
import { Icon } from './Icon';
import { ImagePreview } from './ImagePreview';
import { collectionNames, typeNames, type Clip } from '../demo/clips';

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
}: {
  clip: Clip;
  error?: string;
  pinDisabled?: boolean;
  noteDisabled?: boolean;
  collectionName?: string;
  onBack: () => void;
  onCopy: () => void;
  onPin: () => void;
  onNote?: () => void;
  onMore: (anchor: HTMLElement) => void;
}) {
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
        <button className="primary-button" onClick={onCopy}>
          <Icon name={clip.deleted ? 'restore' : 'copy'} size={15} />
          {clip.deleted ? t('restore') : t('copy')}
        </button>
      </footer>
    </section>
  );
}
