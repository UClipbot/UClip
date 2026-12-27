"""Run with scripts/isolated-copy-paste.py --workflow-only on an empty private desktop."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile


def run(invoke, execute, click, wait_for, capture):
    def call(command, **args):
        result = invoke(command, args)
        assert result['ok'], result
        return result['value']

    def tool(action, **args):
        return call('history_tools', request=dict(action=action, **args))

    def button(name):
        selector = f'[data-testid="{name}"]'
        wait_for(lambda: execute('return !!document.querySelector(arguments[0])', [selector + ':enabled']), name)
        click(selector)

    button('ht-welcome-close')
    settings = call('get_settings')
    call('update_settings', request=dict(theme='light', language='zh-CN', expectedRevision=settings['revision']))
    click('.app-more')
    button('paste-queue')
    wait_for(lambda: execute("""
        return document.querySelector('[data-testid=ht-queue-start]')?.disabled
            && !document.querySelector('[data-testid=ht-tab-queue]')?.disabled;
    """), 'empty queue editor')
    assert tool('status')['sequence'] is None
    assert not execute("return !!document.querySelector('[data-testid=ht-status]')")
    subprocess.run(['xdotool', 'key', 'Escape'], check=True)
    wait_for(lambda: execute('return !document.querySelector("[role=dialog]")'), 'close empty queue')
    ids = [call('create_text', text=text) for text in [
        '明天 10:30 开发评审', '本周发布清单', '请确认测试环境的版本号和构建时间。',
    ]]
    assert len(tool('add', ids=ids)['desk']['queue']) == 3
    assert tool('status')['sequence'] is None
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
    for tab in ['privacy', 'backup', 'search']:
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

            # Drive the actual queue with focus in the receiving application.
            # Every pasted string is checked outside UClip, not just in its counter.
            def keys(*args):
                subprocess.run(['xdotool', *args], check=True)

            def focus_main():
                keys('windowactivate', '--sync', main)
                wait_for(lambda: execute('return document.hasFocus()'), 'main focused')

            undo_positions = set()

            def progress(done):
                def ready():
                    state = tool('status')
                    sequence = state['sequence']
                    return (sequence and sequence['done'] == done and sequence['automatic']
                            and not sequence['paused']
                            and [row['id'] for row in state['desk']['queue']] == order[done:])
                wait_for(ready, 'queue progress ' + str(done))
                if done == len(order):
                    wait_for(lambda: execute("return !!document.querySelector('[data-testid=ht-seq-done]')"),
                             'queue completed with undo available')
                else:
                    wait_for(lambda: execute("return document.querySelector('.ht-seq-current-label')?.textContent",
                                             []) == labels[done], 'current queue item')
                wait_for(target_active, 'receiver keeps focus')
                assert execute('return !document.hidden')
                rect = execute("""
                    const button = document.querySelector('[data-testid=ht-queue-undo]');
                    const {x,y,bottom} = button.getBoundingClientRect();
                    return [Math.round(x),Math.round(y),bottom<=innerHeight,button.disabled];
                """)
                assert rect[2:] == [True, done == 0]
                undo_positions.add(tuple(rect[:2]))
                assert len(undo_positions) == 1, undo_positions

            call('copy_clip', id=ids[1], paste=False)
            tool('add', ids=order)
            assert subprocess.check_output(['xclip', '-o', '-selection', 'clipboard'], timeout=3).decode() == '本周发布清单'
            labels = [r['label'] for r in tool('status')['desk']['queue']]
            keys('key', 'ctrl+shift+v')
            wait_for(lambda: execute('return document.hasFocus()'), 'open queue from receiver')
            main = subprocess.check_output(['xdotool', 'getactivewindow'], text=True).strip()
            prefs = call('desktop_status')['preferences']
            call('update_desktop_preferences', request={
                **{k: v for k, v in prefs.items() if k != 'revision'},
                'autoHide': True, 'expectedRevision': prefs['revision'],
            })
            before = received()
            click('.app-more')
            button('paste-queue')
            progress(0)
            # The native blur timer fires after 300 ms. Starting a queue must
            # protect the window without changing the user's auto-hide setting.
            keys('sleep', '0.45')
            assert received() == before
            capture('queue-default')
            assert execute('return !document.hidden && !document.hasFocus()')
            assert call('desktop_status')['preferences']['autoHide']
            assert not invoke('history_tools', {'request': dict(action='remove', ids=order[:1])})['ok']
            keys('keydown', 'ctrl')
            try:
                for done, text in enumerate(['明天 10:30 开发评审', '请确认测试环境的版本号和构建时间。'], 1):
                    keys('keydown', 'v', 'sleep', '0.045', 'keyup', 'v')
                    before += text
                    progress(done)
                    wait_for(lambda: received() == before, 'repeat V in external control')
                    if done == 1:
                        capture('queue-active')
            finally:
                keys('keyup', 'ctrl')
            for done in (1, 0):
                focus_main()
                button('ht-queue-undo')
                progress(done)
                assert received() == before
            focus_main()
            keys('key', '--delay', '45', 'ctrl+v', 'sleep', '0.25')
            assert tool('status')['sequence']['done'] == 0
            button('ht-queue-manage')
            wait_for(lambda: execute("return !!document.querySelector('[data-testid=ht-queue-start]:enabled')"),
                     'manage remaining queue')
            button('ht-tab-queue')
            state = tool('status')
            assert state['sequence'] is None
            assert [r['id'] for r in state['desk']['queue']] == order
            capture('queue-manage')
            button('ht-queue-start')
            progress(0)
            keys('key', '--delay', '45', 'Shift+Insert')
            before += '明天 10:30 开发评审'
            progress(1)
            wait_for(lambda: received() == before, 'paste rewound item with Shift+Insert')
            call('copy_clip', id=ids[1], paste=False)
            wait_for(lambda: execute("return !!document.querySelector('[data-testid=ht-queue-resume]')"),
                     'pause on clipboard replacement')
            assert tool('status')['sequence']['done'] == 1
            capture('queue-paused')
            focus_main()
            button('ht-queue-resume')
            progress(1)
            # X11 clients may omit their PID. The user is pressing Ctrl+V
            # directly, so the queue should advance even for these windows.
            target = subprocess.check_output(['xdotool', 'getactivewindow'], text=True).strip()
            subprocess.run(['xprop', '-id', target, '-remove', '_NET_WM_PID'], check=True)
            for done, text in [(2, '请确认测试环境的版本号和构建时间。'), (3, '本周发布清单')]:
                keys('key', '--delay', '45', 'ctrl+v')
                before += text
                progress(done)
                wait_for(lambda: received() == before, 'paste after resume')
            subprocess.run(['xprop', '-id', target, '-f', '_NET_WM_PID', '32c',
                            '-set', '_NET_WM_PID', str(receiver.pid)], check=True)
            capture('queue-complete')
            focus_main()
            button('ht-queue-undo')
            progress(2)
            focus_main()
            button('ht-queue-exit')
            wait_for(lambda: execute("return !document.querySelector('[role=dialog]') && !!document.querySelector('[data-row-main]')"),
                     'exit restores the main history')
            assert tool('status')['sequence'] is None
            assert [r['id'] for r in tool('status')['desk']['queue']] == order[2:]
            capture('queue-exit')
            assert call('desktop_status')['preferences']['autoHide']
            if not execute("return document.querySelector('[data-testid=search-filters-button]').getBoundingClientRect().width"):
                keys('key', 'ctrl+f')
            button('search-filters-button')
            button('ht-tab-queue')
            wait_for(target_active, 'return to receiver for Esc')
            assert tool('status')['sequence']['done'] == 0
            keys('key', '--delay', '50', 'Escape')
            wait_for(lambda: tool('status')['sequence'] is None, 'Esc while receiver has focus')
            keys('key', '--delay', '45', 'ctrl+v')
            wait_for(lambda: received() == before + '本周发布清单', 'normal paste outside session')
            assert [r['id'] for r in tool('status')['desk']['queue']] == order[2:]
            call('hide_main_window')
            wait_for(lambda: execute('return document.hidden'), 'main hidden after sequence')
            print('PASS default sequential paste from menu and tab, management, Ctrl+V, Shift+Insert, undo, pause, completion, focus and exit')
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
