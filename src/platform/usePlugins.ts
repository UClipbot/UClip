import { useCallback, useEffect, useRef, useState } from 'react';
import { pluginClient, type PluginInfo } from './plugins';

export function usePlugins(active: boolean) {
  const [plugins, setPlugins] = useState<PluginInfo[]>([]);
  const pluginsRef = useRef<PluginInfo[]>([]);
  const mountedRef = useRef(true);
  const generationRef = useRef(0);

  const refresh = useCallback(async () => {
    if (!active) return [] as PluginInfo[];
    const generation = ++generationRef.current;
    try {
      const next = await pluginClient.list();
      if (!mountedRef.current || generation !== generationRef.current) return pluginsRef.current;
      pluginsRef.current = next;
      setPlugins(next);
      return next;
    } catch {
      return pluginsRef.current;
    }
  }, [active]);

  useEffect(() => {
    mountedRef.current = true;
    if (!active) {
      pluginsRef.current = [];
      setPlugins([]);
      return () => {
        mountedRef.current = false;
      };
    }
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void refresh();
    void pluginClient
      .onChanged(() => {
        if (!disposed) void refresh();
      })
      .then((stop) => {
        if (disposed) stop();
        else unlisten = stop;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      mountedRef.current = false;
      generationRef.current++;
      unlisten?.();
    };
  }, [active, refresh]);

  return { plugins, pluginsRef, refresh };
}
