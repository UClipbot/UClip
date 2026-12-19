import { useEffect, useRef, useState } from 'react';
import { t } from '../i18n';
import { aiClient, aiErrorMessageKey, type RecentSearch } from '../platform/ai';
import { formatAiHistoryFilters } from './AiHistoryResult';
import { Icon } from './Icon';
import './aiRecentSearches.css';

export function AiRecentSearches({
  onOpen,
  onClose,
}: {
  onOpen: (item: RecentSearch) => void;
  onClose: () => void;
}) {
  const [entries, setEntries] = useState<RecentSearch[]>();
  const [error, setError] = useState('');
  const [confirming, setConfirming] = useState(false);
  const panel = useRef<HTMLDivElement>(null);
  const close = useRef(onClose);
  close.current = onClose;
  useEffect(() => {
    let mounted = true;
    panel.current?.focus();
    void aiClient.recentSearches().then(
      (items) => {
        if (mounted) setEntries(items);
      },
      (failure) => {
        if (mounted) setError(aiErrorMessageKey(failure));
      },
    );
    const outside = (event: PointerEvent) => {
      if (
        event.target instanceof Element &&
        !panel.current?.contains(event.target) &&
        !event.target.closest('[data-testid=ai-recent]')
      )
        close.current();
    };
    document.addEventListener('pointerdown', outside, true);
    return () => {
      mounted = false;
      document.removeEventListener('pointerdown', outside, true);
    };
  }, []);
  async function clear() {
    if (!confirming) return setConfirming(true);
    try {
      await aiClient.clearSearches();
      panel.current?.focus();
      setEntries([]);
      setError('');
    } catch (failure) {
      setError(aiErrorMessageKey(failure));
    }
    setConfirming(false);
  }

  return (
    <div
      ref={panel}
      tabIndex={-1}
      className="ai-recent"
      role="dialog"
      aria-label={t('ai_recent')}
      onKeyDown={(event) => {
        if (event.key === 'Escape') {
          event.preventDefault();
          event.stopPropagation();
          onClose();
        }
      }}
    >
      <div className="ai-recent-head">
        <strong>{t('ai_recent')}</strong>
        {!!entries?.length && (
          <button
            type="button"
            className="text-button"
            onClick={() => void clear()}
            data-testid="ai-clear-recent"
          >
            {t(confirming ? 'ai_recent_confirm' : 'ai_recent_clear')}
          </button>
        )}
        <button
          type="button"
          className="icon-button ai-header-button"
          onClick={onClose}
          aria-label={t('close')}
        >
          <Icon name="close" size={14} />
        </button>
      </div>
      <p>{t(confirming ? 'ai_recent_warning' : 'ai_recent_info')}</p>
      {error ? (
        <p role="alert">{t(error)}</p>
      ) : !entries ? (
        <p>…</p>
      ) : !entries.length ? (
        <p>{t('ai_recent_empty')}</p>
      ) : null}
      {entries?.map((entry) => {
        const label = formatAiHistoryFilters(entry.filters);
        return (
          <button
            type="button"
            className="ai-recent-item"
            key={entry.id}
            title={label}
            data-testid="ai-reopen"
            onClick={() => onOpen(entry)}
          >
            <Icon name="history" size={14} />
            <span>{label}</span>
          </button>
        );
      })}
    </div>
  );
}
