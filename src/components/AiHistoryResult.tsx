import { useRef, useState } from 'react';
import { aiClient, type HistoryResult } from '../platform/ai';
import type { HistoryItem } from '../generated/contracts';
import { formatTimestamp, t } from '../i18n';
import { useClipDetail } from '../platform/useClipDetail';
import { Icon } from './Icon';
import './aiHistory.css';

function filterSummary(f: HistoryResult['filters']) {
  const contains =
    f.field === 'content'
      ? 'ai_content_contains'
      : f.field === 'note'
        ? 'ai_note_contains'
        : 'ai_contains';
  return [
    !f.collection && t('all_history'),
    f.kind && t(f.kind === 'files' ? 'file' : f.kind),
    f.query && t(contains, { 0: f.query }),
    f.source && t('ai_source', { 0: f.source }),
    f.collection && t('ai_collection', { 0: f.collection }),
    f.from && t('ai_from', { 0: f.from }),
    f.before && t('ai_before', { 0: f.before }),
    f.pinned !== null && t(f.pinned ? 'pinned' : 'ai_unpinned'),
  ]
    .filter(Boolean)
    .join(' · ');
}

function ItemDetail({ item }: { item: HistoryItem }) {
  const { detail, detailError } = useClipDetail(true, item.id, { expectedRevision: item.revision });
  if (detailError) return <div role="alert">{t(detailError)}</div>;
  if (!detail) return <div role="status">…</div>;
  return (
    <div className="ai-match-detail">
      {item.note && (
        <div>
          {t('note')} · {item.note}
        </div>
      )}
      {detail.imageDataUrl ? <img alt={t('image')} src={detail.imageDataUrl} /> : detail.text}
    </div>
  );
}

export function AiHistoryResult({
  result,
  dismiss,
}: {
  result: HistoryResult;
  dismiss: () => void;
}) {
  const { total, items, token, trash, filters } = result;
  const [expanded, setExpanded] = useState<string>();
  const [message, setMessage] = useState('');
  const [busy, setBusy] = useState(false);
  const sent = useRef(false);
  async function confirm() {
    if (!token || sent.current) return;
    sent.current = true;
    setBusy(true);
    try {
      const count = await aiClient.confirmTrash(token);
      setMessage(t('ai_trashed', { 0: count }));
    } catch (error) {
      setMessage(
        t(
          error === 'changed'
            ? 'ai_preview_changed'
            : error === 'limit'
              ? 'ai_trash_full'
              : 'ai_trash_failed',
        ),
      );
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className="ai-matches" aria-label={t('ai_local_results')}>
      <div className="ai-matches-title">
        <Icon name={trash ? 'trash' : 'search'} size={15} />
        <strong role="status">
          {message || t(token ? 'ai_trash_preview' : 'ai_local_results_count', { 0: total })}
        </strong>
        <button
          type="button"
          className="icon-button"
          disabled={busy}
          onClick={dismiss}
          aria-label={t('ai_result_dismiss')}
        >
          <Icon name="close" size={14} />
        </button>
      </div>
      {!message && (
        <>
          <div className="ai-match-filters">{filterSummary(filters)}</div>
          {total > items.length && (
            <p role="status">
              {t(trash ? 'ai_narrow_trash' : 'ai_first_matches', { 0: items.length })}
            </p>
          )}
          {items.length > 0 && (
            <div className="ai-match-list">
              {items.map((item) => {
                const kind = item.kind === 'files' ? 'file' : item.kind;
                const open = expanded === item.id;
                const showNote = !!item.note && !!filters.query && filters.field !== 'content';
                return (
                  <div key={item.id}>
                    <button
                      className="ai-match"
                      type="button"
                      aria-expanded={open}
                      onClick={() => setExpanded(open ? undefined : item.id)}
                    >
                      <Icon name={kind} size={15} />
                      <span>
                        <span>
                          {(!showNote && item.matchPreview) ||
                            (kind === 'image'
                              ? t('image_0_1', { 0: item.width ?? 0, 1: item.height ?? 0 })
                              : item.preview)}
                        </span>
                        {showNote && (
                          <small>
                            {t('note')} · {item.note}
                          </small>
                        )}
                        <small>
                          {item.manual
                            ? t('manually_created')
                            : (item.sourceApp ?? t('unknown_source'))}{' '}
                          · {formatTimestamp(Number(item.capturedAt))}
                        </small>
                      </span>
                      <Icon name="chevron" size={13} />
                    </button>
                    {open && <ItemDetail item={item} />}
                  </div>
                );
              })}
            </div>
          )}
          {trash && token && (
            <div className="ai-match-actions">
              <button type="button" className="text-button" onClick={dismiss} disabled={busy}>
                {t('cancel')}
              </button>
              <button
                type="button"
                className="ai-confirm-trash"
                onClick={() => void confirm()}
                disabled={busy}
              >
                {t('ai_confirm_trash', { 0: total })}
              </button>
            </div>
          )}
        </>
      )}
    </section>
  );
}
