"""External GTK producer/consumer checks. Never use the login session's clipboard."""
import base64
from pathlib import Path
import select
import subprocess
import time
import uuid


def run(invoke, wait_for, env, directory, fixture, cli):
    assert env.get('UCLIP_PRIVATE_WAYLAND') == '1' and not env.get('DISPLAY')
    assert env['GDK_BACKEND'] == 'wayland'

    def action(command, **args):
        result = invoke(command, args)
        assert result['ok'], result
        return result['value']

    def query():
        return action('history_query', request=dict(query='', regex=False, kind=None,
                                                   offset=0, expectedRevision=None))

    def policy(**changes):
        old = action('clipboard_status')['policy']
        current = {k: old[k] for k in ('enabled', 'maxItems', 'excludePattern')}
        action('update_capture_policy', request=dict(current, expectedRevision=old['revision']) | changes)

    source = None

    def set_data(mime, data, mode='set'):
        nonlocal source
        if source:
            source.terminate()
            source.wait(timeout=3)
        content = Path(directory, 'source')
        content.write_bytes(data)
        source = subprocess.Popen([fixture, mode, mime, content], env=env, stdout=subprocess.PIPE)
        assert select.select([source.stdout], [], [], 5)[0] and source.stdout.readline() == b'ready\n'

    def read(mime):
        return subprocess.check_output([fixture, 'read', mime], env=env, timeout=5)

    status = action('clipboard_status')
    assert status['available'] and status['policy']['enabled'], status
    assert query()['total'] == 0
    text = 'text/plain;charset=utf-8'
    try:
        policy(enabled=False)
        set_data(text, b'during pause')
        time.sleep(.2)
        policy(enabled=True, excludePattern='skip-fixture')
        time.sleep(.2)
        set_data(text, b'skip-fixture')
        time.sleep(.2)
        set_data(text, b'private-fixture', 'sensitive')
        time.sleep(.25)
        assert not query()['items']
        print('PASS pause, resume boundary, excluded text and sensitive MIME', flush=True)
        file = Path(directory, '中文 % #.txt')
        file.write_text('test')
        png = base64.b64decode('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=')
        cases = [('text', text, '  中文 🦀\nWayland  '.encode()),
                 ('text', text, b'large' * 60000),
                 ('image', 'image/png', png),
                 ('files', 'text/uri-list', (file.as_uri() + '\r\n').encode())]
        for n, (kind, mime, data) in enumerate(cases, 1):
            set_data(mime, data)
            entry = wait_for(lambda: (page := query())['total'] == n and page['items'][0], kind, 5)
            assert entry['kind'] == kind, entry['kind']
            result = action('copy_clip', id=entry['id'], paste=False)
            assert result['copied'] and not result['pasteRequested'], result
            revision = query()['revision']
            received = read(mime)
            if kind == 'image':
                import gi
                gi.require_version("GdkPixbuf", "2.0")
                from gi.repository import GdkPixbuf
                def pixels(blob):
                    loader = GdkPixbuf.PixbufLoader.new()
                    loader.write(blob)
                    loader.close()
                    return loader.get_pixbuf().get_pixels()
                assert pixels(received) == pixels(data)
            else:
                assert received == data, (len(received), len(data))
            time.sleep(.15)
            assert query()['revision'] == revision
            print('PASS external GTK capture and readback', mime, len(data), flush=True)
        file.unlink()
        assert invoke('copy_clip', {'id': entry['id'], 'paste': False})['error']['code'] == 'missing_file'
        subprocess.run([cli, 'copy', 'Wayland-cli-fixture'], env=env, check=True, timeout=10)
        assert read(text) == b'Wayland-cli-fixture'
        assert query()['total'] == len(cases)
        set_data(text, b'after CLI')
        wait_for(lambda: query()['total'] == len(cases) + 1, 'capture after CLI')
        print('PASS missing file, CLI selection survives exit, no self-capture', flush=True)
    finally:
        if source:
            source.terminate()
            source.wait(timeout=3)


def paste(invoke, current, switch, wait_for, env, fixture, binary):
    assert env.get('UCLIP_PRIVATE_WAYLAND') == '1' and not env.get('DISPLAY')
    text = 'UClip-Wayland-6793'
    created = invoke('create_text', {'text': text})
    assert created['ok'], created
    editor = subprocess.Popen([fixture, 'editor', 'text'], env=env, stdout=subprocess.PIPE)
    try:
        time.sleep(.65)
        subprocess.run([binary, '--quick-paste'], env=env, timeout=8, check=True)
        wait_for(lambda: switch('quick-paste'), 'shortcut panel')
        view = wait_for(lambda: (v := current('quick_paste_snapshot')['value'])
                        and not v['loading'] and v, 'panel slots')
        assert not view['copyOnly'] and view['items'][0]['text'] == text, view
        # A pending main-window hover must not take focus from Quick Paste.
        late = invoke('show_hover_preview', {'request': {
            'id': created['value'], 'token': str(uuid.uuid4()), 'kind': 'text', 'source': 'UClip',
            'savedAt': '1764000000000', 'size': None,
            'anchor': {'x': 30, 'y': 88, 'width': 180, 'height': 24},
        }})
        assert late == {'ok': True, 'value': False}, late
        result = current('select_quick_paste', {'token': view['token'], 'slot': 0})
        assert result['ok'] and result['value']['pasteRequested'], result
        assert select.select([editor.stdout], [], [], 4)[0], 'no text in external editor'
        assert editor.stdout.readline() == text.encode() + b'\n'
        print('PASS compositor command, Quick Paste and exact external GTK receipt', flush=True)
    finally:
        editor.terminate()
        editor.wait(timeout=3)
