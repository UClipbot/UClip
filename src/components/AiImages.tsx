import { useEffect, useState, type Ref } from 'react';
import { t } from '../i18n';
import { aiClient, aiErrorMessageKey, type ImageInsight, type ScanOffer } from '../platform/ai';
import './aiImages.css';

export function ImageScanOffer({
  offer,
  destination,
  confirmRef,
  onConfirm,
  onSkip,
}: {
  offer: ScanOffer;
  destination: string;
  confirmRef: Ref<HTMLButtonElement>;
  onConfirm: (count: number) => void;
  onSkip: () => void;
}) {
  const remaining = Math.max(0, offer.remaining);
  const total = Math.max(offer.total, remaining);
  const checked = total - remaining;
  const sizes = [...new Set([12, 48, remaining].filter((n) => n > 0 && n <= remaining))];
  const [count, setCount] = useState(sizes[0] ?? remaining);
  const selected = sizes.includes(count) ? count : (sizes[0] ?? remaining);
  const nextStart = checked + 1;
  const nextEnd = checked + selected;
  const isText = offer.kind === 'text';
  const interrupted = offer.interrupted;
  const isPaused = interrupted === 'cancelled';
  const confirmKey = isText
    ? interrupted
      ? selected === 1
        ? 'ai_text_scan_resume_confirm_one'
        : 'ai_text_scan_resume_confirm'
      : selected === 1
        ? 'ai_text_scan_confirm_one'
        : 'ai_text_scan_confirm'
    : interrupted
      ? selected === 1
        ? 'ai_scan_resume_confirm_one'
        : 'ai_scan_resume_confirm'
      : selected === 1
        ? 'ai_scan_confirm_one'
        : 'ai_scan_confirm';
  return (
    <div className="ai-scan" data-testid={isText ? 'ai-text-scan' : 'ai-image-scan'}>
      {interrupted && (
        <div
          className={
            isPaused
              ? 'ai-scan-interrupted ai-scan-interrupted--paused'
              : 'ai-scan-interrupted ai-scan-interrupted--error'
          }
          role={isPaused ? 'status' : 'alert'}
        >
          <p className="ai-scan-interrupted-reason">
            {isPaused ? t('ai_scan_paused') : t(aiErrorMessageKey(interrupted))}
          </p>
          <p className="ai-scan-interrupted-hint">{t('ai_scan_resume_hint')}</p>
        </div>
      )}
      <strong>
        {t(isText ? 'ai_text_scan_more' : 'ai_scan_more', { 0: checked, 1: total, 2: remaining })}
      </strong>
      <p>
        {isText
          ? t('ai_text_scan_notice', { 0: selected, 1: destination })
          : t('ai_scan_notice', { 0: destination })}
      </p>
      {sizes.length > 1 && (
        <select
          className="ai-chip"
          aria-label={t(isText ? 'ai_text_scan_scope' : 'ai_scan_scope')}
          value={selected}
          onChange={(event) => setCount(Number(event.target.value))}
        >
          {sizes.map((n) => (
            <option key={n} value={n}>
              {t(
                isText
                  ? n === remaining
                    ? 'ai_text_scan_all'
                    : 'ai_text_scan_next'
                  : n === remaining
                    ? 'ai_scan_all'
                    : 'ai_scan_next',
                { 0: n },
              )}
            </option>
          ))}
        </select>
      )}
      {selected > 0 && (
        <p>
          {nextStart === nextEnd
            ? t(isText ? 'ai_text_scan_range_single' : 'ai_scan_range_single', {
                0: nextStart,
                1: total,
              })
            : t(isText ? 'ai_text_scan_range' : 'ai_scan_range', {
                0: nextStart,
                1: nextEnd,
                2: total,
              })}
        </p>
      )}
      <div className="ai-result-actions">
        <button
          className="primary-button ai-result-btn"
          type="button"
          data-testid="ai-scan-confirm"
          ref={confirmRef}
          onClick={() => onConfirm(selected)}
        >
          {t(confirmKey, { 0: selected })}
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
