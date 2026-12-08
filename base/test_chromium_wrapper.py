"""Base's Chromium wrapper gives a thread's Chromium a profile of its own and
the flag that puts a page in its tree, and the person's own neither
(ADR 0047, ADR 0061)."""
import os
from pathlib import Path
import stat
import subprocess
import tempfile
import unittest

WRAPPER = Path(__file__).parent / 'desktop/chromium-wrapper'
FLAG = '--force-renderer-accessibility'
BASE_FLAGS = ['--ozone-platform=wayland', '--no-first-run', '--no-default-browser-check']


class ChromiumWrapper(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        self.home = root / 'home'
        self.home.mkdir()
        fake = root / 'chromium'
        fake.write_text('#!/bin/sh\nfor a in "$@"; do printf "%s\\n" "$a"; done\n')
        fake.chmod(0o755)
        self.wrapper = root / 'wrapper'
        self.wrapper.write_text(WRAPPER.read_text().replace('/usr/bin/chromium', str(fake)))
        self.threads = self.home / '.local/state/crowbaros/threads'

    def start(self, *args, thread=None):
        env = {'HOME': str(self.home), 'PATH': os.environ['PATH']}
        if thread is not None:
            env['CROWBAR_THREAD_ID'] = thread
        return subprocess.run(['sh', str(self.wrapper), *args], env=env,
                              capture_output=True, text=True, timeout=10)

    def test_the_persons_chromium_starts_without_the_flag_or_a_profile_of_ours(self):
        for thread in (None, ''):
            result = self.start('https://example.org', thread=thread)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.splitlines(), BASE_FLAGS + ['https://example.org'])
        self.assertFalse(self.threads.exists())

    def test_a_threads_chromium_gets_its_own_profile_and_the_flag(self):
        result = self.start('data:text/html,page', thread='t-0123456789ab')
        self.assertEqual(result.returncode, 0, result.stderr)
        profile = self.threads / 't-0123456789ab/chromium'
        self.assertEqual(result.stdout.splitlines(),
                         [f'--user-data-dir={profile}', FLAG, *BASE_FLAGS, 'data:text/html,page'])
        self.assertTrue(profile.is_dir())
        for made in (profile, profile.parent, self.threads):
            self.assertEqual(stat.S_IMODE(made.stat().st_mode), 0o700, made)

    def test_each_thread_has_a_profile_of_its_own(self):
        first = self.start(thread='t-aaaaaaaaaaaa').stdout.splitlines()[0]
        second = self.start(thread='t-bbbbbbbbbbbb').stdout.splitlines()[0]
        self.assertNotEqual(first, second)

    def test_the_persons_chromium_after_a_threads_still_has_no_flag(self):
        self.start(thread='t-0123456789ab')
        after = self.start()
        self.assertEqual(after.stdout.splitlines(), BASE_FLAGS)

    def test_lever_removes_the_directory_the_wrapper_keeps_a_threads_profile_in(self):
        lever_run = (Path(__file__).parent / 'desktop/lever-run').read_text()
        self.assertIn('--thread-files "$PERSON_HOME/.local/state/crowbaros/threads"', lever_run)
        self.assertIn('profile="$HOME/.local/state/crowbaros/threads/$thread/chromium"', WRAPPER.read_text())

    def test_caller_user_data_dir_overrides_thread_profile(self):
        result = self.start('--user-data-dir=/tmp/custom', thread='t-0123456789ab')
        self.assertEqual(result.returncode, 0, result.stderr)
        profile = self.threads / 't-0123456789ab/chromium'
        self.assertEqual(
            result.stdout.splitlines(),
            [f'--user-data-dir={profile}', FLAG, *BASE_FLAGS, '--user-data-dir=/tmp/custom'],
        )

    def test_a_thread_with_no_home_starts_nothing(self):
        env = {'PATH': os.environ['PATH'], 'CROWBAR_THREAD_ID': 't-0123456789ab'}
        for home in ({}, {'HOME': ''}):
            result = subprocess.run(['sh', str(self.wrapper)], env={**env, **home},
                                    capture_output=True, text=True, timeout=10, cwd=self.home)
            self.assertEqual((result.returncode, result.stdout), (64, ''), home)

    def test_a_thread_id_that_is_not_a_plain_name_starts_nothing(self):
        for thread in ('..', '../escape', 'a/b', '.hidden', 't 1', 't' * 129):
            result = self.start(thread=thread)
            self.assertEqual(result.returncode, 64, thread)
            self.assertEqual(result.stdout, '', thread)
        self.assertFalse((self.home / '.local').exists())


if __name__ == '__main__':
    unittest.main()
