import { useEffect, useState } from 'react';
import { t } from '../i18n';
import { aiClient, type ImageInsight, type ScanOffer } from '../platform/ai';
import './aiImages.css';

export function ImageScanOffer({
  offer,
  destination,
  onConfirm,
  onSkip,
}: {
  offer: ScanOffer;
  destination: string;
  onConfirm: (count: number) => void;
  onSkip: () => void;
}) {
  const sizes = [...new Set([12, 48, offer.remaining].filter((n) => n <= offer.remaining))];
  const [count, setCount] = useState(sizes[0]!);
  return (
    <div className="ai-scan" data-testid="ai-image-scan">
      <strong>{t('ai_scan_more', { 0: offer.remaining })}</strong>
      <p>{t('ai_scan_notice', { 0: destination })}</p>
      {sizes.length > 1 && (
        <select
          className="ai-chip"
          aria-label={t('ai_scan_scope')}
          value={count}
          onChange={(event) => setCount(Number(event.target.value))}
        >
          {sizes.map((n) => (
            <option key={n} value={n}>
              {t(n === offer.remaining ? 'ai_scan_all' : 'ai_scan_first', { 0: n })}
            </option>
          ))}
        </select>
      )}
      <div className="ai-result-actions">
        <button
          className="primary-button ai-result-btn"
          type="button"
          data-testid="ai-scan-confirm"
          onClick={() => onConfirm(count)}
        >
          {t('ai_scan_confirm', { 0: count })}
        </button>
        <button
          className="secondary-button ai-result-btn"
          type="button"
          data-testid="ai-scan-skip"
          onClick={onSkip}
        >
          {t('ai_scan_skip')}
        </button>
      </div>
    </div>
  );
}

export function ImageInsightPanel({ id }: { id: string }) {
  const [note, setNote] = useState<ImageInsight | null>(null);
  const [error, setError] = useState(false);
  useEffect(() => {
    let current = true;
    void aiClient
      .imageInsight(id)
      .then((value) => {
        if (current) setNote(value);
      })
      .catch(() => {});
    return () => {
      current = false;
    };
  }, [id]);
  if (!note) return null;
  return (
    <details
      className="clip-note-card ai-image-note"
      data-testid="ai-image-note"
      onToggle={(event) => {
        if (event.currentTarget.open) event.currentTarget.scrollIntoView({ block: 'nearest' });
      }}
    >
      <summary>{t('ai_image_note')}</summary>
      <p className="clip-note-card-body">{note.description}</p>
      {note.tags.length > 0 && <p className="record-context">{note.tags.join(' · ')}</p>}
      {note.visibleText && (
        <p className="clip-note-card-body" dir="auto">
          {note.visibleText}
        </p>
      )}
      <button
        className="text-button"
        type="button"
        onClick={() => {
          void aiClient
            .clearImageInsight(id)
            .then(() => setNote(null))
            .catch(() => setError(true));
        }}
      >
        {t('ai_image_note_clear')}
      </button>
      {error && <p role="alert">{t('ai_error_storage')}</p>}
    </details>
  );
}
