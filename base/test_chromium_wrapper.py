"""Base's Chromium wrapper gives a thread's Chromium a profile of its own and
the flag that puts a page in its tree, and the person's own neither."""
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import tempfile
import unittest

from test_google_chrome_start import refused_links, refused_profiles

WRAPPER = Path(__file__).parent / 'desktop/chromium-wrapper'
THREAD_PROFILE = Path(__file__).parent / 'desktop/thread-profile.sh'
FLAG = '--force-renderer-accessibility'
BASE_FLAGS = ['--ozone-platform=wayland', '--no-first-run', '--no-default-browser-check']


class ChromiumWrapper(unittest.TestCase):
    shell = 'sh'

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        self.root = root
        self.home = root / 'home'
        self.home.mkdir()
        fake = root / 'chromium'
        fake.write_text(f'#!/bin/sh\nprintf %s "${{BREAKPAD_DUMP_LOCATION:-}}" > "{root}/crash-folder"\n'
                        'for a in "$@"; do printf "%s\\n" "$a"; done\n')
        fake.chmod(0o755)
        self.wrapper = root / 'wrapper'
        self.wrapper.write_text(WRAPPER.read_text().replace('/usr/bin/chromium', str(fake))
                                .replace('/usr/local/lib/crowbaros/thread-profile.sh', str(THREAD_PROFILE)))
        self.threads = self.home / '.local/state/crowbaros/threads'

    def start(self, *args, thread=None, **extra):
        env = {'HOME': str(self.home), 'PATH': os.environ['PATH'], **extra}
        if thread is not None:
            env['CROWBAR_THREAD_ID'] = thread
        return subprocess.run([self.shell, str(self.wrapper), *args], env=env,
                              capture_output=True, text=True, timeout=10)

    def test_the_persons_chromium_starts_without_the_flag_or_a_profile_of_ours(self):
        for thread in (None, ''):
            result = self.start('https://example.org', thread=thread)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.splitlines(), BASE_FLAGS + ['https://example.org'])
        self.assertEqual((self.root / 'crash-folder').read_text(), '')
        self.assertFalse(self.threads.exists())

    def test_new_browser_windows_use_the_system_titlebar_and_keep_later_choices(self):
        for thread, profile in (
            (None, self.home / '.config/chromium'),
            ('t-0123456789ab', self.threads / 't-0123456789ab/chromium'),
        ):
            with self.subTest(thread=thread):
                self.assertEqual(self.start(thread=thread).returncode, 0)
                prefs = profile / 'Default/Preferences'
                self.assertEqual(json.loads(prefs.read_text()), {'browser': {'custom_chrome_frame': False}})
                self.assertEqual(stat.S_IMODE(prefs.stat().st_mode), 0o600)
                saved = '{"browser":{"custom_chrome_frame":true},"other":"keep"}'
                prefs.write_text(saved)
                self.assertEqual(self.start(thread=thread).returncode, 0)
                self.assertEqual(prefs.read_text(), saved)

    def test_an_existing_named_profile_does_not_gain_a_default_profile(self):
        profile = self.home / '.config/chromium'
        (profile / 'Profile 1').mkdir(parents=True)
        (profile / 'Local State').write_text('{"profile":{"last_used":"Profile 1"}}')
        self.assertEqual(self.start().returncode, 0)
        self.assertFalse((profile / 'Default').exists())

    def test_a_custom_profile_does_not_create_a_default_profile(self):
        custom = self.home / 'custom'
        self.assertEqual(self.start(f'--user-data-dir={custom}').returncode, 0)
        self.assertFalse((self.home / '.config/chromium').exists())
        self.assertFalse(custom.exists())

    def test_a_threads_chromium_gets_its_own_profile_and_the_flag(self):
        result = self.start('data:text/html,page', thread='t-0123456789ab')
        self.assertEqual(result.returncode, 0, result.stderr)
        profile = self.threads / 't-0123456789ab/chromium'
        self.assertEqual(result.stdout.splitlines(),
                         [f'--user-data-dir={profile}', FLAG, *BASE_FLAGS, 'data:text/html,page'])
        self.assertEqual((self.root / 'crash-folder').read_text(), f'{profile.parent}/chromium-crashes')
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
        self.assertIn('thread_dir="$HOME/.local/state/crowbaros/threads/$thread"', THREAD_PROFILE.read_text())
        self.assertIn('profile="$thread_dir/chromium"', WRAPPER.read_text())

    def test_caller_user_data_dir_overrides_thread_profile(self):
        custom = self.home / 'custom'
        result = self.start(f'--user-data-dir={custom}', thread='t-0123456789ab')
        self.assertEqual(result.returncode, 0, result.stderr)
        profile = self.threads / 't-0123456789ab/chromium'
        self.assertEqual(
            result.stdout.splitlines(),
            [f'--user-data-dir={profile}', FLAG, *BASE_FLAGS, f'--user-data-dir={custom}'],
        )

    def test_a_threads_own_folder_that_is_a_link_starts_nothing(self):
        refused_links(self, 'chromium')

    def test_a_profile_option_chromium_would_answer_with_the_persons_is_refused(self):
        refused_profiles(self)

    def test_a_thread_with_no_home_starts_nothing(self):
        env = {'PATH': os.environ['PATH'], 'CROWBAR_THREAD_ID': 't-0123456789ab'}
        for home in ({}, {'HOME': ''}):
            result = subprocess.run([self.shell, str(self.wrapper)], env={**env, **home},
                                    capture_output=True, text=True, timeout=10, cwd=self.home)
            self.assertEqual((result.returncode, result.stdout), (64, ''), home)

    def test_a_thread_id_that_is_not_a_plain_name_starts_nothing(self):
        for thread in ('..', '../escape', 'a/b', '.hidden', 't 1', 't' * 129):
            result = self.start(thread=thread)
            self.assertEqual(result.returncode, 64, thread)
            self.assertEqual(result.stdout, '', thread)
        self.assertFalse((self.home / '.local').exists())


@unittest.skipUnless(shutil.which('dash'), 'dash, the shell Base runs it with, is not installed')
class ChromiumWrapperUnderDash(ChromiumWrapper):
    shell = 'dash'


if __name__ == '__main__':
    unittest.main()
