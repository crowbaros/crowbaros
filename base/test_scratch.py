"""Scratch space: what is refused, what is passed over, and what is cleaned up."""
from contextlib import redirect_stderr
import errno
import io
import os
from pathlib import Path
import stat
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import scratch

NEED = 4096


class Fixture(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix='t', dir='/tmp')
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.fake('is_memory_backed', return_value=False)

    def fake(self, name, **kwargs):
        patcher = patch.object(scratch, name, **kwargs)
        self.addCleanup(patcher.stop)
        return patcher.start()

    def fake_os(self, name, **kwargs):
        patcher = patch.object(scratch.os, name, **kwargs)
        self.addCleanup(patcher.stop)
        return patcher.start()

    def folder(self, name):
        path = self.root / name
        path.mkdir(mode=0o700)
        return path

    def use(self, folder, need=NEED, **kwargs):
        return scratch.scratch(need, environ={'CROWBAR_SCRATCH': str(folder)}, **kwargs)

    def refusal(self, folder, **kwargs):
        with self.assertRaises(scratch.ScratchError) as caught, self.use(folder, **kwargs):
            self.fail('the folder was accepted')
        message = str(caught.exception)
        self.assertIn('CROWBAR_SCRATCH', message)
        self.assertNotIn(str(self.root), message)
        return message


class Accepts(Fixture):
    def test_a_private_empty_folder_is_yielded_and_removed(self):
        with self.use(self.root) as run:
            self.assertEqual(run.parent, self.root)
            self.assertTrue(run.name.startswith('cb-'))
            self.assertEqual(stat.S_IMODE(run.stat().st_mode), 0o700)
            self.assertEqual(list(run.iterdir()), [])
            (run / 'nested').mkdir()
        self.assertEqual(list(self.root.iterdir()), [])

    def test_concurrent_runs_have_separate_folders(self):
        with self.use(self.root) as first:
            with self.use(self.root) as second:
                self.assertNotEqual(first, second)
            self.assertTrue(first.is_dir())
            self.assertFalse(second.exists())

    def test_an_interrupted_or_failed_run_removes_only_its_folder(self):
        other = self.folder('other')
        for error in (KeyboardInterrupt, ValueError):
            with self.subTest(error=error), self.assertRaises(error):
                with self.use(self.root) as run:
                    (run / 'file').write_text('data')
                    raise error
            self.assertEqual(list(self.root.iterdir()), [other])

    def test_a_filesystem_without_an_inode_limit_is_accepted(self):
        self.fake_os('statvfs', return_value=SimpleNamespace(
            f_bavail=1000, f_frsize=4096, f_files=0, f_favail=0))
        with self.use(self.root) as run:
            self.assertTrue(run.is_dir())

    def test_only_tmpdir_moves_for_the_run(self):
        before = {'TMPDIR': '/tmp', 'XDG_RUNTIME_DIR': '/run/user/1', 'HOME': '/home/person'}
        after = scratch.run_environment(self.root, before)
        self.assertEqual(after, {**before, 'TMPDIR': str(self.root)})
        self.assertEqual(before['TMPDIR'], '/tmp')


class Refuses(Fixture):
    def tearDown(self):
        self.assertEqual(list(self.root.rglob('cb-*')), [])

    def test_a_path_short_in_characters_and_long_in_bytes(self):
        folder = self.folder('\u754c' * 10)
        self.assertLessEqual(len(str(folder / 'cb-xxxxxxxx')), scratch.FOLDER_BYTES)
        self.assertIn('too long', self.refusal(folder))

    def test_a_relative_path(self):
        self.assertIn('not absolute', self.refusal('relative'))

    def test_a_missing_folder(self):
        self.assertIn('No such file', self.refusal(self.root / 'none'))

    @unittest.skipIf(os.getuid() == 0, 'root can write anywhere')
    def test_an_unwritable_folder(self):
        folder = self.folder('ro')
        folder.chmod(0o500)
        self.assertIn('Permission denied', self.refusal(folder))

    def test_too_little_space_or_too_few_inodes(self):
        for blocks, inodes, reason in ((0, 5000, 'too little space'), (1000, 10, 'too few inodes')):
            with self.subTest(reason=reason):
                self.fake_os('statvfs', return_value=SimpleNamespace(
                    f_bavail=blocks, f_frsize=4096, f_files=9000, f_favail=inodes))
                self.assertIn(reason, self.refusal(self.root))

    def test_space_or_quota_that_runs_out_while_reserving(self):
        for code, reason in ((errno.ENOSPC, 'ran out of space'), (errno.EDQUOT, 'quota')):
            with self.subTest(reason=reason):
                self.fake_os('posix_fallocate', side_effect=OSError(code, os.strerror(code)))
                self.assertIn(reason, self.refusal(self.root))

    @unittest.skipIf(os.getuid() == 0, 'links root owns are trusted')
    def test_a_link_root_does_not_own(self):
        self.folder('real')
        (self.root / 'link').symlink_to(self.root / 'real')
        self.assertIn('link', self.refusal(self.root / 'link'))

    def test_a_shared_parent_without_the_sticky_bit(self):
        shared = self.folder('shared')
        inner = shared / 'in'
        inner.mkdir(mode=0o700)
        shared.chmod(0o777)
        self.assertIn('sticky', self.refusal(inner))
        shared.chmod(0o1777)
        with self.use(inner) as run:
            self.assertTrue(run.is_dir())

    def test_a_folder_where_sockets_fail(self):
        with patch.object(scratch.socket, 'socket', side_effect=OSError(errno.EPERM, 'refused')):
            self.assertIn('socket', self.refusal(self.root))

    def test_a_folder_where_sqlite_fails(self):
        with patch.object(scratch.sqlite3, 'connect', side_effect=scratch.sqlite3.OperationalError('locked')):
            self.assertIn('SQLite', self.refusal(self.root))


class Memory(Fixture):
    def setUp(self):
        super().setUp()
        self.fake('is_memory_backed', return_value=True)
        self.reserve = self.fake_os('posix_fallocate')

    def test_memory_is_limited_to_half_of_what_is_available(self):
        self.assertIn('memory', self.refusal(self.root, memory_available=lambda: 2 * NEED - 1))
        for available in (2 * NEED, None):
            with self.subTest(available=available):
                with self.use(self.root, memory_available=lambda: available) as run:
                    self.assertTrue(run.is_dir())
        self.reserve.assert_not_called()


class Mounts(unittest.TestCase):
    def test_the_longest_mount_decides_and_escapes_are_decoded(self):
        with tempfile.TemporaryDirectory() as folder:
            table = Path(folder) / 'mountinfo'
            table.write_text('1 0 0:1 / / rw - ext4 /dev/a rw\n'
                             '2 1 0:2 / /tmp rw shared:1 - tmpfs tmpfs rw\n'
                             '3 1 0:3 / /a\\040b rw - ramfs none rw\n'
                             '4 2 0:4 / /tmp/disk rw - ext4 /dev/b rw\n')
            for path, expected in (('/var/tmp', False), ('/tmp/x', True), ('/tmpx', False),
                                   ('/a b/c', True), ('/tmp/disk/x', False)):
                with self.subTest(path=path):
                    self.assertEqual(scratch.is_memory_backed(path, table), expected)

    def test_an_unreadable_table_counts_as_a_disk(self):
        self.assertFalse(scratch.is_memory_backed('/tmp', '/nonexistent/mountinfo'))


class Choice(Fixture):
    def test_a_setting_never_falls_back(self):
        good = self.folder('good')
        for environ in ({'CROWBAR_SCRATCH': '/nonexistent', 'TMPDIR': str(good)},
                        {'TMPDIR': '/nonexistent'}):
            with self.subTest(environ=environ), self.assertRaises(scratch.ScratchError) as caught:
                with scratch.scratch(NEED, environ=environ, candidates=(good,)):
                    self.fail('another folder was used')
            self.assertIn(next(iter(environ)), str(caught.exception))
        self.assertEqual(list(good.iterdir()), [])

    def test_the_default_falls_through_with_a_reason(self):
        good, errors = self.folder('good'), io.StringIO()
        with redirect_stderr(errors):
            with scratch.scratch(NEED, environ={}, candidates=(self.root / 'none', good)) as run:
                self.assertEqual(run.parent, good)
        self.assertEqual(len(errors.getvalue().splitlines()), 1)
        self.assertIn('No such file', errors.getvalue())
        self.assertNotIn(str(self.root), errors.getvalue())

    def test_one_error_gives_every_reason(self):
        with patch.object(scratch, '_prepare', side_effect=[
                scratch.ScratchError('first reason'), scratch.ScratchError('second reason')]):
            with redirect_stderr(io.StringIO()), self.assertRaises(scratch.ScratchError) as caught:
                with scratch.scratch(NEED, environ={}):
                    self.fail('a folder was accepted')
        for text in ('/var/tmp: first reason', '/tmp: second reason', 'Set CROWBAR_SCRATCH'):
            self.assertIn(text, str(caught.exception))


class Sandbox(Fixture):
    def test_only_standard_folders_may_belong_to_an_unmapped_root(self):
        self.fake('root_is_unmapped', return_value=True)
        self.assertIn(65534, scratch._owners(Path('/var/tmp')))
        self.assertNotIn(65534, scratch._owners(Path('/srv')))

    def test_the_user_map_says_whether_root_is_seen(self):
        table = self.root / 'uid_map'
        for text, unmapped in (('0 0 4294967295\n', False), ('1000 1000 1\n', True), ('0 1000 1\n', False)):
            table.write_text(text)
            self.assertEqual(scratch.root_is_unmapped(table), unmapped)
        self.assertFalse(scratch.root_is_unmapped(self.root / 'missing'))


if __name__ == '__main__':
    unittest.main()
