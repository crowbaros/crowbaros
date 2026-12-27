import os
from pathlib import Path
import shutil
import stat
import subprocess
import tempfile
import tomllib
import unittest

from test_google_chrome_start import THREAD

HERE = Path(__file__).parent
DESKTOP = HERE / 'desktop'
RECIPE = HERE.parent / 'libs/crowbar-actions/recipes/zen.toml'
OVERRIDES = ('XRE_PROFILE_PATH', 'XRE_PROFILE_LOCAL_PATH', 'XRE_RESTART_TO_PROFILE_MANAGER',
             'SELECTABLE_PROFILE_RESET_PATH', 'SELECTABLE_PROFILE_RESET_STORE_ID', 'MOZ_RESET_PROFILE_RESTART',
             'MOZ_NEW_INSTANCE', 'MOZ_NO_REMOTE')


class ZenStart(unittest.TestCase):
    shell = 'sh'

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.home = self.root / 'my home'
        self.home.mkdir()
        self.threads = self.home / '.local/state/crowbaros/threads'
        self.app = self.root / 'zen.AppImage'
        self.app.write_text('#!/bin/sh\n' + ''.join(f'printf "%s\\n" "${{{key}:-}}"\n'
                                                   for key in ('MOZ_APP_DATA', 'MOZ_LOCAL_APP_DATA', *OVERRIDES))
                            + 'for arg do printf "%s\\n" "$arg"; done\n')
        self.app.chmod(0o755)
        self.program = self.root / 'start'
        text = (DESKTOP / 'zen-start').read_text()
        self.program.write_text(text.replace('/usr/local/lib/crowbaros/thread-profile.sh',
                                             str(DESKTOP / 'thread-profile.sh')))

    def start(self, *args, thread=None, **extra):
        env = {'HOME': str(self.home), 'PATH': os.environ['PATH'], **extra}
        if thread is not None:
            env['CROWBAR_THREAD_ID'] = thread
        return subprocess.run([self.shell, self.program, self.app, *args], env=env, cwd=self.home,
                              capture_output=True, text=True, timeout=10)

    def test_the_recipe_names_the_program_base_installs(self):
        name = tomllib.loads(RECIPE.read_text())['start']['with']
        self.assertIn(f'install_bin 755 "$DESKTOP/zen-start" "$R/usr/local/lib/crowbaros/start/{name}"',
                      (HERE / 'host/install-desktop.sh').read_text())

    def test_the_person_keeps_their_arguments_and_environment(self):
        args = ['--new-instance', '--ProfileManager', 'https://example.org/a b']
        inherited = {key: f'their {key}' for key in OVERRIDES}
        for thread in (None, ''):
            result = self.start(*args, thread=thread, **inherited)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.splitlines(), ['', '', *inherited.values(), *args])
        self.assertEqual(list(self.home.iterdir()), [])

    def test_a_second_link_can_reach_only_the_same_threads_running_zen(self):
        inherited = {key: 'other' for key in ('MOZ_APP_DATA', 'MOZ_LOCAL_APP_DATA', *OVERRIDES)}

        def launch(thread, *args):
            result = self.start(*args, thread=thread, **inherited)
            self.assertEqual(result.returncode, 0, result.stderr)
            data = self.threads / thread / 'zen'
            profile = data / 'profile'
            self.assertEqual(result.stdout.splitlines(), [
                str(data), str(data), *[''] * len(OVERRIDES), '--profile', str(profile), *args])
            for made in (profile, data, data.parent, self.threads):
                self.assertEqual(stat.S_IMODE(made.stat().st_mode), 0o700, made)
            return profile

        first = launch(THREAD, 'https://example.org/first')
        (first / 'marker').write_text(THREAD)
        other = launch('t-other', '--private-window', 'https://example.org/a b')
        self.assertFalse((other / 'marker').exists())
        launch(THREAD, '-search', ' remote work')
        again = launch(THREAD, 'https://example.org/second')
        self.assertEqual((again / 'marker').read_text(), THREAD)
        self.assertEqual(list(self.home.iterdir()), [self.home / '.local'])

    def test_a_thread_cannot_change_the_profile_or_override_handoff(self):
        for option in ('-P', '--p', '--profile', '-Profile', '--PROFILE=other', '-CreateProfile',
                       '--ProfileManager', '-reset-profile', '--migration', '--remote', '--user-data-dir=other',
                       '--new-instance', '-New-Instance', '--NEW-INSTANCE=1', '--no-remote', '-NO-REMOTE=1',
                       '--dbus-service', ' --user-data-dir=other', '---user-data-dir=other', '--user-data-dir other'):
            with self.subTest(option=option):
                result = self.start('https://example.org', option, 'other', thread=THREAD)
                self.assertEqual((result.returncode, result.stdout), (64, ''))
                self.assertIn(f'Leave out {option}', result.stderr)
        self.assertFalse((self.home / 'other').exists())

    def test_no_valid_thread_folder_means_no_browser(self):
        for thread in ('../escape', '.hidden', 'a/b', 'a b', 't' * 129):
            result = self.start(thread=thread)
            self.assertEqual((result.returncode, result.stdout), (64, ''), thread)
        self.assertEqual(self.start(thread=THREAD, HOME='').returncode, 64)
        self.assertEqual(list(self.home.iterdir()), [])

    def test_a_link_to_another_profile_starts_nothing(self):
        other = self.home / '.config/zen'
        other.mkdir(parents=True)
        for component in ('', THREAD, f'{THREAD}/zen', f'{THREAD}/zen/profile'):
            with self.subTest(component=component):
                link = self.threads / component
                link.parent.mkdir(parents=True, exist_ok=True)
                link.symlink_to(other)
                result = self.start(thread=THREAD)
                self.assertEqual((result.returncode, result.stdout), (64, ''))
                self.assertEqual(list(other.iterdir()), [])
                link.unlink()


@unittest.skipUnless(shutil.which('dash'), 'dash, the shell Base runs it with, is not installed')
class ZenStartUnderDash(ZenStart):
    shell = 'dash'


if __name__ == '__main__':
    unittest.main()
