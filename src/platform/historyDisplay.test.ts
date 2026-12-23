import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { afterEach, describe, expect, test } from 'vitest';
import type { Clip } from '../demo/clips';
import { setLocale } from '../i18n';
import { ClipMenuActions } from '../components/ClipMenuActions';
import { ClipRowActions } from '../components/ClipRowActions';
import { HistoryDisplaySettings } from '../components/HistoryDisplaySettings';
import { HoverPluginButtons } from '../components/HoverPluginButtons';
import {
  clipMenuActionsVisibility,
  inlineRowActions,
  menuPluginActionsForClip,
  parseHistoryDisplay,
  type HistoryDisplay,
} from './historyDisplay';
import type { PluginInfo } from './plugins';

afterEach(() => setLocale('en'));

const textClip: Clip = {
  id: 'clip-1',
  type: 'text',
  title: 'Hello',
  content: 'hello world',
  source: 'Editor',
  time: '10:00',
  day: 'Today',
  collection: 'work',
  pinned: false,
  revision: 'rev-1',
};

function makePlugin(overrides: Partial<PluginInfo> & { id: string }): PluginInfo {
  const { id, ...rest } = overrides;
  return {
    bundled: false,
    installed: true,
    enabled: true,
    digest: `sha256:${id}`,
    update: null,
    itemShortcut: null,
    screenShortcut: null,
    screenAvailable: false,
    manifest: {
      apiVersion: 1,
      id,
      author: 'test',
      name: { en: id, zh: id },
      version: '1.0.0',
      description: { en: id, zh: id },
      input: 'text',
      actions: [{ id: 'first', name: { en: 'First', zh: '第一' }, output: 'text' }],
    },
    ...rest,
  };
}

describe('inline row action preferences and menu deduplication', () => {
  const defaults = parseHistoryDisplay(null);

  test('defaults keep all four inline actions visible and honor independent toggles', () => {
    expect(inlineRowActions(defaults)).toEqual({
      copy: true,
      pin: true,
      delete: true,
      more: true,
      count: 4,
    });
    expect(inlineRowActions(defaults, { deleted: true })).toEqual({
      copy: false,
      pin: false,
      delete: true,
      more: true,
      count: 2,
    });
    expect(inlineRowActions(defaults, { multi: true })).toEqual({
      copy: false,
      pin: false,
      delete: false,
      more: true,
      count: 1,
    });

    const allHidden: HistoryDisplay = {
      ...defaults,
      inlineCopy: false,
      inlinePin: false,
      inlineDelete: false,
      inlineMore: false,
    };
    expect(inlineRowActions(allHidden)).toEqual({
      copy: false,
      pin: false,
      delete: false,
      more: false,
      count: 0,
    });
  });

  test('row menus omit actions already shown inline and expose hidden ones', () => {
    expect(clipMenuActionsVisibility(defaults, { fromRow: true, hasOtherItems: true })).toEqual({
      copy: false,
      pin: false,
      delete: false,
    });

    const onlyCopyHidden: HistoryDisplay = { ...defaults, inlineCopy: false };
    expect(
      clipMenuActionsVisibility(onlyCopyHidden, { fromRow: true, hasOtherItems: true }),
    ).toEqual({
      copy: true,
      pin: false,
      delete: false,
    });

    const onlyPinAndDeleteHidden: HistoryDisplay = {
      ...defaults,
      inlinePin: false,
      inlineDelete: false,
    };
    expect(
      clipMenuActionsVisibility(onlyPinAndDeleteHidden, { fromRow: true, hasOtherItems: true }),
    ).toEqual({
      copy: false,
      pin: true,
      delete: true,
    });
  });

  test('preserves multi-select batch actions, trash restore, non-inline menus, and non-empty menus', () => {
    // Multi-select keeps batch copy & delete even when inline buttons are enabled.
    expect(
      clipMenuActionsVisibility(defaults, { multi: true, fromRow: true, hasOtherItems: true }),
    ).toEqual({
      copy: true,
      pin: false,
      delete: true,
    });
    // Multi-select in trash keeps batch restore.
    expect(
      clipMenuActionsVisibility(defaults, {
        deleted: true,
        multi: true,
        fromRow: true,
        hasOtherItems: true,
      }),
    ).toEqual({
      copy: false,
      pin: false,
      delete: true,
    });
    // Single native trash row has inline restore and permanent delete in menu.
    expect(
      clipMenuActionsVisibility(defaults, {
        deleted: true,
        fromRow: true,
        hasOtherItems: true,
      }),
    ).toEqual({
      copy: false,
      pin: false,
      delete: false,
    });
    // Single trash row with no other menu items (e.g. browser demo) keeps restore so menu is never empty.
    expect(
      clipMenuActionsVisibility(defaults, {
        deleted: true,
        fromRow: true,
        hasOtherItems: false,
      }),
    ).toEqual({
      copy: false,
      pin: false,
      delete: true,
    });
    // Hiding inline delete/restore exposes restore in the trash row menu.
    expect(
      clipMenuActionsVisibility(
        { ...defaults, inlineDelete: false },
        { deleted: true, fromRow: true, hasOtherItems: true },
      ),
    ).toEqual({
      copy: false,
      pin: false,
      delete: true,
    });
    // Non-inline menu (Detail panel) never suppresses copy, pin, or delete/restore.
    expect(clipMenuActionsVisibility(defaults, { fromRow: false })).toEqual({
      copy: true,
      pin: true,
      delete: true,
    });
    expect(clipMenuActionsVisibility(defaults, { deleted: true, fromRow: false })).toEqual({
      copy: false,
      pin: false,
      delete: true,
    });
  });

  test('hover plugin deduplication removes only the exact available hover action and keeps sibling actions', () => {
    const multiActionPlugin = makePlugin({
      id: 'app.example.multi',
      manifest: {
        apiVersion: 2,
        id: 'app.example.multi',
        author: 'test',
        name: { en: 'Multi', zh: '多动作' },
        version: '1.0.0',
        description: { en: 'Multi', zh: '多动作' },
        input: 'item',
        actions: [
          { id: 'img-only', name: { en: 'Image', zh: '图片' }, input: 'image', output: 'image' },
          { id: 'fmt', name: { en: 'Format', zh: '格式化' }, input: 'text', output: 'text' },
          { id: 'minify', name: { en: 'Minify', zh: '压缩' }, input: 'text', output: 'text' },
        ],
      },
    });
    const otherPlugin = makePlugin({ id: 'app.example.other' });
    const plugins = [multiActionPlugin, otherPlugin];

    // On a text clip, hover uses the first compatible action (`fmt`), so menu keeps `minify` and `otherPlugin`.
    const deduped = menuPluginActionsForClip(plugins, [multiActionPlugin], textClip, {
      deduplicateHover: true,
    });
    expect(deduped.map(({ plugin, action }) => `${plugin.manifest.id}:${action.id}`)).toEqual([
      'app.example.multi:minify',
      'app.example.other:first',
    ]);

    // Non-inline menu keeps all compatible actions.
    const full = menuPluginActionsForClip(plugins, [multiActionPlugin], textClip, {
      deduplicateHover: false,
    });
    expect(full.map(({ plugin, action }) => `${plugin.manifest.id}:${action.id}`)).toEqual([
      'app.example.multi:fmt',
      'app.example.multi:minify',
      'app.example.other:first',
    ]);
  });

  test('transform-choice hover plugin leaves no phantom non-primary menu entries behind', () => {
    const colorPlugin = makePlugin({
      id: 'app.uclip.color',
      bundled: true,
      manifest: {
        apiVersion: 1,
        id: 'app.uclip.color',
        author: 'uclip',
        name: { en: 'Color', zh: '颜色' },
        version: '1.0.0',
        description: { en: 'Color', zh: '颜色' },
        input: 'text',
        actions: [
          { id: 'hex', name: { en: 'HEX', zh: 'HEX' }, output: 'text' },
          { id: 'rgb', name: { en: 'RGB', zh: 'RGB' }, output: 'text' },
          { id: 'hsl', name: { en: 'HSL', zh: 'HSL' }, output: 'text' },
        ],
      },
    });

    expect(
      menuPluginActionsForClip([colorPlugin], [], textClip, { deduplicateHover: true }).map(
        ({ action }) => action.id,
      ),
    ).toEqual(['hex']);

    expect(
      menuPluginActionsForClip([colorPlugin], [colorPlugin], textClip, { deduplicateHover: true }),
    ).toEqual([]);
  });

  test('official translate plugin merges into a single menu action and hover button while spoofed packages do not', () => {
    const translatePlugin = makePlugin({
      id: 'app.uclip.translate',
      bundled: true,
      translationAvailable: true,
      manifest: {
        apiVersion: 1,
        id: 'app.uclip.translate',
        author: 'UClip',
        name: { en: 'Translate', zh: '翻译' },
        version: '1.0.0',
        description: { en: 'Translate', zh: '翻译' },
        input: 'text',
        actions: [
          { id: 'auto', name: { en: 'Chinese ⇄ English', zh: '中英互译' }, output: 'text' },
          { id: 'zh', name: { en: 'Simplified Chinese', zh: '简体中文' }, output: 'text' },
          { id: 'en', name: { en: 'English', zh: '英语' }, output: 'text' },
        ],
      },
    });
    const spoofedTranslate: PluginInfo = {
      ...translatePlugin,
      translationAvailable: false,
      bundled: false,
    };

    expect(
      menuPluginActionsForClip([translatePlugin], [], textClip, { deduplicateHover: true }).map(
        ({ plugin, action }) => `${plugin.manifest.id}:${action.id}`,
      ),
    ).toEqual(['app.uclip.translate:auto']);
    expect(
      menuPluginActionsForClip([translatePlugin], [translatePlugin], textClip, {
        deduplicateHover: true,
      }),
    ).toEqual([]);

    setLocale('en');
    const hoverHtml = renderToStaticMarkup(
      createElement(HoverPluginButtons, {
        clip: textClip,
        plugins: [translatePlugin],
        locale: 'en',
        run: () => {},
      }),
    );
    expect(hoverHtml).toContain('data-testid="hover-plugin-app.uclip.translate"');
    expect(hoverHtml).toContain('Translate…');

    // A spoofed package is never collapsed as an official transform choice.
    expect(
      menuPluginActionsForClip([spoofedTranslate], [], textClip, { deduplicateHover: true }).map(
        ({ action }) => action.id,
      ),
    ).toEqual(['auto', 'zh', 'en']);
  });

  test('ClipRowActions and ClipMenuActions render cleanly without empty containers or stray separators', () => {
    const noop = () => {};
    const hiddenRow = renderToStaticMarkup(
      createElement(ClipRowActions, {
        pinned: false,
        expanded: false,
        label: 'More',
        showCopy: false,
        showPin: false,
        showDelete: false,
        showMore: false,
        onCopy: noop,
        onPin: noop,
        onDelete: noop,
        onMore: noop,
      }),
    );
    expect(hiddenRow).toBe('');

    const multiWithoutMore = renderToStaticMarkup(
      createElement(ClipRowActions, {
        pinned: false,
        expanded: false,
        label: 'More',
        singleDisabled: true,
        showCopy: true,
        showPin: true,
        showDelete: true,
        showMore: false,
        onCopy: noop,
        onPin: noop,
        onDelete: noop,
        onMore: noop,
      }),
    );
    expect(multiWithoutMore).toBe('');

    const dedupedMenu = renderToStaticMarkup(
      createElement(ClipMenuActions, {
        pinned: false,
        disabled: false,
        showCopy: false,
        showPin: false,
        showDelete: false,
        onCopy: noop,
        onPin: noop,
        onDetail: noop,
        onDelete: noop,
      }),
    );
    expect(dedupedMenu).toContain('data-testid="view-history-item"');
    expect(dedupedMenu).not.toContain('data-testid="copy-history-item"');
    expect(dedupedMenu).not.toContain('data-testid="toggle-pin"');
    expect(dedupedMenu).not.toContain('data-testid="delete-history-item"');
    expect(dedupedMenu).not.toContain('menu-separator');

    const fullMenu = renderToStaticMarkup(
      createElement(ClipMenuActions, {
        pinned: false,
        disabled: false,
        showCopy: true,
        showPin: true,
        showDelete: true,
        onCopy: noop,
        onPin: noop,
        onDetail: noop,
        onDelete: noop,
      }),
    );
    expect(fullMenu).toContain('data-testid="copy-history-item"');
    expect(fullMenu).toContain('data-testid="toggle-pin"');
    expect(fullMenu).toContain('data-testid="delete-history-item"');
    expect(fullMenu.match(/menu-separator/g)?.length).toBe(2);
  });

  test('HistoryDisplaySettings renders independent inline button toggles in English and Chinese', () => {
    const preferences = { display: defaults, change: () => {}, saveFailed: false };
    setLocale('en');
    const enHtml = renderToStaticMarkup(
      createElement(HistoryDisplaySettings, {
        preferences,
        plugins: [],
        locale: 'en',
        native: true,
      }),
    );
    expect(enHtml).toContain('id="inlineCopy"');
    expect(enHtml).toContain('id="inlinePin"');
    expect(enHtml).toContain('id="inlineDelete"');
    expect(enHtml).toContain('id="inlineMore"');
    expect(enHtml).toContain('Show inline copy button');

    setLocale('zh-CN');
    const zhHtml = renderToStaticMarkup(
      createElement(HistoryDisplaySettings, {
        preferences,
        plugins: [],
        locale: 'zh-CN',
        native: true,
      }),
    );
    expect(zhHtml).toContain('显示行内复制按钮');
    expect(zhHtml).toContain('显示行内置顶按钮');
    expect(zhHtml).toContain('显示行内删除/恢复按钮');
    expect(zhHtml).toContain('显示行内更多按钮');
  });
});
