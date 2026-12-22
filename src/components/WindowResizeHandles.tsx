import { invoke } from '@tauri-apps/api/core';
import { useEffect, useState } from 'react';
import { createPortal } from 'react-dom';
import { latestQuery } from '../platform/latest';
import { safeError } from '../platform/client';
import { windowFrame } from '../platform/windowFrame';

const directions = [
  'North',
  'NorthEast',
  'East',
  'SouthEast',
  'South',
  'SouthWest',
  'West',
  'NorthWest',
] as const;

export function WindowResizeHandles({
  os,
  onError,
  horizontalOnly = false,
}: {
  os: 'windows' | 'linux';
  horizontalOnly?: boolean;
  onError: (message: string) => void;
}) {
  const [available, setAvailable] = useState(false);
  useEffect(() => {
    const query = latestQuery();
    const refresh = () =>
      void query.run(
        () => invoke<boolean>('window_resize_available'),
        setAvailable,
        () => setAvailable(false),
      );
    refresh();
    window.addEventListener('focus', refresh);
    window.addEventListener('resize', refresh);
    return () => {
      window.removeEventListener('focus', refresh);
      window.removeEventListener('resize', refresh);
      query.invalidate();
    };
  }, []);

  if (!available) return null;
  const edges = horizontalOnly ? (['East', 'West'] as const) : directions;
  const useOuterFrame = os === 'windows' && !horizontalOnly && windowFrame?.mode === 'inset';
  const handles = (
    <div
      className={`window-resize-handles window-resize-handles--${os}${useOuterFrame ? ' window-resize-handles--outer' : ''}`}
      aria-hidden="true"
    >
      {edges.map((direction) => (
        <div
          key={direction}
          data-resize={direction}
          onMouseDown={(event) => {
            // A native drag can consume the release before WebKit resets its pointer state.
            if (event.button !== 0) return;
            event.preventDefault();
            void invoke('start_window_resize', { direction }).catch((error) =>
              onError(safeError(error).message),
            );
          }}
        />
      ))}
    </div>
  );
  if (os === 'windows') {
    return createPortal(handles, useOuterFrame ? document.documentElement : document.body);
  }
  return handles;
}
