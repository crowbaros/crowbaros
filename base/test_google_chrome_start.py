"""Base's Google Chrome start program leaves the person's Chrome alone, gives a
thread's a profile of its own, and copies the Agent's saved sign-ins one way."""
import os
from pathlib import Path
import shutil
import stat
import subprocess
import tempfile
import unittest

DESKTOP = Path(__file__).parent / 'desktop'
SIGN_IN = '--crowbar-agent-sign-in'
CLEAR = '--crowbar-agent-clear'
THREAD = 't-0123456789ab'
FAKE = '''#!/bin/sh
for a in "$@"; do
  printf '%s\\n' "$a"
  case "$a" in --user-data-dir=*) profile=${a#*=} ;; esac
done
[ -z "${SITE:-}" ] || {
  d="$profile/Default"
  mkdir -p "$d/Local Storage" "$d/IndexedDB" "$d/Cache"
  printf %s "$SITE" | tee "$d/Cookies" "$d/Local Storage/data" "$d/IndexedDB/data" "$d/Cache/x" \\
    "$d/Login Data" "$d/History" "$d/IndexedDB/LOCK" > /dev/null
  printf '%s' '{"os_crypt":{"key":"k"},"account_info":"private"}' > "$profile/Local State"
}
[ -z "${LINK:-}" ] || ln -sfn "$LINK" "$profile/Default/IndexedDB/link"
[ -z "${HELD:-}" ] || ln -sfn "host-$HELD" "$profile/SingletonLock"
exit "${CODE:-0}"
'''


class GoogleChromeStart(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.home = self.root / 'home'
        self.home.mkdir()
        self.app = self.root / 'chrome'
        self.app.write_text(FAKE)
        self.app.chmod(0o755)
        self.bin = self.root / 'bin'
        self.bin.mkdir()
        notify = self.bin / 'notify-send'
        notify.write_text(f'#!/bin/sh\nprintf "%s\\n" "$@" >> "{self.root}/told"\n')
        notify.chmod(0o755)
        self.program = self.write_program()
        state = self.home / '.local/state/crowbaros'
        self.agent = state / 'agent-browser/google-chrome'
        self.threads = state / 'threads'
        self.person = self.home / '.config/google-chrome'
        (self.person / 'Default').mkdir(parents=True)
        (self.person / 'Default/Cookies').write_text('the person')

    def write_program(self, *changes):
        text = (DESKTOP / 'google-chrome-start').read_text()
        library = str(DESKTOP / 'thread-profile.sh')
        for old, new in (('/usr/local/lib/crowbaros/thread-profile.sh', library), *changes):
            self.assertIn(old, text)
            text = text.replace(old, new)
        program = self.root / 'start'
        program.write_text(text)
        return program

    def command(self, *args, thread=None, **extra):
        env = {'HOME': str(self.home), 'PATH': f'{self.bin}:{os.environ["PATH"]}', **extra}
        if thread is not None:
            env['CROWBAR_THREAD_ID'] = thread
        return ['sh', str(self.program), str(self.app), *args], env

    def start(self, *args, thread=None, **extra):
        command, env = self.command(*args, thread=thread, **extra)
        return subprocess.run(command, env=env, capture_output=True, text=True, timeout=30)

    def profile(self, thread=THREAD):
        return self.threads / thread / 'google-chrome'

    def cookie(self, thread=THREAD):
        return (self.profile(thread) / 'Default/Cookies').read_text()

    def tearDown(self):
        self.assertEqual((self.person / 'Default/Cookies').read_text(), 'the person')
        self.assertEqual([p.name for p in self.person.rglob('*')], ['Default', 'Cookies'])

    def test_the_persons_chrome_starts_as_it_was_asked_to(self):
        for thread in (None, ''):
            result = self.start('--incognito', 'https://example.org/a b', thread=thread)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.splitlines(), ['--incognito', 'https://example.org/a b'])
        self.assertFalse((self.home / '.local').exists())

    def test_a_threads_chrome_has_a_profile_of_its_own_and_its_page_in_the_tree(self):
        result = self.start('https://example.org', thread=THREAD)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines(), [
            '--ozone-platform=wayland', '--force-renderer-accessibility',
            f'--user-data-dir={self.profile()}', '--no-first-run', '--no-default-browser-check',
            'https://example.org'])
        for made in (self.profile(), self.profile().parent, self.threads):
            self.assertEqual(stat.S_IMODE(made.stat().st_mode), 0o700, made)
        self.assertFalse((self.profile() / 'Default/Cookies').exists())
        self.assertNotIn(str(self.profile()), self.start(thread='t-other').stdout)

    def test_a_thread_may_name_its_own_profile_and_ask_the_version(self):
        result = self.start('--user-data-dir=/tmp/custom', thread=THREAD)
        self.assertEqual(result.stdout.count('--user-data-dir'), 1)
        self.assertEqual(self.start('--version', thread=THREAD).stdout, '--version\n')
        self.assertFalse(self.profile().exists())

    def test_saved_sign_ins_reach_new_threads_and_nothing_else_does(self):
        self.start(thread='t-before')
        saved = self.start(SIGN_IN, SITE='signed in', LINK='/etc/passwd')
        self.assertEqual(saved.returncode, 0, saved.stderr)
        self.assertIn(f'--user-data-dir={self.agent}/open', saved.stdout)
        self.assertIn('Sign-ins saved for the Agent', (self.root / 'told').read_text())
        self.assertEqual(self.start(thread=THREAD).returncode, 0)
        copied = sorted(str(p.relative_to(self.profile())) for p in self.profile().rglob('*'))
        self.assertEqual(copied, [
            'Default', 'Default/Cookies', 'Default/IndexedDB', 'Default/IndexedDB/data',
            'Default/Local Storage', 'Default/Local Storage/data', 'Default/Preferences', 'Local State'])
        self.assertEqual(self.cookie(), 'signed in')
        self.assertEqual((self.profile() / 'Local State').read_text(), '{"os_crypt":{"key":"k"}}\n')
        self.assertFalse((self.profile('t-before') / 'Default/Cookies').exists())
        for made in (self.agent, self.agent / 'open', self.agent / 'saved', self.profile()):
            self.assertEqual(stat.S_IMODE(made.stat().st_mode), 0o700, made)

    def test_a_thread_never_changes_what_is_saved_or_another_thread(self):
        self.start(SIGN_IN, SITE='saved')
        self.start(thread=THREAD)
        (self.profile() / 'Default/Cookies').write_text('changed')
        self.start(thread=THREAD)
        self.assertEqual(self.cookie(), 'changed')
        self.start(thread='t-other')
        self.assertEqual(self.cookie('t-other'), 'saved')

    def test_a_thread_copies_the_last_finished_save_while_the_agents_chrome_is_open(self):
        self.start(SIGN_IN, SITE='finished')
        (self.agent / 'open/Default/Cookies').write_text('half writ')
        self.start(thread=THREAD)
        self.assertEqual(self.cookie(), 'finished')

    def test_a_save_that_fails_keeps_the_one_before(self):
        self.start(SIGN_IN, SITE='good')
        for number, extra in enumerate(({'CODE': '1'}, {'HELD': str(os.getpid())})):
            result = self.start(SIGN_IN, SITE='bad', **extra)
            self.assertEqual(result.returncode, 1, extra)
            self.assertIn("Could not save the Agent's sign-ins", result.stderr)
            self.start(thread=f't-{number}')
            self.assertEqual(self.cookie(f't-{number}'), 'good')
        (self.agent / 'open/SingletonLock').unlink()
        self.program = self.write_program(('max_kib=524288', 'max_kib=1'))
        self.assertEqual(self.start(SIGN_IN, SITE='large').returncode, 1)
        self.assertFalse((self.agent / 'saved.new').exists())
        self.start(thread=THREAD)
        self.assertEqual(self.cookie(), 'good')

    def test_a_swap_that_stopped_halfway_leaves_the_save_before_in_use(self):
        self.start(SIGN_IN, SITE='good')
        (self.agent / 'saved').rename(self.agent / 'saved.old')
        self.start(thread=THREAD)
        self.assertEqual(self.cookie(), 'good')

    def test_a_profile_that_was_only_half_made_is_made_again(self):
        half = self.profile().with_name('google-chrome.new')
        (half / 'Default').mkdir(parents=True)
        (half / 'Default/History').write_text('half')
        self.start(SIGN_IN, SITE='good')
        self.start(thread=THREAD)
        self.assertEqual(self.cookie(), 'good')
        self.assertFalse(half.exists())
        self.assertFalse((self.profile() / 'Default/History').exists())

    def test_threads_starting_at_once_each_get_a_whole_copy(self):
        self.start(SIGN_IN, SITE='good')
        running = []
        for thread in ('t-a', 't-b', 't-a', 't-b', 't-c'):
            command, env = self.command(thread=thread)
            running.append(subprocess.Popen(command, env=env, stdout=subprocess.DEVNULL))
        self.assertEqual([process.wait(30) for process in running], [0] * 5)
        for thread in ('t-a', 't-b', 't-c'):
            self.assertEqual(self.cookie(thread), 'good')
            self.assertEqual((self.profile(thread) / 'Default/IndexedDB/data').read_text(), 'good')

    def test_clearing_leaves_new_threads_signed_out_and_waits_for_the_window_to_close(self):
        self.start(SIGN_IN, SITE='good', HELD=str(os.getpid()))
        self.assertEqual(self.start(CLEAR).returncode, 1)
        self.assertTrue((self.agent / 'open').exists())
        (self.agent / 'open/SingletonLock').unlink()
        self.start(SIGN_IN, SITE='good')
        self.start(thread='t-before')
        result = self.start(CLEAR)
        self.assertEqual((result.returncode, result.stdout), (0, ''), result.stderr)
        self.assertEqual(sorted(p.name for p in self.agent.iterdir()), ['lock', 'open.lock'])
        self.start(thread=THREAD)
        self.assertFalse((self.profile() / 'Default/Cookies').exists())
        self.assertEqual(self.cookie('t-before'), 'good')

    def test_a_thread_is_refused_the_persons_actions(self):
        self.start(SIGN_IN, SITE='good')
        for action in (SIGN_IN, CLEAR):
            result = self.start(action, thread=THREAD, SITE='bad')
            self.assertEqual((result.returncode, result.stdout), (64, ''))
        group = self.root / 'cgroup'
        group.write_text('0::/crowbar-lever/threads/t-0123456789ab\n')
        self.program = self.write_program(('/proc/self/cgroup', str(group)))
        self.assertEqual(self.start(CLEAR).returncode, 64)
        self.assertEqual((self.agent / 'saved/Default/Cookies').read_text(), 'good')

    def test_a_profile_that_is_a_link_is_not_followed(self):
        elsewhere = self.root / 'elsewhere'
        elsewhere.mkdir()
        self.profile().parent.mkdir(parents=True)
        self.profile().symlink_to(elsewhere)
        result = self.start(thread=THREAD)
        self.assertEqual((result.returncode, result.stdout), (1, ''))
        self.start(SIGN_IN, SITE='good')
        shutil.rmtree(self.agent / 'saved')
        (self.agent / 'saved').symlink_to(self.person)
        self.start(thread='t-other')
        self.assertFalse((self.profile('t-other') / 'Default/Cookies').exists())


if __name__ == '__main__':
    unittest.main()
