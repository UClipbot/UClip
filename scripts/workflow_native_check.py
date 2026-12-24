"""Run with scripts/isolated-copy-paste.py --workflow-only on an empty private desktop."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile


def run(invoke, execute, click, wait_for):
    def call(command, **args):
        result = invoke(command, args)
        assert result['ok'], result
        return result['value']

    def tool(action, **args):
        return call('history_tools', request=dict(action=action, **args))

    def button(name):
        selector = f'[data-testid="{name}"]'
        wait_for(lambda: execute('return !!document.querySelector(arguments[0])', [selector]), name)
        click(selector)

    button('ht-welcome-close')
    ids = [call('create_text', text=text) for text in [
        '明天 10:30 开发评审', '本周发布清单', '请确认测试环境的版本号和构建时间。',
    ]]
    assert len(tool('add', ids=ids)['desk']['queue']) == 3
    order = [ids[0], ids[2], ids[1]]
    assert [row['id'] for row in tool('up', ids=ids[-1:])['desk']['queue']] == order
    tool('metadata', clip=dict(id=ids[-1], expectedRevision='0'),
         labels=dict(title='回归前确认', tags=['客户端', '验收']))
    result = call('history_query', request=dict(query='版时', regex=False, offset=0),
                  options=dict(fuzzy=True, tag='验收'))
    assert [row['id'] for row in result['items']] == ids[-1:]
    assert call('history_query', request=dict(query='验收', regex=False, offset=0))['items']

    # No external paste target exists. The exact order must survive the failed request.
    assert not invoke('history_tools', {'request': dict(action='next')})['ok']
    assert [row['id'] for row in tool('status')['desk']['queue']] == order
    wait_for(lambda: execute("return document.querySelectorAll('[data-row-main]').length===3"), 'history')
    if not execute("return document.querySelector('[data-testid=search-filters-button]').getBoundingClientRect().width"):
        subprocess.run(['xdotool', 'key', 'ctrl+f'], check=True)
    button('search-filters-button')
    for tab in ['queue', 'privacy', 'backup', 'search']:
        button(f'ht-tab-{tab}')
    button('ht-reset-filters')
    execute("""
      const input = document.querySelectorAll('.ht-field-grid input[type=text]')[1];
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(input, 'missing-tag');
      input.dispatchEvent(new Event('input', {bubbles:true}));
    """)
    print('PASS guide, label and fuzzy search, queue order after missing target, history tools')

    subprocess.run(['xdotool', 'key', 'Escape'], check=True)
    wait_for(lambda: execute('return !document.querySelector("[role=dialog]")'), 'close history tools')

    wait_for(lambda: execute('return !!document.querySelector(".empty-state .text-button")'), 'clear unmatched tag')
    click('.empty-state .text-button')
    wait_for(lambda: execute("return document.querySelectorAll('[data-row-main]').length===3"), 'reset advanced filters')

    def version():
        rows = call('history_query', request=dict(query='', regex=False, offset=0))['items']
        row = next(r for r in rows if r['id'] == ids[0])
        return dict(id=row['id'], expectedRevision=row['revision'])

    call('change_clip_pin', request=dict(**version(), pinned=True))
    tool('bind', clip=version(), value='Control+Alt+U')
    conflict = invoke('history_tools', {'request': dict(action='bind', clip=version(), value='Control+Shift+V')})
    assert not conflict['ok'] and conflict['error']['code'] == 'shortcut_conflict', conflict
    current = tool('status')
    assert not current['conflict'] and current['desk']['bindings'][ids[0]] == 'Control+Alt+U'
    with tempfile.TemporaryDirectory() as folder:
        output = Path(folder, 'received.json')
        receiver = subprocess.Popen([sys.executable, 'scripts/paste-receiver.py', str(output)])
        try:
            def received():
                try:
                    return json.loads(output.read_text())['text']
                except (OSError, json.JSONDecodeError):
                    return ''

            def target_active():
                result = subprocess.run(['xdotool', 'getactivewindow', 'getwindowname'],
                                        capture_output=True, text=True)
                return result.stdout.strip() == 'UClip native fixture receiver'

            wait_for(target_active, 'external GTK input')
            subprocess.run(['xdotool', 'key', 'ctrl+shift+v'], check=True)
            wait_for(lambda: execute('return document.hasFocus()'), 'main window activation')
            tool('merge')
            expected = '明天 10:30 开发评审\n请确认测试环境的版本号和构建时间。\n本周发布清单'
            wait_for(lambda: received() == expected, 'merged queue delivered')
            assert not tool('status')['desk']['queue']
            wait_for(target_active, 'original target restored')
            call('hide_main_window')
            wait_for(lambda: execute('return document.hidden'), 'main hidden before shortcut')
            subprocess.run(['xdotool', 'key', 'ctrl+alt+u'], check=True)
            wait_for(lambda: received() == expected + '明天 10:30 开发评审', 'pinned shortcut delivered')
            wait_for(lambda: execute('return document.hidden') and target_active(), 'main stays hidden after shortcut')
            print('PASS merged queue and independent pinned shortcut delivered to original GTK receiver')
        finally:
            receiver.terminate()
            receiver.wait(timeout=5)

    # The native feedback arrives during remount. It must survive the transition.
    tool('settings', prefs={**tool('status')['prefs'], 'lightweight': True})
    wait_for(lambda: execute('return !document.querySelector("[data-testid=search-filters-button]")'),
             'hidden main releases history')
    subprocess.run(['xdotool', 'key', 'ctrl+alt+u'], check=True)
    wait_for(lambda: execute('return !document.hidden && !!document.querySelector(".toast[role=status]")'),
             'shortcut fallback notification after waking')
    print('PASS lightweight remount preserves shortcut feedback')
