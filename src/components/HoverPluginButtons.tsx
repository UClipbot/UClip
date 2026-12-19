import type { Clip } from '../demo/clips';
import { t, type Locale } from '../i18n';
import { hoverActionsForClip } from '../platform/historyDisplay';
import { hasTransformChoice } from '../platform/transforms';
import {
  isDirectCopyPlugin,
  localizedPluginLabel,
  pluginActionLabel,
  type PluginAction,
  type PluginInfo,
} from '../platform/plugins';

export function HoverPluginButtons({
  clip,
  plugins,
  locale,
  run,
}: {
  clip: Clip;
  plugins: PluginInfo[];
  locale: Locale;
  run: (clip: Clip, plugin: PluginInfo, action: PluginAction) => void;
}) {
  const actions = hoverActionsForClip(plugins, clip);
  if (!actions.length) return null;
  return (
    <div className="row-plugin-buttons" role="group" aria-label={t('hover_plugin_buttons')}>
      {actions.map(({ plugin, action }) => {
        const name = localizedPluginLabel(plugin.manifest.name, locale);
        const choose = hasTransformChoice(plugin, clip.type);
        const label = choose ? name + '…' : pluginActionLabel(plugin, action, locale);
        const hint =
          !choose && isDirectCopyPlugin(plugin) ? t('plugin_menu_copy_title_0', { 0: name }) : name;
        return (
          <button
            type="button"
            key={plugin.manifest.id}
            data-testid={`hover-plugin-${plugin.manifest.id}`}
            title={label === hint ? hint : `${label} · ${hint}`}
            aria-label={label}
            onClick={() => run(clip, plugin, action)}
          >
            {label}
          </button>
        );
      })}
    </div>
  );
}
