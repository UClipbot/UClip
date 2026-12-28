"""Global shortcut, native focus and clipboard checks on the isolated X11 display."""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import time
import uuid
from clipboard_native_check import Client


def viewport(execute):
    return execute('return [innerWidth, innerHeight]')


def drag_resize(execute, wait, xdo, window, *, horizontal_only=False):
    # Tiling and smart placement can leave the grip against the screen edge.
    xdo('windowmove', '--sync', window, '48', '32')
    old = viewport(execute)
    selector = '[data-resize="East"]' if horizontal_only else '.window-resize-grip'
    grip = wait(lambda: execute("""const el = document.querySelector(arguments[0]);
      if (!el) return null;
      const rect = el.getBoundingClientRect();
      return {x: rect.left + rect.width / 2, y: rect.top + rect.height / 2, cursor: getComputedStyle(el).cursor,
              scale: devicePixelRatio};""", [selector]), 'resize grip rendered')
    assert grip['cursor'] == ('ew-resize' if horizontal_only else 'nwse-resize'), grip
    xdo('mousemove', '--window', window, str(round(grip['x'] * grip['scale'])),
        str(round(grip['y'] * grip['scale'])))
    xdo('mousedown', '1')
    try:
        time.sleep(0.15)
        xdo('mousemove_relative', '--', '75', '45')
        time.sleep(0.15)
        if horizontal_only:
            assert viewport(execute)[1] == old[1], 'height changed during horizontal drag'
    finally:
        xdo('mouseup', '1')
    def resized():
        width, height = viewport(execute)
        return width > old[0] + 20 and (height == old[1] if horizontal_only else height > old[1] + 15)
    wait(resized, 'native horizontal resize' if horizontal_only else 'native corner resize')
    return viewport(execute)


def run(invoke, invoke_current, execute, click, close_settings, switch_window, wait, env, directory, log):
    assert env.get('UCLIP_FIXTURE_DISPLAY') == '1'
    assert os.environ.get('DISPLAY') == env['DISPLAY']
    source = None
    receiver_path = Path(directory) / 'quick-paste-result.json'
    receiver = subprocess.Popen(
        ['/usr/bin/python3', 'scripts/paste-receiver.py', str(receiver_path)],
        env=env, stdout=log, stderr=log,
    )

    def xdo(*args):
        if args == ('getactivewindow',):
            # The active-window property is briefly unset during an X11 focus handoff.
            result = subprocess.run(['xdotool', *args], env=env, capture_output=True, text=True)
            if result.returncode:
                raise RuntimeError(result.stderr.strip())
            return result.stdout.strip()
        return subprocess.check_output(['xdotool', *args], env=env, text=True).strip()

    def find_window(title):
        result = subprocess.run(['xdotool', 'search', '--onlyvisible', '--name', title],
                                env=env, capture_output=True, text=True)
        return result.stdout.strip().splitlines() if result.returncode == 0 else []

    def action(command, **args):
        result = invoke(command, args)
        assert result['ok'], result
        return result['value']

    def set_quick(binding, pinned=False, item_count=None):
        prefs = action('quick_paste_settings')['preferences']
        return invoke('update_quick_paste_settings', {
            'request': {
                'shortcut': binding,
                'includePinned': pinned,
                'itemCount': prefs['itemCount'] if item_count is None else item_count,
                'expectedRevision': prefs['revision'],
            }
        })

    def popup(chord, count=5, at_edge=True):
        xdo('windowactivate', '--sync', target)
        width, height = map(int, xdo('getdisplaygeometry').split())
        xdo('mousemove', str(width - 24 if at_edge else 160), str(height - 24 if at_edge else 100))
        if isinstance(chord, str):
            xdo('key', chord)
        else:
            xdo('keydown', *chord)
            time.sleep(0.65)
            xdo('keyup', chord[-1])
        wait(lambda: xdo('getactivewindow') != target, 'window manager moved focus to quick paste', timeout=4)
        switch_window('quick-paste')
        wait(lambda: execute('return document.hasFocus() && document.querySelectorAll(".quick-panel-list [data-quick-slot]").length === arguments[0]', [count]),
             'focused quick panel and stable slots')
        window = xdo('getactivewindow')
        geometry = subprocess.check_output(['xwininfo', '-id', window], env=env, text=True)
        def value(label):
            return int(next(line for line in geometry.splitlines() if label in line).split(':')[-1])
        assert 0 <= value('Absolute upper-left X:') <= width - value('Width:'), geometry
        assert 0 <= value('Absolute upper-left Y:') <= height - value('Height:'), geometry
        return window

    def main_focused():
        wait(lambda: xdo('getactivewindow') == main_xid, 'window manager focused main')
        switch_window('main')
        wait(lambda: execute('return document.hasFocus()'), 'full main window focused')

    def click_panel(selector, button='1'):
        # WebDriver can lose its response when the action hides the focused WebView.
        point = execute('''const el = document.querySelector(arguments[0]);
            el.scrollIntoView({block: 'nearest'});
            const r = el.getBoundingClientRect();
            return [r.x + r.width / 2, r.y + r.height / 2].map(n => Math.round(n * devicePixelRatio));''',
                        [selector])
        xdo('mousemove', '--window', xdo('getactivewindow'), *map(str, point), 'click', button)

    def open_item_menu(selector):
        click_panel(selector, '3')
        wait(lambda: execute('return !!document.querySelector(".action-menu [data-testid=edit-note]")'),
             'record context menu')
        return execute('return [...document.querySelectorAll(".action-menu button")].map(b=>b.textContent.trim())')

    try:
        main_xid = wait(lambda: find_window('^UClip$'), 'main X11 window')[0]
        target = wait(lambda: find_window('^UClip native fixture receiver$'), 'external paste fixture')[0]
        main_binding = action('desktop_status')['preferences']['shortcut']
        restored_main_binding = 'Control+Shift+V'
        initial = action('quick_paste_settings')
        assert initial['preferences']['shortcut'] is None
        assert not initial['preferences']['includePinned']
        denied_resize = invoke('resize_auxiliary_corner')
        assert not denied_resize['ok'] and 'not allowed' in str(denied_resize['error']), denied_resize
        denied_recording = invoke('set_global_shortcut_recording', {'token': 1, 'recording': True})
        assert not denied_recording['ok'] and 'not allowed' in str(denied_recording['error']), denied_recording
        assert not set_quick(main_binding)['ok']
        # Exercise the actual settings form, including disabled-by-default and separate binding.
        xdo('windowactivate', '--sync', main_xid)
        main_focused()
        click('[data-testid="footer-settings"]')
        wait(lambda: execute('return document.hasFocus()'), 'settings window focused')
        settings_size = drag_resize(execute, wait, xdo, xdo('getactivewindow'))
        xdo('windowsize', xdo('getactivewindow'), '700', '560')
        wait(lambda: viewport(execute) != settings_size, 'programmatic settings resize')
        close_settings()
        click('[data-testid="footer-settings"]')
        wait(lambda: viewport(execute) == settings_size, 'settings size restored on reopen')
        click('[data-settings-page="desktop"]')
        assert execute('return !document.querySelector("#main-window-shortcut").getClientRects().length && !document.querySelector("#quick-paste-shortcut").getClientRects().length')
        pinned_control = '#quick-paste-include-pinned'
        wait(lambda: execute('return document.querySelector(arguments[0]).matches(":enabled")', [pinned_control]), 'Quick Paste preferences loaded')
        click(pinned_control)
        wait(lambda: invoke_current('quick_paste_settings')['value']['preferences']['includePinned'], 'pinned option saved from Desktop')

        click('[data-settings-page="keyboard"]')
        assert execute('return ["global-shortcuts-heading", "window-shortcuts-heading"].every(id => document.getElementById(id)?.getClientRects().length) && !document.querySelector("#quick-paste-include-pinned").getClientRects().length')
        main_recorder = '#main-window-shortcut'
        quick_recorder = '#quick-paste-shortcut'
        main_save = 'form:has(#main-window-shortcut) [type=submit]'
        quick_save = 'form:has(#quick-paste-shortcut) [type=submit]'
        quick_clear = 'form:has(#quick-paste-shortcut) button:not(#quick-paste-shortcut)[type=button]'
        settings_xid = xdo('getactivewindow')

        def begin(selector):
            wait(lambda: execute('return document.querySelector(arguments[0]).matches(":enabled")', [selector]),
                 'shortcut recorder ready')
            click(selector)
            wait(lambda: execute('return document.activeElement?.matches(arguments[0]) && document.activeElement.getAttribute("aria-pressed") === "true"', [selector]),
                 'focused shortcut recorder')

        def binding_is(selector, label):
            return execute('return document.querySelector(arguments[0]).textContent === arguments[1]', [selector, label])

        def record(selector, keys, label):
            begin(selector)
            xdo('key', '--clearmodifiers', keys)
            wait(lambda: binding_is(selector, label), f'recorded {label}')
            assert xdo('getactivewindow') == settings_xid

        assert binding_is(main_recorder, 'Ctrl + Shift + V')
        assert binding_is(quick_recorder, '未设置')
        begin(main_recorder)
        xdo('key', 'Control_L')
        assert binding_is(main_recorder, '请按键…')
        xdo('key', 'j')
        wait(lambda: execute('return document.querySelector("#main-window-shortcut-feedback").textContent.includes("请按住")'), 'unmodified key rejected')
        xdo('key', 'Escape')
        wait(lambda: binding_is(main_recorder, 'Ctrl + Shift + V'), 'Escape cancelled and left Settings open')
        assert execute('return document.querySelector(arguments[0]).disabled', [main_save])

        begin(main_recorder)
        xdo('key', 'Tab')
        wait(lambda: binding_is(main_recorder, 'Ctrl + Shift + V'), 'Tab moved focus and cancelled')
        assert execute('return !document.activeElement.matches(arguments[0])', [main_recorder])

        begin(main_recorder)
        xdo('windowactivate', '--sync', target)
        wait(lambda: binding_is(main_recorder, 'Ctrl + Shift + V'), 'external focus cancelled recording')
        xdo('windowactivate', '--sync', settings_xid)
        wait(lambda: execute('return document.hasFocus()'), 'settings refocused after leaving recorder')

        record(main_recorder, 'ctrl+alt+j', 'Ctrl + Alt + J')
        assert invoke_current('desktop_status')['value']['preferences']['shortcut'] == main_binding
        click(main_save)
        wait(lambda: invoke_current('desktop_status')['value']['preferences']['shortcut'] == 'Control+Alt+J', 'main global binding saved from Shortcuts')
        record(quick_recorder, 'ctrl+alt+j', 'Ctrl + Alt + J')
        click(quick_save)
        wait(lambda: execute('return document.querySelector("#quick-paste-shortcut").form.querySelector("[role=status]").textContent.includes("系统保留")'), 'shared global shortcut rejected in UI')
        assert invoke_current('quick_paste_settings')['value']['preferences']['shortcut'] is None
        record(quick_recorder, 'ctrl+alt+v', 'Ctrl + Alt + V')
        click(quick_save)
        saved = wait(lambda: (value := invoke_current('quick_paste_settings')['value'])['available'] and value, 'Quick Paste global binding saved from Shortcuts')
        assert saved['preferences']['includePinned']
        click(quick_clear)
        assert binding_is(quick_recorder, '未设置')
        assert invoke_current('quick_paste_settings')['value']['available']
        click(quick_save)
        wait(lambda: not invoke_current('quick_paste_settings')['value']['available'], 'cleared Quick Paste binding')
        assert binding_is(quick_recorder, '未设置')
        record(quick_recorder, 'ctrl+alt+v', 'Ctrl + Alt + V')
        click(quick_save)
        wait(lambda: invoke_current('quick_paste_settings')['value']['available'], 're-registered Quick Paste binding')

        record(main_recorder, 'ctrl+alt+v', 'Ctrl + Alt + V')
        click(main_save)
        wait(lambda: execute('return document.querySelector("#main-window-shortcut-feedback").textContent.includes("系统保留")'), 'Quick Paste conflict rejected for main binding')
        record(main_recorder, 'ctrl+shift+v', 'Ctrl + Shift + V')
        click(main_save)
        wait(lambda: invoke_current('desktop_status')['value']['preferences']['shortcut'] == restored_main_binding, 'original main combination restored')

        copy_keys = '[aria-label="\u4fee\u6539\u56de\u7c98\u6216\u590d\u5236\u5feb\u6377\u952e"]'
        click(copy_keys)
        wait(lambda: execute('return document.activeElement?.matches(arguments[0]) && document.activeElement.getAttribute("aria-pressed") === "true"', [copy_keys]), 'window shortcut recording started')
        xdo('key', '--clearmodifiers', 'ctrl+Return')
        click('[data-testid="save-window-keys"]')
        wait(lambda: invoke_current('desktop_status')['value']['keyboard']['bindings']['copy']['primary'], 'window binding saved on the same page')

        click('[data-settings-page="desktop"]')
        click(pinned_control)
        prefs = wait(lambda: (p := invoke_current('quick_paste_settings')['value']['preferences']) and not p['includePinned'] and p, 'pinned option cleared from Desktop')
        assert prefs['shortcut'] == saved['preferences']['shortcut']
        print('PASS shortcut recording: both global bindings, Escape and Tab, conflicting registered keys, Quick Paste clear, window binding and separate pinned option', flush=True)
        close_settings()
        switch_window('main')
        action('create_text', text='前文' * 180 + '🦀 Needle.42 结束')
        page_ids = [action('create_text', text=f'page fixture {number:02d}') for number in range(62)]
        older_text = 'quick older 1'
        action('create_text', text=older_text)
        for number in range(2):
            action('create_text', text=f'older quick fixture {number}')
        ids = [action('create_text', text=f'quick sample {number}') for number in range(6)]
        pinned = action('create_text', text='quick pinned')
        action('change_clip_pin', request={'id': pinned, 'expectedRevision': '0', 'pinned': True})

        layout = """const list = document.querySelector('.quick-panel-list');
          const row = list?.querySelector('button')?.getBoundingClientRect();
          const footer = document.querySelector('.quick-panel-footer')?.getBoundingClientRect();
          if (!row || !footer) return null;
          const box = list.getBoundingClientRect();
          const edge = document.querySelector('[data-resize="East"]')?.getBoundingClientRect();
          return {left: box.left, right: innerWidth - box.right, top: box.top,
                  resizeGap: edge ? edge.left - box.right : null,
                  firstTop: row.top, firstBottom: row.bottom, bottom: box.bottom,
                  gap: footer.top - box.bottom, overflow: list.scrollHeight - list.clientHeight};"""
        heights = []
        for count in [3, 9]:
            assert set_quick('Control+Alt+V', item_count=count)['ok']
            popup('ctrl+alt+v', count=count)
            wait(lambda: (box := execute(layout)) and box['overflow'] == 0 and box['gap'] <= 9,
                 f'automatic layout fits {count} rows')
            heights.append(viewport(execute)[1])
            xdo('key', 'Escape')
            wait(lambda: xdo('getactivewindow') == target, 'closed compact quick panel')
            switch_window('main')
        assert heights[1] > heights[0] + 6 * 40, heights

        assert set_quick('Control+Alt+V', item_count=5)['ok']
        panel = popup('ctrl+alt+v', at_edge=False)
        assert viewport(execute)[0] >= 520, viewport(execute)
        compact = wait(lambda: (box := execute(layout)) and box['overflow'] == 0
                       and box['gap'] <= 9 and viewport(execute)[1] < 480 and box,
                       'compact five-row automatic layout')
        assert 0 <= compact['right'] <= 16 and 0 <= compact['left'] < 12, compact
        assert 0 <= compact['resizeGap'] <= 2, compact
        assert compact['firstTop'] >= compact['top'], compact
        full_height = viewport(execute)[1]
        # Drag from the title, then use the same session for the menu and search checks.
        def position():
            props = dict(line.split('=', 1) for line in xdo('getwindowgeometry', '--shell', panel).splitlines())
            return int(props['X']), int(props['Y'])
        start_x, start_y = position()
        title = execute('''const r = document.querySelector(".quick-panel-title").getBoundingClientRect();
            return [r.left + r.width/2, r.top + r.height/2].map(v => Math.round(v * devicePixelRatio));''')
        xdo('mousemove', '--window', panel, *map(str, title))
        xdo('mousedown', '1')
        try:
            time.sleep(0.15)
            xdo('mousemove_relative', '--', '52', '34')
        finally:
            xdo('mouseup', '1')
        wait(lambda: (p := position())[0] > start_x + 20 and p[1] > start_y + 10,
             'dragging the Quick Paste title moves the window')
        assert xdo('getactivewindow') == panel and viewport(execute)[1] == full_height
        assert execute('''
            const text = document.querySelector(".quick-panel-list .quick-panel-text");
            const menu = new MouseEvent("contextmenu", {bubbles: true, cancelable: true});
            return getComputedStyle(text).webkitUserSelect === "none" && !text.dispatchEvent(menu);
        ''')
        wait(lambda: execute('return !!document.querySelector(".action-menu")'), 'custom context menu opened')
        xdo('key', 'Escape')
        wait(lambda: execute('return !document.querySelector(".action-menu") && document.hasFocus()'),
             'Escape only closed the context menu')
        xdo('key', 'ctrl+f')
        wait(lambda: execute('return document.activeElement?.matches("#quick-paste-search input")'),
             'automatic layout search focused')
        wait(lambda: (box := execute(layout)) and box['overflow'] > 0 and viewport(execute)[1] == full_height,
             'empty search browses all history within the compact window')
        assert execute('return document.querySelector(".quick-panel-list .quick-panel-text").textContent') == 'quick pinned'
        # A pending search briefly has no rows. It must not collapse the native window.
        execute('''window.quickHeights = [innerHeight];
            window.recordQuickHeight = () => window.quickHeights.push(innerHeight);
            window.addEventListener("resize", window.recordQuickHeight);''')
        xdo('type', 'quick sample 5')
        wait(lambda: execute('return document.querySelectorAll(".quick-panel-list [data-quick-slot]").length === 1')
             and viewport(execute)[1] == full_height and execute(layout)['overflow'] == 0,
             'single search result keeps the window height')
        search_heights = execute('''window.removeEventListener("resize", window.recordQuickHeight);
            return [...window.quickHeights, innerHeight];''')
        assert set(search_heights) == {full_height}, search_heights
        xdo('key', 'Escape')
        wait(lambda: viewport(execute)[1] == full_height, 'collapsed search restores compact height')
        xdo('key', 'ctrl+f')
        wait(lambda: execute('return document.activeElement?.matches("#quick-paste-search input")'), 'page search focused')
        xdo('type', 'page fixture')
        wait(lambda: execute('return document.querySelector(".quick-panel-list .quick-panel-text")?.textContent === "page fixture 61"'),
             'filtered first page')
        def scroll_page():
            return execute("""const list = document.querySelector('.quick-panel-list');
                list.scrollTop = list.scrollHeight;
                return list.querySelector('[data-quick-slot="61"] ~ .quick-panel-card-main .quick-panel-text')?.textContent === 'page fixture 00';""")
        # A write between pages must not splice the old snapshot into the new one.
        action('update_clip_note', request={'id': page_ids[0], 'expectedRevision': '0', 'note': 'page note'})
        scroll_page()
        wait(lambda: execute('return !!document.querySelector(".quick-panel-status button")'),
             'history changed while paging')
        assert execute('return document.querySelector(".quick-panel-list").scrollTop > 0')
        click_panel('.quick-panel-status button')
        wait(lambda: execute("""const list = document.querySelector('.quick-panel-list');
            return list.scrollTop === 0 && list.querySelector('.quick-panel-text')?.textContent === 'page fixture 61' &&
                !document.querySelector('.quick-panel-status button');"""), 'refresh shows the new first page')
        wait(scroll_page, 'last result beyond page one')
        assert viewport(execute)[1] == full_height
        labels = open_item_menu('.quick-panel-list button[data-quick-slot="61"]')
        assert execute("""return !!document.querySelector('.action-menu [data-testid=edit-clip]') &&
            !!document.querySelector('.action-menu [data-testid=move-to-collection]')"""), labels
        click_panel('.action-menu [data-testid=edit-clip]')
        main_focused()
        wait(lambda: execute('return document.querySelector(".clip-editor .cm-content")?.textContent === "page fixture 00"'),
             'menu edits exact off-page search result')
        xdo('key','Escape')
        wait(lambda: execute('return !document.querySelector(".clip-editor")'), 'closed search editor')
        panel = popup('ctrl+alt+v', at_edge=False)
        wait(lambda: viewport(execute)[1] == full_height, 'reopened recent list after search')
        print('PASS fixed-height browse and full-history search, second-page menu and exact editor', flush=True)
        layout_database, = Path(directory, 'data').rglob('foundation.sqlite3')
        with sqlite3.connect(layout_database) as database:
            assert database.execute("SELECT width,height FROM auxiliary_window_sizes WHERE window='quick-paste'").fetchone() is None

        assert execute('return [...document.querySelectorAll("[data-resize]")].map(el => el.dataset.resize)') == ['East', 'West']
        denied = invoke_current('start_window_resize', {'direction': 'South'})
        assert not denied['ok'], denied
        panel_size = drag_resize(execute, wait, xdo, panel, horizontal_only=True)
        xdo('key', 'ctrl+f')
        wait(lambda: execute('return document.activeElement?.matches("#quick-paste-search input")'),
             'resized panel search focused')
        assert viewport(execute) == panel_size
        xdo('key', 'Escape')
        wait(lambda: viewport(execute) == panel_size, 'resized panel refits after closing search')
        xdo('key', 'Escape')
        wait(lambda: xdo('getactivewindow') == target, 'closed resized quick panel')
        popup('ctrl+alt+v')
        wait(lambda: viewport(execute) == panel_size, 'quick panel restored width and fitted height')
        assert execute('return [...document.querySelectorAll(".quick-panel-list .quick-panel-text")].map(e=>e.textContent)') == [
            f'quick sample {number}' for number in range(5, 0, -1)
        ]
        denied = invoke_current('history_query', {'request': {
            'query': '', 'regex': False, 'kind': None, 'collectionId': None,
            'offset': 0, 'expectedRevision': None,
        }})
        assert not denied['ok'] and 'not allowed' in str(denied['error']), denied
        token = invoke_current('quick_paste_snapshot')['value']['token']
        assert not invoke_current('select_quick_paste', {'token': 'stale', 'slot': 0})['ok']
        assert not invoke_current('select_quick_paste', {'token': token, 'slot': 99})['ok']
        names = open_item_menu('.quick-panel-list li:nth-child(2) [data-quick-slot]')
        assert '粘贴' in names and not {'复制', '置顶', '移入回收站'}.intersection(names), names
        assert execute("""return ['edit-clip', 'edit-note', 'move-to-collection', 'copy-to-collection',
            'quick-main-actions'].every(id => document.querySelector('.action-menu [data-testid="' + id + '"]'));"""), names
        click_panel('.action-menu [data-testid=paste-quick-item]')
        def received():
            try:
                return json.loads(receiver_path.read_text())
            except (OSError, json.JSONDecodeError):
                return None
        assert wait(received, 'native receiver received selected text') == {'kind': 'text', 'text': 'quick sample 4'}
        wait(lambda: xdo('getactivewindow') == target, 'receiver focus restored')
        wait(lambda: action('history_query', request={
            'query': 'quick sample', 'regex': False, 'kind': 'text', 'pinnedOnly': False, 'offset': 0,
        })['items'][0]['id'] == ids[4], 'row promoted in main history')

        try:
            # Holding the opening letter did not expand the panel. Select with Ctrl+Alt still held.
            popup(('ctrl', 'alt', 'v'))
            assert execute('return document.hasFocus()'), 'held opening key expanded'
            assert execute('return document.querySelector(".quick-panel-list .quick-panel-text").textContent') == 'quick sample 4'
            xdo('key', '3')
        finally:
            xdo('keyup', 'v', 'alt', 'ctrl')
        assert wait(lambda: (received() or {}).get('text', '').endswith('quick sample 3'),
                    'modified digit waited for native modifier release')

        # Repeating the complete chord keeps the same panel session open.
        panel = popup('ctrl+alt+v')
        token = invoke_current('quick_paste_snapshot')['value']['token']
        xdo('key', 'ctrl+alt+v')
        time.sleep(0.15)
        assert xdo('getactivewindow') == panel and invoke_current('quick_paste_snapshot')['value']['token'] == token
        # Releasing the opening letter then pressing it locally expands without typing in search.
        xdo('key', 'v')
        main_focused()
        assert execute('return document.querySelector("#history-search").value') == ''

        assert set_quick('Control+1', True)['ok']
        popup('ctrl+1')
        assert execute('return document.querySelector(".quick-panel-list .quick-panel-text").textContent') == 'quick sample 3'
        xdo('key', 'ctrl+1')
        time.sleep(0.15)
        assert execute('return document.hasFocus()'), 'numeric Quick Paste chord expanded'
        xdo('key', 'ctrl+shift+v')
        main_focused()

        # A main-window filter can exclude the slot chosen in Quick Paste.
        if not execute("return document.querySelector('[data-testid=search-filters-button]').getBoundingClientRect().width"):
            xdo('key', 'ctrl+f')
        click('[data-testid=search-filters-button]')
        wait(lambda: execute('return !!document.querySelector(".ht-field-grid")'), 'advanced filters')
        execute("""
            const field = document.querySelectorAll('.ht-field-grid input[type=text]')[1];
            Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(field, 'missing-tag');
            field.dispatchEvent(new Event('input', {bubbles:true}));
        """)
        xdo('key', 'Escape')
        wait(lambda: execute('return !!document.querySelector(".empty-state .text-button")'), 'unmatched tag')
        popup('ctrl+1')
        open_item_menu('.quick-panel-list li:first-child [data-quick-slot]')
        click_panel('[data-testid=quick-main-actions]')
        main_focused()
        wait(lambda: execute('return !!document.querySelector(".action-menu [data-testid=clip-tools]")'),
             'main item menu after clearing advanced filters')
        assert execute('return document.querySelector("[data-testid=search-filters-button]").ariaPressed') == 'false'
        xdo('key', 'Escape')
        print('PASS Quick Paste opens main actions despite unmatched tag', flush=True)

        # An external focus change abandons the live session, without writing.
        popup('ctrl+1')
        xdo('windowactivate', '--sync', target)
        wait(lambda: invoke_current('quick_paste_snapshot')['value'] is None, 'external focus cancelled quick paste')
        assert received() == {'kind': 'text', 'text': 'quick sample 4quick sample 3'}

        popup('ctrl+1')
        pinned_slot = execute('''return [...document.querySelectorAll('.quick-panel-list [data-quick-slot]')]
            .findIndex(row=>row.parentElement.querySelector('.quick-panel-text')?.textContent==='quick pinned') + 1;''')
        assert pinned_slot == 3
        xdo('key', str(pinned_slot))
        wait(lambda: (received() or {}).get('text', '').endswith('quick pinned'), 'bare number pasted pinned slot')
        assert action('quick_paste_settings')['preferences']['includePinned']
        assert action('desktop_status')['preferences']['shortcut'] == restored_main_binding
        assert len(ids) == 6

        search = '.quick-panel-search input'
        search_toggle = '.quick-panel-header-actions button[aria-controls="quick-paste-search"]'
        popup('ctrl+1')
        assert execute('''const input = document.querySelector(arguments[0]);
          const toggle = document.querySelector(arguments[1]);
          return input && !input.getClientRects().length && document.activeElement !== input &&
            toggle && toggle.getAttribute('aria-expanded') === 'false';''', [search, search_toggle])
        click(search_toggle)
        wait(lambda: execute('''const input = document.querySelector(arguments[0]);
          const toggle = document.querySelector(arguments[1]);
          return input.getClientRects().length > 0 && document.activeElement === input &&
            toggle.getAttribute('aria-expanded') === 'true';''', [search, search_toggle]),
             'search toggle revealed and focused search')
        xdo('type', '--delay', '0', 'no matching fixture')
        wait(lambda: execute('''const list = document.querySelector('.quick-panel-list');
          return list.getAttribute('aria-busy') === 'false' && !list.querySelector('button') &&
            !!document.querySelector('.quick-panel-status').textContent;'''), 'no results for missing query')
        xdo('key', 'ctrl+a')
        xdo('type', '--delay', '0', 'needle.42')
        wait(lambda: execute('''const mark = document.querySelector(".quick-panel-text mark");
          if (mark?.textContent !== "Needle.42") return false;
          const text = mark.parentElement, bounds = text.getBoundingClientRect();
          const lines = [...mark.getClientRects()];
          return text.textContent.startsWith("…") && lines.length && lines.every(r =>
            r.left >= bounds.left - 1 && r.right <= bounds.right + 1 &&
            r.top >= bounds.top - 2 && r.bottom <= bounds.bottom + 2);'''),
             'visible literal hit past the end of the normal preview')
        xdo('key', 'ctrl+a')
        xdo('type', '--delay', '0', older_text[:-1])
        xdo('key', older_text[-1])
        wait(lambda: execute('''const input = document.querySelector(arguments[0]);
          const rows = document.querySelectorAll('.quick-panel-list [data-quick-slot]');
          return input.value === arguments[1] && rows.length === 1 &&
            rows[0].parentElement.querySelector('.quick-panel-text').textContent === arguments[1];''', [search, older_text]),
             'digit entered as text and older history found')
        xdo('key', 'Return')
        assert wait(lambda: (received() or {}).get('text', '').endswith(older_text),
                    'Enter pasted the older search result to the original target')
        wait(lambda: xdo('getactivewindow') == target, 'search paste restored receiver focus')

        popup('ctrl+1')
        xdo('key', 'ctrl+f')
        wait(lambda: execute('return document.activeElement === document.querySelector(arguments[0])', [search]),
             'Ctrl+F revealed and focused the search field')
        xdo('type', '--delay', '0', 'quick sample')
        wait(lambda: execute('''const row = document.querySelectorAll('.quick-panel-list [data-quick-slot]')[1];
          return row?.parentElement.querySelector('.quick-panel-text').textContent === 'quick sample 4';'''),
             'second filtered item is ready')

        previous_paste = received()
        xdo('keydown', 'Shift_L')
        try:
            for digit in ('1', '2', '3'):
                xdo('key', digit)
        finally:
            xdo('keyup', 'Shift_L')
        wait(lambda: execute('return document.querySelector(arguments[0]).value === "quick sample!@#";', [search]),
             'Shift+1/2/3 typed !@# into search with active matches')
        wait(lambda: execute('''const list = document.querySelector('.quick-panel-list');
          return list.getAttribute('aria-busy') === 'false' && !list.querySelector('button');'''),
             'search used the typed punctuation')
        assert received() == previous_paste
        for _ in range(3):
            xdo('key', 'BackSpace')
        wait(lambda: execute('''const row = document.querySelectorAll('.quick-panel-list [data-quick-slot]')[1];
          return row?.parentElement.querySelector('.quick-panel-text').textContent === 'quick sample 4';'''),
             'filtered items restored after deleting !@#')

        xdo('keydown', 'Control_L')
        try:
            xdo('key', '2')
            time.sleep(0.08)
            assert received() == previous_paste
        finally:
            xdo('keyup', 'Control_L')
        wait(lambda: (received() or {}).get('text', '').endswith('quick sample 4'),
             'Ctrl+2 pasted the second search result after modifier release')
        wait(lambda: xdo('getactivewindow') == target, 'Ctrl+digit restored receiver focus')

        popup('ctrl+1')
        xdo('key', 'ctrl+f')
        wait(lambda: execute('return document.activeElement === document.querySelector(arguments[0])', [search]),
             'search focused before global conflict check')
        xdo('type', '--delay', '0', 'quick sample')
        # Ctrl+2 promoted the previous second result to the first slot.
        wait(lambda: execute('''const row = document.querySelectorAll('.quick-panel-list [data-quick-slot]')[0];
          return !!row?.parentElement.querySelector('.quick-panel-origin') &&
            row.parentElement.querySelector('.quick-panel-text').textContent === 'quick sample 4';'''),
             'promoted search result ready for conflict fallback')
        before_fallback = received()['text']
        xdo('key', 'Down')
        wait(lambda: execute('return document.activeElement.matches(".quick-panel-list [data-quick-slot]")'),
             'Down moved focus from search to result')
        xdo('key', '1')
        wait(lambda: (received() or {}).get('text') == before_fallback + 'quick sample 4',
             'Down then 1 pasted the first search result when Ctrl+1 is globally bound')
        wait(lambda: xdo('getactivewindow') == target, 'Down+digit restored receiver focus')

        popup('ctrl+1')
        xdo('key', 'ctrl+f')
        wait(lambda: execute('return document.activeElement === document.querySelector(arguments[0])', [search]),
             'search focused before pressing its reserved chord')
        xdo('type', '--delay', '0', older_text)
        wait(lambda: execute('return document.querySelectorAll(".quick-panel-list [data-quick-slot]").length === 1'),
             'filtered list ready before pressing its reserved chord')
        previous_paste = received()
        xdo('key', 'ctrl+1')
        # A native grab can refocus the panel and start a new session on X11.
        time.sleep(0.2)
        assert received() == previous_paste
        xdo('windowactivate', '--sync', target)
        wait(lambda: invoke_current('quick_paste_snapshot')['value'] is None,
             'test receiver closed the panel after its reserved chord')

        popup('ctrl+1')
        assert execute('''const input = document.querySelector(arguments[0]);
          return input.value === '' && !input.getClientRects().length && document.activeElement !== input;''', [search])
        xdo('key', 'ctrl+f')
        wait(lambda: execute('return document.activeElement === document.querySelector(arguments[0])', [search]),
             'Ctrl+F opened search on a fresh invocation')
        xdo('type', '--delay', '0', older_text)
        wait(lambda: execute('return document.querySelectorAll(".quick-panel-list [data-quick-slot]").length === 1'),
             'filtered list ready before Ctrl+F toggle close')
        xdo('key', 'ctrl+f')
        wait(lambda: execute('''const input = document.querySelector(arguments[0]);
          const toggle = document.querySelector(arguments[1]);
          return input.value === '' && !input.getClientRects().length && document.activeElement !== input &&
            toggle.getAttribute('aria-expanded') === 'false' &&
            !document.querySelector('.quick-panel-list mark') &&
            document.querySelectorAll('.quick-panel-list [data-quick-slot]').length === 5;''', [search, search_toggle]),
             'second Ctrl+F hid search, cleared results and restored recent slots')
        xdo('key', 'ctrl+f')
        wait(lambda: execute('return document.activeElement === document.querySelector(arguments[0]) && document.querySelector(arguments[0]).value === ""', [search]),
             'third Ctrl+F reopened empty search')
        xdo('type', '--delay', '0', older_text)
        xdo('key', 'Escape')
        wait(lambda: execute('''const input = document.querySelector(arguments[0]);
          return input.value === '' && !input.getClientRects().length && document.activeElement !== input &&
            document.querySelectorAll('.quick-panel-list [data-quick-slot]').length === 5;''', [search]),
             'Escape cleared and hid search and restored the recent slots')
        xdo('key', 'Escape')
        wait(lambda: xdo('getactivewindow') == target, 'second Escape closed the panel')
        print('PASS Quick Paste search: hidden by default, toggle, !@# input, Ctrl+digit, conflict Down+digit, Ctrl+F cycle and Escape', flush=True)

        source = Client(['target/debug/examples/clipboard_fixture'], env, log)
        image = {'width': 2, 'height': 2, 'rgba': [34, 120, 200, 255] * 4}
        source.send({'op': 'set', 'kind': 'image', **image})
        def query_kind(kind):
            return action('history_query', request={
                'query': '', 'regex': False, 'kind': kind, 'collectionId': None,
                'offset': 0, 'expectedRevision': None,
            })['items']
        [image_item] = wait(lambda: query_kind('image'), 'native image captured')
        image_note = 'quick native pin fixture'
        action('update_clip_note', request={
            'id': image_item['id'], 'expectedRevision': image_item['revision'], 'note': image_note,
        })
        xdo('windowactivate', '--sync', target)
        xdo('key', 'ctrl+shift+v')
        main_focused()
        def auto_hide(enabled):
            prefs = action('desktop_status')['preferences']
            action('update_desktop_preferences', request={
                **{key: prefs[key] for key in ['closeToTray', 'shortcut', 'nativeTitlebar']},
                'autoHide': enabled, 'expectedRevision': prefs['revision'],
            })
        auto_hide(True)
        image_row = '[data-clip-type=image] [data-row-main]'
        wait(lambda: execute('return !!document.querySelector(arguments[0])', [image_row]), 'main image row')
        open_item_menu(image_row)
        click_panel('.action-menu [data-testid=pin-image]')
        floating = wait(lambda: find_window('^UClip Pin$'), 'main menu pinned the image')[0]
        time.sleep(0.5)  # Past the desktop blur timer.
        assert xdo('getactivewindow') == main_xid and execute('return document.hasFocus()')
        xdo('windowactivate', '--sync', target)
        wait(lambda: not find_window('^UClip$'), 'external focus hides main after pinning')
        auto_hide(False)
        xdo('windowactivate', '--sync', floating, 'key', 'Escape')
        wait(lambda: not find_window('^UClip Pin$'), 'main menu pin closed')

        xdo('mousemove', '2', '2', 'windowactivate', '--sync', target, 'key', 'ctrl+shift+v')
        main_focused()
        preview_token = str(uuid.uuid4())
        assert action('show_hover_preview', request={
            'id': image_item['id'], 'token': preview_token, 'kind': 'image', 'source': 'UClip',
            'savedAt': image_item['capturedAt'], 'size': None,
            'anchor': {'x': 30, 'y': 88, 'width': 180, 'height': 24},
        })
        preview_title = '^(内容预览|Content preview)$'
        preview = wait(lambda: find_window(preview_title), 'image preview shown')[0]
        switch_window('hover-preview')
        wait(lambda: execute('return !!document.querySelector(".native-preview-image[src]")'), 'preview image loaded')
        xdo('windowactivate', '--sync', preview)
        wait(lambda: execute('return document.hasFocus()'), 'image preview focused')
        click_panel('.native-preview-image', '3')
        wait(lambda: execute('return !!document.querySelector(".action-menu button")'), 'image preview menu')
        click_panel('.action-menu button')
        floating = wait(lambda: find_window('^UClip Pin$'), 'preview menu pinned the image')[0]
        time.sleep(0.5)
        assert xdo('getactivewindow') == preview and execute('return document.hasFocus()')
        assert invoke_current('get_hover_preview')['value']['token'] == preview_token
        xdo('key', 'Escape')
        wait(lambda: not find_window(preview_title), 'Escape still closes the focused preview')
        xdo('windowactivate', '--sync', floating, 'key', 'Escape')
        wait(lambda: not find_window('^UClip Pin$'), 'preview menu pin closed')
        switch_window('main')

        panel = popup('ctrl+1')
        token = invoke_current('quick_paste_snapshot')['value']['token']
        wait(lambda: execute('return !!document.querySelector(".quick-panel-list img")'), 'image thumbnail')
        previous_paste = received()
        names = open_item_menu('.quick-panel-card:has(img) [data-quick-slot]')
        assert '粘贴' in names and '贴图到桌面' in names and '复制' not in names, names
        assert execute("""return !document.querySelector('.action-menu [data-testid=edit-clip]') &&
            !document.querySelector('.action-menu [data-testid=translate-item]') &&
            !!document.querySelector('.action-menu [data-testid=edit-note]')"""), names
        click_panel('.action-menu [data-testid=pin-image]')
        floating = wait(lambda: find_window('^UClip Pin$'), 'right click pinned the image')[0]
        wait(lambda: execute('return document.hasFocus() && document.activeElement.matches(".quick-panel-card:has(img) [data-quick-slot]:enabled")'),
             'menu pin restores focus to the image row')
        assert xdo('getactivewindow') == panel
        assert invoke_current('quick_paste_snapshot')['value']['token'] == token
        slot = int(execute('return document.activeElement.dataset.quickSlot'))
        assert invoke_current('quick_paste_menu', {'token': token, 'slot': slot})['ok']
        assert received() == previous_paste
        xdo('windowactivate', '--sync', target)
        wait(lambda: invoke_current('quick_paste_snapshot')['value'] is None, 'external focus closed the panel after pinning')
        xdo('windowactivate', '--sync', floating, 'key', 'Escape')
        wait(lambda: not find_window('^UClip Pin$'), 'floating image closed')
        print('PASS right-click image pin retains main, image preview and Quick Paste focus until dismissal', flush=True)

        popup('ctrl+1')
        execute('document.querySelector(".quick-panel-card:has(img) [data-quick-slot]").focus()')
        xdo('key', 'shift+Return')
        image_pin = wait(lambda: find_window('^UClip Pin$'), 'Shift+Enter pinned the focused image')[0]
        wait(lambda: invoke_current('quick_paste_snapshot')['value'] is None, 'image pin closed the panel')
        assert received() == previous_paste
        xdo('windowactivate', '--sync', image_pin)
        xdo('key', 'Escape')
        wait(lambda: not find_window('^UClip Pin$'), 'desktop image pin closed')

        popup('ctrl+1')
        xdo('key', 'shift+KP_End')
        assert wait(lambda: (value := received()) and value.get('kind') == 'image' and value,
                    'Shift+numpad 1 pasted the image') == {'kind': 'image', **image}

        file_path = Path(directory) / 'quick file with spaces.txt'
        file_path.write_text('synthetic file')
        source.send({'op': 'set', 'kind': 'files', 'files': [str(file_path)]})
        wait(lambda: len(query_kind('files')) == 1, 'native file reference captured')
        popup('ctrl+1')
        assert execute('''const row = document.querySelector(".quick-panel-card[data-kind=files]");
            const button = row?.querySelector("[data-quick-slot]");
            return row?.querySelector(".quick-panel-media-title")?.textContent === arguments[0]
                && row.querySelector(".quick-panel-media-sub")?.textContent === arguments[1]
                && button.title === arguments[1]
                && button.getAttribute("aria-label").includes(arguments[1]);''',
                       [file_path.name, str(file_path)])
        xdo('key', '1')
        assert wait(lambda: (value := received()) and value.get('kind') == 'files' and value,
                    'external file paste') == {'kind': 'files', 'uris': [file_path.as_uri()]}

        popup('ctrl+1')
        xdo('key', 'Escape')
        wait(lambda: xdo('getactivewindow') == target, 'Escape restored external focus')
        wait(lambda: invoke_current('quick_paste_snapshot')['value'] is None, 'Escape cleared session')
        assert received() == {'kind': 'files', 'uris': [file_path.as_uri()]}

        # Hold the usage write after clipboard publication and move focus before dispatch.
        feedback_text = 'quick paste copied before external focus change'
        action('create_text', text=feedback_text)
        panel = popup('ctrl+1')
        database_path, = Path(directory, 'data').rglob('foundation.sqlite3')
        with sqlite3.connect(database_path) as database:
            database.execute('BEGIN IMMEDIATE')
            xdo('key', '1')
            wait(lambda: source.send({'op': 'read', 'kind': 'text'}).get('text') == feedback_text,
                 'quick paste published before usage write', timeout=1.5)
            xdo('windowactivate', '--sync', target)
            wait(lambda: not execute('return document.hasFocus()'), 'external focus during usage write')
        feedback = wait(lambda: (value := invoke_current('quick_paste_snapshot')['value'])
                        and value['feedbackOnly'] and value, 'non-activating completion feedback')
        assert not feedback['items'] and feedback['result']['copied'] and not feedback['result']['pasteRequested'], feedback
        assert feedback['result']['warning']['code'] == 'target_lost', feedback
        wait(lambda: execute(r'return document.querySelector(".quick-panel-status").textContent.includes("\u5df2\u590d\u5236")'),
             'manual paste fallback displayed')
        assert panel in find_window('^UClip$') and xdo('getactivewindow') == target
        assert received() == {'kind': 'files', 'uris': [file_path.as_uri()]}
        assert invoke_current('cancel_quick_paste', {'token': feedback['token']})['ok']

        def set_vi_mode(enabled):
            keyboard = action('desktop_status')['keyboard']
            saved = action('update_key_bindings', request={
                'viMode': enabled,
                'bindings': keyboard['bindings'],
                'expectedRevision': keyboard['revision'],
            })
            assert saved['viMode'] is enabled

        def focused_row():
            return execute('return Array.from(document.querySelectorAll(".quick-panel-list [data-quick-slot]")).indexOf(document.activeElement)')

        set_vi_mode(True)
        assert set_quick('Control+Alt+J', True)['ok']
        total_before_vi = action('history_query', request={
            'query': '', 'regex': False, 'kind': None, 'collectionId': None,
            'offset': 0, 'expectedRevision': None,
        })['total']
        popup('ctrl+alt+j')
        assert invoke_current('quick_paste_snapshot')['value']['viMode']
        wait(lambda: focused_row() == 0, 'vi mode focuses the first row on open')
        xdo('key', 'j')
        wait(lambda: focused_row() == 1, 'bare j moves instead of expanding a J-ended global shortcut')
        xdo('key', 'shift+g')
        wait(lambda: focused_row() == 4, 'Shift+G moves to the last row')
        xdo('key', 'k')
        wait(lambda: focused_row() == 3, 'k moves to the previous row')
        xdo('key', 'g', 'g')
        wait(lambda: focused_row() == 0, 'gg moves to the first row')
        xdo('key', 'd', 'd')
        time.sleep(0.1)
        assert action('history_query', request={
            'query': '', 'regex': False, 'kind': None, 'collectionId': None,
            'offset': 0, 'expectedRevision': None,
        })['total'] == total_before_vi, 'dd must not delete in Quick Paste'
        # Navigate to the image row (slot 2): i is a no-op, while Shift+Enter still pins it.
        xdo('key', 'j', 'j')
        wait(lambda: focused_row() == 2, 'jj moves to the image row')
        xdo('key', 'i')
        time.sleep(0.12)
        assert execute('return document.hasFocus()') and focused_row() == 2, 'i on image row is a no-op'
        previous_paste = received()
        xdo('key', 'shift+Return')
        image_pin = wait(lambda: find_window('^UClip Pin$'), 'Shift+Enter pins the vi-focused image')[0]
        wait(lambda: invoke_current('quick_paste_snapshot')['value'] is None, 'vi image pin closed the panel')
        assert received() == previous_paste
        xdo('windowactivate', '--sync', image_pin)
        xdo('key', 'Escape')
        wait(lambda: not find_window('^UClip Pin$'), 'vi image pin closed')

        # Reopening after focusing row 2 starts fresh at row 0; search Escape returns to list, second Escape closes search and keeps Vi active.
        popup('ctrl+alt+j')
        wait(lambda: focused_row() == 0, 'fresh session resets vi focus to row 0')
        xdo('key', 'slash')
        wait(lambda: execute('return document.activeElement.matches(arguments[0])', [search]), '/ focuses the search field')
        xdo('type', '--delay', '20', older_text)
        wait(lambda: execute('return document.querySelector(".quick-panel-list .quick-panel-text")?.textContent === arguments[0]', [older_text]), 'older text appears in vi search')
        execute('''const field = document.activeElement;
          field.dispatchEvent(new CompositionEvent('compositionstart', {bubbles: true}));''')
        wait(lambda: execute('return document.querySelector(".quick-panel-list").getAttribute("aria-busy") === "true"'), 'IME suspends the active search')
        execute('''const field = document.activeElement;
          const ev = new KeyboardEvent('keydown', {key: 'Escape', code: 'Escape', isComposing: true, bubbles: true, cancelable: true});
          Object.defineProperty(ev, 'keyCode', {get: () => 229});
          field.dispatchEvent(ev);''')
        assert execute('return document.activeElement.matches(arguments[0])', [search]), 'IME Escape stays in search'
        execute('''document.activeElement.dispatchEvent(new CompositionEvent('compositionend', {bubbles: true}));''')
        wait(lambda: execute('return document.querySelector(".quick-panel-list .quick-panel-text")?.textContent === arguments[0]', [older_text]), 'an unchanged query works after cancelling composition')
        xdo('key', 'Escape')
        wait(lambda: focused_row() == 0, 'Escape focuses the result')
        assert execute('return document.querySelector(arguments[0]).value', [search]) == older_text
        # Second Escape closes search and keeps Vi keys working immediately on the recent list.
        xdo('key', 'Escape')
        wait(lambda: execute('''const input = document.querySelector(arguments[0]);
          return input.value === '' && !input.getClientRects().length &&
            document.querySelectorAll('.quick-panel-list [data-quick-slot]').length === 5;''', [search]),
             'second Escape closes search and restores recent slots')
        wait(lambda: focused_row() == 0, 'closing search in vi mode returns focus to row 0')
        xdo('key', 'j')
        wait(lambda: focused_row() == 1, 'vi j still works right after closing search')
        # Reopen search with /, focus result with Escape, and open exact main editor with i.
        xdo('key', 'slash')
        wait(lambda: execute('return document.activeElement.matches(arguments[0])', [search]), '/ reopens search after closing it')
        xdo('type', '--delay', '20', older_text)
        wait(lambda: execute('return document.querySelector(".quick-panel-list .quick-panel-text")?.textContent === arguments[0]', [older_text]), 'older text ready for main editor')
        xdo('key', 'Escape')
        wait(lambda: focused_row() == 0, 'Escape focuses searched row before i')
        previous_paste = received()
        xdo('key', 'i')
        main_focused()
        wait(lambda: execute('return document.activeElement.matches(".clip-editor .cm-content") && document.activeElement.textContent === arguments[0]', [older_text]), 'i edits the exact searched record')
        assert received() == previous_paste
        xdo('key', 'Escape')
        wait(lambda: execute('return !document.querySelector(".clip-editor") && document.activeElement === document.querySelector(".history-scroll")'), 'main editor closed and restored history list focus')

        # yy in search mode copies without pasting and a single Escape closes the panel.
        popup('ctrl+alt+j')
        xdo('key', 'slash')
        wait(lambda: execute('return document.activeElement.matches(arguments[0])', [search]), '/ focuses search for yy')
        xdo('type', '--delay', '20', older_text)
        wait(lambda: execute('return document.querySelector(".quick-panel-list .quick-panel-text")?.textContent === arguments[0]', [older_text]), 'searched text ready for yy')
        xdo('key', 'Escape')
        wait(lambda: focused_row() == 0, 'Escape focuses searched row for yy')
        xdo('key', 'y', 'y')
        copied = wait(lambda: ((invoke_current('quick_paste_snapshot')['value'] or {}).get('result')), 'yy in search committed')
        assert copied['copied'] and not copied['pasteRequested']
        wait(lambda: source.send({'op': 'read', 'kind': 'text'}).get('text') == older_text, 'yy in search copies without pasting')
        assert received() == previous_paste
        xdo('key', 'Escape')
        wait(lambda: invoke_current('quick_paste_snapshot')['value'] is None, 'single Escape closes search yy result')

        # yy on recent list copies slot 0 (feedback_text) without pasting.
        popup('ctrl+alt+j')
        xdo('key', 'g', 'g', 'y', 'y')
        copied = wait(lambda: ((invoke_current('quick_paste_snapshot')['value'] or {}).get('result')), 'yy clipboard result committed')
        assert copied['copied'] and not copied['pasteRequested']
        wait(lambda: source.send({'op': 'read', 'kind': 'text'}).get('text') == feedback_text, 'yy copies without requesting a paste')
        assert received() == previous_paste
        xdo('key', 'Escape')
        wait(lambda: invoke_current('quick_paste_snapshot')['value'] is None, 'Escape closes the copy result')

        # p pastes the focused recent item to the target receiver.
        popup('ctrl+alt+j')
        xdo('key', 'g', 'g', 'p')
        wait(lambda: (received() or {}).get('text', '').endswith(feedback_text), 'p pastes the focused row to the target')
        wait(lambda: xdo('getactivewindow') == target, 'p restored receiver focus')

        # G + Enter pastes the last recent row in vi mode.
        popup('ctrl+alt+j')
        xdo('key', 'shift+g')
        wait(lambda: focused_row() == 4, 'G focuses last row before Enter')
        xdo('key', 'Return')
        wait(lambda: (received() or {}).get('text', '').endswith(older_text), 'Enter in vi mode pastes the focused row')
        wait(lambda: xdo('getactivewindow') == target, 'vi Enter restored receiver focus')

        # Expand with the first bare e after either release order. Avoid waiting for WebView
        # rendering between native focus and the first key.
        assert set_quick('Alt+E', True)['ok']
        for opening, release in ((('alt+e',), ()), (('alt', 'e'), ('e', 'alt')),
                                 (('alt', 'e'), ('alt', 'e'))):
            xdo('windowactivate', '--sync', target)
            if release:
                xdo('keydown', *opening)
                time.sleep(0.65)
                xdo('keyup', *release)
            else:
                xdo('key', *opening)
            wait(lambda: xdo('getactivewindow') not in (target, main_xid), 'Alt+E focused Quick Paste')
            xdo('key', 'e')
            main_focused()
        assert set_quick('Control+Alt+J', True)['ok']

        popup('ctrl+alt+j')
        previous_paste = received()
        clipboard_before = source.send({'op': 'read', 'kind': 'text'})
        snapshot = invoke_current('quick_paste_snapshot')['value']
        # Pasting the last row moved it to the front, shifting the image down one slot.
        assert snapshot['items'][3]['kind'] == 'image', snapshot
        stale = invoke_current('pin_quick_paste_image', {'token': 'stale', 'slot': 3})
        assert not stale['ok'] and stale['error']['code'] == 'target_lost', stale
        execute('''window.dispatchEvent(new KeyboardEvent('keydown', {
            key: '$', code: 'Digit4', shiftKey: true, repeat: true, cancelable: true
        }));
        window.dispatchEvent(new KeyboardEvent('keyup', {key: '$', code: 'Digit4'}));''')
        xdo('key', 'shift+1', 'shift+9')
        time.sleep(0.2)
        assert not find_window('^UClip Pin$'), 'repeat, non-image and empty Shift+number slots must not pin'
        assert invoke_current('quick_paste_snapshot')['value']['token'] == snapshot['token']
        assert received() == previous_paste

        def pin_with(keys, message):
            xdo('key', *keys)
            pinned = wait(lambda: find_window('^UClip Pin$'), message)[0]
            wait(lambda: invoke_current('quick_paste_snapshot')['value'] is None, 'Shift+number pin closed the panel')
            assert received() == previous_paste
            assert source.send({'op': 'read', 'kind': 'text'}) == clipboard_before
            xdo('windowactivate', '--sync', pinned)
            xdo('key', 'Escape')
            wait(lambda: not find_window('^UClip Pin$'), 'Shift+number image pin closed')

        xdo('key', 'j')
        wait(lambda: focused_row() == 1, 'focus a different row before pinning by number')
        pin_with(('shift+4',), 'Shift+4 pins the image natively')
        popup('ctrl+alt+j')
        pin_with(('shift+KP_Left',), 'Shift+keypad 4 pins the image natively')

        popup('ctrl+alt+j')
        xdo('key', 'slash')
        wait(lambda: execute('return document.activeElement.matches(arguments[0])', [search]), 'Vi image search focused')
        xdo('key', 'shift+1')
        wait(lambda: execute('return document.querySelector(arguments[0]).value === "!"', [search]),
             'Shift+1 in the search field types punctuation')
        xdo('key', 'BackSpace')
        wait(lambda: execute('return document.querySelector(arguments[0]).value === ""', [search]),
             'cleared punctuation from image search')
        xdo('type', image_note)
        wait(lambda: execute('''const rows = document.querySelectorAll('.quick-panel-list [data-quick-slot]');
          return rows.length === 1 && rows[0].parentElement.querySelector('.quick-panel-origin')?.textContent === '#4';'''),
             'matching image appeared at its search result slot')
        xdo('key', 'Escape')
        snapshot = invoke_current('quick_paste_snapshot')['value']
        stale = invoke_current('pin_quick_paste_image', {'token': snapshot['token'], 'slot': 0, 'search': 0})
        assert not stale['ok'] and stale['error']['code'] == 'conflict', stale
        pin_with(('shift+1',), 'Shift+1 pins the searched image at its result slot')
        print('PASS Quick Paste Vi Alt+E expansion and Shift+number native image pin', flush=True)

        set_vi_mode(False)
        popup('ctrl+alt+j')
        assert not invoke_current('quick_paste_snapshot')['value']['viMode']
        xdo('key', 'j')
        main_focused()
        print('PASS Quick Paste vi: shared setting, J collision, G/gg/j/k, dd/image guards, search/IME/Escape cycle, exact main editor, yy/p/Enter and opt-out', flush=True)

        assert set_quick(None, True)['ok']
        subprocess.run(['setxkbmap', '-layout', 'us', '-variant', 'dvorak'], env=env, check=True)
        try:
            assert set_quick('Control+Alt+J', True)['ok']
            popup('ctrl+alt+j')
            xdo('key', 'j')
            main_focused()
            assert set_quick(None, True)['ok']
        finally:
            subprocess.run(['setxkbmap', '-layout', 'us'], env=env, check=True)
        assert set_quick('Control+Alt+V', False, 5)['ok']
        action('create_text', text='series B 🍎')
        action('create_text', text='series A 中文')
        panel = popup('ctrl+alt+v')
        initial_labels=execute('return [...document.querySelectorAll(".quick-panel-list .quick-panel-text")].map(e=>e.textContent)')
        click_panel('[data-testid=quick-continuous]')
        wait(lambda: execute('return document.querySelector("[data-testid=quick-continuous]").getAttribute("aria-pressed")==="true"'),'continuous enabled')
        execute('window.seriesBlur = false; window.addEventListener("blur", () => window.seriesBlur = true, {once:true})')
        before=(received() or {}).get('text','')
        xdo('key','--delay','12','2','1','2')
        expected=before+initial_labels[1]+initial_labels[0]+initial_labels[1]
        try:
            wait(lambda: (received() or {}).get('text')==expected and xdo('getactivewindow')==panel,'continuous 2-1-2 reaches the original target',timeout=5)
        except Exception:
            print('continuous failure',received(),expected,execute('return document.body.innerText'),invoke_current('quick_paste_snapshot'),flush=True)
            raise
        assert execute('return [...document.querySelectorAll(".quick-panel-list .quick-panel-text")].map(e=>e.textContent)')==initial_labels
        assert execute('return !window.seriesBlur && document.hasFocus() && !document.hidden')
        token = invoke_current('quick_paste_snapshot')['value']['token']
        xdo('windowactivate', '--sync', target)
        wait(lambda: invoke_current('quick_paste_snapshot')['value']['copyOnly'], 'blur revokes the editor')
        assert panel in find_window('^UClip$')
        assert popup('ctrl+alt+v') == panel
        resumed = invoke_current('quick_paste_snapshot')['value']
        assert resumed['token'] == token and not resumed['copyOnly']
        assert execute('return [...document.querySelectorAll(".quick-panel-list .quick-panel-text")].map(e=>e.textContent)') == initial_labels
        xdo('key', '1')
        wait(lambda: (received() or {}).get('text') == expected + initial_labels[0], 'shortcut reattaches the editor')
        xdo('key','Escape')
        wait(lambda: xdo('getactivewindow')==target and invoke_current('quick_paste_snapshot')['value'] is None,'continuous Escape restores original focus')
        print('PASS continuous 2→1→2, stable slots, Escape',flush=True)

        original = target
        for scenario in ('slow', 'drift', 'readonly'):
            output = Path(directory) / (scenario + '.json')
            editor = subprocess.Popen(
                ['/usr/bin/python3', 'scripts/paste-receiver.py', str(output), scenario],
                env=env, stdout=log, stderr=log,
            )
            try:
                target = wait(lambda: find_window('^UClip series fixture$'), 'series editor')[0]
                panel = popup('ctrl+alt+v')
                labels = execute('return [...document.querySelectorAll(".quick-panel-list .quick-panel-text")].map(e=>e.textContent)')
                click_panel('[data-testid=quick-continuous]')
                wait(lambda: execute('return document.querySelector("[data-testid=quick-continuous]").getAttribute("aria-pressed")==="true"'),
                     'continuous mode enabled')
                def snapshot():
                    return invoke_current('quick_paste_snapshot')['value']
                assert snapshot()['copyOnly'] == (scenario == 'readonly'), scenario
                execute('window.seriesBlur = false; window.addEventListener("blur", () => window.seriesBlur = true, {once:true})')
                if scenario == 'readonly':
                    # Start with a different clipboard value so the copy assertion
                    # cannot pass on the item from the previous session.
                    slot = 2 if source.send({'op': 'read', 'kind': 'text'}).get('text') == labels[0] else 1
                    xdo('key', str(slot))
                else:
                    xdo('key', '1')
                if scenario == 'slow':
                    # Press during the first edit, after the old 100 ms burst delay.
                    time.sleep(.16)
                    xdo('key', '2')
                    wait(lambda: output.exists() and json.loads(output.read_text())['text'] == ''.join(labels[:2]),
                         'slow editor received both items in the original field', timeout=5)
                    assert not json.loads(output.read_text())['other']
                elif scenario == 'drift':
                    wait(lambda: output.exists() and execute('return !document.querySelector("[data-testid=quick-continuous]").disabled'),
                         'first insertion was confirmed')
                    assert not snapshot()['copyOnly']
                    move = output.with_suffix('.move')
                    move.touch()
                    wait(lambda: not move.exists(), 'editor moved its caret between requests')
                    xdo('key', '2')
                    wait(lambda: snapshot()['copyOnly'], 'caret drift detached the editor')
                    assert snapshot()['error']['code'] == 'target_lost'
                    assert json.loads(output.read_text())['text'] == labels[0]
                else:
                    wait(lambda: source.send({'op': 'read', 'kind': 'text'}).get('text') == labels[slot - 1],
                         'read-only field falls back to manual paste')
                    assert not output.exists()
                assert execute('return !window.seriesBlur && document.hasFocus() && !document.hidden')
                assert xdo('getactivewindow') == panel
                if scenario == 'slow':
                    # Cancel during a real in-flight insert. The committed edit
                    # may finish, but the next slot must never be dispatched.
                    editing = output.with_suffix('.editing')
                    editing.unlink()
                    xdo('key', '1')
                    wait(editing.exists, 'slow editor is processing the next insert')
                    xdo('key', '2')
                xdo('key', 'Escape')
                wait(lambda: snapshot() is None, 'Esc closes the continuous panel')
                if scenario == 'slow':
                    expected = ''.join(labels[:2]) + labels[0]
                    wait(lambda: json.loads(output.read_text())['text'] == expected,
                         'the in-flight edit finished once')
                    time.sleep(.45)
                    assert json.loads(output.read_text()) == {'kind': 'text', 'text': expected, 'other': ''}
            finally:
                editor.terminate()
                editor.wait(timeout=5)
                target = original
        print('PASS continuous paste keeps focus, waits for slow edits and stops on caret drift or read-only fields', flush=True)
        assert set_quick(None, True)['ok']
        assert set_quick('Control+1', True)['ok']
        # The original resize used five text rows. File rows now include a path,
        # so compare the fitted height for the same history across the restart.
        popup('ctrl+1', at_edge=False)
        wait(lambda: viewport(execute)[0] == panel_size[0] and (box := execute(layout))
             and box['overflow'] == 0 and 0 <= box['gap'] <= 9, 'final history fits the saved width')
        fitted_size = viewport(execute)
        print('Quick Paste fitted sizes for text and final history:', panel_size, fitted_size, flush=True)
        xdo('key', 'Escape')
        wait(lambda: invoke_current('quick_paste_snapshot')['value'] is None, 'panel closed before restart')
        print('PASS Quick Paste regressions: Dvorak final key, visible manual paste feedback after focus loss and user-only size persistence', flush=True)

        print('PASS Quick Paste: native settings, three actual paste formats, held modifiers, numeric and letter expansion, slot ACL, pinned filtering, Escape/focus cancellation and edge placement', flush=True)
        with sqlite3.connect(layout_database) as database:
            assert database.execute("UPDATE auxiliary_window_sizes SET height=850 WHERE window='quick-paste'").rowcount == 1
        return {
            'preferences': action('quick_paste_settings')['preferences'],
            'settingsSize': settings_size,
            'panelSize': fitted_size,
        }
    finally:
        if source:
            source.close()
        receiver.terminate()
        receiver.wait(timeout=5)


def verify_restart(invoke, execute, click, close_settings, switch_window, wait, env, saved):
    def preferences_ready():
        result = invoke('quick_paste_settings')
        return result.get('ok') and result['value']['available'] and result['value']['preferences'] == saved['preferences']
    wait(preferences_ready, 'separate shortcut and include-pinned preference reloaded and registered')
    assert invoke('open_settings_window')['ok']
    switch_window('settings')
    wait(lambda: viewport(execute) == saved['settingsSize'], 'settings dimensions restored after restart')
    click('[data-settings-page="keyboard"]')
    assert execute('return document.querySelector("#main-window-shortcut").textContent === "Ctrl + Shift + V" && document.querySelector("#quick-paste-shortcut").textContent === "Ctrl + 1"')
    assert invoke('desktop_status')['value']['keyboard']['bindings']['copy']['primary']
    close_settings()
    switch_window('main')
    wait(lambda: execute('return document.hasFocus()'), 'main refocused after settings')
    subprocess.run(['xdotool', 'mousemove', '160', '100', 'key', 'ctrl+1'], env=env, check=True)
    switch_window('quick-paste')
    wait(lambda: execute('return document.hasFocus()') and viewport(execute) == saved['panelSize'],
         'quick panel dimensions restored after restart')
    subprocess.run(['xdotool', 'key', 'Escape'], env=env, check=True)
    print('PASS Quick Paste preferences and both resized windows restored after native restart', flush=True)
