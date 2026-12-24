// Run against the Vite dev server with Playwright, like detached-preview-check.mjs.
import assert from 'node:assert/strict';
const argument = (name, fallback) => {
  const index = process.argv.indexOf(name);
  return index < 0 ? fallback : process.argv[index + 1];
};
const { chromium } = await import(argument('--playwright-module', 'playwright'));
const browser = await chromium.launch();
try {
  const page = await browser.newPage();
  page.setDefaultTimeout(8000);
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await page.clock.install();
  // Set up Tauri before the real entry point reads the native window frame.
  await page.route('**/src/main.tsx', (route) =>
    route.fulfill({
      contentType: 'text/javascript',
      body: `
      import { mockIPC, mockWindows } from '/node_modules/@tauri-apps/api/mocks.js';
      import { emit } from '/node_modules/@tauri-apps/api/event.js';
      window.isTauri = true;
      mockWindows('settings');
      window.__UCLIP_WINDOW_FRAME__ = { mode: 'system', nativeTitlebar: false };
      window.fixture = { emit, polls: 0, ready: 0 };
      mockIPC((cmd) => {
        if (cmd === 'bootstrap') return {
          settings: { theme: 'light', language: 'en', showSearchByDefault: true, revision: '1' },
          platform: { os: 'macos', sessionHint: 'native', capabilities: [] },
        };
        if (cmd === 'window_theme_ready') return ++fixture.ready;
        if (cmd === 'clipboard_status') fixture.polls++;
        throw {code: 'unavailable'};
      }, {shouldMockEvents: true});
      await import('/src/main.tsx?fixture');
    `,
    }),
  );
  const url = argument('--url', 'http://localhost:1420');
  await page.goto(`${url}/?window=settings&page=ai`);
  const active = (id) => page.locator(`[data-settings-page="${id}"][aria-current=page]`).waitFor();
  const session = (value) =>
    page.evaluate((value) => fixture.emit('settings-session', value), value);
  await active('ai');
  await page.waitForFunction(() => fixture.ready > 0 && fixture.polls > 0);
  const initial = await page.evaluate(() => fixture.ready);
  await session('closed');
  await page.locator('.settings-content').waitFor({ state: 'detached' });
  const polls = await page.evaluate(() => fixture.polls);
  await page.clock.runFor(1700);
  assert.equal(await page.evaluate(() => fixture.polls), polls);
  await session('capture');
  await active('capture');
  await page.waitForFunction((count) => fixture.ready > count, initial);
  await page.evaluate(() => fixture.emit('open-ai-settings'));
  await active('ai');

  // A batched close/reopen still needs a fresh form even on the same page.
  await page.evaluate(() => {
    fixture.previous = document.querySelector('.settings-content');
    void fixture.emit('settings-session', 'closed');
    void fixture.emit('settings-session', 'ai');
  });
  await page.waitForFunction(() => !fixture.previous.isConnected);
  await active('ai');
  assert.deepEqual(errors, []);
} finally {
  await browser.close();
}
