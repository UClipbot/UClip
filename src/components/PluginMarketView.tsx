import { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { getLocale, subscribeLocale, t } from '../i18n';
import type { Manifest, PluginChangeOperation, PluginInfo } from '../platform/plugins';
import {
  localizedPluginLabel,
  pluginActionDescriptionKey,
  pluginActionLabel,
  pluginPermissionKey,
  sanitizePluginLabel,
  shortDigest,
} from '../platform/plugins';
import { isOfficialTranslationCatalogPlugin } from '../platform/transforms';
import { Icon } from './Icon';
import { PluginIcon } from './PluginIcon';
import './pluginMarket.css';

type FilterTab = 'all' | 'installed' | 'updates';

const INITIAL_ACTION_LIMIT = 6;

export type PluginMarketViewProps = {
  plugins: PluginInfo[];
  busy: boolean;
  refreshing: boolean;
  marketError: string;
  marketTag: string;
  downloading: string | null;
  cardFeedback: Record<string, { kind: 'ok' | 'error'; message: string }>;
  onRefresh: () => void;
  onImport: () => void;
  onChange: (
    plugin: PluginInfo,
    operation: PluginChangeOperation | 'download',
    feedbackKey: string,
  ) => Promise<void>;
  renderConfiguration: (plugin: PluginInfo) => React.ReactNode;
  children: React.ReactNode;
  onStopRecording: () => void;
};

function hasPluginUpdate(plugin: PluginInfo): boolean {
  return Boolean(plugin.update || (plugin.installed && plugin.offer));
}

function isOnlineOnlyPlugin(plugin: PluginInfo): boolean {
  return Boolean(plugin.offer && !plugin.installed && !plugin.bundled);
}

function priorityBucket(plugin: PluginInfo): number {
  if (hasPluginUpdate(plugin)) return 0;
  if (plugin.installed) return 1;
  return 2;
}

function matchesQuery(plugin: PluginInfo, rawQuery: string): boolean {
  const query = rawQuery.trim().toLowerCase();
  if (!query) return true;
  const manifests = [plugin.manifest, plugin.offer?.manifest].filter((entry): entry is Manifest =>
    Boolean(entry),
  );
  for (const manifest of manifests) {
    const fields = [
      manifest.id,
      manifest.author,
      manifest.name.zh,
      manifest.name.en,
      manifest.description.zh,
      manifest.description.en,
      ...manifest.actions.flatMap((action) => [action.id, action.name.zh, action.name.en]),
    ];
    if (fields.some((value) => value.toLowerCase().includes(query))) {
      return true;
    }
  }
  return false;
}

export default function PluginMarketView({
  plugins,
  busy,
  refreshing,
  marketError,
  marketTag,
  downloading,
  cardFeedback,
  onRefresh,
  onImport,
  onChange,
  renderConfiguration,
  children,
  onStopRecording,
}: PluginMarketViewProps) {
  const locale = useSyncExternalStore(subscribeLocale, getLocale, getLocale);
  const [search, setSearch] = useState('');
  const [filter, setFilter] = useState<FilterTab>('all');
  const [expandedIds, setExpandedIds] = useState<ReadonlySet<string>>(() => new Set());

  const searchRef = useRef<HTMLInputElement>(null);
  const previous = useRef<Map<string, boolean> | null>(null);
  // Keep rows in place while installing or configuring a plugin in this view.
  const [priorities, setPriorities] = useState<Map<string, number>>();
  useEffect(() => {
    if (!previous.current && !plugins.length) return;
    const current = new Map(plugins.map((p) => [p.manifest.id, p.installed]));
    if (!previous.current) {
      setPriorities(new Map(plugins.map((p) => [p.manifest.id, priorityBucket(p)])));
    } else {
      const installed = plugins.filter((p) => p.installed && !previous.current?.get(p.manifest.id));
      if (installed.length) {
        setExpandedIds((old) => new Set([...old, ...installed.map((p) => p.manifest.id)]));
      }
    }
    previous.current = current;
  }, [plugins]);

  const counts = {
    all: plugins.length,
    installed: plugins.filter((p) => p.installed).length,
    updates: plugins.filter(hasPluginUpdate).length,
  };
  const priority = (p: PluginInfo) => priorities?.get(p.manifest.id) ?? priorityBucket(p);
  const visiblePlugins = plugins
    .filter(
      (p) =>
        (filter === 'all' || (filter === 'installed' ? p.installed : hasPluginUpdate(p))) &&
        matchesQuery(p, search),
    )
    .sort((a, b) => priority(a) - priority(b));
  const anyVisibleExpanded = visiblePlugins.some((p) => expandedIds.has(p.manifest.id));

  function expand(id: string, open: boolean) {
    if (!open) onStopRecording();
    setExpandedIds((current) => {
      const next = new Set(current);
      if (open) next.add(id);
      else next.delete(id);
      return next;
    });
  }
  function handleToggleAll() {
    onStopRecording();
    setExpandedIds((current) => {
      const next = new Set(current);
      for (const { manifest } of visiblePlugins) {
        if (anyVisibleExpanded) next.delete(manifest.id);
        else next.add(manifest.id);
      }
      return next;
    });
  }
  function handleSearchChange(value: string) {
    onStopRecording();
    setSearch(value);
  }

  function handleFilterChange(nextFilter: FilterTab) {
    if (nextFilter === filter) return;
    onStopRecording();
    setFilter(nextFilter);
  }

  function handleClearFilters() {
    onStopRecording();
    setSearch('');
    setFilter('all');
  }

  function handleRootKeyDown(event: React.KeyboardEvent<HTMLDivElement>) {
    if (
      !event.defaultPrevented &&
      (event.ctrlKey || event.metaKey) &&
      !event.altKey &&
      event.key.toLowerCase() === 'f'
    ) {
      event.preventDefault();
      searchRef.current?.focus();
      searchRef.current?.select();
    }
  }

  const offline = marketError === 'plugin_error_marketDisabled';
  const statusTone = marketError ? (offline ? '' : 'is-offline') : marketTag ? 'is-verified' : '';
  const statusText = refreshing
    ? t('plugin_market_checking')
    : marketError
      ? t(offline ? 'market_offline' : marketError)
      : marketTag
        ? t('plugin_market_verified', { 0: marketTag })
        : t('plugin_offline_notice');

  const controlsDisabled = busy || downloading !== null;

  return (
    <div className="pm-root" onKeyDown={handleRootKeyDown}>
      <div className="pm-toolbar">
        <div className="pm-toolbar-left">
          <div className="pm-search-wrap">
            <span className="pm-search-icon" aria-hidden="true">
              <Icon name="search" size={14} />
            </span>
            <input
              ref={searchRef}
              type="search"
              className="pm-search-input"
              data-testid="plugin-market-search"
              value={search}
              onChange={(event) => handleSearchChange(event.target.value)}
              placeholder={t('market_search_placeholder')}
              aria-label={t('market_search_placeholder')}
            />
            {search ? (
              <button
                type="button"
                className="pm-search-clear"
                onClick={() => handleSearchChange('')}
                aria-label={t('clear_search')}
                title={t('clear_search')}
              >
                <Icon name="close" size={12} />
              </button>
            ) : null}
          </div>

          <div className="pm-segments" role="group" aria-label={t('plugin_market')}>
            {(['all', 'installed', 'updates'] as const).map((tab) => (
              <button
                key={tab}
                type="button"
                aria-pressed={filter === tab}
                data-testid={`plugin-market-filter-${tab}`}
                className={`pm-segment${filter === tab ? ' is-active' : ''}`}
                onClick={() => handleFilterChange(tab)}
              >
                {tab === 'updates' && counts.updates > 0 && (
                  <span className="pm-segment-dot" aria-hidden="true" />
                )}
                <span>{t('market_filter_' + tab)}</span>
                <span className="pm-segment-count">{counts[tab]}</span>
              </button>
            ))}
          </div>
        </div>
        <div className="pm-toolbar-right">
          <button
            type="button"
            className="pm-btn"
            data-testid="plugin-market-refresh"
            disabled={busy || refreshing || offline}
            onClick={() => {
              onStopRecording();
              onRefresh();
            }}
            title={
              offline
                ? t(marketError)
                : refreshing
                  ? t('plugin_market_checking')
                  : t('plugin_market_refresh')
            }
          >
            <Icon name="sync" size={14} className={refreshing ? 'pm-spin' : ''} />
            <span>{refreshing ? t('plugin_market_checking') : t('plugin_market_refresh')}</span>
          </button>

          <button
            type="button"
            className="pm-btn"
            data-testid="plugin-import-btn"
            disabled={busy}
            onClick={() => {
              onStopRecording();
              onImport();
            }}
            title={t('plugin_import_local')}
          >
            <Icon name="upload" size={14} />
            <span>{t('plugin_import_local')}</span>
          </button>

          <button
            type="button"
            className="pm-btn pm-btn-ghost"
            data-testid="plugin-market-collapse"
            disabled={visiblePlugins.length === 0}
            onClick={handleToggleAll}
            title={anyVisibleExpanded ? t('market_collapse_all') : t('market_expand_all')}
            aria-label={anyVisibleExpanded ? t('market_collapse_all') : t('market_expand_all')}
          >
            <Icon name={anyVisibleExpanded ? 'minimize' : 'chevron'} size={14} />
            <span className="pm-btn-label-collapse">
              {anyVisibleExpanded ? t('market_collapse_all') : t('market_expand_all')}
            </span>
          </button>
        </div>
      </div>

      <div className="pm-slot-children">{children}</div>

      <div className={`pm-status ${statusTone}`.trim()} data-testid="plugin-market-status">
        <span className="pm-status-icon" aria-hidden="true">
          <Icon name={marketTag && !marketError ? 'shield' : 'info'} size={14} />
        </span>
        <span>{statusText}</span>
      </div>

      {plugins.length === 0 ? (
        !busy && !refreshing ? (
          <div className="pm-empty">
            <div className="pm-empty-icon" aria-hidden="true">
              <Icon name="puzzle" size={18} />
            </div>
            <p className="pm-empty-text">{t('plugin_empty')}</p>
            <button
              type="button"
              className="pm-btn pm-btn-soft"
              disabled={busy}
              onClick={() => {
                onStopRecording();
                onImport();
              }}
            >
              <Icon name="upload" size={14} />
              <span>{t('plugin_import_local')}</span>
            </button>
          </div>
        ) : null
      ) : visiblePlugins.length === 0 ? (
        <div className="pm-empty">
          <div className="pm-empty-icon" aria-hidden="true">
            <Icon name="search" size={18} />
          </div>
          <p className="pm-empty-text">
            {filter === 'updates' && !search.trim()
              ? t('market_no_updates')
              : t('market_no_matches')}
          </p>
          <button type="button" className="pm-btn-link" onClick={handleClearFilters}>
            {t('clear_filters')}
          </button>
        </div>
      ) : (
        <div className="pm-list" role="list">
          {visiblePlugins.map((plugin) => {
            const id = plugin.manifest.id;
            return (
              <PluginCard
                key={id}
                plugin={plugin}
                locale={locale}
                expanded={expandedIds.has(id)}
                onExpand={(open) => expand(id, open)}
                feedback={cardFeedback[id]}
                busy={controlsDisabled}
                downloading={downloading === id}
                onChange={onChange}
                renderConfiguration={renderConfiguration}
                onStopRecording={onStopRecording}
              />
            );
          })}
        </div>
      )}
    </div>
  );
}

type CardProps = Pick<
  PluginMarketViewProps,
  'onChange' | 'busy' | 'renderConfiguration' | 'onStopRecording'
> & {
  plugin: PluginInfo;
  locale: ReturnType<typeof getLocale>;
  expanded: boolean;
  onExpand: (open: boolean) => void;
  downloading: boolean;
  feedback?: PluginMarketViewProps['cardFeedback'][string];
};
function PluginCard({
  plugin,
  locale,
  expanded,
  onExpand,
  feedback,
  busy,
  downloading,
  onChange,
  renderConfiguration,
  onStopRecording,
}: CardProps) {
  const { manifest, installed, enabled, offer } = plugin;
  const { id } = manifest;
  const translate = isOfficialTranslationCatalogPlugin(plugin);
  const primaryName = localizedPluginLabel(manifest.name, locale) || sanitizePluginLabel(id);
  const description = localizedPluginLabel(manifest.description, locale);
  const version = sanitizePluginLabel(manifest.version);
  const statusLabel = t(
    !installed
      ? 'plugin_status_not_installed'
      : enabled
        ? 'plugin_status_enabled'
        : 'plugin_status_disabled',
  );
  const isOnlineOnly = isOnlineOnlyPlugin(plugin);
  const iconBadge = hasPluginUpdate(plugin)
    ? 'update'
    : isOnlineOnly
      ? 'online'
      : !plugin.bundled && installed
        ? 'local'
        : null;
  const trigger = useRef<HTMLButtonElement>(null);
  const config = useRef<HTMLDivElement>(null);
  const [confirm, setConfirm] = useState(false);
  const focusConfig = useRef(false);
  const wasInstalled = useRef(installed);
  function configure() {
    const el = config.current;
    el?.scrollIntoView({ block: 'nearest' });
    el?.querySelector<HTMLElement>('button:not(:disabled), input:not(:disabled)')?.focus({
      preventScroll: true,
    });
  }
  useEffect(() => {
    if (expanded && focusConfig.current) {
      focusConfig.current = false;
      configure();
    } else if (expanded && installed && !wasInstalled.current) {
      trigger.current?.closest('article')?.scrollIntoView({ block: 'nearest' });
    }
    if (!expanded || !installed) setConfirm(false);
    if (!installed || expanded) wasInstalled.current = installed;
  }, [expanded, installed]);

  function onKeyDown(event: React.KeyboardEvent<HTMLButtonElement>) {
    const key = event.key;
    if (key === 'ArrowLeft' || key === 'ArrowRight') {
      event.preventDefault();
      onExpand(key === 'ArrowRight');
    } else if (key === 'ArrowUp' || key === 'ArrowDown') {
      event.preventDefault();
      const row = event.currentTarget.closest('article');
      const next = key === 'ArrowDown' ? row?.nextElementSibling : row?.previousElementSibling;
      next?.querySelector<HTMLButtonElement>('.pm-row-trigger')?.focus();
    }
  }
  return (
    <article
      role="listitem"
      data-testid={`plugin-card-${id}`}
      className={`pm-card${expanded ? ' is-expanded' : ''}`}
      onKeyDown={(event) => {
        if (event.key !== 'Escape' || event.defaultPrevented || !expanded) return;
        event.stopPropagation();
        if (confirm) setConfirm(false);
        else onExpand(false);
        trigger.current?.focus();
      }}
    >
      <div className="pm-row">
        <button
          type="button"
          className="pm-row-trigger"
          data-testid={`plugin-expand-${id}`}
          aria-expanded={expanded}
          aria-label={`${primaryName} — ${t('market_expand_details')}`}
          ref={trigger}
          onClick={() => onExpand(!expanded)}
          onKeyDown={onKeyDown}
        >
          <span className="pm-chevron" aria-hidden="true">
            <Icon name="chevron" size={14} />
          </span>

          <PluginIcon pluginId={id} badge={iconBadge} />

          <span className="pm-row-body">
            <span className="pm-row-title-line">
              <span className="pm-name">{primaryName}</span>

              {translate && (
                <span className="pm-badge pm-badge-accent" title={t('plugin_permission_translate')}>
                  AI
                </span>
              )}
              <span className="pm-version">{t('plugin_version_0', { 0: version })}</span>
            </span>
            {description && <span className="pm-summary">{description}</span>}
          </span>
        </button>
        <div className="pm-row-actions">
          {offer && (
            <button
              type="button"
              className="pm-btn pm-btn-soft pm-btn-sm"
              onClick={() => onExpand(!expanded)}
              aria-expanded={expanded}
              title={t('plugin_market_source')}
            >
              {installed
                ? t('plugin_update_available_0', { 0: sanitizePluginLabel(offer.manifest.version) })
                : t('plugin_market_source')}
            </button>
          )}
          {plugin.installed ? (
            <>
              {plugin.update ? (
                <button
                  type="button"
                  className="pm-btn pm-btn-primary pm-btn-sm"
                  data-testid={`plugin-update-${id}`}
                  disabled={busy}
                  onClick={() => void onChange(plugin, 'update', 'plugin_updated_feedback')}
                  title={t('plugin_update_available_0', {
                    0: sanitizePluginLabel(plugin.update.version),
                  })}
                >
                  {t('plugin_update')}
                </button>
              ) : null}

              <button
                type="button"
                className="pm-btn pm-btn-ghost pm-btn-icon"
                data-testid={`plugin-configure-${id}`}
                onClick={() => {
                  if (expanded) configure();
                  else {
                    focusConfig.current = true;
                    onExpand(true);
                  }
                }}
                aria-label={`${t('market_configure')} ${primaryName}`}
                title={t('market_configure')}
              >
                <Icon name="settings" size={15} />
              </button>

              <button
                type="button"
                role="switch"
                aria-checked={plugin.enabled}
                aria-label={`${primaryName} · ${statusLabel}`}
                title={statusLabel}
                className="pm-switch"
                data-testid={`plugin-toggle-${id}`}
                disabled={busy}
                onClick={() =>
                  void onChange(
                    plugin,
                    plugin.enabled ? 'disable' : 'enable',
                    plugin.enabled ? 'plugin_disabled_feedback' : 'plugin_enabled_feedback',
                  )
                }
              >
                <span className="pm-switch-thumb" aria-hidden="true" />
              </button>
            </>
          ) : !isOnlineOnly ? (
            <button
              type="button"
              className="pm-btn pm-btn-soft pm-btn-sm"
              data-testid={`plugin-install-${id}`}
              disabled={busy}
              onClick={() => void onChange(plugin, 'install', 'plugin_installed_feedback')}
            >
              {t('plugin_install')}
            </button>
          ) : null}
        </div>
      </div>
      {feedback ? (
        <div
          role="status"
          className={`pm-feedback pm-feedback-${feedback.kind} plugin-card-feedback--${feedback.kind}`}
        >
          <Icon name={feedback.kind === 'ok' ? 'check' : 'info'} size={13} />
          <span>{t(feedback.message)}</span>
        </div>
      ) : null}

      {expanded && (
        <div className="pm-drawer">
          {installed && (
            <div className="pm-config-slot" ref={config}>
              {renderConfiguration(plugin)}
            </div>
          )}
          {offer && (
            <div className="pm-offer" data-testid={`plugin-offer-${id}`}>
              <div className="pm-offer-head">
                <span className="pm-badge pm-badge-accent">
                  {t('plugin_market_source')} · {sanitizePluginLabel(offer.tag)}
                </span>
                <button
                  type="button"
                  className="pm-btn pm-btn-primary pm-btn-sm"
                  data-testid={`plugin-download-${id}`}
                  disabled={busy}
                  onClick={() =>
                    void onChange(
                      plugin,
                      'download',
                      installed ? 'plugin_updated_feedback' : 'plugin_installed_feedback',
                    )
                  }
                >
                  <Icon name="download" size={13} />
                  {downloading
                    ? t('plugin_market_downloading')
                    : t(installed ? 'plugin_market_update' : 'plugin_market_install', {
                        0: sanitizePluginLabel(offer.manifest.version),
                      })}
                </button>
              </div>
              <p className="pm-offer-desc">
                {localizedPluginLabel(offer.manifest.name, locale)} ·{' '}
                {sanitizePluginLabel(offer.manifest.author)}
              </p>
              <p className="pm-offer-desc">
                {localizedPluginLabel(offer.manifest.description, locale)}
              </p>
              <Capabilities plugin={plugin} manifest={offer.manifest} />
              <div className="pm-offer-foot">
                <p className="pm-offer-notice">{t('plugin_market_local_only')}</p>
                <span className="pm-version" title={offer.digest}>
                  {t('plugin_digest_0', { 0: shortDigest(offer.digest) })}
                </span>
              </div>
            </div>
          )}
          {!isOnlineOnly && (
            <div className="pm-details-grid">
              <div className="pm-detail-col">
                <p className="pm-description">{description}</p>
                <div className="pm-meta-row">
                  <span className="pm-badge">
                    {t(
                      plugin.bundled
                        ? 'plugin_source_bundled'
                        : plugin.release
                          ? 'plugin_market_source'
                          : 'plugin_source_local',
                    )}
                  </span>
                  <span className={`pm-badge${installed && enabled ? ' pm-badge-ok' : ''}`}>
                    {statusLabel}
                  </span>
                  {plugin.release && (
                    <span className="pm-badge">{sanitizePluginLabel(plugin.release)}</span>
                  )}
                  <span className="pm-badge">
                    {t('plugin_author_0', { 0: sanitizePluginLabel(manifest.author) })}
                  </span>
                </div>
              </div>
              <div className="pm-detail-col">
                <Capabilities plugin={plugin} manifest={manifest} translate={translate} />
              </div>
            </div>
          )}
          <div className="pm-drawer-footer">
            <div className="pm-footer-meta">
              <span>{t('plugin_version_0', { 0: version })}</span>
              <span>{t('plugin_id_0', { 0: sanitizePluginLabel(id) })}</span>
              <span title={sanitizePluginLabel(plugin.digest)}>
                {t('plugin_digest_0', { 0: shortDigest(plugin.digest) })}
              </span>
            </div>

            {plugin.installed ? (
              confirm ? (
                <div className="pm-uninstall-confirm">
                  <span className="pm-uninstall-hint">{t('market_uninstall_confirm_hint')}</span>
                  <button
                    type="button"
                    className="pm-btn pm-btn-ghost pm-btn-sm"
                    disabled={busy}
                    onClick={() => setConfirm(false)}
                  >
                    {t('cancel')}
                  </button>
                  <button
                    type="button"
                    className="pm-btn pm-btn-danger pm-btn-sm"
                    data-testid={`plugin-confirm-uninstall-${id}`}
                    disabled={busy}
                    onClick={() => {
                      setConfirm(false);
                      void onChange(plugin, 'uninstall', 'plugin_uninstalled_feedback');
                    }}
                  >
                    {t('market_confirm_uninstall')}
                  </button>
                </div>
              ) : (
                <button
                  type="button"
                  className="pm-btn pm-btn-danger-ghost pm-btn-sm"
                  data-testid={`plugin-uninstall-${id}`}
                  disabled={busy}
                  onClick={() => {
                    onStopRecording();
                    setConfirm(true);
                  }}
                >
                  <Icon name="trash" size={13} />
                  <span>{t('plugin_uninstall')}</span>
                </button>
              )
            ) : null}
          </div>
        </div>
      )}
    </article>
  );
}

function Capabilities({
  plugin,
  manifest,
  translate = false,
}: {
  plugin: PluginInfo;
  manifest: Manifest;
  translate?: boolean;
}) {
  const [showAll, setShowAll] = useState(false);
  const actions = manifest.actions;
  const hidden = actions.length - INITIAL_ACTION_LIMIT;
  const elevated = translate || manifest.input === 'image' || !plugin.bundled;
  return (
    <>
      <div className={`pm-permission${elevated ? ' is-elevated' : ''}`}>
        <span className="pm-permission-icon" aria-hidden="true">
          <Icon name="shield" size={14} />
        </span>
        <span>
          {t(
            translate
              ? 'plugin_permission_translate'
              : pluginPermissionKey(manifest, plugin.bundled),
          )}
        </span>
      </div>
      <div className="pm-actions-section">
        <span className="pm-section-label">
          {t(translate ? 'translation_target' : 'plugin_actions_label')}
        </span>
        <div className="pm-action-chips">
          {(showAll ? actions : actions.slice(0, INITIAL_ACTION_LIMIT)).map((action) => (
            <span key={action.id} className="pm-action-chip">
              <span>{pluginActionLabel(plugin, action, getLocale())}</span>
              {!translate && (
                <span className="pm-action-io">
                  {t(pluginActionDescriptionKey(manifest, action, plugin.bundled))}
                </span>
              )}
            </span>
          ))}
          {hidden > 0 && (
            <button type="button" className="pm-btn-link" onClick={() => setShowAll(!showAll)}>
              {showAll ? t('market_less_actions') : t('market_more_actions', { 0: hidden })}
            </button>
          )}
        </div>
      </div>
    </>
  );
}
