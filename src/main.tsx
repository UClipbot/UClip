import { StrictMode, useEffect, useState } from 'react';
import { isTauri } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { createRoot } from 'react-dom/client';
import { t, setLocale } from './i18n';
import { transformClient } from './platform/transforms';
import { App } from './App';
import { HoverPreviewWindow } from './components/HoverPreviewWindow';
import { QuickPasteWindow } from './components/QuickPasteWindow';
import { TrayMenuWindow } from './components/TrayMenuWindow';
import './style.css';

window.addEventListener('contextmenu', (event) => event.preventDefault());
window.addEventListener('dragstart', (event) => event.preventDefault());

// App shortcuts are handled first on the document. Cancel the remaining WebView defaults.
window.addEventListener('keydown', (event) => {
  if (event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
  if (
    ['F3', 'F5', 'F7', 'F12', 'BrowserBack', 'BrowserForward', 'BrowserRefresh'].includes(
      event.key,
    ) ||
    ((event.ctrlKey || event.metaKey) &&
      !event.altKey &&
      ['f', 'g', 'p', 'r', 's', 'u', '+', '=', '-', '0'].includes(event.key.toLowerCase()))
  ) {
    event.preventDefault();
  }
});

const route = new URLSearchParams(location.search).get('window');
if (route === 'translate-button') {
  setLocale(new URLSearchParams(location.search).get('lang') === 'zh-CN' ? 'zh-CN' : 'en');
}
if (route === 'tray-menu') document.body.classList.add('tray-menu-window');

// Release the history tree, preview textures, virtual rows and their subscriptions
// only after native visibility has settled. Preserve open forms and conversations.
function MainSession() {
  const [sleeping, sleep] = useState(false);
  const [feedback, setFeedback] = useState<{ copied: boolean }>();
  useEffect(() => {
    if (route || !isTauri()) return;
    let active = true;
    const wake = () => sleep(false);
    // This listener stays mounted while the history tree is asleep.
    const messages = listen<string>('workflow-feedback', ({ payload }) => {
      if (!active) return;
      wake();
      setFeedback({ copied: payload === 'copied' });
    });
    const off = listen<boolean>('workflow-sleep', ({ payload }) => {
      if (!active) return;
      if (!payload) {
        wake();
        return;
      }
      if (
        !document.hasFocus() &&
        !document.querySelector('[data-preserve-session=true]') &&
        !Array.from(
          document.querySelectorAll(
            '[role=dialog], [role=menu], [aria-busy=true], #ai-assistant-panel, textarea',
          ),
        ).some((element) => !element.closest('[hidden]')) &&
        !document.querySelector<HTMLInputElement>('#history-search')?.value
      ) {
        setFeedback(undefined);
        sleep(true);
      }
    });
    window.addEventListener('focus', wake);
    return () => {
      active = false;
      window.removeEventListener('focus', wake);
      void off.then((f) => f());
      void messages.then((f) => f());
    };
  }, []);
  return sleeping ? null : <App shortcutFeedback={feedback} />;
}

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    {route === 'translate-button' ? (
      <button
        className="translation-button"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => void transformClient.translate().catch(() => {})}
      >
        {t('translate')}
      </button>
    ) : route === 'quick-paste' ? (
      <QuickPasteWindow />
    ) : route === 'hover-preview' ? (
      <HoverPreviewWindow />
    ) : route === 'tray-menu' ? (
      <TrayMenuWindow />
    ) : (
      <MainSession />
    )}
  </StrictMode>,
);
