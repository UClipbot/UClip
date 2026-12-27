"""Exercise WebKit, Tauri ACLs, a loopback model and disposable clipboard history."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import base64
import json
import os
import subprocess
import threading
import tempfile
from pathlib import Path


def run(invoke, invoke_current, execute, click, wait, switch, close_settings, capture):
    requests = []
    answers = []
    release_response = threading.Event()

    class Model(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            data = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            requests.append((self.path, self.headers.get('Authorization'), data))
            message = answers.pop(0)
            if message is None:
                release_response.wait(timeout=12)
                message = {'content': ''}
            choice = {'message': message, 'finish_reason': 'tool_calls' if 'tool_calls' in message else 'stop'}
            body = json.dumps({'choices': [choice]}).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            try:
                self.wfile.write(body)
            except (BrokenPipeError, ConnectionResetError):
                # The pause test cancels the HTTP request while this reply is held.
                if not release_response.is_set():
                    raise

    def action(command, **arguments):
        result = invoke(command, arguments)
        assert result['ok'], result
        return result['value']

    def field(selector, text):
        execute("""const e = document.querySelector(arguments[0]);
            Object.getOwnPropertyDescriptor(Object.getPrototypeOf(e), 'value').set.call(e, arguments[1]);
            e.dispatchEvent(new Event('input', {bubbles:true}));""", [selector, text])

    def shown(selector):
        wait(lambda: execute('return !!document.querySelector(arguments[0])?.getClientRects().length', [selector]), selector, 6)

    def select(selector, value):
        assert execute("""const e = document.querySelector(arguments[0]);
            e.value = arguments[1];
            if (e.disabled || e.value !== arguments[1]) return false;
            e.dispatchEvent(new Event('change', {bubbles:true}));
            return true;""", [selector, value]), (selector, value)

    def check_split(left):
        assert execute('''
            const list = document.querySelector(arguments[0]);
            const panel = document.querySelector('#ai-assistant-panel');
            const a = list.getBoundingClientRect(), b = panel.getBoundingClientRect();
            const log = panel.querySelector('[role=log]').getBoundingClientRect();
            const input = panel.querySelector('#ai-prompt-input').getBoundingClientRect();
            return a.width > 0 && a.right <= b.left && b.right <= innerWidth &&
                parseFloat(getComputedStyle(panel).borderInlineStartWidth) >= 1 &&
                a.bottom > b.top && a.top < b.bottom && b.bottom <= innerHeight &&
                log.height > 0 && log.bottom <= input.top && input.bottom <= b.bottom &&
                panel.scrollWidth <= panel.clientWidth && list.scrollWidth <= list.clientWidth;
        ''', [left]), f'Expected {left} to the left of the assistant with the input visible'

    results = '[data-testid=ai-search-results]'
    row = results + ' [data-row-main]'

    def press_row(code, ctrl=False, selector=row):
        execute("""const row = document.querySelector(arguments[0]);
            row.focus();
            row.dispatchEvent(new KeyboardEvent('keydown',
              {key:arguments[1],code:arguments[1],ctrlKey:arguments[2],bubbles:true,cancelable:true}));""",
            [selector, code, ctrl])

    def add_to_ai():
        draft = execute('return document.querySelector("#ai-prompt-input")?.value ?? ""')
        click('.clip-row.selected .row-more')
        shown('[data-testid=add-to-ai]')
        click('[data-testid=add-to-ai]')
        shown('[data-testid=ai-attachment-card]')
        assert execute('''
            const field = document.querySelector('#ai-prompt-input');
            const cards = document.querySelector('[data-testid=ai-attached-clip]');
            return field.value === arguments[0] && !cards.closest('.ai-input-box') &&
                cards.getBoundingClientRect().bottom <= field.getBoundingClientRect().top;
        ''', [draft]), 'Expected attachment previews above the input with the draft unchanged'

    def transcript():
        return execute('return document.querySelector("#ai-assistant-panel [role=log]").innerText')

    def history(trash=False):
        query = dict(query='', regex=False, offset=0, kind=None, collectionId=None, expectedRevision=None)
        return action('history_query', request=query, trash=trash)['items']

    def submit(prompt, message, selector):
        answers.append(message)
        field('#ai-prompt-input', prompt)
        click('[data-testid=ai-send]')
        wait(lambda: not execute('return !!document.querySelector("[data-testid=ai-cancel]")'), 'AI response')
        shown(selector)

    def tool(name, **filters):
        arguments = filters if name in ('ask_user', 'run_script') else {'kind': 'text', **filters}
        call = dict(name=name, arguments=json.dumps(arguments))
        return {'content': None, 'tool_calls': [{'type': 'function', 'function': call, 'id': 'call_1'}]}

    assert not action('ai_settings')['enabled']
    assert not action('ai_settings')['allowScripts']
    assert not invoke('save_ai_settings', {})['ok']
    prefs = action('get_settings')
    action('update_settings', request=dict(theme='light', language='zh-CN', expectedRevision=prefs['revision']))
    for text in ['临时 · 上周的会议链接', '临时 · 设计稿预览地址', '项目周报草稿', '临时 · 置顶保留']:
        action('create_text', text=text)
    pinned = history()[0]
    action('change_clip_pin', request=dict(id=pinned['id'], expectedRevision=pinned['revision'], pinned=True))
    shown('[data-row-main]')
    click('.search-toggle')
    shown('#history-search')
    field('#history-search', '临时')
    assert not execute('return !!document.querySelector("[data-testid=footer-ai]")')
    capture('ai-setup')
    action('open_ai_settings')
    wait(lambda: switch('settings'), 'AI settings')
    shown('[data-testid=ai-settings-page]')
    assert not invoke_current('confirm_ai_trash', {'token': 'test'})['ok']
    assert not invoke_current('confirm_ai_script', {'requestId':'req', 'token':'test'})['ok']
    click('[data-settings-page=sync]')
    shown('#sync-heading')
    action('open_ai_settings')
    shown('[data-testid=ai-settings-page]')

    shown('#ai-cli-path')
    assert execute('return document.querySelector("[data-testid=ai-provider-codex]").ariaChecked') == 'true'
    assert not execute('return !!document.querySelector("#ai-base-url, #ai-api-key")')
    with tempfile.TemporaryDirectory() as directory:
        cli = Path(directory) / 'fixture codex'
        cli.write_text("""#!/usr/bin/python3
import json, sys
prompt = sys.stdin.read()
current = prompt.rsplit("User request:", 1)[-1]
if 'Reply with OK.' not in prompt:
    assert sys.argv[sys.argv.index('--model') + 1] == 'fixture-model'
    assert 'model_reasoning_effort="high"' in sys.argv
if 'Reply with OK.' in prompt:
    assert '--model' not in sys.argv and not any('model_reasoning_effort' in a for a in sys.argv)
    text = 'OK'
elif '失败测试' in current:
    sys.exit(1)
elif '取消测试' in current:
    import time
    time.sleep(15)
    text = json.dumps(dict(kind='text', text='late response'))
elif '查找包含设计稿或周报的记录' in current:
    assert 'regex' in prompt and 'base64' in prompt and '项目周报草稿' not in prompt
    assert '你有哪些功能？' in prompt and 'CLI reply' in prompt
    text = json.dumps(dict(kind='tool', name='search_history', arguments=dict(query='设计稿|周报', regex=True)))
elif '帮我润色这份周报' in current:
    assert 'ask_user' in prompt and '项目周报草稿' in prompt and '会议链接' not in prompt
    if '希望用哪种语气？' in current:
        if '延迟回答测试' in current:
            import time
            time.sleep(15)
        assert '简明正式' in prompt
        text = json.dumps(dict(kind='text', text='本周项目进展汇总'))
    else:
        questions = [dict(title='希望用哪种语气？', options=['简明正式', '轻松活泼'])]
        text = json.dumps(dict(kind='tool', name='ask_user', arguments=dict(questions=questions)))
else:
    assert 'UClip' in prompt and 'search_history' in prompt and 'trash_history' in prompt
    assert '会议链接' not in prompt
    text = json.dumps(dict(kind='text', text='CLI reply'))
print(json.dumps(dict(type='item.completed', item=dict(type='agent_message', text=text))))
print(json.dumps(dict(type='turn.completed')))
""")
        cli.chmod(0o700)
        field('#ai-cli-path', str(cli))
        click('[data-testid=ai-test-connection]')
        shown('.ai-settings-message--ok')
        assert not invoke_current('ai_settings')['value']['enabled']
        click('[data-testid=ai-enable-toggle]')
        click('[data-testid=ai-save-settings]')
        wait(lambda: invoke_current('ai_settings')['value']['enabled'], 'CLI enabled')
        capture('ai-cli-settings')
        close_settings()
        shown('[data-testid=footer-ai]')
        window = subprocess.check_output(
            ['xdotool', 'search', '--onlyvisible', '--name', '^UClip$'], text=True
        ).splitlines()[-1]
        base_width, base_height, list_width = execute('''
            return [innerWidth, innerHeight, document.querySelector('.history-panel').clientWidth];
        ''')
        def geometry():
            raw = subprocess.check_output(['xdotool', 'getwindowgeometry', '--shell', window], text=True)
            return {key:int(value) for key, value in (line.split('=') for line in raw.splitlines())}
        right = execute('return screen.availWidth') - geometry()['WIDTH'] - 20
        for x in (right, 32):
            subprocess.run(['xdotool', 'windowmove', window, str(x), '30'], check=True)
            wait(lambda: abs(geometry()['X'] - x) <= 5, 'position main window')
            click('[data-testid=footer-ai]')
            shown('#ai-prompt-input')
            wait(lambda: execute('return innerWidth') == base_width + 360, 'AI window expanded')
            assert execute('return innerHeight') == base_height
            assert abs(execute('return document.querySelector(".history-panel").clientWidth') - list_width) < 2
            rect = geometry()
            assert rect['X'] + rect['WIDTH'] <= execute('return screen.availWidth') + 2, rect
            if x == 32:
                assert abs(rect['X'] - x) <= 5
                break
            click('[data-testid=footer-ai]')
            wait(lambda: execute('return innerWidth') == base_width and abs(geometry()['X'] - x) <= 5, 'restore normal window')
        if os.environ.get('UCLIP_FIXTURE_WM_PID'):
            action('toggle_window_maximized')
            wait(lambda: action('is_window_maximized') and execute('return innerWidth') > base_width + 360, 'maximize with AI')
            click('[data-testid=footer-ai]')
            assert action('is_window_maximized')
            action('toggle_window_maximized')
            wait(lambda: execute('return innerWidth') == base_width, 'close AI when maximized then restore')
            click('[data-testid=footer-ai]')
            shown('#ai-prompt-input')
            wait(lambda: execute('return innerWidth') == base_width + 360, 'reopen AI after restoring')
        check_split('.history-panel')
        assert execute('''const row = document.querySelector(".history-panel .clip-row");
            const rect = selector => row.querySelector(selector).getBoundingClientRect();
            const badge = row.querySelector(".row-type-badge");
            const actions = rect(".row-actions");
            return badge.title && !badge.textContent.trim() && !!badge.querySelector("svg") &&
                rect(".row-position").bottom <= rect(".row-type-badge").top &&
                rect(".clip-excerpt").width > row.clientWidth * 0.7 &&
                rect(".clip-row-meta").right < actions.left &&
                rect(".row-body-line").bottom <= actions.top;'''), 'compact history row beside AI'
        divider = '.workspace-with-ai [role=separator]'
        shown(divider)
        def panel_width():
            return execute('return document.querySelector("#ai-assistant-panel").getBoundingClientRect().width')
        initial_width = panel_width()
        press_row('ArrowLeft', selector=divider)
        wait(lambda: panel_width() > initial_width, 'transfer width from list to assistant')
        check_split('.history-panel')
        assert execute('return innerWidth') == base_width + 360
        assert execute('return document.querySelector(".history-panel").clientWidth') < list_width
        execute('document.querySelector(arguments[0]).dispatchEvent(new MouseEvent("dblclick", {bubbles:true}))', [divider])
        wait(lambda: panel_width() == initial_width, 'reset the assistant split')
        assert execute('return document.querySelector(".uc-tablist [role=tab][aria-selected=true]").textContent.includes("AI")')
        field('#ai-prompt-input', '切换标签保留草稿')
        click('.uc-tablist [role=tab]:first-child')
        shown('.detail-panel')
        assert execute('return !document.querySelector("#ai-assistant-panel").getClientRects().length')
        click('.uc-tablist [role=tab]:last-child')
        shown('#ai-prompt-input')
        assert execute('return document.querySelector("#ai-prompt-input").value') == '切换标签保留草稿'
        field('#ai-prompt-input', '')
        assert execute('return document.querySelector("#history-search-panel").hidden')
        assert 'Codex' in execute('return document.querySelector(".ai-target-text").innerText')
        shown('#ai-chat-model-select')
        wait(lambda: execute('return !!document.querySelector(\'#ai-chat-model-select option[value="fixture-model"]\')'), 'Codex choices')
        select('#ai-chat-model-select', 'fixture-model')
        assert execute('return [...document.querySelector("#ai-chat-effort").options].map(o=>o.value)') == ['', 'low', 'high']
        select('#ai-chat-effort', 'high')
        assert action('ai_settings')['model'] == ''
        field('#ai-prompt-input', '取消测试')
        click('[data-testid=ai-send]')
        shown('[data-testid=ai-cancel]')
        assert execute('return document.querySelector("#ai-chat-model-select").disabled && document.querySelector("#ai-chat-effort").disabled')
        assert '取消测试' in transcript()
        click('[data-testid=ai-cancel]')
        wait(lambda: '已取消' in transcript(), 'cancellation feedback')
        field('#ai-prompt-input', '你有哪些功能？')
        click('[data-testid=ai-send]')
        shown('[data-testid=ai-result]')
        assert execute('return document.querySelector(".ai-result-text").innerText') == 'CLI reply'
        field('#ai-prompt-input', '尚未发出的草稿')
        press_row('ArrowUp', selector='#ai-prompt-input')
        wait(lambda: execute('return document.querySelector("#ai-prompt-input").value') == '你有哪些功能？', 'recall submitted input')
        press_row('ArrowDown', selector='#ai-prompt-input')
        wait(lambda: execute('return document.querySelector("#ai-prompt-input").value') == '尚未发出的草稿', 'recover draft')
        field('#ai-prompt-input', '查找包含设计稿或周报的记录')
        assert '你有哪些功能？' in transcript() and 'CLI reply' in transcript()
        click('[data-testid=ai-send]')
        shown(row)
        check_split(results)
        assert '查找包含设计稿或周报的记录' in transcript() and 'CLI reply' in transcript()
        assert 'late response' not in transcript()
        shown(results + ' .history-scroll')
        assert not execute('return !!document.querySelector(".ai-result-actions")')
        assert execute('return document.querySelectorAll(arguments[0]).length', [row]) == 2
        assert '正则' in execute('return document.querySelector(".ai-match-filters").innerText')
        click(row)
        shown(results + ' .clip-row.selected')
        selected = execute('return document.querySelector(".clip-row.selected").dataset.clipId')

        def same_selection():
            assert execute('return document.querySelector(arguments[0])?.dataset.clipId', [results + ' .clip-row.selected']) == selected
            assert execute('return document.querySelectorAll(arguments[0]).length', [row]) == 2

        field('#ai-prompt-input', '取消测试')
        click('[data-testid=ai-send]')
        shown('[data-testid=ai-cancel]')
        same_selection()
        click('[data-testid=ai-cancel]')
        shown('[data-testid=ai-error]')
        same_selection()
        field('#ai-prompt-input', '失败测试')
        click('[data-testid=ai-send]')
        shown('[data-testid=ai-error]')
        same_selection()
        assert not execute('return !!document.querySelector("[data-testid=ai-attached-clip]")')
        add_to_ai()
        assert execute('return document.querySelector("[data-testid=ai-attached-clip]").innerText.includes("项目周报草稿")')
        field('#ai-prompt-input', '帮我润色这份周报')
        click('[data-testid=ai-send]')
        shown('[data-testid=ai-questions]')
        same_selection()
        assert not execute('return !!document.querySelector(".ai-matches, [data-testid=ai-processed-preview]")')
        click('[data-testid=ai-other]')
        field('[data-testid=ai-answer-input]', '延迟回答测试')
        click('[data-testid=ai-submit-answers]')
        shown('[data-testid=ai-cancel]')
        same_selection()
        click('[data-testid=ai-cancel]')
        shown('[data-testid=ai-answer-input]')
        assert execute('return document.querySelector("[data-testid=ai-answer-input]").value') == '延迟回答测试'
        click('[data-testid=ai-option]')
        click('[data-testid=ai-submit-answers]')
        shown('[data-testid=ai-processed-preview]')
        assert '简明正式' in transcript() and '本周项目进展汇总' in transcript()
        assert '延迟回答测试' not in transcript()
        field('#ai-prompt-input', '取消测试')
        click('[data-testid=ai-send]')
        shown('[data-testid=ai-cancel]')
        assert '本周项目进展汇总' in execute('return document.querySelector(".ai-temp-preview-body").textContent')
        click('[data-testid=ai-cancel]')
        shown('[data-testid=ai-error]')
        shown('[data-testid=ai-processed-preview]')
        action('open_ai_settings')
        wait(lambda: switch('settings'), 'disable AI')
        shown('#ai-cli-path')
        wait(lambda: execute('return document.querySelector("[data-testid=ai-enable-toggle]").checked'), 'CLI loaded')
        click('[data-testid=ai-enable-toggle]')
        click('[data-testid=ai-save-settings]')
        wait(lambda: not invoke_current('ai_settings')['value']['enabled'], 'AI disabled')
        close_settings()
        shown('#history-search')
        wait(lambda: execute('return innerWidth') == base_width, 'disabling AI restores width')
        assert execute('return document.querySelector("#history-search").value') == '临时'
        assert not execute('return !!document.querySelector("[data-testid=footer-ai], #ai-assistant-panel")')
    action('open_ai_settings')
    wait(lambda: switch('settings'), 'select API')
    shown('[data-testid=ai-mode-api]')
    wait(lambda: execute('return !document.querySelector("[data-testid=ai-mode-api]").disabled'), 'modes ready')
    click('[data-testid=ai-mode-api]')
    shown('#ai-base-url')
    assert not execute('return !!document.querySelector("#ai-cli-path")')

    with ThreadingHTTPServer(('127.0.0.1', 0), Model) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            click('[data-testid=ai-enable-toggle]')
            field('#ai-base-url', f'http://127.0.0.1:{server.server_port}/v1')
            field('#ai-model', 'demo-model')
            select('#ai-effort', 'low')
            field('#ai-api-key', 'fixture-token')
            answers.append({'content': 'OK'})
            click('[data-testid=ai-test-connection]')
            shown('.ai-settings-message--ok')
            execute('document.querySelector("[data-testid=ai-save-settings]").scrollIntoView({block:"center"})')
            click('[data-testid=ai-save-settings]')
            wait(lambda: invoke_current('ai_settings')['value']['hasKey'], 'settings saved')
            assert requests[-1][2]['reasoning_effort'] == 'low'
            assert invoke_current('ai_settings')['value']['reasoningEffort'] == 'low'
            execute('document.querySelector(".settings-content").scrollTop = 0')
            capture('ai-settings')
            close_settings()
            shown('[data-testid=footer-ai]')
            click('[data-testid=footer-ai]')
            shown('.ai-target-text strong')
            assert 'CLI reply' not in transcript()
            click('[data-testid=footer-ai]')
            wait(lambda: execute('return innerWidth') == base_width, 'assistant finished closing')
            assert execute('return document.querySelector("#history-search").value') == '临时'
            field('#history-search', '')
            wait(lambda: execute('return document.querySelectorAll("[data-row-main]").length') == 4, 'history rows')
            click('[data-testid=footer-ai]')
            shown('.ai-target-text strong')
            field('#ai-prompt-input', '正在输入')
            execute('''const e = document.querySelector('#ai-prompt-input');
                e.dispatchEvent(new KeyboardEvent('keydown', {key:'Enter',code:'Enter',isComposing:true,bubbles:true}));''')
            assert len(requests) == 1
            assert execute('return document.querySelector("#ai-chat-effort").value') == 'low'
            select('#ai-chat-model-select', ' ')
            field('#ai-chat-model', 'temporary-model')
            select('#ai-chat-effort', 'high')
            submit('查找临时记录', tool('search_history', query='临时'), row)
            assert requests[-1][2]['model'] == 'temporary-model'
            assert requests[-1][2]['reasoning_effort'] == 'high'
            assert 'think' not in requests[-1][2]
            assert action('ai_settings')['model'] == 'demo-model'
            select('#ai-chat-model-select', 'demo-model')
            select('#ai-chat-effort', '')
            check_split(results)
            assert '查找临时记录' in transcript() and '本机找到 3 条记录' in transcript()
            assert '上周的会议链接' not in transcript()
            assert execute('return document.querySelector(".uc-statusbar .uc-status-summary").innerText') == '3 条记录'
            assert execute('return document.querySelector(".uc-statusbar .uc-status-view").innerText') == '本机匹配记录'
            assert execute('return document.querySelectorAll(arguments[0]).length', [row]) == 3
            assert not execute('return !!document.querySelector(".ai-confirm-trash")')
            capture('ai-search')
            click(row)
            press_row('Space')
            shown('.detail-panel')
            assert not execute('return !!document.querySelector("#ai-assistant-panel").getClientRects().length')
            wait(lambda: execute('return document.querySelector(".detail-panel").innerText.includes("置顶保留")'), 'AI search preview')
            click('.uc-tablist [role=tab]:last-child')
            shown('#ai-prompt-input')
            shown(row)
            press_row('KeyA', True)
            wait(lambda: execute('return document.querySelectorAll(".clip-row.selected").length') == 3, 'only AI matches selected')
            click(results + ' .row-more')
            shown('[data-testid=move-to-collection]')
            shown('[data-testid=delete-history-item]')
            assert not execute('return !!document.querySelector("[data-testid=edit-clip]")')
            execute('document.activeElement.dispatchEvent(new KeyboardEvent("keydown",{key:"Escape",code:"Escape",bubbles:true}))')
            wait(lambda: not execute('return !!document.querySelector(".action-menu")'), 'menu closed')
            assert len(requests) == 2
            prompt = '删除内容中带有“临时”的文本'
            # Only a structured tool call should trigger a preview, regardless of prompt or prose.
            submit(prompt, {'content': 'trash_history({"query":"临时"})'}, '[data-testid=ai-result]')
            assert 'reasoning_effort' not in requests[-1][2]
            check_split('.history-panel')
            assert '查找临时记录' in str(requests[-1])
            assert '上周的会议链接' not in str(requests[-1])
            assert not execute('return !!document.querySelector(".ai-matches")')
            submit(prompt, tool('trash_history', query=None), '[data-testid=ai-error]')
            assert not execute('return !!document.querySelector(".ai-confirm-trash")')
            report = next(item for item in history() if item['preview'] == '项目周报草稿')
            note = action('update_clip_note', request=dict(
                id=report['id'], expectedRevision=report['revision'], note='临时备注'))
            submit('删除备注包含临时的文本', tool('trash_history', query='临时', field='note'), '.ai-confirm-trash')
            assert execute('return document.querySelectorAll(".ai-match").length') == 1
            preview_row = execute('return document.querySelector(".ai-match").innerText')
            assert '项目周报草稿' in preview_row and '临时备注' in preview_row
            action('edit_clip', request=dict(
                clip=dict(id=report['id'], expectedRevision=note['revision']),
                content=dict(kind='text', value='更新后的项目周报草稿')))
            click('.ai-match')
            shown('.ai-matches [role=alert]')
            assert not execute('return !!document.querySelector(".ai-match-detail")')
            click('.ai-confirm-trash')
            wait(lambda: execute('return document.querySelector(".ai-matches-title").innerText.includes("重新提交")'), 'edited preview')
            assert len(history()) == 4 and not history(True)
            submit('删除不存在的文本', tool('trash_history', query='不存在'), '.ai-matches')
            assert '本机找到 0 条记录' in execute('return document.querySelector(".ai-matches-title").innerText')
            assert not execute('return !!document.querySelector(".ai-confirm-trash")')
            submit(prompt, tool('trash_history', query='临时'), '.ai-confirm-trash')
            assert execute('return document.querySelectorAll(".ai-match").length') == 2
            assert not execute('return !!document.querySelector(".uc-statusbar button")'), 'no history actions during AI Trash review'
            assert '内容含「临时」' in execute('return document.querySelector(".ai-match-filters").innerText')
            assert len(history()) == 4 and not history(True)
            capture('ai-preview')
            click('.ai-match-actions .text-button')
            assert not execute('return !!document.querySelector(".ai-matches")')
            check_split('.history-panel')
            assert len(history()) == 4 and not history(True)
            submit(prompt, tool('trash_history', query='临时'), '.ai-confirm-trash')
            click('.ai-match')
            shown('.ai-match-detail')
            action('create_text', text='临时 · 新增记录')
            click('.ai-confirm-trash')
            wait(lambda: execute('return document.querySelector(".ai-matches-title").innerText.includes("重新提交")'), 'stale preview')
            assert len(history()) == 5 and not history(True)
            submit(prompt, tool('trash_history', query='临时'), '.ai-confirm-trash')
            click('.ai-confirm-trash')
            wait(lambda: len(history(True)) == 3, 'confirmed move')
            wait(lambda: '已将 3 条记录移入回收站' in transcript(), 'confirmation in transcript')
            check_split('.history-panel')
            assert len(history()) == 2 and history()[0]['pinned']
            assert len(requests) == 9
            assert all('项目周报' not in str(req) and '会议链接' not in str(req) for req in requests)
            wait(lambda: execute('return document.querySelectorAll("[data-row-main]").length') == 2, 'remaining rows')
            press_row('KeyA', True, '[data-row-main]')
            wait(lambda: execute('return document.querySelectorAll(".clip-row.selected").length') == 2, 'select two texts')
            add_to_ai()
            # Changing the selection does not replace an explicitly attached group.
            click('[data-row-main]')
            assert execute('return document.querySelectorAll("[data-testid=ai-remove-attached]").length') == 2
            assert execute('''
                const previews = document.querySelectorAll('[data-testid=ai-attachment-card] .ai-attached-excerpt');
                return previews.length === 2 && previews[0].textContent.includes('置顶保留') &&
                    previews[1].textContent.includes('更新后的项目周报草稿');
            ''')
            assert len(requests) == 9
            submit('按顺序概括两条记录', {'content': '两条摘要'}, '[data-testid=ai-processed-preview]')
            assert len(requests) == 10
            content = requests[-1][2]['messages'][-1]['content']
            assert content.index('置顶保留') < content.index('更新后的项目周报草稿')
            assert '临时备注' not in content and report['id'] not in content and '会议链接' not in content
            assert not execute('return !!document.querySelector("[data-testid=ai-attached-clip]")')
            click('[data-testid=footer-ai]')
            wait(lambda: not execute('return !!document.querySelector("#ai-assistant-panel")?.getClientRects().length'), 'close before adding a record')
            wait(lambda: execute('return innerWidth') == base_width, 'collapse after batch')
            click('.clip-row:last-of-type [data-row-main]')
            add_to_ai()
            wait(lambda: execute('return innerWidth') == base_width + 360, 'item menu reopens the assistant')
            assert '两条摘要' in transcript()
            assert len(requests) == 10
            submit('翻译成英文', {'content': 'Weekly report draft'}, '[data-testid=ai-copy-result]')
            assert '翻译成英文' in transcript() and 'Weekly report draft' in transcript()
            assert execute('return document.querySelector(".history-panel").innerText.includes("Weekly report draft")')
            path, auth, body = requests[-1]
            assert path == '/v1/chat/completions' and auth == 'Bearer fixture-token'
            schemas = {t['function']['name']: t['function']['parameters']['properties'] for t in body['tools']}
            assert set(schemas) == {'search_history', 'trash_history', 'ask_user', 'run_script'}
            assert 'questions' in schemas['ask_user']
            assert {'format', 'regex'} <= schemas['search_history'].keys()
            assert not {'format', 'regex'}.intersection(schemas['trash_history'])
            assert '项目周报草稿' in body['messages'][-1]['content']
            assert '置顶保留' not in str(body)
            capture('ai-text')
            click('[data-testid=ai-copy-result]')
            wait(lambda: subprocess.run(['xclip', '-selection', 'clipboard', '-o'], capture_output=True, timeout=3).stdout == b'Weekly report draft', 'clipboard result')
            assert len(history()) == 2
            click('[data-testid=ai-save-result]')
            wait(lambda: len(history()) == 3, 'saved new record')
            wait(lambda: not execute('return !!document.querySelector("[data-testid=ai-processed-preview]")'), 'temporary preview cleared')
            assert any(i['preview'] == 'Weekly report draft' for i in history())
            assert not execute('return !!document.querySelector("[data-testid=ai-attached-clip]")')
            encoded = 'SGVsbG8sIFVDbGlwIQ=='
            action('create_text', text=encoded)
            action('create_text', text='这段说明提到了 Base64，但内容没有经过编码。')
            submit('查找 Base64 编码的记录', tool('search_history', format='base64'), row)
            assert execute('return document.querySelectorAll(arguments[0]).length', [row]) == 1
            assert encoded in execute('return document.querySelector(arguments[0]).innerText', [row])
            assert 'base64' in execute('return document.querySelector(".ai-match-filters").innerText').lower()
            assert encoded not in str(requests) and '这段说明' not in str(requests)
            assert not execute('return !!document.querySelector(".ai-confirm-trash")')
            capture('ai-format-search')
            # Use the same row menu and keyboard paths as ordinary history. No extra AI calls.
            before = len(requests)
            click(row)
            press_row('KeyC', True)
            wait(lambda: subprocess.run(['xclip', '-selection', 'clipboard', '-o'], capture_output=True, timeout=3).stdout == encoded.encode(), 'copy search result')
            execute('document.querySelector(arguments[0]).dispatchEvent(new MouseEvent("contextmenu",{bubbles:true,cancelable:true}))', [row])
            shown('[data-testid=edit-clip]')
            shown('[data-testid=edit-note]')
            assert not execute('return !!document.querySelector("[data-testid=toggle-pin]")')
            capture('ai-result-menu')
            press_row('Escape', selector='.action-menu button')
            click(results + ' .row-pin')
            wait(lambda: execute('return document.querySelector(arguments[0]).textContent.includes("置顶")', [row]), 'pin refreshed')
            click(row)
            click(results + ' .row-pin')
            wait(lambda: execute('return !document.querySelector(arguments[0]).textContent.includes("置顶")', [row]), 'unpin refreshed')
            click(row)
            press_row('Delete')
            shown(results + ' .empty-state')
            shown('.toast .text-button')
            click('.toast .text-button')
            shown(row)
            click(row)
            click(results + ' .row-more')
            click('[data-testid=edit-clip]')
            shown('.clip-editor textarea')
            field('.clip-editor textarea', '现在已经不是编码文本了')
            click('.clip-editor button[type=submit]')
            shown(results + ' .empty-state')
            assert len(requests) == before
            click(results + ' .ai-matches-title button')
            shown('.history-panel [data-row-main]')
            assert not execute('return !!document.querySelector(arguments[0])', [results])
            # Start with an empty conversation so a question and both ways to answer are visible.
            shown('#ai-prompt-input')
            field('#ai-prompt-input', '/new')
            click('[data-testid=ai-send]')
            shown('.ai-thread-empty')
            ask = '帮我查一下之前复制的资料'
            first = dict(title='要查找哪类资料？', options=['项目周报', '会议记录', '设计稿'])
            submit(ask, tool('ask_user', questions=[first]), '[data-testid=ai-questions]')
            before = len(requests)
            assert execute('return document.querySelector("[data-testid=ai-submit-answers]").disabled')
            click('[data-testid=ai-option]')
            assert not execute('return document.querySelector("[data-testid=ai-submit-answers]").disabled')
            capture('ai-choice')
            click('[data-testid=ai-other]')
            shown('[data-testid=ai-answer-input]')
            field('[data-testid=ai-answer-input]', '  ')
            assert execute('return document.querySelector("[data-testid=ai-submit-answers]").disabled')
            field('[data-testid=ai-answer-input]', '  产品需求文档  ')
            execute('''document.querySelector("[data-testid=ai-answer-input]").dispatchEvent(
                new KeyboardEvent("keydown", {key:"Enter", code:"Enter", isComposing:true, bubbles:true}));''')
            assert len(requests) == before
            capture('ai-other')
            answers.append({'content': ''})
            click('[data-testid=ai-submit-answers]')
            shown('[data-testid=ai-error]')
            assert execute('return document.querySelector("[data-testid=ai-answer-input]").value.trim()') == '产品需求文档'
            assert [m['role'] for m in requests[-1][2]['messages']] == ['system', 'user', 'assistant', 'user']
            assert [m['content'] for m in requests[-1][2]['messages'][1:]] == [ask, first['title'], '产品需求文档']
            assert 'Weekly report draft' not in str(requests[-1])
            click('[data-testid=ai-option]')
            second = [dict(title='匹配哪个字段？', options=['正文', '备注']), dict(title='还有什么条件？')]
            answers.append(tool('ask_user', questions=second))
            click('[data-testid=ai-submit-answers]')
            wait(lambda: second[1]['title'] in transcript(), 'next questions')
            click('[data-testid=ai-option]')
            assert execute('return document.querySelector("[data-testid=ai-submit-answers]").disabled')
            field('[data-testid=ai-answer-input]', '只看文本')
            answers.append(tool('search_history', query='项目周报', field='content'))
            click('[data-testid=ai-submit-answers]')
            shown(row)
            assert [m['content'] for m in requests[-1][2]['messages'][1:]] == [
                ask, first['title'], '项目周报', second[0]['title'], '正文', second[1]['title'], '只看文本']
            assert '产品需求文档' not in str(requests[-1])
            assert not execute('return !!document.querySelector("[data-testid=ai-questions]")')
            assert '只看文本' in transcript() and '本机找到 1 条记录' in transcript()
            check_split(results)
            capture('ai-answered')
            subprocess.run(['xdotool', 'windowsize', window, '480', '390'], check=True)
            wait(lambda: execute('return innerWidth === 480 && innerHeight === 390'), 'compact AI window')
            check_split(results)
            capture('ai-compact')
            submit('再问我一次', tool('ask_user', questions=[first]), '[data-testid=ai-questions]')
            before = len(requests)
            execute('document.querySelector("[data-testid=ai-other]").scrollIntoView({block:"center"})')
            click('[data-testid=ai-other]')
            field('[data-testid=ai-answer-input]', '不发送的草稿')
            assert execute('''const log = document.querySelector(".ai-thread");
                return log.scrollWidth <= log.clientWidth && log.clientHeight > 0''')
            capture('ai-question-compact')
            click('[data-testid=ai-skip-questions]')
            shown('#ai-prompt-input')
            assert len(requests) == before and '不发送的草稿' not in transcript()
            long_reply = 'response-' * 200
            submit('长回复', {'content': long_reply}, '[data-testid=ai-copy-result]')
            wait(lambda: long_reply in transcript(), 'long reply')
            check_split('.history-panel')
            assert '只看文本' in transcript() and 'Weekly report draft' not in transcript()
            context = requests[-1][2]['messages']
            assert len(context) == 4 and '不发送的草稿' not in str(context)
            assert '只看文本' in context[1]['content'] and json.loads(context[2]['content'])['matches'] == 1
            # Providers can also ask simple questions without a structured tool call.
            listed = '你想要哪种格式？\n1. 表格\n2. 列表\n3. 其他'
            submit('先确定格式', {'content': listed}, '[data-testid=ai-questions]')
            assert execute('return document.querySelectorAll("[data-testid=ai-option]").length') == 2
            click('[data-testid=ai-skip-questions]')
            shown('[data-testid=ai-copy-result]')
            assert listed in transcript()
            submit('需要确认时间', {'content': '你要查哪一天？'}, '[data-testid=ai-answer-question]')
            click('[data-testid=ai-answer-question]')
            shown('[data-testid=ai-answer-input]')
            field('[data-testid=ai-answer-input]', '上周一')
            answers.append({'content': '已收到日期'})
            execute('''document.querySelector('[data-testid=ai-answer-input]').dispatchEvent(
                new KeyboardEvent('keydown', {key:'Enter', code:'Enter', bubbles:true}));''')
            wait(lambda: '已收到日期' in transcript(), 'answer text question')
            messages = requests[-1][2]['messages']
            assert [m['content'] for m in messages[-3:]] == ['需要确认时间', '你要查哪一天？', '上周一']
            assert [m['content'] for m in messages[3:5]] == ['长回复', long_reply]
            # A filtered window past the first 100 results must not fall back to ordinary history.
            execute("""window.fixtureRows = 'pending';
                (async () => {
                  for(let i = 0; i < 107; i++) {
                    await window.__TAURI_INTERNALS__.invoke('create_text', {text:'分页记录 ' + String(i).padStart(3,'0')});
                  }
                })().then(() => window.fixtureRows = 'ok', () => window.fixtureRows = 'failed');""")
            wait(lambda: execute("return window.fixtureRows !== 'pending'"), 'pagination data ready')
            assert execute('return window.fixtureRows') == 'ok'
            action('create_text', text='无关内容')
            submit('列出分页记录', tool('search_history', query='分页记录'), row)
            # Drag near the inner edge of the history thumb, beside the AI divider.
            x, y, gap = execute('''const list = document.querySelector(".history-scroll");
                const rect = list.getBoundingClientRect();
                const divider = document.querySelector(".ai-panel-resizer").getBoundingClientRect();
                list.scrollTop = 0;
                return [Math.round(rect.right - 13), Math.round(rect.top + 26), divider.left - rect.right];''')
            assert gap >= 4, 'Leave space between the scrollbar and the resize handle'
            width = panel_width()
            subprocess.run(['xdotool', 'mousemove', '--window', window, str(x), str(y), 'mousedown', '1'], check=True)
            try:
                subprocess.run(['xdotool', 'mousemove_relative', '--', '4', '48'], check=True)
                wait(lambda: execute('''const list = document.querySelector(".history-scroll");
                    return list.scrollTop > list.clientHeight;'''), 'drag the history scrollbar')
            finally:
                subprocess.run(['xdotool', 'mouseup', '1'], check=True)
            assert panel_width() == width
            before = len(requests)
            answers.append(None)
            field('#ai-prompt-input', '等待下一项结果')
            click('[data-testid=ai-send]')
            wait(lambda: len(requests) == before + 1, 'next request in flight')
            shown('[data-testid=ai-cancel]')
            execute('''const list = document.querySelector(".history-scroll");
                list.scrollTop = list.scrollHeight;''')
            shown(results + ' [data-history-index="106"] [data-row-main]')
            assert execute('''return document.querySelector('[data-history-index="106"]').textContent.includes('分页记录 000')''')
            assert len(requests) == before + 1
            release_response.set()
            shown('[data-testid=ai-error]')
            shown(results + ' [data-history-index="106"] [data-row-main]')
            submit('删除分页记录', tool('trash_history', query='分页记录 000'), '.ai-confirm-trash')
            field('#ai-prompt-input', '改成别的操作')
            shown('.ai-match')
            assert not execute('return !!document.querySelector(".ai-confirm-trash")')
            click('.ai-matches-title button')
            assert not execute('return !!document.querySelector(".ai-matches")')
            execute('''document.querySelector('#ai-prompt-input').dispatchEvent(
                new KeyboardEvent('keydown', {key:'Escape', code:'Escape', bubbles:true}));''')
            shown('#history-search')
            assert not execute('return !!document.querySelector(".ai-matches") || !!document.querySelector("#ai-assistant-panel")?.getClientRects().length')
            # Isolated clipboard pixels. No real desktop data or provider is involved.
            from clipboard_native_check import Client
            assert os.environ['UCLIP_FIXTURE_DISPLAY'] == '1'
            source = Client(['target/debug/examples/clipboard_fixture'], os.environ, subprocess.DEVNULL)
            try:
                def put_image(w, h, rgba):
                    source.send(dict(op='set', kind='image', width=w, height=h, rgba=rgba))
                    return wait(lambda: next((item for item in history() if item['kind']=='image' and item['width']==w), None), 'image captured')
                other = put_image(8, 8, [22,88,180,255]*64)
                ruler = put_image(160, 36, [v for y in range(36) for x in range(160)
                    for v in ([24,24,24,255] if x%8 == 0 and y < (18 if x%40 == 0 else 10) else [253,210,77,255])])
                action('update_clip_note', request=dict(id=ruler['id'], expectedRevision=ruler['revision'], note='private annotation'))
            finally:
                source.close()
            subprocess.run(['xdotool', 'windowsize', window, '750', '620'], check=True)
            wait(lambda: execute('return innerWidth > 700 && innerWidth < 800 && innerHeight > 530'), 'image search window resized')
            click('[data-testid=footer-ai]')
            shown('#ai-prompt-input')
            assert not execute('return !!document.querySelector("#ai-search-mode,[data-testid=ai-attach-selected]")')
            confirm = '[data-testid=ai-scan-confirm]'
            before = len(requests)
            submit('找画有 ruler 的图片', tool('search_history', kind='image', visual='ruler'), confirm)
            assert len(requests) == before + 1 and 'image_url' not in str(requests[-1][2])
            assert '2 张' in execute('return document.querySelector(arguments[0]).textContent', [confirm])
            capture('ai-scan')
            yellow = dict(index=1, matches=True, description='一把黄色的尺子', tags=['尺子'], text='15 cm')
            blue = dict(index=2, matches=False, description='蓝色方块', tags=['square'], text='Sample 123')
            answers.append(dict(content=json.dumps(dict(images=[yellow,blue]))))
            click(confirm)
            shown(row)
            def sent_images():
                payload = requests[-1][2]
                assert 'tools' not in payload and 'private annotation' not in str(payload) and ruler['id'] not in str(payload)
                current = payload['messages'][-1]['content']
                assert all(isinstance(m['content'], str) for m in payload['messages'][:-1])
                return [base64.b64decode(i['image_url']['url'].split(',')[1]) for i in current if i['type']=='image_url']
            pixels = sent_images()
            assert [int.from_bytes(png[16:20],'big') for png in pixels] == [160,8]
            assert action('image_insight',id=ruler['id'])['description'] == yellow['description']
            assert action('image_insight',id=other['id'])['visibleText'] == blue['text']
            assert next(i for i in history() if i['id']==ruler['id'])['note'] == 'private annotation'
            # Reopen the saved search without a planner call or a new offer for the known miss.
            click('[data-testid=footer-ai]')
            wait(lambda: not execute('return !!document.querySelector("#ai-assistant-panel")?.getClientRects().length'), 'close after scan')
            click('[data-testid=footer-ai]')
            shown('#ai-prompt-input')
            field('#ai-prompt-input', '/history')
            click('[data-testid=ai-send]')
            shown('[data-testid=ai-reopen]')
            click('[data-testid=ai-reopen]')
            shown(row)
            assert len(requests) == before + 2 and not execute('return !!document.querySelector(arguments[0])',[confirm])
            assert execute('return document.querySelector(arguments[0]).closest("[data-clip-id]").dataset.clipId',[row]) == ruler['id']
            click(row)
            press_row('Space')
            shown('.ai-image-note summary')
            click('.ai-image-note summary')
            capture('ai-image-note')
            click('.uc-tablist [role=tab]:last-child')
            shown('#ai-prompt-input')
            shown(row)
            def local_search(mode, term, expected):
                previous = len(requests)
                field('#ai-prompt-input', ('/ocr ' if mode == 'text' else '/image ') + term)
                click('[data-testid=ai-send]')
                shown(confirm)
                wait(lambda: execute('return document.querySelector(arguments[0])?.closest("[data-clip-id]").dataset.clipId',[row]) == expected, 'cached image match')
                assert '1 张' in execute('return document.querySelector(arguments[0]).textContent', [confirm])
                assert len(requests) == previous
            previous = len(requests)
            field('#ai-prompt-input', '/ocr')
            click('[data-testid=ai-send]')
            wait(lambda: execute('return document.querySelectorAll(arguments[0]).length === 2', [row]), 'cached images with any writing')
            assert len(requests) == previous
            press_row('KeyA', True)
            wait(lambda: execute('return document.querySelectorAll(".clip-row.selected").length') == 2, 'select both images')
            add_to_ai()
            wait(lambda: execute('''
                const thumbs = document.querySelectorAll('[data-testid=ai-attachment-card] img');
                return thumbs.length === 2 && [...thumbs].every(img => img.naturalWidth > 0);
            '''), 'both attachment thumbnails')
            submit('比较这两张图片', {'content': '黄色和蓝色'}, '[data-testid=ai-processed-preview]')
            assert len(requests) == previous + 1 and sent_images() == pixels
            assert not execute('return !!document.querySelector("[data-testid=ai-attached-clip]")')
            before = len(requests)
            local_search('text', 'sample 123', other['id'])
            click('[data-testid=ai-scan-skip]')
            local_search('object', 'Ruler', ruler['id'])
            answers.append(dict(content=json.dumps(dict(images=[dict(blue,index=1)]))))
            click(confirm)
            wait(lambda: len(requests) == before+1 and not execute('return !!document.querySelector("[data-testid=ai-cancel]")'), 'unmatched image scanned')
            assert sent_images() == [pixels[1]]
            shown(row)
            click(row)
            press_row('Space')
            shown('.ai-image-note summary')
            click('.ai-image-note summary')
            click('.ai-image-note button')
            wait(lambda: action('image_insight', id=ruler['id']) is None, 'clear only the AI note')
            assert next(i for i in history() if i['id']==ruler['id'])['note'] == 'private annotation'
            assert action('image_insight',id=other['id'])['visibleText'] == blue['text']
            click('.uc-tablist [role=tab]:last-child')
            shown('#ai-prompt-input')
            shown(row)
            click(row)
            add_to_ai()
            shown('[data-testid=ai-quick-read]')
            click('[data-testid=ai-quick-read]')
            capture('ai-attachment')
            answers.append(dict(content='15 cm'))
            click('[data-testid=ai-send]')
            shown('[data-testid=ai-processed-preview]')
            assert sent_images() == [pixels[0]]
            assert '15 cm' in execute('return document.querySelector(".ai-temp-preview-body").textContent')
            print('PASS image search approval, local object and OCR hits, unmatched-only rescan, separate AI notes and attached-image OCR', flush=True)
            print('PASS AI split view, interactive questions and retries, CLI and API settings, local search, main row actions, versioned Trash confirmation, explicit attachment, copy and save')
            # A pause keeps completed batches, never auto-sends the remainder or
            # replays clip contents into the next planning call.
            click('[data-testid=ai-new]')
            from datetime import date
            for i in range(1, 14):
                action('create_text', text=f'发版日志 {i:02} · ' + ('构建异常，已回滚' if i in (1, 13) else '构建成功'))
            question = '帮我从发版日志里找出构建失败的记录'
            plan = tool('search_history', query='发版日志', semantic='构建失败或回滚')
            mark = {'content':'{"mark_items":[1]}'}
            submit(question, plan, confirm)
            select('.ai-scan select', '13')
            before = len(requests)
            release_response.clear()
            answers.extend([mark, None])
            click(confirm)
            wait(lambda: len(requests) == before+2, 'last batch in flight')
            shown(row)
            click('[data-testid=ai-cancel]')
            shown('.ai-scan-interrupted--paused')
            release_response.set()
            shown(confirm)
            assert '12 / 13' in transcript() and '扫描已暂停' in transcript(), transcript()
            capture('ai-scan-resume')
            click('[data-testid=footer-ai]')
            wait(lambda: not execute('return !!document.querySelector("#ai-assistant-panel")?.getClientRects().length'), 'hide paused scan')
            click('[data-testid=footer-ai]')
            shown(confirm)
            for text in ['continue', '继续搜索', question]:
                field('#ai-prompt-input', text)
                click('[data-testid=ai-send]')
                wait(lambda: execute('return document.activeElement.matches(arguments[0])', [confirm]), 'resume confirmation')
                assert len(requests) == before+2
            answers.append(mark)
            click(confirm)
            wait(lambda: len(requests) == before+3 and not execute('return !!document.querySelector("[data-testid=ai-cancel]")'), 'resume completed')
            def excerpts(request):
                return json.loads(request[2]['messages'][-1]['content'])['items']
            first, cancelled, resumed = map(excerpts, requests[-3:])
            assert len(first) == 12 and cancelled == resumed and len(resumed) == 1 and resumed[0] not in first
            assert execute('return document.querySelectorAll(arguments[0]).length', [row]) == 2, transcript()
            capture('ai-scan-completed')
            click('[data-testid=ai-new]')
            submit(question, plan, confirm)
            select('.ai-scan select', '13')
            answers.extend([mark, {'content':'{"mark_items":[99]}'}])
            click(confirm)
            shown('.ai-scan-interrupted--error')
            assert '12 / 13' in transcript()
            capture('ai-scan-interrupted')
            # A provider may return only the added condition and omit scope.
            action('create_text', text='其他任务 · 构建异常')
            submit('再找出包含构建异常的', tool('search_history', query='构建异常'), row)
            capture('ai-scan-refined')
            messages = requests[-1][2]['messages']
            assert 'has the previous result set locally (1 ' in messages[0]['content']
            assert messages[-3]['content'] == question, messages
            summary = json.loads(messages[-2]['content'])
            assert summary['search_history']['semantic'] == '构建失败或回滚'
            assert (summary['matches'], summary['status'], summary['checked'], summary['remaining']) == (1, 'interrupted', 12, 1)
            assert '构建异常，已回滚' not in str(messages) and '发版日志 13' not in str(messages) and 'token' not in summary
            assert execute('return document.querySelectorAll(arguments[0]).length', [row]) == 1, transcript()
            # A question between two filters must not drop the local snapshot.
            submit('刚才筛选了多少条？', {'content':'上次筛选有一条。'}, '[data-testid=ai-result]')
            submit('只要今天的', tool('search_history', **{'from': date.today().isoformat()}), row)
            assert execute('return document.querySelectorAll(arguments[0]).length', [row]) == 1, transcript()
            submit('重新搜索所有构建异常', tool('search_history', query='构建异常'), row)
            assert execute('return document.querySelectorAll(arguments[0]).length', [row]) == 3
            submit(question, plan, confirm)
            answers.append({'content':'{"mark_items":[]}'})
            click(confirm)
            wait(lambda: '12 / 13' in execute('return document.querySelector(".ai-scan strong")?.innerText || ""'), 'no matches yet')
            answers.append({'content':'{"mark_items":[99]}'})
            click(confirm)
            shown('.ai-scan-interrupted--error')
            submit('只看置顶的', tool('search_history', pinned=True), results)
            messages = requests[-1][2]['messages']
            assert 'has the previous result set locally (0 ' in messages[0]['content']
            assert json.loads(messages[-2]['content'])['remaining'] == 1
            assert execute('return document.querySelectorAll(arguments[0]).length', [row]) == 0
            print('PASS paused scan, fresh approval, retry of only unfinished items and follow-up on partial hits', flush=True)
            # Only structured proposals can request authorization. The output is local.
            dialog = '[data-testid=ai-script-dialog]'
            run_script = '[data-testid=ai-script-run]'
            js = tool('run_script', language='javascript', purpose='计算 1 到 10 的平方和',
                      code='const values = Array.from({length: 10}, (_, i) => i + 1);\nreturn String(values.reduce((sum, n) => sum + n * n, 0));')
            submit('帮我计算 1 到 10 的平方和', js, dialog)
            assert execute('return document.activeElement.dataset.testid') == 'ai-script-cancel'
            capture('ai-script-sandbox')
            click('[data-testid=ai-script-cancel]')
            wait(lambda: '已拒绝' in transcript(), 'script denied')
            submit('计算平方和', js, dialog)
            click(run_script)
            wait(lambda: '385' in transcript(), 'sandbox result')
            assert not action('ai_settings')['allowScripts']
            submit('帮我按长度排列三个单词', tool('run_script', language='python',
                   purpose='按字符数升序排列并输出单词', code='words = ["blue", "green", "red"]\nprint(", ".join(sorted(words, key=len)))'), dialog)
            assert not any('385' in m['content'] for m in requests[-1][2]['messages'][1:])
            capture('ai-script-native')
            click(run_script)
            wait(lambda: 'red, blue, green' in transcript(), 'native Python result')
            submit('再算一次平方和', js, dialog)
            assert not any('red, blue, green' in m['content'] for m in requests[-1][2]['messages'][1:])
            click('[data-testid=ai-script-settings]')
            wait(lambda: switch('settings'), 'script settings')
            shown('[data-testid=ai-scripts-toggle]')
            click('[data-testid=ai-scripts-toggle]')
            click('[data-testid=ai-save-settings]')
            wait(lambda: invoke_current('ai_settings')['value']['allowScripts'], 'automatic sandbox enabled')
            execute('document.querySelector(".settings-content").scrollTop = 0')
            capture('ai-script-settings')
            close_settings()
            shown('#ai-prompt-input')
            submit('直接计算平方和', js, '[data-testid=ai-result]')
            assert '385' in transcript()
            assert not execute('return !!document.querySelector(arguments[0])', [dialog])
            click('[data-testid=ai-copy-result]')
            wait(lambda: subprocess.run(['xclip', '-selection', 'clipboard', '-o'],
                                        capture_output=True, timeout=3).stdout == b'385', 'script result copied')
            click('[data-testid=ai-save-result]')
            wait(lambda: any(item['preview'] == '385' for item in history()), 'script result saved')
            submit('用系统脚本显示示例文字', tool('run_script', language='shell',
                   purpose='在终端输出示例文字', code='echo "sample text"'), dialog)
            click(run_script)
            wait(lambda: 'sample text' in transcript(), 'host confirmation still required')
            print('PASS script denial, one-time approval, automatic sandbox, host confirmation and local-only results', flush=True)
        finally:
            server.shutdown()
