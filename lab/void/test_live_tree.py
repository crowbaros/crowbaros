import array
import contextlib
import io
import os
from pathlib import Path
import random
import socket
import struct
import tempfile
import threading
import time
import unittest
from unittest.mock import patch

import live_picture
import live_tree
import live_wire


def number(value):
    return struct.pack('=i' if value < 0 else '=I', value)


def text(value):
    raw = value.encode() + b'\0'
    return number(len(raw)) + raw + b'\0' * (-len(raw) % 4)


def message(target, request, *parts):
    body = b''.join(part if isinstance(part, bytes) else number(part) for part in parts)
    return struct.pack('=II', target, (len(body) + 8) << 16 | request) + body


def node(surface, ident, parent, index, role, name, value='', states=(), clicks=True, place=(0, 0, 10, 10)):
    bits = sum(1 << live_tree.STATES.index(state) for state in states)
    return message(9, 0, surface, ident, parent, index, text(role), text(name), text(value), bits, int(clicks), *place)


def opened(surface=20, app='org.example.App', title='One'):
    """What an app says to have a window with a tree: its globals, a surface, its role and its ID."""
    return b''.join((
        message(1, 1, 2), message(2, 0, 1, text('wl_compositor'), 6, 4), message(2, 0, 2, text('xdg_wm_base'), 6, 5),
        message(2, 0, 3, text('crowbar_app_tree_v1'), 2, 9), message(4, 0, surface), message(5, 2, surface + 1, surface),
        message(surface + 1, 1, surface + 2), message(surface + 2, 3, text(app)),
        message(surface + 2, 2, text(title))))


COMMIT = message(20, 6)


class Reading(unittest.TestCase):
    def read(self, data, sizes=None):
        reader = live_tree.Reader()
        while data:
            size = sizes.randint(1, 40) if sizes else len(data)
            reader.feed(data[:size])
            data = data[size:]
        return reader

    def names(self, reader, surface=20):
        return [control.name for control in reader.windows[surface].controls()]

    def test_a_tree_is_read_however_the_bytes_are_cut(self):
        for seed in range(40):
            source = random.Random(seed)
            count = source.randint(1, 20)
            names = [''.join(source.choices('ab é✓"', k=source.randint(0, 12))) for _ in range(count)]
            data = opened() + node(20, 1, 0, 0, 'window', 'App', place=(0, 0, 300, 200)) + b''.join(
                node(20, at + 2, 1, at, 'button', name, place=(-at, at, 5, 6)) for at, name in enumerate(names)) + COMMIT
            with self.subTest(seed=seed):
                reader = self.read(data, source)
                self.assertEqual(self.names(reader), ['App', *names])
                self.assertEqual((reader.windows[20].app, reader.windows[20].title), ('org.example.App', 'One'))
                last = reader.windows[20].controls()[-1]
                self.assertEqual((last.x, last.y, last.width, last.height), (1 - count, count - 1, 5, 6))

    def test_controls_come_from_the_root_down_in_their_parents_order(self):
        said = [node(20, 1, 0, 0, 'window', 'root'), node(20, 2, 1, 1, 'group', 'b'), node(20, 3, 1, 0, 'group', 'a'),
                node(20, 4, 2, 0, 'button', 'b1'), node(20, 5, 3, 1, 'button', 'a2'), node(20, 6, 3, 0, 'button', 'a1')]
        for seed in range(10):
            random.Random(seed).shuffle(said)
            self.assertEqual(self.names(self.read(opened() + b''.join(said) + COMMIT)), ['root', 'a', 'a1', 'a2', 'b', 'b1'])

    def test_a_change_shows_with_the_commit_that_brings_it(self):
        first = opened() + node(20, 1, 0, 0, 'window', 'root') + node(20, 2, 1, 0, 'button', 'Save') + COMMIT
        reader = self.read(first)
        reader.feed(node(20, 2, 1, 0, 'button', 'Saved') + node(20, 3, 1, 1, 'button', 'Undo'))
        self.assertEqual(self.names(reader), ['root', 'Save'])
        reader.feed(COMMIT)
        self.assertEqual(self.names(reader), ['root', 'Saved', 'Undo'])
        reader.feed(message(9, 1, 20, 2) + COMMIT)
        self.assertEqual(self.names(reader), ['root', 'Undo'])
        reader.feed(message(9, 4, 20) + node(20, 7, 0, 0, 'window', 'new') + COMMIT)
        self.assertEqual(self.names(reader), ['new'])
        reader.feed(message(20, 0))
        self.assertEqual(reader.windows, {})

    def test_what_a_removed_control_held_goes_with_it_unless_it_moved(self):
        reader = self.read(opened() + node(20, 1, 0, 0, 'window', 'root') + node(20, 2, 1, 0, 'group', 'old')
                           + node(20, 3, 2, 0, 'group', 'inner') + node(20, 4, 3, 0, 'button', 'stale')
                           + node(20, 5, 2, 1, 'button', 'moved') + COMMIT)
        reader.feed(message(9, 1, 20, 2) + node(20, 5, 1, 1, 'button', 'moved') + COMMIT)
        self.assertEqual(self.names(reader), ['root', 'moved'])
        reader.feed(node(20, 2, 1, 0, 'group', 'new') + COMMIT + node(20, 3, 2, 0, 'group', 'inner') + COMMIT)
        self.assertEqual(self.names(reader), ['root', 'new', 'inner', 'moved'])

    def test_what_is_not_about_windows_is_passed_over(self):
        reader = self.read(opened() + message(77, 3, 1, 2, 3) + message(4, 1, 30) + message(5, 0) + COMMIT)
        self.assertEqual(list(reader.windows), [20])
        with self.assertRaises(ValueError):
            reader.feed(struct.pack('=II', 1, 4 << 16))


class Naming(unittest.TestCase):
    def control(self, name, role='button', value='', states=(), size=10):
        return live_tree.Control(1, 1, 0, role, name, value, frozenset(states), True, 0, 0, size, size)

    def test_controls_that_share_a_name_are_told_apart_and_those_out_of_view_left_out(self):
        controls = [self.control('App', 'window'), self.control('Save'), self.control(''), self.control('Gone', size=0),
                    self.control('Save'), self.control('Undo'), self.control('Save')]
        found = live_tree.named(controls)
        self.assertEqual(list(found), ['Save', 'Save#2', 'Undo', 'Save#3'])
        self.assertIs(found['Save#2'], controls[4])

    def test_a_control_is_described_by_what_a_person_would_see(self):
        for control, said in ((self.control('Save', states=('disabled', 'focusable')), "button 'Save' (disabled)"),
                              (self.control('Name', 'text_input', 'Stub', ('editable', 'focused')),
                               "text_input 'Name' = 'Stub' (focused)"),
                              (self.control('Ready', 'status', 'Ready'), "status 'Ready'")):
            self.assertEqual(live_tree.described(control.name, control), said)


class Carrying(unittest.TestCase):
    def setUp(self):
        self.folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.fulcrum = self.enterContext(socket.socket(socket.AF_UNIX))
        self.fulcrum.bind(str(self.folder / 'fulcrum'))
        self.fulcrum.listen()
        self.relay = live_tree.Relay(self.folder / 'apps', self.folder / 'fulcrum')
        self.addCleanup(self.relay.server.close)

    def app(self):
        app = self.enterContext(socket.socket(socket.AF_UNIX))
        app.settimeout(5)
        app.connect(str(self.folder / 'apps'))
        there, _ = self.fulcrum.accept()
        there.settimeout(5)
        return app, self.enterContext(there)

    def until(self, reached):
        end = time.monotonic() + 5
        while not reached() and time.monotonic() < end:
            time.sleep(0.005)
        self.assertTrue(reached())

    def test_every_byte_and_descriptor_arrives_both_ways(self):
        app, there = self.app()
        with tempfile.TemporaryFile() as file:
            file.write(b'pixels')
            file.flush()
            app.sendmsg([message(77, 0, 5)], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array('i', [file.fileno()]))])
            data, descriptors, _, _ = socket.recv_fds(there, 4096, 4)
        self.assertEqual(data, message(77, 0, 5))
        self.assertEqual(os.pread(descriptors[0], 6, 0), b'pixels')
        os.close(descriptors[0])
        sent = random.Random(1).randbytes(700_000)
        writer = threading.Thread(target=there.sendall, args=(sent,))
        writer.start()
        got = b''
        while len(got) < len(sent):
            data = app.recv(65536)
            self.assertTrue(data)
            got += data
        writer.join()
        self.assertEqual(got, sent)

    def test_an_app_that_ends_is_forgotten_and_leaves_no_descriptor(self):
        before = len(os.listdir('/proc/self/fd'))
        for _ in range(5):
            app = socket.socket(socket.AF_UNIX)
            app.connect(str(self.folder / 'apps'))
            there, _ = self.fulcrum.accept()
            app.sendall(opened() + node(20, 1, 0, 0, 'window', 'root') + COMMIT)
            self.until(lambda: self.relay.controls('org.example.App', 'One'))
            app.close()
            while there.recv(65536):
                continue
            there.close()
            self.until(lambda: not self.relay.controls('org.example.App', 'One'))
        self.until(lambda: len(os.listdir('/proc/self/fd')) <= before)

    def test_an_app_that_says_something_wrong_still_reaches_fulcrum(self):
        app, there = self.app()
        wrong = struct.pack('=II', 1, 4 << 16) + b'and more'
        with contextlib.redirect_stdout(io.StringIO()) as said:
            for data in (wrong, b'still open'):
                app.sendall(data)
                self.assertEqual(there.recv(100), data)
        self.assertIn('only carried', said.getvalue())
        self.assertEqual(self.relay.readers, [])

    def test_a_window_is_read_by_its_title_and_not_guessed_at(self):
        for count, title in enumerate(('One', 'Two', 'Two'), 1):
            app, _ = self.app()
            app.sendall(opened(title=title) + node(20, 1, 0, 0, 'window', title) + node(20, 2, 1, 0, 'button', title) + COMMIT)
            self.until(lambda count=count: len(self.relay.open_windows()) == count)
        self.assertEqual([control.name for control in self.relay.controls('org.example.App', 'One')], ['One', 'One'])
        self.assertEqual(self.relay.controls('org.example.App', 'Three'), [])
        self.assertEqual(self.relay.controls('another', 'One'), [])
        with self.assertRaisesRegex(LookupError, '2 windows'):
            self.relay.controls('org.example.App', 'Two')


class Covering(unittest.TestCase):
    def tree(self, *controls):
        return [live_tree.Control(number, parent, 0, role, name, '', frozenset(), clicks, *place)
                for number, (parent, role, name, clicks, place) in enumerate(controls, 1)]

    def test_only_what_is_drawn_later_over_the_middle_of_a_control_covers_it(self):
        controls = self.tree(
            (0, 'window', 'root', False, (0, 0, 400, 400)), (1, 'button', 'before', True, (0, 0, 400, 400)),
            (1, 'combo_box', 'harness', True, (100, 100, 200, 30)), (1, 'combo_box', 'model', True, (100, 150, 200, 30)),
            (1, 'combo_box', 'mode', True, (100, 300, 200, 30)), (1, 'list_item', 'row', True, (0, 340, 300, 40)),
            (6, 'button', 'in the row', True, (140, 350, 20, 20)), (1, 'status', 'text', False, (100, 300, 200, 30)),
            (1, 'list_box_option', 'first', True, (105, 140, 190, 22)), (1, 'list_box_option', 'second', True, (105, 170, 190, 22)))
        covers = {control.name: live_tree.over(controls, control) for control in controls[1:]}
        self.assertEqual(covers, {'before': None, 'harness': None, 'model': 'first', 'mode': None, 'row': None,
                                  'in the row': None, 'text': None, 'first': None, 'second': None})

    def test_a_point_between_two_entries_of_a_menu_is_the_menus(self):
        controls = self.tree((0, 'window', 'root', False, (0, 0, 400, 400)), (1, 'button', 'under', True, (100, 158, 200, 6)),
                             (1, 'menu_item', 'first', True, (100, 130, 200, 28)), (1, 'menu_item', 'second', True, (100, 164, 200, 28)))
        self.assertEqual(live_tree.over(controls, controls[1]), 'first')


class Placing(unittest.TestCase):
    def test_a_windows_place_is_read_from_fulcrums_list(self):
        events = [(5, 3, text('w1') + number(0)), (5, 0, text('w1') + text('a') + text('Other') + number(1) + text('D') + number(0)),
                  (5, 5, text('w1') + b''.join(map(number, (0, 9, 9, 9, 9, 1280, 728, 0, 0, 0, 0)))),
                  (7, 0, b''), (5, 0, text('w2') + text('b') + text('Mine') + number(1) + text('D') + number(1)),
                  (5, 5, text('w2') + b''.join(map(number, (0, 148, -4, 984, 726, 1280, 728, 0, 0, 0, 0)))), (5, 4, text('w2')),
                  (5, 1, number(1))]

        class Fake:
            sock = socket.socket()

            def __init__(self, _):
                self.bind = self.send = lambda *_, **__: None
                self.read = iter(events).__next__

        with patch.object(live_tree, 'Connection', Fake):
            place, usable = live_tree.focused_window('path')
        self.assertEqual((place, usable), (live_tree.Place(148, -4, 984, 726, 'Mine'), 728))
        root = live_tree.Control(1, 0, 0, 'window', '', '', frozenset(), False, 0, 0, 980, 694)
        self.assertEqual(place.inside(root), (150, -4 + 726 - 2 - 694))

    def test_how_far_the_bar_pushed_a_window_down_is_seen_in_the_picture(self):
        for seed in range(30):
            source = random.Random(seed)
            down, thick, corner = source.randint(0, 60), source.choice((1, 2)), source.choice((0, 9))
            left, top, width, height = source.randint(0, 40), source.randint(0, 20), 300, 200
            rows = [[source.randbytes(3) for _ in range(400)] for _ in range(400)]
            frame, inside = b'\x49\xd7\xe8', b'\x01\x02\x03'
            covered = source.choice((None, 'top', 'bottom', 'right'))
            for y in range(height):
                for x in range(width):
                    edge = min(x, y, width - 1 - x, height - 1 - y)
                    if min(x, width - 1 - x) + min(y, height - 1 - y) >= corner:
                        rows[top + down + y][left + x] = frame if edge < thick else inside
            if covered == 'right':
                for row in rows:
                    row[left + 180:] = [source.randbytes(3)] * (220 - left)
            elif covered:
                over = top + down if covered == 'top' else top + down + height - 1
                for y in range(max(0, over - 4), over + 5):
                    rows[y] = [source.randbytes(3) for _ in range(400)]
            with self.subTest(seed=seed, covered=covered):
                self.assertEqual(live_picture.lowered([b''.join(row) for row in rows], left, top, width, height, 72,
                                                      left + 180 if covered == 'right' else None), down)
        self.assertIsNone(live_picture.lowered([bytes(1200)] * 400, 10, 10, 300, 200, 72))
        self.assertIsNone(live_picture.lowered([bytes(1200)] * 400, 10, 10, 300, 200, 72, until=60))


class Asking(unittest.TestCase):
    def test_a_client_learns_what_is_offered_and_binds_it(self):
        with tempfile.TemporaryDirectory() as folder, socket.socket(socket.AF_UNIX) as server:
            server.bind(folder + '/display')
            server.listen()

            def serve():
                link, _ = server.accept()
                with link:
                    link.recv(24, socket.MSG_WAITALL)
                    link.sendall(message(2, 0, 7, text('wl_seat'), 9) + message(2, 0, 8, text('other'), 1) + message(3, 0, 1))
                    said.append(link.recv(200))

            said = []
            thread = threading.Thread(target=serve)
            thread.start()
            connection = live_wire.Connection(folder + '/display')
            connection.bind('wl_seat', 4, version=5)
            thread.join()
            connection.sock.close()
        self.assertEqual(connection.offered, dict(wl_seat=7, other=8))
        self.assertEqual(said, [message(2, 0, 7, text('wl_seat'), 5, 4)])


if __name__ == '__main__':
    unittest.main()
