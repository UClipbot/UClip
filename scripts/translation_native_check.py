"""Exercise the native translation gestures and both processing paths in isolated X11."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import base64
import hashlib
import json
from pathlib import Path
import subprocess
import threading
import time
import tkinter as tk
from urllib.parse import unquote, urlparse


def run(current, execute, click, wait, switch, close_settings, capture):
    requests = []
    translator = 'app.uclip.translate'

    class Model(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            requests.append(json.loads(self.rfile.read(int(self.headers['Content-Length']))))
            answer = f'测试译文 {len(requests)}'
            if 'Choose exactly one preset' in requests[-1]['messages'][1]['content']:
                answer = 'pdf'
            data = {'choices': [{'message': {'content': answer}, 'finish_reason': 'stop'}]}
            body = json.dumps(data).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    def call(name, **args):
        response = current(name, args)
        assert response['ok'], (name, response)
        return response['value']

    def ready(selector):
        wait(lambda: execute('''const el = document.querySelector(arguments[0]);
            return !!(el && !el.disabled && el.getClientRects().length)''', [selector]), selector, 6)
        return selector

    def press(name):
        selector = ready(f'[data-testid="{name}"]')
        execute('document.querySelector(arguments[0]).scrollIntoView({block:"nearest"})', [selector])
        click(selector)

    def close():
        click(ready('.modal-heading button'))
        wait(lambda: not execute("return !!document.querySelector('.modal')"), 'dialog closed')

    def clipboard(file=False):
        target = 'text/uri-list' if file else 'UTF8_STRING'
        data = subprocess.run(['xclip', '-o', '-selection', 'clipboard', '-target', target],
                              stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=3).stdout.decode()
        return Path(unquote(urlparse(data.strip()).path)).read_text() if file else data

    def shortcut():
        subprocess.run(['xdotool', 'key', '--clearmodifiers', 'ctrl+alt+t'], check=True)

    def plugin():
        return next(p for p in call('plugins_list') if p['manifest']['id'] == translator)

    def assert_unavailable():
        assert not plugin()['translationAvailable']
        assert not execute("return !!document.querySelector('#translation-shortcut')")
        assert not current('translation_settings')['ok']
        assert not current('update_translation_settings', dict(request=dict(shortcut=None, floating=True)))['ok']

    def assert_blocked(source):
        count = len(requests)
        response = current('ai_transform', dict(request=dict(
            source=source, requestId='blocked-translation', revision=call('ai_settings')['revision'])))
        assert not response['ok'] and len(requests) == count, response

    def row(text):
        clip = call('create_text', text=text)
        prefix = f'[data-clip-id="{clip}"] '
        click(ready(prefix + '[data-row-main]'))
        click(ready(prefix + '.row-more'))

    def confirm_response(expected, count):
        ready('[data-testid=transform-output]')
        assert len(requests) == count and 'tools' not in requests[-1]
        assert expected in requests[-1]['messages'][1]['content']

    def setup(port):
        assert not current('translation_settings')['ok']
        assert not plugin()['installed']
        prefs = call('get_settings')
        call('update_settings', request=dict(theme='light', language='zh-CN', expectedRevision=prefs['revision']))
        row('before installation')
        ready('[data-testid=edit-note]')
        assert not execute("""return !!document.querySelector('[data-testid="translate-item"],[data-testid*="app.uclip.translate"]')""")
        subprocess.run(['xdotool', 'key', 'Escape'], check=True)
        click('[data-testid="footer-settings"]')
        click(ready('[data-settings-page=keyboard]'))
        assert not execute("return !!document.querySelector('#translation-shortcut')")
        click(ready('[data-settings-page=plugins]'))
        ready(f'[data-testid="plugin-install-{translator}"]')
        assert_unavailable()
        press('plugin-install-' + translator)
        ready(f'[data-testid="plugin-card-{translator}"] #translation-shortcut')
        assert plugin()['translationAvailable']
        assert not call('translation_settings')['floating']
        assert not current('update_translation_settings', dict(request=dict(shortcut='Control+C', floating=False)))['ok']
        press('plugin-item-shortcut-' + translator)
        ready(f'[data-testid="plugin-item-shortcut-{translator}"][aria-pressed=true]')
        subprocess.run(['xdotool', 'key', '--clearmodifiers', 'alt+t'], check=True)
        wait(lambda: plugin()['itemShortcut'], 'in-app shortcut')
        click(ready('#translation-shortcut'))
        ready('#translation-shortcut[aria-pressed=true]')
        shortcut()
        wait(lambda: call('translation_settings')['available'], 'shortcut registration')
        capture('translation-settings')
        press('plugin-translation-ai-settings')
        ready('[data-settings-page=ai][aria-current=page]')
        click(ready('[data-settings-page=plugins]'))
        ready(f'[data-testid="plugin-configure-{translator}"]')
        call('save_ai_settings', request=dict(enabled=True, provider='openai', baseUrl=f'http://127.0.0.1:{port}/v1',
                                              model='mock', apiKey='not-a-real-key'))
        for tool in ['copy-file', 'table', 'text-cleanup', 'json', 'url', 'naming',
                     'timestamp', 'extract', 'redact', 'image', 'list', 'path', 'radix',
                     'color', 'unicode', 'sql', 'config', 'hash', 'jwt']:
            press('plugin-install-app.uclip.' + tool)
            ready(f'[data-testid="plugin-toggle-app.uclip.{tool}"]')
        close_settings()

    def check_item():
        assert_blocked(dict(kind='selection', text='legacy request', target='auto'))
        assert_blocked(dict(kind='selection', text='wrong digest',
                            plugin=dict(id=translator, digest='wrong', action='auto')))
        row('hello world')
        press('transform-' + translator)
        ready('[data-testid=transform-ai]')
        assert not execute("return !!document.querySelector('[data-testid=transform-local]')")
        assert execute("return document.querySelector('[data-testid=translation-target]').options.length") == 9
        assert not requests
        press('transform-ai')
        confirm_response('hello world', 1)
        assert 'English' in str(requests[0]) and 'Simplified Chinese' in str(requests[0])
        capture('item')
        press('transform-copy')
        wait(lambda: clipboard() == '测试译文 1', 'copied translation')
        execute("""const select = document.querySelector('[data-testid=translation-target]');
            select.value = 'ja'; select.dispatchEvent(new Event('change', {bubbles:true}))""")
        press('transform-ai')
        confirm_response('hello world', 2)
        assert 'Japanese' in str(requests[-1])
        close()
        click(ready('[data-row-main]'))
        execute('document.querySelector("[data-row-main]").focus()')
        subprocess.run(['xdotool', 'key', '--clearmodifiers', 'alt+t'], check=True)
        ready('[data-testid=transform-ai]')
        assert execute("return document.querySelector('[data-testid=translation-target]').value") == 'auto'
        assert len(requests) == 2
        close()

    def check_tool(tool, text, expected):
        count = len(requests)
        file = tool == 'copy-file'
        row(text)
        press('transform-app.uclip.' + tool)
        ready('[data-testid=transform-local]')
        capture(tool)
        press('transform-local')
        ready('[data-testid=plugin-copy-close]')
        assert len(requests) == count
        assert clipboard(file) == expected
        press('plugin-copy-close')
        row('another ' + text)
        press('transform-app.uclip.' + tool)
        press('transform-ai')
        confirm_response('another ' + text, count + 1)
        press('transform-copy')
        wait(lambda: clipboard(file) == f'测试译文 {count + 1}', 'copied AI result')
        close()

    def check_guides():
        def encode(value):
            return base64.urlsafe_b64encode(value.encode()).decode().rstrip('=')

        raw = 'local-only-secret-原文'
        jwt = '.'.join(encode(v) for v in ['{"alg":"HS256"}', '{"sub":"' + raw + '","exp":0}', 'signature'])
        for name, source, topic in [('hash', raw, 'SHA-256'), ('jwt', jwt, 'JWT')]:
            count = len(requests)
            row(source)
            press('transform-app.uclip.' + name)
            press('transform-ai')
            confirm_response(topic, count + 1)
            assert source not in str(requests[-1]) and raw not in str(requests[-1])
            assert 'Simplified Chinese' in str(requests[-1])
            press('transform-local')
            if name == 'hash':
                ready('[data-testid=plugin-copy-close]')
                assert clipboard() == hashlib.sha256(raw.encode()).hexdigest()
                press('plugin-copy-close')
            else:
                ready('[data-testid=plugin-result-text]')
                preview = execute("return document.querySelector('[data-testid=plugin-result-text]').textContent")
                assert '签名未验证' in preview and raw in preview and '1970-01-01T00:00:00Z' in preview
                assert preview != clipboard()
                press('plugin-result-close')
            assert len(requests) == count + 1

    def check_redaction():
        count = len(requests)
        row('Contact demo@example.org or 13812345678')
        press('transform-app.uclip.redact')
        ready('[data-testid=transform-local]')
        preview = 'Contact [EMAIL] or [PHONE]'
        assert execute("return document.querySelector('[data-testid=transform-source]').textContent") == preview
        capture('redact')
        press('transform-local')
        wait(lambda: clipboard() == preview, 'local preview copied')
        assert len(requests) == count
        press('transform-ai')
        confirm_response(preview, count + 1)
        assert 'demo@example.org' not in str(requests[-1]) and '13812345678' not in str(requests[-1])
        close()

    def check_image():
        count = len(requests)
        png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGPgUXSqBwABmwDv/6NqnAAAAABJRU5ErkJggg=='
        subprocess.run(['xclip', '-in', '-selection', 'clipboard', '-target', 'image/png'],
                       input=base64.b64decode(png), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                       timeout=2, check=True)
        click(ready('[data-clip-type=image] [data-row-main]'))
        click(ready('[data-clip-type=image] .row-more'))
        assert not execute('''return !!document.querySelector('[data-testid="transform-app.uclip.json"]')''')
        press('transform-app.uclip.image')
        ready('[data-testid=image-goal]')
        press('transform-ai')
        confirm_response('Size: 1x1', count + 1)
        assert png not in str(requests[-1])
        assert not execute("return !!document.querySelector('[data-testid=transform-copy]')")
        assert execute("return document.querySelector('[data-testid=transform-tool] select').value") == 'pdf'
        capture('image-recommendation')
        press('transform-local')
        ready('[data-testid=plugin-copy-close]')
        uri = subprocess.check_output(['xclip', '-o', '-selection', 'clipboard', '-target', 'text/uri-list'])
        pdf = Path(unquote(urlparse(uri.decode().strip()).path))
        assert pdf.suffix == '.pdf' and pdf.read_bytes().startswith(b'%PDF-')
        press('plugin-copy-close')

    def check_gestures():
        count = len(requests)
        subprocess.run(['xclip', '-in', '-selection', 'primary'], input=b'hotkey selected',
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=2, check=True)
        shortcut()
        confirm_response('hotkey selected', count + 1)
        capture('hotkey')
        close()
        click('[data-testid="footer-settings"]')
        click(ready('[data-settings-page=plugins]'))
        press('plugin-configure-' + translator)
        press('translation-floating')
        wait(lambda: call('translation_settings')['floating'], 'floating button enabled')
        close_settings()

        # Keep a real external PRIMARY owner responsive while the host fetches its selection.
        app = tk.Tk()
        def received(n):
            app.update()
            return len(requests) == count + n

        def visible():
            windows = subprocess.run(['xdotool', 'search', '--onlyvisible', '--class', 'uclip-desktop',
                                      'getwindowgeometry', '%@'], capture_output=True, text=True)
            return 'Geometry: 76x32' in windows.stdout

        try:
            app.geometry('250x90+990+700')
            entry = tk.Entry(app)
            entry.pack()
            entry.insert(0, 'bubble selected')
            app.update()
            app.focus_force()
            subprocess.run(['xdotool', 'mousemove', '1080', '740'], check=True)
            time.sleep(.2)
            entry.selection_range(0, tk.END)
            app.update()
            wait(lambda: switch('translate-button'), 'floating window', 4)
            ready('.translation-button')
            assert not current('history_query')['ok']
            assert execute('return [innerWidth, innerHeight, document.body.innerText]') == [76, 32, '翻译']
            capture('bubble')
            assert len(requests) == count + 1
            click('.translation-button')
            wait(lambda: received(2), 'translation after click', 5)
            switch('main')
            confirm_response('bubble selected', count + 2)
            close()

            # Pressing the global shortcut should dismiss a simultaneous floating button.
            app.selection_clear()
            entry.delete(0, tk.END)
            entry.insert(0, 'both enabled')
            app.lift()
            app.focus_force()
            subprocess.run(['xdotool', 'mousemove', '1080', '740'], check=True)
            app.update()
            time.sleep(.2)
            entry.selection_range(0, tk.END)
            app.update()
            wait(visible, 'second selection button', 4)
            shortcut()
            wait(lambda: received(3), 'shortcut with floating button', 5)
            confirm_response('both enabled', count + 3)
            wait(lambda: not visible(), 'floating button dismissed', 1)
        finally:
            app.destroy()

    def check_lifecycle():
        # Disable from the settings window while a selection result is still open.
        count = len(requests)
        action = dict(id=translator, digest=plugin()['digest'], action='auto')
        call('open_settings_window')
        wait(lambda: switch('settings'), 'settings while preview is open')
        click(ready('[data-settings-page=plugins]'))
        press('plugin-toggle-' + translator)
        wait(lambda: not plugin()['enabled'], 'disable translation')
        wait(lambda: not execute("return !!document.querySelector('#translation-shortcut')"), 'hidden settings')
        assert_unavailable()
        close_settings()
        wait(lambda: not execute("return !!document.querySelector('[data-testid=transform-tool]')"), 'closed preview')
        assert_blocked(dict(kind='selection', text='disabled', plugin=action))
        shortcut()
        time.sleep(.3)
        assert len(requests) == count
        click('[data-testid="footer-settings"]')
        click(ready('[data-settings-page=plugins]'))
        press('plugin-toggle-' + translator)
        wait(lambda: plugin()['translationAvailable'], 'restored translation')
        press('plugin-configure-' + translator)
        ready('#translation-shortcut')
        restored = call('translation_settings')
        assert restored['floating'] and restored['available'] and plugin()['itemShortcut'], restored
        press('plugin-uninstall-' + translator)
        press('plugin-confirm-uninstall-' + translator)
        ready(f'[data-testid="plugin-install-{translator}"]')
        assert_unavailable()
        press('plugin-install-' + translator)
        ready('#translation-shortcut')
        cleared = call('translation_settings')
        assert not cleared['floating'] and not cleared['shortcut'] and not plugin()['itemShortcut'], cleared
        close_settings()

    with ThreadingHTTPServer(('127.0.0.1', 0), Model) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            setup(server.server_port)
            check_item()
            check_tool('text-cleanup', 'aa\nbb', 'aa bb')
            check_tool('table', 'a,b\n1,2', 'a\tb\r\n1\t2')
            check_tool('copy-file', 'test file', 'test file')
            check_tool('json', '{"a":1}', '{\n  "a": 1\n}')
            check_tool('timestamp', '0', '1970-01-01 08:00:00.000 +08:00')
            check_tool('url', 'https://example.org/?id=5&utm_source=feed', 'https://example.org/?id=5')
            check_tool('naming', 'user_name', 'userName')
            check_tool('extract', 'Mail a@example.org', 'a@example.org')
            check_tool('list', '01,"a,b",02', '01\na,b\n02')
            check_tool('path', '/mnt/c/data.txt', r'C:\data.txt')
            check_tool('radix', '0xA', '0b1010')
            check_tool('color', 'rgb(0,255,0)', '#00FF00')
            check_tool('unicode', '中🙂', r'\u4E2D\uD83D\uDE42')
            check_tool('sql', 'select 1', 'select\n  1')
            check_tool('config', 'port: 8000', '{\n  "port": 8000\n}')
            check_guides()
            check_redaction()
            check_image()
            check_gestures()
            check_lifecycle()
            print('Native item and selection translation and local/AI plugin checks passed.')
        finally:
            server.shutdown()
