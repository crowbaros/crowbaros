import contextlib
import fcntl
import io
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import capacity
import outputs

BASE = Path(__file__).resolve().parent


class Fixture(unittest.TestCase):
    """Folders shaped like Cargo's, in a new temporary folder with records of their own."""

    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.env = {outputs.FOLDER_SETTING: str(self.root / 'records'), 'CROWBAR_CAPACITY_DIR': str(self.root / 'room')}
        self.enterContext(mock.patch.dict(os.environ, self.env))
        for name in (outputs.SETTING, 'GITHUB_ACTIONS', 'CROWBAR_CAPACITY', capacity.HELD):
            os.environ.pop(name, None)
        self.records = outputs.Records()
        self.checkout = self.root / 'checkout'
        self.checkout.mkdir()
        self.folder = self.root / 'external/target'

    def claim(self, folder=None, checkout=None):
        return outputs.claim(self.records, folder or self.folder, 'target', checkout or self.checkout)

    def build(self, folder=None, checkout=None):
        """Mark a folder and fill it as a build would. Returns its ID."""
        folder = folder or self.folder
        with self.claim(folder, checkout):
            debug = folder / 'debug'
            self.assertIn(b'Signature: 8a477f597d28d172789f06886806bc55', (folder / outputs.TAG).read_bytes())
            for below in ('deps', 'incremental/app-1', '.fingerprint/app-1', 'build/app-1/out', 'examples'):
                (debug / below).mkdir(parents=True)
            (folder / 'tmp').mkdir()
            (folder / '.rustc_info.json').write_text('{}')
            for lock in ('.cargo-lock', '.cargo-build-lock'):
                (debug / lock).touch()
            (debug / 'deps/app-1').write_bytes(b'x' * 100_000)
            os.link(debug / 'deps/app-1', debug / 'app')
            (debug / 'app.d').write_text(f'{debug}/app: /src/main.rs\n')
            (debug / 'examples/stub-2').write_text('stub')
            (debug / 'examples/stub-2.d').write_text(f'{debug}/examples/stub-2: /src/stub.rs\n\n/src/stub.rs:\n')
        return json.loads((folder / outputs.MARKER).read_text())['id']

    def tree(self, folder=None):
        folder = folder or self.folder
        return {str(path.relative_to(folder)): path.lstat().st_ino for path in folder.rglob('*')}

    def assert_kept(self, identifier, reason):
        before = self.tree()
        with self.assertRaisesRegex(outputs.Keep, reason):
            outputs.release(self.records, identifier, remove=True)
        after = self.tree()
        if outputs.TRASH + identifier not in before:
            after.pop(outputs.TRASH + identifier, None)
        self.assertEqual(before, after)


class Release(Fixture):
    def test_a_dry_run_removes_nothing_and_a_release_removes_the_whole_output(self):
        identifier = self.build()
        before = self.tree()
        plan = outputs.release(self.records, identifier)
        self.assertEqual(plan.kept, [])
        self.assertGreaterEqual(plan.allocated(), 100_000)
        self.assertEqual(plan.linked(), 0)
        self.assertEqual(self.tree(), before)
        outputs.release(self.records, identifier, remove=True)
        self.assertFalse(self.folder.exists())
        self.assertEqual(self.records.all(), [])
        with self.assertRaisesRegex(outputs.Keep, 'no build recorded it'):
            outputs.release(self.records, identifier, remove=True)

    def test_the_command_only_removes_when_asked(self):
        identifier = self.build()
        for words, status, there in ((['list'], 0, True), (['release', identifier], 0, True),
                                     (['release', identifier, '--remove'], 0, False),
                                     (['release', identifier, '--remove'], 1, False)):
            with self.subTest(words), contextlib.redirect_stdout(io.StringIO()) as shown:
                self.assertEqual(outputs.main(words), status)
                self.assertEqual(self.folder.exists(), there)
                self.assertIn(identifier, shown.getvalue()) if there else None

    def test_everything_cargo_did_not_write_stays(self):
        identifier = self.build()
        personal = ['notes.txt', 'debug/notes.d', 'debug/app.txt', 'debug/examples/plan.md', 'debug/mine/source.rs',
                    'images/guest.qcow2', 'doc/index.html', 'tmp/record.json', '.lab/disk.img']
        for name in personal:
            (self.folder / name).parent.mkdir(parents=True, exist_ok=True)
            (self.folder / name).write_text('mine: yes\n')
        plan = outputs.release(self.records, identifier, remove=True)
        self.assertEqual(len(plan.kept), len(personal))
        left = {str(path.relative_to(self.folder)) for path in self.folder.rglob('*') if path.is_file()}
        self.assertEqual(left, {*personal, outputs.MARKER, outputs.TAG})
        again = outputs.release(self.records, identifier, remove=True)
        self.assertEqual(again.parts, [])
        self.assertEqual({str(path.relative_to(self.folder)) for path in self.folder.rglob('*') if path.is_file()}, left)

    def test_a_checkout_or_another_output_inside_cargos_folders_keeps_that_folder(self):
        identifier = self.build()
        (self.folder / 'debug/build/app-1/out/.git').mkdir()
        (self.folder / 'debug/deps/other').mkdir()
        (self.folder / 'debug/deps/other' / outputs.MARKER).write_text('{}')
        plan = outputs.release(self.records, identifier, remove=True)
        self.assertEqual({name for name, _ in plan.kept}, {'debug/build', 'debug/deps'})
        self.assertTrue((self.folder / 'debug/deps/app-1').exists())
        self.assertFalse((self.folder / 'debug/incremental').exists())

    def test_a_program_without_a_dependency_list_is_known_by_the_name_the_workspace_gives_it(self):
        identifier = self.build()
        for name in ('server', 'letter'):
            (self.folder / 'debug' / name).write_text(name)
        self.assertEqual([name for name, _ in outputs.release(self.records, identifier).kept],
                         ['debug/letter', 'debug/server'])
        outputs.claim(self.records, self.folder, 'target', self.checkout, {'server'}).close()
        outputs.claim(self.records, self.folder, 'target', self.checkout, {'client'}).close()
        self.assertEqual(self.records.read(identifier)['programs'], ['client', 'server'])
        self.assertEqual([name for name, _ in outputs.release(self.records, identifier, remove=True).kept], ['debug/letter'])
        self.assertEqual((self.folder / 'debug/letter').read_text(), 'letter')

    def test_a_folder_mounted_inside_is_kept_on_the_same_filesystem_too(self):
        identifier = self.build()
        outside, inside = self.root / 'personal', self.folder / 'debug/build/app-1/out'
        outside.mkdir()
        (outside / 'letter').write_text('mine')
        namespace = ['unshare', '--user', '--map-root-user', '--mount']
        if subprocess.run([*namespace, 'true'], capture_output=True).returncode:
            self.skipTest('needs a user namespace')
        code = ('import outputs, sys\nplan = outputs.release(outputs.Records(), sys.argv[1], remove=True)\n'
                'print(plan.kept)\n')
        done = subprocess.run([*namespace, 'sh', '-c', 'mount --bind "$1" "$2" && exec "$3" -c "$4" "$5"', 'sh',
                               outside, inside, sys.executable, code, identifier], capture_output=True, text=True,
                              env=dict(os.environ, PYTHONPATH=str(BASE)))
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual((outside / 'letter').read_text(), 'mine')
        self.assertIn("('debug/build', 'another folder is mounted in it')", done.stdout)
        self.assertFalse((self.folder / 'debug/deps').exists())

    def test_links_are_removed_and_never_followed(self):
        identifier = self.build()
        outside = self.root / 'personal'
        outside.mkdir()
        (outside / 'letter').write_text('mine')
        os.link(outside / 'letter', self.folder / 'debug/deps/letter')
        (self.folder / 'debug/deps/link').symlink_to(outside)
        (self.folder / 'debug/build/app-1/out/link').symlink_to(outside / 'letter')
        plan = outputs.release(self.records, identifier, remove=True)
        self.assertGreater(plan.linked(), 0)
        self.assertEqual((outside / 'letter').read_text(), 'mine')
        self.assertFalse(self.folder.exists())

    def test_a_link_in_the_path_is_refused(self):
        for name in ('external', 'external/target'):
            with self.subTest(name):
                self.folder = self.root / name.replace('external', f'place{len(name)}') / 'target'
                identifier = self.build()
                moved = self.folder.parent if name == 'external' else self.folder
                real = moved.rename(self.root / f'real{len(name)}')
                moved.symlink_to(real)
                before = self.tree(real)
                with self.assertRaisesRegex(outputs.Keep, 'a link is in its path'):
                    outputs.release(self.records, identifier, remove=True)
                self.assertEqual(self.tree(real), before)

    def test_a_folder_that_is_not_the_recorded_one_is_kept(self):
        identifier = self.build()
        mark = (self.folder / outputs.MARKER).read_text()
        self.folder.rename(self.root / 'old')
        with self.assertRaisesRegex(outputs.Keep, 'no longer there'):
            outputs.release(self.records, identifier, remove=True)
        shutil.copytree(self.root / 'old', self.folder)
        self.assertEqual((self.folder / outputs.MARKER).read_text(), mark)
        self.assert_kept(identifier, 'another folder is there now')

    def test_marks_that_are_gone_damaged_or_changed_keep_the_output(self):
        for change, reason in ((lambda mark: mark.unlink(), 'mark is gone'),
                               (lambda mark: mark.write_text('{'), 'does not match'),
                               (lambda mark: mark.write_text(mark.read_text().replace('"kind": "target"', '"kind": "x"')),
                                'does not match'),
                               (lambda mark: os.link(mark, mark.with_name('second')), 'does not match'),
                               (lambda mark: (mark.unlink(), mark.symlink_to(self.checkout)), 'mark is gone')):
            with self.subTest(reason):
                self.folder = self.root / f'external/{time.monotonic_ns()}'
                identifier = self.build()
                change(self.folder / outputs.MARKER)
                self.assert_kept(identifier, reason)

    def test_an_output_is_released_by_name_whatever_became_of_its_checkout(self):
        identifier = self.build()
        shutil.rmtree(self.checkout)
        with contextlib.redirect_stdout(io.StringIO()) as shown:
            outputs.main(['list'])
        self.assertIn('which is gone or replaced', shown.getvalue())
        self.assertTrue(self.folder.exists())
        outputs.release(self.records, identifier, remove=True)
        self.assertFalse(self.folder.exists())


    def test_records_of_outputs_that_went_away_are_dropped(self):
        inside, outside = self.build(self.checkout / 'target'), self.build()
        for folder in (self.checkout, self.folder):
            shutil.rmtree(folder)
        for words, left in ((['list'], [outside]), (['release', outside], [outside]), (['release', outside, '--remove'], [])):
            with self.subTest(words), contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(outputs.main(words), 0)
                self.assertEqual([record['id'] for record in self.records.all()], left)
        self.assertIsNone(self.records.read(inside))


class Ownership(Fixture):
    def test_a_folder_that_already_holds_something_is_never_marked(self):
        self.folder.mkdir(parents=True)
        (self.folder / 'debug').mkdir()
        self.assertIsNone(self.claim())
        self.assertEqual(list(self.folder.iterdir()), [self.folder / 'debug'])
        self.assertEqual(self.records.all(), [])

    def test_an_output_two_checkouts_used_is_kept(self):
        identifier = self.build()
        other = self.root / 'other'
        other.mkdir()
        self.claim(checkout=other).close()
        self.assert_kept(identifier, 'more than one checkout')
        self.claim().close()
        self.assert_kept(identifier, 'more than one checkout')

    def test_a_new_checkout_at_the_same_path_is_another_owner(self):
        identifier = self.build()
        self.checkout.rename(self.root / 'elsewhere')
        self.checkout.mkdir()
        self.claim().close()
        self.assert_kept(identifier, 'more than one checkout')

    def test_an_output_that_moved_with_its_checkout_is_kept(self):
        self.folder = self.checkout / 'target'
        identifier = self.build()
        moved = self.checkout.rename(self.root / 'moved')
        with self.assertRaisesRegex(outputs.Keep, 'no longer there'):
            outputs.release(self.records, identifier, remove=True)
        self.claim(moved / 'target', moved).close()
        self.assertTrue((moved / 'target/debug/app').exists())

    def test_a_cleaned_folder_gets_a_new_record_in_place_of_the_old(self):
        first = self.build()
        shutil.rmtree(self.folder)
        second = self.build()
        self.assertNotEqual(first, second)
        self.assertEqual([record['id'] for record in self.records.all()], [second])


class Idle(Fixture):
    def test_a_running_build_keeps_its_output_and_another_build_may_join_it(self):
        identifier = self.build()
        with self.claim(), self.claim():
            self.assert_kept(identifier, 'a build is using it')
        outputs.release(self.records, identifier, remove=True)

    def test_a_cargo_that_was_not_recorded_keeps_the_output(self):
        identifier = self.build()
        for name in ('.cargo-lock', '.cargo-build-lock'):
            with self.subTest(name), open(self.folder / 'debug' / name) as lock:
                fcntl.flock(lock, fcntl.LOCK_SH)
                self.assert_kept(identifier, 'Cargo is using it')

    def test_a_program_that_runs_from_or_stands_in_the_output_keeps_it(self):
        identifier = self.build()
        shutil.copyfile(shutil.which('sleep'), self.folder / 'debug/deps/app-1')
        (self.folder / 'debug/deps/app-1').chmod(0o700)
        for words, place in (([self.folder / 'debug/app', '60'], '/'), (['sleep', '60'], self.folder / 'debug/deps')):
            with self.subTest(words), subprocess.Popen(words, cwd=place) as program:
                try:
                    self.assert_kept(identifier, 'is using it')
                finally:
                    program.kill()

    def test_a_program_that_only_maps_a_file_or_runs_its_other_name_keeps_the_output(self):
        identifier = self.build()
        shutil.copyfile(shutil.which('sleep'), self.folder / 'debug/deps/app-1')
        (self.folder / 'debug/deps/app-1').chmod(0o700)
        os.link(self.folder / 'debug/deps/app-1', self.root / 'elsewhere')
        maps = ('import mmap, sys, time\nextra = {"trackfd": False} if sys.version_info >= (3, 13) else {}\n'
                'with open(sys.argv[1], "rb") as file:\n'
                '    held = mmap.mmap(file.fileno(), 0, access=mmap.ACCESS_READ, **extra)\n'
                'print("mapped", flush=True)\ntime.sleep(60)\n')
        for words in ([self.root / 'elsewhere', '60'], [sys.executable, '-c', maps, self.folder / 'debug/deps/app-1']):
            with self.subTest(words), subprocess.Popen(words, stdout=subprocess.PIPE) as program:
                try:
                    if len(words) == 4:
                        program.stdout.readline()
                    self.assert_kept(identifier, 'is using it')
                finally:
                    program.kill()

    def test_work_reserved_in_the_checkout_keeps_the_output(self):
        identifier = self.build()
        (self.root / 'room').mkdir(mode=0o700)
        limits = capacity.Limits(4, 64 * capacity.GIB, 0.0)
        with capacity.reserve('build', place=self.checkout, folder=self.root / 'room', limits=lambda: limits):
            self.assert_kept(identifier, 'its checkout has work running')
        with capacity.reserve('build', place=self.root / 'other', folder=self.root / 'room', limits=lambda: limits):
            outputs.release(self.records, identifier, remove=True)

    def test_a_program_that_starts_after_the_check_gets_everything_back(self):
        identifier = self.build()
        checks = iter([None, 'cargo'])
        with mock.patch.object(outputs, 'user_of', lambda *_: next(checks)):
            self.assert_kept(identifier, 'cargo started using it')
        outputs.release(self.records, identifier, remove=True)
        self.assertFalse(self.folder.exists())

    def test_cargos_locks_move_last(self):
        identifier = self.build()
        moved = []
        rename = os.rename

        def record(source, target, **places):
            moved.append(source)
            rename(source, target, **places)

        with mock.patch.object(os, 'rename', record):
            outputs.release(self.records, identifier, remove=True)
        self.assertEqual(set(moved[-2:]), {'.cargo-lock', '.cargo-build-lock'})

    def test_a_build_that_starts_during_a_release_waits_and_then_has_a_folder_of_its_own(self):
        identifier = self.build()
        code = ('import outputs, sys\nfrom pathlib import Path\n'
                'mark = outputs.claim(outputs.Records(), Path(sys.argv[1]), "target", Path(sys.argv[2]))\n'
                'print(outputs._parse(mark) is None, flush=True)\nsys.stdin.read()\n')
        waiting = []

        def start():
            child = subprocess.Popen([sys.executable, '-c', code, self.folder, self.checkout], text=True,
                                     env=dict(os.environ, PYTHONPATH=str(BASE)),
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            waiting.append(child)
            self.assertIn('waiting for a release', child.stderr.readline())
            self.assertIsNone(child.poll())

        outputs.release(self.records, identifier, remove=True, before_delete=start)
        with waiting[0] as child:
            child.stdout.readline()
            (record,) = self.records.all()
            self.assertNotEqual(record['id'], identifier)
            with self.assertRaisesRegex(outputs.Keep, 'a build is using it'):
                outputs.release(self.records, record['id'], remove=True)
            child.stdin.close()

    def test_an_interrupted_release_is_finished_by_the_next_one(self):
        identifier = self.build()
        code = ('import os, outputs, signal, sys\n'
                'outputs.release(outputs.Records(), sys.argv[1], True, lambda: os.kill(os.getpid(), signal.SIGKILL))\n')
        done = subprocess.run([sys.executable, '-c', code, identifier], env=dict(os.environ, PYTHONPATH=str(BASE)))
        self.assertEqual(done.returncode, -signal.SIGKILL)
        self.assertTrue((self.folder / (outputs.TRASH + identifier)).is_dir())
        self.assertFalse((self.folder / 'debug/deps').exists())
        self.assertGreater(outputs.release(self.records, identifier).allocated(), 100_000)
        checkout = self.folder / (outputs.TRASH + identifier) / '.git'
        checkout.mkdir()
        self.assert_kept(identifier, 'it holds a checkout')
        self.assertTrue(checkout.exists())
        checkout.rmdir()
        outputs.release(self.records, identifier, remove=True)
        self.assertFalse(self.folder.exists())


class Question(unittest.TestCase):
    def test_metadata_is_asked_with_the_settings_the_build_has(self):
        for words, asked, target in (
                (['cargo', 'build', '-p', 'x'], [], None),
                (['/opt/cargo', '+1.101.0', 'test', '--manifest-path', 'a/Cargo.toml', '--', '--config'],
                 ['--manifest-path', 'a/Cargo.toml'], None),
                (['cargo', '--config=build.jobs=1', 'nextest', 'run', '--target-dir=out'], ['--config', 'build.jobs=1'], 'out')):
            with self.subTest(words):
                command, found = outputs._question(words)
                self.assertEqual(command[-len(asked):] if asked else [], asked)
                self.assertEqual(('+1.101.0' in command, found), ('+1.101.0' in words, target))

    def test_commands_that_build_nothing_or_cannot_be_asked_about_are_left_alone(self):
        for words in (['sh', 'build'], ['cargo', 'fmt'], ['cargo', 'clean'], ['cargo'], ['cargo', '-C', 'x', 'build'],
                      ['cargo', 'build', '--artifact-dir', 'x'], ['cargo', 'metadata']):
            with self.subTest(words):
                self.assertIsNone(outputs._question(words))


@unittest.skipUnless(shutil.which('cargo'), 'needs Cargo to build a local package')
class RealCargo(Fixture):
    def setUp(self):
        super().setUp()
        for name in ('CARGO_TARGET_DIR', 'CARGO_BUILD_BUILD_DIR', 'CARGO_BUILD_TARGET_DIR'):
            os.environ.pop(name, None)

    def package(self, name, external):
        root = self.root / name
        for directory in ('src', 'tests', 'examples', '.cargo'):
            (root / directory).mkdir(parents=True)
        (root / 'Cargo.toml').write_text('[package]\nname = "app"\nversion = "0.1.0"\nedition = "2021"\n')
        (root / 'src/lib.rs').write_text(f'pub fn name() -> &\'static str {{ "{name}" }}')
        (root / 'src/main.rs').write_text('fn main() { println!("{}", app::name()); }')
        (root / 'examples/stub.rs').write_text('fn main() {}')
        (root / 'tests/suite.rs').write_text('#[test] fn passes() {}')
        (root / '.cargo/config.toml').write_text(
            f'[build]\ntarget-dir = "{external}/target"\nbuild-dir = "{external}/build"\n')
        return root

    def run_cargo(self, root, *words, recorded=True):
        command = ['cargo', *words, '--offline', '--manifest-path', str(root / 'Cargo.toml')]
        before = [sys.executable, str(BASE / 'capacity.py'), 'run', '--'] if recorded else []
        done = subprocess.run([*before, *command], cwd=root, capture_output=True, text=True, timeout=120)
        self.assertEqual(done.returncode, 0, done.stderr)
        return done

    def test_builds_record_their_configured_folders_and_one_release_leaves_the_other_build_warm(self):
        first = self.package('first', self.root / 'outside/first')
        second = self.package('second', self.root / 'outside/second')
        for root in (first, second):
            self.run_cargo(root, 'test')
        found = self.records.all()
        self.assertEqual({(record['checkout'], record['kind'], record['folder']) for record in found},
                         {(str(self.root / name), kind, str(self.root / 'outside' / name / folder))
                          for name in ('first', 'second') for kind, folder in (('target', 'target'), ('intermediate', 'build'))})
        for record in found:
            if record['checkout'] == str(first):
                self.assertEqual(outputs.release(self.records, record['id'], remove=True).kept, [])
        self.assertEqual(list((self.root / 'outside/first').iterdir()), [])
        self.assertIn('Fresh', self.run_cargo(second, 'build', '-v').stderr)
        self.assertNotIn('Compiling', self.run_cargo(second, 'test').stderr)
        self.assertEqual(self.run_cargo(first, 'run').stdout, 'first\n')

    def test_two_workspaces_of_one_checkout_may_share_a_folder(self):
        root = self.package('first', self.root / 'outside')
        (root / '.git').mkdir()
        shutil.copytree(self.package('compositor', self.root / 'outside'), root / 'compositor')
        for name in (root, root / 'compositor'):
            self.run_cargo(name, 'build')
        for record in self.records.all():
            self.assertEqual(record['checkout'], str(root))
            self.assertEqual(outputs.release(self.records, record['id'], remove=True).kept, [])
        self.assertEqual(self.records.all(), [])

    def test_an_interrupt_stops_a_build_that_waits_for_a_release(self):
        root = self.package('first', self.root / 'outside')
        self.run_cargo(root, 'build')
        identifier, self.folder = self.intermediate()
        with outputs.examine(self.records, identifier):
            command = [sys.executable, str(BASE / 'capacity.py'), 'run', '--', 'cargo', 'build', '--offline']
            with subprocess.Popen(command, cwd=root, stderr=subprocess.PIPE, text=True) as build:
                for line in build.stderr:
                    if 'waiting for a release' in line:
                        break
                build.send_signal(signal.SIGINT)
                self.assertNotIn('Finished', build.communicate(timeout=30)[1])
        self.assertEqual(build.returncode, 128 + signal.SIGINT)

    def start_unrecorded(self, root):
        return subprocess.Popen(['cargo', 'build', '--offline'], cwd=root, stderr=subprocess.PIPE, text=True)

    def intermediate(self):
        (record,) = [record for record in self.records.all() if record['kind'] == 'intermediate']
        return record['id'], Path(record['folder'])

    def test_a_cargo_waiting_for_its_lock_gets_its_warm_build_back(self):
        root = self.package('first', self.root / 'outside')
        self.run_cargo(root, 'build')
        identifier, self.folder = self.intermediate()
        started = []
        user_of = outputs.user_of

        def scan(*where):
            user = user_of(*where)
            if not started:
                started.append(self.start_unrecorded(root))
                self.assertIn('Blocking', started[0].stderr.readline())
            return user

        before = self.tree()
        with mock.patch.object(outputs, 'user_of', scan), self.assertRaisesRegex(outputs.Keep, 'cargo started using it'):
            outputs.release(self.records, identifier, remove=True)
        with started[0] as cargo:
            self.assertNotIn('Compiling', cargo.stderr.read())
        self.assertEqual(cargo.returncode, 0)
        self.assertLessEqual(before.items(), self.tree().items())

    def test_a_cargo_that_starts_while_files_are_deleted_builds_anew(self):
        root = self.package('first', self.root / 'outside')
        self.run_cargo(root, 'build')
        identifier, self.folder = self.intermediate()

        def build():
            with self.start_unrecorded(root) as cargo:
                self.assertIn('Compiling', cargo.stderr.read())
            self.assertEqual(cargo.returncode, 0)

        outputs.release(self.records, identifier, remove=True, before_delete=build)
        self.assertEqual([record['id'] for record in self.records.all() if record['id'] == identifier], [identifier])
        self.assertNotIn('Compiling', self.run_cargo(root, 'build').stderr)
        self.assertEqual(self.run_cargo(root, 'run').stdout, 'first\n')

    def test_a_build_whose_folders_cannot_be_recorded_still_runs(self):
        root = self.package('first', self.root / 'outside')
        (self.root / 'records').chmod(0o755)
        self.assertIn('not recorded', self.run_cargo(root, 'build').stderr)


if __name__ == '__main__':
    unittest.main()
