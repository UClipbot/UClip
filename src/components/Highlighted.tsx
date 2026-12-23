import type { ReactNode } from 'react';

/** Search offsets are UTF-16 code units relative to the displayed excerpt. */
export function Highlighted({ text, ranges = [] }: { text: string; ranges?: [number, number][] }) {
  const parts: ReactNode[] = [];
  let cursor = 0;
  for (const [start, end] of ranges) {
    if (start < cursor || end <= start || end > text.length) continue;
    parts.push(text.slice(cursor, start), <mark key={start}>{text.slice(start, end)}</mark>);
    cursor = end;
  }
  parts.push(text.slice(cursor));
  return <>{parts}</>;
}
