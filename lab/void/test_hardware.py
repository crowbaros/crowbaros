"""Tests for the desktop check's real-hardware target, on no machine."""
import contextlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import textwrap
import unittest
from unittest.mock import patch

import desktop_check
import desktop_session
import desktop_suite
import guest
import hardware
import scorecard
import test_guest

base = guest.void_base

# A 4K display at 3x, as a real machine's might be: 1280 by 720 logical.
FOUR_K = [{'name': 'DP-1', 'x': 0, 'y': 0, 'width': 1280, 'height': 720, 'scale': 360}]
MARK = {'commit': 'c' * 40, 'dirty': False, 'built': '2026-12-06T10:00:00Z',
        'programs': {'crowbar-compositor': 'a' * 64}}


class Placing(unittest.TestCase):
    """A fixed point of the lab's 1280 by 960 canvas, on a display of another size."""

    def test_on_the_lab_display_every_point_stays_where_it_is(self):
        for value in (0, 12, 426, 427, 640, 680, 853, 854, 1232, 1279):
            self.assertEqual(hardware.place(value, 1280, 1280), value)

    def test_the_dock_the_bar_and_the_middle_keep_their_distance_from_their_edge(self):
        # The dock's Terminal, centred at the bottom.
        self.assertEqual((hardware.place(680, 1280, 1280), hardware.place(935, 960, 720)), (680, 695))
        self.assertEqual((hardware.place(680, 1280, 2560), hardware.place(935, 960, 1440)), (1320, 1415))
        # The bar's lock button, at the right of the top.
        self.assertEqual((hardware.place(1232, 1280, 2560), hardware.place(12, 960, 1440)), (2512, 12))
        # A point left of the middle.
        self.assertEqual(hardware.place(200, 1280, 2560), 200)

    def test_a_lab_point_is_a_fraction_of_the_whole_desktop(self):
        layout = lambda: FOUR_K
        self.assertEqual(hardware.PLACEMENT.lab(680, 935, layout=layout), (680 / 1280, 695 / 720))
        # With the first display not at the desktop's left.
        two = [{'name': 'DP-1', 'x': 1920, 'y': 0, 'width': 1280, 'height': 720, 'scale': 360},
               {'name': 'DP-2', 'x': 0, 'y': 0, 'width': 1920, 'height': 1080, 'scale': 120}]
        self.assertEqual(hardware.PLACEMENT.lab(680, 935, layout=lambda: two),
                         ((1920 + 680) / 3200, 695 / 1080))
        # A point past the display's edge stays on it.
        self.assertEqual(hardware.PLACEMENT.lab(1280, 960, layout=layout), (1279 / 1280, 719 / 720))

    def test_a_box_lands_in_the_captures_own_pixels(self):
        size = (3840, 2160)
        layout = lambda: FOUR_K
        self.assertEqual(hardware.PLACEMENT.image((0, 0, 1280, 960), 0, size, layout), (0, 0, 3840, 2160))
        # The toolbar the screenshot scenario compares, in the middle of the top.
        self.assertEqual(hardware.PLACEMENT.image((460, 24, 300, 36), 0, size, layout), (1380, 72, 900, 108))
        # The drawer's ground, at the right and low down.
        self.assertEqual(hardware.PLACEMENT.image((1250, 700, 1, 1), 0, size, layout), (3750, 1380, 3, 3))

    def test_a_list_down_a_window_stays_in_order(self):
        # Studio Settings' sidebar: Network, Sound, Bluetooth, Input, Power,
        # Default Apps, About, Storage, on the 1280 by 720 display of a 4K
        # panel at 3x.
        rows = [252, 300, 348, 396, 444, 492, 540, 588]
        placed = [round(hardware.PLACEMENT.lab(136, y, layout=lambda: FOUR_K)[1] * 720, 6) for y in rows]
        self.assertEqual(placed, sorted(placed))
        self.assertEqual(placed, [float(y) for y in rows])

    def test_a_box_across_a_third_keeps_its_size_and_stays_in_the_capture(self):
        wide = lambda: [{'name': 'DP-1', 'x': 0, 'y': 0, 'width': 1920, 'height': 1080, 'scale': 120}]
        # The emoji the Characters picker shows straddles the first third.
        self.assertEqual(hardware.PLACEMENT.image((396, 174, 38, 40), 0, (1920, 1080), wide)[2:], (38, 40))
        # Viewer's text panel straddles a third down the display.
        self.assertEqual(hardware.PLACEMENT.image((980, 220, 268, 180), 0, (3840, 2160), lambda: FOUR_K)[2:],
                         (804, 540))
        small = lambda: [{'name': 'DP-1', 'x': 0, 'y': 0, 'width': 1024, 'height': 600, 'scale': 120}]
        left, top, width, height = hardware.PLACEMENT.image((980, 220, 268, 180), 0, (1024, 600), small)
        self.assertTrue(0 <= left and left + width <= 1024 and 0 <= top and top + height <= 600)


class Captures(unittest.TestCase):
    def test_a_ppm_from_grim_becomes_a_png_the_checks_read(self):
        pixels = bytes(range(2 * 3 * 3))
        width, height, rgb = hardware.read_ppm(b'P6\n# grim\n3 2\n255\n' + pixels)
        self.assertEqual((width, height, rgb), (3, 2, pixels))
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'shot.png'
            guest.write_png(path, width, height, rgb)
            self.assertEqual(guest.png_pixels(path), (3, 2, [pixels[:9], pixels[9:]]))

    def test_a_ppm_cut_short_or_of_another_kind_is_refused(self):
        for data in (b'P6 3 2 255\n' + bytes(5), b'P5 3 2 255\n' + bytes(6), b'P6 3', b'P6 # no end', b''):
            with self.assertRaises(ValueError):
                hardware.read_ppm(data)


class LocalMachine(hardware.Machine):
    """A machine whose `ssh` is a function and whose SSH runs a local program."""

    def __init__(self, work, program='', responder=None):
        super().__init__(work, 'machine.example.org', Path(work) / 'key')
        self.program = program
        self.responder = responder
        self.commands = []

    def _machine_names(self):
        return ['machine.example.org', 'machine', 'example.org']

    def ssh_args(self, user='root'):
        # The command SSH would run arrives as the program's first argument.
        return [sys.executable, '-c', self.program]

    def ssh(self, command, check=True, timeout=120, user='root', input=None):
        self.commands.append(command)
        code, out = self.responder(command)
        if check and code:
            raise RuntimeError(command)
        return subprocess.CompletedProcess([], code, out, '')

    def reachable(self, timeout=15):
        return True


# Answers as the uinput driver does, and keeps each command in a file.
FAKE_DRIVER = textwrap.dedent('''
    import sys
    log = open(sys.argv[2] if len(sys.argv) > 2 else {log!r}, 'a')
    print('ready', flush=True)
    for line in sys.stdin:
        log.write(line); log.flush()
        if line.startswith('reboot'):
            sys.exit(0)
        print('error no such key' if 'nosuchkey' in line else 'ok', flush=True)
''')


class TheDriver(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.log = Path(temporary.name) / 'sent'
        self.machine = LocalMachine(temporary.name, FAKE_DRIVER.format(log=str(self.log)))
        self.devices = hardware.Devices(self.machine, lambda: FOUR_K, ready_within=10, answer_within=10)
        self.addCleanup(self.devices.close)
        sleep = patch.object(hardware.time, 'sleep')
        sleep.start()
        self.addCleanup(sleep.stop)

    def test_the_session_drives_it_as_it_drives_qemu(self):
        self.devices.key('meta_l', True)
        self.devices.key('meta_l', False)
        self.devices.pointer(0.5, 0.25)
        self.devices.click()
        self.devices.button('wheel-down', True)
        self.devices.button('wheel-down', False)
        self.assertEqual(self.log.read_text().splitlines(), [
            'key meta_l 1', 'key meta_l 0', 'pointer 0.5 0.25', 'button left 1', 'button left 0', 'wheel down'])

    def test_a_connection_a_reboot_ended_is_made_again(self):
        self.devices.key('a', True)
        first = self.devices.process
        self.devices.process.stdin.write(b'reboot\n')
        first.wait(timeout=10)
        self.devices.key('a', False)
        self.assertIsNot(self.devices.process, first)
        self.assertEqual(self.log.read_text().splitlines(), ['key a 1', 'reboot', 'key a 0'])

    def test_a_refused_command_says_why(self):
        with self.assertRaisesRegex(RuntimeError, 'no such key'):
            self.devices.key('nosuchkey', True)

    def test_the_driver_it_runs_is_the_repositorys(self):
        started = []
        with patch.object(hardware.subprocess, 'Popen', side_effect=lambda argv, **kw: started.append(argv)
                          or (_ for _ in ()).throw(OSError('no machine'))):
            with self.assertRaises(OSError):
                self.devices.key('a', True)
        self.assertEqual(started[0][-1], 'modprobe uinput 2>/dev/null; python3 -c '
                         + __import__('shlex').quote(hardware.DRIVER.read_text()))


class Grim(unittest.TestCase):
    def machine(self, program):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        return LocalMachine(temporary.name, program), Path(temporary.name)

    def test_a_capture_is_grim_as_the_person_at_the_displays_own_scale(self):
        machine, work = self.machine('')
        machine.program = (f'import sys; open({str(work / "command")!r}, "w").write(sys.argv[1]); '
                           'sys.stdout.buffer.write(b"P6 2 1 255\\n" + bytes(range(6)))')
        hardware.Devices(machine, lambda: FOUR_K).screendump(work / 'shot.png', 0)
        command = (work / 'command').read_text()
        self.assertEqual(command, f'chpst -u crowbar:crowbar env XDG_RUNTIME_DIR=/run/user/{base.PERSON_UID} '
                                  'WAYLAND_DISPLAY=wayland-0 grim -t ppm -s 3 -o DP-1 -')
        self.assertEqual(guest.png_pixels(work / 'shot.png'), (2, 1, [bytes(range(6))]))

    def test_a_refused_capture_says_so_and_a_display_that_is_not_there_cannot_be_captured(self):
        machine, work = self.machine('import sys; print("grim: failed to capture", file=sys.stderr); sys.exit(1)')
        devices = hardware.Devices(machine, lambda: FOUR_K)
        with self.assertRaisesRegex(guest.CaptureRefused, 'failed to capture'):
            devices.screendump(work / 'shot.png', 0)
        with self.assertRaises(guest.Unsupported):
            devices.screendump(work / 'shot.png', 1)


class Redacting(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.machine = LocalMachine(temporary.name)

    def test_the_machines_names_and_addresses_are_kept_out(self):
        text = ('ssh: connect to host machine.example.org port 22: refused\n'
                'inet 192.0.2.17/24 brd 192.0.2.255 scope global\n'
                'inet6 2001:db8::1a2b:3c4d/64 and fe80::1/64\n'
                'link/ether 02:00:5e:10:00:01 brd ff:ff:ff:ff:ff:ff\n'
                'search example.org; machine is up\n'
                'host MACHINE.EXAMPLE.ORG, and router.example.org\n'
                'DMI: Maker Model 123/BOARD, BIOS 1.0 01/01/2026\n')
        redacted = self.machine.redact(text)
        redacted += self.machine.redact(f'TimeoutExpired(ssh -i {self.machine.key} root@x)')
        for secret in ('machine.example.org', '192.0.2', '2001:db8', 'fe80::1', '02:00:5e', 'example.org',
                       'EXAMPLE', 'Maker Model', str(self.machine.key)):
            self.assertNotIn(secret, redacted)
        self.assertIn("DMI: the machine's model", redacted)
        self.assertNotIn(' machine is up', redacted)

    def test_the_machines_keyboards_mice_and_disks_are_kept_out_of_the_logs_it_keeps(self):
        text = ('INFO crowbar_compositor: input device added name=Maker Keyboard K100 sysname=event3\n'
                'INFO crowbar_compositor: input device removed sysname=event3\n'
                '[    2.1] input: Maker Mouse M5 as /devices/pci0000:00/0000:00:14.0/usb1/1-2/input/input7\n'
                '[    2.0] usb 1-2: Product: Maker Mouse M5\n'
                '[    2.0] usb 1-2: Manufacturer: Maker\n'
                '[    2.0] usb 1-2: SerialNumber: ABC123XYZ\n'
                '[    2.2] hid-generic 0003:1234:5678.0001: input,hidraw0: USB HID v1.11 Mouse [Maker Mouse M5] '
                'on usb-0000:00:14.0-2/input0\n'
                '[    1.4] ata1.00: ATA-11: Maker Disk D9, FW12, max UDMA/133\n'
                '[    1.5] scsi 0:0:0:0: Direct-Access     Maker    Disk D9          FW12 PQ: 0 ANSI: 6\n')
        redacted = self.machine.redact(text)
        for secret in ('Maker', 'K100', 'M5', 'ABC123XYZ', 'D9'):
            self.assertNotIn(secret, redacted)
        # What happened stays: which device, and that it came and went.
        for kept in ('input device added name=an-input-device sysname=event3',
                     'input device removed sysname=event3', 'usb 1-2: Product:', 'ata1.00: ATA-11:', 'on usb-'):
            self.assertIn(kept, redacted)

    def test_what_the_lab_itself_writes_is_left_alone(self):
        text = ('[18:40:33] guest$ chpst -u crowbar:crowbar crowbaros-shell; inet 127.0.0.1; ::1; '
                'sha256 ' + 'ab' * 32 + '; kernel 6.18.64_1; crate::module')
        self.assertEqual(self.machine.redact(text), text)

    def test_a_name_the_lab_uses_is_never_taken_for_the_machines(self):
        machine = hardware.Machine(self.machine.work, 'crowbar', Path('key'))
        with patch.object(hardware.subprocess, 'run',
                          return_value=subprocess.CompletedProcess([], 0, 'hostname crowbar\n', '')):
            names = machine._machine_names()
        self.assertEqual(names, [])


class Refusals(unittest.TestCase):
    """A run stops before any check, and changes nothing, unless the disk is
    a lab build that has not run the scenarios yet."""

    def machine(self, stub=True, account='crowbar', mark=MARK, ran=False, claim=None, claimed=None):
        claim = (1 if ran else 0) if claim is None else claim
        claimed = ran if claimed is None else claimed
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)

        def responder(command):
            if command.startswith('test -f ' + hardware.STUB_MODEL):
                return (0 if stub else 1), ''
            if command.startswith('getent passwd'):
                return 0, f'{account}:x:{base.PERSON_UID}:{base.PERSON_UID}::/home/{account}:/bin/bash\n'
            if command == 'cat ' + hardware.BUILD_MARK:
                return (0, json.dumps(mark)) if mark is not None else (1, '')
            if command == f'mkdir {hardware.RAN}':
                return claim, ''
            if command == f'test -d {hardware.RAN}':
                return (0 if claimed else 1), ''
            return 0, ''
        return LocalMachine(temporary.name, responder=responder)

    def refused(self, machine, error, reason):
        with self.assertRaisesRegex(error, reason):
            machine.start()
        self.assertFalse(machine.verified)
        self.assertFalse(machine.running())
        self.assertFalse(machine.touched, 'a refused run changed nothing')
        self.assertFalse([c for c in machine.commands if not c.startswith(('test ', 'getent ', 'cat ', 'mkdir '))],
                         'a refused disk is only read, or claimed by a run that finds it claimed')

    def test_a_disk_without_the_stub_model_is_not_a_lab_build(self):
        self.refused(self.machine(stub=False), hardware.NotALabBuild, 'not a lab build')

    def test_a_persons_own_account_is_refused(self):
        self.refused(self.machine(account='someone'), hardware.NotALabBuild, 'not the lab account')

    def test_a_lab_build_with_no_mark_is_refused(self):
        self.refused(self.machine(mark=None), hardware.NotALabBuild, 'no mark')
        self.refused(self.machine(mark={'commit': 'c' * 40}), hardware.NotALabBuild, 'no mark')

    def test_a_disk_that_has_run_the_scenarios_is_refused(self):
        self.refused(self.machine(ran=True), hardware.NotFresh, 'run the scenarios before')

    def test_a_claim_that_fails_for_another_reason_is_no_sign_of_an_earlier_run(self):
        machine = self.machine(claim=1, claimed=False)
        with self.assertRaisesRegex(RuntimeError, 'could not claim the disk') as raised:
            machine.start()
        self.assertNotIsInstance(raised.exception, hardware.NotFresh)
        self.assertFalse(machine.touched)

    def test_an_unanswered_claim_is_an_error_and_may_have_changed_the_disk(self):
        machine = self.machine(claim=255)
        with self.assertRaisesRegex(RuntimeError, 'did not answer whether it was claimed') as raised:
            machine.start()
        self.assertNotIsInstance(raised.exception, hardware.NotFresh)
        self.assertTrue(machine.touched)
        self.assertFalse(machine.verified)

    def test_a_fresh_lab_build_is_marked_as_begun_and_named(self):
        machine = self.machine()
        machine.start()
        self.assertTrue(machine.verified)
        self.assertEqual((machine.revision, machine.dirty, machine.build), ('c' * 40, False, MARK))
        # One mkdir claims the disk: a second run's fails. Then the run's own token.
        self.assertEqual(machine.commands[-3:-1], ['mkdir -p /var/lib/crowbar-lab', f'mkdir {hardware.RAN}'])
        self.assertTrue(machine.commands[-1].endswith(f' > {hardware.RAN}/begun'))
        self.assertIn(machine.token.split()[1], machine.commands[-1])
        self.assertEqual(machine.describe(),
                         f"The machine's disk holds the lab build of {'c' * 40}, built 2026-12-06T10:00:00Z")

    def test_the_firmware_boots_the_same_disk_after_a_reboot(self):
        machine = self.machine()
        machine.prepare_reboot()
        self.assertIn('&& python3 -c', machine.commands[-2])
        self.assertIn('BootNext-' + hardware.EFI_GLOBAL, machine.commands[-2])
        with tempfile.TemporaryDirectory() as efivars:
            current = Path(efivars, 'BootCurrent-' + hardware.EFI_GLOBAL)
            current.write_bytes(bytes([6, 0, 0, 0, 3, 0]))
            out = subprocess.run([sys.executable, '-c', hardware.BOOT_NEXT.format(efivars=efivars)],
                                 capture_output=True, text=True, check=True).stdout
            self.assertEqual(Path(efivars, 'BootNext-' + hardware.EFI_GLOBAL).read_bytes(),
                             bytes([7, 0, 0, 0, 3, 0]))
            self.assertEqual(out.strip(), 'Boot0003')

    def test_after_a_reboot_nothing_runs_on_another_disk(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        boot, claim, down, ran = ['one'], ['RUN TOKEN'], [False], []

        class Rebooting(LocalMachine):
            def _run(self, command, timeout, user='root', input=None):
                if down[0]:
                    return subprocess.CompletedProcess([], 255, '', 'connection refused')
                ran.append(command)
                if command == 'cat /proc/sys/kernel/random/boot_id':
                    return subprocess.CompletedProcess([], 0, boot[0] + '\n', '')
                if command == f'cat {hardware.BUILD_MARK} >/dev/null && cat {hardware.RAN}/begun':
                    return subprocess.CompletedProcess([], 0 if claim[0] else 1, (claim[0] or '') + '\n', '')
                return subprocess.CompletedProcess([], 0, '', '')

            def reachable(self, timeout=15):
                return hardware.Machine.reachable(self, timeout)

        machine = Rebooting(temporary.name)
        machine.verified, machine.token = True, 'RUN TOKEN'
        machine.ssh = hardware.Machine.ssh.__get__(machine)
        machine.prepare_reboot()
        machine.ssh('true')
        self.assertIsNotNone(machine.boot_before, 'the same boot is not yet the next one')
        # While the machine is down, a command is not run, and fails as SSH's would.
        down[0] = True
        self.assertEqual(machine.ssh('echo while down', check=False).returncode, 255)
        with self.assertRaises(RuntimeError):
            machine.ssh('echo while down')
        down[0], boot[0] = False, 'two'
        machine.ssh('true')
        self.assertIsNone(machine.boot_before, "this run's own claim came back")
        self.assertNotIn('echo while down', ran)

        # Another lab disk, even one claimed by another run, is not this one.
        machine.prepare_reboot()
        boot[0], claim[0] = 'three', 'ANOTHER RUN'
        with self.assertRaisesRegex(hardware.WrongDisk, 'after a reboot'):
            machine.ssh('cat /proc/sys/kernel/random/boot_id', check=False)
        # The refusal stands: no wait swallows it, nothing more runs, and no
        # diagnostics read the other disk.
        self.assertNotIsInstance(hardware.WrongDisk('x'), RuntimeError)
        ran.clear()
        with self.assertRaises(hardware.WrongDisk):
            machine.ssh('sv restart crowbar-compositor')
        self.assertEqual(ran, [])
        self.assertFalse(machine.running())
        # Nor does the input driver or a capture connect to it, nor to a
        # rebooted machine that has not answered yet.
        with patch.object(hardware.subprocess, 'Popen') as popen, self.assertRaises(hardware.WrongDisk):
            hardware.Devices(machine, lambda: FOUR_K).key('a', True)
        popen.assert_not_called()
        with self.assertRaises(hardware.WrongDisk):
            hardware.Devices(machine, lambda: FOUR_K).screendump(Path(temporary.name) / 'x.png', 0)

    def test_nothing_connects_to_a_rebooted_machine_before_it_answers(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)

        class Down(LocalMachine):
            def _run(self, command, timeout, user='root', input=None):
                return subprocess.CompletedProcess([], 255, '', 'connection refused')

        machine = Down(temporary.name)
        machine.ssh = hardware.Machine.ssh.__get__(machine)
        machine.boot_before = 'the boot before'
        with patch.object(hardware.subprocess, 'Popen') as popen, self.assertRaises(RuntimeError):
            hardware.Devices(machine, lambda: FOUR_K).key('a', True)
        popen.assert_not_called()

    def test_a_display_plugged_in_mid_run_is_hidden_too(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        reply = {'reply': 'outputs', 'outputs': [{'name': 'DP-2', 'identity': 'ACM Other 99 SN0099'}]}
        machine = LocalMachine(temporary.name, responder=lambda c: (0, 'crowbar:x:1003:1003::/home/crowbar:/bin/sh'
                                                                  if c.startswith('getent') else json.dumps(reply)))
        session = desktop_session.DesktopSession(machine)
        self.addCleanup(session.close)
        session.displays({'op': 'outputs'})
        self.assertIn('ACM Other 99 SN0099', machine.hidden)
        # The reply that first names the display is logged only once it is hidden.
        session.close()
        written = ''.join(path.read_text(errors='replace') for path in Path(temporary.name).rglob('*')
                          if path.is_file())
        self.assertIn('the-display', written)
        self.assertNotIn('SN0099', written)

    def test_a_run_whose_reboot_wait_ended_early_reads_nothing_of_another_disk(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)

        class Elsewhere(LocalMachine):
            def _run(self, command, timeout, user='root', input=None):
                if command == 'cat /proc/sys/kernel/random/boot_id':
                    return subprocess.CompletedProcess([], 0, 'another boot\n', '')
                if command == 'true':
                    return subprocess.CompletedProcess([], 0, '', '')
                return subprocess.CompletedProcess([], 1, '', '')

        machine = Elsewhere(temporary.name)
        machine.ssh = hardware.Machine.ssh.__get__(machine)
        machine.verified, machine.token, machine.boot_before = True, 'RUN TOKEN', 'the boot before'
        self.assertFalse(hardware.Machine.running(machine))
        self.assertTrue(machine.wrong_disk)

    def test_a_wrong_disk_ends_a_wait_at_once(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        session = desktop_session.DesktopSession(LocalMachine(temporary.name, responder=lambda c: (1, '')))
        self.addCleanup(session.close)
        tries = []

        def probe():
            tries.append(1)
            raise hardware.WrongDisk('after a reboot')
        with self.assertRaises(hardware.WrongDisk):
            session.wait('the selected system boots', probe, timeout=30)
        self.assertEqual(len(tries), 1)

    def test_ssh_keeps_its_record_of_the_machine_outside_the_run(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        machine = LocalMachine(temporary.name)
        args = hardware.Machine.ssh_args(machine)
        self.assertIn(f'UserKnownHostsFile={machine.known_hosts}', args)
        self.assertNotIn(str(machine.work), str(machine.known_hosts))
        self.assertTrue(machine.known_hosts.parent.is_dir())
        machine.stop()
        self.assertFalse(machine.known_hosts.parent.exists())

    def test_nothing_plugs_a_display_into_real_hardware(self):
        with self.assertRaises(guest.Unsupported):
            self.machine().plug_monitor(1, 1024, 768)


class Naming(unittest.TestCase):
    def test_the_machine_is_named_at_run_time_and_its_run_records_no_name(self):
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaisesRegex(SystemExit, hardware.DESTINATION):
                hardware.Machine.create(directory, environment={})
            key = Path(directory) / 'key'
            key.write_text('')
            with patch.object(hardware.Machine, '_machine_names', lambda self: []):
                machine = hardware.Machine.create(Path(directory) / 'runs', environment={
                    hardware.DESTINATION: 'machine.example.org', hardware.KEY: str(key)})
            record = (machine.work / 'run.json').read_text()
            self.assertNotIn('example', record)
            self.assertEqual(json.loads(record)['target'], 'hardware')
            self.addCleanup(machine.stop)
            self.assertIn('root@machine.example.org', machine.ssh_args())
            # What SSH keeps of the machine names no host.
            self.assertIn('HashKnownHosts=yes', machine.ssh_args())


class HardwareSession(unittest.TestCase):
    """The session on a real machine: the same scenarios, on its display."""

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.locked = False
        self.clients = []
        self.shell_text = ''
        self.machine = LocalMachine(temporary.name, responder=self.responder)
        self.devices = Recorder()
        self.session = desktop_session.DesktopSession(self.machine, devices=self.devices)
        self.addCleanup(self.session.close)

    def responder(self, command):
        if '/run/crowbar-displays/socket' in command:
            return 0, json.dumps({'reply': 'outputs', 'outputs': [dict(FOUR_K[0], width=3840, height=2160,
                                                                       identity='ACM Monitor 27 SN0042')]})
        if 'control.sock' in command:
            return 0, json.dumps({'locked': self.locked, 'clients': self.clients})
        if command == 'cat /var/log/crowbar-shell.log':
            return (0, self.shell_text) if self.shell_text is not None else (1, '')
        if command.startswith('getent passwd'):
            return 0, 'crowbar:x:1003:1003::/home/crowbar:/bin/bash\n'
        return 1, ''

    def test_the_layout_is_in_logical_pixels(self):
        self.assertEqual(self.session.layout(), [dict(FOUR_K[0], identity='ACM Monitor 27 SN0042')])

    def test_a_fixed_point_and_a_found_one(self):
        self.session.click(680, 935)
        self.session.click_at(640, 360)
        self.assertEqual(self.devices.sent, [('pointer', 680 / 1280, 695 / 720), ('click',),
                                             ('pointer', 0.5, 0.5), ('click',)])

    def test_a_point_given_within_a_display_is_clicked_where_that_display_is(self):
        # Fulcrum's screenshot reply gives a window's place within its display.
        self.session.layout = lambda: [dict(FOUR_K[0], name='DP-1', x=0, y=0, width=1920, height=1080),
                                       dict(FOUR_K[0], name='DP-2', x=1920, y=0, width=1920, height=1080)]
        self.session.click_in('DP-2', 500, 400)
        self.assertEqual(self.devices.sent, [('pointer', 2420 / 3840, 400 / 1080), ('click',)])
        with self.assertRaises(RuntimeError):
            self.session.click_in('DP-9', 1, 1)

    def test_a_pixel_of_the_lab_canvas_is_read_where_it_lands(self):
        self.devices.picture = (3840, 2160)
        self.assertEqual(self.session.pixel('drawer', 1250, 700), (3750 % 256, 1380 % 256, 7))

    def test_each_displays_maker_model_and_serial_are_kept_out(self):
        self.session.layout()
        self.session.log('layout: {"ACM Monitor 27 SN0042": {"scale": 360}}')
        self.assertNotIn('SN0042', (self.machine.work / 'desktop.log').read_text())

    def test_the_failure_capture_is_skipped_while_the_display_may_show_the_machine(self):
        self.session.skip_captures = {'quick-settings': "Quick Settings may show the machine's network"}
        self.session.capture('01a-quick-settings-dark')
        self.session.diagnostics()
        self.assertFalse((self.machine.work / 'final-or-failure.png').exists())
        self.assertEqual(self.session.results[-1]['name'], 'capture final-or-failure')
        self.session.capture('01b-calendar-dark')
        self.session.diagnostics()
        self.assertTrue((self.machine.work / 'final-or-failure.png').exists())

    def failure_capture(self):
        self.session.skip_captures = {'quick-settings': "Quick Settings may show the machine's network"}
        self.session.diagnostics()
        return (self.machine.work / 'final-or-failure.png').exists()

    def test_a_failure_with_quick_settings_open_takes_no_capture_though_none_was_skipped_yet(self):
        # A wait that fails after Quick Settings opens, before its capture.
        self.shell_text = 'SHELL quick-settings open=true\nSHELL quick-settings open=false\n' \
                          'SHELL quick-settings open=true\n'
        self.assertFalse(self.failure_capture())
        self.assertEqual(self.session.results[-1]['name'], 'capture final-or-failure')

    def test_a_failure_with_studio_settings_open_takes_no_capture(self):
        # Its Network, Bluetooth, About, and Displays pages show the machine.
        self.clients = [{'class': 'com.crowbaros.StudioSettings', 'address': '0x40'}]
        self.assertFalse(self.failure_capture())

    def test_a_failure_whose_desktop_cannot_be_read_takes_no_capture(self):
        self.shell_text = None
        self.assertFalse(self.failure_capture())

    def test_a_failure_with_neither_open_takes_the_capture(self):
        self.shell_text = 'SHELL quick-settings open=true\nSHELL quick-settings open=false\n'
        self.clients = [{'class': 'foot', 'address': '0x40'}]
        self.assertTrue(self.failure_capture())

    def test_the_vm_takes_its_failure_capture_whatever_is_open(self):
        self.shell_text = 'SHELL quick-settings open=true\n'
        self.session.diagnostics()
        self.assertTrue((self.machine.work / 'final-or-failure.png').exists())

    def test_the_sound_page_which_names_the_machines_audio_devices_is_never_captured(self):
        self.session.skip_captures = dict(desktop_suite.SHOWS_THE_MACHINE)
        for name in ('05b-settings-sound-light', '06b-settings-sound-dark'):
            self.session.capture(name)
            self.assertFalse((self.machine.work / f'{name}.png').exists())
            self.assertEqual(self.session.results[-1]['name'], f'capture {name}')

    def test_a_capture_that_may_show_the_machine_is_skipped_and_never_taken(self):
        self.session.skip_captures = {'settings-network': "the Network page may show the machine's addresses"}
        self.session.capture('05a-settings-network-light')
        [row] = self.session.results
        self.assertEqual((row['name'], row['skipped']), ('capture 05a-settings-network-light', True))
        self.assertFalse((self.machine.work / '05a-settings-network-light.png').exists())
        self.session.capture('05b-settings-sound-light')
        self.assertTrue((self.machine.work / '05b-settings-sound-light.png').exists())

    def test_a_capture_the_locked_desktop_refuses_is_recorded_as_skipped(self):
        self.devices.refuse = True
        self.locked = True
        self.session.capture('00-locked-at-boot')
        [row] = self.session.results
        self.assertEqual((row['name'], row['passed'], row['skipped']), ('capture 00-locked-at-boot', None, True))
        self.assertIn('locked desktop gives no pixels', row['detail'])
        self.assertEqual(self.session.shots, {})
        # Unlocked, a refusal is a failure.
        self.locked = False
        with self.assertRaises(guest.CaptureRefused):
            self.session.capture('01-boot')

    def test_what_the_session_logs_and_saves_names_no_machine(self):
        self.session.log('ssh: connect to host machine.example.org (192.0.2.17) port 22')
        self.session.record('reach', False, 'from 192.0.2.17')
        self.session.save('identities.json', '{"env": ["SSH_CONNECTION=192.0.2.9 50000 192.0.2.17 22"]}')
        text = (self.machine.work / 'desktop.log').read_text() + (self.machine.work / 'identities.json').read_text()
        self.assertNotIn('example.org', text)
        self.assertNotIn('192.0.2', text)


class Recorder:
    """Devices that keep what they are sent; a capture is a picture whose
    pixel at x, y is (x, y, 7), each taken modulo 256."""

    def __init__(self):
        self.sent = []
        self.refuse = False
        self.picture = (4, 3)

    def pointer(self, x, y):
        self.sent.append(('pointer', x, y))

    def click(self):
        self.sent.append(('click',))

    def key(self, qcode, down):
        self.sent.append(('key', qcode, down))

    def button(self, name, down):
        self.sent.append(('button', name, down))

    def screendump(self, path, head):
        if self.refuse:
            raise guest.CaptureRefused('grim: failed to capture output')
        width, height = self.picture
        guest.write_png(path, width, height, b''.join(bytes((x % 256, y % 256, 7)) for y in range(height)
                                                      for x in range(width)))

    def close(self):
        pass


class HardwareRuns(unittest.TestCase):
    """`desktop_check.py --target hardware`, on a machine that is not there."""

    class Machine:
        kind = 'hardware'
        checkout, checkout_dirty = 'f' * 40, False

        def __init__(self, work, refuse=None):
            self.work = Path(work)
            self.refuse = refuse
            self.verified = self.touched = False
            self.revision, self.dirty, self.build = '', False, None

        def start(self):
            if self.refuse:
                raise self.refuse
            self.verified = self.touched = True
            self.revision, self.build = MARK['commit'], MARK

        def describe(self):
            return f"The machine's disk holds the lab build of {MARK['commit']}"

        def running(self):
            return self.verified

        def stop(self):
            pass

        def discard_disk(self):
            raise AssertionError('a real machine keeps its disk')

        def redact(self, text):
            return text.replace('machine.example.org', 'the-machine')

    def main(self, *arguments, refuse=None, checkout=MARK['commit'], diagnostics=True):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        machine = self.Machine(temporary.name, refuse)
        machine.checkout = checkout
        sessions = []
        calls = []

        def run(session, built, *name, skip):
            calls.append((built, name, skip))
            sessions.append(session)
            session.begin_scenario(name[0] if name else 'boot-lock')
            session.record('stub', True)

        with patch.object(hardware.Machine, 'create', return_value=machine), \
                patch.object(base, 'preflight', side_effect=AssertionError('nothing is built')), \
                patch.object(guest, 'build_base', side_effect=AssertionError('nothing is built')), \
                (patch.object(desktop_session.DesktopSession, 'diagnostics') if diagnostics
                 else contextlib.nullcontext()), \
                patch.object(desktop_check, 'run_suite', run), patch.object(desktop_check, 'run_alone', run), \
                patch('sys.argv', ['desktop_check.py', '--target', 'hardware', *arguments]), \
                contextlib.redirect_stdout(io.StringIO()):
            code = desktop_check.main()
        self.sessions = sessions
        return machine, code, calls, (machine.work / 'desktop.log').read_text()

    def test_the_suite_runs_on_the_lab_build_and_skips_what_only_the_vm_can_run(self):
        machine, code, calls, log = self.main()
        [(built, name, skip)] = calls
        self.assertEqual((built, name), (MARK['programs'], ()))
        self.assertEqual(skip, {n: r for n, r in desktop_suite.vm_only().items() if desktop_suite.BY_NAME[n].in_suite})
        self.assertIn('display-unplugged', skip)
        self.assertIn(f"The machine's disk holds the lab build of {MARK['commit']}", log)
        self.assertIn('Skipped on real hardware: display-unplugged: ', log)
        self.assertIn('write a fresh lab build to it before the next run', log)
        self.assertTrue((machine.work / 'results.json').exists())
        self.assertTrue((machine.work / 'shots.json').exists())
        card = json.loads((machine.work / 'scorecard.json').read_text())
        self.assertEqual((card['target']['kind'], card['commit'], card['evidence']), ('hardware', MARK['commit'], True))
        self.assertEqual(code, 0)
        # Checks of the VM's own devices, and captures that may show the
        # machine, are the target's to skip.
        self.assertEqual(self.sessions[0].skip_checks, desktop_suite.VM_DEVICES)
        self.assertEqual(self.sessions[0].skip_captures, desktop_suite.SHOWS_THE_MACHINE)

    def test_a_checkout_with_changes_scores_as_dirty(self):
        machine = self.Machine('/nonexistent')
        machine.checkout_dirty = True
        self.assertTrue(desktop_check.scorecard_of(self.sessions_for_card(), machine, None, True, 'hardware')['dirty'])

    def sessions_for_card(self):
        import test_desktop_check
        return test_desktop_check.SuiteSession(self)

    def test_results_are_written_whatever_the_diagnostics_meet(self):
        with patch.object(desktop_session.DesktopSession, 'diagnostics', side_effect=hardware.WrongDisk('rebooted')):
            machine, code, _, log = self.main(diagnostics=False)
        self.assertIn("Could not keep the diagnostics: WrongDisk('rebooted')", log)
        self.assertTrue((machine.work / 'results.json').exists())
        self.assertTrue((machine.work / 'scorecard.json').exists())

    def test_a_disk_built_from_another_commit_is_no_evidence(self):
        machine, code, _, log = self.main(checkout='f' * 40)
        self.assertIn(f"NOT EVIDENCE: the disk holds the build of {MARK['commit']}, and the scenarios come from "
                      + 'f' * 40, log)
        self.assertFalse((machine.work / 'results.json').exists())
        self.assertFalse(json.loads((machine.work / 'scorecard-not-evidence.json').read_text())['evidence'])

    def test_one_scenario_alone_skips_it_only_if_only_the_vm_can_run_it(self):
        _, _, calls, _ = self.main('--only', 'display-unplugged')
        self.assertEqual(calls[0][1:], (('display-unplugged',), {'display-unplugged': desktop_suite.vm_only()['display-unplugged']}))
        _, _, calls, _ = self.main('--only', 'snapshots')
        self.assertEqual(calls[0][2], {})

    def test_a_disk_that_is_not_a_lab_build_stops_the_run_before_any_check_and_says_why(self):
        reason = "the machine's disk is not a lab build: it has no stub Model"
        machine, code, calls, log = self.main(refuse=hardware.NotALabBuild(reason))
        self.assertEqual(calls, [])
        self.assertEqual(code, 1)
        self.assertIn(reason, log)
        self.assertIn('The run changed nothing on the machine.', log)
        self.assertNotIn('which this run changed', log)
        [row] = json.loads((machine.work / 'results.json').read_text())
        self.assertEqual((row['scenario'], row['passed']), (None, False))
        self.assertIn(reason, row['detail'])
        card = json.loads((machine.work / 'scorecard.json').read_text())
        self.assertEqual({s['result'] for s in card['scenarios'].values()}, {'not run'})

    def test_no_build_is_for_the_vm(self):
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            self.main('--no-build')


class VmOnly(unittest.TestCase):
    def test_each_vm_only_scenario_says_why(self):
        reasons = desktop_suite.vm_only()
        self.assertEqual(list(reasons), ['display-unplugged'])
        self.assertTrue(all(reasons.values()))

    def test_the_vm_skips_nothing(self):
        self.assertEqual(desktop_check.skips('vm', None), {})
        self.assertEqual(desktop_check.skips('vm', 'display-unplugged'), {})


if __name__ == '__main__':
    unittest.main()
