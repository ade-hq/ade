#!/usr/bin/env python3
"""ADE-1206 probe, branch real/ade-1206-native-drop only.

A real X11 drag source, and the control's drop target, for linux-x11.sh.

  drag-source.py source <file> <x> <y>   a window that offers <file> as text/uri-list when dragged
  drag-source.py target <x> <y>          a window that accepts a dropped file and prints
                                         "CONTROL drop name=<name> size=<n> sha256=<hash>"

Both are 180x180 and print "READY <mode>" once shown. The pointer is moved by xdotool from
outside; the drag itself, the XDND exchange and the delivery are GTK's and the X server's own.
"""

import hashlib
import os
import sys

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, GLib, Gtk  # noqa: E402


def say(line):
    print(line, flush=True)


def window(title, x, y):
    win = Gtk.Window(type=Gtk.WindowType.TOPLEVEL, title=title)
    win.set_decorated(False)
    win.set_default_size(180, 180)
    win.move(x, y)
    win.connect("destroy", Gtk.main_quit)
    return win


def source(path, x, y):
    uri = GLib.filename_to_uri(os.path.abspath(path), None)
    win = window("ade-1206-drag-source", x, y)
    box = Gtk.EventBox()
    box.add(Gtk.Label(label="drag source"))
    box.drag_source_set(
        Gdk.ModifierType.BUTTON1_MASK,
        [Gtk.TargetEntry.new("text/uri-list", 0, 0)],
        Gdk.DragAction.COPY,
    )
    box.connect("drag-begin", lambda *_: say("SOURCE drag-begin"))
    box.connect("drag-data-get", lambda _w, _c, data, _i, _t: (data.set_uris([uri]), say("SOURCE data-get")))
    box.connect("drag-end", lambda *_: say("SOURCE drag-end"))
    box.connect("drag-failed", lambda _w, _c, result: (say(f"SOURCE drag-failed {result.value_nick}"), False)[1])
    win.add(box)
    win.show_all()
    say("READY source")


def target(x, y):
    win = window("ade-1206-drop-control", x, y)
    box = Gtk.EventBox()
    box.add(Gtk.Label(label="control target"))
    box.drag_dest_set(
        Gtk.DestDefaults.ALL,
        [Gtk.TargetEntry.new("text/uri-list", 0, 0)],
        Gdk.DragAction.COPY,
    )

    # DestDefaults.ALL answers the motion, asks for the data and finishes the drop by itself.
    def received(_widget, _context, _x, _y, data, _info, _time):
        uris = data.get_uris()
        for uri in uris:
            path = GLib.filename_from_uri(uri)[0]
            with open(path, "rb") as file:
                content = file.read()
            say(
                f"CONTROL drop name={os.path.basename(path)} size={len(content)}"
                f" sha256={hashlib.sha256(content).hexdigest()}"
            )
        if not uris:
            say("CONTROL drop without a file")

    seen = []

    def motion(*_):
        if not seen:
            seen.append(True)
            say("CONTROL motion")
        return False

    box.connect("drag-data-received", received)
    box.connect("drag-motion", motion)
    win.add(box)
    win.show_all()
    say("READY target")


def main():
    mode = sys.argv[1] if len(sys.argv) > 1 else ""
    if mode == "source" and len(sys.argv) == 5:
        source(sys.argv[2], int(sys.argv[3]), int(sys.argv[4]))
    elif mode == "target" and len(sys.argv) == 4:
        target(int(sys.argv[2]), int(sys.argv[3]))
    else:
        sys.exit(__doc__)
    Gtk.main()


if __name__ == "__main__":
    main()
