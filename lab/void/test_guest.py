"""The lab's guest driver: isolated UEFI runs of Base's image."""
import base64
import json
import os
from pathlib import Path
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest.mock import Mock, patch
import zlib

import guest
from scenarios.agent_threads import StubModelSession


class GuestFixture(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch.dict(os.environ, CROWBAR_CAPACITY='off'))
        base = guest.void_base
        self.base = base
        saved = {name: getattr(base, name) for name in ('ROOT', 'BASE_DISK', 'DISK', 'KEY')}
        self.addCleanup(lambda: [setattr(base, n, v) for n, v in saved.items()])
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        base.ROOT = self.root
        base.BASE_DISK = self.root / '.lab/base/base.raw'
        base.DISK = self.root / '.lab/base/disk.raw'
        base.BASE_DISK.parent.mkdir(parents=True)
        base.BASE_DISK.write_bytes(b'the Base image')
        base.KEY = base.BASE_DISK.parent / 'id_ed25519'
        firmware = self.root / 'firmware'
        firmware.mkdir()
        (firmware / 'code.fd').write_bytes(b'OVMF code')
        (firmware / 'vars.fd').write_bytes(b'OVMF variables')
        paths = patch.dict(base.CFG, firmware_code=str(firmware / 'code.fd'),
                           firmware_vars=str(firmware / 'vars.fd'), disk_gib=1)
        paths.start()
        self.addCleanup(paths.stop)
        output = patch.object(guest.subprocess, 'check_output',
                              side_effect=lambda *a, **kw: 'fixture' if kw.get('text') else b'')
        output.start()
        self.addCleanup(output.stop)
        self.runs = self.root / '.lab/void-checks'


class IsolatedRuns(GuestFixture):
    def test_each_run_owns_new_state_and_uses_bases_key(self):
        first = guest.Guest.create(self.runs, 'crowbaros-check')
        second = guest.Guest.create(self.runs, 'crowbaros-check')
        self.assertNotEqual(first.work, second.work)
        self.assertEqual(first.disk.parent, first.work)
        self.assertNotIn(first.disk, (self.base.BASE_DISK, self.base.DISK))
        self.assertEqual(first.key, self.base.KEY)
        self.assertEqual(first.revision, 'fixture')
        self.assertFalse(first.dirty)
        recorded = json.loads((first.work / 'run.json').read_text())
        self.assertEqual(recorded['workspace'], str(first.work))
        self.assertEqual(recorded['image'], str(self.base.BASE_DISK))
        self.assertEqual(recorded['ssh_port'], first.ssh_port)
        self.assertEqual(recorded['revision'], first.revision)
        self.assertEqual(recorded['dirty'], first.dirty)
        self.assertGreater(first.ssh_port, 0)


class BootsBase(GuestFixture):
    def boot(self):
        vm = guest.Guest.create(self.runs, 'crowbaros-check')
        self.addCleanup(shutil.rmtree, vm.sockets, True)
        commands = []
        with patch.object(self.base, 'run', lambda *args, **kw: commands.append([str(a) for a in args])):
            vm.start()
        qemu = [command for command in commands if command[0] == 'qemu-system-x86_64']
        self.assertEqual(len(qemu), 1, commands)
        return vm, qemu[0]

    def drives(self, command):
        return [command[i + 1] for i, arg in enumerate(command) if arg == '-drive']

    def test_start_boots_a_grown_copy_of_bases_image_and_leaves_base_untouched(self):
        vm, command = self.boot()
        disks = [d for d in self.drives(command) if 'if=virtio' in d]
        self.assertEqual(disks, [f'file={vm.disk},format=raw,if=virtio,cache=unsafe'])
        self.assertEqual(vm.disk.stat().st_size, self.base.CFG['disk_gib'] << 30)
        with vm.disk.open('rb') as stream:
            self.assertEqual(stream.read(len(b'the Base image')), b'the Base image')
        self.assertEqual(self.base.BASE_DISK.read_bytes(), b'the Base image')

    def test_start_boots_under_uefi_with_the_runs_own_variables(self):
        vm, command = self.boot()
        self.assertNotIn('-kernel', command)
        flash = [d for d in self.drives(command) if 'if=pflash' in d]
        self.assertEqual(flash[0], f'if=pflash,format=raw,readonly=on,file={self.base.CFG["firmware_code"]}')
        variables = Path(flash[1].rsplit('file=', 1)[1])
        self.assertEqual(variables.parent, vm.work)
        self.assertEqual(variables.read_bytes(), b'OVMF variables')

    def test_start_exposes_the_runs_own_sockets_and_display(self):
        vm, command = self.boot()
        joined = ' '.join(command)
        self.assertIn('virtio-gpu-pci', joined)
        self.assertIn(f'unix:{vm.qmp_sock}', joined)
        self.assertIn(f'hostfwd=tcp:127.0.0.1:{vm.ssh_port}-:22', joined)
        for vnc in vm.vnc:
            self.assertIn(f'unix:{vnc}', joined)

    def test_sockets_fit_a_unix_socket_path_however_deep_the_checkout(self):
        # AF_UNIX sun_path is at most 107 bytes (+ NUL), shorter than deep worktree paths.
        self.runs = self.root / ('deep-' * 20) / '.lab/void-desktop-checks'
        vm, command = self.boot()
        for path in (vm.qmp_sock, *vm.vnc):
            self.assertLess(len(os.fsencode(path)), 108, path)
        again = guest.Guest(vm.work, 'crowbaros-check', vm.ssh_port)
        self.assertEqual((again.qmp_sock, again.vnc), (vm.qmp_sock, vm.vnc))

    def test_a_temporary_folder_sockets_cannot_use_fails_before_the_disk_is_made(self):
        deep = self.root / ('\u754c' * 20)
        deep.mkdir()
        for folder, reason in ((deep, 'too long'), (self.root / 'none', 'No such file')):
            with self.subTest(reason=reason), patch.object(guest.tempfile, 'gettempdir', return_value=str(folder)):
                vm = guest.Guest(self.root, 'crowbaros-check', 1)
                with self.assertRaisesRegex(RuntimeError, f'{reason}.*Set TMPDIR'):
                    vm.start()
                self.assertFalse(vm.sockets.exists())
                self.assertFalse(vm.disk.exists())


class SshAndBuild(GuestFixture):
    def test_ssh_uses_the_runs_port_key_and_requested_user(self):
        vm = guest.Guest.create(self.runs, 'crowbaros-check')
        ok = subprocess.CompletedProcess([], 0, '1003\n', '')
        with patch.object(guest.subprocess, 'run', return_value=ok) as run:
            result = vm.ssh('id -u', user='crowbar')
        self.assertEqual(result.stdout, '1003\n')
        args = run.call_args.args[0]
        self.assertIn(str(self.base.KEY), args)
        self.assertIn(str(vm.ssh_port), args)
        self.assertIn(f'UserKnownHostsFile={vm.work / "known_hosts"}', args)
        self.assertIn('crowbar@127.0.0.1', args)

    def test_a_run_that_passed_deletes_its_disk(self):
        vm, _ = BootsBase.boot(self)
        self.assertTrue(vm.disk.exists())
        self.assertTrue(vm.discard_disk())
        self.assertFalse(vm.disk.exists())
        self.assertTrue(vm.nvram.exists())
        self.assertTrue(vm.discard_disk())

    def test_a_guest_that_did_not_stop_keeps_its_pid_file_and_its_disk(self):
        vm, _ = BootsBase.boot(self)
        vm.pidfile.write_text(f'{os.getpid()}\n')
        quit_asked = []

        class Qmp:
            def command(self, name):
                quit_asked.append(name)

            def close(self):
                pass

        with patch.object(vm, 'ssh', side_effect=OSError('no answer')), \
                patch.object(vm, 'qmp', return_value=Qmp()), patch.object(guest.time, 'sleep'):
            vm.stop()
        self.assertEqual(quit_asked, ['quit'])
        self.assertTrue(vm.running())
        self.assertFalse(vm.discard_disk())
        self.assertTrue(vm.disk.exists())
        vm.pidfile.unlink()
        self.assertTrue(vm.discard_disk())

    def test_no_build_takes_the_last_builds_image_and_programs(self):
        log = self.root / 'build.log'
        binaries = {'crowbar-compositor': self.root / 'comp'}
        binaries['crowbar-compositor'].write_bytes(b'binary')
        with patch.object(guest.subprocess, 'run', side_effect=AssertionError('built')), \
                patch.object(self.base, 'binaries', return_value=binaries), \
                patch.object(self.base, 'sha256', return_value='deadbeef'):
            self.assertEqual(guest.build_base(log, build=False), {'crowbar-compositor': 'deadbeef'})
            self.base.BASE_DISK.unlink()
            with self.assertRaises(RuntimeError) as error:
                guest.build_base(log, build=False)
        self.assertIn('--no-build', str(error.exception))
        self.assertFalse(log.exists())

    def test_build_base_builds_with_the_lab_account_and_returns_digests(self):
        log = self.root / 'build.log'
        binaries = {'crowbar-compositor': self.root / 'comp', 'crowbar-probe': self.root / 'probe'}
        for path in binaries.values():
            path.write_bytes(b'binary')
        with patch.object(guest.subprocess, 'run', return_value=subprocess.CompletedProcess([], 0)) as run, \
                patch.object(self.base, 'binaries', return_value=binaries), \
                patch.object(self.base, 'sha256', return_value='deadbeef'):
            built = guest.build_base(log)
        self.assertEqual(built, {'crowbar-compositor': 'deadbeef', 'crowbar-probe': 'deadbeef'})
        command = [str(a) for a in run.call_args.args[0]]
        self.assertTrue(command[1].endswith('void_base.py'))
        self.assertEqual(command[2:], ['build', '--lab-account'])

    def test_build_base_names_the_log_when_the_build_fails(self):
        log = self.root / 'build.log'
        with patch.object(guest.subprocess, 'run', return_value=subprocess.CompletedProcess([], 1)):
            with self.assertRaises(RuntimeError) as error:
                guest.build_base(log)
        self.assertIn(str(log), str(error.exception))




class FulcrumClient(unittest.TestCase):
    """The checks' client of Fulcrum's own channels, against a socket that
    plays Fulcrum. The bytes are those of the compositor's README."""

    VERSION = b'\x00\x00\x00\x0d{"version":1}'

    def ask(self, says, request='{"op":"snapshot"}'):
        """What the client prints, and what Fulcrum heard, when Fulcrum says
        each of `says` in turn, each after as many bytes as the one before."""
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        path = str(Path(directory.name) / 'control')
        listener = socket.socket(socket.AF_UNIX)
        listener.bind(path)
        listener.listen(1)
        heard = []

        def fulcrum():
            connection, _ = listener.accept()
            with connection:
                connection.settimeout(5)
                for hears, said in says:
                    heard.append(connection.recv(hears, socket.MSG_WAITALL))
                    connection.sendall(said)
        served = threading.Thread(target=fulcrum)
        served.start()
        command = guest.ask_fulcrum(path, request).replace('python3', sys.executable, 1)
        printed = subprocess.run(command, shell=True, text=True, capture_output=True, timeout=20)
        served.join()
        listener.close()
        self.assertEqual(printed.stderr, '')
        return printed.stdout, heard

    def test_it_states_the_version_then_asks_in_a_frame_and_prints_the_reply(self):
        reply = b'{"reply":"snapshot","workspace":1}'
        printed, heard = self.ask([(17, self.VERSION),
                                   (21, struct.pack('>I', len(reply)) + reply)])
        self.assertEqual(heard, [self.VERSION, b'\x00\x00\x00\x11{"op":"snapshot"}'])
        self.assertEqual(printed, reply.decode() + '\n')

    def test_it_passes_over_the_events_the_shell_is_sent_unasked(self):
        event = b'{"event":"snapshot","workspace":1}'
        reply = b'{"reply":"error","message":"no"}'
        frames = b''.join(struct.pack('>I', len(m)) + m for m in (event, b'{"event":"locked"}', reply))
        printed, _ = self.ask([(17, self.VERSION + frames[:9]), (21, frames[9:])], '{"op":"unlock"}')
        self.assertEqual(printed, reply.decode() + '\n')

    def test_it_prints_nothing_when_fulcrum_closes_or_states_another_version(self):
        for said in (b'', b'\x00\x00\x00\x0d{"version":2}', b'{"reply":"snapshot"}\n'):
            with self.subTest(said=said):
                printed, _ = self.ask([(17, said)])
                self.assertEqual(printed, '')

    def test_it_prints_nothing_of_a_reply_fulcrum_closed_partway_through(self):
        printed, _ = self.ask([(17, self.VERSION), (21, b'\x00\x00\x00\x22{"reply":"snapshot"')])
        self.assertEqual(printed, '')

    def test_the_frame_a_check_knocks_with_states_the_version(self):
        self.assertEqual(guest.FULCRUM_VERSION_FRAME, self.VERSION)

    def test_ask_framed_accepts_dict_requests_and_skips_reordered_events(self):
        event = b'{"workspace":1,"event":"snapshot"}'
        reply = b'{"reply":"status","version":"0.1.0"}'
        frames = b''.join(struct.pack('>I', len(m)) + m for m in (event, reply))
        req = {'op': 'models', 'refresh': True}
        req_bytes = json.dumps(req).encode()
        printed, heard = self.ask([(17, self.VERSION), (4 + len(req_bytes), frames)], req)
        self.assertEqual(heard[1], struct.pack('>I', len(req_bytes)) + req_bytes)
        self.assertEqual(json.loads(printed), {'reply': 'status', 'version': '0.1.0'})

    def test_ask_framed_strict_reports_socket_and_handshake_errors_on_stderr(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        missing = str(Path(directory.name) / 'missing.sock')
        command = guest.ask_framed(missing, {'op': 'status'}, strict=True).replace('python3', sys.executable, 1)
        result = subprocess.run(command, shell=True, text=True, capture_output=True, timeout=20)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(missing, result.stderr)

        path = str(Path(directory.name) / 'wrong-version.sock')
        listener = socket.socket(socket.AF_UNIX)
        listener.bind(path)
        listener.listen(1)

        def peer():
            connection, _ = listener.accept()
            with connection:
                connection.recv(17, socket.MSG_WAITALL)
                connection.sendall(b'\x00\x00\x00\x0d{"version":2}')

        served = threading.Thread(target=peer)
        served.start()
        try:
            cmd = guest.ask_framed(path, {'op': 'status'}, strict=True).replace('python3', sys.executable, 1)
            res = subprocess.run(cmd, shell=True, text=True, capture_output=True, timeout=20)
        finally:
            served.join()
            listener.close()
        self.assertNotEqual(res.returncode, 0)
        self.assertIn('unexpected version handshake', res.stderr)


class Screendumps(unittest.TestCase):
    """What a check reads of a screendump: its pixels."""

    # 7x5 ImageMagick RGB/RGBA fixtures matching self.pixel(x, y) using Sub and Paeth filters.
    RGB = base64.b64decode(
        'iVBORw0KGgoAAAANSUhEUgAAAAcAAAAFCAIAAAAG+GGPAAAAQElEQVQI113KQQ3AMAzAwFjbazwq'
        'DUvJlEzIhMFQDME4eN+okl8nE09cjq2TL3DgbB1dFyYuvLsmJhbm9hYWvj/92i0N0PEt+wAAAABJ'
        'RU5ErkJggg==')
    RGBA = base64.b64decode(
        'iVBORw0KGgoAAAANSUhEUgAAAAcAAAAFCAYAAACJmvbYAAAAPUlEQVQI12NkOMHwn+u/KgM2zML4'
        'hoGB8b8qA+N/LzTMjC6Zz8D4fwqU1kCXnALFOxkY/0/BpnMnFN9jAAB/8S4MCb4H2gAAAABJRU5E'
        'rkJggg==')

    @staticmethod
    def pixel(x, y):
        return bytes((10 * x + y, 200 - 20 * y - x, (37 * x * (y + 1)) % 256))

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.path = Path(temporary.name) / 'screen.png'

    def picture(self):
        return [b''.join(self.pixel(x, y) for x in range(7)) for y in range(5)]

    def test_a_png_another_program_wrote_reads_as_its_pixels(self):
        for name, data in (('RGB', self.RGB), ('RGBA', self.RGBA)):
            self.path.write_bytes(data)
            self.assertEqual(guest.png_pixels(self.path), (7, 5, self.picture()), name)

    def test_every_filter_a_row_may_use_is_undone(self):
        """QEMU's screendumps also use Up, and a PNG may use Average. Each row
        here is filtered by hand, as the PNG specification's section 9 says:
        None, Up, Average, Up, None."""
        rows = self.picture()
        filtered = b''
        for y, kind in enumerate((0, 2, 3, 2, 0)):
            row, above = rows[y], rows[y - 1] if y else bytes(21)
            left = bytes(3) + row[:-3]
            predicted = {0: bytes(21), 2: above,
                         3: bytes((a + b) // 2 for a, b in zip(left, above))}[kind]
            filtered += bytes([kind]) + bytes((v - p) & 255 for v, p in zip(row, predicted))

        def chunk(kind, body):
            return (struct.pack('>I', len(body)) + kind + body
                    + struct.pack('>I', zlib.crc32(kind + body)))

        packed = zlib.compress(filtered)
        self.path.write_bytes(b'\x89PNG\r\n\x1a\n'
                              + chunk(b'IHDR', struct.pack('>IIBBBBB', 7, 5, 8, 2, 0, 0, 0))
                              # In two chunks, as a larger picture's data comes.
                              + chunk(b'IDAT', packed[:9]) + chunk(b'IDAT', packed[9:])
                              + chunk(b'IEND', b''))
        self.assertEqual(guest.png_pixels(self.path), (7, 5, rows))

    def test_a_file_that_is_no_png_or_one_it_cannot_read_is_an_error(self):
        self.path.write_bytes(b'P6 not a PNG')
        with self.assertRaises(ValueError):
            guest.png_pixels(self.path)
        # Sixteen bits a channel.
        header = bytearray(self.RGB)
        header[24] = 16
        self.path.write_bytes(bytes(header))
        with self.assertRaises(ValueError):
            guest.png_pixels(self.path)


class LeverStore(unittest.TestCase):
    HOLD = """
import signal, sys
held = [open(path, 'a') for path in sys.argv[1:]]
print('held', flush=True)
signal.pause()
"""

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        home = Path(temporary.name).resolve() / 'a home'
        self.state = home / '.local/state/crowbaros/lever'
        self.state.mkdir(parents=True)
        session = Mock()
        session.person.return_value = ('person', str(home))
        session.guest.ssh.side_effect = lambda command: subprocess.run(
            command, shell=True, check=True, text=True, capture_output=True)
        self.stub = StubModelSession(session)

    def hold(self, *names):
        child = subprocess.Popen([sys.executable, '-c', self.HOLD, *(self.state / name for name in names)],
                                 stdout=subprocess.PIPE)
        self.addCleanup(child.stdout.close)
        self.addCleanup(child.wait)
        self.addCleanup(child.kill)
        self.assertEqual(child.stdout.readline(), b'held\n')
        (self.state / 'running').write_text(f'{child.pid}\n')
        return child

    def assert_fails(self, message):
        with self.assertRaises(subprocess.CalledProcessError) as failed:
            self.stub.lever_store()
        self.assertIn(message, failed.exception.stderr)

    def test_the_store_the_running_lever_has_open_is_taken_and_no_leftover(self):
        for name in ('lever-v9-0a1b2c3d.sqlite', 'lever.sqlite'):
            with self.subTest(name=name):
                for leftover in ('lever.sqlite', 'lever-v10-0a1b2c3d.sqlite', 'lever-v9-ffffffff.sqlite'):
                    (self.state / leftover).touch()
                self.hold(name, name + '-wal', name + '-shm', 'lever.log')
                self.assertEqual(self.stub.lever_store(), str(self.state / name))

    def test_no_store_or_two_are_no_answer(self):
        self.hold('lever.log', 'lever-v9-0a1b2c3d.sqlite-wal')
        self.assert_fails('found []')
        self.hold('lever.sqlite', 'lever-v9-0a1b2c3d.sqlite')
        self.assert_fails("found ['lever-v9-0a1b2c3d.sqlite', 'lever.sqlite']")

    def test_a_lookup_after_lever_stopped_fails(self):
        child = self.hold('lever-v9-0a1b2c3d.sqlite')
        child.kill()
        child.wait()
        self.assert_fails('no Lever is running')
        (self.state / 'running').unlink()
        self.assert_fails('no Lever is running')


if __name__ == '__main__':
    unittest.main()
