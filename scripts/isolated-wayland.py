#!/usr/bin/python3
"""Run native checks with a private compositor, home, clipboard and session bus."""
import argparse
import os
from pathlib import Path
import shlex
import signal
import subprocess
import tempfile
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--compositor', choices=['weston', 'kwin', 'sway'], default='weston')
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='uclip-wayland-') as directory:
        root = Path(directory)
        runtime = root / 'runtime'
        runtime.mkdir(mode=0o700)
        env = os.environ.copy()
        for key in ('DISPLAY', 'XAUTHORITY', 'DBUS_SESSION_BUS_ADDRESS', 'GDK_SCALE',
                    'GDK_DPI_SCALE', 'WAYLAND_SOCKET', 'SWAYSOCK', 'NO_AT_BRIDGE'):
            env.pop(key, None)
        env.update(HOME=directory, XDG_RUNTIME_DIR=str(runtime), XDG_SESSION_TYPE='wayland',
                   GDK_BACKEND='wayland', QT_QPA_PLATFORM='wayland', UCLIP_PRIVATE_WAYLAND='1',
                   WAYLAND_DISPLAY='uclip-test', XDG_CURRENT_DESKTOP=args.compositor)
        for key in ('DATA', 'CONFIG', 'CACHE', 'STATE'):
            env['XDG_' + key + '_HOME'] = str(root / key.lower())

        smoke = ['/usr/bin/python3', 'scripts/native-smoke.py']
        if args.compositor == 'weston':
            compositor = ['weston', '--backend=headless', '--renderer=pixman',
                          '--socket=uclip-test', '--idle-time=0', '--no-config']
            smoke.append('--wayland-restrictions')
        else:
            fixture = root / 'gtk-fixture'
            flags = subprocess.check_output(['pkg-config', '--cflags', '--libs', 'gtk+-3.0'], text=True)
            subprocess.run(['cc', 'scripts/wayland_clipboard_fixture.c', '-o', fixture,
                            *shlex.split(flags)], check=True)
            smoke.extend(['--wayland-clipboard', str(fixture)])
            if args.compositor == 'kwin':
                compositor = ['kwin_wayland', '--virtual', '--no-lockscreen', '--no-kactivities',
                              '--width', '1600', '--height', '1000', '--socket', 'uclip-test']
            else:
                config = root / 'sway.conf'
                config.write_text('xwayland disable\noutput * mode 1600x1000\nfocus_follows_mouse no\n')
                env.update(WLR_BACKENDS='headless', WLR_RENDERER='pixman',
                           WLR_LIBINPUT_NO_DEVICES='1', WAYLAND_DISPLAY='wayland-1')
                compositor = ['sway', '--unsupported-gpu', '-c', str(config)]

        with (root / 'compositor.log').open('w+') as log:
            server = subprocess.Popen(['dbus-run-session', '--', *compositor], env=env,
                                      stdout=log, stderr=log, start_new_session=True)
            keyboard = None
            try:
                for _ in range(150):
                    if (runtime / env['WAYLAND_DISPLAY']).is_socket():
                        break
                    if server.poll() is not None:
                        raise RuntimeError('Compositor exited')
                    time.sleep(.05)
                else:
                    raise RuntimeError('Wayland socket timeout')
                if args.compositor == 'sway':
                    # A virtual seat with no keyboard cannot focus a GTK window.
                    keyboard = subprocess.Popen(['wtype', '-s', '120000'], env=env, stderr=log)
                time.sleep(.4)
                return subprocess.call(['dbus-run-session', '--', *smoke], env=env)
            except Exception:
                log.seek(0)
                print(log.read())
                raise
            finally:
                if keyboard:
                    keyboard.terminate()
                    keyboard.wait(timeout=5)
                if server.poll() is None:
                    os.killpg(server.pid, signal.SIGTERM)
                    try:
                        server.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        os.killpg(server.pid, signal.SIGKILL)
                        server.wait()
                # The document portal can outlive dbus-run-session briefly.
                # Let its FUSE mount detach before TemporaryDirectory walks it.
                for _ in range(40):
                    if str(runtime / 'doc') not in Path('/proc/self/mountinfo').read_text():
                        break
                    time.sleep(.025)


if __name__ == '__main__':
    raise SystemExit(main())
