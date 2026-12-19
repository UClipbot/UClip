import { useLayoutEffect, useRef, useState, type PointerEvent } from 'react';
import { t } from '../i18n';
import {
  aiPanelWidthBounds,
  clampAiPanelWidth,
  readStoredAiPanelWidth,
  resolveAiPanelWidth,
  writeStoredAiPanelWidth,
} from '../platform/aiPanelWidth';

interface DragSession {
  pointerId: number;
  startX: number;
  startWidth: number;
}

export function AiPanelResizer() {
  const handle = useRef<HTMLDivElement>(null);
  const drag = useRef<DragSession | null>(null);
  const [available, setAvailable] = useState(0);
  const [preferred, setPreferred] = useState(() => readStoredAiPanelWidth());
  const [preview, setPreview] = useState<number | null>(null);
  const bounds = aiPanelWidthBounds(available);
  const width = resolveAiPanelWidth(preview ?? preferred, available, window.innerWidth);

  useLayoutEffect(() => {
    // The panel is the next sibling and its ref may not be attached yet.
    const workspace = handle.current!.parentElement!;
    const measure = () => setAvailable(workspace.clientWidth);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(workspace);
    return () => {
      observer.disconnect();
      workspace.style.removeProperty('--ai-panel-width');
    };
  }, []);

  useLayoutEffect(() => {
    if (available)
      handle.current!.parentElement!.style.setProperty('--ai-panel-width', `${width}px`);
  }, [available, width]);

  function commit(next: number | null) {
    setPreferred(next);
    writeStoredAiPanelWidth(next);
  }

  function move(event: PointerEvent<HTMLDivElement>, finish = false) {
    const session = drag.current;
    if (!session || session.pointerId !== event.pointerId) return;
    const next = clampAiPanelWidth(session.startWidth + session.startX - event.clientX, available);
    if (!finish) return setPreview(next);
    drag.current = null;
    setPreview(null);
    if (next !== session.startWidth) commit(next);
    else event.currentTarget.focus({ preventScroll: true });
  }

  function cancel(event: PointerEvent<HTMLDivElement>) {
    if (drag.current?.pointerId !== event.pointerId) return;
    drag.current = null;
    setPreview(null);
  }

  return (
    <div
      ref={handle}
      role="separator"
      tabIndex={0}
      aria-orientation="vertical"
      aria-controls="ai-assistant-panel"
      aria-label={t('ai_panel_resize')}
      aria-valuemin={bounds.min}
      aria-valuemax={bounds.max}
      aria-valuenow={width}
      title={t('ai_panel_resize_hint')}
      className="ai-panel-resizer"
      data-testid="ai-panel-resizer"
      data-dragging={preview !== null || undefined}
      onPointerDown={(event) => {
        if (!event.isPrimary || event.button !== 0 || drag.current || bounds.min === bounds.max)
          return;
        event.preventDefault();
        event.currentTarget.setPointerCapture(event.pointerId);
        drag.current = { pointerId: event.pointerId, startX: event.clientX, startWidth: width };
        setPreview(width);
      }}
      onPointerMove={(event) => move(event)}
      onPointerUp={(event) => move(event, true)}
      onPointerCancel={cancel}
      onLostPointerCapture={cancel}
      onDoubleClick={() => commit(null)}
      onKeyDown={(event) => {
        if (event.altKey || event.ctrlKey || event.metaKey || drag.current) return;
        if (event.key === 'Enter') {
          event.preventDefault();
          commit(null);
          return;
        }
        if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
        event.preventDefault();
        const step = event.shiftKey ? 32 : 16;
        const next = clampAiPanelWidth(
          width + (event.key === 'ArrowLeft' ? step : -step),
          available,
        );
        if (next !== width) commit(next);
      }}
    />
  );
}
