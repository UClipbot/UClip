"""Exercise WebKit, Tauri ACLs, a loopback model and disposable clipboard history."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import subprocess
import threading


def run(invoke, invoke_current, execute, click, wait, switch, close_settings, capture):
    requests = []
    answers = []

    class Model(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            data = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            requests.append((self.path, self.headers.get('Authorization'), data))
            message = answers.pop(0)
            choice = {'message': message, 'finish_reason': 'tool_calls' if 'tool_calls' in message else 'stop'}
            body = json.dumps({'choices': [choice]}).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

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

    def history(trash=False):
        query = dict(query='', regex=False, offset=0, kind=None, collectionId=None, expectedRevision=None)
        return action('history_query', request=query, trash=trash)['items']

    def submit(prompt, message, selector):
        answers.append(message)
        field('#ai-prompt-input', prompt)
        click('[data-testid=ai-send]')
        shown(selector)

    def tool(name, query='临时', **filters):
        call = dict(name=name, arguments=json.dumps({'query': query, 'kind': 'text', **filters}))
        return {'content': None, 'tool_calls': [{'type': 'function', 'function': call, 'id': 'call_1'}]}

    assert not action('ai_settings')['enabled']
    assert not invoke('save_ai_settings', {})['ok']
    prefs = action('get_settings')
    action('update_settings', request=dict(theme='light', language='zh-CN', expectedRevision=prefs['revision']))
    for text in ['临时 · 上周的会议链接', '临时 · 设计稿预览地址', '项目周报草稿', '临时 · 置顶保留']:
        action('create_text', text=text)
    pinned = history()[0]
    action('change_clip_pin', request=dict(id=pinned['id'], expectedRevision=pinned['revision'], pinned=True))
    shown('[data-row-main]')
    field('#history-search', '临时')
    click('[data-testid=footer-ai]')
    shown('[data-testid=ai-guide-settings]')
    assert execute('return document.querySelector("#history-search-panel").hidden')
    capture('ai-setup')
    click('[data-testid=ai-guide-settings]')
    wait(lambda: switch('settings'), 'AI settings')
    shown('[data-testid=ai-settings-page]')
    assert not invoke_current('confirm_ai_trash', {'token': 'test'})['ok']
    click('[data-settings-page=sync]')
    shown('#sync-heading')
    action('open_ai_settings')
    shown('[data-testid=ai-settings-page]')

    with ThreadingHTTPServer(('127.0.0.1', 0), Model) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            click('[data-testid=ai-enable-toggle]')
            field('#ai-base-url', f'http://127.0.0.1:{server.server_port}/v1')
            field('#ai-model', 'demo-model')
            field('#ai-api-key', 'fixture-token')
            answers.append({'content': 'OK'})
            click('[data-testid=ai-test-connection]')
            shown('.ai-settings-message--ok')
            execute('document.querySelector("[data-testid=ai-save-settings]").scrollIntoView({block:"center"})')
            click('[data-testid=ai-save-settings]')
            wait(lambda: invoke_current('ai_settings')['value']['hasKey'], 'settings saved')
            execute('document.querySelector(".settings-content").scrollTop = 0')
            capture('ai-settings')
            close_settings()
            shown('.ai-target-text strong')
            click('[data-testid=footer-ai]')
            assert execute('return document.querySelector("#history-search").value') == '临时'
            field('#history-search', '')
            wait(lambda: execute('return document.querySelectorAll("[data-row-main]").length') == 4, 'history rows')
            click('[data-testid=footer-ai]')
            shown('.ai-target-text strong')
            field('#ai-prompt-input', '正在输入')
            execute('''const e = document.querySelector('#ai-prompt-input');
                e.dispatchEvent(new KeyboardEvent('keydown', {key:'Enter',code:'Enter',isComposing:true,bubbles:true}));''')
            assert len(requests) == 1
            submit('查找临时记录', tool('search_history'), '.ai-match')
            assert execute('return document.querySelectorAll(".ai-match").length') == 3
            assert not execute('return !!document.querySelector(".ai-confirm-trash")')
            capture('ai-search')
            prompt = '删除内容中带有“临时”的文本'
            # Only a structured tool call should trigger a preview, regardless of prompt or prose.
            submit(prompt, {'content': 'trash_history({"query":"临时"})'}, '[data-testid=ai-result]')
            assert not execute('return !!document.querySelector(".ai-matches")')
            submit(prompt, tool('trash_history', None), '[data-testid=ai-error]')
            assert not execute('return !!document.querySelector(".ai-confirm-trash")')
            report = next(item for item in history() if item['preview'] == '项目周报草稿')
            note = action('update_clip_note', request=dict(
                id=report['id'], expectedRevision=report['revision'], note='临时备注'))
            submit('删除备注包含临时的文本', tool('trash_history', field='note'), '.ai-confirm-trash')
            assert execute('return document.querySelectorAll(".ai-match").length') == 1
            row = execute('return document.querySelector(".ai-match").innerText')
            assert '项目周报草稿' in row and '临时备注' in row
            action('edit_clip', request=dict(
                clip=dict(id=report['id'], expectedRevision=note['revision']),
                content=dict(kind='text', value='更新后的项目周报草稿')))
            click('.ai-match')
            shown('.ai-matches [role=alert]')
            assert not execute('return !!document.querySelector(".ai-match-detail")')
            click('.ai-confirm-trash')
            wait(lambda: execute('return document.querySelector(".ai-matches-title").innerText.includes("重新提交")'), 'edited preview')
            assert len(history()) == 4 and not history(True)
            submit('删除不存在的文本', tool('trash_history', '不存在'), '.ai-matches')
            assert '本机找到 0 条记录' in execute('return document.querySelector(".ai-matches-title").innerText')
            assert not execute('return !!document.querySelector(".ai-confirm-trash")')
            submit(prompt, tool('trash_history'), '.ai-confirm-trash')
            assert execute('return document.querySelectorAll(".ai-match").length') == 2
            assert '内容含「临时」' in execute('return document.querySelector(".ai-match-filters").innerText')
            assert len(history()) == 4 and not history(True)
            capture('ai-preview')
            click('.ai-match-actions .text-button')
            assert not execute('return !!document.querySelector(".ai-matches")')
            assert len(history()) == 4 and not history(True)
            submit(prompt, tool('trash_history'), '.ai-confirm-trash')
            click('.ai-match')
            shown('.ai-match-detail')
            action('create_text', text='临时 · 新增记录')
            click('.ai-confirm-trash')
            wait(lambda: execute('return document.querySelector(".ai-matches-title").innerText.includes("重新提交")'), 'stale preview')
            assert len(history()) == 5 and not history(True)
            submit(prompt, tool('trash_history'), '.ai-confirm-trash')
            click('.ai-confirm-trash')
            wait(lambda: len(history(True)) == 3, 'confirmed move')
            assert len(history()) == 2 and history()[0]['pinned']
            assert len(requests) == 9
            assert all('项目周报' not in str(req) and '会议链接' not in str(req) for req in requests)
            wait(lambda: execute('return document.querySelectorAll("[data-row-main]").length') == 2, 'remaining rows')
            click('.clip-row:last-of-type [data-row-main]')
            click('[data-testid=ai-attach-selected]')
            submit('翻译成英文', {'content': 'Weekly report draft'}, '[data-testid=ai-result]')
            path, auth, body = requests[-1]
            assert path == '/v1/chat/completions' and auth == 'Bearer fixture-token'
            assert {t['function']['name'] for t in body['tools']} == {'search_history', 'trash_history'}
            assert '项目周报草稿' in body['messages'][1]['content']
            assert '置顶保留' not in str(body)
            capture('ai-text')
            click('[data-testid=ai-copy-result]')
            wait(lambda: subprocess.run(['xclip', '-selection', 'clipboard', '-o'], capture_output=True, timeout=3).stdout == b'Weekly report draft', 'clipboard result')
            assert len(history()) == 2
            click('[data-testid=ai-save-result]')
            wait(lambda: len(history()) == 3, 'saved new record')
            assert any(i['preview'] == 'Weekly report draft' for i in history())
            print('PASS AI settings, local search, versioned Trash confirmation, explicit attachment, copy and save')
        finally:
            server.shutdown()
