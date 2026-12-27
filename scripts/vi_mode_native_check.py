"""Native WebKit end-to-end checks for main history Vi mode."""
import subprocess
import time


def dispatch_key(execute, target_selector, key, **props):
    options = {
        'key': key,
        'code': props.get('code', ''),
        'shiftKey': props.get('shiftKey', False),
        'ctrlKey': props.get('ctrlKey', False),
        'metaKey': props.get('metaKey', False),
        'altKey': props.get('altKey', False),
        'repeat': props.get('repeat', False),
        'isComposing': props.get('isComposing', False),
        'bubbles': True,
        'cancelable': True,
    }
    key_code = props.get('keyCode')
    return execute(
        '''
        const target = arguments[0] ? document.querySelector(arguments[0]) : document.activeElement;
        if (!target) return { ok: false, reason: 'missing-target' };
        const event = new KeyboardEvent('keydown', arguments[1]);
        if (arguments[2] !== null) {
          Object.defineProperty(event, 'keyCode', { get: () => arguments[2] });
        }
        const notCanceled = target.dispatchEvent(event);
        return { ok: true, prevented: !notCanceled, activeTag: document.activeElement?.tagName };
        ''',
        [target_selector, options, key_code],
    )


EDIT_SAMPLE = '周五发布清单\n\n确认桌面端版本\n检查同步结果\n整理本周更新'


def open_editor(execute, click, wait, index):
    row = f'[data-history-index="{index}"] .row-more'
    wait(lambda: execute('return !!document.querySelector(arguments[0])', [row + ':enabled']), 'row menu ready')
    click(row)
    wait(lambda: execute('return !!document.querySelector("[data-testid=edit-clip]:enabled")'), 'edit action ready')
    click('[data-testid=edit-clip]')
    wait(lambda: execute('return document.activeElement.matches(".clip-editor textarea, .clip-editor .cm-content")'), 'editor focused')


def caret(execute):
    return execute("""
        const t = document.querySelector(".clip-editor textarea");
        if (t) return [t.selectionStart,t.selectionEnd];
        const sel = document.querySelector(".clip-editor .cm-content")?.cmTile?.root.view.state.selection.main;
        return sel && [sel.from, sel.to];
    """)


def vi_text(execute):
    return execute('return document.querySelector(".clip-editor .cm-content")?.cmTile?.root.view.state.doc.toString()')


def run_pre_restart(invoke, invoke_current, execute, execute_main, click, close_settings, wait, capture):
    # 1. Default opt-out on fresh database.
    initial = invoke('desktop_status')['value']['keyboard']
    assert initial['viMode'] is False, initial
    settings = invoke('get_settings')['value']
    assert invoke('update_settings', {'request': dict(theme='light', language='zh-CN', showSearchByDefault=True,
                                                       expectedRevision=settings['revision'])})['ok']
    wait(
        lambda: execute('return !!document.querySelector(".topbar:not([hidden]) #history-search")'),
        'search visible in the Vi fixture',
    )
    # Pause capture and seed two rows to verify opt-out ignores Vi keys.
    policy = invoke('clipboard_status')['value']['policy']
    assert invoke(
        'update_capture_policy',
        {
            'request': {
                'enabled': False,
                'excludePattern': policy['excludePattern'],
                'maxItems': policy['maxItems'],
                'expectedRevision': policy['revision'],
            }
        },
    )['ok']
    for text in ('\n'.join(f'第 {i} 行' for i in range(80)), EDIT_SAMPLE):
        assert invoke('create_text', {'text': text, 'collectionId': None})['ok']
    wait(
        lambda: execute('return document.querySelectorAll(".clip-row").length >= 2'),
        'initial opt-out rows rendered',
    )
    execute('document.querySelector(".history-scroll").focus({ preventScroll: true }); return true')
    assert execute('return document.activeElement === document.querySelector(".history-scroll")')
    dispatch_key(execute, '.history-scroll', 'j', code='KeyJ')
    assert execute('return document.querySelectorAll(".clip-row.selected").length === 0'), 'vi mode off must ignore j'
    dispatch_key(execute, '.history-scroll', 'i', code='KeyI')
    assert execute('return !document.querySelector(".clip-editor")'), 'vi mode off must ignore i'
    # Non-Vi printable keys start a search. Restore both rows before editing.
    click('.search-clear-btn')
    open_editor(execute, click, wait, 1)
    assert execute("""
        const t = document.activeElement;
        return !document.querySelector('[data-testid=editor-vi-mode]') && t.selectionStart === t.value.length
            && t.scrollTop > 0 && t.scrollTop + t.clientHeight >= t.scrollHeight - 1;
    """), 'ordinary editor places the caret at the visible end of long text'
    assert not dispatch_key(execute, None, 'h', code='KeyH')['prevented']
    execute('document.activeElement.setSelectionRange(0,0)')
    dispatch_key(execute, None, 'Escape')
    wait(lambda: execute('return !document.querySelector(".clip-editor")'), 'ordinary editor closes')
    open_editor(execute, click, wait, 1)
    assert caret(execute) == [0, 0], 'restore offset zero without Vi'
    dispatch_key(execute, None, 'Escape')
    wait(lambda: execute('return !document.querySelector(".clip-editor")'), 'ordinary editor reopened and closed')

    # 2. Settings > Shortcuts > Window shortcuts: toggle works even with an invalid standard-binding draft,
    #    preserves unsaved draft, and Restore + Save preserves viMode.
    click('[data-testid="footer-settings"]')
    click('[data-settings-page="keyboard"]')
    wait(
        lambda: execute('return document.querySelector("#history-vi-mode") && !document.querySelector("#history-vi-mode").disabled'),
        'vi mode toggle ready in settings',
    )
    assert execute('return document.querySelector("#history-vi-mode").checked === false')

    # Record a conflicting binding into the standard draft (copy = Space -> conflicts with preview = Space).
    click('[aria-label="修改回粘或复制快捷键"]')
    execute(
        '''
        const btn = document.querySelector('[aria-label="修改回粘或复制快捷键"]');
        btn.dispatchEvent(new KeyboardEvent('keydown', { key: ' ', code: 'Space', bubbles: true, cancelable: true }));
        return true;
        '''
    )
    wait(
        lambda: execute('return document.querySelector("[data-testid=save-window-keys]").disabled === true'),
        'conflicting standard binding draft disables standard save',
    )
    # Toggling Vi mode ON still succeeds immediately without committing or wiping the conflicting draft.
    click('#history-vi-mode')
    wait(
        lambda: invoke_current('desktop_status')['value']['keyboard']['viMode'] is True,
        'vi mode committed despite conflicting standard binding draft',
    )
    wait(
        lambda: execute('return document.querySelector("#history-vi-mode").checked === true'),
        'vi mode checkbox reflects committed state',
    )
    assert execute(
        'return document.querySelector("[aria-label=修改回粘或复制快捷键]").textContent === "Space"'
    ), 'toggling vi mode must not wipe unsaved standard binding draft'

    # Restore default shortcuts resets draft only and keeps viMode enabled after save.
    click('[aria-labelledby="window-shortcuts-heading"] .form-actions .secondary-button')
    assert execute('return document.querySelector("#history-vi-mode").checked === true')
    click('[data-testid="save-window-keys"]')
    wait(
        lambda: execute(
            'return document.querySelector("[aria-labelledby=window-shortcuts-heading] [role=status]").textContent.includes("已保存")'
        ),
        'restored default bindings saved',
    )
    assert invoke_current('desktop_status')['value']['keyboard']['viMode'] is True

    # Main window picks up viMode via settings-changed.
    close_settings()
    wait(
        lambda: execute_main('return !!document.querySelector("#history-search")'),
        'returned to main window',
    )
    open_editor(execute, click, wait, 0)
    mode = lambda: execute('return document.querySelector("[data-testid=editor-vi-mode]")?.dataset.mode')
    wait(lambda: mode() == 'normal', 'editor inherits Vi mode')
    assert caret(execute) == [len(EDIT_SAMPLE)] * 2, 'new record has its own cursor at the end'
    wait(lambda: execute('return document.querySelector(".cm-lineNumbers")?.textContent.endsWith("5")'),
         'line numbers visible through the last line')
    capture('editor-vi-normal')
    assert not dispatch_key(execute, None, 'h', isComposing=True)['prevented']
    assert not dispatch_key(execute, None, 'Escape', keyCode=229)['prevented']
    assert caret(execute) == [len(EDIT_SAMPLE)] * 2
    def keys(*names):
        subprocess.run(['xdotool', 'key', '--delay', '55', *names], check=True, timeout=5)
    keys('h', 'h', 'i')
    wait(lambda: mode() == 'insert', 'i enters insert mode')
    assert caret(execute) == [len(EDIT_SAMPLE) - 2] * 2
    capture('editor-vi-insert')
    keys('j', 'Escape')
    wait(lambda: mode() == 'normal', 'Escape leaves insert mode without closing')
    edited = EDIT_SAMPLE[:-2] + 'j' + EDIT_SAMPLE[-2:]
    assert vi_text(execute) == edited
    keys('u')
    wait(lambda: vi_text(execute) == EDIT_SAMPLE, 'undo in Vi mode')
    keys('ctrl+r')
    wait(lambda: vi_text(execute) == edited, 'redo in Vi mode')
    # Keyboard shortcuts, toolbar buttons and reset all share one undo history.
    click('.clip-editor .form-actions button:nth-child(3)')
    wait(lambda: vi_text(execute) == EDIT_SAMPLE, 'reset to original')
    keys('u')
    wait(lambda: vi_text(execute) == edited, 'undo reset recovers the draft')
    click('.clip-editor .form-actions button:nth-child(1)')
    wait(lambda: vi_text(execute) == EDIT_SAMPLE, 'undo using toolbar')
    click('.clip-editor .form-actions button:nth-child(2)')
    wait(lambda: vi_text(execute) == edited, 'redo using toolbar')
    keys('g', 'g', 'V', 'j', 'j', 'j')
    wait(lambda: mode() == 'line', 'visual line mode')
    capture('editor-vi-visual')
    keys('greater')
    wait(lambda: vi_text(execute).startswith('  周五'), 'indent selected lines')
    keys('u')
    wait(lambda: vi_text(execute) == edited, 'undo block indentation as one change')
    keys('g', 'g', 'd', 'd', 'd', 'd')
    wait(lambda: vi_text(execute) == edited.split('\n', 2)[2], 'two consecutive line deletes')
    keys('u')
    wait(lambda: vi_text(execute) == edited.split('\n', 1)[1], 'undo only the second delete')
    keys('u')
    wait(lambda: vi_text(execute) == edited, 'undo first delete')
    keys('g', 'g', 'o', 'a', 'b', 'c', 'Escape')
    wait(lambda: vi_text(execute) == edited.replace('\n', '\nabc\n', 1), 'type on a new line')
    keys('0', 'c', 'w', 'x', 'y', 'Escape')
    wait(lambda: vi_text(execute).split('\n')[1] == 'xy', 'replace a word')
    keys('u')
    wait(lambda: vi_text(execute).split('\n')[1] == 'abc', 'one undo restores the entire word')
    keys('u')
    wait(lambda: vi_text(execute) == edited, 'one undo removes the opened line and its text')
    keys('slash', 'j', 'Return')
    wait(lambda: caret(execute) == [edited.index('j')] * 2, 'search in the editor')
    keys('g', 'g', 'l', 'l')
    wait(lambda: caret(execute) == [2, 2], 'Vi movement before save')
    click('.clip-editor button[type=submit]')
    wait(lambda: execute('return !document.querySelector(".clip-editor")'), 'save edited record')
    open_editor(execute, click, wait, 0)
    assert vi_text(execute) == edited
    assert mode() == 'normal' and caret(execute) == [2, 2], 'cursor survives save and revision change'
    # A concurrent change must leave the draft, keyboard focus and undo history intact.
    def pin_first(pinned):
        first = invoke('history_query', {'request': dict(query='', regex=False, offset=0)})['value']['items'][0]
        assert invoke('change_clip_pin', {'request': dict(id=first['id'], expectedRevision=first['revision'], pinned=pinned)})['ok']
    keys('x')
    pin_first(True)
    click('.clip-editor button[type=submit]')
    wait(lambda: execute('return !!document.querySelector(".clip-editor .settings-feedback[role=alert]") && document.activeElement.matches(".cm-content")'),
         'save conflict returns focus to the editor')
    assert vi_text(execute) == edited[:2] + edited[3:]
    keys('u')
    wait(lambda: vi_text(execute) == edited, 'undo after failed save')
    keys('Escape')
    wait(lambda: execute('return !document.querySelector(".clip-editor")'), 'normal-mode Escape closes clean editor')
    pin_first(False)
    print('PASS line numbers, visual indent, search, multi-step undo, toolbar, undoable reset and save conflict')
    print('PASS normal/insert, IME guards, real typing, undo/redo, per-record caret and long text')


def run_post_restart(invoke, invoke_current, execute, execute_main, click, close_settings, wait, env):
    # 3. Persists across restart and opens ready for immediate Vi navigation while keeping search visible.
    assert invoke('desktop_status')['value']['keyboard']['viMode'] is True
    wait(
        lambda: execute(
            'return !document.querySelector("#history-search-panel").hidden && document.activeElement === document.querySelector(".history-scroll") && document.querySelectorAll(".clip-row").length >= 2'
        ),
        'vi mode startup focuses history list while keeping search visible',
    )
    # Navigate immediately on open without clicking or pressing Esc first.
    dispatch_key(execute, None, 'j', code='KeyJ')
    wait(
        lambda: execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "1"'),
        'immediate j navigation on open in vi mode',
    )

    open_editor(execute, click, wait, 0)
    assert caret(execute) == [2, 2], 'cursor survives app restart'
    dispatch_key(execute, None, 'Escape')
    wait(lambda: execute('return !document.querySelector(".clip-editor")'), 'editor closed after restart')
    open_editor(execute, click, wait, 1)
    assert caret(execute) == [0, 0], 'remember caret across Vi setting changes'
    for _ in range(20):
        dispatch_key(execute, None, 'j', code='KeyJ')
    wait(lambda: execute('return document.querySelector(".clip-editor .cm-scroller").scrollTop > 0'), 'Vi motion reveals the caret')
    middle = caret(execute)
    assert middle == [len(''.join(f'第 {i} 行\n' for i in range(20)))] * 2
    dispatch_key(execute, None, 'Escape')
    wait(lambda: execute('return !document.querySelector(".clip-editor")'), 'close long record')
    open_editor(execute, click, wait, 1)
    assert caret(execute) == middle and execute('return document.querySelector(".clip-editor .cm-scroller").scrollTop > 0')
    dispatch_key(execute, None, 'Escape')
    wait(lambda: execute('return !document.querySelector(".clip-editor")'), 'close restored long record')
    print('PASS cursor after restart, Vi scrolling and mid-document restore')

    # Seed 220 records so last item is beyond the first 100-item virtual window.
    ids = []
    for index in range(220):
        created = invoke('create_text', {'text': f'vi-row-{index:03d}', 'collectionId': None})
        assert created['ok'], created
        ids.append(created['value'])
    newest_id = ids[-1]
    total_expected = invoke(
        'history_query',
        {
            'request': {
                'query': '',
                'regex': False,
                'pinnedOnly': False,
                'collectionId': None,
                'kind': None,
                'offset': 0,
                'expectedRevision': None,
            },
            'trash': False,
        },
    )['value']['total']
    assert total_expected >= 222, total_expected
    wait(
        lambda: execute(
            'return document.querySelector(".uc-status-summary")?.textContent === arguments[0] + " 条记录" && document.querySelector(".history-scroll").getAttribute("aria-busy") === "false"',
            [total_expected],
        ),
        'all seeded rows visible in count',
    )

    # 4. j/k movement, repeat, clamping at top, and no shift range implied.
    execute('document.querySelector(".history-scroll").focus({ preventScroll: true }); return true')
    dispatch_key(execute, '.history-scroll', 'g', code='KeyG')
    dispatch_key(execute, '.history-scroll', 'g', code='KeyG')
    wait(lambda: execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "0"'), 'gg selects index 0')
    dispatch_key(execute, '.history-scroll', 'j', code='KeyJ')
    wait(lambda: execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "1"'), 'j moves to index 1')
    dispatch_key(execute, '.history-scroll', 'j', code='KeyJ', repeat=True)
    wait(lambda: execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "2"'), 'repeated j moves to index 2')
    dispatch_key(execute, '.history-scroll', 'k', code='KeyK')
    dispatch_key(execute, '.history-scroll', 'k', code='KeyK')
    dispatch_key(execute, '.history-scroll', 'k', code='KeyK')
    wait(lambda: execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "0"'), 'k clamps at index 0')
    assert execute('return document.querySelectorAll(".clip-row.selected").length === 1')

    # 5. Cross-page jump G without shiftKey loads unloaded tail window, blocks actions during gap, selects exact final ID, and keeps list focus.
    last_index = total_expected - 1
    first_page_before_g = execute(
        'return document.querySelector(".clip-row.selected")?.dataset.clipId'
    )
    assert first_page_before_g == newest_id
    # Dispatch G with shiftKey=False (e.g. CapsLock) AND immediately dispatch dd during gap to verify gap blocking!
    execute(
        '''
        const list = document.querySelector('.history-scroll');
        list.focus({ preventScroll: true });
        list.dispatchEvent(new KeyboardEvent('keydown', { key: 'G', code: 'KeyG', shiftKey: false, bubbles: true, cancelable: true }));
        list.dispatchEvent(new KeyboardEvent('keydown', { key: 'd', code: 'KeyD', bubbles: true, cancelable: true }));
        list.dispatchEvent(new KeyboardEvent('keydown', { key: 'd', code: 'KeyD', bubbles: true, cancelable: true }));
        list.dispatchEvent(new KeyboardEvent('keydown', { key: ' ', code: 'Space', bubbles: true, cancelable: true }));
        return true;
        '''
    )
    wait(
        lambda: execute(
            'return document.querySelector(".clip-row.selected")?.dataset.historyIndex === String(arguments[0])',
            [last_index],
        ),
        'G jumps across unloaded virtual window to final record',
    )
    assert execute('return !document.querySelector(".detail-panel")'), 'Space must be blocked during jump gap'
    assert execute(
        'return document.querySelector(".uc-status-summary")?.textContent === arguments[0] + " 条记录"',
        [total_expected],
    ), 'dd must be blocked during jump gap'
    assert execute(
        'return document.activeElement === document.querySelector(".history-scroll") || !!document.activeElement?.matches?.("[data-row-main]")'
    ), 'usable list focus preserved after virtual jump'

    # 6. gg jumps back to index 0; held g repeat does not re-trigger or leave a stuck prefix.
    dispatch_key(execute, None, 'g', code='KeyG')
    dispatch_key(execute, None, 'g', code='KeyG', repeat=True)  # held 1st key ignored!
    assert execute(
        'return document.querySelector(".clip-row.selected")?.dataset.historyIndex === String(arguments[0])',
        [last_index],
    ), 'held first g must not complete gg'
    dispatch_key(execute, None, 'g', code='KeyG')
    dispatch_key(execute, None, 'g', code='KeyG', repeat=True)  # held 2nd key after completion ignored!
    wait(
        lambda: execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "0"'),
        'gg returns to index 0',
    )
    # One more g should only start a prefix (not fire gg immediately because held repeat did not start a prefix).
    dispatch_key(execute, None, 'j', code='KeyJ')
    wait(lambda: execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "1"'), 'j after gg')
    dispatch_key(execute, None, 'g', code='KeyG')
    assert execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "1"')
    # Unrelated key clears prefix and keeps normal behavior.
    dispatch_key(execute, None, 'ArrowDown', code='ArrowDown')
    wait(lambda: execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "2"'), 'unrelated ArrowDown clears g prefix and moves down')
    # Timeout (>1s) expires prefix.
    dispatch_key(execute, None, 'g', code='KeyG')
    time.sleep(1.1)
    dispatch_key(execute, None, 'g', code='KeyG')
    assert execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "2"'), 'expired g prefix must not trigger gg'
    dispatch_key(execute, None, 'Escape', code='Escape')  # clears g prefix (note: search is visible -> hides search)
    wait(lambda: execute('return document.querySelector("#history-search-panel").hidden === true'), 'Escape hides search from list')

    # 7. Request race: G followed by competing focus loss / gg discards stale target.
    dispatch_key(execute, '.history-scroll', 'G', code='KeyG', shiftKey=False)
    dispatch_key(execute, '.history-scroll', 'g', code='KeyG')
    dispatch_key(execute, '.history-scroll', 'g', code='KeyG')
    wait(lambda: execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "0"'), 'gg supersedes pending G')
    time.sleep(0.3)
    assert execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "0"'), 'stale G did not overwrite index 0'

    # 8. / opens search, preserves query when already visible, IME Escape stays in search, 1st real Escape returns to list preserving query, 2nd hides search.
    dispatch_key(execute, '.history-scroll', '/', code='Slash')
    wait(
        lambda: execute(
            'return !document.querySelector("#history-search-panel").hidden && document.activeElement === document.querySelector("#history-search")'
        ),
        '/ opens and focuses search',
    )
    execute(
        '''
        const input = document.querySelector('#history-search');
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(input, 'vi-row-01');
        input.dispatchEvent(new Event('input', { bubbles: true }));
        return true;
        '''
    )
    wait(
        lambda: execute('return document.querySelector(".uc-status-summary")?.textContent === "10 条记录" && document.querySelector(".history-scroll").getAttribute("aria-busy") === "false"'),
        'filtered search shows 10 rows',
    )
    # IME Escape (keyCode 229) must not leave search.
    dispatch_key(execute, '#history-search', 'Escape', code='Escape', keyCode=229)
    assert execute('return document.activeElement === document.querySelector("#history-search")'), 'IME Escape stays in search'
    # First real Escape returns focus to history preserving query and filtered results.
    dispatch_key(execute, '#history-search', 'Escape', code='Escape')
    wait(lambda: execute('return document.activeElement === document.querySelector(".history-scroll")'), 'first Escape returns focus to history list')
    assert execute('return document.querySelector("#history-search").value === "vi-row-01"')
    dispatch_key(execute, '.history-scroll', 'Escape', code='Escape', repeat=True)
    assert execute('return !document.querySelector("#history-search-panel").hidden && document.querySelector("#history-search").value === "vi-row-01"'), 'held Escape keeps the query after focus moves'
    # Navigate filtered results with G / gg.
    dispatch_key(execute, '.history-scroll', 'G', code='KeyG')
    wait(lambda: execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "9"'), 'G jumps to last filtered result')
    dispatch_key(execute, '.history-scroll', 'g', code='KeyG')
    dispatch_key(execute, '.history-scroll', 'g', code='KeyG')
    wait(lambda: execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "0"'), 'gg jumps to first filtered result')
    # / when search is already visible focuses search while preserving query.
    dispatch_key(execute, '.history-scroll', '/', code='Slash')
    assert execute('return document.activeElement === document.querySelector("#history-search") && document.querySelector("#history-search").value === "vi-row-01"')

    # Empty filtered results: j/k/gg/G/dd/yy/p/i are safe no-ops.
    execute(
        '''
        const input = document.querySelector('#history-search');
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(input, 'no-such-vi-match-99999');
        input.dispatchEvent(new Event('input', { bubbles: true }));
        return true;
        '''
    )
    wait(
        lambda: execute('return document.querySelectorAll(".clip-row").length === 0 && document.querySelector(".history-scroll").getAttribute("aria-busy") === "false"'),
        'empty filtered state',
    )
    dispatch_key(execute, '#history-search', 'Escape', code='Escape')
    assert execute('return document.activeElement === document.querySelector(".history-scroll")')
    for key in ['j', 'k', 'G', 'p', 'i']:
        dispatch_key(execute, '.history-scroll', key)
    dispatch_key(execute, '.history-scroll', 'g')
    dispatch_key(execute, '.history-scroll', 'g')
    dispatch_key(execute, '.history-scroll', 'd')
    dispatch_key(execute, '.history-scroll', 'd')
    # Second Escape from list hides search and clears query.
    dispatch_key(execute, '.history-scroll', 'Escape', code='Escape')
    wait(
        lambda: execute(
            'return document.querySelector("#history-search-panel").hidden === true && document.querySelector(".uc-status-summary")?.textContent === arguments[0] + " 条记录"',
            [total_expected],
        ),
        'second Escape closes search and restores full history',
    )

    # 9. Grid view navigation.
    click('.uc-stream-view-btn')
    wait(lambda: execute('return document.querySelector(".history-scroll").classList.contains("clip-grid")'), 'grid view active')
    execute('document.querySelector(".history-scroll").focus({ preventScroll: true }); return true')
    dispatch_key(execute, '.history-scroll', 'g', code='KeyG')
    dispatch_key(execute, '.history-scroll', 'g', code='KeyG')
    wait(lambda: execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "0"'), 'grid gg')
    dispatch_key(execute, '.history-scroll', 'j', code='KeyJ')
    wait(lambda: execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "1"'), 'grid j moves one logical card')
    dispatch_key(execute, '.history-scroll', 'k', code='KeyK')
    wait(lambda: execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "0"'), 'grid k moves back')
    click('.uc-stream-view-btn')
    wait(lambda: execute('return !document.querySelector(".history-scroll").classList.contains("clip-grid")'), 'list view restored')

    # 10. Highlighted row with empty explicit selection: dd is no-op, i opens ClipEditor and restores focus, yy/p work.
    execute('document.querySelector(".history-panel").click(); return true')
    wait(lambda: execute('return document.querySelectorAll(".clip-row.selected").length === 0'), 'explicit selection cleared')
    dispatch_key(execute, '.history-scroll', 'd', code='KeyD')
    dispatch_key(execute, '.history-scroll', 'd', code='KeyD')
    assert execute(
        'return document.querySelector(".uc-status-summary")?.textContent === arguments[0] + " 条记录"',
        [total_expected],
    ), 'dd must require explicit selection'

    # i opens ClipEditor for current highlighted row and restores focus on close; repeat is ignored.
    dispatch_key(execute, '.history-scroll', 'i', code='KeyI', repeat=True)
    assert execute('return !document.querySelector(".clip-editor")'), 'repeated i must not open editor'
    dispatch_key(execute, '.history-scroll', 'i', code='KeyI')
    wait(lambda: execute('return document.activeElement.matches(".clip-editor .cm-content")'), 'i opens clip editor')
    click('[aria-label="关闭面板"]')
    wait(lambda: execute('return !document.querySelector(".clip-editor") && document.activeElement === document.querySelector(".history-scroll")'), 'closing editor restores focus to list')

    # A separately selected row cannot override the row that has keyboard focus.
    execute('document.querySelector(\'[data-history-index="0"] [data-row-main]\').click(); return true')
    execute('document.querySelector(\'[data-history-index="1"] [data-row-main]\').focus(); return true')
    dispatch_key(execute, None, 'i', code='KeyI')
    wait(lambda: vi_text(execute) == 'vi-row-218', 'i edits the focused row')
    dispatch_key(execute, None, 'Escape', code='Escape')
    wait(lambda: execute('return document.activeElement.closest("[data-history-index]")?.dataset.historyIndex === "1"'), 'editor returns focus to its row')
    dispatch_key(execute, None, 'd', code='KeyD')
    dispatch_key(execute, None, 'd', code='KeyD')
    assert execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "0"'), 'dd does not remove a different selected row'
    execute('document.querySelector(".history-scroll").focus({ preventScroll: true }); return true')

    # yy copies current highlighted row, p pastes/falls back to copy.
    dispatch_key(execute, '.history-scroll', 'y', code='KeyY')
    dispatch_key(execute, '.history-scroll', 'y', code='KeyY')
    wait(lambda: execute('return !!document.querySelector(".toast")'), 'yy triggers copy toast')
    click('[aria-label="关闭提示"]')
    dispatch_key(execute, '.history-scroll', 'p', code='KeyP')
    wait(lambda: execute('return !!document.querySelector(".toast")'), 'p triggers paste/fallback toast')
    click('[aria-label="关闭提示"]')

    # 11. Explicit single selection: dd deletes exactly one record with Undo; Space previews.
    dispatch_key(execute, '.history-scroll', 'g', code='KeyG')
    dispatch_key(execute, '.history-scroll', 'g', code='KeyG')
    wait(lambda: execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "0"'), 'explicitly selected index 0')
    dispatch_key(execute, '.history-scroll', ' ', code='Space')
    wait(lambda: execute('return !!document.querySelector(".detail-panel")'), 'Space opens preview')
    # Inside preview, Vi keys do nothing.
    dispatch_key(execute, None, 'd', code='KeyD')
    dispatch_key(execute, None, 'd', code='KeyD')
    dispatch_key(execute, None, 'Escape', code='Escape')
    wait(lambda: execute('return !document.querySelector(".detail-panel")'), 'Escape closes preview')

    # Non-row control (.row-more) ignores Vi keys.
    execute('document.querySelector(".clip-row .row-more").focus({ preventScroll: true }); return true')
    dispatch_key(execute, '.clip-row .row-more', 'i', code='KeyI')
    assert execute('return !document.querySelector(".clip-editor")'), 'non-row control ignores vi i'
    execute('document.querySelector(".history-scroll").focus({ preventScroll: true }); return true')

    # Explicit document text selection blocks Vi keys.
    execute(
        '''
        const range = document.createRange();
        const el = document.querySelector('.clip-excerpt');
        range.selectNodeContents(el);
        const sel = window.getSelection();
        sel.removeAllRanges();
        sel.addRange(range);
        return true;
        '''
    )
    dispatch_key(execute, '.history-scroll', 'j', code='KeyJ')
    assert execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "0"'), 'explicit text selection blocks vi j'
    execute('window.getSelection().removeAllRanges(); return true')

    # dd deletes exactly one explicitly selected row and undo restores it.
    dispatch_key(execute, '.history-scroll', 'd', code='KeyD')
    dispatch_key(execute, '.history-scroll', 'd', code='KeyD')
    wait(
        lambda: execute(
            'return document.querySelector(".uc-status-summary")?.textContent === arguments[0] + " 条记录" && !!document.querySelector(".toast .text-button")',
            [total_expected - 1],
        ),
        'dd moves single selected record to Trash with undo',
    )
    click('.toast .text-button')
    wait(
        lambda: execute(
            'return document.querySelector(".uc-status-summary")?.textContent === arguments[0] + " 条记录"',
            [total_expected],
        ),
        'undo restores dd record',
    )

    # 12. Multi-selection: yy copies compatible selection; dd / i / p do nothing.
    dispatch_key(execute, '.history-scroll', 'g', code='KeyG')
    dispatch_key(execute, '.history-scroll', 'g', code='KeyG')
    wait(lambda: execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "0"'), 're-select index 0')
    dispatch_key(execute, '.history-scroll', 'ArrowDown', code='ArrowDown', shiftKey=True)
    wait(lambda: execute('return document.querySelectorAll(".clip-row.selected").length === 2'), 'two rows selected')
    dispatch_key(execute, '.history-scroll', 'i', code='KeyI')
    assert execute('return !document.querySelector(".clip-editor")'), 'multi-selection blocks vi i'
    dispatch_key(execute, '.history-scroll', 'd', code='KeyD')
    dispatch_key(execute, '.history-scroll', 'd', code='KeyD')
    assert execute(
        'return document.querySelector(".uc-status-summary")?.textContent === arguments[0] + " 条记录"',
        [total_expected],
    ), 'multi-selection blocks vi dd'
    rev_before_yy = execute('return document.querySelector(".clip-row")?.dataset.clipRevision')
    dispatch_key(execute, '.history-scroll', 'y', code='KeyY')
    dispatch_key(execute, '.history-scroll', 'y', code='KeyY')
    wait(lambda: execute('return !!document.querySelector(".toast")'), 'multi-selection yy copies')
    click('[aria-label="关闭提示"]')
    wait(
        lambda: execute(
            'return document.querySelector(".clip-row")?.dataset.clipRevision !== arguments[0] && document.querySelector(".history-scroll").getAttribute("aria-busy") === "false"',
            [rev_before_yy],
        ),
        'history revision settled after multi-selection yy',
    )

    # 13. Trash view blocks vi copy/paste/delete/edit.
    execute('document.querySelector(".history-scroll").focus({ preventScroll: true }); return true')
    dispatch_key(execute, '.history-scroll', 'g', code='KeyG')
    dispatch_key(execute, '.history-scroll', 'g', code='KeyG')
    wait(lambda: execute('return document.querySelectorAll(".clip-row.selected").length === 1'), 'single row before moving to trash')
    dispatch_key(execute, '.history-scroll', 'd', code='KeyD')
    dispatch_key(execute, '.history-scroll', 'd', code='KeyD')
    wait(
        lambda: execute(
            'return document.querySelector(".uc-status-summary")?.textContent === arguments[0] + " 条记录"',
            [total_expected - 1],
        ),
        'record moved to trash',
    )
    click('[aria-label="关闭提示"]')
    dispatch_key(execute, '.history-scroll', '/', code='Slash')
    click('[aria-label="历史范围"]')
    click('.action-menu button[value="trash"]')
    wait(
        lambda: execute('return document.querySelectorAll(".clip-row").length === 1 && document.querySelector(".history-scroll").getAttribute("aria-busy") === "false"'),
        'trash view loaded',
    )
    execute('document.querySelector(".history-scroll").focus({ preventScroll: true }); return true')
    dispatch_key(execute, '.history-scroll', 'g', code='KeyG')
    dispatch_key(execute, '.history-scroll', 'g', code='KeyG')
    wait(lambda: execute('return document.querySelectorAll(".clip-row.selected").length === 1'), 'trash item selected')
    for seq in [('y', 'y'), ('p',), ('d', 'd'), ('i',)]:
        for key in seq:
            dispatch_key(execute, '.history-scroll', key)
    assert execute('return !document.querySelector(".clip-editor") && !document.querySelector(".toast") && document.querySelectorAll(".clip-row").length === 1'), 'no vi copy/paste/delete/edit in Trash'
    click('[aria-label="历史范围"]')
    click('.action-menu button[value="all"]')
    wait(
        lambda: execute(
            'return document.querySelector(".uc-status-summary")?.textContent === arguments[0] + " 条记录"',
            [total_expected - 1],
        ),
        'returned to all history',
    )

    # 14. Wake retains selection and viewport.
    execute('document.querySelector(".history-scroll").focus({ preventScroll: true }); return true')
    for _ in range(12):
        dispatch_key(execute, '.history-scroll', 'j', code='KeyJ')
    wait(lambda: execute('return document.querySelector(".clip-row.selected")?.dataset.historyIndex === "12"'), 'selected row 12')
    before_wake = execute(
        'const v = document.querySelector(".history-scroll"); return { id: document.querySelector(".clip-row.selected")?.dataset.clipId, top: v.scrollTop };'
    )
    assert invoke('hide_main_window')['ok']
    wait(lambda: execute('return !document.hasFocus()'), 'native window actually hides')
    subprocess.run(['xdotool', 'key', 'ctrl+shift+v'], env=env, check=True, timeout=5)
    wait(lambda: execute('return document.hasFocus()'), 'global shortcut restores focus')
    after_wake = execute(
        'const v = document.querySelector(".history-scroll"); return { id: document.querySelector(".clip-row.selected")?.dataset.clipId, top: v.scrollTop, active: document.activeElement === v || !!document.activeElement?.matches?.("[data-row-main]") };'
    )
    assert after_wake['id'] == before_wake['id'] and abs(after_wake['top'] - before_wake['top']) <= 1 and after_wake['active'], (before_wake, after_wake)

    # 15. Opt-out disables Vi mode immediately.
    click('[data-testid="footer-settings"]')
    click('[data-settings-page="keyboard"]')
    wait(lambda: execute('return document.querySelector("#history-vi-mode")?.checked === true'), 'vi mode toggle visible')
    click('#history-vi-mode')
    wait(lambda: invoke_current('desktop_status')['value']['keyboard']['viMode'] is False, 'vi mode disabled')
    close_settings()
    wait(lambda: execute_main('return document.querySelector(".history-scroll") !== null'), 'back on main after opt-out')
    execute('document.querySelector(".history-scroll").focus({ preventScroll: true }); return true')
    dispatch_key(execute, '.history-scroll', 'j', code='KeyJ')
    wait(lambda: execute('return document.activeElement === document.querySelector("#history-search") && document.activeElement.value === "j"'),
         'opting out restores type-to-search instead of Vi navigation')

    print(
        'PASS vi-mode: opt-out default, settings/draft/restore persistence, immediate open/wake, empty/grid/filtered/cross-page G/gg/j/k, gap blocking, races, yy/p/dd/i/Space, Trash & guard blocks',
        flush=True,
    )
