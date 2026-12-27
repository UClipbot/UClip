import { useState } from 'react';
import { t } from '../i18n';
import type { HistoryToolsModel } from '../platform/historyTools';
import { Icon, type IconName } from './Icon';
import { Modal } from './Modal';
import './historyTools.css';

type NavPanel = 'search' | 'queue' | 'privacy' | 'backup' | 'welcome';

const NAV_TABS: readonly { id: NavPanel; label: string; icon: IconName }[] = [
  { id: 'search', label: 'ht_tab_search', icon: 'search' },
  { id: 'queue', label: 'ht_tab_queue', icon: 'list' },
  { id: 'privacy', label: 'ht_tab_privacy', icon: 'shield' },
  { id: 'backup', label: 'ht_tab_backup', icon: 'download' },
  { id: 'welcome', label: 'ht_tab_welcome', icon: 'info' },
];

const KIND_OPTIONS = [
  ['all', 'ht_kind_all'],
  ['text', 'ht_kind_text'],
  ['image', 'ht_kind_image'],
  ['files', 'ht_kind_files'],
  ['links', 'ht_kind_links'],
] as const;

const USED_OPTIONS = [
  ['all', 'ht_used_all'],
  ['used', 'ht_used_used'],
  ['pasted', 'ht_used_pasted'],
] as const;

const PANEL_TITLES: Record<string, string> = {
  search: 'ht_title_search',
  queue: 'ht_title_queue',
  item: 'ht_title_item',
  privacy: 'ht_title_privacy',
  backup: 'ht_title_backup',
  welcome: 'ht_title_welcome',
};

function parseNonNegativeInt(raw: string): number {
  const value = Number(raw);
  return Number.isFinite(value) && value > 0 ? Math.trunc(value) : 0;
}

function QueueSequence({
  tools,
  sequence,
}: {
  tools: HistoryToolsModel;
  sequence: NonNullable<HistoryToolsModel['sequence']>;
}) {
  const done = sequence.done;
  const remaining = tools.queue.length;
  const total = done + remaining;
  const finished = remaining === 0;
  const currentItem = tools.queue[0];
  const upcomingItems = tools.queue.slice(1);
  const progressPct = total > 0 ? Math.min(100, Math.round((done / total) * 100)) : 100;

  return (
    <Modal title={t('ht_queue_seq_title')} onClose={tools.close}>
      <div className="ht-root ht-seq" data-testid="history-tools-sequence">
        <div className="ht-seq-progress">
          <div className="ht-seq-progress-row">
            <span className="ht-seq-progress-primary">
              {t('ht_queue_seq_progress_0_1', { 0: done, 1: total })}
            </span>
            <span className="ht-seq-progress-remaining">
              {t('ht_queue_seq_remaining_0', { 0: remaining })}
            </span>
          </div>
          <div
            className="ht-seq-progress-track"
            role="progressbar"
            aria-valuenow={done}
            aria-valuemin={0}
            aria-valuemax={total}
            aria-label={t('ht_queue_seq_title')}
          >
            <div
              className={`ht-seq-progress-fill${finished ? ' is-done' : ''}`}
              style={{ width: `${progressPct}%` }}
            />
          </div>
        </div>

        <div className="ht-seq-body" key={currentItem?.id}>
          {tools.message && !sequence.paused && (
            <p className="ht-status ht-seq-error" role="alert" data-testid="ht-status">
              {t(tools.message)}
            </p>
          )}

          {finished ? (
            <div className="ht-seq-done" role="status" data-testid="ht-seq-done">
              <span className="ht-seq-done-icon" aria-hidden="true">
                <Icon name="check" size={15} />
              </span>
              <div className="ht-seq-done-body">
                <p className="ht-seq-done-title">{t('ht_queue_seq_done_title')}</p>
                <p className="ht-hint">{t('ht_queue_seq_done_hint_0', { 0: total })}</p>
              </div>
            </div>
          ) : (
            currentItem && (
              <>
                <div
                  className={`ht-seq-current${sequence.paused ? ' is-paused' : ''}`}
                  data-testid="ht-seq-current"
                >
                  <div className="ht-seq-current-head">
                    <div className="ht-seq-current-meta">
                      <span className="ht-queue-index ht-seq-current-index">{done + 1}</span>
                      <span className="ht-seq-current-tag">{t('ht_queue_seq_current')}</span>
                    </div>
                    <span className={`ht-seq-mode-pill${sequence.paused ? ' is-paused' : ''}`}>
                      {sequence.paused
                        ? t('ht_queue_seq_paused_badge')
                        : sequence.automatic
                          ? t('ht_queue_seq_mode_auto')
                          : t('ht_queue_seq_mode_manual')}
                    </span>
                  </div>

                  <div className="ht-seq-current-label" role="status" title={currentItem.label}>
                    {currentItem.label}
                  </div>

                  {sequence.paused ? (
                    <div className="ht-seq-paused-box">
                      <p className="ht-seq-paused-note" role="alert">
                        <Icon name="info" size={13} />
                        <span>{tools.message || t('ht_queue_seq_paused_hint')}</span>
                      </p>
                      <button
                        type="button"
                        className="primary-button ht-seq-action-btn"
                        data-testid="ht-queue-resume"
                        disabled={tools.busy}
                        onClick={() => void tools.run('queueResume')}
                      >
                        <Icon name="sync" size={14} />
                        <span>{t('ht_queue_seq_resume')}</span>
                      </button>
                    </div>
                  ) : (
                    <>
                      <div className="ht-seq-shortcut-bar">
                        <Icon name="keyboard" size={13} />
                        <span>{t('ht_queue_seq_paste_target')}</span>
                        <span className="ht-seq-keys">
                          {tools.mac ? (
                            <kbd className="ht-kbd ht-kbd--accent">⌘V</kbd>
                          ) : (
                            <>
                              <kbd className="ht-kbd ht-kbd--accent">Ctrl+V</kbd>
                              <span className="ht-seq-key-sep">{t('ht_queue_seq_or')}</span>
                              <kbd className="ht-kbd ht-kbd--accent">Shift+Insert</kbd>
                            </>
                          )}
                        </span>
                      </div>

                      {sequence.automatic ? (
                        <p className="ht-hint ht-seq-subhint">{t('ht_queue_seq_auto_hint')}</p>
                      ) : (
                        <div className="ht-seq-manual-box">
                          <p className="ht-hint ht-seq-subhint">{t('ht_queue_seq_manual_hint')}</p>
                          <button
                            type="button"
                            className="primary-button ht-seq-action-btn"
                            data-testid="ht-queue-advance"
                            disabled={tools.busy}
                            onClick={() => void tools.run('queueAdvance')}
                          >
                            <Icon name="check" size={14} />
                            <span>{t('ht_queue_seq_advance')}</span>
                          </button>
                        </div>
                      )}
                    </>
                  )}
                </div>

                {upcomingItems.length > 0 ? (
                  <div className="ht-seq-upcoming">
                    <h3 className="ht-seq-upcoming-head">
                      {t('ht_queue_seq_upcoming_0', { 0: upcomingItems.length })}
                    </h3>
                    <ol
                      className="ht-seq-list"
                      aria-label={t('ht_queue_seq_upcoming_0', { 0: upcomingItems.length })}
                    >
                      {upcomingItems.map((entry, index) => (
                        <li key={entry.id} className="ht-seq-item">
                          <span className="ht-queue-index ht-seq-item-index">
                            {done + index + 2}
                          </span>
                          <span className="ht-queue-label" title={entry.label}>
                            {entry.label}
                          </span>
                        </li>
                      ))}
                    </ol>
                  </div>
                ) : (
                  <p className="ht-hint ht-seq-last-hint">{t('ht_queue_seq_last_item')}</p>
                )}
              </>
            )
          )}
        </div>
        <div className="ht-seq-footer">
          <p className="ht-seq-undo-note">
            <Icon name="info" size={12} />
            <span>{t('ht_queue_seq_undo_hint')}</span>
          </p>
          <div className="ht-seq-footer-bar">
            <div className="ht-seq-footer-actions">
              <button
                type="button"
                className="secondary-button ht-seq-exit-btn"
                data-testid="ht-queue-exit"
                disabled={tools.busy}
                onClick={tools.close}
              >
                <Icon name="close" size={13} />
                <span>{t('ht_queue_seq_exit')}</span>
              </button>
              <button
                type="button"
                className="secondary-button ht-seq-manage-btn"
                data-testid="ht-queue-manage"
                title={t('ht_queue_seq_manage_hint')}
                disabled={tools.busy}
                onClick={tools.manageQueue}
              >
                <Icon name="list" size={13} />
                <span>{t('ht_queue_seq_manage')}</span>
              </button>
            </div>
            <button
              type="button"
              className="ht-seq-undo-fab"
              data-testid="ht-queue-undo"
              title={t('ht_queue_seq_undo_hint')}
              disabled={tools.busy || done === 0}
              onClick={() => void tools.run('queueUndo')}
            >
              <Icon name="restore" size={14} />
              <span>{t('ht_queue_seq_undo')}</span>
            </button>
          </div>
        </div>
      </div>
    </Modal>
  );
}

export function HistoryTools({ tools }: { tools: HistoryToolsModel }) {
  const [viewName, setViewName] = useState('');
  const [password, setPassword] = useState('');
  const [selectedPeer, setSelectedPeer] = useState('');

  if (tools.sequence) return <QueueSequence tools={tools} sequence={tools.sequence} />;

  const panel = tools.panel;
  if (!panel) return null;

  const targetPeer = tools.peers.includes(selectedPeer) ? selectedPeer : (tools.peers[0] ?? '');
  const item = tools.item;
  const canBindItem = Boolean(item && (item.pinned || item.collectionId || item.collection));
  const isTextItem = item?.type === 'text' || item?.type === 'link';
  const isImageItem = item?.type === 'image';
  const modalTitle = t(PANEL_TITLES[panel] ?? 'history_tools');

  return (
    <Modal title={modalTitle} onClose={tools.close}>
      <div className="ht-root" data-testid={`history-tools-${panel}`}>
        <nav className="ht-tabs" aria-label={t('history_tools')}>
          {NAV_TABS.map((tab) => (
            <button
              key={tab.id}
              type="button"
              className="ht-tab"
              data-testid={`ht-tab-${tab.id}`}
              title={
                tab.id === 'queue' && panel !== 'queue' && tools.queue.length > 0
                  ? t('ht_queue_open_hint')
                  : undefined
              }
              aria-current={panel === tab.id ? 'page' : undefined}
              disabled={tools.busy}
              onClick={() => tools.open(tab.id)}
            >
              <Icon name={tab.icon} size={13} />
              <span>{t(tab.label)}</span>
              {tab.id === 'queue' && tools.queue.length > 0 && (
                <span className="ht-tab-badge">{tools.queue.length}</span>
              )}
            </button>
          ))}
        </nav>

        {tools.message && (
          <p className="ht-status" role="status" data-testid="ht-status">
            {t(tools.message)}
          </p>
        )}

        {panel === 'search' && (
          <div className="ht-section">
            <p className="ht-hint">{t('ht_search_type_hint')}</p>

            <div className="ht-card">
              <div className="ht-section-head">
                <h3 className="ht-section-title">{t('ht_filter_kind')}</h3>
                <button
                  type="button"
                  className="text-button"
                  data-testid="ht-reset-filters"
                  disabled={tools.busy}
                  onClick={() => void tools.run('reset')}
                >
                  {t('ht_reset_filters')}
                </button>
              </div>
              <div className="ht-chip-row" role="group" aria-label={t('ht_filter_kind')}>
                {KIND_OPTIONS.map(([value, labelKey]) => (
                  <button
                    key={value}
                    type="button"
                    className="ht-chip"
                    aria-pressed={tools.filters.kind === value}
                    disabled={tools.busy}
                    onClick={() => tools.filter({ kind: value })}
                  >
                    {t(labelKey)}
                  </button>
                ))}
              </div>

              <h3 className="ht-section-title">{t('ht_filter_used')}</h3>
              <div className="ht-chip-row" role="group" aria-label={t('ht_filter_used')}>
                {USED_OPTIONS.map(([value, labelKey]) => (
                  <button
                    key={value}
                    type="button"
                    className="ht-chip"
                    aria-pressed={tools.filters.used === value}
                    disabled={tools.busy}
                    onClick={() => tools.filter({ used: value })}
                  >
                    {t(labelKey)}
                  </button>
                ))}
              </div>

              <div className="ht-toggle-list">
                <label className="ht-toggle">
                  <span>{t('ht_filter_fuzzy')}</span>
                  <input
                    type="checkbox"
                    checked={tools.filters.fuzzy}
                    disabled={tools.busy}
                    onChange={(event) => tools.filter({ fuzzy: event.target.checked })}
                  />
                </label>
                <label className="ht-toggle">
                  <span>{t('ht_filter_today')}</span>
                  <input
                    type="checkbox"
                    checked={tools.filters.today}
                    disabled={tools.busy}
                    onChange={(event) => tools.filter({ today: event.target.checked })}
                  />
                </label>
                <label className="ht-toggle">
                  <span>{t('ht_filter_follow')}</span>
                  <input
                    type="checkbox"
                    checked={tools.filters.follow}
                    disabled={tools.busy}
                    onChange={(event) => tools.filter({ follow: event.target.checked })}
                  />
                </label>
              </div>

              <div className="ht-field-grid">
                <label className="ht-field">
                  <span>{t('ht_filter_source')}</span>
                  <input
                    type="text"
                    value={tools.filters.source}
                    placeholder={t('ht_filter_source_placeholder')}
                    disabled={tools.busy}
                    onChange={(event) => tools.filter({ source: event.target.value })}
                  />
                </label>
                <label className="ht-field">
                  <span>{t('ht_filter_tag')}</span>
                  <input
                    type="text"
                    value={tools.filters.tag}
                    placeholder={t('ht_filter_tag_placeholder')}
                    disabled={tools.busy}
                    onChange={(event) => tools.filter({ tag: event.target.value })}
                  />
                </label>
              </div>
            </div>

            <form
              className="ht-card"
              onSubmit={(event) => {
                event.preventDefault();
                const name = viewName.trim();
                if (!name || tools.busy) return;
                void tools.run('saveView', name);
                setViewName('');
              }}
            >
              <label className="ht-section-title" htmlFor="ht-view-name">
                {t('ht_save_view')}
              </label>
              <div className="ht-inline-form">
                <input
                  id="ht-view-name"
                  type="text"
                  value={viewName}
                  placeholder={t('ht_view_name_placeholder')}
                  disabled={tools.busy}
                  onChange={(event) => setViewName(event.target.value)}
                />
                <button
                  type="submit"
                  className="primary-button"
                  data-testid="ht-save-view"
                  disabled={tools.busy || !viewName.trim()}
                >
                  {t('ht_save_view')}
                </button>
              </div>
            </form>

            <div className="ht-card">
              <h3 className="ht-section-title">{t('ht_saved_views')}</h3>
              {tools.views.length > 0 ? (
                <div className="ht-saved-list">
                  {tools.views.map((view) => (
                    <div key={view.id} className="ht-saved-pill">
                      <button
                        type="button"
                        className="ht-saved-apply"
                        title={view.name}
                        disabled={tools.busy}
                        onClick={() => void tools.run('apply', view.id)}
                      >
                        {view.name}
                      </button>
                      <button
                        type="button"
                        className="ht-saved-forget"
                        aria-label={t('ht_forget_item_0', { 0: view.name })}
                        disabled={tools.busy}
                        onClick={() => void tools.run('forget', view.id)}
                      >
                        <Icon name="close" size={12} />
                      </button>
                    </div>
                  ))}
                </div>
              ) : (
                <p className="ht-hint">{t('ht_empty_views')}</p>
              )}

              <h3 className="ht-section-title">{t('ht_recent_searches')}</h3>
              {tools.recent.length > 0 ? (
                <div className="ht-saved-list">
                  {tools.recent.map((entry) => (
                    <div key={entry.id} className="ht-saved-pill">
                      <button
                        type="button"
                        className="ht-saved-apply"
                        title={entry.name}
                        disabled={tools.busy}
                        onClick={() => void tools.run('apply', entry.id)}
                      >
                        {entry.name}
                      </button>
                      <button
                        type="button"
                        className="ht-saved-forget"
                        aria-label={t('ht_forget_item_0', { 0: entry.name })}
                        disabled={tools.busy}
                        onClick={() => void tools.run('forget', entry.id)}
                      >
                        <Icon name="close" size={12} />
                      </button>
                    </div>
                  ))}
                </div>
              ) : (
                <p className="ht-hint">{t('ht_empty_recent')}</p>
              )}
            </div>
          </div>
        )}

        {panel === 'queue' && (
          <div className="ht-section">
            <div className="ht-actions-row ht-queue-actions">
              <button
                type="button"
                className="primary-button ht-queue-start-btn"
                data-testid="ht-queue-start"
                title={t('ht_queue_start_hint')}
                disabled={tools.busy || tools.queue.length === 0}
                onClick={() => void tools.run('queueStart')}
              >
                <Icon name="list" size={14} />
                <span>{t('ht_queue_start')}</span>
              </button>
              <button
                type="button"
                className="secondary-button"
                data-testid="ht-queue-next"
                disabled={tools.busy || tools.queue.length === 0}
                onClick={() => void tools.run('next')}
              >
                <Icon name="arrow" size={14} />
                <span>{t('ht_queue_next')}</span>
              </button>
              <button
                type="button"
                className="secondary-button"
                data-testid="ht-queue-merge"
                disabled={tools.busy || tools.queue.length === 0}
                onClick={() => void tools.run('merge')}
              >
                <Icon name="copy" size={14} />
                <span>{t('ht_queue_merge')}</span>
              </button>
            </div>

            {tools.queue.length > 0 && (
              <p className="ht-hint ht-queue-start-hint">{t('ht_queue_start_hint')}</p>
            )}

            {tools.queue.length > 0 ? (
              <ol className="ht-queue-list">
                {tools.queue.map((entry, index) => (
                  <li key={entry.id} className="ht-queue-item">
                    <span className="ht-queue-index">{index + 1}</span>
                    <span className="ht-queue-label" title={entry.label}>
                      {entry.label}
                    </span>
                    <div className="ht-queue-controls">
                      <button
                        type="button"
                        className="ht-icon-btn"
                        aria-label={t('ht_queue_up')}
                        title={t('ht_queue_up')}
                        disabled={tools.busy || index === 0}
                        onClick={() => void tools.run('up', entry.id)}
                      >
                        <Icon name="chevron" size={14} className="ht-chevron-up" />
                      </button>
                      <button
                        type="button"
                        className="ht-icon-btn"
                        aria-label={t('ht_queue_down')}
                        title={t('ht_queue_down')}
                        disabled={tools.busy || index === tools.queue.length - 1}
                        onClick={() => void tools.run('down', entry.id)}
                      >
                        <Icon name="chevron" size={14} />
                      </button>
                      <button
                        type="button"
                        className="ht-icon-btn ht-icon-btn--danger"
                        aria-label={t('ht_queue_remove')}
                        title={t('ht_queue_remove')}
                        disabled={tools.busy}
                        onClick={() => void tools.run('remove', entry.id)}
                      >
                        <Icon name="close" size={13} />
                      </button>
                    </div>
                  </li>
                ))}
              </ol>
            ) : (
              <div className="ht-card">
                <p className="ht-hint">{t('ht_queue_empty')}</p>
              </div>
            )}
          </div>
        )}

        {panel === 'item' && (
          <div className="ht-section">
            {!item ? (
              <div className="ht-card">
                <p className="ht-hint">{t('ht_item_empty')}</p>
              </div>
            ) : (
              <>
                <div className="ht-item-summary">
                  <Icon name={item.type} size={15} />
                  <span className="ht-item-summary-text" title={item.title || item.content}>
                    {item.customTitle || item.title || item.content}
                  </span>
                </div>

                <form
                  className="ht-card"
                  onSubmit={(event) => {
                    event.preventDefault();
                    if (!tools.busy) void tools.run('metadata');
                  }}
                >
                  <h3 className="ht-section-title">{t('ht_item_metadata')}</h3>
                  <label className="ht-field">
                    <span>{t('ht_item_custom_title')}</span>
                    <input
                      type="text"
                      data-autofocus
                      value={tools.title}
                      placeholder={t('ht_item_custom_title_placeholder')}
                      disabled={tools.busy}
                      onChange={(event) => tools.setTitle(event.target.value)}
                    />
                  </label>
                  <label className="ht-field">
                    <span>{t('ht_item_tags')}</span>
                    <input
                      type="text"
                      value={tools.tags}
                      placeholder={t('ht_item_tags_placeholder')}
                      disabled={tools.busy}
                      onChange={(event) => tools.setTags(event.target.value)}
                    />
                  </label>
                  <div className="ht-actions-row ht-actions-row--end">
                    <button
                      type="submit"
                      className="primary-button"
                      data-testid="ht-save-metadata"
                      disabled={tools.busy}
                    >
                      {t('ht_item_save_metadata')}
                    </button>
                  </div>
                </form>

                {canBindItem && (
                  <form
                    className="ht-card"
                    onSubmit={(event) => {
                      event.preventDefault();
                      if (!tools.busy) void tools.run('bind');
                    }}
                  >
                    <label className="ht-section-title" htmlFor="ht-item-binding">
                      {t('ht_item_shortcut')}
                    </label>
                    <div className="ht-inline-form">
                      <input
                        id="ht-item-binding"
                        type="text"
                        value={tools.binding}
                        placeholder={t('ht_item_shortcut_placeholder')}
                        disabled={tools.busy}
                        onChange={(event) => tools.setBinding(event.target.value)}
                      />
                      <button
                        type="submit"
                        className="secondary-button"
                        data-testid="ht-save-binding"
                        disabled={tools.busy}
                      >
                        <Icon name="keyboard" size={14} />
                        <span>{t('ht_item_save_shortcut')}</span>
                      </button>
                    </div>
                    <p className="ht-hint">{t('ht_item_shortcut_hint')}</p>
                  </form>
                )}

                {(isTextItem || isImageItem) && (
                  <div className="ht-card">
                    <h3 className="ht-section-title">{t('ht_item_actions')}</h3>
                    <div className="ht-action-grid">
                      {isTextItem && (
                        <>
                          <button
                            type="button"
                            className="ht-action-btn"
                            data-testid="ht-item-plain"
                            disabled={tools.busy}
                            onClick={() => void tools.run('plain')}
                          >
                            <Icon name="text" size={14} />
                            <span>{t('ht_item_paste_plain')}</span>
                            <kbd className="ht-kbd">Shift+Enter</kbd>
                          </button>
                          <button
                            type="button"
                            className="ht-action-btn"
                            data-testid="ht-item-markdown"
                            disabled={tools.busy}
                            onClick={() => void tools.run('markdown')}
                          >
                            <Icon name="code" size={14} />
                            <span>{t('ht_item_paste_markdown')}</span>
                          </button>
                        </>
                      )}
                      <button
                        type="button"
                        className="ht-action-btn"
                        data-testid="ht-item-save-file"
                        disabled={tools.busy}
                        onClick={() => void tools.run('saveFile')}
                      >
                        <Icon name="download" size={14} />
                        <span>{t('ht_item_save_file')}</span>
                      </button>
                      <button
                        type="button"
                        className="ht-action-btn"
                        data-testid="ht-item-paste-file"
                        disabled={tools.busy}
                        onClick={() => void tools.run('pasteFile')}
                      >
                        <Icon name="file" size={14} />
                        <span>{t('ht_item_paste_file')}</span>
                      </button>
                    </div>
                  </div>
                )}

                <div className="ht-card">
                  <h3 className="ht-section-title">{t('ht_item_send_title')}</h3>
                  {tools.peers.length > 0 ? (
                    <div className="ht-inline-form">
                      <select
                        aria-label={t('ht_item_send_target')}
                        value={targetPeer}
                        disabled={tools.busy}
                        onChange={(event) => setSelectedPeer(event.target.value)}
                      >
                        {tools.peers.map((peer) => (
                          <option key={peer} value={peer}>
                            {peer}
                          </option>
                        ))}
                      </select>
                      <button
                        type="button"
                        className="secondary-button"
                        data-testid="ht-item-send"
                        disabled={tools.busy || !targetPeer}
                        onClick={() => void tools.run('send', targetPeer)}
                      >
                        <Icon name="send" size={14} />
                        <span>{t('ht_item_send')}</span>
                      </button>
                    </div>
                  ) : (
                    <p className="ht-hint">{t('ht_item_no_peers')}</p>
                  )}
                </div>
              </>
            )}
          </div>
        )}

        {panel === 'privacy' && (
          <form
            className="ht-section"
            onSubmit={(event) => {
              event.preventDefault();
              if (!tools.busy) void tools.run('settings');
            }}
          >
            <div className="ht-actions-row">
              <button
                type="button"
                className="secondary-button"
                data-testid="ht-skip-next"
                disabled={tools.busy}
                onClick={() => void tools.run('skip')}
              >
                <Icon name="stop" size={13} />
                <span>{t('ht_skip_next_capture')}</span>
              </button>
            </div>

            {tools.secret && (
              <div className="ht-card" data-testid="ht-secret-buffer">
                <div className="ht-item-summary">
                  <Icon name="shield" size={15} />
                  <span className="ht-item-summary-text">{t('ht_privacy_secret_held')}</span>
                </div>
                <div className="ht-actions-row">
                  <button
                    type="button"
                    className="secondary-button"
                    data-testid="ht-secret-copy"
                    disabled={tools.busy}
                    onClick={() => void tools.run('copySecret')}
                  >
                    <Icon name="copy" size={13} />
                    <span>{t('ht_privacy_secret_copy')}</span>
                  </button>
                  <button
                    type="button"
                    className="secondary-button"
                    data-testid="ht-secret-forget"
                    disabled={tools.busy}
                    onClick={() => void tools.run('forgetSecret')}
                  >
                    <Icon name="trash" size={13} />
                    <span>{t('ht_privacy_secret_forget')}</span>
                  </button>
                </div>
              </div>
            )}

            <details className="ht-group" open>
              <summary>
                <span>{t('ht_privacy_group_secrets')}</span>
                <Icon name="chevron" size={14} className="ht-group-chevron" />
              </summary>
              <div className="ht-group-body">
                <label className="ht-toggle">
                  <span>{t('ht_privacy_block_secrets')}</span>
                  <input
                    type="checkbox"
                    checked={tools.prefs.blockSecrets}
                    disabled={tools.busy}
                    onChange={(event) => tools.pref({ blockSecrets: event.target.checked })}
                  />
                </label>
                <label className="ht-field">
                  <span>{t('ht_privacy_secret_ttl')}</span>
                  <input
                    type="number"
                    min={0}
                    step={1}
                    value={tools.prefs.secretTtl}
                    disabled={tools.busy}
                    onChange={(event) =>
                      tools.pref({ secretTtl: parseNonNegativeInt(event.target.value) })
                    }
                  />
                </label>
                <p className="ht-hint">{t('ht_privacy_secret_ttl_hint')}</p>
                <label className="ht-field">
                  <span>{t('ht_privacy_ignored')}</span>
                  <textarea
                    rows={3}
                    value={tools.prefs.ignored}
                    disabled={tools.busy}
                    onChange={(event) => tools.pref({ ignored: event.target.value })}
                  />
                </label>
                <label className="ht-field">
                  <span>{t('ht_privacy_allowed')}</span>
                  <textarea
                    rows={3}
                    value={tools.prefs.allowed}
                    disabled={tools.busy}
                    onChange={(event) => tools.pref({ allowed: event.target.value })}
                  />
                </label>
                <p className="ht-hint">{t('ht_privacy_allowed_hint')}</p>
              </div>
            </details>

            <details className="ht-group">
              <summary>
                <span>{t('ht_privacy_group_retention')}</span>
                <Icon name="chevron" size={14} className="ht-group-chevron" />
              </summary>
              <div className="ht-group-body">
                <div className="ht-field-grid">
                  <label className="ht-field">
                    <span>{t('ht_privacy_keep_days')}</span>
                    <input
                      type="number"
                      min={0}
                      step={1}
                      value={tools.prefs.keepDays}
                      disabled={tools.busy}
                      onChange={(event) =>
                        tools.pref({ keepDays: parseNonNegativeInt(event.target.value) })
                      }
                    />
                  </label>
                  <label className="ht-field">
                    <span>{t('ht_privacy_keep_count')}</span>
                    <input
                      type="number"
                      min={0}
                      step={1}
                      value={tools.prefs.keepCount}
                      disabled={tools.busy}
                      onChange={(event) =>
                        tools.pref({ keepCount: parseNonNegativeInt(event.target.value) })
                      }
                    />
                  </label>
                </div>
                <p className="ht-hint">{t('ht_privacy_protected_hint')}</p>
              </div>
            </details>

            <details className="ht-group">
              <summary>
                <span>{t('ht_privacy_group_window')}</span>
                <Icon name="chevron" size={14} className="ht-group-chevron" />
              </summary>
              <div className="ht-group-body">
                <div className="ht-toggle-list">
                  <label className="ht-toggle">
                    <span>{t('ht_privacy_lightweight')}</span>
                    <input
                      type="checkbox"
                      checked={tools.prefs.lightweight}
                      disabled={tools.busy}
                      onChange={(event) => tools.pref({ lightweight: event.target.checked })}
                    />
                  </label>
                  <label className="ht-toggle">
                    <span>{t('ht_privacy_no_focus')}</span>
                    <input
                      type="checkbox"
                      checked={tools.prefs.noFocus}
                      disabled={tools.busy}
                      onChange={(event) => tools.pref({ noFocus: event.target.checked })}
                    />
                  </label>
                  <label className="ht-toggle">
                    <span>{t('ht_privacy_win_v')}</span>
                    <input
                      type="checkbox"
                      checked={tools.prefs.winV}
                      disabled={!tools.windows || tools.busy}
                      onChange={(event) => tools.pref({ winV: event.target.checked })}
                    />
                  </label>
                </div>
                {!tools.windows && <p className="ht-hint">{t('ht_privacy_win_v_hint')}</p>}
              </div>
            </details>

            <details className="ht-group">
              <summary>
                <span>{t('ht_privacy_group_live')}</span>
                <Icon name="chevron" size={14} className="ht-group-chevron" />
              </summary>
              <div className="ht-group-body">
                <div className="ht-toggle-list">
                  <label className="ht-toggle">
                    <span>{t('ht_privacy_send_live')}</span>
                    <input
                      type="checkbox"
                      checked={tools.prefs.sendLive}
                      disabled={tools.busy}
                      onChange={(event) => tools.pref({ sendLive: event.target.checked })}
                    />
                  </label>
                  <label className="ht-toggle">
                    <span>{t('ht_privacy_receive_live')}</span>
                    <input
                      type="checkbox"
                      checked={tools.prefs.receiveLive}
                      disabled={tools.busy}
                      onChange={(event) => tools.pref({ receiveLive: event.target.checked })}
                    />
                  </label>
                </div>
                <p className="ht-hint">{t('ht_privacy_live_hint')}</p>
              </div>
            </details>

            <div className="ht-actions-row ht-actions-row--end">
              <button
                type="submit"
                className="primary-button"
                data-testid="ht-save-settings"
                disabled={tools.busy}
              >
                {t('ht_save_settings')}
              </button>
            </div>
          </form>
        )}

        {panel === 'backup' && (
          <div className="ht-section">
            <div className="ht-card">
              <label className="ht-field">
                <span>{t('ht_backup_password')}</span>
                <input
                  type="password"
                  data-autofocus
                  autoComplete="off"
                  value={password}
                  placeholder={t('ht_backup_password_placeholder')}
                  disabled={tools.busy}
                  onChange={(event) => setPassword(event.target.value)}
                />
              </label>
              <div className="ht-actions-row">
                <button
                  type="button"
                  className="primary-button"
                  data-testid="ht-backup-export"
                  disabled={tools.busy}
                  onClick={() => void tools.run('backup', password)}
                >
                  <Icon name="upload" size={14} />
                  <span>{t('ht_backup_export')}</span>
                </button>
                <button
                  type="button"
                  className="secondary-button"
                  data-testid="ht-backup-inspect"
                  disabled={tools.busy}
                  onClick={() => void tools.run('inspect', password)}
                >
                  <Icon name="search" size={14} />
                  <span>{t('ht_backup_inspect')}</span>
                </button>
              </div>
            </div>

            {tools.inspection && (
              <div className="ht-card">
                <h3 className="ht-section-title">{t('ht_backup_inspection_title')}</h3>
                <pre className="ht-inspection">{tools.inspection}</pre>
                <div className="ht-actions-row ht-actions-row--end">
                  <button
                    type="button"
                    className="primary-button"
                    data-testid="ht-backup-restore"
                    disabled={tools.busy}
                    onClick={() => void tools.run('restore', password)}
                  >
                    <Icon name="restore" size={14} />
                    <span>{t('ht_backup_restore')}</span>
                  </button>
                </div>
              </div>
            )}
          </div>
        )}

        {panel === 'welcome' && (
          <div className="ht-section">
            <p className="ht-hint">{t('ht_welcome_lead')}</p>
            <div className="ht-welcome-list">
              <div className="ht-welcome-card">
                <Icon name="shield" size={16} />
                <div>
                  <h3>{t('ht_welcome_permissions_title')}</h3>
                  <p>{t('ht_welcome_permissions_body')}</p>
                </div>
              </div>
              <div className="ht-welcome-card">
                <Icon name="settings" size={16} />
                <div>
                  <h3>{t('ht_welcome_setup_title')}</h3>
                  <p>{t('ht_welcome_setup_body')}</p>
                </div>
              </div>
            </div>
            <div className="ht-actions-row">
              <button
                type="button"
                className="secondary-button"
                data-testid="ht-welcome-settings"
                disabled={tools.busy}
                onClick={() => void tools.run('openSettings')}
              >
                <Icon name="settings" size={14} />
                <span>{t('ht_welcome_open_settings')}</span>
              </button>
              <button
                type="button"
                className="secondary-button"
                data-testid="ht-welcome-privacy"
                disabled={tools.busy}
                onClick={() => tools.open('privacy')}
              >
                <Icon name="shield" size={14} />
                <span>{t('ht_welcome_privacy')}</span>
              </button>
              <button
                type="button"
                className="secondary-button"
                data-testid="ht-welcome-backup"
                disabled={tools.busy}
                onClick={() => tools.open('backup')}
              >
                <Icon name="download" size={14} />
                <span>{t('ht_welcome_backup')}</span>
              </button>
            </div>
            <p className="ht-hint">{t('ht_welcome_settings_hint')}</p>
            <div className="ht-actions-row ht-actions-row--end">
              <button
                type="button"
                className="primary-button"
                data-testid="ht-welcome-close"
                data-autofocus
                onClick={tools.close}
              >
                {t('ht_welcome_done')}
              </button>
            </div>
          </div>
        )}
      </div>
    </Modal>
  );
}
