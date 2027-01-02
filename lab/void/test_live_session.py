import contextlib
from dataclasses import replace
import io
import json
import os
from pathlib import Path
import random
import shutil
import signal
import socket
import string
import struct
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
import unittest
from unittest.mock import MagicMock, Mock, patch
import zlib

import live_accounts
import live_compare
import live_input
import live_picture
import live_session
import live_tree

SECRET = 'a-secret-key'


def drawer(turns=(), controls=(), **state):
    return dict(drawer_up=True, draft='', controls=[dict(id=name, x=900, y=10 + 30 * at, w=20, h=20) for at, name in enumerate(controls)],
                state=dict(connected=True, mark='idle', turns=list(turns), **state))


def turn(kind='done', answer='', number=1, **more):
    return dict(turn=number, message='Hello', answer=answer, state=dict(kind=kind, **more), acts=[], requests=[])


class Typing(unittest.TestCase):
    def test_every_printable_character_has_its_own_keys(self):
        characters = string.ascii_letters + string.digits + string.punctuation + ' \n\t'
        codes = [tuple(live_input.character_codes(character)) for character in characters]
        self.assertEqual(len(set(codes)), len(characters))

    def test_a_chord_is_its_parts_and_an_unknown_key_is_named(self):
        self.assertEqual(live_input.chord_codes('ctrl+shift+l'), [live_input.KEYS[key] for key in ('ctrl', 'shift', 'l')])
        self.assertEqual(live_input.chord_codes('Super+L'), live_input.chord_codes('super+l'))
        self.assertEqual(live_input.chord_codes('L'), live_input.chord_codes('l'))
        with self.assertRaisesRegex(ValueError, 'hyper'):
            live_input.chord_codes('hyper+l')
        with self.assertRaisesRegex(ValueError, 'é'):
            live_input.character_codes('é')


class Pictures(unittest.TestCase):
    BLANK = b'\0' * 30

    def frame(self, content, top, height=400, fixed=()):
        rows = [self.BLANK] * height
        rows[top:top + len(content)] = content
        for y, row in fixed:
            rows[y] = row
        return rows[:height]

    def test_content_that_moves_is_measured_and_content_that_stays_is_not(self):
        for seed in range(60):
            source = random.Random(seed)
            content = [source.randbytes(30) for _ in range(source.randint(20, 80))]
            fixed = [(y, source.randbytes(30)) for y in range(370, 390)]
            top = source.randint(100, 200)
            shift = source.choice([-1, 1]) * source.randint(1, 90)
            with self.subTest(seed=seed, shift=shift):
                before = self.frame(content, top, fixed=fixed)
                self.assertEqual(live_picture.moved_strip(before, self.frame(content, top + shift, fixed=fixed)), shift)
                self.assertEqual(live_picture.moved_strip(before, before), 0)
                added = [*content, *(source.randbytes(30) for _ in range(20))]
                self.assertEqual(live_picture.moved_strip(before, self.frame(added, top, fixed=fixed)), 0)
                other = [source.randbytes(30) for _ in content]
                self.assertEqual(live_picture.moved_strip(before, self.frame(other, top, fixed=fixed)), 0)

    def test_a_long_scroll_counts_though_most_of_the_content_left_the_view(self):
        for seed in range(20):
            source = random.Random(seed)
            text = [source.randbytes(30) for _ in range(1000)]
            for shift in (300, -300):
                before, after = text[300:700], text[300 - shift:700 - shift]
                with self.subTest(seed=seed, shift=shift):
                    self.assertEqual(live_picture.moved_strip(before, after), shift)

    def test_a_few_rows_that_turn_up_elsewhere_are_not_a_move(self):
        source = random.Random(4)
        content = [source.randbytes(30) for _ in range(60)]
        new = [source.randbytes(30) for _ in range(48)]
        after = [*new[:10], *content[30:42], *new[10:]]
        self.assertEqual(live_picture.moved_strip(self.frame(content, 100), self.frame(after, 100)), 0)
        few = content[:live_picture.FEWEST_ROWS - 1]
        self.assertEqual(live_picture.moved_strip(self.frame(few, 100), self.frame(few, 130)), 0)

    def test_lines_that_fit_two_distances_are_not_a_move(self):
        source = random.Random(5)
        line = [source.randbytes(30) for _ in range(20)]
        before = self.frame([*line, *line], 100)
        self.assertEqual(live_picture.moved_strip(before, self.frame(line, 200)), 0)

    def test_areas_that_move_apart_are_each_reported_and_a_still_one_is_not(self):
        for seed in range(20):
            source = random.Random(seed)
            *thread, sidebar, still = ([source.randbytes(300) for _ in range(60)] for _ in range(5))
            tops = source.randint(100, 150), source.randint(100, 150)
            shifts = source.randint(20, 90), -source.randint(20, 90)

            def frame(thread_top, sidebar_top):
                blank = [bytes(300)] * 400
                areas = [(sidebar, sidebar_top), (still, 120), *((column, thread_top) for column in thread)]
                return [b''.join(row) for row in zip(*(
                    [*blank[:top], *area, *blank[top + len(area):]] for area, top in areas))]

            with self.subTest(seed=seed):
                self.assertEqual(live_picture.moves(frame(*tops), frame(tops[0] + shifts[0], tops[1] + shifts[1])),
                                 [(shifts[0], 200, 500), (shifts[1], 0, 100)])
                self.assertEqual(live_picture.moves(frame(*tops), frame(*tops)), [])

    def test_areas_apart_that_move_equally_far_are_two_and_an_empty_gap_does_not_part_one(self):
        source = random.Random(3)
        blank = [bytes(300)] * 400

        def column(top):
            area = random.Random(source.random())
            rows = [area.randbytes(300) for _ in range(60)]
            return lambda shift: [*blank[:top + shift], *rows, *blank[top + shift + 60:]]

        first, last, still = column(100), column(140), column(120)

        def frame(between, shift):
            return [b''.join(row) for row in zip(first(shift), between, last(shift))]

        for between, expected in ((still(0), [(45, 0, 100), (45, 200, 300)]), (blank, [(45, 0, 300)])):
            found = live_picture.moves(frame(between, 0), frame(between, 45))
            self.assertEqual(found, expected)
            said = live_picture.report([(0, frame(between, 0)), (9, frame(between, 45))])[1]
            for _, left, right in expected:
                self.assertIn(f'down 45 px between x {left} and {right}', said)

    def test_the_report_counts_content_that_comes_straight_back(self):
        content = [random.Random(seed).randbytes(30) for seed in range(40)]
        for tops, back in (((150, 113, 150, 113, 150), 3), ((150, 113, 76, 39), 0), ((150, 113, 130), 0)):
            with self.subTest(tops=tops):
                lines = live_picture.report([(at * 100, self.frame(content, top)) for at, top in enumerate(tops)])
                moves = len(tops) - 1
                self.assertEqual(lines[0], f'{moves} changes, {moves} of them moved content')
                self.assertIn('up 37 px', lines[1])
                self.assertEqual([line for line in lines if 'straight back' in line],
                                 [f'  Content moved and came straight back {back} times'] if back else [])

    def test_an_image_is_read_whole_or_refused(self):
        self.assertEqual(live_picture.ppm_rows(b'P6\n2 2\n255\n' + bytes(range(12))),
                         [bytes(range(6)), bytes(range(6, 12))])
        for data in (b'P6\n2 2\n255\n' + bytes(11), b'P5\n2 2\n255\n' + bytes(12)):
            with self.assertRaises(ValueError):
                live_picture.ppm_rows(data)

    def test_a_png_holds_the_same_pixels(self):
        rows = [random.Random(seed).randbytes(21) for seed in range(5)]
        data = live_picture.png(rows)
        self.assertEqual(struct.unpack('>II', data[16:24]), (7, 5))
        start = data.index(b'IDAT') + 4
        length, = struct.unpack('>I', data[start - 8:start - 4])
        self.assertEqual(zlib.decompress(data[start:start + length]), b''.join(b'\0' + row for row in rows))

    def test_a_sheet_shows_the_first_and_last_of_many_frames(self):
        for count in (1, 3, 4, 8, 30):
            frames = [(at, [bytes([at]) * 6] * 5) for at in range(count)]
            with self.subTest(count=count):
                rows, shown = live_picture.sheet(frames)
                self.assertEqual((shown[0], shown[-1], len(shown)), (0, count - 1, min(count, 8)))
                self.assertEqual({len(row) for row in rows}, {len(rows[0])})
                wide, _ = live_picture.sheet([(at, [bytes(3000)] * 5) for at in range(count)])
                self.assertLessEqual(len(wide[0]) // 3, live_picture.SHEET_WIDTH)
                self.assertTrue(rows[0].startswith(bytes(6)))

    def test_what_a_framed_window_holds_is_found_and_a_filled_area_is_not_a_window(self):
        for seed in range(24):
            source = random.Random(seed)
            left, top, thick, corner = source.randint(0, 80), source.randint(1, 80), seed % 2 + 1, source.choice((0, 9, 14))
            width, height = source.randint(250, 310), source.randint(250, 310)
            pixels = [[source.randbytes(3) for _ in range(400)] for _ in range(400)]
            frame, bar, inside = b'\x49\xd7\xe8', b'\x22\x22\x22', b'\x01\x02\x03'
            for y in range(top, top + height):
                for x in range(left, left + width):
                    across, down = min(x - left, left + width - 1 - x), min(y - top, top + height - 1 - y)
                    if across + down >= corner:
                        pixels[y][x] = frame if min(across, down) < thick else bar if y < top + 30 else inside
            with self.subTest(seed=seed):
                self.assertEqual(live_picture.window_place([b''.join(row) for row in pixels]),
                                 (left + thick, top + thick + 30, width - 2 * thick, height - 2 * thick - 30))
                for y in range(top, top + height):
                    pixels[y][left:left + width] = [inside] * width
                self.assertIsNone(live_picture.window_place([b''.join(row) for row in pixels]))

    def test_a_desktop_of_one_color_around_a_window_is_not_its_frame(self):
        for thick in (1, 2):
            black, line, frame, inside = b'\0\0\0', b'\x25\x27\x28', b'\x78\xe7\xf2', b'\x11\x11\x11'
            pixels = [[line if y == 23 else black for _ in range(400)] for y in range(400)]
            for y in range(25, 325):
                for x in range(40, 340):
                    pixels[y][x] = frame if min(x - 40, 339 - x, y - 25, 324 - y) < thick else inside
            with self.subTest(thick=thick):
                self.assertEqual(live_picture.window_place([b''.join(row) for row in pixels]),
                                 (40 + thick, 55 + thick, 300 - 2 * thick, 270 - 2 * thick))


class Accounts(unittest.TestCase):
    def setUp(self):
        self.home = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.environ = dict(HOME=str(self.home), PATH='/usr/bin')

    def write(self, path, text):
        target = self.home / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text)

    def test_only_the_connection_leaves_claude_settings(self):
        self.write('.claude/settings.json', json.dumps(dict(hooks={'Stop': []}, env=dict(
            ANTHROPIC_BASE_URL='https://gateway.example.org', ANTHROPIC_AUTH_TOKEN=SECRET, OTHER='private'))))
        found = live_accounts.sign_in('claude', self.environ)
        self.assertEqual(json.loads(found.files['.claude/settings.json']), dict(env=dict(
            ANTHROPIC_BASE_URL='https://gateway.example.org', ANTHROPIC_AUTH_TOKEN=SECRET)))
        self.assertNotIn(SECRET, repr(found))

    def test_only_the_provider_leaves_codex_settings(self):
        provider = dict(name='A "quoted" name', base_url='https://gateway.example.org/v1', supports_websockets=True,
                        retries=3, headers={'x-é': 'a\\b\n'}, experimental_bearer_token=SECRET)
        text = f'model = "other"\nmodel_provider = "own"\n[model_providers]\nown = {live_accounts.toml_value(provider)}\n'
        self.write('.codex/config.toml', text)
        found = live_accounts.sign_in('codex', self.environ)
        self.assertEqual(tomllib.loads(found.files['.codex/config.toml'].decode()),
                         dict(model_provider='own', model_providers=dict(own=provider)))
        self.assertNotIn(SECRET, repr(found))

    def test_settings_that_cannot_be_read_are_said_without_what_they_hold(self):
        for name, path, texts in (('claude', '.claude/settings.json', (f'{{"env": {SECRET}', f'["{SECRET}"]')),
                                  ('codex', '.codex/config.toml', (f'key = {SECRET}', 'model_providers = "text"\nmodel_provider = "a"',
                                                                   'model_provider = ["a"]', '[model_provider]\na = 1'))):
            for text in texts:
                self.write(path, text)
                with self.subTest(text=text), self.assertRaisesRegex(live_accounts.NotSignedIn, 'cannot be read') as said:
                    live_accounts.sign_in(name, self.environ)
                self.assertNotIn(SECRET, str(said.exception))

    def test_settings_that_may_not_be_opened_are_a_refusal(self):
        self.write('.codex/config.toml', '')
        with patch.object(Path, 'read_text', side_effect=PermissionError), \
                self.assertRaisesRegex(live_accounts.NotSignedIn, 'cannot be read'):
            live_accounts.sign_in('codex', self.environ)

    def test_a_login_that_refreshes_is_never_borrowed(self):
        self.write('.claude/.credentials.json', json.dumps(dict(claudeAiOauth=dict(refreshToken=SECRET))))
        self.write('.claude/settings.json', json.dumps(dict(env=dict(ANTHROPIC_BASE_URL='https://example.org'))))
        self.write('.codex/auth.json', json.dumps(dict(tokens=dict(refresh_token=SECRET))))
        self.write('.codex/config.toml', 'model = "other"\n')
        for name in ('claude', 'codex', 'antigravity'):
            with self.subTest(name), self.assertRaisesRegex(live_accounts.NotSignedIn, f'sign-in {name}'):
                live_accounts.sign_in(name, self.environ)

    def test_a_codex_provider_without_a_key_is_no_sign_in(self):
        self.write('.codex/config.toml', 'model_provider = "own"\n[model_providers.own]\nbase_url = "https://example.org"\n')
        with self.assertRaises(live_accounts.NotSignedIn):
            live_accounts.sign_in('codex', self.environ)

    def test_one_session_at_a_time_has_a_login(self):
        held = live_accounts.lock_login('codex', self.environ)
        with self.assertRaisesRegex(live_accounts.NotSignedIn, 'Codex'):
            live_accounts.lock_login('codex', self.environ)
        os.close(live_accounts.lock_login('claude', self.environ))
        os.close(held)
        os.close(live_accounts.lock_login('codex', self.environ))

    def test_nothing_but_the_login_stays_for_the_next_session(self):
        for name in ('claude', 'codex', 'antigravity'):
            saved = Path(live_accounts.HARNESSES[name].saved)
            folder, into = self.home / name, self.home / f'{name}-moved'
            for path in (saved, saved.with_name('settings.json'), Path('hooks/run.sh'), Path('CLAUDE.md')):
                (folder / path).parent.mkdir(parents=True, exist_ok=True)
                (folder / path).write_text(str(path))
            (folder / 'link').symlink_to(self.home)
            with self.subTest(name):
                live_accounts.keep_only_login(name, folder, into)
                self.assertEqual([path.relative_to(folder) for path in folder.rglob('*') if not path.is_dir()], [saved])
                self.assertEqual((into / 'hooks/run.sh').read_text(), 'hooks/run.sh')
                self.assertTrue((into / 'link').is_symlink())

    def test_folders_a_session_locked_are_cleared_all_the_same(self):
        for name in ('claude', 'antigravity'):
            saved = Path(live_accounts.HARNESSES[name].saved)
            folder, into = self.home / name, self.home / f'{name}-moved'
            for path in (saved, saved.with_name('settings.json'), Path('hooks/run.sh'), Path('hooks/deep/er/run.sh')):
                (folder / path).parent.mkdir(parents=True, exist_ok=True)
                (folder / path).touch()
            for path in sorted({folder, (folder / saved).parent, *(path.parent for path in folder.rglob('run.sh'))}, reverse=True):
                path.chmod(0o500)
            with self.subTest(name):
                live_accounts.keep_only_login(name, folder, into)
                self.assertEqual([path.relative_to(folder) for path in folder.rglob('*') if not path.is_dir()], [saved])
                self.assertTrue((into / 'hooks/deep/er/run.sh').exists())
                self.assertEqual({path.stat().st_mode & 0o777 for path in into.rglob('*') if path.is_dir()}, {0o700})

    def test_a_folder_swapped_for_a_link_is_left_alone(self):
        folder, outside = self.home / 'lab', self.home / 'outside'
        folder.mkdir()
        outside.mkdir()
        (outside / 'mine').touch()
        (folder / 'antigravity-cli').symlink_to(outside)
        live_accounts.keep_only_login('antigravity', folder, self.home / 'moved')
        self.assertTrue((outside / 'mine').exists())

    def test_the_labs_own_login_comes_first(self):
        self.write('.claude/settings.json', json.dumps(dict(env=dict(ANTHROPIC_API_KEY=SECRET))))
        for name in ('claude', 'codex', 'antigravity'):
            folder = live_accounts.lab_folder(name, self.environ)
            saved = folder / live_accounts.HARNESSES[name].saved
            saved.parent.mkdir(parents=True)
            saved.touch()
            self.assertEqual(live_accounts.sign_in(name, self.environ),
                             live_accounts.SignIn("the lab's own login", folder=folder))

    def test_a_program_in_the_home_folder_is_passed_over(self):
        inside, outside = self.home / 'bin', Path(self.enterContext(tempfile.TemporaryDirectory()))
        for folder in (inside, outside):
            folder.mkdir(exist_ok=True)
            (folder / 'claude').symlink_to('/bin/sh' if folder == outside else inside / 'real')
        (inside / 'real').touch(mode=0o755)
        environ = dict(self.environ, PATH=f'{inside}:{outside}')
        self.assertEqual(live_accounts.find_program('claude', environ), str(outside / 'claude'))
        with self.assertRaises(live_accounts.NotSignedIn):
            live_accounts.find_program('claude', dict(environ, PATH=str(inside)))


class Sandbox(unittest.TestCase):
    def test_a_key_is_neither_an_argument_nor_a_file_on_disk(self):
        with tempfile.TemporaryDirectory() as home:
            target = live_session.HOME / '.claude/settings.json'
            command, descriptors = live_session.sandbox(home, files=[(target, SECRET.encode())])
            contents = []
            for descriptor in descriptors:
                with os.fdopen(descriptor, 'rb') as file:
                    contents.append(file.read())
            self.assertNotIn(SECRET, ' '.join(command))
            self.assertIn(SECRET.encode(), contents)
            self.assertEqual(os.listdir(home), [])

    def test_only_the_sessions_folder_is_bound_from_a_home(self):
        with tempfile.TemporaryDirectory() as home:
            command, descriptors = live_session.sandbox(home)
            for descriptor in descriptors:
                os.close(descriptor)
        sources = {command[at + 1] for at, word in enumerate(command) if word in ('--bind', '--ro-bind', '--ro-bind-try')}
        self.assertEqual({source for source in sources if source.startswith(('/home', '/root', '/tmp', '/var/tmp'))}
                         - {home}, set())
        self.assertIn('--clearenv', command)

    @unittest.skipUnless(shutil.which('bwrap') and not subprocess.run(
        ['bwrap', '--unshare-user', '--ro-bind', '/', '/', 'true'], stderr=subprocess.DEVNULL).returncode,
        'needs bubblewrap and user namespaces')
    def test_a_program_inside_sees_neither_the_home_nor_the_environment_outside(self):
        script = 'ls /home; ls ~; cat ~/key; echo; stat -c %a ~/key; cat /proc/[0-9]*/environ | tr "\\0" "\\n"'
        with tempfile.TemporaryDirectory() as home, patch.dict(os.environ, CANARY=SECRET + '-outside'):
            Path(home, 'mine').touch()
            command, descriptors = live_session.sandbox(home, files=[(live_session.HOME / 'key', SECRET.encode())])
            inside = live_session.start([*command, 'sh', '-c', script], descriptors, stdout=subprocess.PIPE, text=True)
            said = inside.communicate(timeout=20)[0]
            self.assertEqual(said.split()[:5], ['person', 'key', 'mine', SECRET, '600'])
            self.assertIn('HOME=/home/person', said)
            self.assertNotIn('CANARY', said)
            self.assertEqual(Path(home, 'key').read_bytes(), b'')

    def kept(self, **request):
        """What `keep` would run, in place of running it."""
        with tempfile.TemporaryDirectory() as root:
            folder = Path(root) / 'session'
            (folder / 'display').mkdir(parents=True)
            commands = []

            def start(command, descriptors, **_):
                commands.append(command)
                for descriptor in descriptors:
                    os.close(descriptor)
                return Mock(**{'poll.return_value': None})

            with patch.object(live_session, 'start', start), patch.object(live_session, 'display_socket'), \
                    patch.object(live_session, 'leave_keyring'), patch.object(live_session.signal, 'signal'), \
                    patch.object(live_session.os, 'read'):
                live_session.keep(dict(folder=str(folder), window=None, size='640x480', logins={}, files={},
                                       network=False, session={}) | request)
            return str(folder), commands

    def test_a_session_that_ends_is_stopped_and_only_its_login_stays(self):
        with tempfile.TemporaryDirectory() as root:
            login = Path(root) / 'codex'
            login.mkdir()
            (login / 'auth.json').touch()
            (login / 'hooks.json').touch()
            children = []

            def start(command, descriptors, **_):
                for descriptor in descriptors:
                    os.close(descriptor)
                (login / 'config.toml').touch()
                children.append(Mock(**{'poll.return_value': None}))
                return children[-1]

            folder = Path(root) / 'live/session'
            (folder / 'display').mkdir(parents=True)
            with patch.object(live_session, 'start', start), patch.object(live_session, 'display_socket'), \
                    patch.object(live_session, 'leave_keyring'), patch.object(live_session.signal, 'signal'), \
                    patch.object(live_session.os, 'read', side_effect=OSError), self.assertRaises(OSError):
                live_session.keep(dict(folder=str(folder), window=None, size='640x480', logins=dict(codex=str(login)),
                                       files={}, network=True, session={}))
            self.assertEqual(os.listdir(login), ['auth.json'])
            self.assertEqual(len(children), 2)
            for child in children:
                child.kill.assert_called_once()
                child.wait.assert_called()

    def test_a_login_is_locked_before_the_build_and_the_lock_goes_to_the_keeper(self):
        with tempfile.TemporaryDirectory() as root:
            signed = live_accounts.SignIn('a login', folder=Path(root))
            passed = {}

            def popen(command, **options):
                passed.update(options)
                raise KeyboardInterrupt

            with patch.object(live_session, 'SESSIONS', Path(root) / 'live'), \
                    patch.object(live_accounts, 'find_program', return_value='/usr/bin/codex'), \
                    patch.object(live_accounts, 'sign_in', return_value=signed), \
                    patch.object(live_accounts, 'lab_folder', return_value=Path(root) / 'accounts/codex'), \
                    patch.object(live_session.shutil, 'which', return_value='tool'), \
                    patch.object(live_session, 'seed_home'), patch.object(live_session, 'build_library'), \
                    patch.object(live_session.subprocess, 'Popen', popen), \
                    contextlib.redirect_stdout(io.StringIO()), self.assertRaises(KeyboardInterrupt):
                live_session.main(['up', '--harness', 'codex', '--no-build'])
            with patch.object(live_accounts, 'lab_folder', return_value=Path(root) / 'accounts/codex'), \
                    self.assertRaises(live_accounts.NotSignedIn):
                live_accounts.lock_login('codex')
            self.assertEqual(len(passed['pass_fds']), 2)
            for descriptor in passed['pass_fds']:
                os.close(descriptor)

    def test_a_keyring_that_cannot_be_left_stops_the_session(self):
        libc = Mock(**{'syscall.return_value': -1})
        with patch.object(live_session.ctypes, 'CDLL', return_value=libc), self.assertRaisesRegex(OSError, 'keyring'):
            live_session.leave_keyring()

    def test_a_watching_display_reaches_only_the_sandbox_that_draws(self):
        _, (display, session) = self.kept(window='/run/user/1/wayland-0')
        self.assertIn('/run/user/1/wayland-0', display)
        self.assertNotIn('/run/user/1/wayland-0', session)
        self.assertNotIn(str(live_session.WATCHER), session)

    def test_a_session_binds_its_own_folder_and_the_programs_alone(self):
        folder, (_, session) = self.kept()
        bound = {session[at + 1] for at, word in enumerate(session) if word in ('--bind', '--ro-bind', '--ro-bind-try')}
        ours = ('/dev/null', folder, str(live_session.PROGRAMS), str(live_session.FULCRUM), str(live_session.SCRIPT.parent),
                *map(str, live_session.ASSETS), '/usr', '/etc', '/opt', '/var/cache/fontconfig', '/run/systemd/resolve',
                '/bin', '/sbin', '/lib', str(live_session.LOCAL_PROGRAMS))
        self.assertEqual([source for source in bound if not source.startswith(ours)], [])

    def test_the_time_zone_is_the_only_part_of_etc_that_changes(self):
        with tempfile.TemporaryDirectory() as home:
            said = []
            for zone in (None, 'UTC'):
                command, descriptors = live_session.sandbox(home, zone=zone)
                for descriptor in descriptors:
                    os.close(descriptor)
                said.append(command)
        self.assertNotIn('/etc/localtime', said[0])
        at = said[1].index('/etc/localtime')
        self.assertEqual(said[1][at - 2:at], ['--symlink', '/usr/share/zoneinfo/UTC'])
        here = {str(entry) for entry in Path('/etc').iterdir()} - {'/etc/localtime', '/etc/passwd'}
        self.assertEqual(here - set(said[1]), set())

    def test_no_bus_or_keyring_program_can_run_and_no_app_of_the_host_is_listed(self):
        _, (_, session) = self.kept()
        for program in map(Path, live_session.UNUSED):
            if program.exists():
                at = session.index(str(program.resolve()))
                self.assertEqual(session[at - 2:at], ['--ro-bind', '/dev/null'])
        at = session.index(str(live_session.APPS))
        self.assertEqual(session[at - 1], '--tmpfs')
        self.assertGreater(session.index(str(live_session.APPS / live_session.LEVER_SETTINGS.name)), at)

    def test_programs_the_host_installed_for_itself_stay_beside_ours(self):
        with tempfile.TemporaryDirectory() as root, patch.object(live_session, 'LOCAL_PROGRAMS', Path(root)):
            (Path(root) / 'claude').symlink_to('/opt/claude/bin/claude')
            for name in ('codex', 'crowbar-launcher'):
                (Path(root) / name).touch()
            said = live_session.local_programs()
        self.assertEqual(said[0], ('tmpfs', Path(root)))
        self.assertIn(('symlink', '/opt/claude/bin/claude', Path(root) / 'claude'), said)
        self.assertIn(('ro-bind', Path(root) / 'codex', Path(root) / 'codex'), said)
        self.assertEqual([row[1] for row in said if row[-1].name == 'crowbar-launcher'],
                         [live_session.PROGRAMS / 'crowbar-launcher'])
        with patch.object(live_session, 'LOCAL_PROGRAMS', Path('/usr/local/none')):
            self.assertEqual(live_session.local_programs()[0], ('tmpfs', Path('/usr/local')))

    def test_only_a_real_harness_has_the_network(self):
        self.assertIn('--unshare-net', self.kept()[1][1])
        self.assertNotIn('--unshare-net', self.kept(network=True)[1][1])

    def test_a_harness_cannot_choose_where_its_files_go_afterwards(self):
        folder = live_session.SESSIONS / 'main'
        self.assertFalse(live_session.out_of_reach(folder).is_relative_to(folder))


class Steps(unittest.TestCase):
    def parse(self, *words):
        return live_session.command_line().parse_args(words, live_session.argparse.Namespace(session='main', limit=20))

    def test_every_step_reaches_its_handler_with_its_words(self):
        for name, words, _ in live_session.STEPS:
            with self.subTest(name):
                self.assertTrue(callable(getattr(live_session.Session, f"do_{name.replace('-', '_')}")))
                given = [str(at + 1) for at, _ in enumerate(words.split())]
                self.assertEqual(live_session.step_words(self.parse(name, *given)), [name, *given])

    def test_the_session_can_be_named_before_or_after_the_step(self):
        self.assertEqual(self.parse('--session', 'one', 'look').session, 'one')
        self.assertEqual(self.parse('look', '--session', 'one').session, 'one')
        self.assertEqual(self.parse('look').session, 'main')
        self.assertEqual(self.parse('motion', '1', 'scroll', '9', '9', '-3', '--session', 'one').session, 'one')

    def test_a_session_name_stays_in_the_sessions_folder(self):
        for name in ('../other', '.hidden', 'a/b', '', '..'):
            with self.subTest(name), self.assertRaisesRegex(SystemExit, 'A session name is'):
                live_session.main(['look', '--session', name])

    def test_a_step_that_hangs_ends_at_its_limit(self):
        began = time.monotonic()
        with self.assertRaisesRegex(TimeoutError, 'wait idle'), live_session.time_limit(0.05, 'wait idle'):
            time.sleep(5)
        self.assertLess(time.monotonic() - began, 2)

    def test_a_limit_inside_another_leaves_the_nearer_one_and_none_afterwards(self):
        with self.assertRaisesRegex(TimeoutError, 'outer'), live_session.time_limit(0.1, 'outer'):
            with live_session.time_limit(5, 'inner'):
                pass
            time.sleep(5)
        with self.assertRaisesRegex(TimeoutError, 'inner'), live_session.time_limit(5, 'outer'):
            with live_session.time_limit(0.05, 'inner'):
                time.sleep(5)
        with live_session.time_limit(5, 'done'):
            pass
        self.assertEqual(signal.getitimer(signal.ITIMER_REAL)[0], 0)

    def test_a_display_has_a_size_that_can_be(self):
        self.assertEqual(self.parse('up', '--size', '900x700').size, '900x700')
        for wrong in ('900', '900x', '90x700', '0900x700', '900x700; exec sh', '99999x700'):
            with self.subTest(wrong), contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                self.parse('up', '--size', wrong)

    def test_a_limit_is_above_zero(self):
        with self.assertRaisesRegex(SystemExit, 'above 0'):
            live_session.main(['look', '--limit', '0'])

    def test_a_session_that_ends_during_a_step_is_not_a_success(self):
        ours, theirs = socket.socketpair()
        theirs.shutdown(socket.SHUT_WR)
        with theirs, patch.object(live_session, 'connect', return_value=ours), \
                self.assertRaisesRegex(SystemExit, 'ended during this step'):
            live_session.drive(Path('folder'), ['look'], 5)

    def test_a_session_that_has_gone_is_said_though_a_pipe_ends_the_program(self):
        script = ('import signal, socket, sys; sys.path.insert(0, sys.argv[1]); import live_session as s\n'
                  'signal.signal(signal.SIGPIPE, signal.SIG_DFL); a, b = socket.socketpair(); b.close()\n'
                  's.connect = lambda _: a; s.drive("folder", ["look"], 5)')
        ended = subprocess.run([sys.executable, '-c', script, str(live_session.SCRIPT.parent)], capture_output=True, text=True)
        self.assertEqual((ended.returncode, 'ended during this step' in ended.stderr), (1, True))

    def test_the_clock_has_moved_though_the_drawers_place_cannot_be_told(self):
        session = live_session.Session.__new__(live_session.Session)
        session.input, session.settled = Mock(at=(1, 2), size=(1280, 800)), Mock()
        session.view = lambda: drawer(controls=['close'])
        session.do_hover = Mock(side_effect=LookupError)
        session.redraw()
        session.input.move.assert_called_with(1, 2)

    def test_a_session_is_reached_through_a_path_longer_than_a_socket_allows(self):
        with tempfile.TemporaryDirectory() as root, socket.socket(socket.AF_UNIX) as server:
            folder = Path(root) / ('long' * 40)
            folder.mkdir()
            self.assertFalse(live_session.alive(folder))
            descriptor = os.open(folder, os.O_PATH)
            server.bind(f'/proc/self/fd/{descriptor}/drive')
            os.close(descriptor)
            server.listen()
            self.assertTrue(live_session.alive(folder))

    def test_down_returns_once_the_session_has_ended(self):
        with tempfile.TemporaryDirectory() as root, patch.object(live_session, 'connect'), \
                contextlib.redirect_stdout(io.StringIO()):
            folder = Path(root) / 'one'
            held = live_session.lock_session(folder)
            ended = []

            def end():
                ended.append(True)
                os.close(held)

            timer = threading.Timer(0.2, end)
            timer.start()
            live_session.down(folder)
            self.assertTrue(ended)
            timer.join()

    def test_a_start_that_is_interrupted_or_fails_leaves_nothing_running(self):
        for alive, error in ((KeyboardInterrupt, KeyboardInterrupt), ([False] * 9, SystemExit)):
            keeper = MagicMock(**{'poll.return_value': None if error is KeyboardInterrupt else 1})
            with self.subTest(error=error), tempfile.TemporaryDirectory() as root, \
                    patch.object(live_session, 'SESSIONS', Path(root)), patch.object(live_session, 'seed_home'), \
                    patch.object(live_session, 'build_library'), patch.object(live_session.shutil, 'which', return_value='tool'), \
                    patch.object(live_session.subprocess, 'Popen', return_value=keeper), \
                    patch.object(live_session, 'alive', side_effect=alive), self.assertRaises(error):
                live_session.main(['up', '--no-build'])
            keeper.terminate.assert_called_once()
            keeper.wait.assert_called_once()

    def test_sessions_kept_in_the_same_second_stay_apart(self):
        with tempfile.TemporaryDirectory() as root, patch.object(live_session, 'seed_home'), \
                patch.object(live_session.time, 'strftime', return_value='now'), contextlib.redirect_stdout(io.StringIO()):
            folder = Path(root) / 'main'
            for number in range(4):
                live_session.fresh(folder)
                (folder / 'number').write_text(str(number))
            self.assertEqual({path.name: (path / 'number').read_text() for path in Path(root).iterdir()},
                             {'main-now': '0', 'main-now-2': '1', 'main-now-3': '2', 'main': '3'})

    def test_a_missing_tool_stops_before_the_build(self):
        with patch.object(live_session.shutil, 'which', return_value=None), \
                patch.object(live_session, 'build') as build, self.assertRaisesRegex(SystemExit, 'bwrap, sway'):
            live_session.main(['up'])
        build.assert_not_called()

    def test_a_reload_restarts_what_differs_from_the_running_programs(self):
        for changed, expected in ((['shell'], ['shell']), (['lever', 'shell'], ['lever', 'shell']), ([], []),
                                  (['fulcrum'], SystemExit)):
            with self.subTest(changed=changed), self.reloading(changed) as (folder, drive):
                if expected is SystemExit:
                    with self.assertRaisesRegex(SystemExit, 'Fulcrum'):
                        live_session.reload(folder, 20)
                    drive.assert_not_called()
                else:
                    live_session.reload(folder, 20)
                    self.assertEqual([call.args[1] for call in drive.call_args_list],
                                     [*([['restart', *expected]] if expected else []), ['look']])

    def test_a_change_to_lever_settings_is_said_once(self):
        with self.reloading([]) as (folder, _):
            for text, said in (('new', False), ('newer', True), ('newer', False), ('newest', True)):
                live_session.SETTINGS.write_text(text)
                with contextlib.redirect_stdout(io.StringIO()) as out:
                    live_session.reload(folder, 20)
                self.assertEqual('Lever Settings changed' in out.getvalue(), said)

    @contextlib.contextmanager
    def reloading(self, changed):
        with tempfile.TemporaryDirectory() as root:
            folder = Path(root) / 'one'
            folder.mkdir()
            paths = {name: Path(root) / name for name in (*live_session.WATCHED, 'settings')}
            for path in paths.values():
                path.write_text('new')
            (folder / 'programs.json').write_text(json.dumps(
                {name: 'old' if name in changed else live_session.digest(path) for name, path in paths.items()}))
            settings = paths.pop('settings')
            with patch.object(live_session, 'WATCHED', paths), patch.object(live_session, 'SETTINGS', settings), \
                    patch.object(live_session, 'build'), patch.object(live_session, 'drive', return_value=[]) as drive, \
                    contextlib.redirect_stdout(io.StringIO()):
                yield folder, drive


class Requests(unittest.TestCase):
    def setUp(self):
        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.path = str(folder / 'drive')
        self.server = self.enterContext(socket.socket(socket.AF_UNIX))
        self.server.bind(self.path)
        self.server.listen()
        self.addCleanup(signal.signal, signal.SIGUSR1, signal.getsignal(signal.SIGUSR1))
        self.requests = live_session.Requests(self.server)

    def ask(self, *step):
        link = socket.socket(socket.AF_UNIX)
        link.connect(self.path)
        link.sendall(json.dumps([5, step]).encode() + b'\n')
        return link

    def test_many_steps_leave_no_descriptor_open(self):
        session = Mock(**{'run.side_effect': lambda step, limit: step})
        before = len(os.listdir('/proc/self/fd'))
        for number in range(50):
            with self.ask('look', str(number)) as link:
                self.requests.answer(session)
                self.assertEqual(json.loads(link.makefile().readline()), dict(ok=['look', str(number)]))
        until = time.monotonic() + 5
        while len(os.listdir('/proc/self/fd')) > before and time.monotonic() < until:
            time.sleep(0.01)
        self.assertEqual(len(os.listdir('/proc/self/fd')), before)

    def test_a_client_that_leaves_cancels_its_step_and_the_next_one_runs(self):
        ended = []

        def run(step, _):
            if step == ['wait']:
                try:
                    link.close()
                    time.sleep(5)
                finally:
                    ended.append(time.monotonic() - began)
            return step

        session = Mock(**{'run.side_effect': run})
        link, began = self.ask('wait'), time.monotonic()
        self.requests.answer(session)
        self.assertLess(ended[0], 2)
        with self.ask('look') as following:
            self.requests.answer(session)
            self.assertEqual(json.loads(following.makefile().readline()), dict(ok=['look']))

    def test_a_step_whose_client_left_before_it_began_does_not_run(self):
        session = Mock(**{'run.return_value': []})
        self.ask('press', 'send').close()
        until = time.monotonic() + 5
        while not self.requests.gone and time.monotonic() < until:
            time.sleep(0.01)
        self.requests.answer(session)
        session.run.assert_not_called()


class Driving(unittest.TestCase):
    """The steps against a shell that answers from a script."""

    def session(self, *views, after_enter=()):
        session = live_session.Session.__new__(live_session.Session)
        waiting = list(views)
        session.input = Mock()
        session.read = {'app.log': 90, 'lever.log': 5}

        def chord(name):
            if name == 'enter':
                waiting[:] = after_enter

        session.input.chord.side_effect = chord
        session.view = lambda: waiting.pop(0) if len(waiting) > 1 else waiting[0]
        session.windows = lambda: ('', [])
        session.apps = Mock(**{'open_windows.return_value': []})
        session.input.size, session.input.used, session.unread, session.pressed = (1280, 800), 0, '', (None, 0)
        session.focus_drawer = Mock()
        session.times_shown = lambda: 0
        return session

    def test_send_says_where_the_message_went_and_only_once_lever_has_it(self):
        typed = drawer([turn()]) | dict(draft='Hello', list=None)
        empty = drawer([turn()]) | dict(list=None)
        for landed, expected in ((drawer([turn(), turn('working', number=2)]), 'started turn 2'),
                                 (drawer([turn('working') | dict(steered=[dict(text='Hello')])]), 'joined turn 1'),
                                 (drawer([turn('working') | dict(queued=[dict(text='Hello')])]), 'waits behind turn 1')):
            with self.subTest(expected):
                session = self.session(empty, typed, typed, after_enter=(typed, empty, empty, landed))
                self.assertEqual(session.do_send('Hello'), [expected])

    def test_send_refuses_rather_than_add_to_a_draft_or_choose_from_a_list(self):
        for views, words in (((drawer() | dict(draft='left', list=None),), 'already holds'),
                             ((drawer() | dict(list=None), drawer() | dict(draft='/re', list=dict(kind='commands'))),
                              'with a list open')):
            session = self.session(*views)
            with self.subTest(words), self.assertRaisesRegex((ValueError, RuntimeError), words):
                session.do_send('/re')
            self.assertNotIn('enter', [call.args[0] for call in session.input.chord.call_args_list])

    def test_send_says_why_the_drawer_refused(self):
        typed = drawer() | dict(draft='Hello', list=None)
        refused = drawer(error='Choose access') | dict(draft='Hello', list=None)
        with self.assertRaisesRegex(RuntimeError, 'Choose access'):
            self.session(drawer() | dict(list=None), typed, after_enter=(typed, refused)).do_send('Hello')

    def test_an_error_from_before_does_not_refuse_the_next_message(self):
        def shown(view, draft=''):
            return view | dict(draft=draft, list=None)

        old = drawer(error='Choose access')
        session = self.session(shown(old), shown(old, 'Hello'), after_enter=(shown(old, 'Hello'), shown(old), shown(drawer([turn()]))))
        self.assertEqual(session.do_send('Hello'), ['started turn 1'])

    def test_a_drawer_among_other_windows_is_not_guessed_at(self):
        session = self.session(drawer(controls=['dock']) | dict(popped_out=True))
        session.input.size = 1280, 800
        session.windows = lambda: ('foot', ['foot', live_session.AGENT_WINDOW])
        session.in_front = lambda: []
        with self.assertRaisesRegex(LookupError, 'beside foot'):
            session.do_press('dock')
        session.input.click.assert_not_called()

    def test_press_waits_until_the_drawer_has_changed_places(self):
        for shown, expected in (([1, 1, 1, 2], None), ([1], RuntimeError)):
            session = self.session(drawer(controls=['dock']))
            session.times_shown = lambda shown=shown: shown.pop(0) if len(shown) > 1 else shown[0]
            with self.subTest(expected=expected), patch.object(session, 'settled') as settled, \
                    patch.object(live_session, 'APPEAR_LIMIT', 0.3):
                if expected:
                    with self.assertRaisesRegex(expected, 'restart shell'):
                        session.do_press('dock')
                else:
                    session.do_press('dock')
                self.assertEqual((settled.called, shown), (not expected, [shown[-1]]))

    def test_the_drawer_takes_the_keyboard_only_from_an_app(self):
        for popped, active, expected in ((False, '', []), (False, live_session.AGENT_WINDOW, []), (False, 'foot', ['super+l']),
                                         (True, live_session.AGENT_WINDOW, []), (True, 'foot', LookupError)):
            session = self.session(drawer() | dict(popped_out=popped))
            focus = [active, active]
            session.windows = lambda focus=focus: (focus.pop(0) if focus else '', [])
            take = live_session.Session.focus_drawer
            with self.subTest(popped=popped, active=active):
                if expected is LookupError:
                    with self.assertRaises(LookupError):
                        take(session)
                else:
                    take(session)
                    self.assertEqual([call.args[0] for call in session.input.chord.call_args_list], expected)

    def test_only_the_places_the_harness_waits_can_be_held_and_released(self):
        for step in (live_session.Session.do_hold, live_session.Session.do_release):
            for name in ('model', '../script.json', ''):
                with self.subTest(step=step.__name__, name=name), self.assertRaisesRegex(ValueError, 'models, turn'):
                    step(self.session(drawer()), name)

    def test_press_waits_for_a_control_that_is_still_moving(self):
        def at(x):
            return drawer() | dict(controls=[dict(id='send', x=x, y=10, w=20, h=20)])

        session = self.session(drawer(), at(500), at(400), at(300), at(300))
        self.assertEqual(session.do_press('send'), [])
        session.input.click.assert_called_once_with(310, 20)

    def test_waiting_for_idle_says_how_the_turn_ended(self):
        failed = turn('failed', message='The Model is overloaded')
        crashed = turn('interrupted') | dict(notes=[dict(text='The harness ended')])
        for last, words in ((failed, 'turn 1 failed: The Model is overloaded'), (turn(), 'turn 1 done, after'),
                            (crashed, 'turn 1 interrupted: The harness ended')):
            with self.subTest(words):
                self.assertIn(words, self.session(drawer([last])).do_wait('idle')[0])

    def test_closing_the_drawer_waits_until_it_is_closed(self):
        shown = drawer(controls=['close'])
        session = self.session(shown, shown, shown, shown, shown | dict(drawer_up=False))
        session.do_press('close')
        self.assertFalse(session.view()['drawer_up'])

    def test_motion_begins_from_a_still_picture_unless_a_turn_works(self):
        for mark, still in (('idle', True), ('done', True), ('working', False)):
            session = self.session(drawer() | dict(state=dict(connected=True, mark=mark)))
            with self.subTest(mark=mark), patch.object(session, 'settled') as settled, \
                    patch.object(session, 'drawer', side_effect=KeyboardInterrupt), self.assertRaises(KeyboardInterrupt):
                session.do_motion('1')
            self.assertEqual(settled.called, still)

    def test_a_command_gives_what_it_said_though_something_it_started_goes_on(self):
        session = self.session(drawer())
        session.env = dict(PATH=os.environ['PATH'])
        with patch.object(live_session, 'HOME', Path('/')):
            began = time.monotonic()
            self.assertEqual(session.do_run('sleep 30 & echo one; echo two >&2'), ['one', 'two'])
            with self.assertRaisesRegex(RuntimeError, 'exit 3\nwhy'):
                session.do_run('echo why; exit 3')
            self.assertLess(time.monotonic() - began, 5)
            with self.assertRaisesRegex(TimeoutError, 'longer than 0.3 s. It had said:\nearly'), \
                    live_session.time_limit(0.3, 'run'):
                session.do_run('echo early; sleep 30')

    def test_an_app_that_ends_as_it_starts_is_not_a_success(self):
        with tempfile.TemporaryDirectory() as folder, patch.object(live_session, 'INSIDE', Path(folder)):
            session = self.session(drawer())
            session.children, session.env, session.trusted = {}, dict(PATH=os.environ['PATH']), Path('/run')
            with self.assertRaisesRegex(RuntimeError, '(?s)ended with 4 .*no display'):
                session.do_app("sh -c 'echo no display; exit 4'")
            self.assertIn('already open', session.do_app('true')[0])
            session.do_app('sleep 30')
            self.assertEqual(session.read, {'lever.log': 5})
            session.stop('app')

    def test_a_theme_is_a_success_once_the_shell_draws_with_it_or_had_it(self):
        for revision, themed, said in ((8, [1, 1, 1, 2], 'Now light'), (7, [1], 'It was light already')):
            session = self.session(drawer())
            session.settled = Mock()
            session.times_logged = lambda *_, themed=themed: themed.pop(0) if len(themed) > 1 else themed[0]
            known = dict(ok=True, revision=7, themes=[dict(id='light')])
            answers = [known, known, dict(ok=True, revision=revision, theme_id='light')]
            with self.subTest(revision=revision), live_session.time_limit(2, 'theme'), \
                    patch.object(live_session, 'ask_launcher', side_effect=answers) as asked:
                self.assertEqual(session.do_theme('light'), [said])
                self.assertEqual(asked.call_args.args[0], dict(op='apply_theme', id='light'))
                self.assertEqual((session.settled.called, themed), (revision == 8, [themed[-1]]))

    def test_a_theme_that_does_not_exist_is_answered_with_those_that_do(self):
        known = dict(ok=True, revision=7, themes=[dict(id='light'), dict(id='dark')])
        with patch.object(live_session, 'ask_launcher', return_value=known), \
                self.assertRaisesRegex(ValueError, 'Themes: light dark'):
            self.session(drawer()).do_theme('lite')

    def test_what_the_launcher_refuses_is_an_error(self):
        link = MagicMock()
        link.__enter__.return_value = link
        link.makefile.return_value = contextlib.nullcontext(io.StringIO('{"ok": false, "error": "Theme not found."}\n'))
        with patch.object(live_session.socket, 'socket', return_value=link), \
                self.assertRaisesRegex(RuntimeError, 'Theme not found'):
            live_session.ask_launcher(dict(op='apply_theme', id='nope'))

    def test_a_pointer_over_the_frame_is_moved_away(self):
        session = self.session(drawer() | dict(popped_out=True))
        session.input.size = 900, 700
        session.window_that_holds = lambda _: (10, 56, 880, 600) if session.input.move.called else None
        with patch.object(live_session, 'APPEAR_LIMIT', 0.4):
            self.assertEqual(session.drawer(session.view()), (10, 56, 880, 600))
        session.input.move.assert_called_with(1, 699)

    def test_a_point_off_the_display_moves_nothing(self):
        session = self.session(drawer())
        session.input.size = 900, 700
        for step, given in ((session.do_drag, (500, 400, 5000, 50)), (session.do_drag, (500, 400, 50, -1)),
                            (session.do_click, (900, 10)), (session.do_move, (10, 700)), (session.do_scroll, (-1, 10, 3))):
            with self.subTest(given), self.assertRaisesRegex(ValueError, '900x700'):
                step(*map(str, given))
        self.assertEqual(session.input.method_calls, [])
        session.do_drag('0', '0', '899', '699')
        session.input.drag.assert_called_once_with(0, 0, 899, 699)

    def test_wait_ends_when_the_window_it_names_is_in_view(self):
        session = self.session(drawer())
        session.settled, seen = Mock(), [[], ['foot'], ['foot', 'viewer']]
        session.windows = lambda: ('', seen.pop(0) if len(seen) > 1 else seen[0])
        session.do_wait('window', 'viewer')
        self.assertEqual(seen, [['foot', 'viewer']])

    def app(self, *names, **states):
        """A session with an app in front that has these controls, 100 px apart, in a frame at 50, 30."""
        def control(at, name, role='button'):
            return live_tree.Control(at + 2, 1, at, role, name, '', frozenset(states.get(name, ())), True, 0, at * 100, 40, 20)

        session = self.session(drawer(controls=['threads', 'close']))
        session.windows = lambda: ('org.example.App', ['org.example.App'])
        controls = [live_tree.Control(1, 0, 0, 'window', 'Example', '', frozenset(), False, 0, 0, 400, 300),
                    *(control(at, name) for at, name in enumerate(names))]
        session.in_front = lambda: controls if session.windows()[0] else []
        session.apps.open_windows.return_value = [('org.example.App', 'Example', controls)]
        session.input.size = 1280, 800
        session.frame = lambda: live_tree.Place(50, 30, 402, 332, top=20, bottom=760)
        return session

    def test_a_control_is_the_apps_in_front_by_name_or_else_the_drawers(self):
        session = self.app('Open', 'close')
        for name, place in (('Open', (71, 71)), ('close', (71, 171)), ('threads', (910, 20))):
            with self.subTest(name):
                self.assertEqual(session.find(name), place)
        self.assertEqual(session.controls(), ['Open', 'close', 'threads', 'close'])
        session.windows = lambda: ('', ['org.example.App'])
        self.assertEqual(session.find('close'), (910, 50))
        with patch.object(live_session, 'APPEAR_LIMIT', 0.1), self.assertRaisesRegex(LookupError, "In view: 'threads' 'close'"):
            session.find('Open')

    def test_a_press_that_would_land_on_something_else_is_refused(self):
        session = self.app('Open', 'Save', Save=['disabled'])
        self.assertEqual(session.do_press('Save'), ["'Save' is disabled"])
        for size, words in (((1280, 150), 'past the edge'), ((60, 800), 'past the edge')):
            session.input.click.reset_mock()
            session.input.size = size
            with self.subTest(size=size), self.assertRaisesRegex(LookupError, words):
                session.do_press('Save')
            session.input.click.assert_not_called()
        session.input.size = 1280, 800
        for rows in (dict(top=20, bottom=171), dict(top=172, bottom=760)):
            place = live_tree.Place(50, 30, 402, 332, **rows)
            with self.subTest(rows), patch.object(session, 'frame', return_value=place), \
                    self.assertRaisesRegex(LookupError, 'the bar or the dock'):
                session.do_press('Save')
        with patch.object(live_tree, 'over', return_value='Last picked'), self.assertRaisesRegex(LookupError, 'Last picked'):
            session.do_press('Save')
        with patch.object(session, 'drawer', return_value=(60, 0, 400, 800)), self.assertRaisesRegex(LookupError, 'under the drawer'):
            session.do_press('Save')
        session.input.click.assert_not_called()

    def test_a_press_waits_for_what_the_last_one_opened(self):
        for name in ('Open', 'move-thread'):
            session = self.app('Open')
            shown = [dict(id='move-thread', x=900, y=60, w=100, h=20)]
            session.view = lambda shown=shown: drawer() | dict(controls=list(shown))
            opened = session.in_front(), replace(session.in_front()[1], number=9, role='menu_item', name='Copy')
            opens = [None] * 6 + [lambda: (opened[0].append(opened[1]),
                                           shown.append(dict(id='thread-menu:copy', x=880, y=50, w=300, h=40)))]
            session.input.used, listed = time.monotonic(), session.controls

            def controls():
                if opens and (happens := opens.pop(0)):
                    happens()
                return listed()

            session.controls = controls
            with self.subTest(name), self.assertRaisesRegex(LookupError, f"'{name}' is under '(Copy|thread-menu:copy)'"):
                session.do_press(name)
            session.input.click.assert_not_called()

    def test_only_what_the_drawer_draws_later_over_a_control_covers_it(self):
        def at(name, x, y, w, h):
            return dict(id=name, x=x, y=y, w=w, h=h)

        shown = [at('open-search', 10, 10, 20, 20), at('filter', 0, 0, 300, 40), at('burst:1', 0, 100, 300, 30),
                 at('share-once', 10, 200, 20, 20), at('share-target:window', 0, 190, 300, 50),
                 at('thread-menu:copy', 100, 90, 100, 40), at('thread-menu:edit', 100, 130, 100, 40)]
        expected = {name['id']: None for name in shown} | {'burst:1': 'thread-menu:copy'}
        self.assertEqual({control['id']: live_session.covering(dict(controls=shown), control) for control in shown}, expected)
        row = dict(controls=[shown[0], at('thread:1', 0, 0, 300, 40)])
        self.assertIsNone(live_session.covering(row, shown[0]))

    def test_an_open_menu_takes_every_press_on_the_drawer(self):
        for menu, cover in ((['thread-menu:copy', 'thread-menu:edit'], 'thread-menu:copy'), ([], 'an open panel')):
            view = drawer(controls=['send', 'pop-out', *menu]) | dict(behind=2)
            session = self.session(view)
            for name in ('send', 'pop-out'):
                with self.subTest(name), self.assertRaisesRegex(LookupError, f"'{name}' is under '{cover}'"):
                    session.do_press(name)
            session.input.click.assert_not_called()
            for name in menu:
                session.do_press(name)
            del view['behind']
            session.do_press('send')

    def test_a_second_press_on_one_place_is_no_double_click(self):
        session, clicks = self.session(drawer(controls=['send', 'mode'])), []
        session.input.click.side_effect = lambda *_: clicks.append(time.monotonic())
        for name in ('send', 'send', 'mode'):
            session.do_press(name)
        self.assertGreaterEqual(clicks[1] - clicks[0], live_session.DOUBLE_CLICK)
        self.assertLess(clicks[2] - clicks[1], live_session.DOUBLE_CLICK)

    def test_windows_that_cannot_be_told_apart_leave_the_drawer_and_the_whole_display(self):
        session = self.session(drawer(controls=['threads', 'close']))
        session.windows, session.trusted = lambda: ('org.example.App', ['org.example.App']), Path('trusted')
        session.apps.controls.side_effect = LookupError("2 windows called 'One'")
        session.settled, session.take, session.listed = Mock(), Mock(return_value='shot.png'), None
        with patch.object(live_tree, 'focused_window', return_value=(live_tree.Place(0, 0, 9, 9, 'One'), (9, 9))), \
                patch.object(live_session, 'APPEAR_LIMIT', 0.1):
            self.assertEqual(session.find('threads'), (910, 20))
            self.assertTrue(session.reached('control', 'close'))
            self.assertEqual(session.do_look()[-2:], ["The picture is the whole display: 2 windows called 'One'", 'shot.png'])
            session.take.assert_called_once_with(None)
            with self.assertRaisesRegex(LookupError, "No control 'Save'.*2 windows called 'One'"):
                session.find('Save')

    def test_an_apps_own_close_is_not_the_drawers(self):
        session = self.app('close', 'dock')
        session.drawn_since = Mock()
        for name in ('close', 'dock'):
            self.assertEqual(session.do_press(name), [])
        session.drawn_since.assert_not_called()

    def test_the_strip_that_resizes_the_drawer_is_the_drawers(self):
        session = self.app('Open')
        view = drawer() | dict(controls=[dict(id='resize', x=72, y=0, w=8, h=800)])
        session.view = lambda: view
        self.assertEqual(session.drawer_edge(view), 71)
        with self.assertRaisesRegex(LookupError, 'under the drawer'):
            session.do_press('Open')

    def test_a_heading_takes_no_press(self):
        session = self.app('Open')
        session.in_front()[1:] = [replace(session.in_front()[1], role='heading', clicks=False)]
        with self.assertRaisesRegex(LookupError, "'Open' is a heading, which takes no press"):
            session.do_press('Open')
        session.input.click.assert_not_called()
        session.do_hover('Open')
        session.input.move.assert_called_once()

    def test_a_window_is_placed_by_the_room_the_shell_keeps_once_fulcrum_agrees(self):
        session = self.session(drawer())
        session.trusted, place = Path('trusted'), live_tree.Place(148, -4, 984, 726, 'Mine')
        session.apps.room.side_effect = [(36, 48, 0, 0), (24, 48, 10, 0)]
        with patch.object(live_tree, 'focused_window', return_value=(place, (1270, 728))) as asked:
            self.assertEqual(session.frame(), live_tree.Place(158, 20, 984, 726, 'Mine', top=24, bottom=752))
            self.assertEqual(asked.call_count, 2)
            session.apps.room.side_effect, session.apps.room.return_value = None, (24, 48, 10, 0)
            asked.return_value = live_tree.Place(-10, -24, 1280, 800, fullscreen=True), (1270, 728)
            self.assertEqual(session.frame(), live_tree.Place(0, 0, 1280, 800, top=0, bottom=800, fullscreen=True))
            session.apps.room.return_value = 0, 0, 0, 0
            with patch.object(live_session, 'APPEAR_LIMIT', 0.1), self.assertRaisesRegex(LookupError, 'not what Fulcrum leaves out'):
                session.frame()

    def test_a_control_that_a_press_would_miss_is_marked(self):
        session = self.app('Open', 'Save')
        session.listed, place = None, live_tree.Place(50, 30, 402, 332, top=20, bottom=160)
        self.assertEqual(session.shown(place)[1:], ["button 'Open'", "button 'Save', level with the bar or the dock"])
        with patch.object(session, 'drawer_edge', return_value=60):
            self.assertEqual(session.shown(session.frame())[1:], ["button 'Open', under the drawer", "button 'Save', under the drawer"])
        with patch.object(live_tree, 'over', side_effect=[None, 'Copy']):
            self.assertEqual(session.shown(session.frame())[1:], ["button 'Open'", "button 'Save', under 'Copy'"])
        with patch.object(session, 'windows', return_value=('', [])), \
                patch.object(live_session, 'covering', side_effect=[None, 'thread-menu:copy']):
            self.assertIn('controls: threads\nunder thread-menu:copy: close', session.shown())
        session.listed, session.input.size = None, (1280, 150)
        self.assertEqual(session.shown(session.frame())[1:], ["button 'Open'", "button 'Save', past the edge of the display"])

    def test_what_an_app_behind_another_still_shows_is_not_gone(self):
        session = self.app('Unsaved fields')
        session.windows = lambda: ('', ['org.example.App'])
        self.assertFalse(session.reached('gone', 'Unsaved fields'))
        self.assertFalse(session.reached('control', 'Unsaved fields'))
        session.apps.open_windows.return_value = []
        self.assertTrue(session.reached('gone', 'Unsaved fields'))

    def test_wait_knows_controls_wherever_they_are(self):
        session = self.app('Open')
        for what, name, expected in (('control', 'Open', True), ('control', 'threads', True), ('control', 'Save', False),
                                     ('gone', 'Save', True), ('gone', 'Open', False), ('gone', 'threads', False)):
            with self.subTest(what=what, name=name):
                self.assertIs(session.reached(what, name), expected)

    def test_what_is_shown_is_the_app_in_front_and_controls_are_not_repeated(self):
        session = self.app('Open', 'Save')
        session.listed = None
        self.assertEqual(session.shown(), ['Example is in front, a window', "button 'Open'", "button 'Save'"])
        self.assertEqual(session.shown(), ['Example is in front, a window', 'controls as before'])
        session.windows = lambda: ('', [])
        self.assertIn('controls: threads close', session.shown())
        self.assertIn('controls: as before', session.shown())

    def test_a_window_past_the_edge_is_cut_where_the_display_ends(self):
        session = self.session(drawer())
        session.input.size = 900, 700
        for place, expected in (((100, 50, 300, 200), (100, 50, 300, 200)), ((-20, -6, 300, 200), (0, 0, 280, 194)),
                                ((800, 600, 300, 200), (800, 600, 100, 100))):
            self.assertEqual(session.clipped(live_tree.Place(*place)), expected)

    def test_a_window_too_small_for_the_controls_is_not_the_drawers(self):
        session = self.session(drawer())
        session.grab = lambda *_: b''
        controls = [dict(id='send', x=900, y=600, w=26, h=26)]
        for place, expected in (((48, 56, 1040, 694), True), ((439, 149, 518, 447), False), (None, False)):
            with self.subTest(place=place), patch.object(live_picture, 'ppm_rows'), \
                    patch.object(live_picture, 'window_place', return_value=place):
                self.assertEqual(session.window_that_holds(controls), place if expected else None)

    def test_a_second_app_takes_the_place_of_the_first(self):
        session = self.session(drawer())
        first = Mock()
        session.children, session.env, session.trusted = dict(app=first), {}, Path('/run')
        with patch.object(session, 'spawn') as spawn, patch.object(live_session, 'APP_STARTS', 0):
            session.do_app('viewer "a picture.png"')
        first.terminate.assert_called_once()
        self.assertEqual(spawn.call_args.args[:2], ('app', ['viewer', 'a picture.png']))

    def test_every_harness_uses_the_same_lever_settings_format(self):
        for name in [live_session.STUB, *live_accounts.HARNESSES]:
            with (self.subTest(name=name), tempfile.TemporaryDirectory() as root,
                  patch.object(live_session, 'INSIDE', Path(root))):
                live_session.Session.write_settings({name: '/tools/test'}, None, None, 'ask-first')
                settings = json.loads((Path(root) / 'lever/settings.json').read_text())
                self.assertEqual(settings['version'], 8)
                instance, = settings['instances']
                self.assertEqual(settings['new_thread']['instance'], instance['id'])
                self.assertEqual(settings['new_thread']['mode'], 'ask-first')

    def test_settings_lever_refused_stop_the_start(self):
        with self.assertRaisesRegex(RuntimeError, 'no mode bogus'):
            self.session(drawer(settings_error='no mode bogus')).connected()

    def test_nothing_is_done_when_one_of_several_steps_cannot_be_read(self):
        for line in ("send don't", 'sned hello', '', 'press', 'look --session other', 'wait idle --limit 0'):
            with self.subTest(line), patch.object(live_session, 'alive', return_value=True), \
                    patch.object(live_session, 'drive') as drive, contextlib.redirect_stderr(io.StringIO()), \
                    self.assertRaises(SystemExit):
                live_session.main(['do', 'new', line])
            drive.assert_not_called()


    def test_a_step_of_several_can_have_its_own_limit(self):
        self.assertEqual(live_session.read_steps(['wait idle --limit 90', 'motion 1 scroll 9 9 -3', 'look']),
                         [(['wait', 'idle'], 90), (['motion', '1', 'scroll', '9', '9', '-3'], None), (['look'], None)])


class Drawer(unittest.TestCase):
    def test_the_summary_says_what_the_last_turn_shows(self):
        last = turn('failed', 'Part', 2, message='The Model is overloaded') | dict(
            notes=[dict(text='The harness ended')], retry=dict(ask='Retry starts it over'), steered=[dict(text='also this')],
            requests=[dict(state='waiting', title='cargo test'), dict(state='allowed', title='old')])
        text = '\n'.join(live_session.summary(drawer([turn(answer='Earlier'), last], title='Lantern', error='Not sent')))
        for words in ('Lantern', 'error: Not sent', 'turn 2 failed', 'The Model is overloaded', 'answer: Part',
                      'The harness ended', 'Retry starts it over', 'also this', 'cargo test'):
            self.assertIn(words, text)
        for words in ('Earlier', 'old'):
            self.assertNotIn(words, text)

    def test_a_lost_connection_is_said(self):
        self.assertIn('NOT CONNECTED', live_session.summary(drawer() | dict(state=dict(connected=False)))[0])

    def test_waits_end_only_on_what_they_name(self):
        working = drawer([turn(answer='Before'), turn('working', 'Half an', 2)], ['stop'], sending=False)
        done = drawer([turn(answer='Before'), turn('done', 'Half an answer', 2)], ['send'], sending=False)
        asking = drawer([turn('working') | dict(requests=[dict(state='waiting')])])
        answered = drawer([turn('working') | dict(requests=[dict(state='allowed')])], waiting_threads=['another'])
        for view, words, expected in (
                (drawer(), ['idle'], False), (working, ['idle'], False), (done, ['idle'], True),
                (drawer([turn()], sending=True), ['idle'], False),
                (working, ['text', 'answer'], False), (done, ['text', 'answer'], True), (done, ['text', 'Before'], False),
                (done, ['request'], False), (asking, ['request'], True), (answered, ['request'], False),
                (done, ['state', 'drawer_up', 'true'], True), (done, ['state', 'mark', 'idle'], True),
                (done, ['state', 'mark', 'working'], False)):
            with self.subTest(words=words, expected=expected):
                self.assertIs(live_session.reached(view, *words), expected)

    def test_a_message_counts_wherever_lever_put_it(self):
        base = dict(turns=[turn()])
        places = [base, dict(turns=[turn(), turn(number=2)]), dict(turns=[turn() | dict(steered=[dict(text='x')])]),
                  dict(turns=[turn() | dict(queued=[dict(text='x')])])]
        self.assertEqual(len(set(map(live_session.messages, places))), len(places))


class Comparing(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))

    def save(self, session, name, rows):
        (self.root / session).mkdir(exist_ok=True)
        (self.root / session / name).write_bytes(live_picture.png(rows))

    def compare(self):
        return live_compare.compare(self.root / 'before', self.root / 'after', self.root / 'pairs')

    def test_each_changed_area_is_found_wherever_it_is(self):
        for seed in range(40):
            source = random.Random(seed)
            before = [source.randbytes(120) for _ in range(120)]
            after = [bytearray(row) for row in before]
            places = []
            for top in (source.randint(5, 20), source.randint(60, 80)):
                left, right, bottom = source.randint(0, 15), source.randint(16, 39), top + source.randint(0, 20)
                places.append((left, top, right, bottom))
                for y in range(top, bottom + 1):
                    for x in (left, right):
                        after[y][x * 3] ^= 255
            with self.subTest(seed=seed):
                self.assertEqual(live_compare.areas(before, [bytes(row) for row in after]), places)
                self.assertEqual(live_compare.areas(before, before), [])

    def test_only_pictures_that_differ_are_paired(self):
        plain, changed = [bytes(300)] * 60, [bytes(300)] * 30 + [bytes(150) + b'\xff' * 3 + bytes(147)] + [bytes(300)] * 29
        for session, second in (('before', plain), ('after', changed)):
            self.save(session, '001-same.png', plain)
            self.save(session, '002-one.png', second)
            self.save(session, '003-two.png', second)
        self.save('after', '004-new.png', plain)
        lines = self.compare()
        self.assertEqual(lines[0], '1 of 4 pictures are the same')
        self.assertIn('  x 50 to 50, y 30 to 30: one two', lines)
        self.assertIn(f"new is only in {self.root / 'after'}", lines)
        self.assertEqual(sorted(path.name for path in (self.root / 'pairs').iterdir()), ['one.png', 'two.png'])
        pair = live_picture.png_rows((self.root / 'pairs/one.png').read_bytes())
        self.assertEqual((len(pair[0]) // 3, len(pair)), (212, 60))
        self.assertIn(live_compare.OUTLINE, pair[30])

    def test_pictures_pair_by_name_though_one_session_took_more(self):
        for number, name in enumerate(('first', '', 'twice', 'twice', 'last'), 1):
            self.save('before', f"{number:03}{name and '-'}{name}.png", [bytes([number]) * 30] * 9)
        self.save('before', '006-1.png', [bytes(30)] * 9)
        self.save('before', '007-motion.png', [bytes(30)] * 9)
        for number, was, name in ((1, 1, 'first'), (2, 9, 'added'), (3, 5, 'last')):
            self.save('after', f'{number:03}-{name}.png', [bytes([was]) * 30] * 9)
        self.assertEqual(sorted(live_compare.pictures(self.root / 'before')),
                         ['002', '003-twice', '004-twice', '006-1', 'first', 'last'])
        self.assertEqual(self.compare()[0], '2 of 7 pictures are the same')

    def test_pictures_of_another_size_are_said_not_compared(self):
        self.save('before', '001.png', [bytes(300)] * 60)
        self.save('after', '001.png', [bytes(330)] * 50)
        self.assertIn('  100x60 before, 110x50 after: 001', self.compare())

    def test_a_picture_is_read_back_as_it_was_written(self):
        for seed in range(10):
            source = random.Random(seed)
            rows = [source.randbytes(3 * (seed + 1)) for _ in range(source.randint(1, 9))]
            self.assertEqual(live_picture.png_rows(live_picture.png(rows)), rows)


class Playing(unittest.TestCase):
    def file(self, text):
        path = Path(self.enterContext(tempfile.TemporaryDirectory())) / 'steps.txt'
        path.write_text(text)
        return path

    def play(self, text, **patches):
        with patch.object(live_session, 'up') as up, patch.object(live_session, 'down') as down, \
                patch.object(live_session, 'drive', return_value=[], **patches) as drive, \
                contextlib.redirect_stdout(io.StringIO()):
            try:
                live_session.main(['play', str(self.file(text)), '--session', 'one', '--no-build'])
            finally:
                self.calls = up, drive, down

    def test_a_file_starts_a_session_takes_its_steps_and_stops(self):
        self.play('# about\nup --mode ask-first --held turn\n\nnew\ntype "one\\ntwo"\nwait idle --limit 3\n')
        up, drive, down = self.calls
        self.assertEqual((up.call_args.args[1].mode, up.call_args.args[1].held, up.call_args.args[1].no_build),
                         ('ask-first', ['turn'], True))
        self.assertEqual([call.args[1:] for call in drive.call_args_list],
                         [(['new'], live_session.STEP_LIMIT), (['type', 'one\ntwo'], live_session.STEP_LIMIT),
                          (['wait', 'idle'], 3), (['state', 'connected'], live_session.STEP_LIMIT)])
        down.assert_called_once()

    def test_a_step_that_fails_ends_the_play_and_the_session(self):
        with self.assertRaises(SystemExit):
            self.play('new\nlook\nlook\n', side_effect=[[], SystemExit('No'), []])
        _, drive, down = self.calls
        self.assertEqual(drive.call_count, 2)
        down.assert_called_once()

    def test_a_program_that_the_last_step_ended_fails_the_play(self):
        with self.assertRaisesRegex(SystemExit, 'shell stopped'):
            self.play('new\n', side_effect=[[], SystemExit('shell stopped')])

    def test_a_file_with_a_wrong_line_starts_nothing(self):
        for text in ('up\nnew\nloook\n', 'up --session other\nnew\n', 'up --limit 1\nnew\n', 'up --colour\nnew\n',
                     'up --mode "ask-first\nnew\n'):
            with self.subTest(text), contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                self.play(text)
            for call in self.calls:
                call.assert_not_called()

    def test_a_line_break_is_written_only_where_text_is_typed(self):
        steps = [step for step, _ in live_session.read_steps(
            ['type "a\\nb"', 'motion 1 send "a\\nb"', "run 'printf \"a\\nb\"'"])]
        self.assertEqual(steps, [['type', 'a\nb'], ['motion', '1', 'send', 'a\nb'], ['run', 'printf "a\\nb"']])

    def test_down_waits_for_a_session_that_no_longer_answers(self):
        with tempfile.TemporaryDirectory() as root, contextlib.redirect_stdout(io.StringIO()) as said:
            folder = Path(root) / 'one'
            folder.mkdir()
            live_session.down(folder)
        self.assertIn('Stopped', said.getvalue())

    def test_compare_exits_as_diff_does(self):
        for lines, expected in ((['2 of 2 pictures are the same'], None), (['1 of 2 pictures are the same', 'x'], 1),
                                (['0 pictures to compare'], 1)):
            with tempfile.TemporaryDirectory() as root, patch.object(live_session, 'SESSIONS', Path(root)), \
                    patch.object(live_compare, 'compare', return_value=lines), contextlib.redirect_stdout(io.StringIO()):
                for name in ('one', 'two'):
                    (Path(root) / name).mkdir()
                try:
                    code = live_session.main(['compare', 'one', 'two'])
                except SystemExit as stopped:
                    code = stopped.code
            self.assertEqual(code, expected)

    def test_the_saved_steps_can_be_read(self):
        for file in ('live_drawer.txt', 'live_settings.txt'):
            starts, _, steps = live_session.read_play(live_session.SCRIPT.with_name(file))
            live_session.command_line().parse_args(['up', *starts])
            names = [step[1] for step, _ in steps if step[0] in ('look', 'shot')]
            with self.subTest(file):
                self.assertGreater(len(names), 8)
                self.assertEqual(len(names), len(set(names)))


class Clock(unittest.TestCase):
    def session(self, folder):
        session = live_session.Session.__new__(live_session.Session)
        session.clock = Path(folder) / 'clock'
        session.redraw = Mock()
        return session

    def test_a_program_reads_the_time_the_session_set(self):
        with tempfile.TemporaryDirectory() as folder:
            session = self.session(folder)
            library = Path(folder) / 'clock.so'
            live_session.build_library(live_session.CLOCK, library)
            script = 'import time; print(time.time(), time.monotonic(), time.localtime().tm_year)'

            def read():
                env = dict(os.environ, LD_PRELOAD=str(library), LIVE_CLOCK=str(session.clock), TZ='UTC')
                said = subprocess.run([sys.executable, '-c', script], env=env, check=True, capture_output=True, text=True)
                return list(map(float, said.stdout.split()))

            for ahead in (0, 90.25, -90.75, -4e7, 4e7):
                session.set_clock(ahead)
                now, steady, year = read()
                with self.subTest(ahead=ahead):
                    self.assertAlmostEqual(now, time.time() + ahead, delta=3)
                    self.assertAlmostEqual(steady, time.monotonic(), delta=3)
                    self.assertEqual(year, time.gmtime(now).tm_year)

    def test_the_clock_moves_ahead_by_what_is_asked(self):
        with tempfile.TemporaryDirectory() as folder:
            session = self.session(folder)
            session.set_clock(live_session.FIRST_MINUTE.timestamp() - time.time())
            for ahead, said in (('30m', 'Monday 05 January 2026, 10:11'), ('2d', 'Wednesday 07 January 2026, 10:11')):
                self.assertIn(said, session.do_clock(ahead)[0])
                session.redraw.assert_called()
            for wrong in ('-1h', '5', '1w', 'h', ''):
                with self.subTest(wrong), self.assertRaises(ValueError):
                    session.do_clock(wrong)
            session.clock = None
            with self.assertRaisesRegex(ValueError, 'real harness'):
                session.do_clock('1h')

    def test_logs_gives_each_line_once(self):
        with tempfile.TemporaryDirectory() as folder, patch.object(live_session, 'INSIDE', Path(folder)):
            session = self.session(folder)
            session.read = {}
            log = Path(folder) / 'lever.log'
            log.write_text('one\ntwo\n')
            self.assertEqual(session.do_logs(), ['lever: one', 'lever: two'])
            self.assertEqual(session.do_logs(), ['Nothing was logged'])
            with log.open('a') as more:
                more.write('three\nfour\nno bus\nfive\nno bus\n')
            said = session.do_logs('3')
            self.assertIn('1 earlier lines', said[0])
            self.assertEqual(said[1:], ['lever: four', 'lever: five', 'lever: no bus (2 times)'])
            for wrong in ('0', '-2', 'all'):
                with self.subTest(wrong), self.assertRaises(ValueError):
                    session.do_logs(wrong)


class Launcher(unittest.TestCase):
    def test_lever_settings_starts_on_the_clock_of_a_session_that_has_one(self):
        with tempfile.TemporaryDirectory() as root:
            for clock in (True, False):
                live_session.write_entry(Path(root), clock)
                lines = (Path(root) / 'lever-settings.desktop').read_text().splitlines()
                starts = [line for line in lines if line.startswith('Exec=')]
                self.assertTrue(starts)
                for line in starts:
                    self.assertEqual('LIVE_CLOCK=/session/clock' in line, clock)
                    self.assertIn('crowbaros-lever-settings', line)

    def test_its_library_answers_the_calls_only_root_may_make(self):
        with tempfile.TemporaryDirectory() as folder:
            library, file = Path(folder) / 'launcher.so', Path(folder) / 'file'
            live_session.build_library(live_session.LAUNCHER, library)
            file.touch()
            script = 'import os, sys; os.chown(sys.argv[1], 0, 0); os.setgroups([0]); print(os.stat(sys.argv[1]).st_uid)'
            for preload, expected in ((library, (0, str(os.getuid()))), ('', (1, ''))):
                said = subprocess.run([sys.executable, '-c', script, file], env=dict(os.environ, LD_PRELOAD=str(preload)),
                                      capture_output=True, text=True)
                if os.getuid():
                    self.assertEqual((said.returncode, said.stdout.strip()), expected)


class Script(unittest.TestCase):
    def test_each_place_the_scripted_harness_waits_can_be_released(self):
        script = json.loads(live_session.SCRIPT.read_text())
        waits = [step['path'] for entry in script['turns'] for step in entry['steps'] if step['kind'] == 'await_file']
        self.assertEqual({script['new_session_waits_for'], *waits},
                         {str(live_session.INSIDE / 'released' / name) for name in live_session.HOLDS})


if __name__ == '__main__':
    unittest.main()
