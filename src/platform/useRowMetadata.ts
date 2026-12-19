import { invoke } from '@tauri-apps/api/core';
import { useEffect, useState } from 'react';
import type { Clip } from '../demo/clips';
import type { HistoryDisplay } from './historyDisplay';

const countKey = (clip: Clip) => JSON.stringify([clip.id, clip.revision]);
const batchSize = 32;

function updateCache<T>(current: Map<string, T>, additions: [string, T][], size: number) {
  const cache = new Map(current);
  for (const [key, value] of additions) cache.set(key, value);
  while (cache.size > size) cache.delete(cache.keys().next().value!);
  return cache;
}

// Only request metadata for the viewport and its small scroll buffer. The list
// does not wait for icon discovery or for the full text of a long clip.
export function useRowMetadata(rows: Clip[], { sourceIcons, lineCounts }: HistoryDisplay) {
  const [icons, setIcons] = useState(new Map<string, string | undefined>());
  const [counts, setCounts] = useState(new Map<string, number>());
  useEffect(() => {
    if (!sourceIcons) return;
    const names = [
      ...new Set(
        rows
          .map((row) => row.sourceApp)
          .filter((name): name is string => !!name && !icons.has(name)),
      ),
    ].slice(0, batchSize);
    if (!names.length) return;
    const timer = setTimeout(() => {
      void invoke<Record<string, string>>('source_icons', { sources: names })
        .then((values) => {
          setIcons((current) =>
            updateCache(
              current,
              names.map((name) => {
                const url = values[name];
                return [
                  name,
                  typeof url === 'string' && url.startsWith('data:image/png;base64,')
                    ? url
                    : undefined,
                ];
              }),
              160,
            ),
          );
        })
        .catch(() => {});
    }, 60);
    return () => clearTimeout(timer);
  }, [rows, sourceIcons, icons]);

  useEffect(() => {
    if (!lineCounts) return;
    const pending = rows
      .filter((row) => row.type === 'text' && row.revision && !counts.has(countKey(row)))
      .slice(0, batchSize);
    if (!pending.length) return;
    const timer = setTimeout(() => {
      const clips = pending.map(({ id, revision }) => ({ id, expectedRevision: revision }));
      void invoke<Record<string, number>>('text_line_counts', { clips })
        .then((values) => {
          const added: [string, number][] = [];
          for (const row of pending) {
            const count = values[row.id];
            if (count && Number.isSafeInteger(count)) added.push([countKey(row), count]);
          }
          if (added.length) setCounts((current) => updateCache(current, added, 512));
        })
        .catch(() => {});
    }, 80);
    return () => clearTimeout(timer);
  }, [rows, lineCounts, counts]);

  return {
    icon: (clip: Clip) => (sourceIcons && clip.sourceApp ? icons.get(clip.sourceApp) : undefined),
    lines: (clip: Clip) =>
      lineCounts && clip.type === 'text'
        ? clip.native
          ? counts.get(countKey(clip))
          : clip.content.split('\n').length
        : undefined,
  };
}
