"""Base's start program for vendors' browsers built on Chromium leaves the person's alone and gives a thread's a
profile of its own."""
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import tempfile
import tomllib
import unittest

from test_google_chrome_start import THREAD, refused_links, refused_profiles

HERE = Path(__file__).parent
DESKTOP = HERE / 'desktop'
RECIPES = HERE.parent / 'libs/crowbar-actions/recipes'


class ChromiumBasedStart(unittest.TestCase):
    shell = 'sh'

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.home = self.root / 'home'
        self.home.mkdir()
        self.threads = self.home / '.local/state/crowbaros/threads'
        self.program = self.root / 'start'
        text = (DESKTOP / 'chromium-based-start').read_text()
        self.assertIn('/usr/local/lib/crowbaros/thread-profile.sh', text)
        self.program.write_text(text.replace('/usr/local/lib/crowbaros/thread-profile.sh',
                                             str(DESKTOP / 'thread-profile.sh')))

    def start(self, *args, thread=None, browser='brave-browser', **extra):
        app = self.root / browser
        app.write_text(f'#!/bin/sh\nprintf %s "${{BREAKPAD_DUMP_LOCATION:-}}" > "{self.root}/crash-folder"\n'
                       'for a in "$@"; do printf "%s\\n" "$a"; done\n')
        app.chmod(0o755)
        env = {'HOME': str(self.home), 'PATH': os.environ['PATH'], **extra}
        if thread is not None:
            env['CROWBAR_THREAD_ID'] = thread
        return subprocess.run([self.shell, str(self.program), str(app), *args], env=env,
                              capture_output=True, text=True, timeout=10)

    def test_the_persons_browser_starts_as_it_was_asked_to(self):
        for thread in (None, ''):
            result = self.start('--incognito', 'https://example.org/a b', thread=thread)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.splitlines(), ['--incognito', 'https://example.org/a b'])
        self.assertEqual((self.root / 'crash-folder').read_text(), '')
        self.assertEqual(list(self.home.iterdir()), [])

    def test_each_browser_of_each_thread_has_a_profile_of_its_own(self):
        for browser in ('brave-browser', 'microsoft-edge'):
            for thread in (THREAD, 't-other'):
                with self.subTest(browser=browser, thread=thread):
                    result = self.start('https://example.org', thread=thread, browser=browser)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    profile = self.threads / thread / browser
                    self.assertEqual(result.stdout.splitlines(), [
                        f'--user-data-dir={profile}', '--ozone-platform=wayland', '--force-renderer-accessibility',
                        '--no-first-run', '--no-default-browser-check', 'https://example.org'])
                    self.assertEqual((self.root / 'crash-folder').read_text(), f'{profile}-crashes')
                    for made in (profile, profile.parent, self.threads):
                        self.assertEqual(stat.S_IMODE(made.stat().st_mode), 0o700, made)
        self.assertFalse((self.home / '.config').exists())

    def test_a_threads_new_profile_uses_the_system_titlebar_and_keeps_later_choices(self):
        self.start(thread=THREAD)
        prefs = self.threads / THREAD / 'brave-browser/Default/Preferences'
        self.assertEqual(json.loads(prefs.read_text()), {'browser': {'custom_chrome_frame': False}})
        prefs.write_text('{"other":"keep"}')
        self.assertEqual(self.start(thread=THREAD).returncode, 0)
        self.assertEqual(prefs.read_text(), '{"other":"keep"}')

    def test_a_thread_may_name_another_profile_and_ask_the_version(self):
        self.assertEqual(self.start('--version', thread=THREAD).stdout, '--version\n')
        named = f'--user-data-dir={self.root}/a spare/folder'
        result = self.start('--', named, thread=THREAD)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines()[0], f'--user-data-dir={self.threads / THREAD}/brave-browser')
        result = self.start(named, thread='t-named')
        self.assertEqual([a for a in result.stdout.splitlines() if 'user-data' in a], [named] * 2)
        self.assertFalse((self.threads / 't-named/brave-browser').exists())

    def test_a_threads_own_folder_that_is_a_link_starts_nothing(self):
        refused_links(self, 'brave-browser')

    def test_a_profile_option_the_browser_would_answer_with_the_persons_is_refused(self):
        refused_profiles(self)

    def test_the_recipes_name_it_with_a_program_whose_folder_is_the_browsers(self):
        started = {}
        for path in RECIPES.glob('*.toml'):
            recipe = tomllib.loads(path.read_text())
            if recipe.get('start', {}).get('with') == 'chromium-based':
                started[path.stem] = Path(recipe['links'][recipe['version'][0]]).name
                for kept in recipe['remove']['keeps']:
                    if kept.startswith('.config/'):
                        self.assertIn(f'"$config/{kept.removeprefix(".config/")}"',
                                      (DESKTOP / 'thread-profile.sh').read_text())
        self.assertEqual(started, {'brave-browser': 'brave-browser', 'microsoft-edge': 'microsoft-edge'})


@unittest.skipUnless(shutil.which('dash'), 'dash, the shell Base runs it with, is not installed')
class ChromiumBasedStartUnderDash(ChromiumBasedStart):
    shell = 'dash'


if __name__ == '__main__':
    unittest.main()
