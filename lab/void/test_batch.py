"""Several desktop scenarios from one fresh build: isolation, evidence and staleness."""
from contextlib import redirect_stderr, redirect_stdout
import io
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import threading
import unittest
from unittest.mock import patch

import batch
import desktop_check
import desktop_session
import disks
import guest
import test_guest

REAL_OUTPUT = subprocess.check_output
IMAGE = b'the Base image'
IDENTITY = ('-c', 'user.name=Test', '-c', 'user.email=test@example.org')


class Batches(test_guest.GuestFixture):
    def setUp(self):
        super().setUp()
        self.enterContext(patch.object(guest, 'ROOT', self.root))
        self.enterContext(patch.object(guest.subprocess, 'check_output', REAL_OUTPUT))
        self.enterContext(patch.object(self.base, 'preflight'))
        self.enterContext(patch.object(guest.Guest, 'wait_ssh'))
        self.enterContext(patch.object(desktop_session.DesktopSession, 'diagnostics'))
        self.enterContext(patch.object(guest, 'build_base', self.build))
        self.enterContext(patch.object(self.base, 'run', self.boot))
        self.enterContext(patch.object(guest.Guest, 'ssh', side_effect=OSError('no answer')))
        (self.root / '.gitignore').write_text('.lab/\nfirmware/\n')
        (self.root / 'tracked').write_text('one\n')
        self.git('init', '-q')
        self.commit('first')
        self.builds, self.guests, self.booted = 0, [], []
        self.on_build = self.on_boot = lambda: None

    def git(self, *arguments):
        subprocess.run(['git', *IDENTITY, *arguments], cwd=self.root, check=True, capture_output=True)

    def commit(self, message):
        self.git('add', '-A')
        self.git('commit', '-q', '-m', message)

    def replace_image(self, content=IMAGE):
        part = self.base.BASE_DISK.with_suffix('.part')
        part.write_bytes(content)
        part.replace(self.base.BASE_DISK)

    def build(self, log, build=True):
        self.assertTrue(build)
        self.builds += 1
        self.replace_image()
        Path(log).write_text(f'built\n{self.base.image.image_file(self.base.BASE_DISK)}\n')
        self.on_build()
        return {'crowbaros-shell': 'deadbeef'}

    def boot(self, *command, pass_fds=()):
        child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'], pass_fds=pass_fds)
        reaper = threading.Thread(target=child.wait)
        reaper.start()
        self.addCleanup(reaper.join)
        self.addCleanup(child.kill)
        self.guests.append(child)
        Path(command[command.index('-pidfile') + 1]).write_text(f'{child.pid}\n')
        self.on_boot()

    def scenario(self, name, passes=True, then=lambda session: None):
        def run(session, built):
            vm = session.guest
            with vm.disk.open('rb') as disk:
                self.booted.append((name, disk.read(len(IMAGE)), vm.nvram.read_bytes(), built))
            for path in (vm.disk, vm.nvram):
                with path.open('r+b') as stream:
                    stream.write(f'{name} was here'.encode())
            (vm.work / 'capture.png').write_text(name)
            session.record(name, passes)
            then(session)
        return run

    def main(self, *arguments, **scenarios):
        out = io.StringIO()
        with patch.dict(desktop_check.ONLY, scenarios), patch('sys.argv', ['desktop_check.py', *arguments]), \
                redirect_stdout(out), redirect_stderr(out):
            try:
                code = desktop_check.main()
            except BaseException as error:
                code = error
        self.said = out.getvalue()
        return code

    def summary(self):
        found = list((self.root / '.lab/void-desktop-batches').glob('*/batch.json'))
        self.assertEqual(len(found), 1)
        return json.loads(found[0].read_text())

    def results(self):
        return [row['result'] for row in self.summary()['scenarios']]

    def assert_guests_stopped(self, count):
        self.assertEqual(len(self.guests), count)
        for child in self.guests:
            self.assertEqual(child.wait(5), -signal.SIGTERM)

    def test_each_scenario_boots_the_pinned_image_whatever_the_one_before_did(self):
        code = self.main('--only', 'editor,portal,drafts', editor=self.scenario('editor'),
                         portal=self.scenario('portal'), drafts=self.scenario('drafts'))
        self.assertEqual(code, 0, self.said)
        self.assertEqual(self.builds, 1)
        built = {'crowbaros-shell': 'deadbeef'}
        self.assertEqual(self.booted, [(name, IMAGE, b'OVMF variables', built) for name in ('editor', 'portal', 'drafts')])
        self.assertEqual(self.base.BASE_DISK.read_bytes(), IMAGE)
        self.assert_guests_stopped(3)
        summary = self.summary()
        self.assertEqual(summary['build']['options'], ['--lab-account'])
        self.assertEqual(summary['build']['image_sha256'], self.base.sha256(self.base.BASE_DISK))
        runs = [Path(row['run']) for row in summary['scenarios']]
        self.assertEqual(len(set(runs)), 3)
        for run, name in zip(runs, ('editor', 'portal', 'drafts')):
            self.assertEqual(json.loads((run / 'run.json').read_text())['build'], summary['build'])
            self.assertIn(summary['build']['image_sha256'], (run / 'desktop.log').read_text())
            self.assertEqual([row['name'] for row in json.loads((run / 'results.json').read_text())], [name])
            self.assertEqual((run / 'capture.png').read_text(), name)
            self.assertFalse((run / 'disk.raw').exists())

    def test_a_failure_keeps_its_disk_and_the_rest_still_run(self):
        released = []

        def release(session):
            failed = json.loads(next((self.root / '.lab/void-desktop-batches').glob('*/batch.json')).read_text())
            with disks.claim(str(Path(failed['scenarios'][0]['run']).relative_to(self.root / '.lab'))) as claimed:
                released.append(claimed.name)

        code = self.main('--only', 'editor,portal', editor=self.scenario('editor', passes=False),
                         portal=self.scenario('portal', then=release))
        self.assertEqual(len(released), 1, self.said)
        self.assertEqual((code, self.results()), (1, ['failed', 'passed']))
        first, second = (Path(row['run']) for row in self.summary()['scenarios'])
        self.assertTrue((first / 'disk.raw').exists())
        self.assertTrue((first / 'results.json').exists())
        self.assertFalse((second / 'disk.raw').exists())
        self.assert_guests_stopped(2)

    def test_an_interruption_stops_the_guest_and_the_batch_and_keeps_the_disk(self):
        def interrupt(session):
            raise KeyboardInterrupt

        def terminate(session):
            signal.getsignal(signal.SIGTERM)(signal.SIGTERM, None)

        for then, error in ((interrupt, KeyboardInterrupt), (terminate, SystemExit)):
            with self.subTest(error=error.__name__):
                code = self.main('--only', 'editor,portal', editor=self.scenario('editor', then=then),
                                 portal=self.scenario('portal'))
                self.assertIsInstance(code, error)
                self.assertEqual(self.results(), ['interrupted', 'not run'])
                row = self.summary()['scenarios'][0]
                self.assertTrue((Path(row['run']) / 'disk.raw').exists())
                self.assertFalse(json.loads((Path(row['run']) / 'results.json').read_text())[-1]['passed'])
                self.assert_guests_stopped(1)
                self.guests.clear()
                subprocess.run(['rm', '-r', self.root / '.lab/void-desktop-batches'], check=True)

    def test_a_change_between_scenarios_stops_the_batch(self):
        def edit():
            (self.root / 'tracked').write_text('two\n')

        def untracked():
            (self.root / 'new').write_text('two\n')

        def edit_again():
            (self.root / 'draft').write_text('three\n')

        def commit():
            edit()
            self.commit('second')

        def options():
            self.enterContext(patch.object(guest, 'BUILD_OPTIONS', ('--lab-account', '--force')))

        def write_image():
            with self.base.BASE_DISK.open('r+b') as stream:
                stream.write(b'x')

        for change, reason in ((edit, 'the dirty state'), (untracked, 'an uncommitted file'),
                               (edit_again, 'an uncommitted file'), (commit, 'the revision'),
                               (self.replace_image, 'the image'), (write_image, 'the image'),
                               (self.base.BASE_DISK.unlink, 'the image'), (options, 'the build options')):
            with self.subTest(change=getattr(change, '__name__', reason)):
                self.git('reset', '-q', '--hard')
                self.git('clean', '-qfd')
                if change is edit_again:
                    (self.root / 'draft').write_text('two\n')
                self.booted.clear()
                code = self.main('--only', 'editor,portal', portal=self.scenario('portal'),
                                 editor=self.scenario('editor', then=lambda session: change()))
                self.assertEqual((code, self.results()), (1, ['passed', 'not run']))
                self.assertIn(reason, self.summary()['stopped'])
                self.assertEqual([row[0] for row in self.booted], ['editor'])
                subprocess.run(['rm', '-r', self.root / '.lab/void-desktop-batches'], check=True)

    def test_a_change_while_a_scenario_waits_or_copies_the_image_boots_nothing_and_stops_the_batch(self):
        def edit():
            (self.root / 'tracked').write_text('two\n')

        def on_call(number, target, name, change):
            real, calls = getattr(target, name), []

            def call(*arguments, **options):
                calls.append(name)
                if len(calls) == number:
                    change()
                return real(*arguments, **options)
            return patch.object(target, name, call)

        for number, results in ((1, ['failed', 'not run']), (2, ['passed', 'failed'])):
            for target, name in ((guest.capacity, 'reserve'), (guest.base_vm, 'prepare_disk')):
                for change, reason in ((self.replace_image, 'the image'), (edit, 'the dirty state')):
                    with self.subTest(scenario=number, during=name, reason=reason):
                        self.git('reset', '-q', '--hard')
                        self.guests.clear()
                        with on_call(number, target, name, change), \
                                patch.object(desktop_session.DesktopSession, 'diagnostics') as diagnostics:
                            code = self.main('--only', 'editor,portal', editor=self.scenario('editor'),
                                             portal=self.scenario('portal'))
                        self.assertEqual((code, self.results()), (1, results))
                        self.assert_guests_stopped(number - 1)
                        self.assertEqual(diagnostics.call_count, number - 1)
                        summary = self.summary()
                        self.assertIn(reason, summary['stopped'])
                        run = Path(summary['scenarios'][number - 1]['run'])
                        self.assertIn(reason, json.loads((run / 'results.json').read_text())[0]['detail'])
                        with disks.claim(str(run.relative_to(self.root / '.lab'))):
                            pass
                        subprocess.run(['rm', '-r', self.root / '.lab/void-desktop-batches'], check=True)

    def test_an_edit_during_the_build_boots_nothing(self):
        self.on_build = lambda: (self.root / 'tracked').write_text('two\n')
        code = self.main('--only', 'editor,portal', editor=self.scenario('editor'), portal=self.scenario('portal'))
        self.assertEqual((code, self.results(), self.guests), (1, ['not run', 'not run'], []))
        self.assertIn('Changed since it began', self.summary()['stopped'])

    def test_an_image_another_build_put_there_before_it_was_pinned_boots_nothing(self):
        self.on_build = lambda: self.replace_image(b'another image')
        code = self.main('--only', 'editor,portal', editor=self.scenario('editor'), portal=self.scenario('portal'))
        self.assertEqual((code, self.results(), self.guests), (1, ['not run', 'not run'], []))
        self.assertIn('Another build replaced it', self.summary()['stopped'])

    def test_a_guest_that_does_not_stop_fails_its_scenario_and_ends_the_batch(self):
        with patch.object(guest.Guest, '_stop'):
            code = self.main('--only', 'editor,portal', editor=self.scenario('editor'), portal=self.scenario('portal'))
        self.assertEqual((code, self.results(), len(self.guests)), (1, ['failed', 'not run'], 1))
        self.assertIn('The guest of editor did not stop', self.summary()['stopped'])
        run = Path(self.summary()['scenarios'][0]['run'])
        self.assertTrue((run / 'disk.raw').exists())
        self.assertEqual([row['passed'] for row in json.loads((run / 'results.json').read_text())], [True, False])

    def test_interruptions_during_cleanup_still_stop_the_guest_and_finish_the_record(self):
        stop_guest = guest.base_vm.stop_guest

        def stopping(number):
            def stop(*arguments, **options):
                signal.raise_signal(number)
                signal.raise_signal(number)
                return stop_guest(*arguments, **options)
            return patch.object(guest.base_vm, 'stop_guest', stop)

        def writing(number):
            write_results = desktop_session.DesktopSession.write_results

            def write(session, path):
                signal.raise_signal(number)
                write_results(session, path)
            return patch.object(desktop_session.DesktopSession, 'write_results', write)

        def diagnosing(number):
            return patch.object(desktop_session.DesktopSession, 'diagnostics', lambda _: signal.raise_signal(number))

        for during in (stopping, writing, diagnosing):
            for number, error in ((signal.SIGINT, KeyboardInterrupt), (signal.SIGTERM, SystemExit)):
                with self.subTest(during=during.__name__, signal=number.name):
                    with during(number):
                        code = self.main('--only', 'editor,portal', editor=self.scenario('editor'),
                                         portal=self.scenario('portal'))
                    self.assertIsInstance(code, error)
                    self.assertEqual(self.results(), ['interrupted', 'not run'])
                    self.assert_guests_stopped(1)
                    self.guests.clear()
                    run = Path(self.summary()['scenarios'][0]['run'])
                    rows = json.loads((run / 'results.json').read_text())
                    self.assertEqual([row['passed'] for row in rows], [True, False])
                    self.assertTrue((run / 'disk.raw').exists())
                    with disks.claim(str(run.relative_to(self.root / '.lab'))):
                        pass
                    subprocess.run(['rm', '-r', self.root / '.lab/void-desktop-batches'], check=True)

    def test_an_ignored_interrupt_during_the_shutdown_changes_nothing(self):
        stop_guest = guest.base_vm.stop_guest

        def stop(*arguments, **options):
            signal.raise_signal(signal.SIGINT)
            return stop_guest(*arguments, **options)
        self.addCleanup(signal.signal, signal.SIGINT, signal.signal(signal.SIGINT, signal.SIG_IGN))
        with patch.object(guest.base_vm, 'stop_guest', stop):
            code = self.main('--only', 'editor,portal', editor=self.scenario('editor'), portal=self.scenario('portal'))
        self.assertEqual((code, self.results()), (0, ['passed', 'passed']))

    def test_results_that_cannot_be_written_still_let_go_of_the_run(self):
        with patch.object(desktop_session.DesktopSession, 'write_results', side_effect=OSError('no space')):
            code = self.main('--only', 'editor', editor=self.scenario('editor'))
        self.assertIsInstance(code, OSError)
        self.assert_guests_stopped(1)
        run, = (self.root / '.lab/void-desktop-checks').iterdir()
        with disks.claim(f'void-desktop-checks/{run.name}'):
            pass

    def test_a_failed_build_boots_nothing_and_names_its_log(self):
        with patch.object(guest, 'build_base', side_effect=RuntimeError("Base's build failed; see build.log")):
            code = self.main('--only', 'editor,portal', editor=self.scenario('editor'), portal=self.scenario('portal'))
        self.assertEqual((code, self.results(), self.guests), (1, ['not run', 'not run'], []))
        self.assertIn('see build.log', self.said)

    def test_a_batch_refuses_a_cached_build_a_profile_a_repeat_and_an_unknown_scenario(self):
        for arguments in (['--only', 'editor,portal', '--no-build'], ['--only', 'editor,editor'], ['--only', 'editor,'],
                          ['--only', 'editor,launch-timing'], ['--only', 'editor, portal'],
                          ['--only', 'notifications,editor', '--profile', 'compact']):
            with self.subTest(arguments=arguments):
                code = self.main(*arguments, editor=self.scenario('editor'), portal=self.scenario('portal'))
                self.assertIsInstance(code, SystemExit)
                self.assertEqual((code.code, self.builds, self.guests), (2, 0, []))

    def test_one_scenario_still_builds_for_itself(self):
        self.assertEqual(self.main('--only', 'editor', editor=self.scenario('editor')), 0)
        self.assertFalse((self.root / '.lab/void-desktop-batches').exists())
        run, = (self.root / '.lab/void-desktop-checks').iterdir()
        self.assertTrue((run / 'build.log').exists())
        self.assertNotIn('build', json.loads((run / 'run.json').read_text()))


class Sources(unittest.TestCase):
    def test_the_state_of_this_checkout_can_be_read_twice_the_same(self):
        if not os.path.lexists(batch.void_base.ROOT / '.git'):
            self.skipTest('not a checkout')
        self.assertEqual(batch.source_state(), batch.source_state())


if __name__ == '__main__':
    unittest.main()
