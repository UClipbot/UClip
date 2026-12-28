// Browser demo regression; Playwright remains an external test dependency.
import assert from 'node:assert/strict';
const { chromium } = await import(process.argv[2] || 'playwright');
const browser = await chromium.launch({ headless: true });
try {
  const context = await browser.newContext({
    permissions: ['clipboard-read', 'clipboard-write'],
    locale: 'en-US',
  });
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await page.goto('http://127.0.0.1:1420');
  const rows = page.locator('[data-row-main]');
  const waitForFocusedClip = (id) =>
    page.waitForFunction((expectedId) => {
      const active = document.activeElement;
      return (
        active instanceof HTMLElement &&
        active.matches('[data-row-main]') &&
        active.getAttribute('aria-pressed') === 'true' &&
        active.closest('.clip-row')?.getAttribute('data-clip-id') === expectedId &&
        document.querySelectorAll('[data-row-main][aria-pressed=true]').length === 1
      );
    }, id);
  await rows.first().waitFor();
  // Exercise search shortcuts with the search panel initially visible.
  await page.getByTestId('footer-settings').click();
  const showByDefault = page.locator('#show-search-by-default');
  await showByDefault.check();
  await page.keyboard.press('Escape');
  await page.locator('#history-search').waitFor();
  for (const theme of ['light', 'dark']) {
    await page.evaluate((theme) => {
      document.documentElement.dataset.theme = theme;
    }, theme);
    await rows.nth(0).click();
    await rows.nth(1).click({ modifiers: ['ControlOrMeta'] });
    assert.equal(await page.locator('[data-row-main][aria-pressed=true]').count(), 2);
    await rows.nth(1).click({ modifiers: ['ControlOrMeta'] });
    assert.equal(await page.locator('[data-row-main][aria-pressed=true]').count(), 1);
    await rows.nth(3).click({ modifiers: ['Shift'] });
    assert.equal(await page.locator('[data-row-main][aria-pressed=true]').count(), 3);
    await rows.nth(0).click();
    await page.keyboard.press('Shift+ArrowDown');
    assert.equal(await page.locator('[data-row-main][aria-pressed=true]').count(), 2);
    await page.keyboard.press('ControlOrMeta+a');
    assert.equal(
      await page.locator('[data-row-main][aria-pressed=true]').count(),
      await rows.count(),
    );
  }
  const textRows = page.locator('[data-clip-type=text] [data-row-main]');
  await textRows.nth(0).click();
  await textRows.nth(1).click({ modifiers: ['ControlOrMeta'] });
  const expected = await page.locator('.clip-row.selected .clip-excerpt').allTextContents();
  assert.equal(await page.locator('.selection-toolbar').count(), 0);
  await page.keyboard.press('ControlOrMeta+c');
  const copied = (await page.evaluate(() => navigator.clipboard.readText())).replace(/\r\n/g, '\n');
  assert.equal(copied.replace(/\n\s*\n/g, '\n'), expected.join('\n'));
  assert.ok(copied.includes('\n\n'), 'original blank lines are preserved');
  const before = await rows.count();
  const nextAfterBatch = await page
    .locator('.clip-row:not(.selected)')
    .first()
    .getAttribute('data-clip-id');
  await page.keyboard.press('Backspace');
  await page.waitForFunction(
    (before) => document.querySelectorAll('[data-row-main]').length === before - 2,
    before,
  );
  await waitForFocusedClip(nextAfterBatch);
  await page.locator('.toast button').first().click();
  await page.waitForFunction(
    (before) => document.querySelectorAll('[data-row-main]').length === before,
    before,
  );
  await rows.nth(0).click();
  await rows.nth(1).click({ modifiers: ['ControlOrMeta'] });
  // Blank space clears every selected row, and Delete then does nothing.
  await page.locator('.history-scroll').evaluate((element) => element.click());
  assert.equal(await page.locator('.clip-row.selected').count(), 0);
  await page.keyboard.press('Delete');
  await page.keyboard.press('Backspace');
  assert.equal(await rows.count(), before);
  await page.keyboard.press('Space');
  assert.equal(await page.locator('.detail-panel').count(), 0);
  await rows.nth(0).click();
  await page.keyboard.press('Space');
  await page.locator('.detail-panel').waitFor();
  await page.keyboard.press('Escape');
  await page.locator('.detail-panel').waitFor({ state: 'detached' });
  await rows.nth(0).click({ modifiers: ['ControlOrMeta'] });
  assert.equal(await page.locator('.clip-row.selected').count(), 0);
  const search = page.locator('#history-search');
  const toolbar = page.locator('#history-search-panel');
  assert.equal(await toolbar.isVisible(), true);
  await page.keyboard.press('ControlOrMeta+f');
  await toolbar.waitFor({ state: 'hidden' });
  assert.equal(await page.locator('.filter-bar').count(), 0);
  await page.keyboard.press('ControlOrMeta+f');
  await search.waitFor();
  await page.waitForFunction(() => document.activeElement?.id === 'history-search');
  await search.fill('no-such-item-123');
  await rows.first().waitFor({ state: 'detached' });
  assert.equal(await toolbar.getByRole('button', { name: 'Clear search' }).count(), 1);
  await page.keyboard.press('ControlOrMeta+f');
  await toolbar.waitFor({ state: 'hidden' });
  assert.equal(await page.locator('.filter-bar').count(), 0);
  await page.waitForFunction(() => document.activeElement?.matches('.history-scroll'));
  await rows.first().waitFor();
  await page.keyboard.press('ControlOrMeta+f');
  await search.waitFor();
  assert.equal(await search.inputValue(), '');
  // Ctrl+C in the search field retains the browser's normal text-copy behavior.
  await page.locator('#history-search').fill('search text');
  await page.locator('#history-search').selectText();
  await page.keyboard.press('ControlOrMeta+c');
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), 'search text');
  await page.locator('#history-search').fill('');
  await rows.first().waitFor();
  // Editing in search never deletes the selected list item.
  await rows.first().click();
  await search.focus();
  await page.keyboard.press('Backspace');
  await page.keyboard.press('Delete');
  assert.equal(await rows.count(), before);
  assert.equal(await page.locator('.clip-row.selected').count(), 1);
  await search.fill('abc');
  await page.keyboard.press('Backspace');
  await page.keyboard.press('Home');
  await page.keyboard.press('Delete');
  assert.equal(await search.inputValue(), 'b');
  await search.fill('');
  await page.waitForFunction(
    (before) => document.querySelectorAll('[data-row-main]').length === before,
    before,
  );
  await textRows.nth(0).click();
  await textRows.nth(1).click({ modifiers: ['ControlOrMeta'] });
  await textRows.nth(0).click({ button: 'right' });
  assert.equal(await page.locator('.clip-row.selected').count(), 2);
  assert.equal(await page.getByTestId('copy-history-item').count(), 1);
  assert.equal(await page.getByTestId('toggle-pin').count(), 0);
  await page.getByTestId('delete-history-item').click();
  await page.waitForFunction(
    (before) => document.querySelectorAll('[data-row-main]').length === before - 2,
    before,
  );
  await waitForFocusedClip(nextAfterBatch);
  await page.locator('.toast button').first().click();
  await page.waitForFunction(
    (before) => document.querySelectorAll('[data-row-main]').length === before,
    before,
  );
  // Consecutive presses follow the original neighbours, including the Shift-selection anchor.
  const clipIds = await page
    .locator('.clip-row')
    .evaluateAll((nodes) => nodes.map((node) => node.dataset.clipId));
  await rows.nth(1).click();
  for (const [key, id] of [
    ['Delete', clipIds[2]],
    ['Backspace', clipIds[3]],
  ]) {
    await page.keyboard.press(key);
    await waitForFocusedClip(id);
  }
  await page.keyboard.press('Shift+ArrowDown');
  assert.equal(await page.locator('[data-row-main][aria-pressed=true]').count(), 2);
  await rows.last().click({ position: { x: 40, y: 20 } });
  await page.keyboard.press('Delete');
  await waitForFocusedClip(clipIds.at(-2));
  // Settle the jump from the last row before opening a menu, which dismisses on scroll.
  await rows.first().scrollIntoViewIfNeeded();
  await rows.first().click({ button: 'right' });
  await page.getByTestId('view-history-item').waitFor();
  assert.equal(await page.getByTestId('delete-history-item').count(), 0);
  await page.getByTestId('view-history-item').press('Escape');
  await page.getByRole('menu').waitFor({ state: 'detached' });
  await page.locator('.clip-row .row-delete').first().click();
  await waitForFocusedClip(clipIds[3]);
  assert.equal(await rows.count(), before - 4);
  await search.fill('brand-assets.zip');
  await page.waitForFunction(() => document.querySelectorAll('[data-row-main]').length === 1);
  await rows.first().click();
  await page.keyboard.press('Delete');
  await rows.first().waitFor({ state: 'detached' });
  await page.waitForFunction(() => document.activeElement?.matches('.history-scroll'));
  await search.fill('');
  await rows.first().waitFor();
  await rows.nth(0).click();
  await rows.nth(1).click({ modifiers: ['ControlOrMeta'] });
  await page.locator('#history-search').fill('no-such-item-123');
  await page.waitForFunction(() => !document.querySelector('.clip-row.selected'));
  await page.getByTestId('footer-settings').click();
  assert.equal(await showByDefault.isChecked(), true);
  await showByDefault.uncheck();
  await page.reload();
  await rows.first().waitFor();
  assert.equal(await toolbar.isVisible(), false);
  await page.locator('.search-toggle').click();
  await toolbar.waitFor();
  await page.reload();
  await rows.first().waitFor();
  assert.equal(await toolbar.isVisible(), false);
  await page.getByTestId('footer-settings').click();
  await showByDefault.check();
  await page.reload();
  await toolbar.waitFor();
  assert.deepEqual(errors, []);
  console.log(
    'PASS multi-selection: light/dark, toggle/range/arrows/select-all, merged copy shortcut, consecutive Delete/Backspace/focus/undo, minimal context menu, blank deselection, native input copy, query reset',
  );
} finally {
  await browser.close();
}
