import { t, type Locale } from '../i18n';
import { MAX_HOVER_PLUGINS, type useHistoryDisplay } from '../platform/historyDisplay';
import { localizedPluginLabel, type PluginInfo } from '../platform/plugins';
import { Icon } from './Icon';

export function HistoryDisplaySettings({
  preferences,
  plugins,
  locale,
  native,
}: {
  preferences: ReturnType<typeof useHistoryDisplay>;
  plugins: PluginInfo[];
  locale: Locale;
  native: boolean;
}) {
  const { display, change, saveFailed } = preferences;
  const { hoverPlugins } = display;
  const enabled = plugins.filter(
    (plugin) => plugin.installed && plugin.enabled && plugin.manifest.actions.length,
  );
  const available = enabled.filter((plugin) => !hoverPlugins.includes(plugin.manifest.id));
  return (
    <>
      <h3>{t('history_display')}</h3>
      <div className="settings-card">
        {(
          [
            ['sourceIcons', 'show_source_icons'],
            ['rowNumbers', 'show_row_numbers'],
            ['lineCounts', 'show_line_counts'],
            ['inlineCopy', 'show_inline_copy'],
            ['inlinePin', 'show_inline_pin'],
            ['inlineDelete', 'show_inline_delete'],
            ['inlineMore', 'show_inline_more'],
          ] as const
        ).map(
          ([field, label]) =>
            (native || field !== 'sourceIcons') && (
              <label key={field} className="setting-row">
                {t(label)}
                <input
                  type="checkbox"
                  id={field}
                  checked={display[field]}
                  onChange={(event) => change({ [field]: event.target.checked })}
                />
              </label>
            ),
        )}
        {native && (
          <div className="hover-plugin-settings">
            <div className="setting-row">
              <label htmlFor="hover-plugin-select">{t('hover_plugin_buttons')}</label>
              <select
                id="hover-plugin-select"
                value=""
                disabled={!available.length || hoverPlugins.length >= MAX_HOVER_PLUGINS}
                onChange={(event) => {
                  if (event.target.value)
                    change({ hoverPlugins: [...hoverPlugins, event.target.value] });
                }}
              >
                <option value="" disabled>
                  {t(
                    hoverPlugins.length >= MAX_HOVER_PLUGINS
                      ? 'hover_plugins_full'
                      : 'add_hover_plugin',
                  )}
                </option>
                {available.map(({ manifest }) => (
                  <option key={manifest.id} value={manifest.id}>
                    {localizedPluginLabel(manifest.name, locale)}
                  </option>
                ))}
              </select>
            </div>
            <p className="settings-feedback">
              {t(enabled.length ? 'hover_plugins_hint' : 'hover_plugins_empty')}
            </p>
            {hoverPlugins.length > 0 && (
              <div className="hover-plugin-chips">
                {hoverPlugins.map((id) => {
                  const plugin = enabled.find((item) => item.manifest.id === id);
                  const name = plugin ? localizedPluginLabel(plugin.manifest.name, locale) : id;
                  const label = t('remove_hover_plugin', { 0: name });
                  return (
                    <button
                      key={id}
                      type="button"
                      className="hover-plugin-chip"
                      onClick={() =>
                        change({ hoverPlugins: hoverPlugins.filter((item) => item !== id) })
                      }
                      aria-label={label}
                      title={label}
                    >
                      <Icon name="puzzle" size={13} />
                      <span>
                        {name}
                        {!plugin && ' · ' + t('hover_plugin_inactive')}
                      </span>
                      <Icon name="close" size={12} />
                    </button>
                  );
                })}
              </div>
            )}
          </div>
        )}
      </div>
      {saveFailed && (
        <p className="settings-feedback" role="alert">
          {t('history_display_failed')}
        </p>
      )}
    </>
  );
}
