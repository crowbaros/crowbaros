#!/usr/bin/env python3
"""Apps whose trees the compositor check reads from the accessibility bus
(#530), run in the guest as the person: `tree_apps.py gtk` or `tree_apps.py qt`.

The GTK 4 app has three windows: two titled "Tree Notes", of two sizes, and
one titled "Tree Other". Each window's button names its window, so a read
shows which window's tree it was given. Pressing the big window's button
renames the button and the window, which the check sees as a change.

The Qt 6 app has one window, "Tree Qt", with a button, a text field, and a
check box.
"""
import sys


def gtk():
    import gi

    gi.require_version("Gtk", "4.0")
    from gi.repository import Gtk

    app = Gtk.Application(application_id="org.crowbaros.TreeCheck")

    def window(title, size, label, on_press=None):
        win = Gtk.ApplicationWindow(application=app, title=title)
        win.set_default_size(*size)
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
        box.set_margin_top(40)
        box.set_margin_start(30)
        box.set_margin_end(30)
        button = Gtk.Button(label=label)
        if on_press:
            button.connect("clicked", lambda b: on_press(win, b))
        box.append(button)
        entry = Gtk.Entry()
        entry.set_text(f"{label} text")
        box.append(entry)
        check = Gtk.CheckButton(label="Remember")
        check.set_active(True)
        box.append(check)
        win.set_child(box)
        win.present()

    def pressed(win, button):
        button.set_label("Saved big")
        win.set_title("Tree Notes saved")

    def activate(app):
        window("Tree Notes", (400, 300), "Save big", pressed)
        window("Tree Notes", (300, 220), "Save small", lambda win, button: button.set_label("Saved small"))
        window("Tree Other", (420, 320), "Other")

    app.connect("activate", activate)
    app.run([])


def qt():
    from PyQt6.QtWidgets import QApplication, QCheckBox, QLineEdit, QPushButton, QVBoxLayout, QWidget

    app = QApplication(sys.argv)
    win = QWidget()
    win.setWindowTitle("Tree Qt")
    layout = QVBoxLayout(win)
    layout.setContentsMargins(30, 40, 30, 10)
    button = QPushButton("Qt Press")

    def toggle_title():
        win.setWindowTitle("Tree Qt" if win.windowTitle() == "Tree Qt pressed" else "Tree Qt pressed")

    button.clicked.connect(toggle_title)
    layout.addWidget(button)
    layout.addWidget(QLineEdit("qt text"))
    check = QCheckBox("Qt check")
    check.setChecked(True)
    layout.addWidget(check)
    layout.addStretch(1)
    win.resize(400, 300)
    win.show()
    app.exec()


if __name__ == "__main__":
    {"gtk": gtk, "qt": qt}[sys.argv[1]]()
