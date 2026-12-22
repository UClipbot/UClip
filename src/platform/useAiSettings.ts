import { useCallback, useEffect, useRef, useState } from 'react';
import { aiClient, type AiSettingsSnapshot } from './ai';

// The footer and the open assistant must agree on the same saved revision.
export function useAiSettings(active: boolean) {
  const [settings, setSettings] = useState<AiSettingsSnapshot | null>(null);
  const generation = useRef(0);
  const refresh = useCallback(async () => {
    const request = ++generation.current;
    const next = await aiClient.getSettings().catch(() => null);
    // A failed focus refresh is not an instruction to unmount a running chat.
    // Requests still use the last confirmed revision, checked again by the desktop.
    if (next && request === generation.current) {
      setSettings((previous) => (previous?.revision === next.revision ? previous : next));
    }
  }, []);

  useEffect(() => {
    if (!active) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    const reload = () => {
      if (!disposed) void refresh();
    };
    // Subscribe before reading so a save during startup cannot be missed.
    void aiClient
      .onSettingsChanged(reload)
      .then((stop) => {
        if (disposed) stop();
        else unlisten = stop;
      })
      .catch(() => {})
      .finally(reload);
    window.addEventListener('focus', reload);
    return () => {
      disposed = true;
      generation.current++;
      window.removeEventListener('focus', reload);
      unlisten?.();
    };
  }, [active, refresh]);

  return { settings: active ? settings : null, refresh };
}
