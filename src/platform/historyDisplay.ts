import { useEffect, useState } from 'react';
import type { Clip } from '../demo/clips';
import { enabledActionsForClip, type PluginInfo } from './plugins';

const key = 'uclip-history-display-v1';
export const MAX_HOVER_PLUGINS = 3;
export interface HistoryDisplay {
  sourceIcons: boolean;
  rowNumbers: boolean;
  lineCounts: boolean;
  hoverPlugins: string[];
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
    lineCounts: data.lineCounts === true,
    hoverPlugins: Array.from(
      new Set(ids.filter((id) => typeof id === 'string' && id.length > 0 && id.length <= 256)),
    ).slice(0, MAX_HOVER_PLUGINS),
  };
}

function readDisplay() {
  try {
    return parseHistoryDisplay(localStorage.getItem(key));
  } catch {
    return parseHistoryDisplay(null);
  }
}

// Main and Settings share local UI preferences. Never store clip data or plugin output here.
export function useHistoryDisplay() {
  const [display, setDisplay] = useState(readDisplay);
  const [saveFailed, setSaveFailed] = useState(false);
  useEffect(() => {
    const sync = (event: StorageEvent) => {
      if (event.key === key || event.key === null) setDisplay(readDisplay());
    };
    const onFocus = () => setDisplay(readDisplay());
    window.addEventListener('storage', sync);
    window.addEventListener('focus', onFocus);
    return () => {
      window.removeEventListener('storage', sync);
      window.removeEventListener('focus', onFocus);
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

export function hoverActionsForClip(plugins: readonly PluginInfo[], clip: Clip) {
  return plugins.flatMap((plugin) => {
    const action = enabledActionsForClip(plugin, clip)[0];
    return action ? [{ plugin, action }] : [];
  });
}
