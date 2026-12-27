"""Test real plugins, selected records and an isolated X11 display with a single QR."""
import subprocess
import time
import tkinter as tk


def run(invoke, invoke_current, execute, click, wait, switch, close_settings, capture):
    encoder = 'app.uclip.clip-item-encode'
    scanner = 'app.uclip.qr-scanner'
    ocr = 'app.uclip.ocr'
    text = 'UClip · 选中的文本\nhttps://example.org/qr'

    def call(command, **args):
        result = invoke_current(command, args)
        assert result['ok'], result
        return result['value']

    def info(plugin):
        return next(entry for entry in call('plugins_list') if entry['manifest']['id'] == plugin)

    def ready(selector):
        wait(lambda: execute('''const node=document.querySelector(arguments[0]);
            return node && !node.disabled && node.getClientRects().length''', [selector]), selector)
        return selector

    def button(test):
        selector = ready(f'[data-testid="{test}"]')
        # Installing a plugin expands its shortcut settings and can push
        # the next card below the visible portion of the settings panel.
        execute('document.querySelector(arguments[0]).scrollIntoView({block:"nearest"})', [selector])
        return selector

    def history():
        query = dict(query='', regex=False, offset=0, kind=None, collectionId=None, expectedRevision=None)
        return call('history_query', request=query, trash=False)['items']

    def key(combo):
        subprocess.run(['xdotool', 'key', '--clearmodifiers', combo], check=True)

    def settings():
        click('[data-testid="footer-settings"]')
        click(ready('[data-settings-page=plugins]'))

    def record(plugin, field, combo):
        selector = button(f'plugin-{field}-shortcut-{plugin}')
        click(selector)
        ready(selector + '[aria-pressed=true]')
        key(combo)

    assert not invoke('change_plugin', {})['ok']
    assert not info(encoder)['installed'] and not info(scanner)['installed']
    prefs = call('get_settings')
    call('update_settings', request=dict(theme='light', language='zh-CN', expectedRevision=prefs['revision']))
    call('create_text', text=text)
    ready('[data-row-main]')
    settings()
    assert not invoke_current('run_plugin', {})['ok']
    button(f'plugin-install-{scanner}')
    search = ready('[data-testid=plugin-market-search]')
    def filter_market(query):
        execute('''const el = document.querySelector(arguments[0]);
            Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(el, arguments[1]);
            el.dispatchEvent(new Event('input', {bubbles:true}));''', [search, query])
    def row_count():
        return execute('''return document.querySelectorAll('[data-testid^="plugin-card-"]').length''')
    initial = row_count()
    assert initial >= 24
    assert execute('''return document.querySelectorAll('[data-testid^="plugin-icon-"]').length''') == initial
    assert info(ocr)['bundled'] and not info(ocr)['installed']
    filter_market('OCR')
    click(button(f'plugin-install-{ocr}'))
    wait(lambda: info(ocr)['enabled'], 'install offline OCR')
    assert not info(ocr)['screenAvailable']
    assert not execute('return !!document.querySelector(arguments[0])', [f'[data-testid="plugin-screen-shortcut-{ocr}"]'])
    click(button(f'plugin-uninstall-{ocr}'))
    click(button(f'plugin-confirm-uninstall-{ocr}'))
    wait(lambda: not info(ocr)['installed'], 'uninstall offline OCR')
    print('PASS optional offline OCR in marketplace, selected image only')
    filter_market('app.uclip.qr-scanner')
    wait(lambda: row_count() == 1, 'market search by id')
    click(button(f'plugin-expand-{scanner}'))
    ready(f'[data-testid="plugin-expand-{scanner}"][aria-expanded=true]')
    click(button('plugin-market-collapse'))
    ready(f'[data-testid="plugin-expand-{scanner}"][aria-expanded=false]')
    filter_market('')
    wait(lambda: row_count() == initial, 'clear market search')
    capture('plugin-market')
    for plugin in (encoder, scanner):
        click(button(f'plugin-install-{plugin}'))
        wait(lambda: info(plugin)['enabled'], 'installation')
    click(button('plugin-market-filter-installed'))
    wait(lambda: row_count() == 2, 'installed filter')
    click(button('plugin-market-collapse'))
    assert not execute('return !!document.querySelector(".pm-config-slot")')
    click(button('plugin-market-collapse'))
    wait(lambda: execute('return document.querySelectorAll(".pm-config-slot").length') == 2, 'expand all')
    click(button('plugin-market-filter-all'))
    wait(lambda: row_count() == initial, 'reset filter')
    record(encoder, 'item', 'alt+e')
    wait(lambda: info(encoder)['itemShortcut'], 'item shortcut', 5)
    record(scanner, 'screen', 'ctrl+alt+u')
    wait(lambda: info(scanner)['screenAvailable'], 'global shortcut', 5)
    scan = dict(id=scanner, digest=info(scanner)['digest'])
    for conflict in ('Control+F', 'Alt+E'):
        denied = invoke_current('plugin_shortcuts', dict(**scan, itemShortcut=None, screenShortcut=conflict))
        assert denied == {'ok': False, 'error': 'conflict'}, denied
        assert info(scanner)['screenAvailable']
    capture('plugin-keys')
    item_button = button(f'plugin-item-shortcut-{encoder}')
    item_error = f'[data-testid="plugin-card-{encoder}"] .plugin-card-feedback--error'
    item_key = info(encoder)['itemShortcut']
    assert item_key == {'code': 'KeyE', 'primary': False, 'alt': True, 'shift': False}, item_key
    item_label = execute('return document.querySelector(arguments[0]).innerText', [item_button])
    record(encoder, 'item', 'ctrl+alt+u')
    wait(lambda: execute('''const node=document.querySelector(arguments[0]);
        return node && !node.disabled && node.getAttribute("aria-pressed")==="false"''', [item_button]), 'item conflict stops recording', 5)
    wait(lambda: execute('''const node=document.querySelector(arguments[0]);
        return node && node.getClientRects().length && node.innerText.trim()''', [item_error]), 'item conflict error', 5)
    assert info(encoder)['itemShortcut'] == item_key, info(encoder)['itemShortcut']
    assert execute('return document.querySelector(arguments[0]).innerText', [item_button]) == item_label
    assert info(scanner)['screenAvailable']
    time.sleep(.25)
    switch('main')
    assert not execute('return !!document.querySelector(".plugin-result")')
    switch('settings')
    click(ready('[data-settings-page=appearance]'))
    wait(lambda: execute("""return !!document.querySelector('#row-plugin-select option[value="app.uclip.qr-scanner"]')"""), 'plugins in display settings')
    execute('document.querySelector("#lineCounts").scrollIntoView({block:"center"})')
    click('#rowNumbers')
    assert execute('return document.querySelector("#lineCounts").checked')
    click('#lineCounts')
    assert not execute('return document.querySelector("#lineCounts").checked')
    click('#lineCounts')
    for plugin in (encoder, scanner):
        execute('''const select = document.querySelector('#row-plugin-select');
            select.value = arguments[0];
            select.dispatchEvent(new Event('change', { bubbles: true }));''', [plugin])
    wait(lambda: execute('return document.querySelectorAll(".row-plugin-chip").length') == 2, 'row plugin preferences')
    assert execute('return document.querySelectorAll(".row-plugin-chip > svg:first-child").length') == 2
    capture('history-display-settings')
    close_settings()
    main_id = subprocess.check_output(['xdotool', 'search', '--onlyvisible', '--name', '^UClip$'], text=True).splitlines()[-1]
    subprocess.run(['xdotool','windowfocus','--sync',main_id], check=True)
    click('[data-row-main]')
    execute('document.querySelector("[data-row-main]").focus()')
    ready('.clip-row-meta .row-line-count')
    assert execute('return document.querySelectorAll(".row-line-count").length') == 1
    assert execute('return document.querySelector(".row-line-count").innerText') == '2 行'
    assert not execute('return !!document.querySelector(".row-leading")')
    assert not execute("""return !!document.querySelector('[data-testid="row-plugin-app.uclip.qr-scanner"]')""")
    shortcut = button('row-plugin-' + encoder)
    execute('document.activeElement.blur()')
    subprocess.run(['xdotool', 'mousemove', '1', '1'], check=True)
    assert execute('''
        const plugin = document.querySelector(arguments[0]);
        const row = plugin.closest('.clip-row');
        const copy = row.querySelector('.row-copy');
        const a = plugin.getBoundingClientRect(), b = copy.getBoundingClientRect();
        return plugin.parentElement === copy.parentElement && plugin.querySelector('svg') &&
            !plugin.textContent.trim() && plugin.title && plugin.getAttribute('aria-label') &&
            a.top === b.top && a.height === b.height && a.right <= b.left &&
            plugin.contains(document.elementFromPoint(a.x + a.width / 2, a.y + a.height / 2)) &&
            !document.querySelector('.row-plugin-buttons');
    ''', [shortcut]), 'plugin shortcut shares the action row without hover or focus'
    capture('history-plugin-buttons')
    click(shortcut)
    button('plugin-result-image')
    click(button('plugin-result-close'))
    click('[data-row-main]')
    execute('document.querySelector("[data-row-main]").focus()')
    key('alt+e')
    button('plugin-result-image')
    wait(lambda: execute('return document.querySelector(".plugin-result-image").naturalWidth'), 'QR image')
    qr = execute('return document.querySelector(".plugin-result-image").src').split(',', 1)[1]
    capture('plugin-encode')
    assert len(history()) == 1
    click(button('plugin-result-copy'))
    wait(lambda: execute('return !!document.querySelector(".plugin-result .plugin-card-feedback")'), 'copy')
    copied = subprocess.check_output(['xclip', '-o', '-selection', 'clipboard', '-target', 'image/png'])
    assert copied.startswith(b'\x89PNG')
    assert len(history()) == 1
    click(button('plugin-result-save'))
    wait(lambda: len(history()) == 2, 'save image')
    # A retry must never read a revision the user did not select.
    source = next(item for item in history() if item['preview'].startswith('UClip'))
    changed = call('update_clip_note', request=dict(
        id=source['id'], expectedRevision=source['revision'], note='changed during preview'))
    ready(f'[data-clip-id="{source["id"]}"][data-clip-revision="{changed["revision"]}"]')
    click(button('plugin-result-retry'))
    button('plugin-result-error')
    assert not execute('return !!document.querySelector(".plugin-result-image")')
    click(button('plugin-result-close'))
    click(ready('[data-clip-type=image] [data-row-main]'))
    click(ready('[data-clip-type=image] .row-more'))
    # A plugin pinned to the row is intentionally omitted from that row's menu.
    ready('[data-testid=pin-image]')
    assert not execute('return !!document.querySelector(arguments[0])',
                       [f'[data-testid="clip-plugin-action-{scanner}-scan"]'])
    key('Escape')
    click(button(f'row-plugin-{scanner}'))
    assert execute('return document.querySelector(arguments[0]).innerText', [button('plugin-result-text')]) == text
    capture('plugin-scan')
    click(button('plugin-result-copy'))
    wait(lambda: subprocess.check_output(['xclip', '-o', '-selection', 'clipboard']).decode() == text, 'copy text')
    click(button('plugin-result-close'))
    assert len(history()) == 2
    fixture = tk.Tk()
    try:
        fixture.overrideredirect(True)
        fixture.geometry('+825+30')
        image = tk.PhotoImage(data=qr).zoom(2)
        tk.Label(fixture, image=image, borderwidth=0).pack()
        fixture.update()
        time.sleep(.25)
        fixture.update()
        click('[aria-label="更多选项"]')
        click(button(f'more-plugin-screen-{scanner}'))
        assert execute('return document.querySelector(arguments[0]).innerText', [button('plugin-result-text')]) == text
        click(button('plugin-result-close'))
        call('hide_main_window')
        # Xvfb sends expose events for the area formerly covered by UClip.
        fixture.update()
        wait(lambda: not execute('return !!document.querySelector(".plugin-result")'), 'menu result closed')
        start = time.monotonic()
        key('ctrl+alt+u')
        assert execute('return document.querySelector(arguments[0]).innerText', [button('plugin-result-text')]) == text
        print(f'Global screen scan and restore took {time.monotonic() - start:.2f}s')
        click(button('plugin-result-close'))
    finally:
        fixture.destroy()
    settings()
    click(button(f'plugin-toggle-{scanner}'))
    wait(lambda: not info(scanner)['enabled'], 'disable')
    assert not info(scanner)['screenAvailable']
    switch('main')
    wait(lambda: execute('return !document.querySelector(arguments[0])',
                         [f'[data-testid="row-plugin-{scanner}"]']), 'disabled plugin leaves the action row')
    switch('settings')
    key('ctrl+alt+u')
    time.sleep(.25)
    switch('main')
    assert not execute('return !!document.querySelector(".plugin-result")')
    switch('settings')
    click(button(f'plugin-toggle-{scanner}'))
    wait(lambda: info(scanner)['screenAvailable'], 'reactivate')
    switch('main')
    ready(f'[data-testid="row-plugin-{scanner}"]')
    switch('settings')
    click(button(f'plugin-configure-{scanner}'))
    click(button(f'plugin-uninstall-{scanner}'))
    click(button(f'plugin-confirm-uninstall-{scanner}'))
    wait(lambda: not info(scanner)['installed'], 'uninstall')
    assert not info(scanner)['screenAvailable']
    close_settings()
    assert not invoke('run_plugin', dict(**scan, action='scan', clip=None))['ok']
    assert len(history()) == 2
    print('Plugin marketplace, ACLs, shortcuts, copy, save, QR and uninstall checks passed')

    # v2 actions copy directly, including a native file list rather than a path string.
    import base64
    from pathlib import Path
    from urllib.parse import unquote, urlparse

    codec = 'app.uclip.base64'
    settings()
    click(button(f'plugin-install-{codec}'))
    wait(lambda: info(codec)['enabled'], 'Base64 installation')
    close_settings()

    def transform(clip_id, action):
        row = f'[data-clip-id="{clip_id}"]'
        click(ready(row + ' [data-row-main]'))
        click(ready(row + ' .row-more'))
        click(button(f'clip-plugin-action-{codec}-{action}'))
        wait(lambda: not execute('return !!document.querySelector(".plugin-result")'), 'direct copy')

    def clipboard(target):
        result = subprocess.run(['xclip', '-o', '-selection', 'clipboard', '-target', target],
                                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=3)
        return result.stdout

    def close_banner():
        click(button('plugin-copy-close'))
        wait(lambda: not execute('return !!document.querySelector(".plugin-copy-banner")'), 'closed banner')

    def clipboard_file():
        uri = wait(lambda: clipboard('text/uri-list'), 'decoded file').decode().strip()
        assert uri.startswith('file:')
        file = Path(unquote(urlparse(uri).path))
        label = button('plugin-copy-filename')
        assert execute('return document.querySelector(arguments[0]).textContent', [label]) == file.name
        assert file.name.startswith('decoded_')
        return file

    transform(source['id'], 'encode')
    encoded = base64.b64encode(text.encode())
    wait(lambda: clipboard('UTF8_STRING') == encoded, 'Base64 text')
    close_banner()
    for action, expected in [
        ('encode-url', base64.urlsafe_b64encode(text.encode()).rstrip(b'=')),
        ('encode-data-url', b'data:text/plain;charset=utf-8;base64,' + encoded),
    ]:
        transform(source['id'], action)
        wait(lambda: clipboard('UTF8_STRING') == expected, action)
        close_banner()
    encoded_id = call('create_text', text=encoded.decode())
    transform(encoded_id, 'decode')
    wait(lambda: clipboard('UTF8_STRING') == text.encode(), 'decoded UTF-8')
    button('plugin-copy-banner')
    assert not execute('return !!document.querySelector(".plugin-copy-banner :focus, .plugin-copy-banner img, .plugin-copy-banner pre")')
    capture('plugin-base64-text')
    click(button('plugin-copy-preview'))
    assert execute('return document.querySelector(arguments[0]).textContent', [button('plugin-copy-preview-text')]) == text
    click(button('plugin-copy-preview-close'))
    click(button('plugin-copy-as-file'))
    assert clipboard_file().read_bytes() == text.encode()
    click(button('plugin-copy-as-text'))
    wait(lambda: clipboard('UTF8_STRING') == text.encode(), 'file back to text')
    button('plugin-copy-as-file')
    key('Escape')
    wait(lambda: not execute('return !!document.querySelector(".plugin-copy-banner")'), 'Escape dismisses only the banner')
    transform(call('create_text', text='data:image/png;base64,' + qr), 'decode')
    wait(lambda: clipboard('image/png').startswith(b'\x89PNG'), 'decoded image')
    click(button('plugin-copy-preview'))
    image = button('plugin-copy-preview-image')
    wait(lambda: execute('return document.querySelector(arguments[0]).naturalWidth', [image]), 'image preview')
    capture('plugin-base64-preview')
    click(button('plugin-copy-preview-close'))
    click(button('plugin-copy-as-file'))
    assert clipboard_file().read_bytes() == base64.b64decode(qr)
    close_banner()
    binary = b'\x00\xff\x80\x01'
    binary_id = call('create_text', text=base64.b64encode(binary).decode())
    transform(binary_id, 'decode')
    file = clipboard_file()
    assert file.read_bytes() == binary
    assert not execute('return !!document.querySelector(arguments[0])', ['[data-testid="plugin-copy-as-text"]'])
    capture('plugin-base64-file')
    close_banner()
    # A rejected explicit text conversion leaves the previous file on the clipboard.
    row = f'[data-clip-id="{binary_id}"]'
    click(ready(row + ' .row-more'))
    click(button(f'clip-plugin-action-{codec}-decode-text'))
    button('plugin-result-error')
    assert unquote(urlparse(clipboard('text/uri-list').decode().strip()).path) == str(file)
    click(button('plugin-result-close'))
    assert len(history()) == 5
    print('Base64 encoding, previews, lossless file copy, clipboard safety and history checks passed')

    # A 16 MiB source produces 22,369,624 bytes of text, larger than one
    # ChangeProperty request on X11. Read the actual selection via INCR.
    execute('''window.largePluginTest = null;
        window.__TAURI_INTERNALS__.invoke("create_text", {text: "x".repeat(16*1024*1024)})
        .then(id => window.largePluginTest = {id}, error => window.largePluginTest = {error});''')
    large = wait(lambda: execute('return window.largePluginTest'), '16 MiB source', 45)
    assert 'id' in large, large
    transform(large['id'], 'encode')
    button('plugin-copy-banner')
    published = clipboard('UTF8_STRING')
    assert published == base64.b64encode(b'x' * (16 * 1024 * 1024))
    click(button('plugin-copy-preview'))
    preview = button('plugin-copy-preview-text')
    assert execute('return document.querySelector(arguments[0]).textContent.length', [preview]) == 65536
    click(button('plugin-copy-preview-close'))
    close_banner()
    assert len(history()) == 6
    print('Full-size Base64 clipboard and bounded preview checks passed')
