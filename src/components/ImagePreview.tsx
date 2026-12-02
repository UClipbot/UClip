import { invoke } from '@tauri-apps/api/core';
import { useEffect, useRef, useState } from 'react';
import { t } from '../i18n';
import { safeError } from '../platform/client';
import { ActionMenu } from './ActionMenu';
import { Icon } from './Icon';

export function ImagePreview({
  src,
  alt,
  className,
  pinTarget,
}: {
  src?: string;
  alt: string;
  className: string;
  pinTarget?: { id: string; token?: string };
}) {
  const image = useRef<HTMLImageElement>(null);
  const [menu, setMenu] = useState<{ point?: { x: number; y: number } } | null>(null);
  const [pinning, setPinning] = useState(false);
  const [error, setError] = useState('');
  const canPin = !!src && !!pinTarget;

  useEffect(() => {
    if (!menu) return;
    const close = () => setMenu(null);
    window.addEventListener('blur', close);
    return () => window.removeEventListener('blur', close);
  }, [menu]);

  async function pin() {
    if (!canPin || pinning) return;
    setMenu(null);
    setPinning(true);
    setError('');
    try {
      await invoke('pin_preview_image', pinTarget);
    } catch (failure) {
      setError(safeError(failure).message);
    } finally {
      setPinning(false);
    }
  }

  return (
    <>
      {error && (
        <p className="detail-error" role="alert">
          {t(error)}
        </p>
      )}
      <img
        ref={image}
        className={className}
        src={src}
        alt={alt}
        tabIndex={canPin ? 0 : undefined}
        aria-haspopup={canPin ? 'menu' : undefined}
        aria-keyshortcuts={canPin ? 'Shift+F10' : undefined}
        onClick={() => setMenu(null)}
        onContextMenu={(event) => {
          if (!canPin) return;
          event.preventDefault();
          if (!pinning) setMenu({ point: { x: event.clientX, y: event.clientY } });
        }}
        onKeyDown={(event) => {
          if (!canPin || event.nativeEvent.isComposing) return;
          if (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10')) {
            event.preventDefault();
            if (!pinning) setMenu({});
          }
        }}
      />
      {menu && canPin && image.current && (
        <ActionMenu anchor={image.current} point={menu.point} onClose={() => setMenu(null)}>
          <button type="button" role="menuitem" onClick={() => void pin()}>
            <Icon name="pin" size={15} />
            {t('pin_image_to_desktop')}
          </button>
        </ActionMenu>
      )}
    </>
  );
}
