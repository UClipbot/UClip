import { t } from '../i18n';
import { useEffect, useLayoutEffect, useRef, type ReactNode } from 'react';
import { createPortal } from 'react-dom';

export function ActionMenu({
  anchor,
  point,
  onClose,
  children,
}: {
  anchor: HTMLElement;
  point?: { x: number; y: number };
  onClose: () => void;
  children: ReactNode;
}) {
  const panel = useRef<HTMLDivElement>(null);
  const close = useRef(onClose);
  close.current = onClose;
  useLayoutEffect(() => {
    const element = panel.current!;
    const position = () => {
      const box = anchor.getBoundingClientRect();
      const { width, height } = element.getBoundingClientRect();
      element.style.left = `${Math.max(8, Math.min(point?.x ?? box.right - width, innerWidth - width - 8))}px`;
      element.style.top = `${Math.max(8, Math.min(point?.y ?? box.bottom + 4, innerHeight - height - 8))}px`;
    };
    position();
    // The server file action can appear after the menu has opened.
    const observer = new ResizeObserver(position);
    observer.observe(element);
    return () => observer.disconnect();
  }, [anchor, point]);
  useEffect(() => {
    const element = panel.current!;
    const items = () =>
      Array.from(element.querySelectorAll<HTMLButtonElement>('button:not(:disabled)'));
    items()[0]?.focus();
    const dismiss = (event: MouseEvent) => {
      if (!element.contains(event.target as Node) && !anchor.contains(event.target as Node))
        close.current();
    };
    const resize = () => close.current();
    const scroll = (event: Event) => {
      if (!element.contains(event.target as Node)) close.current();
    };
    document.addEventListener('mousedown', dismiss);
    window.addEventListener('resize', resize);
    window.addEventListener('scroll', scroll, true);
    return () => {
      document.removeEventListener('mousedown', dismiss);
      window.removeEventListener('resize', resize);
      window.removeEventListener('scroll', scroll, true);
      if (anchor.isConnected) anchor.focus({ preventScroll: true });
    };
  }, [anchor]);
  return createPortal(
    <div
      className="action-menu"
      ref={panel}
      role="menu"
      aria-label={t('actions_menu')}
      onKeyDown={(event) => {
        event.stopPropagation();
        const items = Array.from(
          panel.current!.querySelectorAll<HTMLButtonElement>('button:not(:disabled)'),
        );
        const index = items.indexOf(document.activeElement as HTMLButtonElement);
        if (event.key === 'Escape' || event.key === 'Tab') {
          event.preventDefault();
          onClose();
        }
        if (['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) {
          event.preventDefault();
          const next =
            event.key === 'Home'
              ? 0
              : event.key === 'End'
                ? items.length - 1
                : (index + (event.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length;
          items[next]?.focus();
        }
      }}
    >
      {children}
    </div>,
    document.body,
  );
}
