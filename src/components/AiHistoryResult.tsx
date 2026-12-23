import { useRef, useState } from 'react';
import { aiClient, type HistoryResult } from '../platform/ai';
import type { HistoryItem } from '../generated/contracts';
import { formatTimestamp, t } from '../i18n';
import { useClipDetail } from '../platform/useClipDetail';
import { Icon } from './Icon';
import './aiHistory.css';

export function formatAiHistoryFilters(f: HistoryResult['filters']) {
  const queryKey = {
    content: f.regex ? 'ai_content_matches_regex' : 'ai_content_contains',
    note: f.regex ? 'ai_note_matches_regex' : 'ai_note_contains',
    any: f.regex ? 'ai_matches_regex' : 'ai_contains',
  } as const;
  return [
    f.scope
      ? t(f.scope === 'previous_all' ? 'ai_scope_previous_all' : 'ai_scope_previous')
      : !f.collection && t('all_history'),
    f.kind && t(f.kind === 'files' ? 'file' : f.kind),
    f.visual && t('ai_image_visual', { 0: f.visual }),
    f.has_text && !f.image_text && t('ai_image_any_text'),
    f.image_text && t('ai_image_writing', { 0: f.image_text }),
    f.format === 'base64' && t('ai_format_base64'),
    f.format === 'json' && t('ai_format_json'),
    f.semantic && t('ai_semantic_filter', { 0: f.semantic }),
    f.query && t(queryKey[f.field ?? 'any'], { 0: f.query }),
    f.source && t('ai_source', { 0: f.source }),
    f.collection && t('ai_collection', { 0: f.collection }),
    f.from && t('ai_from', { 0: f.from }),
    f.before && t('ai_before', { 0: f.before }),
    f.pinned !== null && t(f.pinned ? 'pinned' : 'ai_unpinned'),
  ]
    .filter(Boolean)
    .join(' · ');
}

export function AiHistoryHeader({
  result,
  total,
  busy,
  message,
  dismiss,
}: {
  result: HistoryResult;
  total: number;
  busy?: boolean;
  message?: string;
  dismiss: () => void;
}) {
  const { trash, token, filters } = result;
  return (
    <>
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
          title={t('ai_result_dismiss')}
        >
          <Icon name="close" size={14} />
        </button>
      </div>
      {!message && <div className="ai-match-filters">{formatAiHistoryFilters(filters)}</div>}
    </>
  );
}

function ItemDetail({ item }: { item: HistoryItem }) {
  const { detail, detailError } = useClipDetail(true, item.id, { expectedRevision: item.revision });
  if (detailError)
    return (
      <div className="ai-match-error" role="alert">
        {t(detailError)}
      </div>
    );
  if (!detail)
    return (
      <div className="ai-match-loading" role="status">
        …
      </div>
    );
  return (
    <div className="ai-match-detail">
      {item.note && (
        <div className="ai-match-detail-note">
          {t('note')} · {item.note}
        </div>
      )}
      {detail.imageDataUrl ? <img alt={t('image')} src={detail.imageDataUrl} /> : detail.text}
    </div>
  );
}

export function AiHistoryResult({
  result,
  hidden = false,
  dismiss,
  expanded,
  onExpand,
  onTrashConfirmed,
  onTrashFailed,
}: {
  result: HistoryResult;
  hidden?: boolean;
  dismiss: () => void;
  expanded?: string;
  onExpand: (id?: string) => void;
  onTrashConfirmed: (count: number) => void;
  onTrashFailed: (message: string) => void;
}) {
  const { total, items, token, trash, filters } = result;
  const [message, setMessage] = useState('');
  const [busy, setBusy] = useState(false);
  const sent = useRef(false);

  async function confirm() {
    if (!token || sent.current) return;
    sent.current = true;
    setBusy(true);
    try {
      const count = await aiClient.confirmTrash(token);
      onTrashConfirmed(count);
    } catch (error) {
      const failure = t(
        error === 'changed'
          ? 'ai_preview_changed'
          : error === 'limit'
            ? 'ai_trash_full'
            : 'ai_trash_failed',
      );
      setMessage(failure);
      onTrashFailed(failure);
    } finally {
      setBusy(false);
    }
  }

  return (
    <section
      className="ai-matches"
      hidden={hidden}
      aria-hidden={hidden || undefined}
      aria-label={t('ai_local_results')}
      data-testid="ai-history-panel"
    >
      <AiHistoryHeader
        result={result}
        total={total}
        busy={busy}
        message={message}
        dismiss={dismiss}
      />
      {!message && (
        <>
          {total > items.length && (
            <p className="ai-match-notice" role="status">
              {t(trash ? 'ai_narrow_trash' : 'ai_first_matches', { 0: items.length })}
            </p>
          )}
          {items.length > 0 ? (
            <div className="ai-match-list">
              {items.map((item) => {
                const kind = item.kind === 'files' ? 'file' : item.kind;
                const open = expanded === item.id;
                const showNote = !!item.note && !!filters.query && filters.field !== 'content';
                return (
                  <div className="ai-match-item" key={item.id}>
                    <button
                      className="ai-match"
                      type="button"
                      aria-expanded={open}
                      onClick={() => onExpand(open ? undefined : item.id)}
                    >
                      <span className={`row-type-badge row-type-badge--${kind}`}>
                        <Icon name={kind} size={13} />
                      </span>
                      <span className="ai-match-content">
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
                      <Icon name="chevron" size={13} className="ai-match-chevron" />
                    </button>
                    {open && <ItemDetail item={item} />}
                  </div>
                );
              })}
            </div>
          ) : (
            <div className="ai-match-empty">
              <Icon name={trash ? 'trash' : 'search'} size={22} />
              <span>{t('no_matching_records')}</span>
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
