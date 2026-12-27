import { useEffect, useState } from 'react';
import type { Clip } from '../demo/clips';
import {
  enabledActionsForClip,
  enabledPluginActionsForClip,
  type PluginAction,
  type PluginInfo,
} from './plugins';
import { hasTransformChoice } from './transforms';

const key = 'uclip-history-display-v1';
export const MAX_ROW_PLUGINS = 3;
export interface HistoryDisplay {
  sourceIcons: boolean;
  rowNumbers: boolean;
  lineCounts: boolean;
  inlineCopy: boolean;
  inlinePin: boolean;
  inlineDelete: boolean;
  inlineMore: boolean;
  // Keep the v1 storage field so previously selected plugins move to the action row.
  hoverPlugins: string[];
}

export interface InlineRowActionVisibility {
  copy: boolean;
  pin: boolean;
  delete: boolean;
  more: boolean;
  count: number;
}

export interface ClipMenuActionVisibility {
  copy: boolean;
  pin: boolean;
  delete: boolean;
}

export function parseHistoryDisplay(raw: string | null): HistoryDisplay {
  let data: Partial<HistoryDisplay> = {};
  try {
    if (raw) data = JSON.parse(raw) ?? {};
  } catch {
    // Fall back to the standard layout after a corrupt preference.
  }
  const ids = Array.isArray(data.hoverPlugins) ? data.hoverPlugins : [];
  return {
    sourceIcons: data.sourceIcons !== false,
    rowNumbers: data.rowNumbers !== false,
    lineCounts: data.lineCounts !== false,
    inlineCopy: data.inlineCopy !== false,
    inlinePin: data.inlinePin !== false,
    inlineDelete: data.inlineDelete !== false,
    inlineMore: data.inlineMore !== false,
    hoverPlugins: Array.from(
      new Set(ids.filter((id) => typeof id === 'string' && id.length > 0 && id.length <= 256)),
    ).slice(0, MAX_ROW_PLUGINS),
  };
}

function readDisplay() {
  try {
    return parseHistoryDisplay(localStorage.getItem(key));
  } catch {
    return parseHistoryDisplay(null);
  }
}

// Main, Quick Panel and Settings share local UI preferences. Never store clip data or plugin output here.
export function useHistoryDisplay() {
  const [display, setDisplay] = useState(readDisplay);
  const [saveFailed, setSaveFailed] = useState(false);
  useEffect(() => {
    const sync = (event: StorageEvent) => {
      if (event.key === key || event.key === null) setDisplay(readDisplay());
    };
    const onFocus = () => setDisplay(readDisplay());
    const onVisible = () => {
      if (document.visibilityState === 'visible') setDisplay(readDisplay());
    };
    window.addEventListener('storage', sync);
    window.addEventListener('focus', onFocus);
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      window.removeEventListener('storage', sync);
      window.removeEventListener('focus', onFocus);
      document.removeEventListener('visibilitychange', onVisible);
    };
  }, []);
  function change(patch: Partial<HistoryDisplay>) {
    const next = { ...display, ...patch };
    try {
      localStorage.setItem(key, JSON.stringify(next));
      setDisplay(next);
      setSaveFailed(false);
    } catch {
      setSaveFailed(true);
    }
  }
  return { display, change, saveFailed };
}

export function inlineRowActions(
  display: HistoryDisplay,
  options?: { deleted?: boolean; multi?: boolean },
): InlineRowActionVisibility {
  const deleted = options?.deleted === true;
  const multi = options?.multi === true;
  const copy = !deleted && !multi && display.inlineCopy;
  const pin = !deleted && !multi && display.inlinePin;
  const del = !multi && display.inlineDelete;
  const more = display.inlineMore;
  return {
    copy,
    pin,
    delete: del,
    more,
    count: Number(copy) + Number(pin) + Number(del) + Number(more),
  };
}

export function clipMenuActionsVisibility(
  display: HistoryDisplay,
  options?: { deleted?: boolean; multi?: boolean; fromRow?: boolean; hasOtherItems?: boolean },
): ClipMenuActionVisibility {
  const deleted = options?.deleted === true;
  const multi = options?.multi === true;
  const fromRow = options?.fromRow !== false;
  const hasOtherItems = options?.hasOtherItems !== false;
  if (!fromRow) {
    return {
      copy: !deleted,
      pin: !deleted && !multi,
      delete: true,
    };
  }
  if (multi) {
    return {
      copy: !deleted,
      pin: false,
      delete: true,
    };
  }
  return {
    copy: !deleted && !display.inlineCopy,
    pin: !deleted && !display.inlinePin,
    delete: !display.inlineDelete || (deleted && !hasOtherItems),
  };
}

export function inlinePluginActionsForClip(plugins: readonly PluginInfo[], clip: Clip) {
  return plugins.flatMap((plugin) => {
    const action = enabledActionsForClip(plugin, clip)[0];
    return action ? [{ plugin, action }] : [];
  });
}

export function menuPluginActionsForClip(
  plugins: readonly PluginInfo[],
  rowPlugins: readonly PluginInfo[],
  clip: Clip | undefined,
  { deduplicateInline = true }: { deduplicateInline?: boolean } = {},
): Array<{ plugin: PluginInfo; action: PluginAction; isPrimary: boolean }> {
  if (!clip) return [];
  const inlineActions = deduplicateInline ? inlinePluginActionsForClip(rowPlugins, clip) : [];
  return enabledPluginActionsForClip(plugins, clip).filter(({ plugin, action, isPrimary }) => {
    const transform = hasTransformChoice(plugin, clip.type);
    if (transform && !isPrimary) return false;
    return !inlineActions.some(
      (row) =>
        row.plugin.manifest.id === plugin.manifest.id && (transform || row.action.id === action.id),
    );
  });
}
