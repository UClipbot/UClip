import { useLayoutEffect, useRef } from 'react';
import { t } from '../i18n';
import type { AttachedClip } from '../platform/ai';
import { Icon } from './Icon';
import './aiAttachmentCards.css';

export function AiAttachmentCards({
  clips,
  thumbnails,
  onRemove,
}: {
  clips: readonly AttachedClip[];
  thumbnails: Readonly<Record<string, string>>;
  onRemove: (id: string) => void;
}) {
  const tray = useRef<HTMLDivElement>(null);
  const previousCount = useRef(0);
  useLayoutEffect(() => {
    // Keep the first batch in order, then reveal newly appended cards.
    if (tray.current && previousCount.current > 0 && clips.length > previousCount.current) {
      tray.current.scrollTop = tray.current.scrollHeight;
    }
    previousCount.current = clips.length;
  }, [clips.length]);

  if (!clips.length) return null;

  return (
    <div
      ref={tray}
      className="ai-draft-attachments"
      data-testid="ai-attached-clip"
      role="region"
      aria-label={t('ai_pending_attachments')}
    >
      {clips.map((clip, index) => {
        const isImage = clip.type === 'image';
        const typeLabel = t(isImage ? 'image' : 'text');
        const source = clip.source.trim();
        const excerpt = clip.excerpt.trim();
        // The history list may finish loading a thumbnail after the user adds the item.
        const thumbnail = isImage ? (clip.thumbnail ?? thumbnails[clip.id]) : undefined;
        const bodyText = excerpt || (!thumbnail ? source || typeLabel : '');
        const removeLabel =
          clips.length > 1 ? `${t('ai_remove_attached')} ${index + 1}` : t('ai_remove_attached');

        return (
          <div className="ai-attached-clip" data-testid="ai-attachment-card" key={clip.id}>
            <div className="ai-attached-header">
              <span
                className={`ai-attached-type-icon ai-attached-type-icon--${isImage ? 'image' : 'text'}`}
              >
                <Icon name={isImage ? 'image' : 'text'} size={12} />
              </span>
              <span className="ai-attached-type">{typeLabel}</span>
              {source && (
                <span className="ai-attached-source" title={source}>
                  {source}
                </span>
              )}
              {clips.length > 1 && (
                <span className="ai-attached-index">
                  {index + 1} / {clips.length}
                </span>
              )}
              <button
                type="button"
                className="ai-attached-remove"
                aria-label={removeLabel}
                title={t('ai_remove_attached')}
                data-testid="ai-remove-attached"
                onClick={() => onRemove(clip.id)}
              >
                <Icon name="close" size={14} />
              </button>
            </div>
            {(thumbnail || bodyText) && (
              <div className="ai-attached-body">
                {thumbnail && (
                  <img
                    className="ai-attachment-thumbnail"
                    src={thumbnail}
                    alt={excerpt || typeLabel}
                  />
                )}
                {bodyText && (
                  <p className="ai-attached-excerpt" dir="auto" title={bodyText}>
                    {bodyText}
                  </p>
                )}
              </div>
            )}
          </div>
        );
      })}
    </div>
  );
}
