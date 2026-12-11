import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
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
if (route === 'tray-menu') document.body.classList.add('tray-menu-window');

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    {route === 'quick-paste' ? (
      <QuickPasteWindow />
    ) : route === 'hover-preview' ? (
      <HoverPreviewWindow />
    ) : route === 'tray-menu' ? (
      <TrayMenuWindow />
    ) : (
      <App />
    )}
  </StrictMode>,
);
