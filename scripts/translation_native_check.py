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
        prefs = call('get_settings')
        call('update_settings', request=dict(theme='light', language='zh-CN', expectedRevision=prefs['revision']))
        click('[data-testid="footer-settings"]')
        assert not call('translation_settings')['floating']
        assert not current('update_translation_settings', dict(request=dict(shortcut='Control+C', floating=False)))['ok']
        click(ready('[data-settings-page=keyboard]'))
        click(ready('#translation-shortcut'))
        ready('#translation-shortcut[aria-pressed=true]')
        shortcut()
        press('translation-save')
        wait(lambda: call('translation_settings')['available'], 'shortcut registration')
        capture('translation-settings')
        call('save_ai_settings', request=dict(enabled=True, provider='openai', baseUrl=f'http://127.0.0.1:{port}/v1',
                                              model='mock', apiKey='not-a-real-key'))
        click(ready('[data-settings-page=plugins]'))
        for tool in ['copy-file', 'table', 'text-cleanup', 'json', 'url', 'naming',
                     'timestamp', 'extract', 'redact', 'image', 'list', 'path', 'radix',
                     'color', 'unicode', 'sql', 'config', 'hash', 'jwt']:
            press('plugin-install-app.uclip.' + tool)
            ready(f'[data-testid="plugin-toggle-app.uclip.{tool}"]')
        close_settings()

    def check_item():
        row('hello world')
        press('translate-item')
        ready('[data-testid=transform-ai]')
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
        click(ready('[data-settings-page=keyboard]'))
        press('translation-floating')
        press('translation-save')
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
            print('Native item and selection translation and local/AI plugin checks passed.')
        finally:
            server.shutdown()
