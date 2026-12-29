"""Releasing a finished run's disk: only a verified, unused, named disk goes."""
from contextlib import redirect_stdout
import errno
import fcntl
import io
import json
import os
import signal
import subprocess
import sys
import unittest
from unittest.mock import patch

import disks
import guest
import test_guest

HOLD_OPEN = "import sys, time; held = open(*sys.argv[1:]) if len(sys.argv) > 1 else None; print('up', flush=True); time.sleep(60)"


class DiskFixture(test_guest.GuestFixture):
    def setUp(self):
        super().setUp()
        self.enterContext(patch.object(guest, 'ROOT', self.root))

    def process(self, *arguments, **options):
        child = subprocess.Popen([sys.executable, '-c', HOLD_OPEN, *map(str, arguments)],
                                 stdout=subprocess.PIPE, **options)
        self.addCleanup(child.stdout.close)
        self.addCleanup(child.wait)
        self.addCleanup(child.kill)
        self.assertEqual(child.stdout.readline(), b'up\n')
        return child

    def started(self, kind='void-desktop-checks'):
        """A run whose guest is a stand-in process that inherits what QEMU would."""
        vm = guest.Guest.create(self.root / '.lab' / kind, 'crowbaros-check')
        self.addCleanup(vm.close)
        guests = []

        def boot(*arguments, pass_fds=()):
            guests.append(self.process(pass_fds=pass_fds))
            vm.pidfile.write_text(f'{guests[0].pid}\n')

        with patch.object(self.base, 'run', boot):
            vm.start()
        return vm, guests[0]

    def finished(self, kind='void-desktop-checks'):
        vm, qemu = self.started(kind)
        qemu.kill()
        qemu.wait()
        vm.close()
        for name in ('desktop.log', 'results.json', 'serial.log', 'capture.png'):
            (vm.work / name).write_text(name)
        return vm

    def name(self, vm):
        return f'{vm.work.parent.name}/{vm.work.name}'

    def cli(self, *arguments):
        out = io.StringIO()
        with redirect_stdout(out):
            code = disks.main([str(argument) for argument in arguments])
        return code, out.getvalue()

    def files(self):
        return {str(path.relative_to(self.root)): (path.lstat().st_ino, path.lstat().st_mtime_ns, path.lstat().st_size)
                for path in self.root.rglob('*')
                if path.name != guest.LOCK_NAME and not path.is_dir()}

    def assert_kept(self, vm, reason):
        before = self.files()
        code, said = self.cli('release', '--delete', self.name(vm))
        self.assertEqual(code, 1, said)
        self.assertIn(reason, said)
        self.assertEqual(self.files(), before)


class Release(DiskFixture):
    def test_only_the_named_disk_goes_for_every_check_and_a_repeat_is_harmless(self):
        for kind in disks.FOLDERS:
            with self.subTest(kind=kind):
                vm, other = self.finished(kind), self.finished(kind)
                before = self.files()
                code, said = self.cli('release', self.name(vm))
                self.assertEqual((code, self.files()), (0, before))
                self.assertIn('Nothing was deleted', said)
                code, said = self.cli('release', '--delete', self.name(vm))
                self.assertEqual(code, 0, said)
                gone = {str(vm.disk.relative_to(self.root))}
                self.assertEqual(self.files(), {path: info for path, info in before.items() if path not in gone})
                self.assertTrue(other.disk.exists())
                code, said = self.cli('release', '--delete', self.name(vm))
                self.assertEqual(code, 0, said)
                self.assertIn('nothing to do, it has no disk', said)

    def test_a_running_guest_keeps_its_disk_after_its_check_was_killed(self):
        vm, qemu = self.started()
        self.assert_kept(vm, 'still going')
        vm.close()
        vm.pidfile.unlink()
        self.assert_kept(vm, 'still going')
        qemu.kill()
        qemu.wait()
        self.assertEqual(self.cli('release', '--delete', self.name(vm))[0], 0)

    def test_a_check_that_is_still_writing_its_results_keeps_its_disk(self):
        vm, qemu = self.started()
        qemu.kill()
        qemu.wait()
        vm.pidfile.unlink()
        self.assert_kept(vm, 'still going')

    def test_a_guest_cannot_start_while_its_disk_is_released(self):
        vm = self.finished()
        with disks.claim(self.name(vm)), patch.object(guest, 'LOCK_SECONDS', 0), \
                patch.object(self.base, 'run') as booted, self.assertRaisesRegex(RuntimeError, 'run.lock'):
            vm.start()
        booted.assert_not_called()
        self.assertIsNone(vm.lock)
        self.assertTrue(vm.disk.exists())

    def test_a_process_the_pid_file_names_keeps_the_disk(self):
        vm = self.finished()
        for text, reason in ((str(os.getpid()), 'is alive'), ('', 'pid file'), ('-1', 'pid file'),
                             ('9' * 40, 'pid file')):
            with self.subTest(text=text):
                vm.pidfile.write_text(text)
                self.assert_kept(vm, reason)

    def test_a_disk_another_program_has_open_is_kept(self):
        for mode in ('r+b', 'rb'):
            with self.subTest(mode=mode):
                vm = self.finished()
                self.process(vm.disk, mode)
                self.assert_kept(vm, 'another program has its disk open')

    def test_a_held_disk_is_kept_until_the_hold_ends(self):
        vm = self.finished()
        self.assertEqual(self.cli('hold', self.name(vm))[0], 0)
        self.assertEqual(self.cli('hold', self.name(vm))[0], 0)
        self.assert_kept(vm, 'on hold')
        self.assertIn('on hold', self.cli()[1])
        self.assertEqual(self.cli('unhold', self.name(vm))[0], 0)
        self.assertEqual(self.cli('release', '--delete', self.name(vm))[0], 0)
        self.assertFalse(vm.disk.exists())

    def test_a_link_as_the_hold_counts_as_a_hold(self):
        vm = self.finished()
        (vm.work / disks.HOLD).symlink_to('nowhere')
        self.assert_kept(vm, 'on hold')
        self.assertEqual(self.cli('hold', self.name(vm))[0], 0)

    def test_an_error_for_one_run_keeps_it_and_the_next_still_goes(self):
        first, second = self.finished(), self.finished()
        before, unlink, failed = self.files(), os.unlink, []

        def fail_once(*arguments, **options):
            if not failed:
                failed.append(arguments)
                raise PermissionError(errno.EPERM, 'Operation not permitted')
            unlink(*arguments, **options)

        with patch.object(disks.os, 'unlink', fail_once):
            code, said = self.cli('release', '--delete', self.name(first), self.name(second))
        self.assertEqual(code, 1, said)
        self.assertIn(f'{self.name(first)}: kept, [Errno 1] Operation not permitted', said)
        self.assertIn(f'{self.name(second)}: deleted its disk', said)
        del before[str(second.disk.relative_to(self.root))]
        self.assertEqual(self.files(), before)

    def test_an_unknown_change_in_free_space_does_not_stop_the_next_release(self):
        first, second = self.finished(), self.finished()
        measured = iter([10, OSError(errno.ENOENT, 'No such file or directory'), 10, 30])
        with patch.object(disks, 'free_space', side_effect=measured):
            code, said = self.cli('release', '--delete', self.name(first), self.name(second))
        self.assertEqual(code, 0, said)
        self.assertIn('The change in free space is unknown: No such file or directory', said)
        self.assertIn(f'{self.name(second)}: deleted its disk', said)

    def test_a_hold_that_cannot_be_removed_does_not_stop_the_next_unhold(self):
        first, second = self.finished(), self.finished()
        (first.work / disks.HOLD).mkdir()
        self.assertEqual(self.cli('hold', self.name(second))[0], 0)
        code, said = self.cli('unhold', self.name(first), self.name(second))
        self.assertEqual(code, 1, said)
        self.assertIn(f'{self.name(first)}: kept, ', said)
        self.assertIn(f'{self.name(second)}: no longer on hold', said)

    def test_free_space_is_measured_and_is_not_the_apparent_size(self):
        vm = self.finished()
        with patch.object(disks, 'free_space', side_effect=[5 << 30, (5 << 30) + (1 << 28)]):
            said = self.cli('release', '--delete', self.name(vm))[1]
        self.assertIn('1.00 GiB apparent, 0.00 GiB allocated', said)
        self.assertIn('Free space changed by +0.25 GiB', said)


class StoppedRelease(DiskFixture):
    def stopped(self):
        """A finished run whose release was killed between its rename and its unlink."""
        vm = self.finished()
        code = ('import os, signal, sys; from pathlib import Path; import guest, disks; '
                'guest.ROOT = Path(sys.argv[1]); guest.void_base.BASE_DISK = Path(sys.argv[2]); '
                'disks.os.unlink = lambda *a, **k: os.kill(os.getpid(), signal.SIGKILL); '
                'disks.main(["release", "--delete", sys.argv[3]])')
        child = subprocess.run([sys.executable, '-c', code, self.root, self.base.BASE_DISK, self.name(vm)],
                               cwd=os.path.dirname(disks.__file__), capture_output=True)
        self.assertEqual(child.returncode, -signal.SIGKILL, child.stderr)
        self.assertFalse(vm.disk.exists())
        aside, = vm.work.glob('disk.raw.*')
        return vm, aside

    def test_a_release_that_was_killed_is_listed_and_a_second_one_finishes_it(self):
        vm, aside = self.stopped()
        before = self.files()
        self.assertIn(f'can go  {self.name(vm)}', self.cli()[1])
        self.assertEqual(self.cli('release', self.name(vm))[0], 0)
        self.assertEqual(self.files(), before)
        self.assertEqual(self.cli('release', '--delete', self.name(vm))[0], 0)
        del before[str(aside.relative_to(self.root))]
        self.assertEqual(self.files(), before)

    def test_what_a_killed_release_left_goes_only_after_the_same_checks(self):
        def hold(vm, aside):
            (vm.work / disks.HOLD).touch()

        def second_name(vm, aside):
            os.link(aside, self.root / 'elsewhere.raw')

        def replaced(vm, aside):
            spare = aside.with_name('spare')
            spare.write_bytes(b'the person put this here')
            spare.replace(aside)

        def another_disk(vm, aside):
            vm.disk.write_bytes(b'the person put this here')

        def in_use(vm, aside):
            self.process(aside, 'rb')

        for change, reason in ((hold, 'on hold'), (second_name, 'another name'), (another_disk, 'both'),
                               (replaced, 'does not say this run made'), (in_use, 'has its disk open')):
            with self.subTest(change=change.__name__):
                vm, aside = self.stopped()
                change(vm, aside)
                self.assert_kept(vm, reason)
                self.assertIn(f'kept    {self.name(vm)}: ', self.cli()[1])

    def test_what_takes_its_place_after_the_claim_stays_where_it_is(self):
        def replace(aside):
            spare = aside.with_name('spare')
            spare.write_bytes(b'the person put this here')
            spare.replace(aside)

        for swap in (replace, os.unlink):
            with self.subTest(swap=swap.__name__):
                (vm, aside), after = self.stopped(), []

                def free_space(_):
                    swap(aside)
                    after.append(self.files())
                    return 0

                with patch.object(disks, 'free_space', free_space):
                    code, said = self.cli('release', '--delete', self.name(vm))
                self.assertEqual((code, self.files()), (1, after[0]))
                self.assertIn('its disk was replaced', said)


class ReplacedDuringRelease(DiskFixture):
    def place(self, vm, content=b'the person put this here'):
        spare = vm.disk.with_name('spare')
        spare.write_bytes(content)
        spare.replace(vm.disk)

    def test_a_file_put_there_after_the_last_look_survives(self):
        vm, samestat = self.finished(), os.path.samestat

        def look(*pair):
            same = samestat(*pair)
            self.place(vm)
            return same

        with patch.object(disks.os.path, 'samestat', look):
            self.cli('release', '--delete', self.name(vm))
        self.assertEqual(vm.disk.read_bytes(), b'the person put this here')

    def test_what_took_the_disks_place_after_the_claim_is_put_back(self):
        def file(vm):
            self.place(vm)

        def link(vm):
            vm.disk.unlink()
            vm.disk.symlink_to(self.base.BASE_DISK)

        def folder(vm):
            vm.disk.unlink()
            vm.disk.mkdir()
            (vm.disk / 'kept').write_text('kept')

        def nothing(vm):
            vm.disk.unlink()

        for swap in (file, link, folder, nothing):
            with self.subTest(swap=swap.__name__):
                vm, after = self.finished(), []

                def free_space(_):
                    swap(vm)
                    after.append(self.files())
                    return 0

                with patch.object(disks, 'free_space', free_space):
                    code, said = self.cli('release', '--delete', self.name(vm))
                self.assertEqual((code, self.files()), (1, after[0]))
                self.assertIn('its disk was replaced', said)

    def test_a_file_that_has_the_name_a_release_uses_survives(self):
        vm = self.finished()
        other = vm.disk.with_name(disks.ASIDE)
        with patch.object(disks, 'free_space', side_effect=lambda _: other.write_bytes(b'the person put this here')):
            code, said = self.cli('release', '--delete', self.name(vm))
        self.assertEqual((code, vm.disk.exists(), other.read_bytes()), (1, True, b'the person put this here'), said)

    def test_two_files_put_there_in_turn_both_survive(self):
        vm, samestat = self.finished(), os.path.samestat

        def look(*pair):
            same = samestat(*pair)
            self.place(vm, b'second')
            return same

        with patch.object(disks, 'free_space', side_effect=lambda _: self.place(vm, b'first')), \
                patch.object(disks.os.path, 'samestat', look):
            code, said = self.cli('release', '--delete', self.name(vm))
        self.assertEqual((code, vm.disk.read_bytes()), (1, b'second'))
        aside, = vm.work.glob('disk.raw.*')
        self.assertEqual(aside.read_bytes(), b'first')
        self.assertIn(aside.name, said)


class Ownership(DiskFixture):
    def change(self, vm, **facts):
        record = json.loads((vm.work / 'run.json').read_text())
        record.update(facts)
        (vm.work / 'run.json').write_text(json.dumps({key: value for key, value in record.items() if value is not None}))

    def test_a_record_that_does_not_own_the_disk_keeps_it(self):
        inode = self.finished().disk.stat().st_ino
        cases = {
            'another folder': {'workspace': str(self.root)}, 'another image': {'image': '/dev/sda'},
            'did not say': {'disk': None}, 'other inode': {'disk': {'name': 'disk.raw', 'inode': inode}},
            'other name': {'disk': {'name': '../base.raw', 'inode': inode}}, 'not an object': {'disk': 'disk.raw'},
        }
        for case, facts in cases.items():
            with self.subTest(case=case):
                vm = self.finished()
                self.change(vm, **facts)
                self.assert_kept(vm, 'its record')

    def test_the_record_is_read_once_the_lock_is_held(self):
        flock = fcntl.flock

        def locked(vm, **facts):
            def lock(*arguments):
                flock(*arguments)
                self.change(vm, **facts)
            return patch.object(disks.fcntl, 'flock', lock)

        vm = self.finished()
        with locked(vm, workspace=str(self.root)):
            code, said = self.cli('release', '--delete', self.name(vm))
        self.assertEqual((code, vm.disk.exists()), (1, True), said)
        self.assertIn('another folder', said)
        with locked(vm, workspace=str(vm.work)):
            code, said = self.cli('release', '--delete', self.name(vm))
        self.assertEqual((code, vm.disk.exists()), (0, False), said)

    def test_a_malformed_or_missing_record_keeps_the_disk(self):
        for text in ('', '{', '[]', 'null', '[' * 60000, ' ' * (disks.SMALL_FILE + 1), '\udcff'):
            with self.subTest(text=text[:5]):
                vm = self.finished()
                (vm.work / 'run.json').write_text(text, errors='surrogateescape')
                self.assert_kept(vm, 'cannot be read' if len(text) <= disks.SMALL_FILE else 'too large')
        vm = self.finished()
        (vm.work / 'run.json').unlink()
        self.assert_kept(vm, 'run.json cannot be opened')

    def test_a_missing_lock_keeps_the_disk(self):
        vm = self.finished()
        (vm.work / guest.LOCK_NAME).unlink()
        self.assert_kept(vm, 'run.lock cannot be opened')

    def test_a_disk_that_is_a_link_or_has_another_name_or_was_replaced_is_kept(self):
        elsewhere = self.root / 'elsewhere.raw'

        def link(disk):
            disk.rename(elsewhere)
            disk.symlink_to(elsewhere)

        def second_name(disk):
            os.link(disk, elsewhere)

        def base_image(disk):
            disk.unlink()
            os.link(self.base.BASE_DISK, disk)

        def replaced(disk):
            spare = disk.with_name('spare')
            spare.write_bytes(b'the person put this here')
            spare.replace(disk)

        def folder(disk):
            disk.unlink()
            disk.mkdir()

        def pipe(disk):
            disk.unlink()
            os.mkfifo(disk)

        for swap, reason in ((link, 'is a link'), (second_name, 'another name'), (base_image, 'another name'),
                             (replaced, 'does not say this run made'),
                             (folder, 'not a regular file'), (pipe, 'not a regular file')):
            with self.subTest(swap=swap.__name__):
                vm = self.finished()
                elsewhere.unlink(missing_ok=True)
                swap(vm.disk)
                self.assert_kept(vm, reason)

    def test_a_linked_folder_record_or_lock_keeps_the_disk(self):
        vm, real = self.finished(), self.root / 'real'
        vm.work.rename(real)
        vm.work.symlink_to(real)
        self.assert_kept(vm, 'is a link')
        for name in ('run.json', guest.LOCK_NAME, 'qemu.pid'):
            with self.subTest(name=name):
                vm = self.finished()
                (vm.work / name).rename(self.root / name)
                (vm.work / name).symlink_to(self.root / name)
                self.assert_kept(vm, f'{name} is a link')
        vm = self.finished('void-claude-checks')
        vm.work.parent.rename(self.root / 'moved')
        vm.work.parent.symlink_to(self.root / 'moved')
        self.assert_kept(vm, 'is a link')

    def test_a_copied_run_folder_does_not_own_its_disk(self):
        vm = self.finished()
        copy = vm.work.with_name('20260101T000000-copied00')
        subprocess.run(['cp', '-r', '--sparse=always', vm.work, copy], check=True)
        before = self.files()
        code, said = self.cli('release', '--delete', f'void-desktop-checks/{copy.name}')
        self.assertEqual((code, self.files()), (1, before))
        self.assertIn('another folder', said)

    def test_only_the_name_of_a_run_is_taken(self):
        vm = self.finished()
        run = self.name(vm)
        for name in (vm.work, vm.disk, f'{run}/', f'{run}\n', f'{run}/disk.raw', f'./{run}', f'../.lab/{run}',
                     f'void-desktop-checks/../{run}', 'void-desktop-checks/..', 'void-desktop-checks', '../base',
                     'base/base.raw', '', '.', '*', f'{run}\0'):
            with self.subTest(name=name):
                before = self.files()
                code, said = self.cli('release', '--delete', name)
                self.assertEqual((code, self.files()), (1, before))
                self.assertIn('not the name of a lab run', said)

    def test_the_list_says_why_each_disk_stays_and_changes_nothing(self):
        free, active, plain = self.finished(), self.started()[0], self.finished('void-launch-timing')
        plain.disk.unlink()
        stray = self.root / '.lab/void-desktop-checks/notes'
        stray.mkdir()
        (stray / 'disk.raw').write_bytes(b'a disk nobody recorded')
        before = self.files()
        code, said = self.cli()
        self.assertEqual((code, self.files()), (0, before))
        self.assertIn(f'can go  {self.name(free)}', said)
        self.assertIn(f'kept    {self.name(active)}: the run or its guest is still going', said)
        self.assertIn('kept    void-desktop-checks/notes: it is not the name of a lab run', said)
        self.assertIn('1 more runs have no disk', said)


class RecordedDisk(DiskFixture):
    def test_a_run_stopped_while_its_disk_was_copied_can_release_it(self):
        vm = guest.Guest.create(self.root / '.lab/void-desktop-checks', 'crowbaros-check')
        with patch.object(guest.base_vm, 'prepare_disk', side_effect=KeyboardInterrupt), \
                self.assertRaises(KeyboardInterrupt):
            vm.start()
        vm.close()
        self.assertTrue(vm.disk.exists())
        self.assertEqual(self.cli('release', '--delete', self.name(vm))[0], 0)
        self.assertFalse(vm.disk.exists())

    def test_the_copy_of_the_image_is_the_file_the_record_names(self):
        vm = self.finished()
        self.assertEqual(json.loads((vm.work / 'run.json').read_text())['disk'],
                         {'name': 'disk.raw', 'inode': vm.disk.stat().st_ino})
        with vm.disk.open('rb') as stream:
            self.assertEqual(stream.read(14), b'the Base image')


if __name__ == '__main__':
    unittest.main()
