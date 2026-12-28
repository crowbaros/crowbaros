"""What Base keeps for an agent to see a failure: core dumps, the kernel's
records of a panic, and the desktop services' logs."""
import fcntl
import grp
import os
import shutil
from pathlib import Path
import shlex
import stat
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

if (here := str(Path(__file__).resolve().parent)) not in sys.path:
    sys.path.insert(0, here)

import boot_checks
import image
import rootfs
import void_base

HERE = Path(__file__).resolve().parent


def tool(directory, name, body):
    path = directory / name
    path.write_text('#!/bin/sh\n' + body)
    path.chmod(0o755)


def fake_install(directory, calls):
    """An `install -d` that records how it was called, and makes the
    directory with the mode asked for, whoever runs the test."""
    tool(directory, 'install', f'printf "install %s\\n" "$*" >> {calls}; mode=; '
                               'while [ $# -gt 1 ]; do case $1 in -m) mode=$2; shift ;; esac; shift; done; '
                               'mkdir -p "$1"; [ -z "$mode" ] || chmod "$mode" "$1"\n')


class KeepCore(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        self.cores = self.root / 'cores'
        self.tools = self.root / 'bin'
        self.tools.mkdir()
        self.calls = self.root / 'calls'
        tool(self.tools, 'logger', f'shift 3; printf "logger %s\\n" "$*" >> {self.calls}\n')
        fake_install(self.tools, self.calls)
        source = (HERE / 'system/keep-core').read_text()
        self.script = self.root / 'keep-core'
        self.script.write_text(source
                               .replace('CORES=/var/log/crowbar-cores', f'CORES={self.cores}')
                               .replace('LARGEST=536870912', 'LARGEST=16')
                               .replace('PATH=/usr/sbin', f'PATH={self.tools}:/usr/sbin'))

    def tearDown(self):
        self.temporary.cleanup()

    def start(self, pid=42, uid=1003, name='crowbaros-shell'):
        return ['sh', str(self.script), str(pid), str(uid), '6', '1765300000', *name.split(' ')]

    def dump(self, core, **kw):
        return subprocess.run(self.start(**kw), input=core, capture_output=True)

    def said(self):
        return self.calls.read_text().splitlines() if self.calls.exists() else []

    def kept(self):
        return sorted(p.name for p in self.cores.iterdir() if p.name != '.lock')

    def test_a_core_is_kept_whole_up_to_the_largest_for_root_alone(self):
        result = self.dump(b'\x7fELF' + b'x' * 40)
        self.assertEqual(result.returncode, 0, result.stderr)
        core = self.cores / 'core.crowbaros-shell.42.1765300000'
        self.assertEqual(core.read_bytes(), b'\x7fELF' + b'x' * 12)
        self.assertEqual(stat.S_IMODE(core.stat().st_mode), 0o600)
        self.assertEqual(self.said(), [
            f'install -d -o root -g socklog -m 0750 {self.cores}',
            f'logger crowbaros-shell (process 42, user 1003) dumped core on signal 6: {core}'])

    def test_a_name_never_leaves_the_directory(self):
        self.dump(b'core', name='../../etc/x y')
        self.assertEqual(self.kept(), ['core..._.._etc_x_y.42.1765300000'])

    def test_a_program_that_crashes_again_within_a_minute_leaves_no_second_core(self):
        self.dump(b'first', pid=1)
        result = self.dump(b'second', pid=2)
        self.assertEqual(result.returncode, 0)
        self.assertEqual(self.kept(), ['core.crowbaros-shell.1.1765300000'])
        self.assertIn('logger crowbaros-shell (process 2, user 1003) dumped core on signal 6; '
                      'not kept, as one of its cores is under a minute old', self.said())

    def test_only_the_five_newest_cores_are_kept(self):
        for n in range(7):
            self.dump(b'core', pid=n, name=f'program-{n}')
            os.utime(self.cores / f'core.program-{n}.{n}.1765300000', (1000 + n, 1000 + n))
        self.dump(b'core', pid=9, name='program-9')
        self.assertEqual(self.kept(),
                         [f'core.program-{n}.{n}.1765300000' for n in (3, 4, 5, 6)]
                         + ['core.program-9.9.1765300000'])

    def test_a_clock_behind_never_prunes_the_core_just_kept(self):
        future = time.time() + 86400
        for n in range(6):
            self.dump(b'core', pid=n, name=f'program-{n}')
            os.utime(self.cores / f'core.program-{n}.{n}.1765300000', (future + n, future + n))
        self.dump(b'core', pid=9, name='program-9')
        kept = self.kept()
        self.assertEqual(len(kept), 5)
        self.assertIn('core.program-9.9.1765300000', kept)

    def test_a_write_that_fails_leaves_nothing_behind(self):
        tool(self.tools, 'head', 'cat >/dev/null; exit 1\n')
        result = self.dump(b'core')
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.kept(), [])
        self.assertIn('logger crowbaros-shell (process 42, user 1003) dumped core on signal 6; '
                      'it could not be kept', self.said())

    def test_a_core_left_half_written_is_removed_by_the_next(self):
        self.cores.mkdir()
        (self.cores / 'core.gone.7.1765200000.part').write_bytes(b'half')
        self.dump(b'core')
        self.assertEqual(self.kept(), ['core.crowbaros-shell.42.1765300000'])

    def test_handlers_take_turns_so_the_limits_hold_when_programs_crash_together(self):
        self.cores.mkdir()
        with open(self.cores / '.lock', 'w') as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            waiting = subprocess.Popen(self.start(), stdin=subprocess.PIPE)
            waiting.stdin.write(b'core')
            waiting.stdin.close()
            with self.assertRaises(subprocess.TimeoutExpired):
                waiting.wait(timeout=0.5)
            self.assertEqual(self.kept(), [])
            fcntl.flock(lock, fcntl.LOCK_UN)
            self.assertEqual(waiting.wait(timeout=20), 0)
        self.assertEqual(self.kept(), ['core.crowbaros-shell.42.1765300000'])

    def test_the_kernel_hands_every_argument_the_handler_reads(self):
        settings = dict(line.split(' = ', 1) for line in (HERE / 'system/sysctl.conf').read_text().splitlines())
        handler, *arguments = settings['kernel.core_pattern'].split()
        self.assertEqual(handler, '|/usr/local/sbin/crowbar-keep-core')
        self.assertEqual(arguments, ['%P', '%u', '%s', '%t', '%e'])
        self.assertEqual(settings['fs.suid_dumpable'], '2')
        self.assertEqual(settings['kernel.panic'], '10')
        self.assertNotIn('kernel.core_pipe_limit', settings)

    def test_every_group_may_open_an_icmp_echo_socket(self):
        settings = dict(line.split(' = ', 1) for line in (HERE / 'system/sysctl.conf').read_text().splitlines())
        self.assertEqual(settings['net.ipv4.ping_group_range'], '0 2147483647')


class KeepPanicRecords(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        self.pstore = self.root / 'pstore'
        self.pstore.mkdir()
        self.records = self.root / 'records'
        self.tools = self.root / 'bin'
        self.tools.mkdir()
        tool(self.tools, 'mountpoint', 'exit 0\n')
        tool(self.tools, 'findmnt', 'echo /.crowbar-store/log\n')
        self.calls = self.root / 'calls'
        fake_install(self.tools, self.calls)
        self.group = grp.getgrgid(os.getgid()).gr_name
        source = (HERE / 'system/keep-panic-records').read_text()
        self.script = self.root / 'keep-panic-records'
        self.script.write_text(source
                               .replace('PSTORE=/sys/fs/pstore', f'PSTORE={self.pstore}')
                               .replace('RECORDS=/var/log/crowbar-pstore', f'RECORDS={self.records}')
                               .replace('READERS=socklog', f'READERS={self.group}'))

    def tearDown(self):
        self.temporary.cleanup()

    def keep(self):
        env = dict(os.environ, PATH=f'{self.tools}{os.pathsep}{os.environ["PATH"]}')
        return subprocess.run(['sh', str(self.script)], env=env, text=True, capture_output=True)

    def test_a_boot_after_no_panic_keeps_nothing(self):
        result = self.keep()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(self.records.exists())

    def test_the_records_move_to_the_log_readable_by_the_logs_group(self):
        (self.pstore / 'dmesg-efi_pstore-1').write_text('Panic#1 Part1\nKernel panic - not syncing\n')
        (self.pstore / 'dmesg-efi_pstore-2').write_text('Panic#1 Part2\n')
        for record in self.pstore.iterdir():
            record.chmod(0o440)
        result = self.keep()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(list(self.pstore.iterdir()), [])
        [kept] = self.records.iterdir()
        self.assertRegex(kept.name, r'^\d{8}T\d{6}Z$')
        self.assertEqual(sorted(p.name for p in kept.iterdir()), ['dmesg-efi_pstore-1', 'dmesg-efi_pstore-2'])
        self.assertIn('Kernel panic', (kept / 'dmesg-efi_pstore-1').read_text())
        self.assertIn(f'install -d -o root -g {self.group} -m 2750 {self.records}',
                      self.calls.read_text().splitlines())
        self.assertEqual(stat.S_IMODE(kept.stat().st_mode) & 0o777, 0o750)
        self.assertEqual({stat.S_IMODE(p.stat().st_mode) for p in kept.iterdir()}, {0o640})
        self.assertEqual({p.stat().st_gid for p in [kept, *kept.iterdir()]}, {os.getgid()})
        self.assertIn(f'Kept 2 record(s) of the last panic in {kept}', result.stdout)

    def test_a_panic_kept_in_the_same_second_as_another_frees_nothing_and_overwrites_nothing(self):
        tool(self.tools, 'date', 'echo 20261210T031352Z\n')
        earlier = self.records / '20261210T031352Z'
        earlier.mkdir(parents=True)
        (earlier / 'dmesg-efi_pstore-1').write_text('the earlier panic\n')
        (self.pstore / 'dmesg-efi_pstore-1').write_text('Panic#1 Part1\n')
        result = self.keep()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual([p.name for p in self.pstore.iterdir()], ['dmesg-efi_pstore-1'])
        self.assertEqual([p.name for p in earlier.iterdir()], ['dmesg-efi_pstore-1'])
        self.assertEqual((earlier / 'dmesg-efi_pstore-1').read_text(), 'the earlier panic\n')

    def test_a_copy_that_fails_leaves_the_records_where_they_were_and_nothing_half_kept(self):
        tool(self.tools, 'cp', 'exit 1\n')
        (self.pstore / 'dmesg-efi_pstore-1').write_text('Panic#1 Part1\n')
        result = self.keep()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual([p.name for p in self.pstore.iterdir()], ['dmesg-efi_pstore-1'])
        self.assertEqual(list(self.records.iterdir()), [])

    def test_records_stay_in_the_firmware_until_the_disk_holds_them(self):
        tool(self.tools, 'sync', 'exit 1\n')
        (self.pstore / 'dmesg-efi_pstore-1').write_text('Panic#1 Part1\n')
        result = self.keep()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual([p.name for p in self.pstore.iterdir()], ['dmesg-efi_pstore-1'])

    def test_records_stay_in_the_firmware_while_var_log_is_not_the_stores(self):
        tool(self.tools, 'findmnt', 'echo /\n')
        (self.pstore / 'dmesg-efi_pstore-1').write_text('Panic#1 Part1\n')
        result = self.keep()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual([p.name for p in self.pstore.iterdir()], ['dmesg-efi_pstore-1'])
        [kept] = self.records.iterdir()
        self.assertEqual([p.name for p in kept.iterdir()], ['dmesg-efi_pstore-1'])
        self.assertIn('left them in the firmware too', result.stdout)

    def test_a_copy_cut_short_by_a_power_loss_is_cleared_by_the_next_boot(self):
        (self.records / '20261201T000000Z.part').mkdir(parents=True)
        (self.records / '20261201T000000Z.part' / 'dmesg-efi_pstore-1').write_text('half\n')
        (self.pstore / 'dmesg-efi_pstore-1').write_text('Panic#1 Part1\n')
        self.keep()
        self.assertFalse([p for p in self.records.iterdir() if p.name.endswith('.part')])

    def test_a_clock_behind_never_prunes_the_panic_just_kept(self):
        tool(self.tools, 'date', 'echo 19700101T000000Z\n')
        self.records.mkdir()
        for n in range(25):
            (self.records / f'2026010{n // 10}T0000{n % 10:02d}Z').mkdir()
        (self.pstore / 'dmesg-efi_pstore-1').write_text('Panic#1 Part1\n')
        self.keep()
        kept = sorted(p.name for p in self.records.iterdir())
        self.assertEqual(len(kept), 20)
        self.assertIn('19700101T000000Z', kept)
        self.assertEqual((self.records / '19700101T000000Z' / 'dmesg-efi_pstore-1').read_text(), 'Panic#1 Part1\n')

    def test_only_the_twenty_newest_panics_are_kept(self):
        self.records.mkdir()
        for n in range(25):
            (self.records / f'2026010{n // 10}T0000{n % 10:02d}Z').mkdir()
        (self.pstore / 'dmesg-efi_pstore-1').write_text('Panic#1 Part1\n')
        self.keep()
        kept = sorted(p.name for p in self.records.iterdir())
        self.assertEqual(len(kept), 20)
        self.assertNotIn('20260100T000000Z', kept)
        self.assertIn('20260102T000004Z', kept)

    def test_the_boot_runs_it_after_void_saves_the_boots_kernel_messages(self):
        hook = (HERE / 'system/98-crowbar-diagnostics.sh').read_text()
        self.assertIn('/usr/local/sbin/crowbar-keep-panic-records || msg_warn', hook)
        self.assertIn('chgrp socklog /var/log/dmesg.log && chmod 0640 /var/log/dmesg.log', hook)
        self.assertIn('chgrp socklog /var/log/crowbar-cores && chmod 0750 /var/log/crowbar-cores', hook)
        self.assertGreater('98-crowbar-diagnostics.sh', '97-dmesg.sh')
        self.assertIn('efi_pstore.pstore_disable=0', rootfs.CFG['kernel_args'])


class LogMounts(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        self.store = self.root / 'store'
        self.store.mkdir()
        self.log = self.root / 'var-log'
        (self.log / 'socklog').mkdir(parents=True)
        (self.log / 'socklog' / 'config').write_text('factory\n')
        self.tools = self.root / 'bin'
        self.tools.mkdir()
        self.calls = self.root / 'calls'
        tool(self.tools, 'btrfs', f'printf "btrfs %s\\n" "$*" >> {self.calls}; '
                                  'case $2 in create) mkdir "$3" ;; delete) rm -rf "$3" ;; esac\n')
        tool(self.tools, 'mount', f'printf "mount %s\\n" "$*" >> {self.calls}\n')
        tool(self.tools, 'mountpoint', 'exit 1\n')
        tool(self.tools, 'sync', 'exit 0\n')
        tool(self.tools, 'stat', 'echo 256\n')
        self.script = self.root / 'log-mounts'
        self.script.write_text((HERE / 'system/log-mounts').read_text()
                               .replace('store=/run/crowbar-storage/top/.crowbar-store', f'store={self.store}')
                               .replace('/var/log', str(self.log)))

    def tearDown(self):
        self.temporary.cleanup()

    def mount(self):
        env = dict(os.environ, PATH=f'{self.tools}{os.pathsep}{os.environ["PATH"]}')
        result = subprocess.run(['sh', str(self.script)], env=env, text=True, capture_output=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        calls = self.calls.read_text().splitlines()
        self.calls.unlink()
        return calls

    def test_the_first_boot_seeds_the_store_from_the_system_and_binds_it(self):
        self.assertEqual(self.mount(), [f'btrfs subvolume create {self.store}/log.new',
                                        f'mount --bind {self.store}/log {self.log}'])
        self.assertEqual((self.store / 'log' / 'socklog' / 'config').read_text(), 'factory\n')
        self.assertFalse((self.store / 'log.new').exists())

    def test_a_later_boot_of_any_system_binds_the_same_logs_and_copies_nothing(self):
        self.mount()
        (self.store / 'log' / 'crowbar-pstore').mkdir()
        (self.log / 'socklog' / 'config').write_text('a snapshot\n')
        self.assertEqual(self.mount(), [f'mount --bind {self.store}/log {self.log}'])
        self.assertEqual((self.store / 'log' / 'socklog' / 'config').read_text(), 'factory\n')
        self.assertTrue((self.store / 'log' / 'crowbar-pstore').is_dir())

    def test_a_seed_cut_short_is_made_again(self):
        (self.store / 'log.new').mkdir()
        (self.store / 'log.new' / 'half').write_text('')
        self.assertEqual(self.mount(), [f'btrfs subvolume delete {self.store}/log.new',
                                        f'btrfs subvolume create {self.store}/log.new',
                                        f'mount --bind {self.store}/log {self.log}'])
        self.assertFalse((self.store / 'log' / 'half').exists())

    def test_it_runs_after_the_store_is_mounted_and_before_anything_writes_a_log(self):
        hook = (HERE / 'system/04-crowbar-store-logs.sh').read_text()
        self.assertIn('/usr/local/sbin/crowbar-log-mounts || msg_warn', hook)
        order = sorted(['04-crowbar-snapshots.sh', '04-crowbar-store-logs.sh', '05-misc.sh',
                        '97-dmesg.sh', '98-crowbar-diagnostics.sh'])
        self.assertEqual(order[:2], ['04-crowbar-snapshots.sh', '04-crowbar-store-logs.sh'])
        image_sh = ((HERE / 'host/image.sh').read_text() + '\n'
                    + (HERE / 'host/install-desktop.sh').read_text())
        self.assertIn('install_bin 755 "$REPO_ROOT/base/system/log-mounts" '
                      '"$R/usr/local/sbin/crowbar-log-mounts"', image_sh)
        self.assertIn('install -m 644 "$REPO_ROOT/base/system/04-crowbar-store-logs.sh" '
                      '"$R/etc/runit/core-services/04-crowbar-store-logs.sh"', image_sh)


class AppsRun(unittest.TestCase):
    """The apps' service links the apps' output to its own, runsv's log pipe,
    and stays running as the person; stopping it removes the link."""

    def test_the_link_names_the_services_own_output_and_the_service_waits_as_the_person(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            tools = root / 'bin'
            tools.mkdir()
            calls = root / 'calls'
            tool(tools, 'getent', '[ "$1 $2" = "passwd 1003" ] && echo "jim:x:1003:1003::/home/jim:/bin/bash"\n')
            tool(tools, 'chpst', f'printf "chpst %s\\n" "$*" >> {calls}\n')
            tool(tools, 'id', 'case "$1 $2" in "-Gn jim") echo "jim wheel socklog" ;; "-gn jim") echo jim ;; esac\n')
            for name in ('chgrp', 'chmod'):
                tool(tools, name, f'printf "{name} %s\\n" "$*" >> {calls}\n')
            run = (HERE / 'desktop/apps-run').read_text().replace('/run/', f'{root}/')
            result = subprocess.run(['sh', '-c', run + '\n'], text=True, capture_output=True,
                                    env=dict(os.environ, PATH=f'{tools}{os.pathsep}{os.environ["PATH"]}'))
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            link = root / 'crowbar-apps-output'
            output = os.readlink(link)
            self.assertRegex(output, r'^/proc/\d+/fd/1$')
            self.assertEqual(calls.read_text(), f'chgrp jim {output}\nchmod 0620 {output}\n'
                                                'chpst -u jim:jim:wheel:socklog sleep infinity\n')

            finish = (HERE / 'desktop/apps-finish').read_text().replace('/run/', f'{root}/')
            subprocess.run(['sh', '-c', finish], check=True)
            self.assertFalse(os.path.lexists(link))

    def test_the_persons_group_may_write_to_the_pipe_and_no_one_else_may_read_it(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            tools = root / 'bin'
            tools.mkdir()
            group = grp.getgrgid(os.getgid()).gr_name
            tool(tools, 'getent', '[ "$1 $2" = "passwd 1003" ] && echo "jim:x:1003:1003::/home/jim:/bin/bash"\n')
            tool(tools, 'id', f'case "$1" in -gn) echo {group} ;; -Gn) echo {group} ;; esac\n')
            tool(tools, 'chpst', f'seen=$(stat -L -c "%a %g" {root}/crowbar-apps-output)\n'
                                 f'echo "$seen" > {root}/seen\n')
            run = (HERE / 'desktop/apps-run').read_text().replace('/run/', f'{root}/')
            read, write = os.pipe()
            try:
                subprocess.run(['sh', '-c', run + '\n'], stdout=write, check=True,
                               env=dict(os.environ, PATH=f'{tools}{os.pathsep}{os.environ["PATH"]}'))
            finally:
                os.close(write)
                os.close(read)
            self.assertEqual((root / 'seen').read_text().split(), ['620', str(os.getgid())])


class LogRun(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        self.logs = self.root / 'log'
        self.logs.mkdir()
        self.tools = self.root / 'bin'
        self.tools.mkdir()
        self.calls = self.root / 'calls'
        fake_install(self.tools, self.calls)
        tool(self.tools, 'svlogd', f'printf "svlogd %s\\n" "$*" >> {self.calls}\n')
        tool(self.tools, 'getent', '[ "$1 $2" = "passwd 1003" ] && echo "jim:x:1003:1003::/home/jim:/bin/bash"\n')
        tool(self.tools, 'id', '[ "$1 $2" = "-gn jim" ] && echo jim\n')
        self.script = self.root / 'log-run'
        self.script.write_text((HERE / 'desktop/log-run').read_text().replace('/var/log/', f'{self.logs}/')
                               .replace('/usr/local/bin/', f'{self.tools}/'))

    def tearDown(self):
        self.temporary.cleanup()

    def start(self, service):
        log = self.root / 'sv' / service / 'log'
        log.mkdir(parents=True)
        env = dict(os.environ, PATH=f'{self.tools}{os.pathsep}{os.environ["PATH"]}')
        result = subprocess.run(['sh', str(self.script)], cwd=log, env=env, text=True, capture_output=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        calls = self.calls.read_text().splitlines()
        self.calls.unlink()
        return calls

    def test_each_service_logs_to_a_directory_of_its_own_that_only_its_readers_read(self):
        for service, readers in (('crowbar-shell', 'socklog'), ('crowbar-compositor', 'socklog'),
                                 ('crowbar-lever', 'jim'), ('crowbar-remote', 'jim'), ('crowbar-pipewire', 'jim'), ('crowbar-apps', 'jim'),
                                 ('crowbar-transfer', 'jim'), ('crowbar-recorder', 'jim'), ('crowbar-vendor-updates', 'jim'),
                                 ('crowbar-zone-suggestions', 'jim'),
                                 ('crowbar-root-helper', 'root')):
            directory = self.logs / service
            self.assertEqual(self.start(service), [
                f'install -d -o root -g {readers} -m 2750 {directory}',
                f'svlogd -tt {directory}'], service)
            self.assertEqual((directory / 'config').read_text(),
                             f'{boot_checks.LOG_SIZE}\n{boot_checks.LOG_FILES}\n'
                             f'{boot_checks.LOG_FILES_ON_A_FULL_DISK}\n')

    def test_the_logger_runs_behind_the_limit_on_floods_where_base_has_it(self):
        directory = self.logs / 'crowbar-shell'
        self.assertEqual(self.start('crowbar-shell')[1:], [f'svlogd -tt {directory}'])
        tool(self.tools, 'crowbar-log-limit', f'printf "limit %s\\n" "$*" >> {self.calls}\n')
        self.assertEqual(self.start('crowbar-lever')[1:], [
            f'limit {self.logs / "crowbar-lever"}'])

    def test_every_desktop_service_has_it_and_sends_its_errors_there(self):
        image_sh = ((HERE / 'host/image.sh').read_text() + '\n'
                    + (HERE / 'host/install-desktop.sh').read_text())
        self.assertIn('install -D -m 755 "$DESKTOP/log-run" "$R/etc/sv/crowbar-$service/log/run"', image_sh)
        services = image_sh.split('for service in ', 1)[1].split('; do', 1)[0].split()
        self.assertEqual(sorted(services), sorted(boot_checks.LOGGED_SERVICES))
        for service in services:
            run = (HERE / f'desktop/{service}-run').read_text()
            self.assertNotIn('/var/log/crowbar-' + service, run, service)
            self.assertIn('\nexec 2>&1\n', run, service)

    def test_the_compositor_writes_to_its_log_service_from_its_own_terminal(self):
        run = (HERE / 'desktop/compositor-run').read_text()
        self.assertIn("  >&3 2>&3 3>&-' 3>&1\n", run)
        self.assertTrue(run.split('exec openvt', 1)[1].rstrip().endswith("3>&1"))


class Installed(unittest.TestCase):
    def test_the_image_installs_the_handler_the_hook_and_the_settings(self):
        image_sh = ((HERE / 'host/image.sh').read_text() + '\n'
                    + (HERE / 'host/install-desktop.sh').read_text())
        for line in (
                'install_bin 755 "$REPO_ROOT/base/system/keep-core" "$R/usr/local/sbin/crowbar-keep-core"',
                'install_bin 755 "$REPO_ROOT/base/system/keep-panic-records" '
                '"$R/usr/local/sbin/crowbar-keep-panic-records"',
                'install -m 644 "$REPO_ROOT/base/system/98-crowbar-diagnostics.sh" '
                '"$R/etc/runit/core-services/98-crowbar-diagnostics.sh"',
                'install -D -m 644 "$REPO_ROOT/base/system/sysctl.conf" "$R/etc/sysctl.d/30-crowbaros.conf"'):
            self.assertIn(line, image_sh)

    def test_base_ships_the_debugging_tools(self):
        self.assertTrue({'strace', 'gdb', 'lsof', 'pciutils', 'usbutils', 'perf'} <= set(rootfs.CFG['packages']))


class Checks(unittest.TestCase):
    def setUp(self):
        self.checks = {name: ok for name, _, ok, *_ in boot_checks.CHECKS + boot_checks.AFTER_A_PANIC}

    def test_logs_outside_snapshots(self):
        ok = self.checks['the logs, cores, and panic records are kept outside system snapshots']
        good = ('fsroot /.crowbar-store/log\ninode 256\nrunning yes\n'
                'snapshot /run/crowbar-storage/top/.crowbar-store/snapshots/ssh-check-1/\nin-snapshot no\n')
        self.assertTrue(ok(good))
        self.assertFalse(ok(good.replace('fsroot /.crowbar-store/log', 'fsroot /')))
        self.assertFalse(ok(good.replace('in-snapshot no', 'in-snapshot yes')))
        self.assertFalse(ok(good.replace('snapshot /run/crowbar-storage/top/.crowbar-store/snapshots/ssh-check-1/',
                                         'snapshot ')))
        self.assertFalse(ok(good.replace('running yes\n', '')))

    def test_debugging_tools(self):
        ok = self.checks['Base has its debugging tools']
        every = ''.join(f'found {c}\n' for c in boot_checks.DEBUGGING_TOOLS)
        self.assertTrue(ok(every))
        self.assertFalse(ok(every.replace('found perf\n', '')))

    def test_common_commands(self):
        ok = self.checks['Base has the commands people expect on Linux']
        every = ''.join(f'found {c} /usr/bin/{c}\n' for c in boot_checks.COMMON_COMMANDS)
        self.assertTrue(ok(every))
        self.assertFalse(ok(every.replace('found clear /usr/bin/clear\n', '')))
        self.assertFalse(ok(every.replace('found time /usr/bin/time', 'found time time')))

    def test_the_common_commands_check_finds_each_as_a_program_under_bash(self):
        command = next(c[1] for c in boot_checks.CHECKS if c[0] == 'Base has the commands people expect on Linux')
        ok = self.checks['Base has the commands people expect on Linux']
        with tempfile.TemporaryDirectory() as bin_dir:
            for name in boot_checks.COMMON_COMMANDS:
                program = Path(bin_dir, name)
                program.write_text('#!/bin/sh\n')
                program.chmod(0o755)

            def run():
                return subprocess.run([shutil.which('bash'), '-c', command], env={'PATH': bin_dir},
                                      capture_output=True, text=True, check=True).stdout

            self.assertTrue(ok(run()))
            Path(bin_dir, 'clear').chmod(0o644)
            self.assertFalse(ok(run()))
            Path(bin_dir, 'clear').chmod(0o755)
            Path(bin_dir, 'time').unlink()
            self.assertFalse(ok(run()))

    def test_the_person_pings(self):
        ok = self.checks['the person pings without root']
        self.assertEqual(next(c[3] for c in boot_checks.CHECKS if c[0] == 'the person pings without root'), 'person')
        self.assertTrue(ok('ping-rc 0\n'))
        self.assertFalse(ok('ping-rc 2\n'))
        self.assertFalse(ok(''))

    LOGS = (''.join(f'reads {s}\nsvlogd {s}\nlimit {s}\n' for s in boot_checks.LOGGED_SERVICES if s != 'root-helper')
            + 'denied root-helper\nsvlogd root-helper\nlimit root-helper\nconfig s4194304 n10 N1\n'
            'first 2026-12-09_21:04:05.12345 INFO crowbar_compositor: session locked by=start\n'
            'apps 1\ndmesg 0\nold \n')

    def test_logs(self):
        ok = self.checks["svlogd keeps the desktop's logs, and the person reads all but the root helper's"]
        self.assertTrue(ok(self.LOGS))
        self.assertFalse(ok(self.LOGS.replace('denied root-helper', 'reads root-helper')))
        self.assertFalse(ok(self.LOGS.replace('reads lever\n', 'denied lever\n')))
        self.assertFalse(ok(self.LOGS.replace('svlogd shell\n', '')))
        self.assertFalse(ok(self.LOGS.replace('limit shell\n', '')))
        self.assertFalse(ok(self.LOGS.replace('first 2026-12-09_21:04:05.12345 ', 'first ')))
        self.assertFalse(ok(self.LOGS.replace('config s4194304 n10 N1', 'config s4194304 n10')))
        self.assertFalse(ok(self.LOGS.replace('dmesg 0', 'dmesg 1')))
        self.assertFalse(ok(self.LOGS.replace('apps 1', 'apps 0')))
        self.assertFalse(ok(self.LOGS.replace('reads apps\n', 'denied apps\n')))
        self.assertFalse(ok(self.LOGS.replace('old \n', 'old /var/log/crowbar-shell.log\n')))

    CORES = ('person-pid 812\nperson-core /var/log/crowbar-cores/core.sleep.812.1765300000\n'
             'person-owner root root 600\nperson-core-is ELF\nperson-reads no\nperson-lists 1\n'
             'service-pid 640\nservice-core /var/log/crowbar-cores/core.crowbar-ctrl-al.640.1765300001\n'
             'service-owner root root 600\nservice-again 3021\nlogged 2\n')

    def test_cores(self):
        ok = self.checks['a crash leaves a core dump only root reads']
        self.assertTrue(ok(self.CORES))
        self.assertFalse(ok(self.CORES.replace('person-reads no', 'person-reads yes')))
        self.assertFalse(ok(self.CORES.replace('person-lists 1', 'person-lists 0')))
        self.assertFalse(ok(self.CORES.replace('person-core-is ELF', 'person-core-is ')))
        self.assertFalse(ok(self.CORES.replace('service-owner root root 600', 'service-owner root root 644')))
        self.assertFalse(ok(self.CORES.replace('person-owner root root 600',
                                               f"person-owner root {image.LAB_ACCOUNT['name']} 640")))
        self.assertFalse(ok(self.CORES.replace('core.sleep.812.', 'core.sleep.813.')))
        self.assertFalse(ok(self.CORES.replace('service-core /var/log/crowbar-cores/core.crowbar-ctrl-al.640.1765300001',
                                               'service-core ')))
        self.assertFalse(ok(self.CORES.replace('logged 2', 'logged 1')))
        self.assertFalse(ok(self.CORES.replace('service-again 3021', 'service-again 640')))
        self.assertFalse(ok(self.CORES.replace('service-again 3021', 'service-again ')))

    COPY = ('core core.sleep.812.1765300000\nno-terminal-rc 4\nasked 1\nrc 0\n'
            'said This act as root takes your password:\n'
            'said Copy a core dump\n'
            "said Programs running as you can read the copy, the Agent among them. A core holds what its "
            "program held: one of the shell, Fulcrum, the unlock helper, or the root helper may hold your password, "
            "and one of Lever, a harness, or the keyring's daemon values from the keyring.\n"
            'said Core: core.sleep.812.1765300000\nsaid Program: sleep\n'
            'said Size: 380.0 KiB (389120 bytes)\n'
            'said Copy to: /home/crowbar/.cache/crowbaros/cores/core.sleep.812.1765300000\n'
            'said Password for crowbar:\n'
            'said Copied core.sleep.812.1765300000, which sleep dumped, to '
            '/home/crowbar/.cache/crowbaros/cores/core.sleep.812.1765300000 (389120 bytes).\n'
            f"copy {image.LAB_ACCOUNT['name']} 600\nbytes 389120\nparts 0\n"
            f"folder {image.LAB_ACCOUNT['name']} 700\nis ELF\n")

    def test_the_person_takes_a_core(self):
        ok = self.checks['over SSH, the person takes a core with their password at the terminal']
        self.assertTrue(ok(self.COPY))
        self.assertFalse(ok(self.COPY.replace('no-terminal-rc 4', 'no-terminal-rc 0')))
        self.assertFalse(ok(self.COPY.replace('rc 0\n', 'rc 1\n')))
        self.assertFalse(ok(self.COPY.replace("said Programs running as you", "said Programs running as root")))
        self.assertFalse(ok(self.COPY.replace('said Program: sleep\n', '')))
        self.assertFalse(ok(self.COPY.replace('said Copy a core dump\n', 'said action: diagnostics core\n')))
        self.assertFalse(ok(self.COPY.replace('said Core: core.sleep.812.1765300000\n', '')))
        self.assertFalse(ok(self.COPY.replace(f"copy {image.LAB_ACCOUNT['name']} 600", f"copy {image.LAB_ACCOUNT['name']} 644")))
        self.assertFalse(ok(self.COPY.replace(f"folder {image.LAB_ACCOUNT['name']} 700", 'folder root 755')))
        self.assertFalse(ok(self.COPY.replace('is ELF', 'is ')))
        self.assertFalse(ok(self.COPY.replace('bytes 389120', 'bytes 4096')))
        self.assertFalse(ok(self.COPY.replace('parts 0', 'parts 1')))
        users = {name: user for name, user, *_ in boot_checks.boot_checks()}
        self.assertEqual(users['over SSH, the person takes a core with their password at the terminal'],
                         image.LAB_ACCOUNT['name'])
        names = [name for name, *_ in boot_checks.CHECKS]
        self.assertLess(names.index('a crash leaves a core dump only root reads'),
                        names.index('over SSH, the person takes a core with their password at the terminal'))

    def test_panic(self):
        root = self.checks["the boot after a kernel panic keeps the panic's records"]
        person = self.checks["the person reads the kernel panic's last messages"]
        self.assertTrue(root('kept 1\nmessage 1\npstore 0\nfirmware 0\npanic 10\n'))
        self.assertFalse(root('kept 1\nmessage 1\npstore 0\nfirmware 15\npanic 10\n'))
        self.assertFalse(root('kept 1\nmessage 0\npstore 0\nfirmware 0\npanic 10\n'))
        self.assertFalse(root('kept 1\nmessage 1\npstore 3\nfirmware 0\npanic 10\n'))
        self.assertFalse(root('kept 0\nmessage 1\npstore 0\nfirmware 0\npanic 10\n'))
        self.assertFalse(root('kept 1\nmessage 1\npstore 0\nfirmware 0\npanic 0\n'))
        self.assertTrue(person('message 1\n'))
        self.assertFalse(person('message 0\n'))
        users = {name: user for name, user, *_ in boot_checks.checks_after_a_panic()}
        self.assertEqual(users["the person reads the kernel panic's last messages"], image.LAB_ACCOUNT['name'])
        self.assertIn(shlex.quote(boot_checks.PANIC_MESSAGE),
                      dict((n, c) for n, _, c, _ in boot_checks.checks_after_a_panic())[
                          "the person reads the kernel panic's last messages"])


class CheckForcesAPanic(unittest.TestCase):
    def run_check(self, came_back, without_murmuration=False):
        ran = []

        def fake_run(checks, lines):
            ran.append([name for name, *_ in checks])
            lines.append(f'ran {len(checks)}')
            return 0

        with tempfile.TemporaryDirectory() as work, patch.dict(os.environ, CROWBAR_CAPACITY='off'), \
                patch.object(void_base, 'WORK', Path(work)), \
                patch.object(void_base.image, 'preflight', lambda **_kw: None), \
                patch.object(void_base.image, 'build', lambda **_kw: None), \
                patch.object(void_base, 'boot', lambda **_kw: 1.0), \
                patch.object(void_base, 'sha256', lambda _p: 'f' * 64), \
                patch.object(void_base, 'run_checks', fake_run), \
                patch.object(void_base, 'installed_packages', lambda: ['xbps-0.60.4_1 XBPS']), \
                patch.object(void_base, 'panic_and_come_back', lambda: came_back), \
                patch.object(void_base, 'stop', lambda: None), \
                patch.object(void_base, 'serial_text', lambda: ''), \
                patch('builtins.print'):
            try:
                void_base.check(without_murmuration=without_murmuration)
                error = None
            except SystemExit as exit_:
                error = exit_
            log = next(Path(work).glob('boot-*.log')).read_text()
        return ran, error, log

    def test_the_checks_after_a_panic_run_once_the_guest_is_back(self):
        for omit in (False, True):
            with self.subTest(without_murmuration=omit):
                ran, error, log = self.run_check(42.0, without_murmuration=omit)
                before = boot_checks.boot_checks()
                after = boot_checks.checks_after_a_panic()
                if not omit:
                    before.extend(boot_checks.murmuration_checks())
                    after.extend(boot_checks.murmuration_after_restart())
                self.assertIsNone(error)
                self.assertEqual(ran, [[n for n, *_ in before], [n for n, *_ in after]])
                self.assertIn('PASS: the guest comes back from a kernel panic, to a login prompt in 42.0s', log)
                total = len(before) + 1 + len(after)
                self.assertIn(f'{total} of {total} checks passed', log)

    def test_the_log_ends_with_the_packages_the_guest_has(self):
        _, _, log = self.run_check(42.0)
        self.assertTrue(log.endswith('--- installed packages ---\nxbps-0.60.4_1 XBPS'), log[-200:])

    def test_a_package_list_that_fails_says_why(self):
        def failing(command, timeout=60):
            self.assertEqual(command, 'xbps-query -l')
            return subprocess.CompletedProcess([], 1, '', 'no pkgdb\n')

        with patch.object(void_base, 'ssh', failing):
            self.assertEqual(void_base.installed_packages(),
                             ['(xbps-query -l failed with status 1: no pkgdb)'])
        listed = subprocess.CompletedProcess([], 0, 'ii a-1_1 A\nii b-2_1 B\n', '')
        with patch.object(void_base, 'ssh', lambda command, timeout=60: listed):
            self.assertEqual(void_base.installed_packages(), ['ii a-1_1 A', 'ii b-2_1 B'])

        def slow(command, timeout=60):
            raise subprocess.TimeoutExpired(command, timeout)

        with patch.object(void_base, 'ssh', slow):
            self.assertEqual(void_base.installed_packages(), ['(xbps-query -l did not finish in 60s)'])

        def garbled(command, timeout=60):
            raise UnicodeDecodeError('utf-8', b'\xff', 0, 1, 'invalid start byte')

        with patch.object(void_base, 'ssh', garbled):
            self.assertTrue(void_base.installed_packages()[0].startswith('(xbps-query -l could not run: '))

    def test_the_packages_are_listed_before_the_panic_even_when_the_guest_does_not_come_back(self):
        for came_back in (42.0, None):
            calls = []
            with tempfile.TemporaryDirectory() as work, patch.dict(os.environ, CROWBAR_CAPACITY='off'), \
                    patch.object(void_base, 'WORK', Path(work)), \
                    patch.object(void_base.image, 'preflight', lambda **_kw: None), \
                    patch.object(void_base.image, 'build', lambda **_kw: None), \
                    patch.object(void_base, 'boot', lambda **_kw: 1.0), \
                    patch.object(void_base, 'sha256', lambda _p: 'f' * 64), \
                    patch.object(void_base, 'run_checks', lambda checks, lines: calls.append('checks') or 0), \
                    patch.object(void_base, 'installed_packages', lambda: calls.append('packages') or ['p-1_1']), \
                    patch.object(void_base, 'panic_and_come_back', lambda: calls.append('panic') or came_back), \
                    patch.object(void_base, 'stop', lambda: None), \
                    patch.object(void_base, 'serial_text', lambda: ''), \
                    patch('builtins.print') as printed:
                try:
                    void_base.check()
                except SystemExit:
                    pass
                log = next(Path(work).glob('boot-*.log')).read_text()
            self.assertEqual(calls[:3], ['checks', 'packages', 'panic'])
            self.assertTrue(log.endswith('--- installed packages ---\np-1_1'))
            shown = ' '.join(str(call) for call in printed.call_args_list)
            self.assertNotIn('installed packages', shown)

    def test_a_guest_that_does_not_come_back_fails_the_check(self):
        ran, error, log = self.run_check(None)
        self.assertIsNotNone(error)
        self.assertEqual(len(ran), 1)
        self.assertIn('FAIL: the guest comes back from a kernel panic', log)
        before = len(boot_checks.CHECKS) + len(boot_checks.murmuration_checks())
        after = len(boot_checks.AFTER_A_PANIC) + len(boot_checks.murmuration_after_restart())
        self.assertIn(f'{before} of {before + 1 + after} checks passed', log)

    def test_the_panic_is_forced_and_the_old_connections_closed_before_waiting(self):
        calls = []
        serial = ['crowbaros login:\n']

        def fake_ssh(command, timeout=60, user='root'):
            calls.append(('ssh', command))
            serial[0] += 'Kernel panic\ncrowbaros login:\n'
            raise subprocess.TimeoutExpired(command, timeout)

        with patch.object(void_base, 'ssh', fake_ssh), \
                patch.object(void_base, 'serial_text', lambda: serial[0]), \
                patch.object(void_base.vm, 'close_ssh_controls', lambda _d: calls.append(('close',))), \
                patch.object(void_base, 'running', lambda: True), \
                patch.object(void_base, 'ssh_up', lambda: True):
            came_back = void_base.panic_and_come_back()
        self.assertIsNotNone(came_back)
        self.assertEqual(calls, [('ssh', boot_checks.PANIC), ('close',)])

    def test_a_guest_that_never_reaches_a_login_prompt_again_did_not_come_back(self):
        with patch.object(void_base, 'ssh', lambda *_a, **_kw: None), \
                patch.object(void_base, 'serial_text', lambda: 'crowbaros login:\nKernel panic\n'), \
                patch.object(void_base.vm, 'close_ssh_controls', lambda _d: None), \
                patch.object(void_base, 'running', lambda: False), \
                patch('builtins.print'):
            self.assertIsNone(void_base.panic_and_come_back())


if __name__ == '__main__':
    unittest.main()
