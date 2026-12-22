import { useLayoutEffect, useRef, useState, type PointerEvent } from 'react';

interface DragSession {
  pointerId: number;
  startX: number;
  startWidth: number;
}

interface PanelResizerProps {
  panel: string;
  side: 'left' | 'right';
  controls?: string;
  label: string;
  title?: string;
  preferred: number | null;
  getBounds: (available: number) => { min: number; max: number };
  resolveWidth: (preferred: number | null, available: number, viewport: number) => number;
  onChange: (width: number | null) => void;
}

export function PanelResizer({
  panel,
  side,
  controls = panel,
  label,
  title = label,
  preferred,
  getBounds,
  resolveWidth,
  onChange,
}: PanelResizerProps) {
  const handle = useRef<HTMLDivElement>(null);
  const drag = useRef<DragSession | null>(null);
  const dragged = useRef(false);
  const [available, setAvailable] = useState(0);
  const [preview, setPreview] = useState<number | null>(null);
  const { min, max } = getBounds(available);
  const direction = side === 'left' ? 1 : -1;
  const property = `--${panel}-width`;
  const resolve = (value: number | null) => resolveWidth(value, available, window.innerWidth);
  const width = resolve(preview ?? preferred);

  useLayoutEffect(() => {
    const workspace = handle.current!.parentElement!;
    const measure = () => setAvailable(workspace.clientWidth);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(workspace);
    return () => {
      observer.disconnect();
      workspace.style.removeProperty(property);
    };
  }, [property]);

  useLayoutEffect(() => {
    if (available) handle.current!.parentElement!.style.setProperty(property, `${width}px`);
  }, [available, property, width]);

  function move(event: PointerEvent<HTMLDivElement>, finish = false) {
    const session = drag.current;
    if (!session || session.pointerId !== event.pointerId) return;
    const delta = event.clientX - session.startX;
    if (delta) dragged.current = true;
    const next = resolve(session.startWidth + delta * direction);
    if (!finish) return setPreview(next);
    drag.current = null;
    setPreview(null);
    if (next !== session.startWidth) onChange(next);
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
      aria-controls={controls}
      aria-label={label}
      aria-valuemin={min}
      aria-valuemax={max}
      aria-valuenow={width}
      title={title}
      className={`panel-resizer ${panel}-resizer`}
      data-testid={`${panel}-resizer`}
      data-dragging={preview !== null || undefined}
      onPointerDown={(event) => {
        if (!event.isPrimary || event.button !== 0 || drag.current || min === max) return;
        event.preventDefault();
        event.currentTarget.setPointerCapture(event.pointerId);
        dragged.current = false;
        drag.current = { pointerId: event.pointerId, startX: event.clientX, startWidth: width };
        setPreview(width);
      }}
      onPointerMove={(event) => move(event)}
      onPointerUp={(event) => move(event, true)}
      onPointerCancel={cancel}
      onLostPointerCapture={cancel}
      onDoubleClick={() => {
        // WebKit may dispatch dblclick after a second press that ended in a drag.
        if (!dragged.current) onChange(null);
      }}
      onKeyDown={(event) => {
        if (event.altKey || event.ctrlKey || event.metaKey || drag.current) return;
        if (event.key === 'Enter') {
          event.preventDefault();
          onChange(null);
          return;
        }
        if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
        event.preventDefault();
        const step = event.shiftKey ? 32 : 16;
        const next = resolve(width + (event.key === 'ArrowRight' ? step : -step) * direction);
        if (next !== width) onChange(next);
      }}
    />
  );
}
