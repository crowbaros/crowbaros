"""Reads the controls of the apps in a session: what each tells Fulcrum of its window, and where that window is."""
from collections import Counter
from dataclasses import dataclass, field
import os
import socket
import struct
import threading

from live_wire import Arguments, Connection

STATES = ('disabled', 'focused', 'focusable', 'checked', 'mixed', 'selected', 'expanded', 'collapsed', 'editable',
          'read_only', 'pressed', 'multiline', 'modal', 'required', 'invalid')
SAID = {'disabled', 'focused', 'checked', 'mixed', 'selected', 'expanded', 'collapsed', 'pressed', 'invalid'}
CLICK = 1
CHUNK = 65536
MOST_DESCRIPTORS = 28
CHOICES = {'list_box_option', 'menu_item', 'menu_item_check_box', 'menu_item_radio', 'menu_list_option'}
MENU_EDGE = 6


@dataclass(frozen=True)
class Control:
    number: int
    parent: int
    index: int
    role: str
    name: str
    value: str
    states: frozenset
    clicks: bool
    x: int
    y: int
    width: int
    height: int

    @property
    def middle(self):
        return self.x + self.width / 2, self.y + self.height / 2

    def holds(self, x, y, around=0):
        return self.x - around <= x < self.x + self.width + around and self.y - around <= y < self.y + self.height + around


@dataclass(eq=False)
class Window:
    """What an app said of one surface: the tree as it stands and the changes its next commit brings."""
    app: str = ''
    title: str = ''
    current: dict = field(default_factory=dict)
    pending: dict = field(default_factory=dict)

    def commit(self):
        """Makes the pending tree current. What the root no longer reaches is dropped, as Fulcrum drops it."""
        if self.pending != self.current:
            self.current = self.pending
            self.current = {control.number: control for control in self.controls()}
            self.pending = dict(self.current)

    def controls(self):
        """The controls from the root down, each parent's in their order, which is the order they are drawn in."""
        children = {}
        for number, control in self.current.items():
            children.setdefault(control.parent, []).append((control.index, number))
        ordered, waiting = [], [number for _, number in sorted(children.get(0, ()), reverse=True)]
        while waiting:
            number = waiting.pop()
            ordered.append(self.current[number])
            waiting += [child for _, child in sorted(children.get(number, ()), reverse=True)]
        return ordered


class Reader:
    """Follows the messages of one app to Fulcrum, for its windows and their trees."""

    def __init__(self):
        self.data = b''
        self.kinds = {1: 'wl_display'}
        self.surfaces = {}
        self.toplevels = {}
        self.windows = {}

    def feed(self, data):
        self.data += data
        while len(self.data) >= 8:
            target, word = struct.unpack_from('=II', self.data)
            size = word >> 16
            if size < 8:
                raise ValueError('A message is shorter than its header')
            if len(self.data) < size:
                return
            body, self.data = self.data[8:size], self.data[size:]
            if handler := getattr(self, f"{self.kinds.get(target)}_{word & 0xffff}", None):
                handler(target, Arguments(body))

    def wl_display_1(self, _, given):
        self.kinds[given.number()] = 'wl_registry'

    def wl_registry_0(self, _, given):
        given.number()
        kind = given.text()
        given.number()
        self.kinds[given.number()] = kind

    def wl_compositor_0(self, _, given):
        self.kinds[given.number()] = 'wl_surface'

    def wl_surface_0(self, surface, _):
        self.windows.pop(surface, None)
        self.kinds.pop(surface, None)

    def wl_surface_6(self, surface, _):
        if window := self.windows.get(surface):
            window.commit()

    def xdg_wm_base_2(self, _, given):
        role = given.number()
        self.kinds[role] = 'xdg_surface'
        self.surfaces[role] = given.number()

    def xdg_surface_1(self, role, given):
        toplevel = given.number()
        self.kinds[toplevel] = 'xdg_toplevel'
        self.toplevels[toplevel] = self.surfaces[role]

    def xdg_toplevel_2(self, toplevel, given):
        self.window(self.toplevels[toplevel]).title = given.text()

    def xdg_toplevel_3(self, toplevel, given):
        self.window(self.toplevels[toplevel]).app = given.text()

    def window(self, surface):
        return self.windows.setdefault(surface, Window())

    def crowbar_app_tree_v1_0(self, _, given):
        window = self.window(given.number())
        number, parent, index = given.number(), given.number(), given.number()
        role, name, value = given.text(), given.text(), given.text()
        states, actions = given.number(), given.number()
        window.pending[number] = Control(
            number, parent, index, role, name, value,
            frozenset(state for bit, state in enumerate(STATES) if states >> bit & 1), bool(actions & CLICK),
            *(given.number(signed=True) for _ in range(4)))

    def crowbar_app_tree_v1_1(self, _, given):
        self.window(given.number()).pending.pop(given.number(), None)

    def crowbar_app_tree_v1_4(self, _, given):
        self.window(given.number()).pending.clear()


def pass_on(source, target, seen):
    """Carries bytes and descriptors one way until either end closes."""
    try:
        while True:
            data, descriptors, _, _ = socket.recv_fds(source, CHUNK, MOST_DESCRIPTORS, socket.MSG_CMSG_CLOEXEC)
            if not data:
                return
            try:
                seen(data)
                sent = socket.send_fds(target, [data], descriptors) if descriptors else 0
                target.sendall(data[sent:])
            finally:
                for descriptor in descriptors:
                    os.close(descriptor)
    except OSError:
        return
    finally:
        for end in (source, target):
            try:
                end.shutdown(socket.SHUT_RDWR)
            except OSError:
                continue


class Relay:
    """Takes the apps' connections at one path and carries each to Fulcrum's socket for apps."""

    def __init__(self, path, fulcrum):
        self.fulcrum = fulcrum
        self.lock = threading.Lock()
        self.readers = []
        self.server = socket.socket(socket.AF_UNIX)
        self.server.bind(str(path))
        self.server.listen()
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        while True:
            app, _ = self.server.accept()
            fulcrum = socket.socket(socket.AF_UNIX)
            fulcrum.connect(str(self.fulcrum))
            threading.Thread(target=self.carry, args=(app, fulcrum), daemon=True).start()

    def carry(self, app, fulcrum):
        reader = Reader()

        def seen(data):
            with self.lock:
                if reader in self.readers:
                    try:
                        reader.feed(data)
                    except (ValueError, LookupError, struct.error) as error:
                        self.readers.remove(reader)
                        print(f'An app is no longer read, only carried: {error!r}', flush=True)

        with self.lock:
            self.readers.append(reader)
        back = threading.Thread(target=pass_on, args=(fulcrum, app, lambda _: None), daemon=True)
        back.start()
        pass_on(app, fulcrum, seen)
        back.join()
        with self.lock:
            if reader in self.readers:
                self.readers.remove(reader)
        app.close()
        fulcrum.close()

    def open_windows(self):
        """Each window that has given controls: its app, its title and its controls from the root down."""
        with self.lock:
            return [(window.app, window.title, window.controls()) for reader in self.readers
                    for window in reader.windows.values() if window.current]

    def controls(self, app, title):
        """The controls of the app's window with this title, from the root down. Raises LookupError if two have it."""
        found = [controls for owner, name, controls in self.open_windows() if (owner, name) == (app, title)]
        if len(found) > 1:
            raise LookupError(f'{app} has {len(found)} windows called {title!r}, and their controls cannot be told apart')
        return found[0] if found else []


def named(controls):
    """The controls that have a name and a place, by that name. One that others share gets #2, #3 and on."""
    found, times = {}, Counter()
    for control in controls[1:]:
        if control.name and control.width and control.height:
            times[control.name] += 1
            count = times[control.name]
            found[control.name if count == 1 else f'{control.name}#{count}'] = control
    return found


def over(controls, target):
    """What is drawn over the middle of a control, by name, or None: something later in the tree, or a menu's edge."""
    x, y = target.middle
    later = controls[controls.index(target) + 1:]
    return next((control.name or control.role for control in later
                 if not below(controls, control, target) and (control.clicks or control.role in CHOICES)
                 and control.holds(x, y, MENU_EDGE if control.role in CHOICES else 0)), None)


def below(controls, control, target):
    """Whether `control` is somewhere inside `target` in the tree."""
    numbers = {control.number: control for control in controls}
    while control := numbers.get(control.parent):
        if control is target:
            return True
    return False


def described(name, control):
    said = ' '.join(state for state in STATES if state in control.states & SAID)
    value = f' = {control.value[:60]!r}' if control.value and control.value != control.name else ''
    return f"{control.role} {name!r}{value}{f' ({said})' if said else ''}"


@dataclass(frozen=True)
class Place:
    """Where a window's frame is on the display, and the rows from `top` to `bottom` that apps have to themselves."""
    x: int
    y: int
    width: int
    height: int
    title: str = ''
    top: int = 0
    bottom: int = 0

    def inside(self, root):
        """The left and top of what the frame holds, whose size the root of its controls has."""
        thick = (self.width - root.width) // 2
        return self.x + thick, self.y + self.height - thick - root.height


def focused_window(path):
    """Where Fulcrum has the window with the keyboard, and the height of the area it counts from.

    It is asked as the person's own programs ask.
    """
    connection = Connection(path)
    try:
        connection.bind('crowbar_windows_v1', 4, version=7)
        connection.send(4, 0, struct.pack('=I', 5))
        focused, title, place = None, '', (None, 0)
        while True:
            sender, event, body = connection.read()
            given = Arguments(body)
            if sender != 5:
                continue
            if event == 0:
                window, _, name = given.text(), given.text(), given.text()
                given.number()
                given.text()
                if given.number():
                    focused, title = window, name
            elif event == 5:
                window, _ = given.text(), given.number()
                x, y, width, height, _, usable = (given.number(signed=True) for _ in range(6))
                if window == focused:
                    place = Place(x, y, width, height, title), usable
            elif event in (1, 2):
                return place
    finally:
        connection.sock.close()
