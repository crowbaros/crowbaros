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
import owned

BASE = Path(__file__).resolve().parent


class Fixture(unittest.TestCase):
    """Folders shaped like Cargo's, in a new temporary folder with records of their own."""

    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.env = {outputs.FOLDER_SETTING: str(self.root / 'records'), 'CROWBAR_CAPACITY_DIR': str(self.root / 'room')}
        self.enterContext(mock.patch.dict(os.environ, self.env))
        for name in (outputs.SETTING, 'GITHUB_ACTIONS', 'CROWBAR_CAPACITY', capacity.HELD):
            os.environ.pop(name, None)
        self.addCleanup(signal.signal, signal.SIGINT, signal.signal(signal.SIGINT, signal.default_int_handler))
        self.records = outputs.Records()
        self.checkout = self.root / 'checkout'
        self.checkout.mkdir()
        self.folder = self.root / 'external/target'

    def claim(self, folder=None, checkout=None, products=()):
        return outputs.claim(self.records, folder or self.folder, 'target', checkout or self.checkout, products)

    def build(self, folder=None, checkout=None):
        """Mark a folder and fill it as a build would. Returns its ID."""
        folder = folder or self.folder
        with self.claim(folder, checkout, {'app', 'examples/stub'}):
            debug = folder / 'debug'
            self.assertIn(b'Signature: 8a477f597d28d172789f06886806bc55', (folder / outputs.TAG).read_bytes())
            for below in ('deps', 'incremental/app-036ri00oir0t5', '.fingerprint/app-0123456789abcdef', 'build/app-0123456789abcdef/out', 'examples'):
                (debug / below).mkdir(parents=True)
            (folder / 'tmp').mkdir()
            (folder / '.rustc_info.json').write_text('{}')
            for lock in ('.cargo-lock', '.cargo-build-lock'):
                (debug / lock).touch()
            (debug / 'deps/app-0123456789abcdef').write_bytes(b'x' * 100_000)
            os.link(debug / 'deps/app-0123456789abcdef', debug / 'app')
            (debug / 'app.d').write_text(f'{debug}/app: /src/main.rs\n')
            (debug / 'examples/stub-fedcba9876543210').write_text('stub')
            (debug / 'examples/stub-fedcba9876543210.d').write_text(f'{debug}/examples/stub-fedcba9876543210: /src/stub.rs\n\n/src/stub.rs:\n')
        return json.loads((folder / outputs.MARKER).read_text())['id']

    def tree(self, folder=None):
        folder = folder or self.folder
        return {str(path.relative_to(folder)): path.lstat().st_ino for path in folder.rglob('*')}

    def assert_kept(self, identifier, reason):
        before = self.tree()
        with self.assertRaisesRegex(outputs.Keep, reason):
            outputs.release(self.records, identifier, remove=True)
        self.assertEqual(before, self.tree())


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
        (self.folder / 'debug/build/app-0123456789abcdef/out/.git').mkdir()
        (self.folder / 'debug/deps/other').mkdir()
        (self.folder / 'debug/deps/other' / outputs.MARKER).write_text('{}')
        plan = outputs.release(self.records, identifier, remove=True)
        self.assertEqual({name for name, _ in plan.kept}, {'debug/build', 'debug/deps'})
        self.assertTrue((self.folder / 'debug/deps/app-0123456789abcdef').exists())
        self.assertFalse((self.folder / 'debug/incremental').exists())

    def test_another_output_inside_is_kept_whole_while_it_builds_and_after(self):
        for place in ('nested', 'triple/nested', 'debug/examples', 'debug/nested'):
            with self.subTest(place):
                self.folder = self.root / f'external/{time.monotonic_ns()}'
                identifier, inner = self.build(), self.folder / place
                if place == 'triple/nested':
                    (self.folder / 'triple/debug').mkdir(parents=True)
                    (self.folder / 'triple/debug/.cargo-lock').touch()
                if inner.exists():
                    shutil.rmtree(inner)
                second = self.build(inner)
                before = self.tree(inner)
                with self.claim(inner):
                    plan = outputs.release(self.records, identifier, remove=True)
                self.assertIn(place, [name for name, _ in plan.kept])
                self.assertEqual(self.tree(inner), before)
                self.assertFalse((self.folder / 'debug/deps').exists())
                self.assertEqual(outputs.release(self.records, second, remove=True).kept, [])
                self.assertFalse(inner.exists())

    def test_a_name_alone_does_not_make_a_file_cargos(self):
        identifier = self.build()
        self.claim(products={'report', 'server', 'examples/report'}).close()
        personal = ['debug/report', 'debug/examples/report', 'debug/examples/build/x-0123456789abcdef',
                    'debug/notes.d',
                    'debug/notes.o', 'images/build/plan.md', 'images/deps/my-documentation.txt']
        for name in personal:
            (self.folder / name).parent.mkdir(parents=True, exist_ok=True)
            (self.folder / name).write_text('mine')
        (self.folder / 'images/.cargo-lock').touch()
        (self.folder / 'debug/notes.d').write_text('/elsewhere/notes.o: /src/notes.c\n')
        os.link(self.folder / 'debug/deps/app-0123456789abcdef', self.folder / 'debug/server')
        plan = outputs.release(self.records, identifier, remove=True)
        self.assertIn(('debug/report', "it is not known to be Cargo's"), plan.kept)
        left = {str(path.relative_to(self.folder)) for path in self.folder.rglob('*') if path.is_file()}
        self.assertEqual(left, {*personal, outputs.MARKER, outputs.TAG})

    def test_a_dependency_list_proves_only_the_program_it_is_named_after(self):
        identifier = self.build()
        debug = self.folder / 'debug'
        lists = {'notes.d': '/home/user/docs/notes.txt: personal notes\n',
                 'plan.d': f'/src/plan.rs:\n{debug}/plan.rs:\n'}
        personal = {**lists, 'notes.txt': 'mine', 'plan.rs': 'mine', 'app.rs': 'mine'}
        for name, text in personal.items():
            (debug / name).write_text(text)
        with (debug / 'app.d').open('a') as file:
            file.write(f'\n/src/app.rs:\n{debug}/app.rs:\n')
        plan = outputs.release(self.records, identifier, remove=True)
        self.assertEqual({name for name, _ in plan.kept}, {f'debug/{name}' for name in personal})
        self.assertEqual({path.name: path.read_text() for path in debug.iterdir()}, personal)

    def test_a_file_another_compiler_listed_stays(self):
        identifier = self.build()
        debug = self.folder / 'debug'
        personal = ['notes.o', 'notes.d', 'app.o', 'libcalc.a', 'libcalc.d', 'stub', 'stub.d', 'examples/app', 'examples/app.d']
        for name in personal:
            (debug / name).write_text('mine')
        for name in ('notes.o', 'libcalc.a', 'stub', 'examples/app'):
            (debug / name).with_suffix('.d').write_text(f'{debug}/{name}: /src/notes.c\n')
        with (debug / 'app.d').open('a') as file:
            file.write(f'{debug}/app.o: /src/app.c\n')
        plan = outputs.release(self.records, identifier, remove=True)
        self.assertEqual({name for name, _ in plan.kept}, {f'debug/{name}' for name in personal})
        self.assertEqual({str(path.relative_to(debug)) for path in debug.rglob('*') if path.is_file()}, set(personal))

    def test_an_example_goes_by_its_own_name_and_by_its_crates_only_with_a_hash(self):
        with self.claim(self.folder, None, {'examples/my-stub'}):
            examples = self.folder / 'debug/examples'
            examples.mkdir(parents=True)
            (self.folder / 'debug/.cargo-lock').touch()
            for name in ('my-stub', 'my_stub-0123456789abcdef', 'my_stub'):
                (examples / name).write_text(name)
                (examples / f'{name}.d').write_text(f'{examples}/{name}: /src/stub.rs\n')
        identifier = json.loads((self.folder / outputs.MARKER).read_text())['id']
        plan = outputs.release(self.records, identifier, remove=True)
        self.assertEqual({name for name, _ in plan.kept}, {'debug/examples/my_stub', 'debug/examples/my_stub.d'})
        self.assertEqual({path.name for path in examples.iterdir()}, {'my_stub', 'my_stub.d'})

    def test_folders_in_examples_stay_whatever_their_names(self):
        identifier = self.build()
        examples = self.folder / 'debug/examples'
        names = ('build', 'deps', 'examples', 'incremental', '.fingerprint')
        for name in names:
            (examples / name).mkdir()
            for below in ('x-0123456789abcdef', 'x-036ri00oir0t5', '.cargo-lock'):
                (examples / name / below).write_text('mine')
        before = self.tree(examples)
        plan = outputs.release(self.records, identifier, remove=True)
        self.assertEqual({name for name, _ in plan.kept}, {f'debug/examples/{name}' for name in names})
        self.assertEqual(self.tree(examples), {name: inode for name, inode in before.items() if 'stub' not in name})

    def test_what_is_beside_a_profile_of_a_target_is_named_and_stays(self):
        identifier = self.build()
        triple = self.folder / 'x86_64-unknown-linux-gnu'
        (triple / 'empty').mkdir(parents=True)
        (triple / outputs.TAG).write_bytes(outputs.TAG_TEXT)
        (self.folder / 'debug').rename(triple / 'debug')
        (triple / 'debug/app.d').write_text(f'{triple}/debug/app: /src/main.rs\n')
        shutil.rmtree(triple / 'debug/examples')
        (triple / 'images').mkdir()
        for name in ('notes.txt', 'images/disk'):
            (triple / name).write_text('mine')
        plan = outputs.release(self.records, identifier, remove=True)
        self.assertEqual({name for name, _ in plan.kept}, {f'{triple.name}/images', f'{triple.name}/notes.txt'})
        self.assertEqual({path.name for path in triple.rglob('*')}, {'images', 'disk', 'notes.txt'})

    def test_both_layouts_of_cargos_folders_are_known(self):
        identifier = self.build()
        shutil.rmtree(self.folder / 'debug/build')
        (self.folder / 'debug/build/app/03d3000463abf6a6/deps').mkdir(parents=True)
        (self.folder / 'debug/build/app/03d3000463abf6a6/deps/app').write_text('app')
        self.assertEqual(outputs.release(self.records, identifier, remove=True).kept, [])
        self.assertFalse(self.folder.exists())

    def test_a_program_without_a_dependency_list_is_known_by_its_name_and_its_file_in_cargos_folders(self):
        identifier = self.build()
        os.link(self.folder / 'debug/deps/app-0123456789abcdef', self.folder / 'debug/server')
        (self.folder / 'debug/letter').write_text('letter')
        self.assertEqual([name for name, _ in outputs.release(self.records, identifier).kept],
                         ['debug/letter', 'debug/server'])
        outputs.claim(self.records, self.folder, 'target', self.checkout, {'server'}).close()
        outputs.claim(self.records, self.folder, 'target', self.checkout, {'client'}).close()
        self.assertEqual(self.records.read(identifier)['products'], ['app', 'client', 'examples/stub', 'server'])
        self.assertEqual([name for name, _ in outputs.release(self.records, identifier, remove=True).kept], ['debug/letter'])
        self.assertEqual((self.folder / 'debug/letter').read_text(), 'letter')

    def test_a_folder_mounted_inside_is_kept_on_the_same_filesystem_too(self):
        identifier = self.build()
        outside, inside = self.root / 'personal', self.folder / 'debug/build/app-0123456789abcdef/out'
        outside.mkdir()
        (outside / 'letter').write_text('mine')
        self.assertIn("('debug/build', 'another folder is mounted in it')",
                      self.release_with_a_mount(identifier, outside, inside))
        self.assertEqual((outside / 'letter').read_text(), 'mine')
        self.assertFalse((self.folder / 'debug/deps').exists())

    def release_with_a_mount(self, identifier, outside, inside):
        """What a release of this output keeps while `outside` is mounted on `inside`."""
        namespace = ['unshare', '--user', '--map-root-user', '--mount']
        if subprocess.run([*namespace, 'true'], capture_output=True).returncode:
            self.skipTest('needs a user namespace')
        code = ('import outputs, sys\nplan = outputs.release(outputs.Records(), sys.argv[1], remove=True)\n'
                'print(plan.kept)\n')
        done = subprocess.run([*namespace, 'sh', '-c', 'mount --bind "$1" "$2" && exec "$3" -c "$4" "$5"', 'sh',
                               outside, inside, sys.executable, code, identifier], capture_output=True, text=True,
                              env=dict(os.environ, PYTHONPATH=str(BASE)))
        self.assertEqual(done.returncode, 0, done.stderr)
        return done.stdout

    def test_a_profile_or_its_examples_mounted_from_elsewhere_is_kept_whole(self):
        for name, stays in (('debug', []), ('debug/examples', ['examples'])):
            with self.subTest(name):
                self.folder = self.root / 'external' / name.replace('/', ' ')
                identifier = self.build()
                inside, outside = self.folder / name, self.root / f'elsewhere {len(stays)}'
                shutil.copytree(inside, outside, symlinks=True)
                before = sorted(path.relative_to(outside) for path in outside.rglob('*'))
                kept = self.release_with_a_mount(identifier, outside, inside)
                self.assertIn(f"('{name}', 'another folder is mounted in it')", kept)
                self.assertEqual(sorted(path.relative_to(outside) for path in outside.rglob('*')), before)
                self.assertEqual(list(self.folder.glob(outputs.TRASH + '*')), [])
                outputs.release(self.records, identifier, remove=True)
                self.assertEqual([path.name for path in self.folder.glob('debug/*')], stays)

    def test_links_are_removed_and_never_followed(self):
        identifier = self.build()
        outside = self.root / 'personal'
        outside.mkdir()
        (outside / 'letter').write_text('mine')
        os.link(outside / 'letter', self.folder / 'debug/deps/letter')
        (self.folder / 'debug/deps/link').symlink_to(outside)
        (self.folder / 'debug/build/app-0123456789abcdef/out/link').symlink_to(outside / 'letter')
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

    def test_a_build_writes_the_record_again_when_its_checkout_is_back(self):
        self.folder = self.checkout / 'target'
        identifier = self.build()
        record = self.records.read(identifier)
        away = self.checkout.rename(self.root / 'away')
        with contextlib.redirect_stdout(io.StringIO()):
            outputs.main(['list'])
        self.assertIsNone(self.records.read(identifier))
        copy = self.root / 'copy'
        shutil.copytree(away, copy)
        self.claim(copy / 'target', copy).close()
        self.assertEqual(self.records.all(), [])
        away.rename(self.checkout)
        self.claim().close()
        self.assertEqual(self.records.read(identifier), record)
        outputs.release(self.records, identifier, remove=True)
        self.assertFalse(self.folder.exists())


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
        shutil.copyfile(shutil.which('sleep'), self.folder / 'debug/deps/app-0123456789abcdef')
        (self.folder / 'debug/deps/app-0123456789abcdef').chmod(0o700)
        for words, place in (([self.folder / 'debug/app', '60'], '/'), (['sleep', '60'], self.folder / 'debug/deps')):
            with self.subTest(words), subprocess.Popen(words, cwd=place) as program:
                try:
                    self.assert_kept(identifier, 'is using it')
                finally:
                    program.kill()

    def test_a_program_that_only_maps_a_file_or_runs_its_other_name_keeps_the_output(self):
        identifier = self.build()
        shutil.copyfile(shutil.which('sleep'), self.folder / 'debug/deps/app-0123456789abcdef')
        (self.folder / 'debug/deps/app-0123456789abcdef').chmod(0o700)
        os.link(self.folder / 'debug/deps/app-0123456789abcdef', self.root / 'elsewhere')
        maps = ('import mmap, sys, time\nextra = {"trackfd": False} if sys.version_info >= (3, 13) else {}\n'
                'with open(sys.argv[1], "rb") as file:\n'
                '    held = mmap.mmap(file.fileno(), 0, access=mmap.ACCESS_READ, **extra)\n'
                'print("mapped", flush=True)\ntime.sleep(60)\n')
        for words in ([self.root / 'elsewhere', '60'], [sys.executable, '-c', maps, self.folder / 'debug/deps/app-0123456789abcdef']):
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
            self.assert_kept(identifier, 'its checkout has work running or waiting')
        with capacity.reserve('build', place=self.root / 'other', folder=self.root / 'room', limits=lambda: limits):
            outputs.release(self.records, identifier, remove=True)

    def test_work_that_waits_for_room_keeps_the_output(self):
        identifier = self.build()
        room = {'folder': self.root / 'room', 'limits': lambda: capacity.Limits(4, 64 * capacity.GIB, 0.0)}
        room['folder'].mkdir(mode=0o700)
        waited = []

        def sleep(_):
            waited.append(True)
            self.assert_kept(identifier, 'its checkout has work running or waiting')

        with capacity.reserve('build', jobs=4, place=self.root / 'other', **room), contextlib.redirect_stderr(io.StringIO()):
            with self.assertRaises(capacity.GaveUp):
                capacity.reserve('build', jobs=4, place=self.checkout, wait=1, clock=lambda: len(waited), sleep=sleep, **room)
            self.assertTrue(waited)
            outputs.release(self.records, identifier, remove=True)

    def test_a_file_written_in_place_before_the_last_look_gets_everything_back(self):
        for name in ('deps/app-0123456789abcdef', 'app.d'):
            for text in ('longer than before', None):
                with self.subTest(name, text=text):
                    self.folder = self.root / f'external/{time.monotonic_ns()}'
                    identifier = self.build()
                    file = self.folder / 'debug' / name
                    file.write_text('abc')
                    if name == 'app.d':
                        file.write_text(f'{self.folder}/debug/app: /src/main.rs\n')
                    info = file.stat()
                    looks = []

                    def scan(*_):
                        looks.append(True)
                        if len(looks) == 1:
                            if text:
                                file.write_text(text)
                            os.utime(file, ns=(info.st_atime_ns, info.st_mtime_ns + (not text)))

                    with mock.patch.object(outputs, 'user_of', scan):
                        self.assert_kept(identifier, 'written to it meanwhile')
                    self.assertEqual(len(looks), 2)

    def test_a_file_an_earlier_release_set_aside_is_looked_at_again_too(self):
        identifier = self.build()
        with self.assertRaises(KeyboardInterrupt):
            outputs.release(self.records, identifier, remove=True, before_delete=mock.Mock(side_effect=KeyboardInterrupt))
        file = next(path for path in (self.folder / (outputs.TRASH + identifier)).iterdir() if path.is_file()
                    and path.read_text().startswith(str(self.folder)))
        looks = []

        def scan(*_):
            looks.append(True)
            if len(looks) == 1:
                file.write_text('mine')

        with mock.patch.object(outputs, 'user_of', scan):
            self.assert_kept(identifier, 'written to it meanwhile')
        self.assertEqual((len(looks), file.read_text()), (2, 'mine'))

    def test_a_program_that_starts_after_the_check_gets_everything_back(self):
        identifier = self.build()
        checks = iter([None, 'cargo'])
        with mock.patch.object(outputs, 'user_of', lambda *_: next(checks)):
            self.assert_kept(identifier, 'cargo started using it')
        outputs.release(self.records, identifier, remove=True)
        self.assertFalse(self.folder.exists())

    def test_what_a_build_wrote_before_the_move_gets_everything_back(self):
        nested = 'debug/build/app-0123456789abcdef/out/nested'
        for change, reason in ((lambda: self.build(self.folder / nested), 'it holds a checkout or another'),
                               (lambda: (self.folder / 'debug/deps/new').write_text('new'), 'written to it meanwhile')):
            with self.subTest(reason):
                self.folder = self.root / f'external/{time.monotonic_ns()}'
                identifier = self.build()
                changes = iter([change, lambda: None])
                after = []

                def scan(*_):
                    next(changes)()
                    after.append(self.tree())

                with mock.patch.object(outputs, 'user_of', scan), self.assertRaisesRegex(outputs.Keep, reason):
                    outputs.release(self.records, identifier, remove=True)
                self.assertEqual(self.tree(), after[0])
        self.assertEqual(len(self.records.all()), 3)

    def test_cargos_locks_move_after_the_last_look_and_then_nothing_is_put_back(self):
        identifier = self.build()
        locks = [self.folder / 'debug' / name for name in ('.cargo-lock', '.cargo-build-lock')]
        looks, moved = [], []
        rename = os.rename

        def look(*_):
            looks.append([lock.exists() for lock in locks])

        def move(source, target, **places):
            moved.append(source)
            if source == '.cargo-lock':
                raise PermissionError(1, 'stopped here')
            rename(source, target, **places)

        with mock.patch.object(outputs, 'user_of', look):
            with mock.patch.object(os, 'rename', move), self.assertRaisesRegex(OSError, 'stopped here'):
                outputs.release(self.records, identifier, remove=True)
            self.assertEqual(looks, [[True, True], [True, True]])
            self.assertEqual(set(moved[-2:]), {'.cargo-lock', '.cargo-build-lock'})
            self.assertFalse((self.folder / 'debug/deps').exists())
            outputs.release(self.records, identifier, remove=True)
        self.assertFalse(self.folder.exists())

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

    def test_a_release_stopped_after_any_move_is_finished_by_the_next_one(self):
        code = ('import os, outputs, signal, sys\n'
                'rename, left = os.rename, int(sys.argv[2])\n'
                'def move(*names, **places):\n'
                '    global left\n'
                '    rename(*names, **places)\n'
                '    left -= 1\n'
                '    if not left:\n'
                '        os.kill(os.getpid(), signal.SIGKILL)\n'
                'os.rename = move\n'
                'outputs.release(outputs.Records(), sys.argv[1], True)\n')
        for stop in range(1, 100):
            self.folder = self.root / f'external/{stop}'
            identifier = self.build()
            self.claim(products={'client', 'libcalc.rlib', 'server'}).close()
            debug = self.folder / 'debug'
            for name in ('libcalc.rlib', 'server'):
                (debug / name).write_text('built apart from its intermediate files')
                (debug / name).with_suffix('.d').write_text(f'{debug}/{name}: /src/lib.rs\n')
            os.link(debug / 'deps/app-0123456789abcdef', debug / 'client')
            (debug / 'notes.txt').write_text('mine')
            done = subprocess.run([sys.executable, '-c', code, identifier, str(stop)],
                                  env=dict(os.environ, PYTHONPATH=str(BASE)))
            if not done.returncode:
                break
            with self.subTest(stop):
                self.assertEqual(done.returncode, -signal.SIGKILL)
                outputs.release(self.records, identifier, remove=True)
                left = {str(path.relative_to(self.folder)) for path in self.folder.rglob('*') if path.is_file()}
                self.assertEqual(left, {'debug/notes.txt', outputs.MARKER, outputs.TAG})
        self.assertGreater(stop, 15)

    def test_a_release_interrupted_before_it_forgets_is_finished_by_the_next_one(self):
        code = ('import os, outputs, signal, sys\n'
                'outputs.Records.forget = lambda *_: os.kill(os.getpid(), signal.SIGKILL)\n'
                'outputs.release(outputs.Records(), sys.argv[1], True)\n')
        for state in ('empty', 'used again', 'replaced', 'removed'):
            with self.subTest(state):
                self.folder = self.root / f'external/{state}'
                identifier = self.build()
                done = subprocess.run([sys.executable, '-c', code, identifier], env=dict(os.environ, PYTHONPATH=str(BASE)))
                self.assertEqual(done.returncode, -signal.SIGKILL)
                self.assertEqual(list(self.folder.iterdir()), [])
                if state in ('replaced', 'removed'):
                    self.folder.rename(self.root / 'aside')
                if state in ('used again', 'replaced'):
                    (self.folder / 'debug/deps').mkdir(parents=True)
                    (self.folder / 'debug/.cargo-lock').touch()
                    (self.folder / 'debug/deps/app-0123456789abcdef').write_text('unmarked')
                before = self.tree()
                with contextlib.redirect_stdout(io.StringIO()):
                    self.assertEqual(outputs.main(['release', identifier, '--remove']), 0)
                self.assertEqual(self.tree(), before)
                self.assertIsNone(self.records.read(identifier))


STAND_IN = '''#!{python}
import json, os, sys, time
if sys.argv[1] == 'metadata':
    open('asked', 'w').close()
    time.sleep(float(os.environ.get('SLOW', 0)))
    print(json.dumps({{'target_directory': os.environ['TARGET'], 'build_directory': os.environ['BUILD'],
                      'packages': [], 'workspace_root': os.getcwd()}}))
else:
    print('ran', flush=True)
    if 'write' in sys.argv:
        os.makedirs(os.environ['TARGET'] + '/debug')
'''


class Marking(Fixture):
    """Commands run through `capacity.py` with a stand-in for Cargo that builds nothing unless told to."""

    def setUp(self):
        super().setUp()
        tools = self.root / 'tools'
        tools.mkdir()
        (tools / 'cargo').write_text(STAND_IN.format(python=sys.executable))
        (tools / 'cargo').chmod(0o700)
        self.intermediate = self.root / 'external/zbuild'
        self.settings = dict(os.environ, PATH=f'{tools}:{os.environ["PATH"]}', TARGET=str(self.folder),
                             BUILD=str(self.intermediate), CROWBAR_CAPACITY='off')

    def start(self, *words, options=(), **settings):
        (self.checkout / 'asked').unlink(missing_ok=True)
        child = subprocess.Popen([sys.executable, str(BASE / 'capacity.py'), 'run', *options, '--', 'cargo', *words],
                                 cwd=self.checkout, env={**self.settings, **settings}, text=True,
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        self.addCleanup(child.communicate)
        self.addCleanup(child.kill)
        return child

    def assert_unmarked(self):
        self.assertEqual(self.records.all(), [])
        self.assertEqual(list(self.root.glob('external/**/.crowbar-output.json')), [])

    def assert_stops(self, child, number):
        """A signal sent while folders are being marked ends the run at once, before the command."""
        while not (self.checkout / 'asked').exists():
            self.assertIsNone(child.poll())
            time.sleep(0.01)
        time.sleep(0.3)
        self.assertIsNone(child.poll())
        began = time.monotonic()
        child.send_signal(number)
        output, said = child.communicate(timeout=60)
        self.assertLess(time.monotonic() - began, 5)
        self.assertEqual((child.returncode, output), (128 + number, ''), said)

    def test_a_signal_ends_the_wait_for_the_records(self):
        for number in (signal.SIGINT, signal.SIGTERM):
            with self.subTest(number), self.records.gate():
                self.assert_stops(self.start('build'), number)
                self.assert_unmarked()

    def test_a_signal_ends_a_slow_question_to_cargo(self):
        for number in (signal.SIGINT, signal.SIGTERM):
            with self.subTest(number):
                self.assert_stops(self.start('build', SLOW='15'), number)
                self.assert_unmarked()

    def test_a_signal_between_two_marks_takes_the_first_one_back(self):
        identifier = self.build(self.intermediate)
        with outputs.examine(self.records, identifier):
            child = self.start('build')
            self.assertIn('waiting for a release', child.stderr.readline())
            self.assertTrue((self.folder / outputs.MARKER).exists())
            self.assert_stops(child, signal.SIGTERM)
        self.assertFalse((self.folder / outputs.MARKER).exists())
        self.assertEqual([record['id'] for record in self.records.all()], [identifier])

    def test_a_signal_that_is_already_pending_makes_no_folder_and_no_record(self):
        shutil.rmtree(self.root / 'records')
        place = self.checkout, {self.folder: 'target'}, set()
        mask = signal.pthread_sigmask(signal.SIG_BLOCK, {signal.SIGTERM})
        try:
            os.kill(os.getpid(), signal.SIGTERM)
            with mock.patch.object(outputs, 'locate', lambda *_: place), outputs.hold(['cargo', 'build']):
                self.assertFalse(self.folder.parent.exists())
                self.assertFalse((self.root / 'records').exists())
        finally:
            signal.sigwait({signal.SIGTERM})
            signal.pthread_sigmask(signal.SIG_SETMASK, mask)

    def test_a_person_without_a_home_folder_still_builds(self):
        place = self.checkout, {self.folder: 'target'}, set()
        home = mock.patch.object(Path, 'home', side_effect=RuntimeError('Could not determine home directory.'))
        with home, mock.patch.object(outputs, 'locate', lambda *_: place), contextlib.redirect_stderr(io.StringIO()) as said:
            with outputs.hold(['cargo', 'build']):
                self.assertTrue((self.folder / outputs.MARKER).exists())
            self.assertEqual(said.getvalue(), '')
            with mock.patch.dict(os.environ):
                for name in (outputs.FOLDER_SETTING, 'XDG_STATE_HOME'):
                    os.environ.pop(name, None)
                with outputs.hold(['cargo', 'build']):
                    self.assertFalse(self.folder.joinpath(outputs.MARKER).exists())
                self.assertEqual(outputs.main(['list']), 1)
        self.assertEqual(said.getvalue().count('Could not determine home directory.'), 2)

    def test_a_deadline_ends_the_wait_and_starts_nothing(self):
        try:
            with owned.group(next(capacity._cgroups(Path('/proc'), Path('/sys/fs/cgroup')), None)):
                pass
        except owned.NotOwned:
            self.skipTest('needs a control group of this user')
        with self.records.gate():
            output, said = self.start('build', options=('--deadline', '1')).communicate(timeout=20)
        self.assertIn('timed out after 1 s', said)
        self.assertNotIn('the command ended', said)
        self.assertEqual(output, '')
        self.assert_unmarked()

    def test_a_deadline_keeps_the_output_held_until_every_process_is_gone(self):
        code = ('import capacity, contextlib, outputs, sys\nfrom unittest import mock\n'
                '@contextlib.contextmanager\n'
                'def hold(*_):\n'
                '    yield\n'
                '    print("let go")\n'
                'outputs.hold = hold\n'
                'capacity.owned.group = lambda _: contextlib.nullcontext(mock.Mock())\n'
                'capacity.Deadline.close = lambda self: print("all gone")\n'
                'sys.exit(capacity.run_all([["true"], ["true"]], "test", seconds=30))\n')
        done = subprocess.run([sys.executable, '-c', code], env=dict(self.settings, PYTHONPATH=str(BASE)),
                              capture_output=True, text=True, timeout=60)
        self.assertEqual(done.stdout.splitlines(), ['all gone', 'let go', 'let go'], done.stderr)

    def test_only_a_command_that_wrote_something_leaves_a_mark(self):
        for words, marked in ((['build', '--help'], False), (['build'], False), (['build', 'write'], True)):
            with self.subTest(words):
                output, said = self.start(*words).communicate(timeout=20)
                self.assertEqual((output, said), ('ran\n', ''))
                self.assertEqual((self.folder / outputs.MARKER).exists(), marked)
                self.assertEqual(len(self.records.all()), marked)
                self.assertEqual(self.folder.exists(), words != ['build', '--help'])

    def test_a_mark_removed_before_a_build_locks_it_is_made_again(self):
        first = self.claim()
        lock = fcntl.flock
        calls = []

        def race(file, how):
            if how == fcntl.LOCK_SH | fcntl.LOCK_NB and not calls:
                calls.append(how)
                outputs._let_go(self.records, self.folder, first)
            lock(file, how)

        with mock.patch.object(fcntl, 'flock', race), contextlib.redirect_stderr(io.StringIO()):
            second = self.claim()
        with second:
            self.assertTrue(os.path.samestat(os.fstat(second.fileno()), (self.folder / outputs.MARKER).stat()))
            self.assertEqual(len(self.records.all()), 1)

    def test_an_empty_folder_keeps_its_mark_while_another_build_has_it(self):
        with mock.patch.object(outputs, 'locate', lambda *_: (self.checkout, {self.folder: 'target'}, set())):
            with outputs.hold(['cargo', 'build']):
                with outputs.hold(['cargo', 'build']):
                    pass
                self.assertTrue((self.folder / outputs.MARKER).exists())
                self.assertEqual(len(self.records.all()), 1)
        self.assert_unmarked()


class Question(unittest.TestCase):
    def test_metadata_is_asked_with_the_settings_the_build_has(self):
        for words, asked, target in (
                (['cargo', 'build', '-p', 'x'], [], None),
                (['/opt/cargo', '+1.101.0', 'test', '--manifest-path', 'a/Cargo.toml', '--', '--config'],
                 ['--manifest-path', 'a/Cargo.toml'], None),
                (['cargo', '--color', 'never', 'run', '-p', 'x', 'one', '--target-dir', 'theirs'], [], None),
                (['cargo', '--config=build.jobs=1', 'nextest', 'run', '--target-dir=out'], ['--config', 'build.jobs=1'], 'out')):
            with self.subTest(words):
                self.assertIsNotNone(outputs._question(['cargo', 'run', '--bin', 'sample', 'one', '--help', '--target-dir', 'x']))
                command, found = outputs._question(words)
                self.assertEqual(command[-len(asked):] if asked else [], asked)
                self.assertEqual(('+1.101.0' in command, found), ('+1.101.0' in words, target))

    def test_commands_that_build_nothing_or_cannot_be_asked_about_are_left_alone(self):
        for words in (['sh', 'build'], ['cargo', 'fmt'], ['cargo', 'clean'], ['cargo'], ['cargo', '-C', 'x', 'build'],
                      ['cargo', 'build', '--artifact-dir', 'x'], ['cargo', 'metadata'], ['cargo', 'build', '--help'],
                      ['cargo', 'help', 'build'], ['cargo', 'test', '-p', 'x', '-h'], ['cargo', 'clippy', '-qV'],
                      ['cargo', 'clippy', '--version'], ['cargo', '--list'], ['cargo', 'run', '--help'],
                      ['cargo', 'clippy', '--explain', 'x'], ['cargo', 'nextest', '--version'],
                      ['cargo', 'run', '--bin', 'sample', '--help'], ['cargo', 'run', '-qp', 'sample', '-F', 'x', '-h'],
                      ['cargo', '--color', 'never', 'r', '--example', 'sample', '--target', 'x', '--version'],
                      ['cargo', 'nextest', 'show-config'], ['cargo', 'nextest', 'run', '--help']):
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
            self.run_cargo(root, 'build')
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

    def test_a_build_for_a_named_target_is_released_whole(self):
        root = self.package('first', self.root / 'outside')
        version = subprocess.run(['rustc', '-vV'], capture_output=True, text=True, check=True).stdout
        (host,) = [line.removeprefix('host: ') for line in version.splitlines() if line.startswith('host: ')]
        self.run_cargo(root, 'build', '--target', host)
        for record in self.records.all():
            self.assertTrue((Path(record['folder']) / host).is_dir())
            self.assertEqual(outputs.release(self.records, record['id'], remove=True).kept, [])
            self.assertFalse(Path(record['folder']).exists())

    def test_every_kind_of_product_in_a_shared_folder_is_released_and_what_another_compiler_made_stays(self):
        root = self.package('first', self.root / 'outside')
        config = root / '.cargo/config.toml'
        config.write_text(config.read_text().replace('/build"', '/target"'))
        with (root / 'Cargo.toml').open('a') as file:
            file.write('[lib]\ncrate-type = ["rlib", "cdylib", "staticlib"]\n[[bin]]\nname = "my-app"\npath = "src/main.rs"\n')
        (root / 'examples/stub.rs').rename(root / 'examples/my-stub.rs')
        self.run_cargo(root, 'build', '--all-targets')
        (record,) = self.records.all()
        debug = Path(record['folder']) / 'debug'
        made = {'my-app', 'libapp.rlib', 'libapp.so', 'libapp.a', 'examples/my-stub'}
        self.assertLessEqual(made, {str(path.relative_to(debug)) for path in debug.rglob('*')})
        (debug / 'notes.o').write_text('mine')
        (debug / 'notes.d').write_text(f'{debug}/notes.o: /src/notes.c\n')
        kept = outputs.release(self.records, record['id'], remove=True).kept
        self.assertEqual({name for name, _ in kept}, {'debug/notes.d', 'debug/notes.o'})
        self.assertEqual({path.name for path in debug.iterdir()}, {'notes.d', 'notes.o'})

    def test_a_program_cargo_wrote_no_list_for_stays_until_it_has_one(self):
        root = self.package('first', self.root / 'outside')
        self.run_cargo(root, 'test')
        (target,) = [record for record in self.records.all() if record['kind'] == 'target']
        kept = outputs.release(self.records, target['id'], remove=True).kept
        self.assertEqual(kept, [('debug/app', "it is not known to be Cargo's")])
        self.run_cargo(root, 'build')
        self.assertEqual(outputs.release(self.records, target['id'], remove=True).kept, [])
        self.assertFalse(Path(target['folder']).exists())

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
        identifier, self.folder = self.intermediate(root)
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

    def intermediate(self, root):
        (record,) = [record for record in self.records.all()
                     if record['kind'] == 'intermediate' and record['checkout'] == str(root)]
        return record['id'], Path(record['folder'])

    def test_a_cargo_waiting_for_its_lock_gets_its_warm_build_back(self):
        user_of = outputs.user_of
        for name, starts_early in (('early', True), ('late', False)):
            with self.subTest(name):
                root = self.package(name, self.root / 'outside' / name)
                self.run_cargo(root, 'build')
                identifier, self.folder = self.intermediate(root)
                started, looks = [], []

                def start():
                    started.append(self.start_unrecorded(root))
                    self.addCleanup(started[0].stderr.close)
                    self.addCleanup(started[0].kill)
                    self.assertIn('Blocking', started[0].stderr.readline())

                def scan(*where):
                    looks.append(where)
                    if len(looks) == 2 and not started:
                        start()
                    user = user_of(*where)
                    if starts_early and not started:
                        start()
                    return user

                before = self.tree()
                unlocked = before.pop('.rustc_info.json')
                with mock.patch.object(outputs, 'user_of', scan), self.assertRaisesRegex(outputs.Keep, 'cargo started using it'):
                    outputs.release(self.records, identifier, remove=True)
                with started[0] as cargo:
                    self.assertNotIn('Compiling', cargo.stderr.read())
                self.assertEqual(cargo.returncode, 0)
                self.assertLessEqual(before.items(), self.tree().items())
                left = [path.stat().st_ino for path in self.folder.glob(f'{outputs.TRASH}{identifier}/*')]
                self.assertLessEqual(set(left), {unlocked})

    def test_a_cargo_that_starts_while_files_are_deleted_builds_anew(self):
        root = self.package('first', self.root / 'outside')
        self.run_cargo(root, 'build')
        identifier, self.folder = self.intermediate(root)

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
