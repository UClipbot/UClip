#!/usr/bin/python3
"""Controlled external GTK paste target. Synthetic data stays in the temporary test directory."""
import json
import sys
import time
from pathlib import Path
import gi
gi.require_version('Gtk', '3.0')
from gi.repository import Gtk, Gdk, GLib
result = Path(sys.argv[1])
scenario = sys.argv[2] if len(sys.argv) > 2 else None
window = Gtk.Window(title='UClip series fixture' if scenario else 'UClip native fixture receiver')
window.set_default_size(480, 300)
view = Gtk.TextView()
if scenario:
    fields = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
    other = Gtk.TextView()
    fields.pack_start(view, True, True, 0)
    fields.pack_start(other, True, True, 0)
    window.add(fields)
    view.set_editable(scenario != 'readonly')
else:
    window.add(view)
clipboard = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)

def paste(_view, event):
    ctrl_v = event.keyval in (Gdk.KEY_v, Gdk.KEY_V) and event.state & Gdk.ModifierType.CONTROL_MASK
    shift_insert = event.keyval == Gdk.KEY_Insert and event.state & Gdk.ModifierType.SHIFT_MASK
    if not (ctrl_v or shift_insert):
        return False
    ok, targets = clipboard.wait_for_targets()
    names = [target.name() for target in targets] if ok else []
    if 'text/uri-list' in names:
        selection = clipboard.wait_for_contents(Gdk.Atom.intern('text/uri-list', False))
        result.write_text(json.dumps({'kind': 'files', 'uris': selection.get_uris()}, ensure_ascii=False))
        return True
    if clipboard.wait_is_image_available():
        image = clipboard.wait_for_image()
        pixels = image.get_pixels()
        width, height, channels, stride = image.get_width(), image.get_height(), image.get_n_channels(), image.get_rowstride()
        rgba = []
        for y in range(height):
            for x in range(width):
                value = list(pixels[y * stride + x * channels:y * stride + x * channels + channels])
                rgba.extend(value if channels == 4 else value + [255])
        result.write_text(json.dumps({'kind': 'image', 'width': width, 'height': height, 'rgba': rgba}))
        return True
    return False

def record_text():
    def contents(field):
        buf = field.get_buffer()
        return buf.get_text(*buf.get_bounds(), True)

    data = {'kind': 'text', 'text': contents(view)}
    if scenario:
        data['other'] = contents(other)
    if scenario == 'slow':
        other.grab_focus()
    result.write_text(json.dumps(data, ensure_ascii=False))
    return False

def move_caret():
    # Move between completed requests, not during confirmation of the first.
    request = result.with_suffix('.move')
    if not request.exists():
        return True
    buf = view.get_buffer()
    buf.place_cursor(buf.get_start_iter())
    request.unlink()
    return False

def changed(_buffer):
    if scenario == 'slow':
        result.with_suffix('.editing').touch()
        time.sleep(.38)
    GLib.idle_add(record_text)

# Direct insertion does not send Ctrl+V. Observe the actual buffer instead.
view.get_buffer().connect('changed', changed)
if scenario:
    other.get_buffer().connect('changed', changed)
if scenario == 'drift':
    GLib.timeout_add(20, move_caret)
view.connect('key-press-event', paste)
window.connect('destroy', Gtk.main_quit)
window.show_all()
view.grab_focus()
Gtk.main()
