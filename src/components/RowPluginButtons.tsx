import type { Clip } from '../demo/clips';
import { t, type Locale } from '../i18n';
import { hasTransformChoice } from '../platform/transforms';
import {
  isDirectCopyPlugin,
  localizedPluginLabel,
  pluginActionLabel,
  type PluginAction,
  type PluginInfo,
} from '../platform/plugins';
import { PluginGlyph } from './PluginIcon';

export function RowPluginButtons({
  clip,
  actions,
  locale,
  run,
  disabled,
}: {
  clip: Clip;
  actions: Array<{ plugin: PluginInfo; action: PluginAction }>;
  locale: Locale;
  run: (clip: Clip, plugin: PluginInfo, action: PluginAction) => void;
  disabled?: boolean;
}) {
  if (!actions.length) return null;
  return (
    <>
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
            className="icon-button row-plugin"
            disabled={disabled}
            data-testid={`row-plugin-${plugin.manifest.id}`}
            title={label === hint ? hint : `${label} · ${hint}`}
            aria-label={label}
            onClick={() => run(clip, plugin, action)}
          >
            <PluginGlyph pluginId={plugin.manifest.id} />
          </button>
        );
      })}
    </>
  );
}
