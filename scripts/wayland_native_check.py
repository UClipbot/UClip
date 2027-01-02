"""External GTK checks. Set UCLIP_SOURCE_CHROME to also test a private Chrome profile."""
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
            assert entry['sourceApp'] == Path(fixture).name, entry['sourceApp']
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
        file.write_text('test')  # Keep the file slot usable for mixed continuous paste.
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


def paste(invoke, current, switch, wait_for, env, fixture, binary, execute):
    assert env.get('UCLIP_PRIVATE_WAYLAND') == '1' and not env.get('DISPLAY')
    for mode in ('text', 'multiline'):
        paste_series(invoke, current, switch, wait_for, env, fixture, binary, mode, execute)
    if env.get('UCLIP_SOURCE_CHROME'):
        paste_address(invoke, current, switch, wait_for, env, binary, execute)


def paste_series(invoke, current, switch, wait_for, env, fixture, binary, mode, execute):
    text = f'UClip-{mode}-甲🙂A'
    second = f'UClip-{mode}-乙🍋B'
    assert invoke('create_text', {'text': second})['ok']
    created = invoke('create_text', {'text': text})
    assert created['ok'], created
    editor = subprocess.Popen([fixture, 'editor', mode], env=env, stdout=subprocess.PIPE, bufsize=0)
    try:
        time.sleep(.65)
        subprocess.run([binary, '--quick-paste'], env=env, timeout=8, check=True)
        wait_for(lambda: switch('quick-paste'), 'shortcut panel')
        view = wait_for(lambda: (v := current('quick_paste_snapshot')['value'])
                        and not v['loading'] and v, 'panel slots')
        assert not view['copyOnly'] and [item['text'] for item in view['items'][:2]] == [text, second], view
        # A pending main-window hover must not take focus from Quick Paste.
        late = invoke('show_hover_preview', {'request': {
            'id': created['value'], 'token': str(uuid.uuid4()), 'kind': 'text', 'source': 'UClip',
            'savedAt': '1764000000000', 'size': None,
            'anchor': {'x': 30, 'y': 88, 'width': 180, 'height': 24},
        }})
        assert late == {'ok': True, 'value': False}, late
        execute("""window.quickLostFocus = false;
            window.addEventListener('blur', () => window.quickLostFocus = true, {once: true});
            document.querySelector('[data-testid="quick-continuous"]').click();""")
        wait_for(lambda: execute("""return document.querySelector('[data-testid="quick-continuous"]')
                                  .getAttribute('aria-pressed') === 'true'"""), 'continuous mode')
        for slot, expected in ((0, text), (1, text + second), (0, text + second + text)):
            result = current('select_quick_paste', {
                'token': view['token'], 'slot': slot, 'continuous': True,
            })
            assert result['ok'] and result['value']['pasteRequested'] and not result['value']['warning'], result
            assert select.select([editor.stdout], [], [], 4)[0], 'no text in external editor'
            assert editor.stdout.readline() == expected.encode() + b'\n'
            assert editor.poll() is None, editor.returncode
            assert execute('return !window.quickLostFocus && document.hasFocus() && !document.hidden')
            assert current('quick_paste_snapshot')['value']['token'] == view['token']
        if mode == 'text':
            # The fourth selection used to detach the editor. Dispatch a burst
            # through the panel so we also catch dropped queued digit keys.
            kinds = [item['kind'] for item in view['items']]
            for kind in ('image', 'files'):
                digit = str(kinds.index(kind) + 1)
                execute("""for (const key of arguments[0]) {
                    for (const event of ['keydown', 'keyup']) document.dispatchEvent(
                        new KeyboardEvent(event, {key, code: 'Digit' + key, bubbles: true}));
                }""", [digit + '21' + digit + '12'])
                for part in (second, text, text, second):
                    expected += part
                    assert select.select([editor.stdout], [], [], 4)[0], kind
                    assert editor.stdout.readline() == expected.encode() + b'\n'
                wait_for(lambda: execute("""return !document.querySelector(
                    '[data-testid="quick-continuous"]').disabled"""), 'digit queue drained')
                snapshot = current('quick_paste_snapshot')['value']
                assert snapshot['token'] == view['token'] and not snapshot['copyOnly'], snapshot
            print('PASS mixed image/file slots keep the editor and queued text', flush=True)
        execute("document.dispatchEvent(new KeyboardEvent('keydown', {key:'Escape', code:'Escape', bubbles:true}))")
        wait_for(lambda: current('quick_paste_snapshot')['value'] is None, 'Esc closes the panel')
        print('PASS visible continuous panel, ordered Unicode paste and Esc in GTK', mode, flush=True)
    finally:
        editor.terminate()
        editor.wait(timeout=3)


def paste_address(invoke, current, switch, wait_for, env, binary, execute):
    """Read back only the test browser's address bar on the private accessibility bus."""
    import dbus

    assert env.get('UCLIP_PRIVATE_WAYLAND') == '1' and not env.get('DISPLAY')
    text = 'https://example.invalid/甲🙂'
    assert invoke('create_text', {'text': text})['ok']
    address = dbus.SessionBus().get_object('org.a11y.Bus', '/org/a11y/bus')
    bus = dbus.bus.BusConnection(address.GetAddress(dbus_interface='org.a11y.Bus'))

    def call(node, interface, method, signature='', args=()):
        return bus.call_blocking(*node, 'org.a11y.atspi.' + interface, method, signature, args, timeout=1)

    def omnibox():
        root = ('org.a11y.atspi.Registry', '/org/a11y/atspi/accessible/root')
        for app in call(root, 'Accessible', 'GetChildren'):
            pid = bus.call_blocking('org.freedesktop.DBus', '/org/freedesktop/DBus',
                                    'org.freedesktop.DBus', 'GetConnectionUnixProcessID', 's', (app[0],))
            if pid != browser.pid:
                continue
            for frame in call(app, 'Accessible', 'GetChildren'):
                if call(frame, 'Accessible', 'GetAttributes').get('class') != 'BrowserRootView':
                    continue
                # Look up the focused address bar, ignoring the new-tab document.
                rule = ([1 << 12, 0], 1, {'class': 'OmniboxViewViews'}, 1, [0] * 4, 1, [], 1, False)
                nodes = call(frame, 'Collection', 'GetMatches', '(aiia{ss}iaiiasib)uib', (rule, 1, 2, True))
                if len(nodes) == 1:
                    return nodes[0]

    browser = subprocess.Popen([
        env['UCLIP_SOURCE_CHROME'], '--user-data-dir=' + str(Path(env['HOME'], 'test-chrome')),
        '--no-first-run', '--no-default-browser-check', '--password-store=basic',
        '--disable-background-networking', '--disable-sync', '--ozone-platform=wayland',
        '--disable-gpu', '--disable-extensions', '--disable-search-engine-choice-screen',
        '--host-resolver-rules=MAP * ~NOTFOUND', 'chrome://newtab/',
    ], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        entry = wait_for(omnibox, 'Chrome address bar')
        subprocess.run([binary, '--quick-paste'], env=env, timeout=8, check=True)
        wait_for(lambda: switch('quick-paste'), 'address bar panel')
        view = wait_for(lambda: (v := current('quick_paste_snapshot')['value'])
                        and not v['loading'] and v, 'address bar slots')
        assert not view['copyOnly'] and view['items'][0]['text'] == text, view
        for continuous in (True, False):
            wait_for(lambda: execute("""return document.hasFocus() && !!document.querySelector(
                '[data-testid="quick-continuous"]:not([disabled])')"""), 'address bar panel ready')
            execute("""document.querySelector('[data-testid="quick-continuous"]').click()""")
            wait_for(lambda: current('quick_paste_snapshot')['value']['copyOnly'] == continuous,
                     'address bar only supports a single paste')
        result = current('select_quick_paste', {'token': view['token'], 'slot': 0})
        assert result['ok'] and result['value']['pasteRequested'] and not result['value']['warning'], result
        wait_for(lambda: omnibox() == entry and call(entry, 'Text', 'GetText', 'ii', (0, -1)) == text,
                 'Unicode text in the same address bar')
        print('PASS Chrome address bar single paste on Wayland', flush=True)
    finally:
        browser.terminate()
        browser.wait(timeout=6)
