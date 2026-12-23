import { useEffect, useId, useState } from 'react';
import type { Clip } from '../demo/clips';
import { t } from '../i18n';
import './exclusions.css';

export type SearchExclusionBarProps = {
  excluded: Clip[];
  selectedCount: number;
  busy: boolean;
  onUndo: () => void;
  onRestore: (id?: string) => void;
  onExcludeSelected: () => void;
};

function summarizeClipText(clip: Clip): string {
  const raw = (clip.title || clip.content || '').replace(/\s+/g, ' ').trim();
  if (!raw) {
    return t('result_exclusion_untitled');
  }
  return raw.length > 72 ? `${raw.slice(0, 72)}…` : raw;
}

export function SearchExclusionBar({
  excluded,
  selectedCount,
  busy,
  onUndo,
  onRestore,
  onExcludeSelected,
}: SearchExclusionBarProps) {
  const [open, setOpen] = useState(false);
  const listId = useId();

  const hasExcluded = excluded.length > 0;
  const showExcludeSelected = selectedCount > 1;

  useEffect(() => {
    if (!hasExcluded && open) {
      setOpen(false);
    }
  }, [hasExcluded, open]);

  if (!hasExcluded && !showExcludeSelected) {
    return null;
  }

  const copy = {
    region: t('result_exclusion_list'),
    excludedCount: t('result_exclusion_count', { 0: excluded.length }),
    excludeSelected: t('result_exclusion_selected', { 0: selectedCount }),
    undo: t('undo'),
    restoreAll: t('result_exclusion_restore_all'),
    restoreOne: t('restore'),
    listLabel: t('result_exclusion_list'),
  };

  return (
    <section className="search-exclusion-bar" aria-label={copy.region}>
      <div className="search-exclusion-head">
        <div className="search-exclusion-primary">
          {hasExcluded && (
            <button
              type="button"
              className="search-exclusion-toggle"
              aria-expanded={open}
              aria-controls={listId}
              onClick={() => setOpen((prev) => !prev)}
            >
              <svg
                className="search-exclusion-icon"
                width="13"
                height="13"
                viewBox="0 0 16 16"
                fill="none"
                aria-hidden="true"
              >
                <circle cx="8" cy="8" r="6.25" stroke="currentColor" strokeWidth="1.4" />
                <path
                  d="M5.25 8h5.5"
                  stroke="currentColor"
                  strokeWidth="1.4"
                  strokeLinecap="round"
                />
              </svg>
              <span className="search-exclusion-count">{copy.excludedCount}</span>
              <svg
                className={`search-exclusion-chevron${open ? ' is-open' : ''}`}
                width="12"
                height="12"
                viewBox="0 0 16 16"
                fill="none"
                aria-hidden="true"
              >
                <path
                  d="M4.5 6.25L8 9.75l3.5-3.5"
                  stroke="currentColor"
                  strokeWidth="1.4"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                />
              </svg>
            </button>
          )}
          {showExcludeSelected && (
            <button
              type="button"
              className="search-exclusion-btn search-exclusion-btn-batch"
              disabled={busy}
              onClick={onExcludeSelected}
            >
              <svg
                className="search-exclusion-icon"
                width="12"
                height="12"
                viewBox="0 0 16 16"
                fill="none"
                aria-hidden="true"
              >
                <circle cx="8" cy="8" r="6.25" stroke="currentColor" strokeWidth="1.4" />
                <path
                  d="M5.25 8h5.5"
                  stroke="currentColor"
                  strokeWidth="1.4"
                  strokeLinecap="round"
                />
              </svg>
              <span>{copy.excludeSelected}</span>
            </button>
          )}
        </div>

        {hasExcluded && (
          <div className="search-exclusion-actions">
            <button
              type="button"
              className="search-exclusion-link"
              disabled={busy}
              onClick={onUndo}
            >
              {copy.undo}
            </button>
            <button
              type="button"
              className="search-exclusion-link"
              disabled={busy}
              onClick={() => onRestore()}
            >
              {copy.restoreAll}
            </button>
          </div>
        )}
      </div>

      {hasExcluded && open && (
        <ul id={listId} className="search-exclusion-list" aria-label={copy.listLabel}>
          {excluded.map((item) => {
            const summary = summarizeClipText(item);
            const restoreLabel = `${copy.restoreOne} · ${summary}`;
            return (
              <li key={item.id} className="search-exclusion-item">
                <span className="search-exclusion-text" title={summary}>
                  {summary}
                </span>
                <button
                  type="button"
                  className="search-exclusion-restore"
                  disabled={busy}
                  aria-label={restoreLabel}
                  onClick={() => onRestore(item.id)}
                >
                  {copy.restoreOne}
                </button>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
