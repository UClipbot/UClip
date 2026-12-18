"""Test real plugins, selected records and an isolated X11 display with a single QR."""
import subprocess
import time
import tkinter as tk


def run(invoke, invoke_current, execute, click, wait, switch, close_settings, capture):
    encoder = 'app.uclip.clip-item-encode'
    scanner = 'app.uclip.qr-scanner'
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
        return ready(f'[data-testid="{test}"]')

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
    capture('plugin-market')
    for plugin in (encoder, scanner):
        click(button(f'plugin-install-{plugin}'))
        wait(lambda: info(plugin)['enabled'], 'installation')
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
    close_settings()
    main_id = subprocess.check_output(['xdotool', 'search', '--onlyvisible', '--name', '^UClip$'], text=True).splitlines()[-1]
    subprocess.run(['xdotool','windowfocus','--sync',main_id], check=True)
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
    click(button(f'clip-plugin-action-{scanner}-scan'))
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
    key('ctrl+alt+u')
    time.sleep(.25)
    switch('main')
    assert not execute('return !!document.querySelector(".plugin-result")')
    switch('settings')
    click(button(f'plugin-toggle-{scanner}'))
    wait(lambda: info(scanner)['screenAvailable'], 'reactivate')
    click(button(f'plugin-uninstall-{scanner}'))
    wait(lambda: not info(scanner)['installed'], 'uninstall')
    assert not info(scanner)['screenAvailable']
    close_settings()
    assert not invoke('run_plugin', dict(**scan, action='scan', clip=None))['ok']
    assert len(history()) == 2
    print('Plugin marketplace, ACLs, shortcuts, copy, save, QR and uninstall checks passed')
