"""Base's Google Chrome start program leaves the person's Chrome alone, gives a
thread's a profile of its own, and copies the Agent's saved sign-ins one way."""
import fcntl
import os
from pathlib import Path
import re
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import time
import unittest

DESKTOP = Path(__file__).parent / 'desktop'
SIGN_IN = '--crowbar-agent-sign-in'
CLEAR = '--crowbar-agent-clear'
THREAD = 't-0123456789ab'
FAKE = '''#!/bin/sh
[ "${1:-}" != --crowbar-fake-relaunch ] || { shift; relaunched=1; sleep 0.4; }
for a in "$@"; do
  printf '%s\\n' "$a"
  case "$a" in --user-data-dir=*) profile=${a#*=} ;; esac
done
echo "started $*" >> "$ROOT/log"
printf %s "${CHROME_CONFIG_HOME:-}" > "$ROOT/config-home"
printf %s "${BREAKPAD_DUMP_LOCATION:-}" > "$ROOT/crash-folder"
[ -n "${profile:-}" ] && [ -d "$profile" ] || exit "${CODE:-0}"
[ -z "${SLOW:-}" ] || sleep "$SLOW"
while [ -n "${GATE:-}" ] && [ -e "$GATE" ]; do sleep 0.05; done
holder=$(readlink "$profile/SingletonLock") && [ -e "/proc/${holder##*-}" ] && {
  echo handed-over >> "$ROOT/log"
  exit 0
}
ln -sfn "host-$$" "$profile/SingletonLock"
[ -z "${SITE:-}" ] || {
  d="$profile/Default"
  mkdir -p "$d/Local Storage" "$d/IndexedDB" "$d/Cache"
  printf %s "$SITE" | tee "$d/Cookies" "$d/Local Storage/data" "$d/IndexedDB/data" "$d/Cache/x" \\
    "$d/Login Data" "$d/History" "$d/IndexedDB/LOCK" > /dev/null
  printf '%s' '{"os_crypt":{"key":"k"},"account_info":"private"}' > "$profile/Local State"
}
[ -z "${relaunched:-}" ] || : > "$ROOT/relaunched"
[ -z "${LINK:-}" ] || ln -sfn "$LINK" "$profile/Default/IndexedDB/link"
while [ -n "${HOLD:-}" ] && [ -e "$HOLD" ]; do sleep 0.05; done
rm -f "$profile/SingletonLock"
[ -z "${RELAUNCH:-}" ] || SITE=$RELAUNCH RELAUNCH= "$0" --crowbar-fake-relaunch "$@" > /dev/null &
exit "${CODE:-0}"
'''
PAUSE = '''while [ -e "$ROOT/pause-{name}" ]; do
  : > "$ROOT/paused-{name}"
  sleep 0.05
done
'''
SYNC = '#!/bin/sh\necho "$*" >> "$ROOT/synced"\n' + PAUSE.replace('{name}', 'sync')
REMOVE = ('#!/bin/sh\nfor last do :; done\ncase "$last" in */cleared) [ ! -d "$last" ] || {\n'
          + PAUSE.replace('{name}', 'rm') + '} ;; esac\nexec /bin/rm "$@"\n')
FOOT = '''#!/bin/sh
printf '%s\\n' "$@" >> "$ROOT/asked"
[ -n "${REPLY+set}" ] || exit 230
while :; do case "$1" in --*) shift ;; *) break ;; esac; done
printf '%s\\n' "$REPLY" | "$@"
'''
NOTIFY = '#!/bin/sh\nprintf "%s\\n" "$@" >> "$ROOT/told"\n'
QUICK = ('relaunch_wait=2', 'relaunch_wait=0')


def refused_links(case, browser):
    """A thread's own folder, or one in it, that leads to the person's profile, for either browser's test."""
    person = case.home / '.config' / browser
    (person / 'Default').mkdir(parents=True, exist_ok=True)
    before = sorted(person.rglob('*'))
    for name, linked, target in (('t-folder', '', person), ('t-profile', browser, person),
                                 ('t-default', f'{browser}/Default', person / 'Default')):
        with case.subTest(name=name):
            link = case.threads / name / linked
            link.parent.mkdir(parents=True, exist_ok=True)
            link.symlink_to(target)
            result = case.start('https://example.org', thread=name)
            case.assertEqual((result.returncode, result.stdout), (64, ''))
            case.assertIn('is a link', result.stderr)
    case.assertEqual(sorted(person.rglob('*')), before)


def refused_profiles(case):
    """Every way to name a profile that ends in the person's, for either browser's test."""
    file = case.root / 'file'
    file.touch(0o755)
    locked = case.root / 'locked'
    locked.mkdir()
    locked.chmod(0o500)
    config = case.home / '.config'
    state = case.home / '.local/state/crowbaros/agent-browser/google-chrome/open'
    for name in ('google-chrome', 'chromium', 'BraveSoftware/Brave-Browser', 'microsoft-edge'):
        (config / name / 'Default').mkdir(parents=True, exist_ok=True)
    link = case.root / 'link'
    link.symlink_to(config / 'google-chrome')
    inside = case.root / 'inside'
    inside.mkdir()
    (inside / 'Default').symlink_to(config / 'chromium/Default')
    good = f'--user-data-dir={case.root}/good'
    for args in (
        ['--user-data-dir', str(case.root / 'good')], ['--user-data-dir'], ['--user-data-dir='],
        ['-user-data-dir='], [f'-user-data-dir={case.root}/good'], [' --user-data-dir='], ['--user-data-dir ='],
        [good, '--user-data-dir='], [good, '--user-data-dir', '/x'], [f'{good} '],
        [f'--user-data-dir={file}'], [f'--user-data-dir={file}/below'], [f'--user-data-dir={locked}'],
        [f'--user-data-dir={locked}/below'], [f'--user-data-dir={config}/google-chrome'],
        [f'--user-data-dir={config}/chromium/'], [f'--user-data-dir={config}/x/../google-chrome/Default'],
        [f'--user-data-dir={link}'], [f'--user-data-dir={inside}'], [f'--user-data-dir={state}'],
        [f'--user-data-dir={config}/BraveSoftware/Brave-Browser'], [f'--user-data-dir={config}/microsoft-edge/Default'],
    ):
        with case.subTest(args=args):
            result = case.start(*args, 'https://example.org', thread=THREAD)
            case.assertEqual((result.returncode, result.stdout), (64, ''))
            case.assertIn('a thread cannot use this profile', result.stderr)
            if args == ['--user-data-dir=']:
                case.assertIn('it names no folder', result.stderr)
    kept = case.root / 'kept'
    result = case.start(f'--user-data-dir={kept}', thread=THREAD, CHROME_USER_DATA_DIR=str(kept))
    case.assertEqual((result.returncode, result.stdout), (64, ''))
    result = case.start('--user-data-dir=', 'https://example.org')
    case.assertIn('--user-data-dir=', result.stdout.splitlines())


class GoogleChromeStart(unittest.TestCase):
    shell = 'sh'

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
        for name, text in (('notify-send', NOTIFY), ('sync', SYNC), ('rm', REMOVE), ('foot', FOOT)):
            (self.bin / name).write_text(text)
            (self.bin / name).chmod(0o755)
        self.program = self.write_program(QUICK)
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
        env = {'HOME': str(self.home), 'ROOT': str(self.root), 'PATH': f'{self.bin}:{os.environ["PATH"]}', **extra}
        if thread is not None:
            env['CROWBAR_THREAD_ID'] = thread
        return [self.shell, str(self.program), str(self.app), *args], env

    def start(self, *args, thread=None, **extra):
        command, env = self.command(*args, thread=thread, **extra)
        return subprocess.run(command, env=env, capture_output=True, text=True, timeout=30)

    def begin(self, *args, thread=None, **extra):
        command, env = self.command(*args, thread=thread, **extra)
        process = subprocess.Popen(command, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                   start_new_session=True)
        self.addCleanup(self.end, process)
        return process

    def end(self, process):
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        process.wait(10)

    def until(self, ready):
        limit = time.monotonic() + 20
        while not ready():
            self.assertLess(time.monotonic(), limit, 'nothing happened')
            time.sleep(0.02)

    def until_waiting(self, path):
        inode = path.stat().st_ino
        self.until(lambda: any('->' in line and f':{inode} ' in line
                               for line in Path('/proc/locks').read_text().splitlines()))

    def read(self, name):
        path = self.root / name
        return path.read_text() if path.exists() else ''

    def hold(self, name):
        path = self.root / name
        path.touch()
        return path

    def saved(self):
        return (self.agent / 'saved/Default/Cookies').read_text()

    def profile(self, thread=THREAD):
        return self.threads / thread / 'google-chrome'

    def cookie(self, thread=THREAD):
        return (self.profile(thread) / 'Default/Cookies').read_text()

    def tearDown(self):
        self.assertEqual((self.person / 'Default/Cookies').read_text(), 'the person')
        self.assertEqual([p.name for p in self.person.rglob('*')], ['Default', 'Cookies'])

    def undeletable(self, folder):
        (folder / 'Default/IndexedDB').mkdir(parents=True)
        (folder / 'Default/IndexedDB/old').write_text('old')
        (folder / 'Default/IndexedDB').chmod(0o500)

    def test_the_persons_chrome_starts_as_it_was_asked_to(self):
        for thread in (None, ''):
            result = self.start('--incognito', 'https://example.org/a b', thread=thread)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.splitlines(), ['--incognito', 'https://example.org/a b'])
        self.assertEqual(self.read('crash-folder'), '')
        self.assertFalse((self.home / '.local').exists())

    def test_a_threads_chrome_has_a_profile_of_its_own_and_its_page_in_the_tree(self):
        result = self.start('https://example.org', thread=THREAD)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines(), [
            '--class=google-chrome-agent', '--ozone-platform=wayland', '--force-renderer-accessibility',
            f'--user-data-dir={self.profile()}', '--no-first-run', '--no-default-browser-check',
            'https://example.org'])
        for made in (self.profile(), self.profile().parent, self.threads):
            self.assertEqual(stat.S_IMODE(made.stat().st_mode), 0o700, made)
        self.assertEqual(self.read('crash-folder'), f'{self.threads}/{THREAD}/google-chrome-crashes')
        self.assertEqual(self.read('config-home'), '')
        self.assertFalse((self.profile() / 'Default/Cookies').exists())
        self.assertNotIn(str(self.profile()), self.start(thread='t-other').stdout)

    def test_a_thread_may_name_its_own_profile_and_ask_the_version(self):
        self.assertEqual(self.start('--version', thread=THREAD).stdout, '--version\n')
        spare = self.root / 'a spare/folder'
        for folder in (spare, spare):
            result = self.start(f'--user-data-dir={folder}', thread=THREAD)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual([a for a in result.stdout.splitlines() if 'user-data' in a], [f'--user-data-dir={folder}'] * 2)
        self.assertEqual(stat.S_IMODE(spare.stat().st_mode), 0o700)
        self.assertFalse(self.profile().exists())

    def test_a_named_profile_comes_before_anything_chrome_may_read_as_the_end_of_options(self):
        for end in ('--', ' --', '-- ', '\t--\n'):
            with self.subTest(end=end):
                result = self.start(end, f'--user-data-dir={self.root}/named', thread=THREAD)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertLess(result.stdout.index('\n--user-data-dir='), result.stdout.index(f'\n{end}\n'))

    def test_a_version_among_other_arguments_still_gets_the_threads_profile(self):
        for args in (['--', '--version'], ['--version', 'https://example.org'], ['--', '--user-data-dir=']):
            with self.subTest(args=args):
                result = self.start(*args, thread=THREAD)
                self.assertEqual(result.returncode, 0, result.stderr)
                shown = result.stdout.splitlines()
                self.assertLess(shown.index(f'--user-data-dir={self.profile()}'), shown.index(args[0]))

    def test_a_threads_own_folder_that_is_a_link_starts_nothing(self):
        refused_links(self, 'google-chrome')

    def test_a_profile_option_chrome_would_answer_with_the_persons_is_refused(self):
        refused_profiles(self)

    def test_saved_sign_ins_reach_new_threads_and_nothing_else_does(self):
        self.start(thread='t-before')
        saved = self.start(SIGN_IN, SITE='signed in', LINK='/etc/passwd')
        self.assertEqual(saved.returncode, 0, saved.stderr)
        for flag in (f'--user-data-dir={self.agent}/open', '--class=google-chrome-agent', '--disable-background-mode'):
            self.assertIn(flag, saved.stdout.splitlines())
        self.assertEqual(self.read('crash-folder'), f'{self.agent}/open/Crash Reports')
        self.assertEqual(self.read('config-home'), '')
        self.assertEqual(self.read('synced'), f'-f {self.agent}/saved.new\n')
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
        result = self.start(SIGN_IN, SITE='bad', CODE='1')
        self.assertEqual(result.returncode, 1)
        self.assertIn("Could not save the Agent's sign-ins", result.stderr)
        self.program = self.write_program(QUICK, ('max_kib=524288', 'max_kib=1'))
        self.assertEqual(self.start(SIGN_IN, SITE='large').returncode, 1)
        self.assertFalse((self.agent / 'saved.new').exists())
        self.start(thread=THREAD)
        self.assertEqual(self.cookie(), 'good')

    def test_a_sign_in_during_a_save_waits_and_is_saved_too(self):
        pause = self.hold('pause-sync')
        first = self.begin(SIGN_IN, SITE='first')
        self.until((self.root / 'paused-sync').exists)
        second = self.begin(SIGN_IN, SITE='second')
        time.sleep(0.5)
        self.assertEqual(self.read('log').count('started'), 1)
        pause.unlink()
        self.assertEqual((first.wait(20), second.wait(20)), (0, 0))
        self.assertNotIn('handed-over', self.read('log'))
        self.assertEqual(self.saved(), 'second')

    def test_a_sign_in_during_a_clear_waits_and_starts_signed_out(self):
        self.start(SIGN_IN, SITE='good')
        pause = self.hold('pause-rm')
        clear = self.begin(CLEAR, REPLY='yes')
        self.until((self.root / 'paused-rm').exists)
        sign_in = self.begin(SIGN_IN)
        time.sleep(0.5)
        self.assertEqual(self.read('log').count('started'), 1)
        pause.unlink()
        self.assertEqual((clear.wait(20), sign_in.wait(20)), (0, 0))
        self.assertFalse((self.agent / 'saved/Default/Cookies').exists())
        self.assertTrue((self.agent / 'saved').exists())

    def test_a_clear_during_a_save_waits_and_clears_what_was_saved(self):
        pause = self.hold('pause-sync')
        sign_in = self.begin(SIGN_IN, SITE='good')
        self.until((self.root / 'paused-sync').exists)
        clear = self.begin(CLEAR, REPLY='yes')
        time.sleep(0.5)
        self.assertIsNone(clear.poll())
        pause.unlink()
        self.assertEqual((sign_in.wait(20), clear.wait(20)), (0, 0))
        self.assertFalse((self.agent / 'saved').exists())
        self.assertFalse((self.agent / 'open').exists())

    def test_waiting_for_a_save_has_a_limit_and_says_so(self):
        self.program = self.write_program(QUICK, ('work_wait=90', 'work_wait=0.2'))
        self.agent.mkdir(parents=True)
        with open(self.agent / 'work.lock', 'w') as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            result = self.start(SIGN_IN, SITE='late')
        self.assertEqual(result.returncode, 1)
        self.assertIn("Could not open the Agent's Chrome", result.stderr)
        self.assertEqual(self.read('log'), '')

    def test_a_second_sign_in_joins_the_open_window_even_as_it_starts(self):
        hold = self.hold('hold')
        first = self.begin(SIGN_IN, SITE='good', HOLD=str(hold), SLOW='0.8')
        self.until(lambda: 'started' in self.read('log'))
        self.assertEqual(self.start(SIGN_IN).returncode, 0)
        self.assertIn('handed-over', self.read('log'))
        self.assertIsNone(first.poll())
        self.assertEqual(self.read('told'), '')
        hold.unlink()
        self.assertEqual(first.wait(20), 0)
        self.assertEqual(self.saved(), 'good')
        self.assertEqual(self.read('told').count('Sign-ins saved'), 1)

    def test_a_second_sign_in_that_opens_after_the_first_closed_is_saved_itself(self):
        hold = self.hold('hold')
        first = self.begin(SIGN_IN, SITE='first', HOLD=str(hold))
        self.until((self.agent / 'open/Local State').exists)
        gate = self.hold('gate')
        second = self.begin(SIGN_IN, SITE='second', GATE=str(gate))
        self.until(lambda: self.read('log').count('started') == 2)
        hold.unlink()
        self.assertEqual(first.wait(20), 0)
        self.assertIsNone(second.poll())
        self.assertEqual(self.saved(), 'first')
        gate.unlink()
        self.assertEqual(second.wait(20), 0)
        self.assertNotIn('handed-over', self.read('log'))
        self.assertEqual(self.saved(), 'second')
        self.assertNotIn('Could not', self.read('told'))

    def test_a_second_sign_in_that_opens_during_the_first_ones_save_is_in_it(self):
        hold = self.hold('hold')
        pause = self.hold('pause-sync')
        first = self.begin(SIGN_IN, SITE='first', HOLD=str(hold))
        self.until((self.agent / 'open/Local State').exists)
        window = self.hold('second-window')
        gate = self.hold('gate')
        second = self.begin(SIGN_IN, SITE='second', GATE=str(gate), HOLD=str(window))
        self.until(lambda: self.read('log').count('started') == 2)
        hold.unlink()
        self.until((self.root / 'paused-sync').exists)
        gate.unlink()
        self.until(lambda: (self.agent / 'open/Default/Cookies').read_text() == 'second')
        pause.unlink()
        time.sleep(0.4)
        self.assertFalse((self.agent / 'saved').exists())
        window.unlink()
        self.assertEqual((first.wait(20), second.wait(20)), (0, 0))
        self.assertEqual(self.saved(), 'second')

    def second_within_the_first_ones_copy(self):
        hold = self.hold('hold')
        pause = self.hold('pause-sync')
        first = self.begin(SIGN_IN, SITE='first', HOLD=str(hold))
        self.until((self.agent / 'open/Local State').exists)
        gate = self.hold('gate')
        second = self.begin(SIGN_IN, SITE='second', GATE=str(gate))
        self.until(lambda: self.read('log').count('started') == 2)
        hold.unlink()
        self.until((self.root / 'paused-sync').exists)
        gate.unlink()
        self.until(lambda: (self.agent / 'open/Default/Cookies').read_text() == 'second')
        self.until(lambda: not os.path.lexists(self.agent / 'open/SingletonLock'))
        time.sleep(0.4)
        pause.unlink()
        self.assertEqual((first.wait(20), second.wait(20)), (0, 0))
        self.assertEqual(self.saved(), 'second')

    def test_a_second_sign_in_within_the_first_ones_copy_is_saved(self):
        self.second_within_the_first_ones_copy()

    def test_the_two_locks_open_in_the_order_a_second_sign_in_needs(self):
        text = self.program.read_text()
        slow = re.sub(r'exec (\d>&-) (\d>&-)', r'exec \1; sleep 0.4; exec \2', text)
        self.assertNotEqual(slow, text)
        self.program.write_text(slow)
        self.second_within_the_first_ones_copy()

    def test_a_second_window_that_cannot_open_is_said(self):
        hold = self.hold('hold')
        first = self.begin(SIGN_IN, SITE='good', HOLD=str(hold))
        self.until((self.agent / 'open/Local State').exists)
        self.app.write_text('#!/bin/sh\nexit 7\n')
        result = self.start(SIGN_IN)
        self.assertEqual(result.returncode, 1)
        self.assertIn('Could not open another window', result.stderr)
        self.assertNotIn('Could not save', result.stderr)
        hold.unlink()
        self.assertEqual(first.wait(20), 0)

    def test_a_save_that_cannot_take_its_lock_fails_and_says_so(self):
        (self.agent / 'lock').mkdir(parents=True)
        result = self.start(SIGN_IN, SITE='good')
        self.assertEqual(result.returncode, 1)
        self.assertIn("Could not save the Agent's sign-ins", result.stderr)

    def test_a_linked_default_folder_never_reaches_chrome(self):
        for profile, thread in ((self.agent / 'open', None), (self.profile(), THREAD)):
            profile.mkdir(parents=True)
            (profile / 'Default').symlink_to(self.person / 'Default')
            result = self.start(*([] if thread else [SIGN_IN]), thread=thread, SITE='bad')
            self.assertEqual((result.returncode, result.stdout), (64 if thread else 1, ''))
        self.assertEqual(self.read('log'), '')
        self.assertIn("Could not open the Agent's Chrome", self.read('told'))
        self.assertEqual(self.start(CLEAR, REPLY='yes').returncode, 0)
        self.assertEqual(self.start(SIGN_IN, SITE='good').returncode, 0)

    def test_a_save_replaces_a_saved_copy_that_is_a_broken_link(self):
        self.agent.mkdir(parents=True)
        (self.agent / 'saved').symlink_to('nowhere')
        self.assertEqual(self.start(SIGN_IN, SITE='good').returncode, 0)
        self.assertEqual(self.saved(), 'good')
        self.assertFalse((self.agent / 'saved').is_symlink())

    def test_a_chrome_whose_start_program_was_killed_is_said_and_still_saved(self):
        hold = self.hold('hold')
        first = self.begin(SIGN_IN, SITE='good', HOLD=str(hold))
        self.until((self.agent / 'open/Local State').exists)
        first.kill()
        first.wait(10)
        self.assertEqual(self.start(CLEAR, REPLY='yes').returncode, 1)
        second = self.begin(SIGN_IN)
        self.until(lambda: "The Agent's Chrome was already open" in self.read('told'))
        self.until(lambda: 'handed-over' in self.read('log'))
        time.sleep(0.3)
        self.assertIsNone(second.poll())
        self.assertFalse((self.agent / 'saved').exists())
        hold.unlink()
        self.assertEqual(second.wait(20), 0)
        self.assertEqual(self.saved(), 'good')
        self.assertNotIn('Could not', self.read('told'))

    def open_elsewhere(self):
        code = 'import sys, time; time.sleep(60)'
        other = subprocess.Popen([sys.executable, '-c', code, f'--user-data-dir={self.agent}/open'])
        self.addCleanup(other.wait)
        self.addCleanup(other.kill)
        (self.agent / 'open/SingletonLock').symlink_to(f'host-{other.pid}')

    def test_a_chrome_that_opens_before_the_copy_is_not_copied_until_closed(self):
        hold = self.hold('hold')
        first = self.begin(SIGN_IN, SITE='good', HOLD=str(hold))
        self.until((self.agent / 'open/Local State').exists)
        with open(self.agent / 'work.lock', 'a') as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            hold.unlink()
            self.until_waiting(self.agent / 'work.lock')
            self.open_elsewhere()
        time.sleep(0.5)
        self.assertEqual(self.read('synced'), '')
        (self.agent / 'open/SingletonLock').unlink()
        self.assertEqual(first.wait(20), 0)
        self.assertEqual(self.saved(), 'good')

    def test_a_chrome_that_opens_during_the_copy_is_copied_again_once_closed(self):
        pause = self.hold('pause-sync')
        first = self.begin(SIGN_IN, SITE='torn')
        self.until((self.root / 'paused-sync').exists)
        self.open_elsewhere()
        pause.unlink()
        time.sleep(0.5)
        self.assertFalse((self.agent / 'saved').exists())
        (self.agent / 'open/Default/Cookies').write_text('whole')
        (self.agent / 'open/SingletonLock').unlink()
        self.assertEqual(first.wait(20), 0)
        self.assertEqual(self.saved(), 'whole')

    def test_a_chrome_that_relaunches_itself_is_saved_when_the_new_one_closes(self):
        self.program = self.write_program(
            ('sleep "$relaunch_wait"', 'until [ -e "$ROOT/relaunched" ]; do sleep 0.05; done'))
        self.assertEqual(self.begin(SIGN_IN, SITE='before', RELAUNCH='after').wait(20), 0)
        self.assertEqual(self.saved(), 'after')

    def test_a_lock_left_by_a_crash_does_not_look_open(self):
        (self.agent / 'open/Default').mkdir(parents=True)
        (self.agent / 'open/SingletonLock').symlink_to(f'host-{os.getpid()}')
        self.assertEqual(self.start(CLEAR, REPLY='yes').returncode, 0)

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

    def test_a_half_made_profile_that_cannot_be_deleted_is_not_used(self):
        self.undeletable(self.profile().with_name('google-chrome.new'))
        result = self.start(thread=THREAD)
        self.assertEqual((result.returncode, result.stdout), (1, ''))
        self.assertFalse(self.profile().exists())

    def test_an_old_copy_that_cannot_be_deleted_is_neither_saved_nor_passed_over(self):
        self.start(SIGN_IN, SITE='good')
        hold = self.hold('hold')
        first = self.begin(SIGN_IN, SITE='new', HOLD=str(hold))
        self.until(lambda: (self.agent / 'open/Default/Cookies').read_text() == 'new')
        self.undeletable(self.agent / 'saved.new')
        hold.unlink()
        self.assertEqual(first.wait(20), 1)
        self.assertEqual(self.saved(), 'good')
        self.assertFalse((self.agent / 'saved/Default/IndexedDB/old').exists())
        starts = self.read('log').count('started')
        self.assertEqual(self.start(SIGN_IN).returncode, 1)
        self.assertEqual(self.read('log').count('started'), starts)
        self.assertIn('could not be deleted', self.read('told'))
        self.assertEqual(self.start(CLEAR, REPLY='yes').returncode, 1)
        self.assertIn("Could not clear the Agent's sign-ins", self.read('told'))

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

    def test_clearing_asks_first_and_leaves_new_threads_signed_out(self):
        self.start(SIGN_IN, SITE='good')
        self.start(thread='t-before')
        for reply in ('', 'y', 'no'):
            self.assertEqual(self.start(CLEAR, REPLY=reply).returncode, 0)
            self.assertEqual(self.saved(), 'good')
        self.assertIn('bookmarks, history and settings', self.read('asked'))
        self.assertIn('--app-id=google-chrome-agent', self.read('asked'))
        result = self.start(CLEAR, REPLY='yes')
        self.assertEqual((result.returncode, result.stdout), (0, ''), result.stderr)
        self.assertEqual(sorted(p.name for p in self.agent.iterdir()), ['lock', 'run.lock', 'work.lock'])
        self.start(thread=THREAD)
        self.assertFalse((self.profile() / 'Default/Cookies').exists())
        self.assertEqual(self.cookie('t-before'), 'good')

    def test_a_question_that_cannot_be_shown_clears_nothing_and_says_so(self):
        self.start(SIGN_IN, SITE='good')
        result = self.start(CLEAR)
        self.assertEqual(result.returncode, 1)
        self.assertIn('Nothing was cleared', result.stderr)
        self.assertEqual(self.saved(), 'good')

    def test_a_clear_stopped_while_deleting_leaves_nothing_a_thread_copies(self):
        self.start(SIGN_IN, SITE='good')
        shutil.copytree(self.agent / 'saved', self.agent / 'saved.old')
        pause = self.hold('pause-rm')
        clear = self.begin(CLEAR, REPLY='yes')
        self.until((self.root / 'paused-rm').exists)
        self.assertEqual(self.begin(thread='t-during').wait(20), 0)
        self.end(clear)
        pause.unlink()
        self.assertTrue((self.agent / 'cleared/saved').exists())
        self.start(thread=THREAD)
        self.assertFalse((self.profile() / 'Default/Cookies').exists())
        self.assertEqual(self.start(SIGN_IN, SITE='again').returncode, 0)
        self.assertFalse((self.agent / 'cleared').exists())
        self.assertEqual(self.saved(), 'again')

    def test_a_clear_waits_for_the_window_to_close(self):
        hold = self.hold('hold')
        first = self.begin(SIGN_IN, SITE='good', HOLD=str(hold))
        self.until((self.agent / 'open/Local State').exists)
        result = self.start(CLEAR, REPLY='yes')
        self.assertEqual(result.returncode, 1)
        self.assertIn("The Agent's Chrome is open", result.stderr)
        hold.unlink()
        self.assertEqual(first.wait(20), 0)
        self.assertEqual(self.saved(), 'good')

    def test_threads_read_the_saved_copy_together_and_never_during_a_swap(self):
        self.start(SIGN_IN, SITE='good')
        with open(self.agent / 'lock', 'a') as lock:
            fcntl.flock(lock, fcntl.LOCK_SH)
            self.assertEqual(self.begin(thread='t-a').wait(10), 0)
            fcntl.flock(lock, fcntl.LOCK_EX)
            waiting = self.begin(thread='t-b')
            time.sleep(0.4)
            self.assertIsNone(waiting.poll())
            fcntl.flock(lock, fcntl.LOCK_UN)
            self.assertEqual(waiting.wait(10), 0)
        self.assertEqual(self.cookie('t-b'), 'good')

    def test_a_missing_lock_file_does_not_stop_a_thread(self):
        self.start(SIGN_IN, SITE='good')
        (self.agent / 'lock').unlink()
        self.assertEqual(self.start(thread=THREAD).returncode, 0)
        self.assertEqual(self.cookie(), 'good')

    def test_a_thread_and_a_program_the_bus_started_are_refused_the_persons_actions(self):
        self.start(SIGN_IN, SITE='good')
        for action in (SIGN_IN, CLEAR):
            result = self.start(action, thread=THREAD, SITE='bad', REPLY='yes')
            self.assertEqual((result.returncode, result.stdout), (64, ''))
        group = self.root / 'cgroup'
        self.program = self.write_program(('/proc/self/cgroup', str(group)))
        for path in ('/crowbar-lever/threads/t-0123456789ab', '/crowbar-bus', '/crowbar-bus/below',
                     '/crowbar-bus (deleted)'):
            group.write_text(f'0::{path}\n')
            self.assertEqual(self.start(CLEAR, REPLY='yes').returncode, 64, path)
            self.assertEqual((self.agent / 'saved/Default/Cookies').read_text(), 'good')
        group.write_text('0::/crowbar-bus-other\n')
        self.assertEqual(self.start(CLEAR, REPLY='yes').returncode, 0)

    def test_a_profile_that_is_a_link_is_not_followed(self):
        elsewhere = self.root / 'elsewhere'
        elsewhere.mkdir()
        self.profile().parent.mkdir(parents=True)
        self.profile().symlink_to(elsewhere)
        result = self.start(thread=THREAD)
        self.assertEqual((result.returncode, result.stdout), (64, ''))
        self.start(SIGN_IN, SITE='good')
        shutil.rmtree(self.agent / 'saved')
        (self.agent / 'saved').symlink_to(self.person)
        self.start(thread='t-other')
        self.assertFalse((self.profile('t-other') / 'Default/Cookies').exists())

    def test_a_link_in_the_saved_copy_is_not_followed(self):
        self.start(SIGN_IN, SITE='good')
        cookies = self.agent / 'saved/Default/Cookies'
        cookies.unlink()
        cookies.symlink_to(self.person / 'Default/Cookies')
        self.assertEqual(self.start(thread='t-a').returncode, 0)
        self.assertFalse(os.path.lexists(self.profile('t-a') / 'Default/Cookies'))
        shutil.rmtree(self.agent / 'saved/Default')
        (self.agent / 'saved/Default').symlink_to(self.person / 'Default')
        self.assertEqual(self.start(thread='t-b').returncode, 1)
        self.assertFalse(self.profile('t-b').exists())

    def test_a_profile_that_becomes_a_link_while_a_start_waits_is_refused(self):
        self.start(thread=THREAD)
        shutil.rmtree(self.profile())
        with open(self.profile().parent / 'google-chrome.lock', 'a') as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            waiting = self.begin(thread=THREAD)
            self.until_waiting(self.profile().parent / 'google-chrome.lock')
            self.profile().symlink_to(self.person)
        self.assertEqual(waiting.wait(10), 1)


@unittest.skipUnless(shutil.which('dash'), 'dash, the shell Base runs it with, is not installed')
class GoogleChromeStartUnderDash(GoogleChromeStart):
    shell = 'dash'


if __name__ == '__main__':
    unittest.main()
