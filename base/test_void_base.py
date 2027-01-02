"""Base's build, rootfs trust, VM helpers, and boot checks."""
import ast
from contextlib import redirect_stdout
import hashlib
import importlib.util
import io
import json
import os
import re
import shlex
import shutil
import struct
import sys
from pathlib import Path
import subprocess
import tarfile
import tempfile
import time
import tomllib
import unittest
from unittest.mock import Mock, patch
from xml.etree import ElementTree

import boot_checks
import image
import murmuration
import rootfs
import vm
import void_base


def image_install_scripts():
    """Both image.sh and the shared install-desktop.sh it invokes."""
    return ((rootfs.HERE / 'host/image.sh').read_text(encoding='utf-8') + '\n'
            + (rootfs.HERE / 'host/install-desktop.sh').read_text(encoding='utf-8'))


def newc(names, compressed=b'the compressed main archive'):
    """An initramfs as dracut makes one: an uncompressed cpio archive of these
    files, the early microcode, then the rest."""
    out = b''
    for name in [*names, 'TRAILER!!!']:
        data = b'' if name == 'TRAILER!!!' else b'microcode for ' + name.encode()
        encoded = name.encode() + b'\0'
        fields = [0, 0o100644, 0, 0, 1, 0, len(data), 0, 0, 0, 0, len(encoded), 0]
        out += b'070701' + b''.join(b'%08X' % f for f in fields) + encoded
        out += b'\0' * (-len(out) % 4) + data
        out += b'\0' * (-len(out) % 4)
    return out + compressed


BOTH = list(rootfs.MICROCODE)


def recorded_install(work, command, env):
    tools = work / 'fake tools'
    tools.mkdir()
    (work / 'pkg-match').touch()
    (tools / 'test.plist').touch()
    for name in ('mount', 'umount'):
        (tools / name).symlink_to(shutil.which('true'))
    installer = tools / 'xbps-install.static'
    installer.write_text('#!/bin/sh\nprintf "%s\\0" "$@"\nexit 42\n')
    installer.chmod(0o755)
    env = dict(env, PATH=f'{tools}:{os.defpath}', XBPS=str(tools), KEYS=str(tools),
               PKGCACHE=str(work / 'package cache'), WORK=str(work), ROOTFS=str(work / 'rootfs'))
    ran = subprocess.run(command[command.index('sh'):], cwd=work, env=env, capture_output=True, text=True)
    if ran.returncode != 42:
        raise AssertionError(f'Expected the recording installer to stop the build, got {ran.returncode}: {ran.stderr}')
    return ran.stdout.removesuffix('\0').split('\0')


class RootfsTrust(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        work = Path(temporary.name)
        self.installs = 0
        self.kernel = False
        self.nvidia = True
        self.microcode = BOTH

        def install(*args, log, env):
            # Simulate rootfs.sh returning 0 even when kernel/DKMS/microcode artifacts are missing.
            self.installs += 1
            root = Path(env['ROOTFS'])
            (root / 'boot').mkdir(parents=True, exist_ok=True)
            if self.kernel:
                (root / 'boot/vmlinuz-6.18.64_1').write_bytes(b'kernel')
                (root / 'boot/initramfs-6.18.64_1.img').write_bytes(newc(self.microcode))
                modules = root / 'usr/lib/modules/6.18.64_1'
                modules.mkdir(parents=True, exist_ok=True)
                listed = ['kernel/drivers/net/virtio_net.ko.zst:']
                if self.nvidia:
                    listed += [f'kernel/drivers/video/{name}.ko:' for name in
                               ('nvidia', 'nvidia-modeset', 'nvidia-drm', 'nvidia-uvm')]
                (modules / 'modules.dep').write_text('\n'.join(listed) + '\n')
            return 0

        for name, value in [('WORK', work), ('ROOTFS', work / 'rootfs'),
                            ('fetch', lambda: work / 'xbps'), ('run_shown', install)]:
            p = patch.object(rootfs, name, value)
            p.start()
            self.addCleanup(p.stop)

    def test_the_installer_receives_each_repository_and_package_whole(self):
        repos = ('file:///a path', 'https://example.org/repo')
        packages = ['pkg-*', 'two words']
        with patch.object(rootfs, 'run_shown', return_value=0) as run, \
                patch.object(rootfs, 'CACHE', rootfs.WORK / 'cache'):
            rootfs.install(rootfs.ROOTFS, packages, 'test root', False, repositories=iter(repos))
        args = recorded_install(rootfs.WORK, run.call_args.args, run.call_args.kwargs['env'])
        self.assertEqual(args, [
            '-S', '-y', '-r', str(rootfs.ROOTFS), '-c', str(rootfs.WORK / 'package cache'),
            '-R', repos[0], '-R', repos[1], *packages,
        ])

    def test_a_root_installed_without_a_kernel_is_installed_again(self):
        with self.assertRaises(SystemExit):
            rootfs.rootfs(force=False)
        self.kernel = True
        rootfs.rootfs(force=False)
        self.assertEqual(self.installs, 2)

    def test_a_root_whose_nvidia_module_did_not_build_is_not_trusted(self):
        self.kernel, self.nvidia = True, False
        with self.assertRaises(SystemExit) as stopped:
            rootfs.rootfs(force=False)
        self.assertIn('nvidia', str(stopped.exception))
        self.assertIn('6.18.64_1', str(stopped.exception))
        self.assertIn('/var/lib/dkms', str(stopped.exception))
        self.assertFalse((rootfs.WORK / 'rootfs.done').exists())

    def test_a_root_whose_initramfs_lacks_a_vendors_microcode_is_not_trusted(self):
        self.kernel, self.microcode = True, BOTH[1:]
        with self.assertRaises(SystemExit) as stopped:
            rootfs.rootfs(force=False)
        self.assertIn('GenuineIntel', str(stopped.exception))
        self.assertFalse((rootfs.WORK / 'rootfs.done').exists())

    def test_a_finished_root_is_used_as_it_is(self):
        self.kernel = True
        rootfs.rootfs(force=False)
        rootfs.rootfs(force=False)
        self.assertEqual(self.installs, 1)

    def cached_root(self):
        """A finished root, saved as CI saves it, with the user namespace left
        out: the test owns every file already."""
        self.kernel = True
        rootfs.rootfs(force=False)
        (rootfs.ROOTFS / 'etc').mkdir()
        (rootfs.ROOTFS / 'etc/shadow').write_text('root:*:\n')
        (rootfs.ROOTFS / 'etc/shadow').chmod(0o600)
        (rootfs.ROOTFS / 'bin').symlink_to('usr/bin')
        archive = rootfs.WORK / 'cache/root.tar.zst'
        rootfs.save_root(archive)
        return archive

    def test_a_saved_root_is_restored_in_place_of_the_one_there_and_used(self):
        with patch.object(rootfs, 'userns', lambda: []):
            archive = self.cached_root()
            (rootfs.ROOTFS / 'etc/shadow').write_text('changed\n')
            (rootfs.ROOTFS / 'stray').write_text('left by another build\n')
            self.assertTrue(rootfs.restore_root(archive))
        root = rootfs.ROOTFS
        self.assertEqual((root / 'etc/shadow').read_text(), 'root:*:\n')
        self.assertEqual((root / 'etc/shadow').stat().st_mode & 0o777, 0o600)
        self.assertEqual(os.readlink(root / 'bin'), 'usr/bin')
        self.assertFalse((root / 'stray').exists())
        rootfs.rootfs(force=False)
        self.assertEqual(self.installs, 1)

    def test_a_root_that_does_not_unpack_is_installed_again(self):
        with patch.object(rootfs, 'userns', lambda: []):
            archive = self.cached_root()
            archive.write_bytes(archive.read_bytes()[:len(archive.read_bytes()) // 2])
            self.assertFalse(rootfs.restore_root(archive))
        self.assertFalse((rootfs.WORK / 'rootfs.done').exists())
        rootfs.rootfs(force=False)
        self.assertEqual(self.installs, 2)

    def test_a_restored_root_from_other_packages_is_installed_again(self):
        with patch.object(rootfs, 'userns', lambda: []):
            archive = self.cached_root()
            with patch.dict(rootfs.CFG, packages=[*rootfs.CFG['packages'], 'another']):
                rootfs.restore_root(archive)
                rootfs.rootfs(force=False)
        self.assertEqual(self.installs, 2)

    def test_an_unfinished_root_is_not_saved(self):
        self.kernel, self.nvidia = True, False
        with self.assertRaises(SystemExit):
            rootfs.rootfs(force=False)
        archive = rootfs.WORK / 'cache/root.tar.zst'
        with patch.object(rootfs, 'userns', lambda: []), self.assertRaises(SystemExit):
            rootfs.save_root(archive)
        self.assertFalse(archive.exists())

    def test_the_root_key_follows_rootfs_py_rootfs_sh_and_root_config_keys(self):
        key = rootfs.root_key()
        self.assertEqual(len(key), 64)
        with patch.dict(rootfs.CFG, packages=[*rootfs.CFG['packages'], 'another']):
            self.assertNotEqual(rootfs.root_key(), key)
        with patch.dict(rootfs.CFG, xbps_static_sha256='0' * 64):
            self.assertNotEqual(rootfs.root_key(), key)
        with patch.dict(rootfs.CFG, xbps_static_url='https://example.org/xbps.tar.xz'):
            self.assertNotEqual(rootfs.root_key(), key)
        with patch.dict(rootfs.CFG, void_repository='https://example.org/current'):
            self.assertNotEqual(rootfs.root_key(), key)
        script = (rootfs.HERE / 'host/rootfs.sh').read_text()
        here = rootfs.WORK / 'here'
        (here / 'host').mkdir(parents=True)
        (here / 'host/rootfs.sh').write_text(script + 'true\n')
        with patch.object(rootfs, 'HERE', here):
            self.assertNotEqual(rootfs.root_key(), key)
        (here / 'host/rootfs.sh').write_text(script)
        with patch.object(rootfs, 'HERE', here):
            self.assertEqual(rootfs.root_key(), key)
        fake_module = rootfs.WORK / 'rootfs.py'
        fake_module.write_text(Path(rootfs.__file__).read_text() + '\n# change\n')
        with patch.object(rootfs, '__file__', str(fake_module)):
            self.assertNotEqual(rootfs.root_key(), key)

    def test_the_root_key_holds_through_a_change_to_anything_else(self):
        key = rootfs.root_key()
        with patch.dict(rootfs.CFG, nvidia_options=['another'], vcpus=64, lab_packages=[],
                        build_packages=['another'], opencode_version='9.9.9'):
            self.assertEqual(rootfs.root_key(), key)
        # Enforce literal CFG["key"] subscripts in ROOT_CONFIG_KEYS so dynamic lookups cannot bypass root_key().
        tree = ast.parse(Path(rootfs.__file__).read_text())
        parent = {child: node for node in ast.walk(tree) for child in ast.iter_child_nodes(node)}

        def in_root_key(node):
            cur = parent.get(node)
            while cur is not None:
                if isinstance(cur, ast.FunctionDef) and cur.name == 'root_key':
                    return True
                cur = parent.get(cur)
            return False

        read_keys = set()
        for node in ast.walk(tree):
            if isinstance(node, ast.Name) and node.id == 'CFG':
                if isinstance(node.ctx, ast.Store) or in_root_key(node):
                    continue
                p = parent.get(node)
                self.assertTrue(
                    isinstance(p, ast.Subscript)
                    and p.value is node
                    and isinstance(p.slice, ast.Constant)
                    and isinstance(p.slice.value, str),
                    f'Unexpected non-literal CFG access at line {node.lineno}: {ast.dump(p)}',
                )
                read_keys.add(p.slice.value)
        self.assertEqual(read_keys, set(rootfs.ROOT_CONFIG_KEYS))
        for mod in (void_base, rootfs):
            for retired in ('reached', 'changes', 'reachable_source', 'config_read', 'ROOT_CODE'):
                self.assertFalse(hasattr(mod, retired), f'{mod.__name__}.{retired}')

    def test_a_build_root_installed_without_its_linker_is_not_trusted(self):
        build_root = rootfs.WORK / 'buildroot'
        with patch.object(image, 'BUILD_ROOT', build_root), \
                patch.object(rootfs, 'run', lambda *args, **kw: None):
            with self.assertRaises(SystemExit):
                image.compile_desktop(force=False)
        self.assertFalse(build_root.with_name('buildroot.done').exists())


class RootFits(unittest.TestCase):
    """A root filesystem that grew past its partition stops the build, so no
    image is written that cannot boot."""

    def fits(self, size, gib):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary) / 'root.img'
            with open(root, 'wb') as out:
                out.truncate(size)
            return subprocess.run(['sh', rootfs.HERE / 'host/root-fits.sh', root, str(gib)],
                                  capture_output=True, text=True)

    def test_a_root_as_large_as_its_partition_fits(self):
        self.assertEqual(self.fits(10 << 30, 10).returncode, 0)

    def test_a_root_larger_than_its_partition_stops_the_build(self):
        # As mkfs.btrfs left it: 8.18 GiB for an 8 GiB partition.
        result = self.fits(8788115456, 8)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('raise root_gib', result.stderr)

    def test_the_root_ci_built_on_december_30_fits_its_partition(self):
        result = self.fits(10742661120, rootfs.CFG['root_gib'])
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_the_image_step_checks_the_root_before_it_writes_the_disk(self):
        script = (rootfs.HERE / 'host/image.sh').read_text()
        check = script.index('base/host/root-fits.sh" "$WORK/root.img" "$ROOT_GIB"')
        self.assertLess(script.index('mkfs.btrfs -q -f -L'), check)
        self.assertLess(check, script.index('place-partition.py" "$WORK/root.img" "$OUT"'))

    def test_place_partition_writes_sparse_image_at_offset(self):
        spec = importlib.util.spec_from_file_location(
            'place_partition', rootfs.HERE / 'host/place-partition.py')
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        with tempfile.TemporaryDirectory() as temporary:
            src = Path(temporary) / 'part.img'
            dst = Path(temporary) / 'disk.img'
            with open(src, 'wb') as out:
                out.write(b'HEADER')
                out.seek(2 * 1024 * 1024)
                out.write(b'TAIL')
                out.truncate(3 * 1024 * 1024)
            with open(dst, 'wb') as out:
                out.truncate(5 * 1024 * 1024)
            mod.place(src, dst, 1)
            with open(dst, 'rb') as check:
                check.seek(1 * 1024 * 1024)
                self.assertEqual(check.read(6), b'HEADER')
                check.seek(3 * 1024 * 1024)
                self.assertEqual(check.read(4), b'TAIL')
                check.seek(0)
                self.assertEqual(check.read(6), b'\x00' * 6)


class PinFixture(unittest.TestCase):
    """A cache of the test's own, and a curl that serves what each address is given."""

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.cache = Path(temporary.name) / 'cache'
        self.cache.mkdir()
        self.downloads = {}

        def run(*args, **kw):
            """curl, with what each address serves."""
            command = [str(a) for a in args]
            self.assertEqual(command[0], 'curl')
            Path(command[command.index('-o') + 1]).write_bytes(self.downloads.pop(command[-1]))

        for name, value in [('CACHE', self.cache), ('CFG', dict(rootfs.CFG)), ('run', run)]:
            p = patch.object(rootfs, name, value)
            p.start()
            self.addCleanup(p.stop)

    def tar(self, path, data):
        """An archive of one file."""
        out = io.BytesIO()
        with tarfile.open(fileobj=out, mode='w') as tar:
            info = tarfile.TarInfo(path)
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
        return out.getvalue()


class Spelling(PinFixture):
    def setUp(self):
        super().setUp()
        self.install = rootfs.HERE / 'host/install-spelling.sh'
        self.here = self.cache.parent / 'base for tests'
        self.desktop = self.here / 'desktop'
        self.data = self.desktop / 'spelling'
        self.data.mkdir(parents=True)
        self.files = {'en_US.aff': b'SET UTF-8\n', 'en_US.dic': b'1\nexample\n',
                      'README_en_US.txt': b'Example permission notice\n', 'crowbaros.txt': b'ExampleOS\n'}
        (self.data / 'crowbaros.txt').write_bytes(self.files['crowbaros.txt'])
        (self.data / 'SHA256SUMS').write_text(''.join(
            f'{hashlib.sha256(content).hexdigest()}  {name}\n' for name, content in self.files.items()))
        revision = rootfs.CFG['spelling_revision']
        self.assertRegex(revision, r'^[a-f0-9]{40}$')
        self.source = f'https://raw.githubusercontent.com/LibreOffice/dictionaries/{revision}/en/'
        for name, content in self.files.items():
            if name != 'crowbaros.txt':
                self.downloads[self.source + name] = content

    def stage(self, root, env):
        return subprocess.run(['sh', self.install, root], cwd=self.here,
                              env=dict(os.environ, DESKTOP='desktop', LC_ALL='C', **env),
                              capture_output=True, text=True)

    def test_the_reviewed_list_and_the_three_upstream_pins(self):
        data = rootfs.HERE / 'desktop/spelling'
        pins = (data / 'SHA256SUMS').read_text().splitlines()
        self.assertCountEqual([line[66:] for line in pins], self.files)
        for line in pins:
            self.assertRegex(line, r'^[a-f0-9]{64}  \S+$')
        self.assertIn(f"{rootfs.sha256(data / 'crowbaros.txt')}  crowbaros.txt", pins)
        self.assertEqual((data / 'crowbaros.txt').read_text().splitlines(),
                         'Codex CrowbarOS Fulcrum GPUI Hone Lever OpenCode runit Wayland XBPS'.split())

    def test_two_images_install_the_same_verified_files_from_one_download(self):
        with patch.object(rootfs, 'HERE', self.here):
            for name in ('first image', 'second image'):
                root = self.cache.parent / name
                result = self.stage(root, image.spelling_files())
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(self.downloads, {})
                installed = root / 'usr/share/crowbaros/spelling'
                self.assertEqual({f.name: f.read_bytes() for f in installed.iterdir()}, self.files)
                for path in installed.iterdir():
                    self.assertEqual(path.stat().st_mode & 0o777, 0o644)
                notice = root / 'usr/share/licenses/crowbaros/README_en_US.txt'
                self.assertTrue(notice.samefile(installed / 'README_en_US.txt'))

    def test_a_mismatched_pair_or_notice_stops_the_build(self):
        with patch.object(rootfs, 'HERE', self.here):
            for name in ('en_US.aff', 'en_US.dic', 'README_en_US.txt'):
                with self.subTest(name=name):
                    self.downloads[self.source + name] = b'from another revision'
                    with self.assertRaisesRegex(SystemExit, 'SHA-256'):
                        image.spelling_files()
                    self.downloads[self.source + name] = self.files[name]

    def test_an_unreviewed_change_to_the_project_words_stops_the_image_step(self):
        with patch.object(rootfs, 'HERE', self.here):
            (self.data / 'crowbaros.txt').write_bytes(b'OtherOS\n')
            result = self.stage(self.cache.parent / 'root', image.spelling_files())
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('crowbaros.txt: FAILED', result.stdout)

    def test_corruption_between_download_and_install_stops_the_image_step_and_cache_reuse(self):
        with patch.object(rootfs, 'HERE', self.here):
            env = image.spelling_files()
            path = Path(env['SPELLING_DIC'])
            path.write_bytes(b'1\nother\n')
            result = self.stage(self.cache.parent / 'root', env)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('en_US.dic: FAILED', result.stdout)
            with self.assertRaisesRegex(SystemExit, 'SHA-256'):
                image.spelling_files()
            self.assertFalse(path.exists())


class RustToolchain(PinFixture):
    """The desktop is built with the Rust the configuration pins, installed
    once for each pin."""

    URL = 'https://example.org/dist/rust-9.9.9-x86_64-unknown-linux-gnu.tar.xz'

    def setUp(self):
        super().setUp()
        self.installs = []
        curl = rootfs.run

        def run(*args, **kw):
            command = [str(a) for a in args]
            if command[0] != 'bash':
                return curl(*args, **kw)
            self.assertTrue(command[1].endswith('rust-9.9.9-x86_64-unknown-linux-gnu/install.sh'))
            prefix = Path(next(a for a in command if a.startswith('--prefix=')).split('=', 1)[1])
            (prefix / 'bin').mkdir(parents=True)
            (prefix / 'bin/cargo').write_text('cargo')
            (prefix / 'bin/rustc').write_text('rustc')
            (prefix / 'lib/rustlib/x86_64-unknown-linux-gnu/lib').mkdir(parents=True)
            self.installs.append(command)

        p = patch.object(rootfs, 'run', run)
        p.start()
        self.addCleanup(p.stop)

    def serve(self, data):
        archive = self.tar('rust-9.9.9-x86_64-unknown-linux-gnu/install.sh', data)
        rootfs.CFG['rust_url'] = self.URL
        rootfs.CFG['rust_sha256'] = hashlib.sha256(archive).hexdigest()
        self.downloads[self.URL] = archive

    def test_the_pinned_rust_is_installed_once(self):
        self.serve(b'#!/bin/bash\n')
        toolchain = image.rust_toolchain()
        self.assertTrue((toolchain / 'bin/cargo').exists())
        self.assertIn('--components=rustc,cargo,rust-std-x86_64-unknown-linux-gnu', self.installs[0])
        self.assertEqual(image.rust_toolchain(), toolchain)
        self.assertEqual(len(self.installs), 1)
        kept = sorted(p.name for p in self.cache.iterdir())
        self.assertEqual(len(kept), 2, kept)
        self.assertIn(toolchain.name, kept)
        self.assertTrue(any(name.endswith('.tar.xz') for name in kept), kept)

    def test_a_toolchain_left_without_its_rustc_is_installed_again(self):
        self.serve(b'#!/bin/bash\n')
        half = self.cache / f"rust-{rootfs.CFG['rust_sha256']}-toolchain"
        (half / 'bin').mkdir(parents=True)
        (half / 'bin/cargo').write_text('cargo')
        (half / 'lib/rustlib/x86_64-unknown-linux-gnu/lib').mkdir(parents=True)
        (half / 'left-over').write_text('from the half-made install')
        toolchain = image.rust_toolchain()
        self.assertEqual(toolchain, half)
        self.assertTrue((toolchain / 'bin/rustc').exists())
        self.assertFalse((toolchain / 'left-over').exists())

    def test_a_toolchain_left_without_its_cargo_is_installed_again(self):
        self.serve(b'#!/bin/bash\n')
        half = self.cache / f"rust-{rootfs.CFG['rust_sha256']}-toolchain"
        (half / 'bin').mkdir(parents=True)
        (half / 'bin/rustc').write_text('rustc')
        (half / 'lib/rustlib/x86_64-unknown-linux-gnu/lib').mkdir(parents=True)
        toolchain = image.rust_toolchain()
        self.assertTrue((toolchain / 'bin/cargo').exists())
        self.assertEqual(len(self.installs), 1)

    def test_a_toolchain_left_without_its_standard_library_is_installed_again(self):
        self.serve(b'#!/bin/bash\n')
        half = self.cache / f"rust-{rootfs.CFG['rust_sha256']}-toolchain"
        (half / 'bin').mkdir(parents=True)
        (half / 'bin/cargo').write_text('cargo')
        (half / 'bin/rustc').write_text('rustc')
        toolchain = image.rust_toolchain()
        self.assertTrue((toolchain / 'lib/rustlib/x86_64-unknown-linux-gnu/lib').is_dir())
        self.assertEqual(len(self.installs), 1)

    def test_an_archive_that_is_not_the_pinned_one_is_refused(self):
        self.serve(b'#!/bin/bash\n')
        self.downloads[self.URL] = self.tar('rust-9.9.9-x86_64-unknown-linux-gnu/install.sh', b'other')
        with self.assertRaises(SystemExit):
            image.rust_toolchain()
        self.assertEqual(self.installs, [])


class StaticXbps(PinFixture):
    """The static xbps the builds run is the one the configuration pins."""

    def archive(self, program):
        return self.tar('usr/bin/xbps-install.static', program)

    def pin(self, name, program):
        """Pins an archive whose xbps-install is `program`, which its address
        serves once."""
        archive = self.archive(program)
        url = f'https://example.org/static/{name}'
        rootfs.CFG['xbps_static_url'] = url
        rootfs.CFG['xbps_static_sha256'] = hashlib.sha256(archive).hexdigest()
        self.downloads[url] = archive

    def program(self, xbps=None):
        return ((xbps or rootfs.fetch()) / 'usr/bin/xbps-install.static').read_bytes()

    def test_a_new_pin_runs_the_new_xbps(self):
        self.pin('xbps-static-1.tar', b'the old xbps')
        self.assertEqual(self.program(), b'the old xbps')
        self.pin('xbps-static-2.tar', b'the new xbps')
        self.assertEqual(self.program(), b'the new xbps')

    def test_a_new_pin_at_the_same_address_runs_the_new_xbps(self):
        self.pin('xbps-static.tar', b'the old xbps')
        self.assertEqual(self.program(), b'the old xbps')
        self.pin('xbps-static.tar', b'the new xbps')
        self.assertEqual(self.program(), b'the new xbps')

    def test_another_pin_leaves_the_xbps_a_build_is_using(self):
        self.pin('xbps-static-1.tar', b'the old xbps')
        using = rootfs.fetch()
        self.pin('xbps-static-2.tar', b'the new xbps')
        self.assertNotEqual(rootfs.fetch(), using)
        self.assertEqual(self.program(using), b'the old xbps')

    def test_an_unpacking_that_stopped_partway_is_not_the_xbps(self):
        self.pin('xbps-static-1.tar', b'the xbps')
        with patch.object(rootfs.tarfile.TarFile, 'extractall', side_effect=KeyboardInterrupt), \
                self.assertRaises(KeyboardInterrupt):
            rootfs.fetch()
        self.assertEqual([path.name for path in self.cache.iterdir() if path.is_dir()], [])
        self.assertEqual(self.program(), b'the xbps')

    def test_a_build_downloads_to_a_file_of_its_own(self):
        self.pin('xbps-static-1.tar', b'the xbps')
        pin = rootfs.CFG['xbps_static_sha256']
        others = [self.cache / f'{name}xbps-static-1.tar.part' for name in ('', f'{pin}-', f'{pin[:16]}-')]
        for other in others:
            other.write_bytes(b'another build is writing this')
        self.assertEqual(self.program(), b'the xbps')
        for other in others:
            self.assertEqual(other.read_bytes(), b'another build is writing this')

    def test_an_archive_in_the_cache_that_is_not_the_pinned_one_is_refused_and_removed(self):
        self.pin('xbps-static-1.tar', b'the xbps')
        pin = rootfs.CFG['xbps_static_sha256']
        archive = self.cache / f'{pin}-xbps-static-1.tar'
        archive.write_bytes(b'not the archive')
        with self.assertRaises(SystemExit):
            rootfs.fetch()
        self.assertFalse(archive.exists())
        self.assertEqual(self.program(), b'the xbps')

    def test_an_unpacked_copy_with_no_xbps_in_it_is_unpacked_again(self):
        self.pin('xbps-static-1.tar', b'the xbps')
        pin = rootfs.CFG['xbps_static_sha256']
        (self.cache / f'xbps-static-{pin}/usr').mkdir(parents=True)
        self.assertEqual(self.program(), b'the xbps')

    def test_the_pinned_xbps_is_downloaded_and_unpacked_once(self):
        self.pin('xbps-static-1.tar', b'the xbps')
        self.program()
        with patch.object(rootfs.tarfile, 'open', side_effect=AssertionError('unpacked again')):
            self.assertEqual(self.program(), b'the xbps')
        self.assertEqual(self.downloads, {})

    def test_a_download_that_is_not_the_pinned_archive_is_refused_and_not_kept(self):
        self.pin('xbps-static-1.tar', b'the xbps')
        url = rootfs.CFG['xbps_static_url']
        self.downloads[url] = self.archive(b'another xbps')
        with self.assertRaises(SystemExit):
            rootfs.fetch()
        self.assertEqual(list(self.cache.iterdir()), [])
        self.downloads[url] = self.archive(b'the xbps')
        self.assertEqual(self.program(), b'the xbps')


class BuildFixture(unittest.TestCase):
    """A build with every outside step recorded instead of run."""

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.work = Path(temporary.name) / 'a checkout with spaces/.lab/base'
        self.commands = []
        self.envs = []
        self.cwds = []

        self.image_written = b'the new image'
        self.image_step_stops = False
        self.release, _ = fjord_pair(Path(temporary.name))
        self.pin = murmuration.verify(self.release)
        self.download = self.enterContext(patch.object(rootfs, 'pinned', return_value=self.release))
        self.enterContext(patch.dict(rootfs.CFG, murmuration_files_sha256=self.pin))

        def run(*args, **kw):
            self.commands.append([str(a) for a in args])
            self.envs.append(kw.get('env', {}))
            self.cwds.append(kw.get('cwd'))
            if any(str(a).endswith('host/image.sh') for a in args):
                Path(kw['env']['OUT']).write_bytes(self.image_written)
                if self.image_step_stops:
                    raise SystemExit('the image step stopped partway')

        for mod, patches in [
            (rootfs, [('WORK', self.work), ('ROOTFS', self.work / 'rootfs'),
                      ('run', run), ('install', lambda *args, **kw: None),
                      ('sha256', lambda path: 'digest'), ('rootfs', lambda force: None),
                      ('fetch', lambda: Path('/xbps-static'))]),
            (image, [('TARGET', self.work / 'target'), ('BASE_DISK', self.work / 'base.raw'),
                     ('BUILD_ROOT', self.work / 'buildroot'), ('KEY', self.work / 'id_ed25519'),
                     ('preflight', lambda **kw: None), ('opencode', lambda: Path('/opencode')),
                     ('opencode_license', lambda: Path('/opencode-license')),
                     ('void_apps', lambda: Path('/void-apps')),
                     ('spelling_files', lambda: dict(SPELLING_AFF='/rules', SPELLING_DIC='/words',
                                                     SPELLING_NOTICE='/notice')),
                     ('rust_toolchain', lambda: Path('/rust')),
                     ('appimage_runtime', lambda: Path('/appimage-runtime')),
                     ('ACCOUNT_FILE', Path(temporary.name) / 'account.json')]),
        ]:
            for name, value in patches:
                p = patch.object(mod, name, value)
                p.start()
                self.addCleanup(p.stop)
        self.cargo_home = Path(temporary.name) / 'fresh cargo home'
        p = patch.dict(os.environ, CARGO_HOME=str(self.cargo_home))
        p.start()
        self.addCleanup(p.stop)

    def root(self, kernels, nvidia):
        """A root holding these kernels, with NVIDIA's modules built for those in `nvidia`."""
        for kernel in kernels:
            (rootfs.ROOTFS / 'boot').mkdir(parents=True, exist_ok=True)
            (rootfs.ROOTFS / f'boot/vmlinuz-{kernel}').write_bytes(b'kernel')
            (rootfs.ROOTFS / f'boot/initramfs-{kernel}.img').write_bytes(newc(BOTH))
            modules = rootfs.ROOTFS / 'usr/lib/modules' / kernel
            modules.mkdir(parents=True)
            names = ('nvidia', 'nvidia-modeset', 'nvidia-drm', 'nvidia-uvm') if kernel in nvidia else ()
            (modules / 'modules.dep').write_text(
                ''.join(f'kernel/drivers/video/{name}.ko:\n' for name in names))
        self.work.mkdir(parents=True, exist_ok=True)
        image.KEY.write_text('key')

    def image_step(self):
        return next((c, e) for c, e in zip(self.commands, self.envs)
                    if any(a.endswith('host/image.sh') for a in c))


class Desktop(BuildFixture):
    """What Base's build hands Cargo's build and the image step."""

    def test_a_fresh_cargo_home_has_both_caches_the_build_binds_in(self):
        image.compile_desktop(force=False)
        self.assertTrue((self.cargo_home / 'registry').is_dir())
        self.assertTrue((self.cargo_home / 'git').is_dir())

    def test_the_desktop_builds_with_the_pinned_rust_and_not_voids(self):
        image.compile_desktop(force=False)
        build = next(env for command, env in zip(self.commands, self.envs)
                     if any(str(arg).endswith('host/build.sh') for arg in command))
        self.assertEqual(build['RUST'], '/rust')
        self.assertNotIn('rust', rootfs.CFG['build_packages'])
        self.assertNotIn('cargo', rootfs.CFG['build_packages'])
        script = (rootfs.HERE / 'host/build.sh').read_text()
        self.assertIn('mount --bind "$RUST" "$B/opt/rust"', script)
        self.assertIn('PATH=/opt/rust/bin:/usr/bin:/usr/sbin', script)

    def test_the_build_step_is_handed_every_program_of_the_root_workspace_in_order(self):
        image.compile_desktop(force=False)
        script = str(rootfs.HERE / 'host/build.sh')
        build = next(command for command in self.commands if script in command)
        args = build[build.index(script) + 1:]
        self.assertEqual(args[::2], ['--bin'] * len(image.workspace_programs()))
        self.assertEqual(args[1::2], [
            'crowbaros-shell', 'crowbaros-files', 'crowbaros-editor', 'crowbaros-monitor',
            'crowbaros-viewer', 'crowbaros-calc', 'crowbaros-software', 'crowbaros-theme-studio',
            'crowbaros-transfer', 'crowbaros-studio-settings', 'crowbaros-lever-settings', 'crowbar-helpers',
            'crowbar-launcher', 'crowbar-identity', 'crowbar-lever', 'crowbar-tree-driver', 'crowbar-agent',
            'crowbar-remote', 'crowbar-portal',
            'crowbar-notify', 'crowbar', 'crowbar-transfer', 'crowbar-recorder',
            'crowbar-vendor-updates', 'crowbar-zone-suggestions'])
        self.assertEqual(args[1::2], image.workspace_programs())

    def test_fulcrums_programs_are_left_in_its_own_target_dir_and_the_rest_in_the_workspaces(self):
        self.assertEqual(image.compositor_programs(), ['crowbar-compositor', 'crowbar-probe'])
        self.assertEqual(list(image.binaries()), image.compositor_programs() + image.workspace_programs())
        script = (rootfs.HERE / 'host/build.sh').read_text()
        self.assertIn(
            'CARGO_TARGET_DIR=/target/compositor \\\n'
            '      cargo build --release --locked --offline --manifest-path /src/compositor/Cargo.toml \\\n'
            '        ' + ' '.join(f'--bin {name}' for name in image.compositor_programs()) + '\n', script)
        self.assertIn('--config /src/.cargo/config.toml --manifest-path /src/Cargo.toml', script)
        self.assertTrue((rootfs.ROOT / '.cargo/config.toml').is_file())
        for name, path in image.binaries().items():
            target = 'compositor/release' if name in image.compositor_programs() else 'release'
            self.assertEqual(path, image.TARGET / target / name)

    def test_each_program_is_named_by_the_manifest_in_its_directory(self):
        for name, directory in image.PROGRAMS.items():
            manifest = tomllib.loads((rootfs.ROOT / directory / 'Cargo.toml').read_text())
            built = [target['name'] for target in manifest.get('bin', [])] or [manifest['package']['name']]
            self.assertIn(name, built, directory)
            project = rootfs.ROOT / (image.COMPOSITOR_PROJECT if name in image.compositor_programs() else '')
            members = tomllib.loads((project / 'Cargo.toml').read_text())['workspace']['members']
            self.assertIn((rootfs.ROOT / directory).resolve(),
                          [(project / member).resolve() for member in ['.', *members]], name)

    def test_no_image_is_written_when_the_image_kernel_lacks_nvidias_module(self):
        self.root(['6.18.9_1', '6.18.10_1'], nvidia=['6.18.9_1'])
        with self.assertRaises(SystemExit) as stopped:
            image.build()
        self.assertIn('6.18.10_1', str(stopped.exception))
        self.assertFalse(any(any(a.endswith('host/image.sh') for a in c) for c in self.commands))

    def test_the_image_boots_the_newest_kernel_the_build_checked(self):
        self.root(['6.18.9_1', '6.18.10_1'], nvidia=['6.18.9_1', '6.18.10_1'])
        image.build()
        _, env = self.image_step()
        self.assertEqual(env['KVER'], '6.18.10_1')

    def test_the_kernel_command_line_carries_what_nvidias_driver_needs(self):
        self.root(['6.18.64_1'], nvidia=['6.18.64_1'])
        image.build()
        _, env = self.image_step()
        self.assertIn('nvidia-drm.modeset=1', env['KERNEL_ARGS'].split())
        self.assertIn('nvidia-drm.fbdev=1', env['KERNEL_ARGS'].split())

    def test_nvidias_module_keeps_video_memory_on_disk_across_suspend(self):
        self.root(['6.18.64_1'], nvidia=['6.18.64_1'])
        image.build()
        _, env = self.image_step()
        self.assertEqual(env['NVIDIA_OPTIONS'].split(), [
            'NVreg_PreserveVideoMemoryAllocations=1', 'NVreg_TemporaryFilePath=/var/tmp'])

    def test_the_image_step_writes_nvidias_options_beside_the_packages_own(self):
        script = image_install_scripts()
        self.assertIn('options nvidia $NVIDIA_OPTIONS', script)
        self.assertIn('"$R/etc/modprobe.d/crowbaros-nvidia.conf"', script)
        self.assertNotIn('/etc/modprobe.d/nvidia.conf', script)

    def test_base_build_excludes_dev_features_and_keeps_person_supplementary_groups(self):
        build_script = (rootfs.HERE / 'host/build.sh').read_text()
        for forbidden in ('nested', 'gallery', '--all-features', '--features'):
            self.assertNotIn(forbidden, build_script)
        for script in sorted((rootfs.HERE / 'desktop').iterdir()):
            if not script.is_file():
                continue
            for line in script.read_text().splitlines():
                if 'chpst -u "$PERSON' in line:
                    self.assertIn('id -Gn "$PERSON"', line, f'{script.name}: {line}')

    def test_a_build_that_stops_partway_leaves_the_last_whole_image(self):
        self.root(['6.18.64_1'], nvidia=['6.18.64_1'])
        image.BASE_DISK.write_bytes(b'the last whole image')
        self.image_written = b'half of the new image'
        self.image_step_stops = True
        with self.assertRaises(SystemExit):
            image.build()
        self.assertEqual(image.BASE_DISK.read_bytes(), b'the last whole image')

    def test_a_first_build_that_stops_partway_leaves_no_image(self):
        self.root(['6.18.64_1'], nvidia=['6.18.64_1'])
        self.image_step_stops = True
        with self.assertRaises(SystemExit):
            image.build()
        self.assertFalse(image.BASE_DISK.exists())

    def test_a_finished_build_puts_the_new_image_in_place_of_the_last(self):
        self.root(['6.18.64_1'], nvidia=['6.18.64_1'])
        image.BASE_DISK.write_bytes(b'the last whole image')
        image.build()
        self.assertEqual(image.BASE_DISK.read_bytes(), b'the new image')
        self.assertEqual([path.name for path in self.work.glob('base.raw*')], ['base.raw'])

    def image_programs(self):
        img_cmd, _ = self.image_step()
        return img_cmd[[a.endswith('host/image.sh') for a in img_cmd].index(True) + 1:]

    def built(self, **kw):
        """What a build prints, with every outside step recorded."""
        self.root(['6.18.64_1'], nvidia=['6.18.64_1'])
        with patch('sys.stdout', new_callable=io.StringIO) as printed, \
                patch('sys.stderr', new_callable=io.StringIO):
            image.build(**kw)
        return printed.getvalue()

    def test_the_image_step_gets_each_program_whole(self):
        self.root(['6.18.64_1'], nvidia=['6.18.64_1'])
        image.build()
        programs = self.image_programs()
        self.assertEqual(programs, [str(path) for path in image.image_binaries(lab_account=False).values()])
        self.assertTrue(all(' ' in path for path in programs))

    def test_a_persons_image_is_not_given_fulcrums_test_client(self):
        printed = self.built()
        names = [Path(path).name for path in self.image_programs()]
        self.assertNotIn('crowbar-probe', names)
        self.assertEqual(names, [name for name in image.PROGRAMS if name not in image.LAB_PROGRAMS])
        self.assertNotIn('crowbar-probe', printed)
        self.assertIn('crowbar-compositor: sha256 digest\n', printed)

    def test_default_image_installs_the_pinned_offline_fjord_release(self):
        self.built()
        _, env = self.image_step()
        self.assertEqual(env['MURMURATION_PAIR'], str(self.release))
        self.assertEqual(env['MURMURATION_DIGEST'], self.pin)
        self.download.assert_called_once_with('murmuration', rootfs.CFG['murmuration_url'],
                                              rootfs.CFG['murmuration_sha256'], 'pair.sha256')
        self.assertNotIn('fjord', [Path(path).name for path in self.image_programs()])

    def test_an_edited_cache_cannot_supply_its_own_build_record_or_notices(self):
        self.root(['6.18.64_1'], nvidia=['6.18.64_1'])
        for name in ('edition.json', 'LICENSE', 'THIRD-PARTY.txt', 'COPYRIGHT-library.html'):
            path = self.release / name
            contents = path.read_bytes()
            path.write_bytes(contents + b'\n')
            with self.subTest(name=name), self.assertRaisesRegex(SystemExit, 'Murmuration pair refused'):
                image.build()
            self.assertEqual(self.commands, [])
            path.write_bytes(contents)

    def test_an_image_without_murmuration_skips_the_download_and_install(self):
        self.built(without_murmuration=True)
        self.download.assert_not_called()
        _, env = self.image_step()
        self.assertEqual((env['MURMURATION_PAIR'], env['MURMURATION_DIGEST']), ('', ''))

    def test_a_murmuration_pair_is_passed_to_the_image_step_without_becoming_a_program(self):
        self.root(['6.18.64_1'], nvidia=['6.18.64_1'])
        pair, record = fjord_pair(self.work)
        image.build(murmuration_pair=pair, murmuration_record=record)
        self.download.assert_not_called()
        _, env = self.image_step()
        self.assertEqual(env['MURMURATION_PAIR'], str(pair))
        self.assertEqual(env['MURMURATION_DIGEST'], murmuration.verify(pair))
        self.assertNotIn('fjord', [Path(path).name for path in self.image_programs()])

    def test_an_untrusted_pair_stops_before_compilation_or_image_assembly(self):
        self.root(['6.18.64_1'], nvidia=['6.18.64_1'])
        pair, record = fjord_pair(self.work)
        (pair / 'fjord').write_bytes(b'unrecorded')
        for source, pin in [(pair, None), (None, record), (pair, record)]:
            with self.assertRaisesRegex(SystemExit, 'Murmuration pair refused'):
                image.build(murmuration_pair=source, murmuration_record=pin)
        self.assertEqual(self.commands, [])

    def test_omitting_murmuration_cannot_silently_drop_a_local_pair_or_record(self):
        self.work.mkdir(parents=True)
        pair, record = fjord_pair(self.work)
        for source, pin in [(pair, None), (None, record), (pair, record)]:
            with self.assertRaisesRegex(SystemExit, 'without-murmuration'):
                image.build(murmuration_pair=source, murmuration_record=pin, without_murmuration=True)
        self.download.assert_not_called()
        self.assertEqual(self.commands, [])

    def test_an_account_file_does_not_bring_fulcrums_test_client(self):
        image.ACCOUNT_FILE.write_text(json.dumps(
            {'name': 'ada', 'password_hash': '$6$saltsalt$' + 'h' * 86}))
        printed = self.built()
        self.assertNotIn('crowbar-probe', [Path(path).name for path in self.image_programs()])
        self.assertNotIn('crowbar-probe', printed)

    def test_an_image_built_with_the_lab_account_is_given_fulcrums_test_client(self):
        printed = self.built(lab_account=True)
        programs = self.image_programs()
        self.assertEqual(programs, [str(path) for path in image.binaries().values()])
        self.assertEqual([Path(path).name for path in programs], list(image.PROGRAMS))
        self.assertIn(str(image.TARGET / 'compositor/release/crowbar-probe'), programs)
        self.assertIn('crowbar-probe: sha256 digest\n', printed)
        self.assertIn('for path in "$@"; do install -D -m 755 "$path" "$R/usr/local/bin/$(basename "$path")"; done',
                      (rootfs.HERE / 'host/image.sh').read_text())

    def test_fulcrums_test_client_is_built_whichever_image_the_build_is_for(self):
        self.assertEqual(image.LAB_PROGRAMS, ('crowbar-probe', 'crowbar-tree-driver'))
        self.assertEqual(list(image.binaries()), list(image.PROGRAMS))
        self.assertEqual(image.PROGRAMS['crowbar-probe'], 'compositor/probe')
        self.assertIn('crowbar-probe', image.compositor_programs())
        self.assertIn('--bin crowbar-probe', (rootfs.HERE / 'host/build.sh').read_text())

    def test_a_persons_image_is_not_given_levers_tree_driver(self):
        printed = self.built()
        names = [Path(path).name for path in self.image_programs()]
        self.assertNotIn('crowbar-tree-driver', names)
        self.assertIn('crowbar-lever', names)
        self.assertNotIn('crowbar-tree-driver', printed)
        self.assertIn('crowbar-lever: sha256 digest\n', printed)

    def test_an_account_file_does_not_bring_levers_tree_driver(self):
        image.ACCOUNT_FILE.write_text(json.dumps(
            {'name': 'ada', 'password_hash': '$6$saltsalt$' + 'h' * 86}))
        printed = self.built()
        self.assertNotIn('crowbar-tree-driver', [Path(path).name for path in self.image_programs()])
        self.assertNotIn('crowbar-tree-driver', printed)

    def test_an_image_built_with_the_lab_account_is_given_levers_tree_driver(self):
        printed = self.built(lab_account=True)
        programs = self.image_programs()
        self.assertIn(str(image.TARGET / 'release/crowbar-tree-driver'), programs)
        self.assertIn('crowbar-tree-driver: sha256 digest\n', printed)

    def test_levers_tree_driver_is_built_whichever_image_the_build_is_for(self):
        self.assertEqual(image.PROGRAMS['crowbar-tree-driver'], 'lever')
        self.assertIn('crowbar-tree-driver', image.workspace_programs())
        self.assertEqual(image.binaries()['crowbar-tree-driver'], image.TARGET / 'release/crowbar-tree-driver')

    def test_calculator_and_shared_evaluator_are_built_with_the_desktop(self):
        self.assertIn('crowbaros-calc', image.workspace_programs())
        self.assertEqual(image.PROGRAMS['crowbaros-calc'], 'apps/calc')
        entry = (rootfs.ROOT / 'apps/calc/packaging/com.crowbaros.Calc.desktop').read_text()
        self.assertIn('Exec=crowbaros-calc', entry)
        self.assertIn('apps/calc/packaging/com.crowbaros.Calc.desktop',
                      image_install_scripts())

    def test_native_entries_name_their_own_scalable_desktop_icons(self):
        entries = sorted(rootfs.ROOT.glob('apps/*/packaging/com.crowbaros.*.desktop'))
        icons = rootfs.HERE / 'desktop/icons'
        script = image_install_scripts()
        expected = set()
        for entry in entries:
            if entry.stem == 'com.crowbaros.LeverSettings':
                continue
            with self.subTest(app=entry.stem):
                expected.add(entry.with_suffix('.svg').name)
                self.assertIn(str(entry.relative_to(rootfs.ROOT)), script)
                self.assertIn(f'Icon={entry.stem}', entry.read_text().splitlines())
        self.assertIn('install -m 644 "$DESKTOP"/icons/*.svg "$R/usr/share/icons/hicolor/scalable/apps/"', script)
        self.assertEqual({file.name for file in icons.glob('*.svg')}, expected)

    def test_files_is_built_with_the_desktop(self):
        self.assertIn('crowbaros-files', image.workspace_programs())
        self.assertEqual(image.PROGRAMS['crowbaros-files'], 'apps/files')

    def test_transfer_is_installed_and_accepts_all_the_paths_selected_in_files(self):
        self.assertIn('crowbaros-transfer', image.workspace_programs())
        self.assertEqual(image.PROGRAMS['crowbaros-transfer'], 'apps/transfer')
        entry = 'apps/transfer/packaging/com.crowbaros.Transfer.desktop'
        self.assertIn('Exec=crowbaros-transfer -- %F', (rootfs.ROOT / entry).read_text().splitlines())
        self.assertIn(entry, image_install_scripts())

    def test_viewer_is_built_with_pdf_tools_and_installed_mime_handlers(self):
        self.assertIn('crowbaros-viewer', image.workspace_programs())
        self.assertEqual(image.PROGRAMS['crowbaros-viewer'], 'apps/viewer')
        self.assertIn('poppler', rootfs.CFG['packages'])
        self.assertIn('poppler', rootfs.CFG['build_packages'])
        for package in ('qpdf', 'ffmpeg6', 'libheif-tools', 'libjxl-tools',
                        'vips', 'libvips-heif', 'libvips-jxl'):
            self.assertIn(package, rootfs.CFG['packages'])
            self.assertIn(package, rootfs.CFG['build_packages'])
        entry = (rootfs.ROOT / 'apps/viewer/packaging/com.crowbaros.Viewer.desktop').read_text()
        defaults = (rootfs.HERE / 'desktop/mimeapps.list').read_text()
        for mime in ('image/png', 'image/jpeg', 'image/webp', 'image/gif', 'image/bmp', 'image/tiff',
                     'image/svg+xml', 'image/heif', 'image/heic', 'image/avif', 'image/jxl',
                     'application/pdf', 'video/mp4', 'video/x-matroska', 'video/webm',
                     'video/quicktime', 'video/vnd.avi', 'video/x-msvideo', 'video/mpeg', 'video/ogg',
                     'video/x-theora+ogg', 'video/3gpp', 'video/mp2t', 'video/x-ms-wmv',
                     'audio/mpeg', 'audio/flac', 'audio/ogg', 'audio/opus', 'audio/x-opus+ogg',
                     'audio/x-vorbis+ogg', 'audio/x-flac+ogg', 'audio/x-speex+ogg',
                     'audio/vnd.wave', 'audio/wav', 'audio/x-wav', 'audio/mp4', 'audio/aac',
                     'audio/webm', 'audio/x-aiff', 'audio/x-ms-wma', 'audio/x-matroska'):
            self.assertIn(mime + ';', entry)
            self.assertIn(mime + '=com.crowbaros.Viewer.desktop', defaults)
        self.assertIn('apps/viewer/packaging/com.crowbaros.Viewer.desktop',
                      image_install_scripts())

    def test_the_desktops_helpers_are_one_program_built_with_the_desktop(self):
        self.assertEqual(image.PROGRAMS['crowbar-helpers'], 'base/helpers')
        self.assertIn('crowbar-helpers', image.workspace_programs())
        self.assertEqual(image.binaries()['crowbar-helpers'].name, 'crowbar-helpers')

    def test_the_launcher_is_a_program_of_its_own_and_no_link_to_the_helpers(self):
        self.assertEqual(image.PROGRAMS['crowbar-launcher'], 'base/launcher')
        self.assertIn('crowbar-launcher', image.workspace_programs())
        self.assertEqual(image.binaries()['crowbar-launcher'].name, 'crowbar-launcher')
        image_sh = image_install_scripts()
        links = re.search(r'for helper in ([^;]+); do\n    ln -sfn crowbar-helpers ', image_sh)
        self.assertEqual(links[1].split(), ['unlock', 'shell-connect', 'ctrl-alt-del', 'snapshots', 'root-helper', 'boot-kernel', 'log-limit'])
        self.assertIn('exec /usr/local/bin/crowbar-launcher\n', (rootfs.HERE / 'desktop/launcher-run').read_text())

    def test_the_lab_installer_receives_whole_packages_and_no_desktop_binaries(self):
        packages = ['two words', 'pkg-*']
        with patch.dict(rootfs.CFG, lab_packages=packages):
            self.built(lab_account=True)
        command, env = self.image_step()
        self.assertEqual(recorded_install(self.work, command, env), [
            '-y', '-r', str(self.work / 'rootfs-lab.part'), '-c', str(self.work / 'package cache'),
            '-R', rootfs.CFG['void_repository'], *packages,
        ])

    def test_a_lab_package_cannot_disappear_or_name_two_packages(self):
        self.root(['6.18.64_1'], nvidia=['6.18.64_1'])
        for name in ('', 'one\ntwo'):
            with self.subTest(name=name), patch.dict(rootfs.CFG, lab_packages=[name]):
                with self.assertRaisesRegex(SystemExit, 'single-line name'):
                    image.build(lab_account=True)

    def test_check_tools_are_only_in_an_image_built_for_the_lab_checks(self):
        self.assertIn('python3', rootfs.CFG['packages'])
        self.assertNotIn('python3', rootfs.CFG['lab_packages'])
        self.assertIn('wl-clipboard', rootfs.CFG['packages'])
        self.assertNotIn('wl-clipboard', rootfs.CFG['lab_packages'])
        self.assertTrue(set(rootfs.CFG['lab_packages']).isdisjoint(rootfs.CFG['packages']))
        self.root(['6.18.64_1'], nvidia=['6.18.64_1'])
        image.build()
        _, person = self.image_step()
        self.assertEqual(person['LAB_PACKAGES'], '')
        self.assertEqual(person['STUB_MODEL'], '')
        self.assertEqual(person['APPIMAGE_RUNTIME'], '')
        self.assertEqual(person['OPENCODE'], '/opencode')
        self.assertEqual(person['OPENCODE_LICENSE'], '/opencode-license')
        self.commands.clear()
        self.envs.clear()
        image.build(lab_account=True)
        _, lab = self.image_step()
        self.assertEqual(lab['LAB_PACKAGES'].split(),
                         ['libadwaita-demo', 'squashfs-tools',
                      'python3-gobject', 'gtk4', 'python3-pyqt6-gui', 'python3-pyqt6-widgets', 'qt6-wayland-client'])
        self.assertEqual(lab['APPIMAGE_RUNTIME'], '/appimage-runtime')
        self.assertEqual(lab['XBPS'], '/xbps-static/usr/bin')
        self.assertTrue(lab['STUB_MODEL'].endswith('lab/void/stub_model.py'))
        self.assertEqual(lab['OPENCODE'], '/opencode')
        for env in (person, lab):
            self.assertEqual((env['SPELLING_AFF'], env['SPELLING_DIC'], env['SPELLING_NOTICE']),
                             ('/rules', '/words', '/notice'))
            self.assertEqual(env['VOID_APPS'], '/void-apps')
        self.assertIn('sh "$REPO_ROOT/base/host/install-spelling.sh" "$ROOT_ARG"',
                      image_install_scripts())

    def test_base_carries_the_packages_of_the_commands_people_expect(self):
        for pkg in ('ncurses', 'iputils', 'traceroute', 'mdocml', 'man-pages', 'file', 'e2fsprogs', 'iw',
                    'ethtool', 'xz', 'bind-utils', 'wget', 'psmisc', 'nano', 'wl-clipboard', 'htop',
                    'openbsd-netcat', 'whois', 'time'):
            self.assertIn(pkg, rootfs.CFG['packages'])

    def test_multilingual_replies_have_separate_regular_and_bold_fallback_faces(self):
        for package in ('noto-fonts-cjk-sans', 'noto-fonts-ttf'):
            with self.subTest(package=package):
                self.assertIn(package, rootfs.CFG['packages'])

    def test_starship_is_the_interactive_bash_prompt_for_the_person(self):
        self.assertIn('starship', rootfs.CFG['packages'])
        desktop = rootfs.HERE / 'desktop'
        config = tomllib.loads((desktop / 'starship.toml').read_text())
        self.assertEqual(config['format'], '[$directory$git_branch$git_status]($style)$character')
        self.assertEqual(config['character']['success_symbol'], '[❯](bold cyan)')
        script = image_install_scripts()
        self.assertIn('"$DESKTOP/starship.toml" "$config/starship.toml"', script)
        self.assertEqual(config['git_status']['format'], '[$all_status]($style)')
        self.assertNotRegex((desktop / 'starship.toml').read_text(), r'[\ue000-\uf8ff]')
        self.assertIn('"$DESKTOP/starship.LICENSE" "$R/usr/share/licenses/crowbaros/starship.LICENSE"', script)
        self.assertIn('cat "$DESKTOP/starship.bash" >> "$R/home/$PERSON/.bashrc"', script)
        hook = (desktop / 'starship.bash').read_text()
        probe = 'starship() { echo "echo initialized"; }\n' + hook
        for flags, term, expected in [('-c', 'xterm', ''), ('-ic', 'linux', ''), ('-ic', 'xterm', 'initialized')]:
            result = subprocess.run(['bash', '--norc', flags, probe], env=dict(os.environ, TERM=term),
                                    capture_output=True, text=True, check=True)
            self.assertEqual(result.stdout.strip(), expected)

    def test_claude_review_sandbox_dependencies_are_bundled_in_base(self):
        for package in ('bubblewrap', 'socat', 'ripgrep'):
            with self.subTest(package=package):
                self.assertIn(package, rootfs.CFG['packages'])

    def test_opencode_ripgrep_and_git_are_bundled_in_base(self):
        self.assertIn('ripgrep', rootfs.CFG['packages'])
        self.assertIn('git', rootfs.CFG['packages'])
        for pkg in ('github-cli', 'curl', 'jq', 'fd', 'unzip', 'zip', 'zstd', 'patch', 'rsync', 'tree', 'python3'):
            self.assertIn(pkg, rootfs.CFG['packages'])
        version = rootfs.CFG['opencode_version']
        self.assertEqual(len(rootfs.CFG['opencode_sha256']), 64)
        self.assertTrue(rootfs.CFG['opencode_url'].endswith(f'/v{version}/opencode-linux-x64.tar.gz'))
        image_sh = image_install_scripts()
        self.assertIn('install_bin 755 "$OPENCODE" "$R/usr/local/bin/opencode"', image_sh)
        self.assertIn('install -D -m 644 "$OPENCODE_LICENSE" "$R/usr/share/licenses/opencode/LICENSE"', image_sh)
        self.assertTrue(rootfs.CFG['opencode_license_url'].endswith(f'/v{version}/LICENSE'))
        self.assertEqual(len(rootfs.CFG['opencode_license_sha256']), 64)
        self.assertIn('install -D -m 755 "$STUB_MODEL" "$R/usr/local/lib/crowbar-lab/stub-model.py"', image_sh)

    def test_bundled_opencode_is_a_version_lever_accepts_for_reviews(self):
        review = (rootfs.ROOT / 'lever/src/opencode/review.rs').read_text()
        [oldest] = re.findall(r'const MIN_VERSION: \(u64, u64, u64\) = \((\d+), (\d+), (\d+)\);', review)
        bundled = rootfs.CFG['opencode_version'].split('.')
        self.assertGreaterEqual([int(part) for part in bundled], [int(part) for part in oldest])

    def test_base_ships_gitconfig_for_gh(self):
        gitconfig = (rootfs.HERE / 'system/gitconfig').read_text()
        for host in ('https://github.com', 'https://gist.github.com'):
            section = re.search(rf'\[credential "{re.escape(host)}"\](.*?)(?=\n\[|\Z)', gitconfig, re.S)
            self.assertIsNotNone(section, f'missing credential section for {host}')
            helpers = re.findall(r'^[ \t]*helper[ \t]*=[ \t]*(.*)$', section[1], re.M)
            self.assertEqual(helpers, ['', boot_checks.GH_GIT_CREDENTIAL_HELPER])
        self.assertNotIn('user.name', gitconfig)
        self.assertNotIn('user.email', gitconfig)

        image_sh = image_install_scripts()
        self.assertIn('install -D -m 644 "$REPO_ROOT/base/system/gitconfig" "$R/etc/gitconfig"', image_sh)

    def install_skills(self):
        image_sh = (rootfs.HERE / 'host/image.sh').read_text()
        self.assertLess(image_sh.index('install-desktop.sh" "$R" skills'),
                        image_sh.index('.crowbar-factory-home.tar'))
        stage = self.work / 'staging'
        (stage / 'home/person').mkdir(parents=True, exist_ok=True)
        desktop = rootfs.HERE / 'desktop'
        subprocess.run(['sh', str(rootfs.HERE / 'host/install-desktop.sh'), str(stage), 'skills'],
                       check=True,
                       env=dict(os.environ, PERSON='person', DESKTOP=str(desktop),
                                REPO_ROOT=str(rootfs.ROOT), CROWBAR_SKIP_CHOWN='1'))
        return stage / 'home/person/.agents/skills'

    def test_image_skills_leave_the_persons_own_skill_alone(self):
        skills = self.install_skills()
        for name in ('crowbaros', 'council'):
            guide = skills / name
            self.assertEqual(guide.readlink(), Path(boot_checks.SYSTEM_SKILLS_DIR) / name)
            guide.unlink()
            guide.symlink_to('../my-guide')
            self.install_skills()
            self.assertEqual(guide.readlink(), Path('../my-guide'))
            guide.unlink()
            guide.mkdir()
            (guide / 'SKILL.md').write_text('My guide')
            self.install_skills()
            self.assertEqual(list(guide.iterdir()), [guide / 'SKILL.md'])
            self.assertEqual((guide / 'SKILL.md').read_text(), 'My guide')

    def test_installed_guides_keep_software_and_delegation_separate(self):
        skills = self.install_skills()
        shipped = self.work / 'staging/usr/share/crowbaros/skills'
        for name in ('crowbaros', 'council'):
            self.assertEqual((skills / name).readlink(), Path(boot_checks.SYSTEM_SKILLS_DIR) / name)
            for path in (rootfs.HERE / 'desktop/skills' / name).glob('*.md'):
                installed = shipped / name / path.name
                self.assertEqual(installed.read_bytes(), path.read_bytes())
                self.assertEqual(installed.stat().st_mode & 0o777, 0o644)
                for link in re.findall(r'(?<!!)\[[^]]*\]\(([^)]+)\)', installed.read_text()):
                    self.assertTrue((installed.parent / link).is_file(), f'{installed.name} links to {link}')

        guide = shipped / 'crowbaros'
        entry = (guide / 'SKILL.md').read_text()
        self.assertIn('name: crowbaros', entry)
        self.assertIn('list_harnesses(search=', entry)
        topics = {label: guide / target for label, target in re.findall(r'\[([^]]+)\]\(([^)]+)\)', entry)}
        self.assertEqual(set(topics), {'System', 'Software', 'GitHub', 'Delegation'})
        self.assertEqual({'SKILL.md', *(path.name for path in topics.values())}, set(boot_checks.CROWBAROS_GUIDES))
        self.assertIn('crowbar describe <thing> <act>', topics['System'].read_text())
        github = topics['GitHub'].read_text()
        for guide_text in (entry, topics['System'].read_text(), github):
            self.assertIn('request_secret', guide_text)
        for guide_text in (entry, topics['System'].read_text()):
            wording = ' '.join(guide_text.lower().split())
            self.assertIn('`pending`', wording)
            self.assertIn('finish your turn and do not ask again while the card is open', wording)
        for term in ('gh auth status', 'CROWBAR_THREAD_ID', 'gh auth login --with-token < "$file"'):
            self.assertIn(term, github)
        software = topics['Software'].read_text()
        delegation = topics['Delegation'].read_text()
        self.assertIn('crowbar software', software)
        listed = next(line for line in entry.splitlines() if '(software.md)' in line)
        for phrase in ('install, set up, update or remove apps and packages', 'bring the machine up to date',
                       'make a website an app'):
            self.assertIn(phrase, listed)
        self.assertNotIn('xbps-install', entry + software)
        told = ' '.join(software.split())
        self.assertIn("give the `app.name` together with the package's `name`", told)
        self.assertIn('say what the package is from its `description`', told)
        shared = re.search(r"packages can share an app's name, as `(\S+)` and `(\S+)` do", told)
        recipes = (rootfs.ROOT / 'libs/crowbar-actions/recipes').glob('*.toml')
        catalog = {name for path in recipes for name in
                   (path.stem, *tomllib.loads(path.read_text()).get('void', {}).get('packages', []))}
        self.assertEqual(catalog & set(shared.groups()), set())
        for command in ('crowbar software', 'xbps-query', 'crowbar vendor-apps'):
            self.assertNotIn(command, entry + delegation)
        council = (shipped / 'council/SKILL.md').read_text()
        self.assertIn('name: council', council)
        self.assertIn('Run the council', council)
        self.assertIn('“Do this review yourself. Don’t give it to other threads.”', ' '.join(council.split()))
        self.assertIn('It can give part of its work to others within the limits', ' '.join(delegation.split()))
        less_access = next(part for part in council.split('\n\n') if 'shows less `access`' in part)
        less_access = ' '.join(less_access.split())
        self.assertIn('Leave `access` out', less_access)
        self.assertNotIn('ask about it again', less_access)
        for told in (delegation, council):
            told = ' '.join(told.split())
            for phrase in (
                'background command or subagent',
                'scheduled jobs',
                'ask the person to continue',
                'When Lever returns delegate results',
                'without a new message',
                '"workspace":{"type":"copy"',
                '"workspace":{"type":"root"}',
                '`allows` says whether it can',
                '`compare_with`',
                '`git merge-base main HEAD`',
                '`git -C SOURCE merge-base main $(git rev-list --max-parents=0 HEAD)`',
                '`copies`',
                'stay on disk',
            ):
                self.assertIn(phrase, told)
            self.assertNotIn('Delegates share this folder', told)
        second = council.split('## Check the fixes', 1)[1].split('## ', 1)[0]
        for phrase in ('`continue_child`', '"start":{"revision":', 'git diff lever-previous lever-start --',
                       'git diff lever-base lever-start --', 'fresh independent', 'new copy'):
            self.assertIn(phrase, ' '.join(second.split()))
        told = ' '.join(council.split())
        for phrase in (
            'Give each reviewer that can change files a copy',
            'A reviewer that can only read gets no copy and shares this folder',
            "Don't put that reviewer in this folder unless the person agrees.",
        ):
            self.assertIn(phrase, told)
        self.assertNotIn("reviewer that gets this thread's access a copy", told)
        shares = next(part for part in council.split('\n\n') if 'For a reviewer that shares this folder' in part)
        shares = ' '.join(shares.split())
        self.assertIn('Name the changed files, uncommitted and untracked ones included', shares)
        self.assertIn('leave the `lever-base` command out', shares)
        told = ' '.join(delegation.split())
        self.assertIn('Only a delegate that can change files gets one.', told)
        self.assertIn('To make sure of the folder, pass `"workspace":{"type":"root"}`.', told)
        self.assertIn('A change and the `after` that checks it share this folder', told)
        shows = (
            '(d=$(mktemp -d) && trap \'rm -rf -- "$d"\' EXIT && '
            'export GIT_INDEX_FILE="$d/index" && '
            'git read-tree $(git rev-parse -q --verify HEAD) lever-start && '
            'git update-index -q --refresh && '
            'git ls-files -moz --exclude-standard --exclude="${d##*/}/" >"$d/new" && '
            'export GIT_OBJECT_DIRECTORY="$d" && '
            '{ test ! -s "$d/new" || git --literal-pathspecs add --ignore-errors '
            '--pathspec-from-file="$d/new" --pathspec-file-nul; '
            'GIT_ALTERNATE_OBJECT_DIRECTORIES=.git/objects git diff --cached lever-start; })'
        )
        self.assertIn(shows, told)
        self.assertIn('Never delete a file here only because a copy lacks it.', ' '.join(delegation.split()))
        for phrase in ('`integrate_task`', 'leave the choice to them', 'the recovery point as `integration`',
                       'no permission to publish or delete'):
            self.assertIn(phrase, ' '.join(delegation.split()))
        for told in (delegation, council):
            checking = next((part for part in told.split('\n\n') if '`checking-sign-in`' in part), '')
            self.assertIn('ask again', ' '.join(checking.split()))
            self.assertIn('`message`', checking)
            unknown = next((part for part in told.split('\n\n') if '`sign-in-unknown`' in part), '')
            self.assertIn('Check harnesses', ' '.join(unknown.split()))
            unread = next(part for part in told.split('\n\n') if '`catalog-unknown`' in part)
            self.assertIn('`list_harnesses`', unread)
            self.assertIn('ask again', ' '.join(unread.split()))
        for tool in ('delegate_targets', 'delegate', 'task_result', 'cancel_task', 'remove_task_copies'):
            self.assertNotIn(f'`{tool}`', entry + software)
            self.assertIn(f'`{tool}`', delegation)
            self.assertIn(f'`{tool}`', council)
        for tool in ('list_projects', 'launch_thread', 'plain_talk', 'request_id', 'link'):
            self.assertIn(f'`{tool}`', delegation)
        for phrase in ('native helper', 'Side', 'attached', 'Super+Escape', 'verified project', 'No project'):
            self.assertIn(phrase, delegation)
        for option in ('access', 'after', 'continue_child', 'context', 'messages', 'files', 'done_when', 'stop_when'):
            self.assertIn(f'`{option}`', delegation)
        for gone in ('review_targets', 'reuse_child', 'earlier_turns', '`research', '"desktop"', '"work"'):
            self.assertNotIn(gone, entry + delegation + council)
        self.assertIn('A native helper belongs to the harness', delegation)
        self.assertIn('can keep working after the turn ends', ' '.join(delegation.split()))
        self.assertIn('Stop on the source reaches its helpers', delegation)
        for phrase in (
            'One named delegation target on a message',
            'ask the person first',
            'Applies:',
            'Stays idle:',
            'Hone',
        ):
            self.assertIn(phrase, delegation)
        self.assertIn('delegation target', entry)
        self.assertIn('Hone', entry)

    def test_github_waits_load_only_from_the_installed_github_guide(self):
        self.install_skills()
        guide = self.work / 'staging/usr/share/crowbaros/skills/crowbaros'
        entry = (guide / 'SKILL.md').read_text()
        self.assertNotIn('pull request', entry.split('---', 2)[1])
        self.assertIn('watch a pull request', next(line for line in entry.splitlines() if '(github.md)' in line))
        recipe = (guide / 'github.md').read_text()
        for term in ('gh pr view', 'process_exited', 'set_wait'):
            self.assertNotIn(term, entry)
            self.assertIn(term, recipe)
        for phrase in ('end the turn', 'restart', 'unknown', 'kill -TERM "-$pid"'):
            self.assertIn(phrase, ' '.join(recipe.split()))
        self.assertLess(recipe.index('`end_wait`'), recipe.index('kill -TERM'))

    @unittest.skipUnless(shutil.which('jq'), 'needs jq to check the GitHub filter')
    def test_github_watcher_ignores_transient_states_and_detects_a_change_to_report(self):
        self.install_skills()
        recipe = (self.work / 'staging/usr/share/crowbaros/skills/crowbaros/github.md').read_text()
        query = recipe.split("--jq '", 1)[1].split("'", 1)[0]

        def snapshot(mergeable='MERGEABLE', status='IN_PROGRESS', result='', legacy='PENDING',
                     review='APPROVED', reverse=False):
            checks = [{'name': 'Tests', 'status': status, 'conclusion': result},
                      {'context': 'Lint', 'state': legacy}]
            reviews = [{'id': 'first', 'state': review}, {'id': 'last', 'state': 'COMMENTED'}]
            return json.dumps({'mergeable': mergeable, 'statusCheckRollup': checks[::-1] if reverse else checks,
                               'reviews': reviews, 'comments': []})

        same = [snapshot(), snapshot(mergeable='UNKNOWN'), snapshot(status='QUEUED'), snapshot(reverse=True)]
        changed = [snapshot(mergeable='CONFLICTING'), snapshot(status='COMPLETED', result='SUCCESS'),
                   snapshot(status='COMPLETED', result='FAILURE'), snapshot(legacy='FAILURE'),
                   snapshot(review='DISMISSED'), snapshot(review='PENDING')]
        empty = json.loads(snapshot())
        empty['statusCheckRollup'] = []
        same.append(json.dumps(empty))
        more = json.loads(snapshot())
        more['statusCheckRollup'].append({'name': 'Deploy', 'status': 'QUEUED'})
        same.append(json.dumps(more))
        output = subprocess.check_output(['jq', '-rc', query], text=True, input='\n'.join(same + changed)).splitlines()
        self.assertEqual(len(output), 3 * (len(same) + len(changed)))
        results, conflicts, pending = output[::3], output[1::3], output[2::3]
        self.assertEqual(results[:len(same)], [results[0]] * len(same))
        self.assertEqual(len(set(results)), len(changed))
        self.assertEqual(conflicts[1], 'UNKNOWN')
        self.assertEqual(conflicts[len(same)], 'CONFLICTING')
        self.assertNotIn('Deploy', results[len(same) - 1])
        self.assertIn('Deploy', pending[len(same) - 1])

    def test_github_watcher_ends_on_the_first_change_read_error_or_limit(self):
        self.install_skills()
        recipe = (self.work / 'staging/usr/share/crowbaros/skills/crowbaros/github.md').read_text()
        command = recipe.split('```sh\n', 1)[1].split('```', 1)[0]
        wait_for_exit = command.replace('setsid -f ', 'setsid -f --wait ', 1)
        (self.work / 'sleep').symlink_to(shutil.which('true'))
        gh = self.work / 'gh'
        gh.write_text('''#!/bin/sh
[ "$1 $2" = "pr view" ] || exit 1
echo read >> calls
case "$result-$(wc -l < calls)" in
  conflict-1|conflict-3) printf 'pending\\nCONFLICTING\\n' ;;
  conflict-2) printf 'pending\\nUNKNOWN\\n' ;;
  conflict-4) printf 'pending\\nMERGEABLE\\n' ;;
  pending-1) printf 'pending\\nUNKNOWN\\n[]\\n' ;;
  pending-2) printf 'pending\\nMERGEABLE\\n[Tests]\\n' ;;
  pending-3) printf 'pending\\nMERGEABLE\\n[Tests,Deploy]\\n' ;;
  pending-4|changed-3) echo merged ;;
  failed-3|unavailable-1) exit 1 ;;
  *) echo pending ;;
esac
''')
        gh.chmod(0o755)
        reads = self.work / 'calls'
        for result, count, code in [
            ('changed', 3, 0), ('failed', 3, 1), ('unavailable', 1, 1), ('unchanged', 31, 8),
            ('conflict', 4, 0), ('pending', 4, 0),
        ]:
            with self.subTest(result=result):
                reads.write_text('')
                ran = subprocess.run(['bash', '-o', 'pipefail', '-c', wait_for_exit], cwd=self.work,
                                     env={'PATH': f'{self.work}:{os.defpath}', 'result': result},
                                     timeout=10, capture_output=True, text=True)
                self.assertEqual(ran.returncode, code, ran.stderr)
                self.assertEqual(reads.read_text().splitlines(), ['read'] * count)
                if count == 1:
                    self.assertEqual(ran.stdout, '')
                else:
                    self.assertEqual(ran.stdout.splitlines()[0], 'pending')
                    self.assertRegex(ran.stdout.splitlines()[-1], r'^pid=\d+$')

    def test_installed_guide_covers_visible_edits_with_and_without_viewer(self):
        self.install_skills()
        guide = self.work / 'staging/usr/share/crowbaros/skills/crowbaros'
        entry = (guide / 'SKILL.md').read_text()
        description = entry.split('---', 2)[1]
        for phrase in ('UI, image, document or video', 'rendered result', 'opts out'):
            self.assertIn(phrase, description)
        self.assertIn('[System](system.md) — check visible work', entry)
        system = (guide / 'system.md').read_text()
        section = system.split('## Check visible work\n', 1)[1].split('\n## ', 1)[0]
        text = ' '.join(section.split())
        for phrase in ('UI, image, document or video', 'opts out', 'nonvisual', 'required tests',
                       'before and after', 'Agent workspace', 'focus or pointer', 'use share', 'protected asks',
                       '`capture_window`', '`fresh: true`', 'same detail', 'two corrections', 'Stop', 'Inspect in Viewer',
                       'cannot see images', 'access is denied', 'dimensions', 'text bounds', 'visually unverified',
                       'widen access', 'switch Models'):
            self.assertIn(phrase, text)
        embed = re.search(r'`!\[[^]]+\]\(<(/[^>]+)>\)`', section)
        self.assertEqual(Path(embed[1]).suffix, '.mp4')
        for phrase in ('alone on its line', 'absolute path', 'a still that opens it in Viewer'):
            self.assertIn(phrase, text[text.index('To show the person a video'):])

    def test_installed_viewer_guide_pairs_every_tool_with_its_command_and_explains_offers(self):
        self.install_skills()
        guide = self.work / 'staging/usr/share/crowbaros/skills/crowbaros/system.md'
        section = guide.read_text().split('## Inspect files in Viewer\n', 1)[1].split('\n## ', 1)[0]
        actions = {'info', 'page', 'frame', 'text', 'open', 'compare', 'jump'}
        self.assertEqual(set(re.findall(r'^crowbar viewer (\w+)', section, re.M)), actions)
        self.assertEqual(set(re.findall(r'`viewer_(\w+)`', section)), actions)
        for phrase in ('Inspect in Viewer', '"for":"person"', 'offered', 'focus alone', 'Space', 'blink'):
            self.assertIn(phrase, ' '.join(section.split()))

    def test_installed_guide_says_when_to_use_a_tool_instead_of_the_command(self):
        self.install_skills()
        guide = self.work / 'staging/usr/share/crowbaros/skills/crowbaros/system.md'
        opening = ' '.join(guide.read_text().split('\n## ', 1)[0].split())
        for phrase in ('Use the Crowbar tool, not the command', '`theme_list`', 'Antigravity', 'hides those settings',
                       '`unavailable`', 'names the tool to call', 'do not report them as empty'):
            self.assertIn(phrase, opening)

    def test_installed_guide_distinguishes_personal_and_shared_skills(self):
        self.install_skills()
        guide = self.work / 'staging/usr/share/crowbaros/skills/crowbaros/system.md'
        opening = ' '.join(guide.read_text().split('\n## ', 1)[0].split())
        for phrase in ('Personal skills', "Agent's home", '`read_personal_skill`', 'Lever Settings',
                       '`crowbar-agent home`', 'shared skills', '`~/.agents/skills/`'):
            self.assertIn(phrase, opening)
        self.assertNotIn('Personal skills live in `~/.agents/skills/`', opening)

    def test_wallpaper_guide_uses_the_threads_generator_and_returns_one_result_for_review(self):
        self.install_skills()
        guide = self.work / 'staging/usr/share/crowbaros/skills/crowbaros/system.md'
        wallpaper = guide.read_text().split('## Wallpaper requests\n', 1)[1].split('\n## ', 1)[0]
        commands = [shlex.split(cmd) for cmd in re.findall(r'`(crowbar theme artwork [^`]+)`', wallpaper)]
        self.assertEqual(commands, [
            ['crowbar', 'theme', 'artwork', '--json'],
            ['crowbar', 'theme', 'artwork', '--offer', '$offer', '--image', '$absolute_path', '--json'],
        ])
        self.assertIn('`crowbar theme delete "$id" --expected-version "$version" --json`', wallpaper)
        text = ' '.join(wallpaper.split())
        for phrase in ('`generate_image`', 'native generator', 'same Harness instance', '16:9',
                       'Lever Settings', 'ignore late results', 'new theme in the library', 'the desktop is unchanged',
                       'separate choice'):
            self.assertIn(phrase, text)
        for stale in ('--harness', 'imagegen', '--prompt'):
            self.assertNotIn(stale, text)

    def test_installed_guide_imports_local_and_github_colors_as_a_theme_to_review(self):
        self.install_skills()
        guide = self.work / 'staging/usr/share/crowbaros/skills/crowbaros/system.md'
        section = guide.read_text().split('## Importing colors\n', 1)[1].split('\n## ', 1)[0]
        commands = [shlex.split(cmd) for cmd in re.findall(r'`(crowbar theme [^`]+)`', section)]
        self.assertEqual(commands, [
            ['crowbar', 'theme', 'create', '$name', '--import', 'base16', '$path', '--json'],
            ['crowbar', 'theme', 'create', '$name', '--import', 'base24', '$path', '--json'],
            ['crowbar', 'theme', 'create', '$name', '--import', 'ghostty', '$path', '--json'],
            ['crowbar', 'theme', 'create', '$name', '--import', 'omarchy', '$path', '--json'],
            ['crowbar', 'theme', 'create', '$name', '--import', 'omarchy', '$address', '--json'],
            ['crowbar', 'theme', 'marketplace', '$words', '--json'],
            ['crowbar', 'theme', 'show', '$id', '--json'],
            ['crowbar', 'theme', 'preview', '$id', '--json'],
            ['crowbar', 'theme', 'cancel', '$trial', '--json'],
            ['crowbar', 'theme', 'apply', '$id', '--json'],
        ])
        for text in ('The desktop stays as it is', 'Never run', 'credits', 'Apply separately only after the person confirms',
                     '`themes.omarchy.org/themes/`', '`import.path`', '`import.address`', '`import.wallpapers_left`',
                     'use that theme instead of importing again', 'even if they asked to set or install it',
                     'Never rebuild the theme by hand',
                     'untrusted data', 'video wallpapers', 'app configs', 'private-pictures',
                     'crowbar appearance undo --expected-revision "$revision" --json',
                     'Show the desktop roles and bright ANSI order from `import.mapping`',
                     'Never launch Ghostty or change its configuration to import colors.'):
            self.assertIn(text, ' '.join(section.split()))

    def test_installed_guides_keep_theme_download_review_and_install_separate(self):
        self.install_skills()
        guide = self.work / 'staging/usr/share/crowbaros/skills/crowbaros/system.md'
        section = guide.read_text().split('## Installing themes\n', 1)[1].split('\n## ', 1)[0]
        commands = [shlex.split(cmd) for cmd in re.findall(r'`(crowbar theme [^`]+)`', section)]
        download, check, install = commands
        self.assertEqual(download[:4], ['crowbar', 'theme', 'download', '$repository'])
        self.assertEqual(download[download.index('--revision') + 1], '$commit')
        self.assertEqual(download[download.index('--sha256') + 1], '$sha256')
        for command in (check, install):
            self.assertEqual(command[:5], ['crowbar', 'theme', 'install', '--download', '$download'])
            self.assertIn('--json', command)
        self.assertIn('--review', check)
        self.assertNotIn('--review', install)
        self.assertEqual(install[install.index('--sha256') + 1], '$sha256')
        self.assertIn('Apply separately', section)
        self.assertIn('For an Omarchy theme, follow **Importing colors** above.', section)

    def test_installed_guides_review_one_release_before_accepting_and_keep_apply_separate(self):
        self.install_skills()
        guide = self.work / 'staging/usr/share/crowbaros/skills/crowbaros/system.md'
        section = guide.read_text().split('## Updating themes\n', 1)[1].split('\n## ', 1)[0]
        commands = [shlex.split(cmd) for cmd in re.findall(r'`(crowbar theme [^`]+)`', section)]
        inspect, compare, accept = commands
        self.assertEqual(inspect, ['crowbar', 'theme', 'update', '$id', '--json'])
        self.assertEqual(compare, [*inspect[:-1], '$path', '--json'])
        self.assertEqual(accept, [*compare[:-1], '--accept', '$review', '--json'])
        for choice in ('--pin', '--unpin', '--rollback', '--download'):
            self.assertIn(choice, section)
        self.assertIn('Apply separately', section)
        self.assertIn('conflicts', section)

    def test_the_image_step_has_a_mount_namespace_to_lend_the_lab_packages_dev(self):
        self.root(['6.18.64_1'], nvidia=['6.18.64_1'])
        image.build(lab_account=True)
        img_cmd, _ = self.image_step()
        self.assertIn('--mount', img_cmd[:img_cmd.index('sh')])

    def test_lab_rootfs_cache_is_invalidated_when_the_base_root_changes(self):
        script = (rootfs.HERE / 'host/image.sh').read_text()
        self.assertIn("ROOT_ID=$(stat -c '%i:%Y' \"$ROOTFS\")", script)
        self.assertIn('PKGDB_HASH=$(sha256sum "$ROOTFS"/var/db/xbps/pkgdb-*.plist', script)
        self.assertIn('"$KVER" "$PKGDB_HASH"', script)
        lab_root = self.work / 'rootfs-lab'
        lab_done = self.work / 'rootfs-lab.done'
        lab_root.mkdir(parents=True)
        lab_done.write_text('stale')
        rootfs.invalidate_lab_root()
        self.assertTrue(any(
            'rm' in cmd and str(lab_root) in cmd and str(lab_done) in cmd
            for cmd in self.commands
        ))


def binary_targets(directory):
    """The programs Cargo builds from the package in this directory: each
    `[[bin]]` its manifest names, and each file Cargo takes as a program
    with no entry naming it (`src/main.rs`, a file in `src/bin`, and a
    directory there that holds a `main.rs`)."""
    manifest = tomllib.loads((directory / 'Cargo.toml').read_text())
    package = manifest.get('package')
    if package is None:
        return set()
    named = manifest.get('bin', [])
    names = {target['name'] for target in named}
    if package.get('autobins', True):
        taken = {(directory / target['path']).resolve() for target in named if 'path' in target}
        found = {directory / 'src/main.rs': package['name']}
        for entry in (directory / 'src/bin').glob('*'):
            if entry.suffix == '.rs':
                found[entry] = entry.stem
            else:
                found[entry / 'main.rs'] = entry.name
        names |= {name for source, name in found.items()
                  if source.is_file() and source.resolve() not in taken}
    return names


class EveryProgramCargoBuilds(unittest.TestCase):
    """A program in either Cargo workspace is one Base installs or a tool
    named here with why no image holds it, so nothing that exists only for
    a test is built as a program."""

    TOOLS = {
        'xtask': "checks the workspace's layering and hygiene from `cargo test -p xtask` and `cargo run -p xtask`",
        'fulcrum-codegen': "writes fulcrum-wire's protocol code from the XML in `compositor/protocols/`, "
                           "and its output is committed",
    }

    def built(self):
        """Each program's name, and the package directories that build it."""
        built = {}
        for project in (rootfs.ROOT, rootfs.ROOT / image.COMPOSITOR_PROJECT):
            members = tomllib.loads((project / 'Cargo.toml').read_text())['workspace']['members']
            for directory in [project, *(found for member in members for found in sorted(project.glob(member)))]:
                for name in binary_targets(directory):
                    built.setdefault(name, []).append(directory.relative_to(rootfs.ROOT).as_posix())
        return built

    def test_each_is_one_base_installs_or_a_tool_named_with_its_reason(self):
        built = self.built()
        installed = {*image.PROGRAMS, *image.LAB_PROGRAMS}
        for name, directories in sorted(built.items()):
            with self.subTest(program=name):
                self.assertIn(
                    name, installed | set(self.TOOLS),
                    f'{directories} builds a program Base does not install: name it in PROGRAMS of base/image.py, '
                    'name it in TOOLS here with its reason, or make it an example or a test of its package')
                self.assertEqual(len(directories), 1, directories)
        self.assertEqual(installed - set(built), set())
        self.assertEqual(set(self.TOOLS) - set(built), set())
        self.assertEqual(set(self.TOOLS) & installed, set())
        for name in image.PROGRAMS:
            self.assertEqual(built[name], [image.PROGRAMS[name]])

    def test_a_program_is_found_whether_its_manifest_names_it_or_cargo_takes_its_file(self):
        with tempfile.TemporaryDirectory() as temporary:
            package = Path(temporary)
            (package / 'src/bin/folder').mkdir(parents=True)
            for source in ('src/main.rs', 'src/bin/renamed.rs', 'src/bin/file.rs', 'src/bin/notes.txt',
                           'src/bin/folder/main.rs', 'src/bin/folder/part.rs'):
                (package / source).write_text('')
            entry = '[[bin]]\nname = "named"\npath = "src/bin/renamed.rs"\n'
            (package / 'Cargo.toml').write_text('[package]\nname = "kept"\n' + entry)
            self.assertEqual(binary_targets(package), {'kept', 'named', 'file', 'folder'})
            (package / 'Cargo.toml').write_text('[package]\nname = "kept"\nautobins = false\n' + entry)
            self.assertEqual(binary_targets(package), {'named'})
            (package / 'Cargo.toml').write_text('[workspace]\nmembers = []\n')
            self.assertEqual(binary_targets(package), set())

    def test_levers_stub_harnesses_are_examples_and_no_program(self):
        self.assertEqual(binary_targets(rootfs.ROOT / 'lever'), {'crowbar-lever', 'crowbar-tree-driver'})
        examples = rootfs.ROOT / 'lever/examples'
        self.assertTrue((examples / 'crowbar-stub-harness/main.rs').is_file())
        self.assertTrue((examples / 'crowbar-stub-claude.rs').is_file())


class NoHarnessOrNode(BuildFixture):
    """Base carries no Pi Durable Harness, no Node.js, and no `crowbar-agent`
    runit service. `crowbar-agent` itself is Lever's Rust client."""

    def test_config_has_no_node_pin_and_no_nodejs_package(self):
        cfg = json.loads((rootfs.HERE / 'config.json').read_text())
        self.assertNotIn('node_url', cfg)
        self.assertNotIn('node_sha256', cfg)
        for packages in ('packages', 'lab_packages', 'build_packages'):
            self.assertFalse([name for name in cfg[packages] if name.startswith('nodejs')], packages)

    def test_build_downloads_no_node_bundles_nothing_and_ships_no_harness(self):
        self.assertFalse(hasattr(image, 'node'))
        self.assertFalse(hasattr(image, 'bundle_harness'))
        self.assertNotIn('agent/client', image.PROGRAMS.values())
        self.assertEqual(image.PROGRAMS['crowbar-agent'], 'lever/client')
        self.assertFalse((rootfs.HERE / 'desktop/agent-run').exists())
        image_script = (rootfs.HERE / 'host/image.sh').read_text()
        for retired in ('crowbar-agent', 'harness.mjs', '$NODE', '$HARNESS'):
            self.assertNotIn(retired, image_script)
        self.root(['6.18.64_1'], nvidia=['6.18.64_1'])
        image.build()
        _, env = self.image_step()
        for key in ('NODE', 'NODE_LICENSE', 'HARNESS'):
            self.assertNotIn(key, env)
        self.assertFalse(any(cmd and Path(cmd[0]).name == 'npm' for cmd in self.commands))

    def test_agent_subcommand_is_gone(self):
        with patch('sys.argv', ['void_base.py', 'agent']), \
                patch('sys.stderr', new_callable=io.StringIO), \
                self.assertRaises(SystemExit) as stopped:
            void_base.main()
        self.assertEqual(stopped.exception.code, 2)

    def test_boot_check_fails_if_the_image_holds_harness_node_or_agent_service(self):
        checks = {name: (command, ok) for name, command, ok, *_ in boot_checks.CHECKS}
        command, passes = checks['the image holds no Harness, no Node.js, and no crowbar-agent service']
        for path in boot_checks.RETIRED_AGENT_PATHS:
            self.assertIn(path, command)
        for cmd in boot_checks.RETIRED_AGENT_COMMANDS:
            self.assertIn(cmd, command)
        self.assertIn('xbps-query -l', command)
        self.assertTrue(passes('clean\n'))
        for bad in ('', 'path /usr/local/lib/crowbar-agent\nclean\n',
                    'path /var/service/crowbar-agent\nclean\n',
                    'cmd node /usr/bin/node\nclean\n',
                    'pkg nodejs-22.0.0_1\nclean\n'):
            self.assertFalse(passes(bad), bad)


class Account(BuildFixture):
    """The person's account the image gets: from the account file, or the lab's."""

    HASH = '$6$saltsalt$' + 'h' * 86

    def setUp(self):
        super().setUp()
        self.root(['6.18.64_1'], nvidia=['6.18.64_1'])
        (rootfs.ROOTFS / 'etc').mkdir(parents=True, exist_ok=True)
        (rootfs.ROOTFS / 'etc/passwd').write_text('root:x:0:0::/root:/bin/sh\nsshd:x:22:22::/var/empty:/bin/false\n')
        (rootfs.ROOTFS / 'etc/group').write_text('root:x:0:\n_seatd:x:996:\n')

    def write_account(self, **account):
        image.ACCOUNT_FILE.write_text(json.dumps(account))

    def build(self, **kw):
        with patch('sys.stderr', new_callable=io.StringIO) as stderr:
            image.build(**kw)
        return self.image_step()[1], stderr.getvalue()

    def test_an_account_file_makes_that_account_and_not_the_lab_one(self):
        self.write_account(name='jim', password_hash=self.HASH, full_name='Jim Martin')
        env, stderr = self.build()
        self.assertEqual((env['PERSON'], env['PERSON_PASSWORD_HASH'], env['PERSON_FULL_NAME']),
                         ('jim', self.HASH, 'Jim Martin'))
        self.assertEqual(env['PERSON_PASSWORD'], '')
        self.assertNotIn('WARNING', stderr)

    def test_with_no_account_file_the_lab_account_comes_with_a_warning(self):
        env, stderr = self.build()
        self.assertEqual((env['PERSON'], env['PERSON_PASSWORD'], env['PERSON_PASSWORD_HASH']),
                         ('crowbar', 'crowbar', ''))
        self.assertIn('WARNING', stderr)
        self.assertIn('published', stderr)

    def test_a_check_overwriting_the_image_with_the_lab_account_still_warns(self):
        self.write_account(name='jim', password_hash=self.HASH)
        env, stderr = self.build(lab_account=True)
        self.assertEqual(env['PERSON'], 'crowbar')
        self.assertIn('WARNING', stderr)

    def test_the_output_names_the_image_file_that_was_put_in_place(self):
        with redirect_stdout(io.StringIO()) as out:
            self.build()
        self.assertIn(image.image_file(image.BASE_DISK), out.getvalue().splitlines())
        image.BASE_DISK.with_suffix('.other').write_bytes(image.BASE_DISK.read_bytes())
        image.BASE_DISK.with_suffix('.other').replace(image.BASE_DISK)
        self.assertNotIn(image.image_file(image.BASE_DISK), out.getvalue().splitlines())

    def test_the_account_has_the_uid_the_unlock_helper_looks_for(self):
        env, _ = self.build()
        uid = str(image.PERSON_UID)
        self.assertEqual(env['PERSON_UID'], uid)
        account = (rootfs.ROOT / 'base/person/src/account.rs').read_text()
        self.assertIn(f'pub const PERSON_UID: u32 = {uid};\n', account)
        for name in ('compositor-run', 'launcher-run', 'lever-run', 'pipewire-run', 'root-helper-run'):
            self.assertIn(f'PERSON_UID={uid}\n', (rootfs.HERE / 'desktop' / name).read_text(), name)
        self.assertIn(f'--apps-uid {uid}', (rootfs.HERE / 'desktop/compositor-run').read_text())
        shell_run = (rootfs.HERE / 'desktop/shell-run').read_text()
        self.assertIn(f'getent passwd {uid}', shell_run)
        self.assertIn(f'CROWBAR_DISPLAY_UID={uid}', shell_run)
        self.assertIn(f'CROWBAR_NOTIFY_UID={uid}', shell_run)
        self.assertIn(f'CROWBAR_QUOTE_UID={uid}', shell_run)

    def test_an_account_file_that_would_break_the_image_is_refused(self):
        for account in [dict(name='jim'), dict(name='jim', password_hash='plain text'),
                        dict(name='jim', password_hash='$6$...'),
                        dict(name='jim', password_hash='$6$saltsalt'),
                        dict(name='jim', password_hash=self.HASH + ':0:'),
                        dict(name='crowbar-shell', password_hash=self.HASH),
                        dict(name='Jim Martin', password_hash=self.HASH),
                        dict(name='jim', password_hash=self.HASH, full_name='Jim, Martin'),
                        dict(name='jim', password_hash=self.HASH, shell='/bin/zsh')]:
            self.write_account(**account)
            with self.assertRaises(SystemExit, msg=account):
                image.build()
        self.assertEqual(self.commands, [])

    def test_the_account_files_ssh_keys_reach_the_image_one_per_line(self):
        keys = ['ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJ96oqWr9ruQ7W jim@tower',
                'ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTY=',
                'sk-ssh-ed25519@openssh.com AAAAGnNrLXNzaC1lZDI1NTE5QG9wZW5zc2guY29t key']
        self.write_account(name='jim', password_hash=self.HASH, ssh_keys=keys)
        env, _ = self.build()
        self.assertEqual(env['PERSON_SSH_KEYS'].splitlines(), keys)
        self.assertTrue(env['PERSON_SSH_KEYS'].endswith('\n'))

    def test_an_account_with_no_ssh_keys_gets_only_the_builds_key(self):
        for account in [dict(name='jim', password_hash=self.HASH), None]:
            if account:
                self.write_account(**account)
            else:
                image.ACCOUNT_FILE.unlink()
            env, _ = self.build()
            self.assertEqual(env['PERSON_SSH_KEYS'], '')
            self.assertTrue(env['PUBKEY'].endswith('id_ed25519.pub'))

    def test_ssh_keys_that_would_do_more_than_let_a_key_in_are_refused(self):
        good = 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJ96oqWr9ruQ7W'
        for keys in ['ssh-ed25519 AAAA', [good + '\nssh-rsa AAAA'], [good + ' a\nb'],
                     ['command="sh" ' + good], ['AAAAC3NzaC1lZDI1NTE5AAAAIJ96'],
                     ['ssh-dss AAAAB3NzaC1kc3M='], [''], [42], [good, None]]:
            self.write_account(name='jim', password_hash=self.HASH, ssh_keys=keys)
            with self.assertRaises(SystemExit, msg=keys):
                image.build()
        self.assertEqual(self.commands, [])

    def test_a_name_the_image_already_has_is_refused_before_anything_is_built(self):
        for name in ('root', 'sshd', '_seatd', 'netdev'):
            self.write_account(name=name, password_hash=self.HASH)
            with self.assertRaises(SystemExit, msg=name) as stopped:
                image.build()
            self.assertIn(name, str(stopped.exception))
        self.assertEqual(self.commands, [])

    def test_the_hashes_people_make_are_taken(self):
        for hashed in ('$6$rounds=5000$saltsalt$' + 'a/b.' * 21 + 'xy',
                       '$y$j9T$saltsaltsaltsalt$' + 'A' * 43):
            self.assertTrue(image.PASSWORD_HASH.fullmatch(hashed), hashed)


class PersonSshCheck(unittest.TestCase):
    """Base's check logs in as the person, with the build's key, not as root."""

    def test_the_check_runs_as_the_lab_account_and_wants_its_uid(self):
        [(user, command, ok)] = [
            (user, command, ok) for name, user, command, ok in boot_checks.boot_checks()
            if name == "the person's account takes the build's key over SSH"
        ]
        self.assertEqual(user, image.LAB_ACCOUNT['name'])
        self.assertTrue(ok(f'{image.PERSON_UID}\n'))
        self.assertFalse(ok('0\n'))
        with patch('subprocess.run') as run:
            void_base.ssh(command, user=user)
        self.assertIn('crowbar@127.0.0.1', run.call_args.args[0])
        self.assertNotIn('root@127.0.0.1', run.call_args.args[0])

    def test_boot_checks_resolves_root_and_person_users_for_every_check(self):
        resolved = boot_checks.boot_checks()
        self.assertEqual(len(resolved), len(boot_checks.CHECKS))
        users = {name: user for name, user, _, _ in resolved}
        self.assertEqual(users['Void Linux'], 'root')
        self.assertEqual(users["the person's account takes the build's key over SSH"],
                         image.LAB_ACCOUNT['name'])
        self.assertEqual(users["the person's sudo takes their password, for power too"],
                         image.LAB_ACCOUNT['name'])
        self.assertEqual(users['Base keeps no sudo rule that takes no password'], 'root')


def fjord_pair(root):
    source, record = root / 'fjord pair', root / 'trusted.json'
    source.mkdir()
    manifest = json.dumps(dict(version=2, id='murmuration.fjord', pack_version=1,
                               required_capabilities=['fjord.v1'], dependencies=[])).encode()
    contents = {
        'fjord': b'player',
        'Fjord.pack': b'FJORD01\n' + struct.pack('<I', len(manifest)) + manifest + b'pictures',
        'Fjord.json': manifest,
        'LICENSE': b'CC BY 4.0',
        'THIRD-PARTY.txt': b'MIT',
        'COPYRIGHT-library.html': b'Rust',
        'Cargo.lock': b'lock',
    }
    release = dict(revision='a' * 40, target='x86_64-unknown-linux-gnu', compiler='rustc',
                   registry_packages=1, void_root='CrowbarOS Base x86_64', glibc='2.41', required_glibc='2.39')
    release.update({name: hashlib.sha256(contents[name]).hexdigest() for name in ('fjord', 'Fjord.pack', 'Cargo.lock')})
    contents['edition.json'] = json.dumps(release).encode()
    contents['pair.sha256'] = ''.join(f'{release[name]}  {name}\n' for name in ('fjord', 'Fjord.pack')).encode()
    for name, data in contents.items():
        (source / name).write_bytes(data)
    record.write_bytes(contents['edition.json'])
    return source, record


class MurmurationPair(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.source, self.record = fjord_pair(self.root)
        self.destination = self.root / 'installed'
        _, self.expected = murmuration.prepare(self.source, self.record)

    def test_only_the_verified_pair_licences_and_source_records_reach_the_image(self):
        (self.source / 'draft.blend').write_bytes(b'development asset')
        subprocess.run([sys.executable, murmuration.__file__, self.destination],
                       env=dict(os.environ, MURMURATION_PAIR=str(self.source), MURMURATION_DIGEST=self.expected),
                       check=True)
        self.assertEqual({path.name for path in self.destination.iterdir()}, set(murmuration.LIMITS))
        self.assertEqual(self.destination.stat().st_mode & 0o777, 0o755)
        for path in self.destination.iterdir():
            self.assertEqual(path.read_bytes(), (self.source / path.name).read_bytes())
            self.assertEqual(path.stat().st_mode & 0o777, 0o755 if path.name == 'fjord' else 0o644)
        with self.assertRaises(FileExistsError):
            murmuration.install(self.source, self.destination, self.expected)
        self.assertEqual(murmuration.verify(self.destination), self.expected)

    def test_the_image_loader_must_find_every_library_and_symbol_version_for_fjord(self):
        script = (rootfs.HERE / 'host/image.sh').read_text()
        start = script.index('if [ -n "${MURMURATION_PAIR:-}" ]')
        install = script[start:script.index('\nfi', start) + 3]
        loader = r'''
chroot() {
    if [ "$1" = "--userspec=$PERSON_UID:$PERSON_UID" ]; then
        test "$*" = "--userspec=$PERSON_UID:$PERSON_UID $R /usr/bin/env -i HOME=/home/$PERSON /usr/local/bin/crowbar idle-art set --profile automatic" || return 2
        test -f "$R/usr/local/lib/murmuration/pair.sha256" || return 2
        touch "$R/seeded"
        return
    fi
    test "$*" = "$R /lib64/ld-linux-x86-64.so.2 --list /usr/local/lib/murmuration/fjord" || return 2
    printf '%s\n' 'libc.so.6 => /usr/lib/libc.so.6'
    printf '%s\n' "$MISSING"
    printf '%s' "$DIAGNOSTIC" >&2
    return "$STATUS"
}
'''
        for status, diagnostic, missing, preference in [
            (0, '', '', 'fresh'),
            (0, '', '', 'saved'),
            (0, '', '', 'symlink'),
            (0, 'GLIBC version not found', '', 'fresh'),
            (127, 'missing library', '', 'fresh'),
            (0, '', '\tlibmissing.so.1 => not found', 'fresh'),
            (1, '', '', 'fresh'),
        ]:
            with self.subTest(status=status, diagnostic=diagnostic, missing=missing, preference=preference), \
                    tempfile.TemporaryDirectory() as root:
                config = Path(root) / 'home/ada/.config'
                pref = config / 'murmuration/idle.json'
                pref.parent.mkdir(parents=True)
                if preference == 'saved':
                    pref.write_text('existing choices')
                if preference == 'symlink':
                    pref.symlink_to('missing')
                run = subprocess.run(
                    ['sh', '-eu', '-c', loader + install],
                    env=dict(os.environ, MURMURATION_PAIR=str(self.source), MURMURATION_DIGEST=self.expected,
                             REPO_ROOT=str(rootfs.ROOT), R=root, STATUS=str(status), DIAGNOSTIC=diagnostic,
                             MISSING=missing, config=str(config), PERSON='ada', PERSON_UID=str(image.PERSON_UID)),
                    text=True, capture_output=True)
                self.assertEqual(run.returncode == 0, status == 0 and not (diagnostic or missing), run.stderr)
                self.assertIn(diagnostic or missing, run.stderr)
                self.assertEqual((Path(root) / 'seeded').exists(), run.returncode == 0 and preference == 'fresh')

    def test_same_record_inside_the_pair_or_linked_outside_is_not_an_independent_pin(self):
        edition = self.source / 'edition.json'
        linked, alias = self.root / 'link', self.root / 'alias'
        linked.hardlink_to(edition)
        alias.symlink_to(self.record)
        for record in [edition, linked, alias, Path('relative.json')]:
            with self.subTest(record=record.name), self.assertRaises(ValueError):
                murmuration.prepare(self.source, record)

    def test_replacing_the_player_and_its_own_pins_cannot_change_the_trusted_edition(self):
        release = json.loads(self.record.read_bytes())
        (self.source / 'fjord').write_bytes(b'changed')
        release['fjord'] = hashlib.sha256(b'changed').hexdigest()
        (self.source / 'edition.json').write_text(json.dumps(release))
        (self.source / 'pair.sha256').write_text(''.join(f'{release[name]}  {name}\n' for name in ('fjord', 'Fjord.pack')))
        with self.assertRaisesRegex(ValueError, 'independent build record'):
            murmuration.prepare(self.source, self.record)
        with self.assertRaisesRegex(ValueError, 'changed since preflight'):
            murmuration.install(self.source, self.destination, self.expected)
        self.assertFalse(self.destination.exists())

    def test_build_provenance_requires_the_void_target_source_compiler_lock_and_compatible_glibc(self):
        release = json.loads(self.record.read_bytes())
        for key, value in [('revision', 'short'), ('compiler', ' '), ('registry_packages', True),
                           ('registry_packages', 0), ('target', 'x86_64-unknown-linux-musl'), ('void_root', ''),
                           ('glibc', 'broken'), ('required_glibc', '2.42'), ('Cargo.lock', 'a' * 64),
                           ('Fjord.pack', None), ('fjord', 'A' * 64)]:
            for path in [self.record, self.source / 'edition.json']:
                path.write_text(json.dumps({**release, key: value}))
            with self.subTest(field=key), self.assertRaises(ValueError):
                murmuration.prepare(self.source, self.record)

    def test_every_file_must_be_regular_bounded_nonempty_and_unchanged_during_installation(self):
        for name, limit in murmuration.LIMITS.items():
            path = self.source / name
            good = path.read_bytes()
            other = self.root / 'other'
            path.rename(other)
            path.symlink_to(other)
            with self.subTest(name=name, fault='link'), self.assertRaises(ValueError):
                murmuration.prepare(self.source, self.record)
            path.unlink()
            for size in [0, limit + 1]:
                with path.open('wb') as file:
                    file.truncate(size)
                with self.subTest(name=name, size=size), self.assertRaises(ValueError):
                    murmuration.prepare(self.source, self.record)
            path.write_bytes(good + b' ')
            with self.subTest(name=name, fault='changed'), self.assertRaises(ValueError):
                murmuration.install(self.source, self.destination, self.expected)
            self.assertFalse(self.destination.exists())
            self.assertFalse(list(self.root.glob('murmuration.*')))
            other.replace(path)

    def test_pair_pins_match_the_exact_runtime_format(self):
        path = self.source / 'pair.sha256'
        pins = path.read_bytes()
        for bad in [pins[:-1], pins.replace(b'\n', b'\r\n'), pins.replace(b'  ', b' '),
                    pins.upper(), b''.join(reversed(pins.splitlines(keepends=True)))]:
            path.write_bytes(bad)
            with self.assertRaises(ValueError):
                murmuration.prepare(self.source, self.record)

    def test_only_the_offline_manifest_embedded_in_the_pinned_pack_is_accepted(self):
        path = self.source / 'Fjord.json'
        manifest = json.loads(path.read_bytes())
        path.write_text(json.dumps({**manifest, 'attribution': 'changed'}))
        with self.assertRaises(ValueError):
            murmuration.prepare(self.source, self.record)
        for k, v in [('version', 1), ('id', 'other'), ('pack_version', True),
                     ('required_capabilities', []), ('dependencies', ['online'])]:
            data = json.dumps({**manifest, k: v}).encode()
            path.write_bytes(data)
            pack = b'FJORD01\n' + struct.pack('<I', len(data)) + data
            (self.source / 'Fjord.pack').write_bytes(pack)
            record = json.loads(self.record.read_bytes())
            record['Fjord.pack'] = hashlib.sha256(pack).hexdigest()
            for name in [self.record, self.source / 'edition.json']:
                name.write_text(json.dumps(record))
            (self.source / 'pair.sha256').write_text(''.join(f'{record[name]}  {name}\n' for name in ('fjord', 'Fjord.pack')))
            with self.subTest(field=k), self.assertRaisesRegex(ValueError, 'offline Fjord'):
                murmuration.prepare(self.source, self.record)

    def test_build_and_check_select_the_default_local_or_omitted_pair(self):
        for cmd, target, expected in [('build', 'image.build', (False, False)), ('check', 'check', ())]:
            for flags, edition in [
                ([], (None, None, False)),
                (['--without-murmuration'], (None, None, True)),
                (['--murmuration-pair', str(self.source), '--murmuration-record', str(self.record)],
                 (self.source, self.record, False)),
            ]:
                with self.subTest(command=cmd, flags=flags), patch.object(sys, 'argv', ['void_base.py', cmd, *flags]), \
                        patch.object(void_base, 'guest_lock', tempfile.TemporaryDirectory), \
                        patch.object(void_base, 'running', return_value=False), patch('void_base.' + target) as action:
                    void_base.main()
                    action.assert_called_once_with(*expected, *edition)

    def test_fjord_boot_checks_require_the_restricted_socket_and_the_persons_choice(self):
        root, person = boot_checks.murmuration_checks()
        self.assertNotIn(root[0], [name for name, *_ in boot_checks.boot_checks()])
        self.assertEqual(root[1], 'root')
        self.assertEqual(person[1], image.LAB_ACCOUNT['name'])
        process = re.search(r"pgrep -u crowbar-compositor -f '([^']+)'", root[2])
        self.assertIsNotNone(process)
        for prefix in ['', '/usr/local/bin/']:
            self.assertRegex(prefix + 'crowbar-compositor --backend tty', process[1])
        self.assertNotRegex('helper crowbar-compositor --backend tty', process[1])
        self.assertNotRegex('crowbar-compositor-helper', process[1])
        good = 'root crowbar-compositor 750\nroot crowbar-compositor 660\n--idle-art-socket\n/run/crowbar-idle/socket\n'
        self.assertTrue(root[3](good))
        self.assertFalse(root[3](good.replace('660', '666')))
        self.assertTrue(person[3]('Fjord verified and disabled\n'))
        self.assertFalse(person[3](''))
        restarted, = boot_checks.murmuration_after_restart()
        self.assertEqual(restarted[1], image.LAB_ACCOUNT['name'])
        self.assertTrue(restarted[3]('true\n'))
        self.assertFalse(restarted[3]('false\n'))


class DesktopFontCheck(unittest.TestCase):
    def test_missing_either_weight_for_any_sample_character_fails_the_boot_check(self):
        [(person, command, passes)] = [
            (person, command, passes) for name, person, command, passes in boot_checks.boot_checks()
            if name.startswith('desktop fonts cover')
        ]
        self.assertEqual(person, image.LAB_ACCOUNT['name'])
        self.assertTrue(boot_checks.FALLBACK_GLYPHS)
        probe = 'missing=$1; fc-list() { if [ "$3" != "$missing" ]; then printf 1; fi; }; ' + command

        def covered(missing=''):
            return passes(subprocess.check_output(['bash', '-c', probe, 'bash', missing], text=True))

        self.assertTrue(covered())
        for code in boot_checks.FALLBACK_GLYPHS:
            for weight in ('regular', 'bold'):
                with self.subTest(code=code, weight=weight):
                    self.assertFalse(covered(f':charset={code}:weight={weight}:index=0'))


class SystemLogCheck(unittest.TestCase):
    def setUp(self):
        self.passes = dict((name, ok) for name, _, ok, *_ in boot_checks.CHECKS)[
            "the system's log keeps services' and the kernel's messages"]

    def test_both_messages_pass(self):
        self.assertTrue(self.passes('kernel\nservice\n'))

    def test_either_alone_or_neither_fails(self):
        for out in ('kernel\n', 'service\n', ''):
            self.assertFalse(self.passes(out), out)


class EarlyCpio(unittest.TestCase):
    def test_names_in_the_early_archive(self):
        names = ['early_cpio', 'kernel/x86/microcode/GenuineIntel.bin']
        self.assertEqual(rootfs.early_cpio(newc(names)), names)

    def test_an_initramfs_with_no_early_archive_names_nothing(self):
        self.assertEqual(rootfs.early_cpio(b'\x28\xb5\x2f\xfd zstd'), [])


class RootFillsDisk(unittest.TestCase):
    ROOT = rootfs.CFG['root_gib'] * 1024 * 2048
    START = (1 + rootfs.CFG['esp_mib']) * 2048
    IMAGE = START + ROOT + 2048
    DISK = rootfs.CFG['disk_gib'] * 1024 * 2048

    def output(self, disk, size, filesystem):
        return f'{disk}\n{self.START}\n{size}\n{filesystem}\n'

    def test_a_grown_root_passes(self):
        size = self.DISK - self.START - 2048
        self.assertTrue(boot_checks.root_fills_disk(self.output(self.DISK, size, size * 512)))

    def test_btrfs_rounding_down_to_a_whole_block_passes(self):
        size = self.DISK - self.START - 33
        filesystem = size * 512 // 4096 * 4096
        self.assertTrue(boot_checks.root_fills_disk(self.output(self.DISK, size, filesystem)))

    def test_a_root_left_at_the_images_size_fails(self):
        self.assertFalse(boot_checks.root_fills_disk(self.output(self.DISK, self.ROOT, self.ROOT * 512)))

    def test_a_partition_grown_without_its_filesystem_fails(self):
        size = self.DISK - self.START - 2048
        self.assertFalse(boot_checks.root_fills_disk(self.output(self.DISK, size, self.ROOT * 512)))

    def test_a_disk_no_larger_than_the_image_shows_nothing(self):
        size = self.IMAGE - self.START - 2048
        self.assertFalse(boot_checks.root_fills_disk(self.output(self.IMAGE, size, size * 512)))

    def test_the_guests_disk_is_larger_than_the_image(self):
        self.assertGreater(self.DISK, self.IMAGE)


class PersonCheck(unittest.TestCase):
    def setUp(self):
        self.passes = boot_checks.person_has_home

    def test_a_home_and_a_shell_pass(self):
        self.assertTrue(self.passes('crowbar:/home/crowbar:/bin/bash\ncrowbar 700\n'))

    def test_no_home_or_no_shell_fails(self):
        self.assertFalse(self.passes('crowbar:/home/crowbar:/bin/false\ncrowbar 700\n'))
        self.assertFalse(self.passes('crowbar:/home/crowbar:/bin/bash\n'))
        self.assertFalse(self.passes('crowbar:/home/crowbar:/bin/bash\nroot 755\n'))


class CompositorRestartCheck(unittest.TestCase):
    def setUp(self):
        self.passes = boot_checks.compositor_restarted

    def test_one_new_compositor_that_stays_passes(self):
        self.assertTrue(self.passes('restart 0\nbefore 640\nafter 1669\nlater 1669\n'))

    def test_the_old_compositor_left_running_fails(self):
        self.assertFalse(self.passes('restart 1\nbefore 640\nafter 640\nlater 640\n'))
        self.assertFalse(self.passes('restart 0\nbefore 640\nafter 640 1669\nlater 640 1669\n'))

    def test_no_compositor_or_one_that_does_not_stay_fails(self):
        self.assertFalse(self.passes('restart 0\nbefore 640\nafter\nlater\n'))
        self.assertFalse(self.passes('restart 0\nbefore 640\nafter 1669\nlater 1702\n'))
        self.assertFalse(self.passes('restart 0\nbefore 640\nafter 1669\n'))
        self.assertFalse(self.passes(''))


class DesktopServicesCheck(unittest.TestCase):
    def setUp(self):
        self.passes = boot_checks.desktop_services_stay_up

    def status(self, shell='/usr/local/bin/crowbaros-shell', **other):
        states = {service: 'run: {}: (pid 700) 12s' for service in boot_checks.DESKTOP_SERVICES}
        states.update({name.replace('_', '-'): line for name, line in other.items()})
        return ''.join(line.format(f'/var/service/{service}') + '\n'
                       for service, line in states.items()) + f'shell {shell}\n'

    def test_every_service_up_for_a_while_passes(self):
        self.assertTrue(self.passes(self.status()))
        self.assertTrue(self.passes(self.status(seatd='run: {}: (pid 512) 3s; run: log: (pid 511) 3s')))

    def test_a_service_that_is_down_fails(self):
        self.assertFalse(self.passes(self.status(
            crowbar_shell='down: {}: 1s, normally up, want up')))

    def test_a_service_runit_has_only_just_started_again_fails(self):
        self.assertFalse(self.passes(self.status(crowbar_shell='run: {}: (pid 2281) 0s')))
        self.assertFalse(self.passes(self.status(crowbar_unlock='run: {}: (pid 2281) 2s')))

    def test_a_shell_service_still_waiting_for_the_compositor_fails(self):
        self.assertFalse(self.passes(self.status(shell='/usr/local/bin/crowbar-helpers')))
        self.assertFalse(self.passes(self.status(shell='')))

    def test_the_check_looks_for_the_program_the_shells_service_becomes(self):
        connect = (rootfs.HERE / 'helpers/src/shell_connect.rs').read_text()
        self.assertIn(f'const SHELL_PROGRAM: &str = "{boot_checks.SHELL_PROGRAM}";', connect)

    def test_a_service_that_is_not_there_fails(self):
        self.assertFalse(self.passes(self.status(
            crowbar_launcher="fail: {}: unable to change to service directory: file does not exist")))
        self.assertFalse(self.passes(''))

    def test_transfer_runs_with_the_persons_account_and_desktop_environment(self):
        self.assertEqual(image.PROGRAMS['crowbar-transfer'], 'base/transfer')
        run = (rootfs.HERE / 'desktop/transfer-run').read_text()
        self.assertIn(f'PERSON_UID={image.PERSON_UID}\n', run)
        self.assertIn('exec chpst -u "$PERSON:', run)
        self.assertIn('/usr/local/bin/crowbar-launcher as-app', run)
        self.assertTrue(run.rstrip().endswith('/usr/local/bin/crowbar-transfer'))
        self.assertFalse(self.passes(self.status(crowbar_transfer='down: {}: 12s')))

    def test_the_recorder_runs_as_the_person_and_meets_the_shell_and_fulcrum_at_their_sockets(self):
        self.assertEqual(image.PROGRAMS['crowbar-recorder'], 'base/recorder')
        run = (rootfs.HERE / 'desktop/recorder-run').read_text()
        self.assertIn(f'PERSON_UID={image.PERSON_UID}\n', run)
        self.assertIn('install -d -o "$PERSON" -g crowbar-shell -m 2750 /run/crowbar-recorder\n', run)
        self.assertIn("""exec chpst -u "$PERSON:$(id -Gn "$PERSON" | tr ' ' ':'):crowbar-recorder:video" """, run)
        self.assertIn('/usr/local/bin/crowbar-launcher as-app /usr/bin/env PATH=/usr/local/bin:/usr/bin:/bin HOME=/var/empty \\\n'
                      '  /usr/local/bin/crowbar-recorder \\\n', run)
        contract = (rootfs.ROOT / 'libs/crowbar-protocol/src/recorder.rs').read_text()
        surface = re.search(r'SURFACE_SOCKET: &str = "([^"]+)"', contract).group(1)
        self.assertIn(f'--surface-socket {surface} --shell-uid "$SHELL_UID"', run)
        fulcrum = '/run/crowbar-trusted/recorder/wayland'
        files = '"$PERSON_HOME/.local/state/crowbaros/threads"'
        self.assertTrue(run.endswith(f'--fulcrum-wayland-socket {fulcrum} \\\n  --home "$PERSON_HOME" --devices /dev \\\n'
                                     f'  --thread-files {files}\n'))
        self.assertIn(files.strip('"').removeprefix('$PERSON_HOME'), (rootfs.HERE / 'desktop/lever-run').read_text())
        compositor = (rootfs.HERE / 'desktop/compositor-run').read_text()
        self.assertIn(f'--recorder-socket {fulcrum} ', compositor)
        self.assertEqual(boot_checks.FULCRUM_RECORDER_SOCKET, fulcrum)
        self.assertIn('chroot "$R" groupadd -r crowbar-recorder\n', (rootfs.HERE / 'host/image.sh').read_text())
        person = re.search(r'useradd .*\$PERSON_UID.*', (rootfs.HERE / 'host/image.sh').read_text()).group()
        self.assertNotIn('crowbar-recorder', person)
        self.assertNotIn('video', person)
        self.assertFalse(self.passes(self.status(crowbar_recorder='down: {}: 12s')))

    def test_the_recorder_does_not_start_without_its_group_and_says_how_to_add_it(self):
        with tempfile.TemporaryDirectory() as temporary:
            tools = Path(temporary)
            for name, body in {
                'getent': '[ "$1" = passwd ] && echo "alex:x:1003:1003::/home/alex:/bin/bash"',
                'install': 'true', 'id': 'echo 1001', 'chpst': 'echo started',
            }.items():
                (tools / name).write_text(f'#!/bin/sh\n{body}\n')
                (tools / name).chmod(0o755)
            run = subprocess.run(['sh', str(rootfs.HERE / 'desktop/recorder-run')], text=True, capture_output=True,
                                 env={'PATH': f'{tools}:/usr/bin:/bin'})
        self.assertEqual(run.returncode, 1)
        self.assertIn('groupadd -r crowbar-recorder', run.stdout)
        self.assertNotIn('started', run.stdout)

    def test_the_boot_check_wants_the_persons_groups_refused_and_the_recorder_through(self):
        passes = dict((name, ok) for name, _, ok, *_ in boot_checks.CHECKS)["only the recorder reaches Fulcrum's recorder socket"]
        good = ('person PermissionError\nrecorder reached\n'
                'directory crowbar-compositor crowbar-recorder 2750\nsocket crowbar-compositor crowbar-recorder 660\n'
                'members 0\nprocess has the group\npath /usr/local/bin:/usr/bin:/bin\nloads 0\n'
                'home /var/empty root 755 0\n')
        manifests = 'manifests /usr/share/glvnd/egl_vendor.d/50_mesa.json:/usr/share/x.json\n'
        self.assertTrue(passes(good + manifests))
        self.assertFalse(passes(good + manifests.replace(':/usr/share', ':/home/alex')))
        self.assertTrue(passes(good))
        self.assertFalse(passes(''))
        for right, wrong in (('person PermissionError', 'person reached'), ('recorder reached', 'recorder PermissionError'),
                             ('crowbar-recorder 2750', 'crowbar-recorder 2755'), ('crowbar-recorder 2750', 'alex 2750'),
                             ('crowbar-recorder 660', 'alex 660'), ('members 0', 'members 1'),
                             ('process has', 'process lacks'), ('loads 0', 'loads 1'),
                             ('/var/empty', '/home/alex'), ('root 755', 'alex 755'), ('755 0', '777 0'), ('755 0', '755 1'),
                             ('path ', 'path /home/alex/.local/bin:'), ('path ', 'path :'), ('path ', 'path /usr/../tmp:'),
                             ('path /usr/local/bin:/usr/bin:/bin\n', '')):
            self.assertFalse(passes(good.replace(right, wrong)), wrong)

    def test_the_boot_check_wants_a_camera_refused_to_the_persons_groups_and_opened_with_the_recorders(self):
        command, passes = next((command, ok) for name, command, ok, *_ in boot_checks.CHECKS
                               if name == 'only the recorder opens a camera')
        self.assertEqual(subprocess.run(['sh', '-n'], input=command, text=True).returncode, 0)
        compile(boot_checks.USB_CAMERA, 'usb_camera.py', 'exec')
        good = 'person PermissionError\nrecorder opened\nnode root video 660\nmembers 0\nprocess has the group\n'
        self.assertTrue(passes(good))
        self.assertFalse(passes(''))
        for right, wrong in (('person PermissionError', 'person opened'), ('person PermissionError', 'person FileNotFoundError'),
                             ('recorder opened', 'recorder PermissionError'), ('video 660', 'video 666'),
                             ('root video', 'root root'), ('members 0', 'members 1'), ('process has', 'process lacks')):
            self.assertFalse(passes(good.replace(right, wrong)), wrong)

    def test_the_vendor_app_check_runs_with_the_persons_account_and_desktop_environment(self):
        self.assertEqual(image.PROGRAMS['crowbar-vendor-updates'], 'base/vendor-updates')
        run = (rootfs.HERE / 'desktop/vendor-updates-run').read_text()
        self.assertIn(f'PERSON_UID={image.PERSON_UID}\n', run)
        self.assertIn('exec chpst -u "$PERSON:', run)
        self.assertIn('/usr/local/bin/crowbar-launcher as-app', run)
        self.assertTrue(run.rstrip().endswith('/usr/local/bin/crowbar-vendor-updates'))
        self.assertFalse(self.passes(self.status(crowbar_vendor_updates='down: {}: 12s')))

    def test_the_zone_suggestions_run_with_the_persons_account_and_desktop_environment(self):
        self.assertEqual(image.PROGRAMS['crowbar-zone-suggestions'], 'base/zone-suggestions')
        run = (rootfs.HERE / 'desktop/zone-suggestions-run').read_text()
        self.assertIn(f'PERSON_UID={image.PERSON_UID}\n', run)
        self.assertIn('exec chpst -u "$PERSON:', run)
        self.assertIn('/usr/local/bin/crowbar-launcher as-app', run)
        self.assertTrue(run.rstrip().endswith('/usr/local/bin/crowbar-zone-suggestions'))
        self.assertFalse(self.passes(self.status(crowbar_zone_suggestions='down: {}: 12s')))

    def test_only_an_image_with_the_lab_account_turns_zone_suggestions_off(self):
        script = (rootfs.HERE / 'host/image.sh').read_text()
        self.assertIn('if [ -n "$PERSON_PASSWORD" ]; then\n'
                      '  chroot --userspec="$PERSON_UID:$PERSON_UID" "$R" /usr/bin/env -i HOME="/home/$PERSON" \\\n'
                      '    /usr/local/bin/crowbar zone-suggestions set off\n'
                      'fi\n', script)
        self.assertEqual(script.count('zone-suggestions'), 1)
        self.assertTrue(image.LAB_ACCOUNT['password'])
        passes = dict((name, ok) for name, _, ok, *_ in boot_checks.CHECKS)[
            'the lab account ships with time zone suggestions off, and nothing was looked up']
        good = 'setting {"enabled":false}\nprocess 1\nlookups 0\nnetworks 0\n'
        self.assertTrue(passes(good))
        self.assertFalse(passes(''))
        for right, wrong in (('false', 'true'), ('process 1', 'process 0'), ('lookups 0', 'lookups 1'),
                             ('networks 0', 'networks 1')):
            self.assertFalse(passes(good.replace(right, wrong)), wrong)

    def test_packages_opens_on_vendor_apps_from_the_link_a_vendor_update_card_opens(self):
        entry = (rootfs.ROOT / 'apps/software/packaging/com.crowbaros.Software.desktop').read_text()
        self.assertIn('Exec=crowbaros-software %u', entry.splitlines())

    def test_the_check_asks_about_every_service_of_the_desktop(self):
        script = image_install_scripts()
        self.assertIn(
            'for service in compositor shell launcher unlock identity ctrl-alt-del root-helper lever remote pipewire monitor-status apps transfer recorder vendor-updates zone-suggestions; do',
            script,
        )
        self.assertRegex(script, r'\nSYSTEM_SERVICES="[^"]*\bseatd\b')
        command = next(command for name, command, *_ in boot_checks.CHECKS
                       if name == "the desktop's services stay up")
        for service in ('seatd', 'crowbar-compositor', 'crowbar-shell', 'crowbar-launcher',
                        'crowbar-unlock', 'crowbar-identity', 'crowbar-root-helper', 'crowbar-lever', 'crowbar-remote', 'crowbar-pipewire',
                        'crowbar-monitor-status', 'crowbar-apps', 'crowbar-transfer',
                        'crowbar-recorder', 'crowbar-vendor-updates', 'crowbar-zone-suggestions'):
            self.assertIn(f'/var/service/{service}', command)

    def test_stayed_up_and_lever_probe_frames_satisfy_protocol_invariants(self):
        self.assertIsInstance(boot_checks.STAYED_UP, int)
        self.assertTrue(0 <= boot_checks.STAYED_UP <= 9)
        for frame, payload in (
            (boot_checks.VERSION_FRAME, b'{"version":1}'),
            (boot_checks.STATUS_FRAME, b'{"op":"status"}'),
        ):
            self.assertEqual(bytes.fromhex(frame), struct.pack('>I', len(payload)) + payload)


class RootHelperChecks(unittest.TestCase):
    OK_STATUS = (
        f'ok {boot_checks.VERSION_FRAME} '
        '{"reply":"status","version":1,"caller":{"kind":"person"}}'
    )
    REFUSED_MUTATION = (
        f'ok {boot_checks.VERSION_FRAME} '
        '{"reply":"error","code":"permission-denied",'
        '"message":"The root helper does not carry out system-changing or unsupported action"}'
    )

    def sample(self, **overrides):
        values = {
            'person-gid': '1003',
            'process-uid': '0',
            'directory': '0 1003 750',
            'socket': '0 1003 660',
            'person': self.OK_STATUS,
            'root': 'refused',
            'shell': 'error: Permission denied',
            'shell-group': 'refused',
            'other-group': 'refused',
            'mutating': self.REFUSED_MUTATION,
            'list-rc': '0',
            'list-json': '{"snapshots":[],"pending":null}',
        }
        values.update({k.replace('_', '-'): v for k, v in overrides.items()})
        return ''.join(f'{k} {v}\n' for k, v in values.items())

    def test_root_helper_is_wired_into_base_and_sudoers_rule_is_gone(self):
        run_script = rootfs.HERE / 'desktop/root-helper-run'
        self.assertTrue(run_script.is_file())
        text = run_script.read_text()
        self.assertIn('umask 077', text)
        self.assertNotIn('/var/log', text)
        self.assertIn('/usr/local/bin/crowbar-root-helper', text)
        self.assertIn(boot_checks.ROOT_HELPER_SOCKET, text)
        self.assertIn(boot_checks.LEVER_CGROUP, text)
        self.assertIn('--fulcrum-socket /run/crowbar-trusted/root-helper/compositor', text)

        compositor_run = (rootfs.HERE / 'desktop/compositor-run').read_text()
        self.assertIn('--root-helper-socket /run/crowbar-trusted/root-helper/compositor --root-helper-uid 0', compositor_run)

        image_sh = image_install_scripts()
        self.assertIn('for helper in unlock shell-connect ctrl-alt-del snapshots root-helper boot-kernel log-limit; do', image_sh)

        sudoers = (rootfs.HERE / 'desktop/sudoers').read_text()
        self.assertIn('%wheel ALL=(ALL:ALL) ALL', sudoers)
        self.assertNotIn('crowbar-snapshots', sudoers)
        self.assertNotIn('NOPASSWD', sudoers)

    def test_root_helper_boot_check_passes_for_valid_output(self):
        self.assertTrue(boot_checks.root_helper_answers(self.sample()))
        self.assertTrue(boot_checks.root_helper_answers(self.sample(
            list_json='{"snapshots":[{"label":"before","created":"2026-12-04 10:00:00 +0000","exclusive_bytes":4096}],"pending":"before"}'
        )))

    def test_root_helper_boot_check_fails_when_any_invariant_breaks(self):
        for bad in (
            {'process_uid': '1003'},
            {'directory': '0 1003 755'},
            {'socket': '0 1003 666'},
            {'root': self.OK_STATUS},
            {'shell': 'refused'},
            {'shell_group': self.OK_STATUS},
            {'other_group': self.OK_STATUS},
            {'person': f'ok {boot_checks.VERSION_FRAME} {{"reply":"status","version":1,"caller":{{"kind":"thread","thread_id":"t-1"}}}}'},
            {'mutating': f'ok {boot_checks.VERSION_FRAME} {{"reply":"ok","result":{{}}}}'},
            {'list_rc': '4'},
            {'list_json': 'not-json'},
        ):
            self.assertFalse(boot_checks.root_helper_answers(self.sample(**bad)), f'should fail for {bad}')

    def test_crowbar_describe_check_requires_snapshots_list_root_read_only_action(self):
        catalog = {
            'schema_version': CrowbarActionsChecks.GOOD_CATALOG['schema_version'],
            'actions': [dict(a) for a in CrowbarActionsChecks.GOOD_CATALOG['actions']],
        }
        good = 'path /usr/local/bin/crowbar\n' + json.dumps(catalog)
        self.assertTrue(boot_checks.crowbar_describes_its_actions(good))
        catalog['actions'] = [a for a in catalog['actions'] if (a['thing'], a['act']) != ('snapshots', 'list')]
        missing_snap = 'path /usr/local/bin/crowbar\n' + json.dumps(catalog)
        self.assertFalse(boot_checks.crowbar_describes_its_actions(missing_snap))
        catalog_no_sw = {
            'schema_version': CrowbarActionsChecks.GOOD_CATALOG['schema_version'],
            'actions': [dict(a) for a in CrowbarActionsChecks.GOOD_CATALOG['actions'] if a['thing'] != 'software'],
        }
        missing_sw = 'path /usr/local/bin/crowbar\n' + json.dumps(catalog_no_sw)
        self.assertFalse(boot_checks.crowbar_describes_its_actions(missing_sw))
        for act in ('search', 'show'):
            catalog_no_sw_query = {
                'schema_version': CrowbarActionsChecks.GOOD_CATALOG['schema_version'],
                'actions': [dict(a) for a in CrowbarActionsChecks.GOOD_CATALOG['actions']
                            if (a['thing'], a['act']) != ('software', act)],
            }
            missing = 'path /usr/local/bin/crowbar\n' + json.dumps(catalog_no_sw_query)
            self.assertFalse(boot_checks.crowbar_describes_its_actions(missing), act)
            for flag in ('mutates', 'needs_root'):
                bad_flag = {
                    'schema_version': 1,
                    'actions': [dict(a, **{flag: True}) if (a['thing'], a['act']) == ('software', act) else dict(a)
                                for a in CrowbarActionsChecks.GOOD_CATALOG['actions']],
                }
                self.assertFalse(boot_checks.crowbar_describes_its_actions(
                    'path /usr/local/bin/crowbar\n' + json.dumps(bad_flag)), (act, flag))
        for act in ('list', 'show', 'start', 'stop', 'restart'):
            catalog_no_service = {
                'schema_version': CrowbarActionsChecks.GOOD_CATALOG['schema_version'],
                'actions': [dict(a) for a in CrowbarActionsChecks.GOOD_CATALOG['actions']
                            if (a['thing'], a['act']) != ('services', act)],
            }
            missing = 'path /usr/local/bin/crowbar\n' + json.dumps(catalog_no_service)
            self.assertFalse(boot_checks.crowbar_describes_its_actions(missing), act)
        stop_without_root = {
            'schema_version': 1,
            'actions': [dict(a, needs_root=False) if (a['thing'], a['act']) == ('services', 'stop') else dict(a)
                        for a in CrowbarActionsChecks.GOOD_CATALOG['actions']],
        }
        self.assertFalse(boot_checks.crowbar_describes_its_actions(
            'path /usr/local/bin/crowbar\n' + json.dumps(stop_without_root)))


class ServicesChecks(unittest.TestCase):
    """Base's services as actions (#587): `crowbar services list` as the
    person, and a stop of a service Base keeps up refused before any ask."""

    NAME = ("crowbar services list reads Base's services as the person, "
            "and a service Base keeps up is refused before any ask")
    REFUSED = "Base keeps 'crowbar-lever' up: it is Lever, which every thread runs in."

    def listed(self, **changes):
        services = [
            {'name': name, 'state': 'run', 'kept_up': 'what it is'}
            for name in ('crowbar-compositor', 'crowbar-root-helper', 'crowbar-lever',
                         'crowbar-monitor-status', 'seatd')
        ] + [{'name': 'sshd', 'state': 'down', 'kept_up': None}]
        for name, change in changes.items():
            for service in services:
                if service['name'] == name.replace('_', '-'):
                    service.update(change)
        return json.dumps({'services': services, 'report_age_secs': 3})

    def sample(self, **overrides):
        values = {
            'list-rc': '0',
            'list-json': self.listed(),
            'kept-rc': '5',
            'kept-json': json.dumps({'error': {'kind': 'permission-denied', 'message': self.REFUSED}}),
            'helper-kept': (f'ok {boot_checks.VERSION_FRAME} '
                            + json.dumps({'reply': 'error', 'code': 'permission-denied', 'message': self.REFUSED})),
            'lever': 'run',
        }
        values.update({k.replace('_', '-'): v for k, v in overrides.items()})
        return ''.join(f'{k} {v}\n' for k, v in values.items())

    def test_the_check_lists_as_the_person_and_asks_the_root_helper_itself(self):
        checks = {name: (command, ok) for name, command, ok, *_ in boot_checks.CHECKS}
        command, ok = checks[self.NAME]
        self.assertIn('chpst -u "$u" /usr/local/bin/crowbar services list --json', command)
        self.assertIn('crowbar services stop crowbar-lever --json', command)
        self.assertIn(boot_checks.ROOT_HELPER_KEPT_UP_REQ.replace('"', ''), command.replace('"', '').replace("'", ''))
        self.assertTrue(ok(self.sample()))

    def test_it_fails_when_any_part_breaks(self):
        self.assertTrue(boot_checks.services_are_listed(self.sample()))
        for bad in (
            {'list_rc': '4'},
            {'list_json': 'not-json'},
            {'list_json': json.dumps({'services': [], 'report_age_secs': 3})},
            {'list_json': json.dumps({'services': json.loads(self.listed())['services'], 'report_age_secs': 30})},
            {'list_json': self.listed(crowbar_lever={'state': 'down'})},
            {'list_json': self.listed(crowbar_compositor={'kept_up': None})},
            {'kept_rc': '0'},
            {'kept_json': json.dumps({'error': {'kind': 'unavailable', 'message': self.REFUSED}})},
            {'kept_json': json.dumps({'action': 'stop', 'service': 'crowbar-lever', 'exit_code': 0})},
            {'helper_kept': 'refused'},
            {'helper_kept': f'ok {boot_checks.VERSION_FRAME} {{"reply":"ok","result":{{}}}}'},
            {'helper_kept': (f'ok {boot_checks.VERSION_FRAME} '
                             '{"reply":"error","code":"permission-denied","message":"Refused at Fulcrum\'s ask."}')},
            {'lever': 'down'},
        ):
            self.assertFalse(boot_checks.services_are_listed(self.sample(**bad)), f'should fail for {bad}')

    def test_the_root_helpers_own_refusal_probe_names_an_action_it_never_carries_out(self):
        probe = json.loads(boot_checks.ROOT_HELPER_MUTATING_REQ)
        self.assertNotEqual(probe['act']['thing'], 'services')


class LeverChecks(unittest.TestCase):
    OK_STATUS = (
        f'ok {boot_checks.VERSION_FRAME} '
        '{"reply":"status","version":"0.1.0","harness_started":false,'
        '"harnesses":[{"id":"opencode","name":"OpenCode","kind":"opencode"}],"free_hosted_models":false}'
    )

    def test_remote_access_needs_both_the_disabled_status_and_a_refused_thread(self):
        command, ok = next((command, ok) for name, command, ok, *_ in boot_checks.CHECKS
                           if name.startswith("remote access starts off"))
        self.assertIn(f"{boot_checks.LEVER_CGROUP}/threads/", command)
        self.assertEqual(command.count("crowbar remote status --json"), 2)
        self.assertTrue(ok("off\nthread 5\n"))
        self.assertFalse(ok("thread 5\n"))
        for code in (0, 1, 2, 3, 4, 6):
            self.assertFalse(ok(f"off\nthread {code}\n"))

    def test_lever_is_built_and_wired_into_base(self):
        self.assertEqual(image.PROGRAMS['crowbar-lever'], 'lever')
        self.assertEqual(image.PROGRAMS['crowbar-agent'], 'lever/client')
        for name in ('crowbar-lever', 'crowbar-agent'):
            self.assertIn(name, image.workspace_programs())
        self.assertEqual(image.binaries()['crowbar-lever'].name, 'crowbar-lever')
        self.assertEqual(image.binaries()['crowbar-agent'].name, 'crowbar-agent')
        lever_run = (rootfs.HERE / 'desktop/lever-run').read_text()
        self.assertIn('/usr/local/bin/crowbar-launcher as-app', lever_run)
        self.assertIn('/usr/local/bin/crowbar-lever', lever_run)
        self.assertNotIn('--harness', lever_run)
        self.assertNotIn('--fulcrum-socket', lever_run)
        self.assertIn('--fulcrum-wayland-socket /run/crowbar-trusted/agent/wayland', lever_run)
        self.assertIn('--cgroup-dir "$CGROUP_ROOT"', lever_run)
        self.assertIn(boot_checks.LEVER_CGROUP, lever_run)
        self.assertIn(boot_checks.LEVER_SURFACE_SOCKET, lever_run)
        self.assertIn(boot_checks.LEVER_STATE, lever_run)
        compositor_run = (rootfs.HERE / 'desktop/compositor-run').read_text()
        self.assertNotIn('--agent-socket', compositor_run)
        self.assertIn('--agent-wayland-socket /run/crowbar-trusted/agent/wayland', compositor_run)
        self.assertIn('--person-actions-socket /run/crowbar-apps/actions', compositor_run)
        self.assertIn('--thread-cgroups /crowbar-lever/threads', compositor_run)
        self.assertIn('/run/crowbar-trusted/agent/threads', compositor_run)
        shell_run = (rootfs.HERE / 'desktop/shell-run').read_text()
        self.assertIn(f'CROWBAR_LEVER_SOCKET={boot_checks.LEVER_SURFACE_SOCKET}', shell_run)

    def test_the_opencode_stub_uses_the_boot_checks_frames_and_timeout(self):
        self.assertTrue(boot_checks.OPENCODE_STUB_CHECK_PATH.is_file())
        script = boot_checks.OPENCODE_STUB_CHECK_PATH.read_text()
        self.assertIn(f'PERSON_UID="${{PERSON_UID:-{image.PERSON_UID}}}"', script)
        self.assertIn(f'VERSION_FRAME="${{VERSION_FRAME:-{boot_checks.VERSION_FRAME}}}"', script)
        self.assertIn(f'STATUS_FRAME="${{STATUS_FRAME:-{boot_checks.STATUS_FRAME}}}"', script)
        self.assertIn(f'PROBE_TIMEOUT="${{PROBE_TIMEOUT:-{boot_checks.PROBE_TIMEOUT}}}"', script)
        self.assertTrue(boot_checks.OPENCODE_STUB_CHECK.startswith(
            f'PERSON_UID={image.PERSON_UID}\n'
            f'VERSION_FRAME={boot_checks.VERSION_FRAME}\n'
            f'STATUS_FRAME={boot_checks.STATUS_FRAME}\n'
            f'PROBE_TIMEOUT={boot_checks.PROBE_TIMEOUT}\n'
        ))

    def test_the_opencode_stub_writes_current_lever_settings(self):
        script = boot_checks.OPENCODE_STUB_CHECK_PATH.read_text()
        settings = json.loads(script.split("<<'LEVERCFG'\n", 1)[1].split('\nLEVERCFG', 1)[0])
        self.assertEqual(settings['version'], 8)
        self.assertEqual([i['id'] for i in settings['instances'] if i['enabled']], ['opencode'])

    def test_opencode_and_stub_model_boot_check_parsers(self):
        tools_ok = (
            'opencode-path /usr/local/bin/opencode\n'
            'opencode-license MIT License\n'
            f'opencode-version opencode v{rootfs.CFG["opencode_version"]}\n'
            'rg-path /usr/bin/rg\n'
            'git-path /usr/bin/git\n'
        )
        self.assertTrue(boot_checks.opencode_and_tools_installed(tools_ok))
        self.assertFalse(boot_checks.opencode_and_tools_installed(tools_ok.replace(rootfs.CFG['opencode_version'], '0.0.0')))
        self.assertFalse(boot_checks.opencode_and_tools_installed(tools_ok.replace('/usr/bin/rg', '')))
        self.assertFalse(boot_checks.opencode_and_tools_installed(tools_ok.replace('opencode-license MIT License\n', 'opencode-license \n')))

        cli_ok = '\n'.join(
            [f'found {tool}' for tool in boot_checks.AGENT_CLI_TOOLS]
            + [
                'github-helper ',
                f'github-helper {boot_checks.GH_GIT_CREDENTIAL_HELPER}',
                'gist-helper ',
                f'gist-helper {boot_checks.GH_GIT_CREDENTIAL_HELPER}',
                'user-name-rc 1',
                'user-email-rc 1',
            ]
        ) + '\n'
        self.assertTrue(boot_checks.agent_cli_tools_and_git_gh_ready(cli_ok))
        self.assertFalse(boot_checks.agent_cli_tools_and_git_gh_ready(cli_ok.replace('found gh\n', '')))
        self.assertFalse(boot_checks.agent_cli_tools_and_git_gh_ready(
            cli_ok.replace(f'github-helper {boot_checks.GH_GIT_CREDENTIAL_HELPER}', 'github-helper cache')
        ))
        self.assertFalse(boot_checks.agent_cli_tools_and_git_gh_ready(cli_ok + 'github-helper \n'))
        self.assertFalse(boot_checks.agent_cli_tools_and_git_gh_ready(cli_ok.replace('user-name-rc 1', 'user-name-rc 0')))

        skill_ok = '\n'.join([
            *(f'{guide} root root 644' for guide in boot_checks.CROWBAROS_GUIDES),
            f'agents-link {boot_checks.SYSTEM_SKILLS_DIR}/crowbaros',
            f'opencode-link {boot_checks.SYSTEM_SKILLS_DIR}/crowbaros',
        ]) + '\n'
        self.assertTrue(boot_checks.crowbaros_skill_installed(skill_ok))
        for guide in boot_checks.CROWBAROS_GUIDES:
            line = f'{guide} root root 644'
            self.assertFalse(boot_checks.crowbaros_skill_installed(skill_ok.replace(line, '')))
            self.assertFalse(boot_checks.crowbaros_skill_installed(skill_ok.replace(line, f'{guide} crowbar crowbar 644')))
        self.assertFalse(boot_checks.crowbaros_skill_installed(skill_ok.replace('agents-link ', 'agents-link /wrong')))
        self.assertFalse(boot_checks.crowbaros_skill_installed(skill_ok.replace('opencode-link ', 'opencode-link /wrong')))

        stub_ok = '\n'.join([
            'person crowbar',
            'idle-before none',
            'refused-rc 1',
            'refused-err crowbar-agent: The Agent gave no answer: No Model is available.',
            'refused-threads 0 0',
            'models-rc 0',
            'models-out stub/stub-1  Stub One  (default)',
            'models-out stub/stub-2  Stub Two',
            'hello-rc 0',
            'hello-out Hello from stub-1!',
            'set-model-rc 0',
            'request-asked [request] Run: id -un && id -u',
            'opencode-working 2 450000',
            'answer-rc 0',
            'cmd-rc 0',
            f'cmd-out Command ran on stub-2 as: crowbar {image.PERSON_UID}',
            'thread-cgroup yes',
            'config-unchanged yes',
            'idle-after none',
        ]) + '\n'
        self.assertTrue(boot_checks.opencode_stub_turn_ok(stub_ok))
        self.assertFalse(boot_checks.opencode_stub_turn_ok(stub_ok.replace('thread-cgroup yes', 'thread-cgroup no')))
        self.assertFalse(boot_checks.opencode_stub_turn_ok(stub_ok.replace('idle-before none', 'idle-before running')))
        self.assertFalse(boot_checks.opencode_stub_turn_ok(stub_ok.replace('refused-rc 1', 'refused-rc 0')))
        self.assertFalse(boot_checks.opencode_stub_turn_ok(stub_ok.replace('refused-threads 0 0', 'refused-threads 0 1')))
        self.assertFalse(boot_checks.opencode_stub_turn_ok(stub_ok.replace('refused-threads 0 0', 'refused-threads 1 0')))
        self.assertFalse(boot_checks.opencode_stub_turn_ok(stub_ok.replace('refused-threads 0 0', 'refused-threads 0')))
        self.assertFalse(boot_checks.opencode_stub_turn_ok(stub_ok.replace('config-unchanged yes', 'config-unchanged no')))
        self.assertFalse(boot_checks.opencode_stub_turn_ok(stub_ok.replace('idle-after none', 'idle-after running')))
        self.assertFalse(boot_checks.opencode_stub_turn_ok(stub_ok.replace('request-asked [request] Run: id -un && id -u\n', '')))
        self.assertFalse(boot_checks.opencode_stub_turn_ok(stub_ok.replace('answer-rc 0', 'answer-rc 1')))
        self.assertFalse(boot_checks.opencode_stub_turn_ok(stub_ok.replace('opencode-working 2 450000', 'opencode-working 0 0')))
        self.assertFalse(boot_checks.opencode_stub_turn_ok(stub_ok.replace('opencode-working 2 450000', 'opencode-working 2 0')))
        self.assertFalse(boot_checks.opencode_stub_turn_ok(stub_ok.replace('opencode-working 2 450000', 'opencode-working 2 big')))
        self.assertFalse(boot_checks.opencode_stub_turn_ok(stub_ok.replace('opencode-working 2 450000\n', '')))

    def test_opencode_stub_check_samples_opencode_while_the_turn_waits(self):
        script = boot_checks.OPENCODE_STUB_CHECK_PATH.read_text()
        asked = script.index('echo "request-asked')
        sampled = script.index('echo "opencode-working')
        answered = script.index('--answer')
        self.assertLess(asked, sampled)
        self.assertLess(sampled, answered)

    def test_lever_answers_surface_socket_check(self):
        good = '\n'.join([
            f'shell {self.OK_STATUS}',
            'root refused',
            'person refused',
            'group refused',
            'other error: Permission denied',
            f'directory {image.PERSON_UID} 1001 2750',
            f'socket {image.PERSON_UID} 1001 660',
            'shell-account 1001 1001',
        ]) + '\n'
        self.assertTrue(boot_checks.lever_answers_surface(good))
        self.assertFalse(boot_checks.lever_answers_surface(good.replace('root refused', f'root {self.OK_STATUS}')))
        self.assertFalse(boot_checks.lever_answers_surface(good.replace('"harness_started":false', '"harness_started":true')))
        self.assertFalse(boot_checks.lever_answers_surface(good.replace('2750', '755')))

    def test_lever_answers_person_socket_check(self):
        good = '\n'.join([
            f'person {self.OK_STATUS}',
            'root refused',
            'shell error: Permission denied',
            f'directory {image.PERSON_UID} 700',
            f'socket {image.PERSON_UID} 600',
        ]) + '\n'
        self.assertTrue(boot_checks.lever_answers_person(good))
        self.assertFalse(boot_checks.lever_answers_person(good.replace('root refused', f'root {self.OK_STATUS}')))
        self.assertFalse(boot_checks.lever_answers_person(good.replace('600', '660')))

    def test_lever_runs_as_the_person_check(self):
        uid = image.PERSON_UID
        state = f'/home/crowbar/{boot_checks.LEVER_STATE}'
        good = '\n'.join([
            'service run: /var/service/crowbar-lever: (pid 812) 5s',
            f'process {uid} {uid} {uid} 10 990',
            f'person {uid} {uid} {uid} 10 990',
            f'program {boot_checks.LEVER_PROGRAM}',
            'cwd /home/crowbar',
            'home /home/crowbar',
            'env HOME=/home/crowbar',
            f'env XDG_RUNTIME_DIR=/run/user/{uid}',
            'env WAYLAND_DISPLAY=wayland-0',
            'env CROWBAR_SESSION=crowbaros',
            f'env DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/{uid}/bus',
            'env PATH=/home/crowbar/.local/bin:/usr/local/bin:/usr/bin:/bin',
            'env LANG=C.UTF-8',
            f'state 700 {uid} {state}',
            f'state 600 {uid} {state}/lever.log',
            f'state 600 {uid} {state}/lever-v9-0a1b2c3d.sqlite',
            f'state 600 {uid} {state}/running',
        ]) + '\n'
        self.assertTrue(boot_checks.lever_runs_as_the_person(good))
        self.assertFalse(boot_checks.lever_runs_as_the_person(good.replace('state 600', 'state 644', 1)))
        self.assertFalse(boot_checks.lever_runs_as_the_person(good.replace('lever-v9-0a1b2c3d.sqlite', 'lever-v9-0a1b2c3d.sqlite-wal')))
        self.assertFalse(boot_checks.lever_runs_as_the_person(good.replace('env CROWBAR_SESSION=crowbaros\n', '')))
        self.assertFalse(boot_checks.lever_runs_as_the_person(
            good.replace(f'env DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/{uid}/bus\n', '')))

    def test_lever_reads_the_service_report_check(self):
        name = "Lever is given Base's service report, and the person can read it"
        checks = {n: (command, ok) for n, command, ok, *_ in boot_checks.CHECKS}
        command, ok = checks[name]
        self.assertIn(boot_checks.SERVICES_REPORT, command)
        self.assertIn('chpst -u "$u" grep', command)
        good = f'arg --services-report {boot_checks.SERVICES_REPORT}\nlever-line 1\ndirectory 0 755\n'
        self.assertTrue(ok(good))
        self.assertFalse(ok(good.replace('arg --services-report', 'arg --cgroup-dir')))
        self.assertFalse(ok(good.replace('lever-line 1', 'lever-line 0')))
        self.assertFalse(ok(good.replace('directory 0 755', 'directory 1003 755')))
        self.assertFalse(ok(''))
        lever_run = (rootfs.HERE / 'desktop/lever-run').read_text()
        self.assertIn(f'--services-report {boot_checks.SERVICES_REPORT}', lever_run)
        monitor_run = (rootfs.HERE / 'desktop/monitor-status-run').read_text()
        self.assertIn(boot_checks.SERVICES_REPORT, monitor_run)

    def test_lever_restarted_and_memory_checks(self):
        good = f'before 400\nafter 512\nshell {self.OK_STATUS}\nlogged 1\n'
        self.assertTrue(boot_checks.lever_restarted(good))
        self.assertFalse(boot_checks.lever_restarted(good.replace('after 512', 'after 400')))
        self.assertFalse(boot_checks.lever_restarted(good.replace('logged 1', 'logged 0')))
        self.assertTrue(boot_checks.lever_is_small('4096\n'))
        self.assertFalse(boot_checks.lever_is_small(f'{50 * 1024}\n'))
        self.assertFalse(boot_checks.lever_is_small('0\n'))

    def test_lever_cgroup_check(self):
        uid = image.PERSON_UID
        cg = boot_checks.LEVER_CGROUP
        good = '\n'.join([
            'proc-cgroup 0::/crowbar-lever/lever',
            'root-controllers cpu memory pids',
            'threads-controllers cpu memory pids',
            f'owner {uid} {cg}',
            f'owner {uid} {cg}/cgroup.procs',
            f'owner {uid} {cg}/cgroup.subtree_control',
            f'owner {uid} {cg}/cgroup.threads',
            f'owner {uid} {cg}/lever',
            f'owner {uid} {cg}/lever/cgroup.procs',
            f'owner {uid} {cg}/threads',
        ]) + '\n'
        self.assertTrue(boot_checks.lever_cgroup_ready(good))
        self.assertFalse(boot_checks.lever_cgroup_ready(good.replace('/crowbar-lever/lever', '/')))
        self.assertFalse(boot_checks.lever_cgroup_ready(good.replace('threads-controllers cpu memory pids', 'threads-controllers memory')))
        self.assertFalse(boot_checks.lever_cgroup_ready(good.replace(f'owner {uid} {cg}/threads', f'owner 0 {cg}/threads')))
        self.assertFalse(boot_checks.lever_cgroup_ready(good.replace(f'owner {uid} {cg}/threads\n', '')))


class LeverMemoryLimitsCheck(unittest.TestCase):
    NAME = "the agent's memory stays below the desktop's"
    SCRIPT = rootfs.HERE / 'desktop/lever-run'
    GIB = 1024 * 1024 * 1024
    MIB = 1024 * 1024

    def setUp(self):
        checks = {name: (user, command, ok) for name, user, command, ok in boot_checks.boot_checks()}
        self.user, self.command, self.passes = checks[self.NAME]

    def run_lever(self, mem_kib, with_memory_files=True, with_meminfo=True,
                  initial_high='max', initial_max='max', max_writable=True):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        cgroup = root / 'sys/fs/cgroup'
        lever_cg = cgroup / 'crowbar-lever'
        (lever_cg / 'lever').mkdir(parents=True)
        (cgroup / 'cgroup.controllers').write_text('cpu memory pids\n')
        (cgroup / 'cgroup.subtree_control').write_text('')
        for rel in (
            'cgroup.procs',
            'cgroup.subtree_control',
            'cgroup.threads',
            'lever/cgroup.procs',
        ):
            (lever_cg / rel).write_text('')
        if with_memory_files:
            (lever_cg / 'memory.high').write_text(f'{initial_high}\n')
            max_path = lever_cg / 'memory.max'
            max_path.write_text(f'{initial_max}\n')
            if not max_writable:
                max_path.chmod(0o444)
                self.addCleanup(lambda: max_path.exists() and max_path.chmod(0o644))

        meminfo = root / 'proc/meminfo'
        if with_meminfo:
            meminfo.parent.mkdir(parents=True)
            meminfo.write_text(f'MemTotal:       {mem_kib} kB\nMemFree: 1 kB\n')

        tools = root / 'bin'
        tools.mkdir()
        chown_log = root / 'chown.log'
        exec_log = root / 'exec.log'

        def stub(name, body):
            path = tools / name
            path.write_text('#!/bin/sh\n' + body)
            path.chmod(0o755)

        stub('getent', 'echo "crowbar:x:1003:1003::/home/crowbar:/bin/bash"\n')
        stub('id', 'if [ "$1" = "-u" ]; then echo 1001; else echo "crowbar wheel"; fi\n')
        stub('install', 'exit 0\n')
        stub('chown', f'printf "%s\\n" "$@" >> {shlex.quote(str(chown_log))}\n')
        stub('chpst', f'printf "%s\\n" "$*" > {shlex.quote(str(exec_log))}\n')

        script = root / 'lever-run'
        script.write_text(
            self.SCRIPT.read_text()
            .replace('/sys/fs/cgroup', str(cgroup))
            .replace('/proc/meminfo', str(meminfo))
        )
        env = dict(os.environ, PATH=f'{tools}{os.pathsep}{os.environ["PATH"]}')
        result = subprocess.run(['sh', str(script)], env=env, text=True, capture_output=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertTrue(exec_log.exists(), result.stdout + result.stderr)
        return (
            lever_cg,
            meminfo,
            chown_log.read_text().splitlines() if chown_log.exists() else [],
            result.stdout,
        )

    def test_sets_exact_limits_for_4_gib_and_32_gib_and_keeps_them_root_owned(self):
        cases = [
            (4 * 1024 * 1024, 3 * self.GIB, 3 * self.GIB + 512 * self.MIB),
            (32 * 1024 * 1024, 24 * self.GIB, 31 * self.GIB + 512 * self.MIB),
            (4005904, 4005904 * 1024 - self.GIB, 4005904 * 1024 - 512 * self.MIB),
        ]
        for mem_kib, expected_high, expected_max in cases:
            with self.subTest(mem_kib=mem_kib):
                lever_cg, meminfo, chowned, out = self.run_lever(mem_kib)
                self.assertEqual((lever_cg / 'memory.high').read_text().strip(), str(expected_high))
                self.assertEqual((lever_cg / 'memory.max').read_text().strip(), str(expected_max))
                self.assertNotIn(str(lever_cg / 'memory.high'), chowned)
                self.assertNotIn(str(lever_cg / 'memory.max'), chowned)
                self.assertNotIn('could not', out)
                self.assertTrue((lever_cg / 'lever/cgroup.procs').read_text().strip().isdigit())

                check_cmd = (
                    self.command
                    .replace(boot_checks.LEVER_CGROUP, str(lever_cg))
                    .replace('/proc/meminfo', str(meminfo))
                )
                check_run = subprocess.run(['sh', '-c', check_cmd], text=True, capture_output=True)
                self.assertEqual(check_run.returncode, 0, check_run.stderr)
                self.assertTrue(self.passes(check_run.stdout), check_run.stdout)

    def test_fallbacks_warn_and_continue(self):
        scenarios = [
            ('missing_memory_controller', dict(mem_kib=4 * 1024 * 1024, with_memory_files=False),
             'could not set', None),
            ('small_ram_512_mib', dict(mem_kib=512 * 1024),
             'could not compute memory limits', 'max'),
            ('exact_1_gib_boundary', dict(mem_kib=1024 * 1024),
             'could not compute memory limits', 'max'),
            ('missing_meminfo', dict(mem_kib=0, with_meminfo=False),
             'could not read MemTotal', 'max'),
        ]
        for label, kwargs, expected_warning, expected_contents in scenarios:
            with self.subTest(case=label):
                lever_cg, _, _, out = self.run_lever(**kwargs)
                self.assertIn(expected_warning, out)
                if expected_contents is None:
                    self.assertFalse((lever_cg / 'memory.high').exists())
                    self.assertFalse((lever_cg / 'memory.max').exists())
                else:
                    self.assertEqual((lever_cg / 'memory.high').read_text().strip(), expected_contents)
                    self.assertEqual((lever_cg / 'memory.max').read_text().strip(), expected_contents)

    def test_memory_max_failure_skips_setting_memory_high(self):
        lever_cg, _, _, out = self.run_lever(4 * 1024 * 1024, max_writable=False)
        self.assertIn('could not set', out)
        self.assertIn('memory.max', out)
        self.assertNotIn('memory.high', out)
        self.assertEqual((lever_cg / 'memory.max').read_text().strip(), 'max')
        self.assertEqual((lever_cg / 'memory.high').read_text().strip(), 'max')

    def test_matching_limits_within_a_page_skip_rewrite_and_drifted_limits_update(self):
        mem_kib = 4 * 1024 * 1024
        expected_high = 3 * self.GIB
        expected_max = 3 * self.GIB + 512 * self.MIB

        with self.subTest(case='within_a_page_skips_rewrite'):
            preset_high = expected_high - 4096
            preset_max = expected_max - 4096
            lever_cg, _, _, out = self.run_lever(
                mem_kib,
                initial_high=str(preset_high),
                initial_max=str(preset_max),
            )
            self.assertNotIn('could not', out)
            self.assertEqual((lever_cg / 'memory.high').read_text().strip(), str(preset_high))
            self.assertEqual((lever_cg / 'memory.max').read_text().strip(), str(preset_max))

        with self.subTest(case='beyond_a_page_rewrites'):
            lever_cg, _, _, out = self.run_lever(
                mem_kib,
                initial_high=str(expected_high - 4097),
                initial_max=str(expected_max + 4097),
            )
            self.assertNotIn('could not', out)
            self.assertEqual((lever_cg / 'memory.high').read_text().strip(), str(expected_high))
            self.assertEqual((lever_cg / 'memory.max').read_text().strip(), str(expected_max))

    def test_boot_check_validates_formula_within_a_page_and_rejects_bad_values(self):
        self.assertEqual(self.user, 'root')
        mem_kib = 16000004
        ram = mem_kib * 1024
        exact_high = ram - max(self.GIB, ram // 4)
        exact_max = ram - 512 * self.MIB
        rounded_high = exact_high - (exact_high % boot_checks.PAGE_BYTES)
        rounded_max = exact_max - (exact_max % boot_checks.PAGE_BYTES)

        good = f'high {rounded_high}\nmax {rounded_max}\nmemtotal {mem_kib}\n'
        self.assertTrue(self.passes(good))
        self.assertTrue(self.passes(f'high {exact_high}\nmax {exact_max}\nmemtotal {mem_kib}\n'))
        self.assertTrue(self.passes(f'high {exact_high - 4096}\nmax {exact_max - 4096}\nmemtotal {mem_kib}\n'))

        self.assertFalse(self.passes(f'high {exact_high - 4097}\nmax {exact_max}\nmemtotal {mem_kib}\n'))
        self.assertFalse(self.passes(f'high {exact_high}\nmax {exact_max + 4097}\nmemtotal {mem_kib}\n'))
        self.assertFalse(self.passes(f'high max\nmax {exact_max}\nmemtotal {mem_kib}\n'))
        self.assertFalse(self.passes(f'high {exact_high}\nmax max\nmemtotal {mem_kib}\n'))
        self.assertFalse(self.passes(f'high {exact_max}\nmax {exact_high}\nmemtotal {mem_kib}\n'))
        self.assertFalse(self.passes(f'high {exact_high}\nmemtotal {mem_kib}\n'))
        self.assertFalse(self.passes(f'max {exact_max}\nmemtotal {mem_kib}\n'))
        self.assertFalse(self.passes(f'high {exact_high}\nmax {exact_max}\n'))
        self.assertFalse(self.passes(good + f'high {rounded_high}\n'))
        self.assertFalse(self.passes(''))


class PersonPathChecks(unittest.TestCase):
    """A login at a console or over SSH, and an app the launcher started,
    have the person's `~/.local/bin` first on one PATH (issue #462)."""

    HOME = '/home/crowbar'
    PATH = '/home/crowbar/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/bin:/usr/sbin:/sbin:/bin'
    SYSTEM = '/usr/local/sbin:/usr/local/bin:/usr/bin:/usr/sbin:/sbin:/bin'

    def setUp(self):
        self.checks = {name: (command, ok, bool(as_person))
                       for name, command, ok, *as_person in boot_checks.CHECKS}

    def test_the_persons_path_is_the_launchers(self):
        self.assertEqual(boot_checks.person_path(self.HOME), self.PATH)
        apps = (rootfs.ROOT / 'base/person/src/app_environment.rs').read_text()
        self.assertIn('/.local/bin:' + boot_checks.SYSTEM_PATH + '"', apps)

    def test_a_console_login_and_an_app_share_one_path(self):
        command, ok, as_person = self.checks[
            "a console login and an app the launcher started have the person's ~/.local/bin first on one PATH"]
        self.assertFalse(as_person)
        self.assertIn('su -l "$u"', command)
        self.assertIn('/environ', command)
        good = f'home {self.HOME}\nlogin {self.PATH}\napp {self.PATH}\n'
        self.assertTrue(ok(good))
        for before, after in ((f'login {self.PATH}', f'login {self.SYSTEM}'),
                              (f'app {self.PATH}', 'app '),
                              (f'login {self.PATH}', f'login {self.PATH}:/home/crowbar/.local/bin'),
                              (f'login {self.PATH}', f'login {self.SYSTEM}:/home/crowbar/.local/bin'),
                              (f'home {self.HOME}', 'home /home/alex'),
                              (f'home {self.HOME}', 'home ')):
            self.assertFalse(ok(good.replace(before, after)), after)
        self.assertFalse(ok(good + f'login {self.PATH}\n'))
        self.assertFalse(ok(''))

    def test_a_command_and_a_login_shell_over_ssh_share_the_launchers_path(self):
        command, ok, as_person = self.checks[
            "a command and a login shell over SSH as the person have ~/.local/bin first on the launcher's PATH"]
        self.assertTrue(as_person)
        self.assertIn('bash -l', command)
        good = f'home {self.HOME}\ncommand {self.PATH}\nlogin {self.PATH}\n'
        self.assertTrue(ok(good))
        for before, after in ((f'command {self.PATH}', f'command {self.SYSTEM}'),
                              (f'login {self.PATH}', f'login {self.SYSTEM}'),
                              (f'command {self.PATH}', f'command {self.PATH}:{self.SYSTEM}'),
                              (f'home {self.HOME}', 'home ')):
            self.assertFalse(ok(good.replace(before, after)), after)
        self.assertFalse(ok(''))


class SessionBusChecks(unittest.TestCase):
    """The person's session bus, which the launcher starts."""

    UID = image.PERSON_UID
    ADDRESS = f'unix:path=/run/user/{image.PERSON_UID}/bus'

    def setUp(self):
        self.checks = {name: (command, ok, as_person)
                       for name, command, ok, *as_person in boot_checks.CHECKS}

    def check(self, name):
        command, ok, as_person = self.checks[name]
        return command, ok, bool(as_person)

    def test_the_address_is_the_standard_place_in_the_persons_runtime_directory(self):
        self.assertEqual(boot_checks.BUS_ADDRESS, self.ADDRESS)
        self.assertIn(f'--address={self.ADDRESS}', boot_checks.BUS_COMMAND)

    def test_the_bus_answers_the_person_as_the_launcher_started_it(self):
        _, ok, as_person = self.check("the launcher's session bus answers the person in their runtime directory")
        self.assertFalse(as_person)
        uid = self.UID
        good = '\n'.join([
            'answer 1',
            'ready 1',
            f'directory {uid} 700',
            f'socket {uid} socket',
            f'process {uid} {uid} {uid} {uid}',
            f'parent {boot_checks.LAUNCHER_PROGRAM}',
            'env HOME=/home/crowbar',
            'env LANG=C.UTF-8',
            f'env XDG_RUNTIME_DIR=/run/user/{uid}',
            'env WAYLAND_DISPLAY=wayland-0',
            'env XDG_CURRENT_DESKTOP=CrowbarOS:GNOME',
            f'env DBUS_SESSION_BUS_ADDRESS={self.ADDRESS}',
        ]) + '\n'
        self.assertTrue(ok(good))
        for before, after in (('answer 1', 'answer 0'),
                              ('ready 1', 'ready 0'),
                              ('ready 1\n', ''),
                              (f'directory {uid} 700', f'directory {uid} 755'),
                              (f'socket {uid} socket', 'socket 0 socket'),
                              (f'process {uid} {uid} {uid} {uid}', 'process 0 0 0 0'),
                              (f'parent {boot_checks.LAUNCHER_PROGRAM}', 'parent /usr/bin/runsv'),
                              ('env XDG_CURRENT_DESKTOP=CrowbarOS:GNOME\n', ''),
                              ('XDG_CURRENT_DESKTOP=CrowbarOS:GNOME', 'XDG_CURRENT_DESKTOP=CrowbarOS'),
                              ('env WAYLAND_DISPLAY=wayland-0\n', ''),
                              (f'env DBUS_SESSION_BUS_ADDRESS={self.ADDRESS}\n', '')):
            self.assertFalse(ok(good.replace(before, after)), before)
        self.assertFalse(ok(''))

    def test_a_killed_bus_comes_back_from_the_same_launcher_and_is_logged(self):
        _, ok, _ = self.check('the launcher starts the session bus again after a kill, and logs it')
        good = ('before 700\nafter 812\nanswer 1\nlauncher-before 650\nlauncher-after 650\n'
                'group 0::/crowbar-bus\nlogged 1\n')
        self.assertTrue(ok(good))
        for before, after in (('after 812', 'after 700'), ('after 812', 'after '),
                              ('after 812', 'after 812 813'), ('answer 1', 'answer 0'),
                              ('launcher-after 650', 'launcher-after 900'), ('logged 1', 'logged 0'),
                              ('group 0::/crowbar-bus', 'group 0::/'), ('group 0::/crowbar-bus\n', '')):
            self.assertFalse(ok(good.replace(before, after)), before)

    def test_the_buses_are_in_roots_group_and_what_one_starts_for_a_thread_is_refused(self):
        command, ok, as_person = self.check(
            "the person's buses are in a group root keeps, and the recorder refuses a program one starts for a thread")
        self.assertFalse(as_person)
        group = boot_checks.BUS_CGROUP
        asked = ''.join(f'asked-{name} thread\n' for name in boot_checks.RECORDER_REQUESTS)
        good = ('bus 0::/crowbar-bus\na11y 0::/crowbar-bus\na11y-daemon 0::/crowbar-bus\n'
                f'owner root {group}\nowner root {group}/cgroup.procs\nowner root {group}/cgroup.subtree_control\n'
                f'owner root {group}/cgroup.threads\nwritable 0\n'
                'caller-cgroup 0::/crowbar-lever/threads/t-busask000000\nstarted-cgroup 0::/crowbar-bus\n'
                + asked + 'person-rc 0\nperson-status { "state": "idle" }\n')
        self.assertTrue(ok(good))
        for line in good.splitlines(keepends=True):
            self.assertFalse(ok(good.replace(line, '', 1)), line)
        for name in boot_checks.RECORDER_REQUESTS:
            for reply in ('locked', "{'reply': 'started'}", 'error [Errno 2] No such file or directory'):
                self.assertFalse(ok(good.replace(f'asked-{name} thread', f'asked-{name} {reply}')), name)
        for before, after in (('bus 0::/crowbar-bus\na11y ', 'bus 0::/\na11y '),
                              ('a11y 0::/crowbar-bus', 'a11y 0::/'),
                              ('started-cgroup 0::/crowbar-bus', 'started-cgroup 0::/'),
                              ('caller-cgroup 0::/crowbar-lever/threads/t-busask000000', 'caller-cgroup 0::/'),
                              (f'owner root {group}/cgroup.procs', f'owner crowbar {group}/cgroup.procs'),
                              ('writable 0', 'writable 1'), ('person-rc 0', 'person-rc 5'),
                              ('"idle"', '"recording"')):
            self.assertFalse(ok(good.replace(before, after, 1)), before)
        self.assertFalse(ok(''))
        compile(boot_checks.BUS_ASK_TEXT, 'bus-ask', 'exec')
        self.assertIn('trap bus_ask_clean EXIT', command)

    def test_the_buses_group_is_the_one_the_launcher_makes_and_the_checks_read(self):
        source = (rootfs.ROOT / 'libs/crowbar-ipc/src/cgroup.rs').read_text()
        self.assertIn(f'BUS_CGROUP_DIR: &str = "{boot_checks.BUS_CGROUP}"', source)
        self.assertIn(f'BUS_CGROUP_PATH: &str = "{boot_checks.BUS_GROUP.removeprefix("0::")}"', source)

    def test_a_login_shell_as_the_person_finds_the_bus_and_the_shells_does_not(self):
        command, ok, as_person = self.check(
            "a login shell as the person finds the session bus, and the shell's account's does not")
        self.assertFalse(as_person)
        self.assertIn('su -l "$u"', command)
        self.assertIn('su -l crowbar-shell', command)
        good = (f'login-address {self.ADDRESS}\nlogin-runtime /run/user/{self.UID}\nlogin-answer 1\n'
                'shell-address \nshell-runtime \nshell-answer 0\n')
        self.assertTrue(ok(good))
        self.assertFalse(ok(good.replace('login-answer 1', 'login-answer 0')))
        self.assertFalse(ok(good.replace(f'login-address {self.ADDRESS}', 'login-address ')))
        self.assertFalse(ok(good.replace('shell-address ', f'shell-address {self.ADDRESS}')))
        self.assertFalse(ok(good.replace('shell-runtime ', 'shell-runtime /run/user/1002')))

    def test_a_command_over_ssh_as_the_person_finds_the_bus(self):
        command, ok, as_person = self.check('a command over SSH as the person finds the session bus')
        self.assertTrue(as_person)
        self.assertIn('dbus-send --session', command)
        good = f'address {self.ADDRESS}\nruntime /run/user/{self.UID}\nanswer 1\n'
        self.assertTrue(ok(good))
        self.assertFalse(ok(good.replace('answer 1', 'answer 0')))
        self.assertFalse(ok(good.replace(f'address {self.ADDRESS}', 'address ')))
        self.assertFalse(ok(good.replace(f'runtime /run/user/{self.UID}', 'runtime ')))

    def test_only_the_person_reaches_the_bus(self):
        _, ok, _ = self.check('only the person may connect to their session bus')
        good = 'person 1\nroot 0\nshell 0\ncompositor 0\n'
        self.assertTrue(ok(good))
        for label in ('root', 'shell', 'compositor'):
            self.assertFalse(ok(good.replace(f'{label} 0', f'{label} 1')), label)
        self.assertFalse(ok(good.replace('person 1', 'person 0')))

    def test_the_accessibility_bus_answers_the_person_from_the_launcher_and_apps_are_told_to_offer_trees(self):
        command, ok, as_person = self.check(
            "the launcher's accessibility bus answers the person, and apps are told to offer their trees")
        self.assertFalse(as_person)
        self.assertIn('org.a11y.Bus.GetAddress', command)
        self.assertIn(boot_checks.A11Y_LAUNCHER, command)
        a11y_rs = (rootfs.ROOT / 'base/person/src/app_environment.rs').read_text()
        for entry in boot_checks.A11Y_ENVIRONMENT:
            key, val = entry.split('=', 1)
            self.assertIn(f'("{key}", "{val}")', a11y_rs)
        uid = self.UID
        good = '\n'.join([
            f"address ('unix:path=/run/user/{uid}/at-spi/bus,guid=2754527bdda913bf',)",
            'enabled (<true>,)',
            'person 1', 'root 1', 'shell 0', 'compositor 0',
            f'process {uid} {uid} {uid} {uid}',
            f'parent {boot_checks.LAUNCHER_PROGRAM}',
            'ready 1',
            f'env DBUS_SESSION_BUS_ADDRESS={self.ADDRESS}',
            'env QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1',
            'env ACCESSIBILITY_ENABLED=1',
        ]) + '\n'
        self.assertTrue(ok(good))
        for before, after in (('person 1', 'person 0'), ('shell 0', 'shell 1'), ('compositor 0', 'compositor 1'),
                              ('enabled (<true>,)', 'enabled (<false>,)'),
                              (f'address (\'unix:path=/run/user/{uid}/at-spi/bus', "address ('unix:path=/tmp/x"),
                              (f'process {uid} {uid} {uid} {uid}', 'process 0 0 0 0'),
                              (f'parent {boot_checks.LAUNCHER_PROGRAM}', 'parent /usr/bin/dbus-daemon'),
                              ('ready 1', 'ready 0'),
                              ('env QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1\n', ''),
                              ('env ACCESSIBILITY_ENABLED=1\n', ''),
                              (f'env DBUS_SESSION_BUS_ADDRESS={self.ADDRESS}\n', '')):
            self.assertFalse(ok(good.replace(before, after)), before)
        self.assertFalse(ok(''))

    def test_the_accessibility_bus_answers_again_after_the_session_bus_is_killed(self):
        names = [name for name, *_ in boot_checks.CHECKS]
        again = 'the accessibility bus answers again once the bus under it is started again'
        self.assertEqual(names.index(again),
                         names.index('the launcher starts the session bus again after a kill, and logs it') + 2)
        _, ok, _ = self.check(again)
        good = f"address ('unix:path=/run/user/{self.UID}/at-spi/bus,guid=ab',)\nenabled (<true>,)\nperson 1\nlauncher 900\ngroup 0::/crowbar-bus\n"
        self.assertTrue(ok(good))
        for before, after in (('person 1', 'person 0'), ('launcher 900', 'launcher '), ('0::/crowbar-bus', '0::/'),
                              ('enabled (<true>,)', 'enabled (<false>,)'),
                              (f'/run/user/{self.UID}/at-spi/bus', '/tmp/other')):
            self.assertFalse(ok(good.replace(before, after)), before)

    def test_the_bus_checks_come_after_what_may_use_it_and_the_kill_comes_last(self):
        names = [name for name, *_ in boot_checks.CHECKS]
        bus = [i for i, name in enumerate(names) if 'session bus' in name]
        self.assertEqual(len(bus), 5)
        for before in ('PipeWire and WirePlumber serve a working audio graph for the person',
                       'Viewer handles video and audio MIME defaults and its media runtime loads',
                       "Lever runs as the person, in an app's environment, with its state theirs alone"):
            self.assertLess(names.index(before), bus[0], before)
        self.assertEqual(names[bus[-1]], 'the launcher starts the session bus again after a kill, and logs it')
        self.assertIn('The session bus, process $b, ', self.checks[names[bus[-1]]][0])

    def test_the_image_gives_logins_and_pipewire_the_bus(self):
        script = image_install_scripts()
        self.assertIn('install -D -m 644 "$DESKTOP/crowbar-session.sh" "$R/etc/profile.d/crowbar-session.sh"', script)
        self.assertIn('s/@PERSON_UID@/$PERSON_UID/g', script)
        self.assertIn('Match User %s', script)
        self.assertIn('SetEnv XDG_RUNTIME_DIR=/run/user/%s DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/%s/bus'
                      f' PATH=%s/.local/bin:{boot_checks.SYSTEM_PATH}', script)
        pipewire = (rootfs.HERE / 'desktop/pipewire-run').read_text()
        self.assertIn('DBUS_SESSION_BUS_ADDRESS="unix:path=$BUS"', pipewire)

    def login(self, uid, path=False, **env):
        """What a login shell gets from the profile script, with the person's
        user ID set to `uid`: its runtime directory and bus, or with `path`,
        its PATH, as an exported variable a command it runs would see."""
        text = (rootfs.HERE / 'desktop/crowbar-session.sh').read_text().replace('@PERSON_UID@', str(uid))
        show = ('sh -c \'echo "$PATH"\'' if path
                else 'echo "$XDG_RUNTIME_DIR"; echo "$DBUS_SESSION_BUS_ADDRESS"')
        env = {'PATH': '/usr/bin:/bin', 'HOME': '/home/alex', **env}
        with tempfile.TemporaryDirectory() as tmp:
            script = Path(tmp) / 'crowbar-session.sh'
            script.write_text(text)
            out = subprocess.run(
                ['/usr/bin/env', '-i', *(f'{k}={v}' for k, v in env.items()), '/bin/sh', '-c',
                 f'. {script}; {show}'],
                text=True, capture_output=True, check=True).stdout
        return out.splitlines()

    def test_the_profile_script_puts_the_persons_local_bin_first_once(self):
        me = os.getuid()
        system, person = boot_checks.SYSTEM_PATH, boot_checks.person_path('/home/alex')
        self.assertEqual(self.login(me, path=True, PATH=system), [person])
        self.assertEqual(self.login(me, path=True, PATH=person), [person])
        self.assertEqual(self.login(me, path=True, PATH=f'{system}:/home/alex/.local/bin'),
                         [f'/home/alex/.local/bin:{system}:/home/alex/.local/bin'])
        self.assertEqual(self.login(me + 1, path=True, PATH=system), [system])
        self.assertEqual(self.login(me, path=True, HOME='', PATH=system), [system])

    def test_the_profile_script_gives_the_person_alone_their_runtime_directory_and_bus(self):
        me = os.getuid()
        self.assertEqual(self.login(me), [f'/run/user/{me}', f'unix:path=/run/user/{me}/bus'])
        self.assertEqual(self.login(me + 1), ['', ''])
        self.assertEqual(self.login(me, DBUS_SESSION_BUS_ADDRESS='unix:path=/tmp/mine'),
                         [f'/run/user/{me}', 'unix:path=/tmp/mine'])


class PipeWireRealtime(unittest.TestCase):
    """PipeWire starts with limits that let it take realtime priority
    itself, with no RTKit, and the boot checks see it do so."""
    NAME = 'PipeWire takes realtime priority without RTKit'

    def started(self):
        tmp = Path(self.enterContext(tempfile.TemporaryDirectory()))
        bin_dir = tmp / 'bin'
        bin_dir.mkdir()
        record = tmp / 'argv'
        stubs = {
            'getent': 'echo "alex:x:1003:1003::/home/alex:/bin/bash"',
            'id': 'echo "alex audio"',
            'install': 'true',
            'sleep': 'true',
            'prlimit': f'printf "%s\\n" prlimit "$@" > {shlex.quote(str(record))}',
            'chpst': f'printf "%s\\n" chpst "$@" > {shlex.quote(str(record))}',
        }
        for name, body in stubs.items():
            stub = bin_dir / name
            stub.write_text(f'#!/bin/sh\n{body}\n')
            stub.chmod(0o755)
        run = subprocess.run(['/bin/sh', str(rootfs.HERE / 'desktop/pipewire-run')],
                             env={'PATH': f'{bin_dir}:/usr/bin:/bin'}, text=True, capture_output=True)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        return record.read_text().splitlines()

    def test_pipewire_starts_under_raised_realtime_and_nice_limits(self):
        argv = self.started()
        self.assertEqual(argv[:4], ['prlimit', '--rtprio=95', '--nice=39', '--'])
        self.assertEqual(argv[4:7], ['chpst', '-u', 'alex:alex:audio'])
        self.assertEqual(argv[-1], '/usr/bin/pipewire')

    def test_prlimit_takes_the_options_the_run_script_gives_it(self):
        if not shutil.which('prlimit'):
            self.skipTest('prlimit is not installed')
        run = subprocess.run(['prlimit', '--rtprio=0', '--nice=0', '--', 'sh', '-c', 'echo "$@"', 'sh',
                              '-u', 'alex'], text=True, capture_output=True)
        self.assertEqual((run.returncode, run.stdout), (0, '-u alex\n'), run.stderr)

    GOOD = ('process 700\nthread 700  TS      - pipewire\nthread 700  FF     88 data-loop.0\n'
            'process 760\nthread 760  TS      - pipewire\nthread 760  FF     88 data-loop.0\n'
            'rtkit-errors 0\n')

    def test_the_check_passes_when_both_processes_run_a_realtime_thread_and_rtkit_is_quiet(self):
        self.assertTrue(boot_checks.pipewire_runs_realtime(self.GOOD))

    def test_the_check_fails_otherwise(self):
        for out in (self.GOOD.replace('thread 760  FF     88', 'thread 760  TS      -'),
                    self.GOOD.replace('rtkit-errors 0', 'rtkit-errors 3'),
                    self.GOOD.replace('rtkit-errors 0\n', ''),
                    self.GOOD.split('process 760')[0] + 'rtkit-errors 0\n',
                    ''):
            with self.subTest(out=out):
                self.assertFalse(boot_checks.pipewire_runs_realtime(out))

    def test_the_check_runs_after_the_audio_graph_is_up_and_its_shell_parses(self):
        names = [name for name, *_ in boot_checks.CHECKS]
        audio = names.index('PipeWire and WirePlumber serve a working audio graph for the person')
        self.assertEqual(names.index(self.NAME), audio + 1)
        command = dict((name, command) for name, command, *_ in boot_checks.CHECKS)[self.NAME]
        self.assertEqual(subprocess.run(['sh', '-n', '-c', command]).returncode, 0)


class FulcrumRealtime(unittest.TestCase):
    """Fulcrum's main thread starts under SCHED_RR|SCHED_RESET_ON_FORK at
    priority 10, while its other threads stay on the ordinary or batch policy."""
    NAME = "Fulcrum's main thread runs realtime, and its other threads do not"

    def started(self, group='echo crowbar-recorder:x:990:'):
        tmp = Path(self.enterContext(tempfile.TemporaryDirectory()))
        bin_dir = tmp / 'bin'
        bin_dir.mkdir()
        record = tmp / 'argv'
        stubs = {
            'getent': ('case "$1" in passwd) echo "alex:x:1003:1003::/home/alex:/bin/bash" ;; '
                       f'group) {group} ;; esac'),
            'install': f'echo "$*" >> {shlex.quote(str(record))}.installed',
            'chown': 'true',
            'openvt': f'printf "%s\\n" openvt "$@" > {shlex.quote(str(record))}',
            'chrt': f'printf "%s\\n" chrt "$@" > {shlex.quote(str(record))}',
            'chpst': f'printf "%s\\n" chpst "$@" > {shlex.quote(str(record))}',
        }
        for name, body in stubs.items():
            stub = bin_dir / name
            stub.write_text(f'#!/bin/sh\n{body}\n')
            stub.chmod(0o755)
        wrapper = (
            'test() { if [ "$1" = -S ] && [ "$2" = /run/seatd.sock ]; then return 0; fi; '
            'command test "$@"; }; . "$1"'
        )
        run = subprocess.run(['/bin/sh', '-c', wrapper, 'sh', str(rootfs.HERE / 'desktop/compositor-run')],
                             env={'PATH': f'{bin_dir}:/usr/bin:/bin'}, text=True, capture_output=True)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        self.installed = Path(f'{record}.installed').read_text().splitlines()
        self.said = run.stdout
        return record.read_text().splitlines()

    def test_the_recorders_folder_is_its_groups_or_roots_and_never_the_persons(self):
        self.started()
        self.assertIn('-d -o crowbar-compositor -g crowbar-recorder -m 2750 /run/crowbar-trusted/recorder', self.installed)
        self.started(group='exit 2')
        self.assertIn('-d -o crowbar-compositor -g root -m 2750 /run/crowbar-trusted/recorder', self.installed)
        self.assertIn('nothing can record the screen', self.said)

    def test_fulcrum_starts_under_chrt_after_openvt_and_before_chpst(self):
        argv = self.started()
        self.assertEqual(argv[:7], ['openvt', '-c', '2', '-s', '-f', '-w', '--'])
        self.assertEqual(argv[7:11], ['chrt', '--reset-on-fork', '--rr', '10'])
        self.assertEqual(argv[11:14], ['chpst', '-u', 'crowbar-compositor:crowbar-compositor:_seatd'])

    def test_chrt_takes_the_options_the_run_script_gives_it(self):
        if not shutil.which('chrt'):
            self.skipTest('chrt is not installed')
        run = subprocess.run(['chrt', '--reset-on-fork', '--other', '0', 'sh', '-c', 'echo "$@"', 'sh',
                              '-u', 'crowbar-compositor'], text=True, capture_output=True)
        self.assertEqual((run.returncode, run.stdout), (0, '-u crowbar-compositor\n'), run.stderr)

    GOOD = (
        "process 1669\n"
        "pid 1669's current scheduling policy: SCHED_RR|SCHED_RESET_ON_FORK\n"
        "pid 1669's current scheduling priority: 10\n"
        "pid 1670's current scheduling policy: SCHED_OTHER\n"
        "pid 1670's current scheduling priority: 0\n"
        "pid 1671's current scheduling policy: SCHED_BATCH\n"
        "pid 1671's current scheduling priority: 0\n"
    )

    GOOD_WITH_RUNTIME = (
        "process 1669\n"
        "pid 1669's current scheduling policy: SCHED_RR|SCHED_RESET_ON_FORK\n"
        "pid 1669's current scheduling priority: 10\n"
        "pid 1670's current scheduling policy: SCHED_OTHER\n"
        "pid 1670's current scheduling priority: 0\n"
        "pid 1670's current runtime parameter: 2000000\n"
        "pid 1671's current scheduling policy: SCHED_BATCH\n"
        "pid 1671's current scheduling priority: 0\n"
        "pid 1671's current runtime parameter: 2000000\n"
    )

    def test_the_check_passes_when_only_the_main_thread_is_realtime_with_reset_on_fork(self):
        self.assertTrue(boot_checks.fulcrum_runs_realtime(self.GOOD))
        self.assertTrue(boot_checks.fulcrum_runs_realtime(self.GOOD_WITH_RUNTIME))

    def test_the_check_fails_otherwise(self):
        main_only = "\n".join(self.GOOD.splitlines()[:3]) + "\n"
        for out in (
            self.GOOD.replace('SCHED_RR|SCHED_RESET_ON_FORK', 'SCHED_OTHER')
                     .replace('priority: 10', 'priority: 0'),
            self.GOOD.replace('SCHED_RR|SCHED_RESET_ON_FORK', 'SCHED_RR'),
            self.GOOD.replace('SCHED_RR|SCHED_RESET_ON_FORK', 'SCHED_FIFO|SCHED_RESET_ON_FORK'),
            self.GOOD.replace('priority: 10', 'priority: 20'),
            self.GOOD.replace("pid 1670's current scheduling policy: SCHED_OTHER\n"
                              "pid 1670's current scheduling priority: 0",
                              "pid 1670's current scheduling policy: SCHED_RR\n"
                              "pid 1670's current scheduling priority: 10"),
            self.GOOD.replace("pid 1670's current scheduling policy: SCHED_OTHER",
                              "pid 1670's current scheduling policy: SCHED_IDLE"),
            self.GOOD.replace("pid 1670's current scheduling priority: 0",
                              "pid 1670's current scheduling priority: 1"),
            main_only,
            self.GOOD.replace('process 1669', 'process 1668'),
            self.GOOD.replace('process 1669', 'process '),
            self.GOOD.replace('process 1669', 'process 1669 1700'),
            self.GOOD.removeprefix('process 1669\n'),
            self.GOOD + "pid 1670's current scheduling policy: SCHED_OTHER\n",
            self.GOOD.replace("pid 1671's current scheduling priority: 0\n", ''),
            self.GOOD + "chrt: failed to get pid 1672's policy: No such process\n",
            '',
        ):
            with self.subTest(out=out):
                self.assertFalse(boot_checks.fulcrum_runs_realtime(out))

    def test_the_check_runs_after_compositor_restart_and_checks_threads_via_chrt(self):
        names = [name for name, *_ in boot_checks.CHECKS]
        pos = names.index(self.NAME)
        self.assertGreater(pos, names.index("the compositor's service restarts"))
        self.assertGreater(pos, names.index("the desktop's services stay up"))
        command = dict((name, command) for name, command, *_ in boot_checks.CHECKS)[self.NAME]
        tmp = Path(self.enterContext(tempfile.TemporaryDirectory()))
        bin_dir = tmp / 'bin'
        bin_dir.mkdir()
        pgrep_args = tmp / 'pgrep_args'
        chrt_args = tmp / 'chrt_args'
        (bin_dir / 'pgrep').write_text(
            f'#!/bin/sh\nprintf "%s\\n" "$@" > {shlex.quote(str(pgrep_args))}\nprintf "%s" "$STUB_PIDS"\n'
        )
        (bin_dir / 'pgrep').chmod(0o755)
        chrt_body = "\n".join(self.GOOD.splitlines()[1:])
        (bin_dir / 'chrt').write_text(
            f'#!/bin/sh\nprintf "%s\\n" "$@" > {shlex.quote(str(chrt_args))}\ncat <<\'EOF\'\n{chrt_body}\nEOF\n'
        )
        (bin_dir / 'chrt').chmod(0o755)
        env = {'PATH': f'{bin_dir}:/usr/bin:/bin', 'STUB_PIDS': '1669\n'}
        run = subprocess.run(['/bin/sh', '-c', command], env=env, text=True, capture_output=True)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(pgrep_args.read_text().splitlines(), ['-u', 'crowbar-compositor'])
        self.assertEqual(chrt_args.read_text().splitlines(), ['-a', '-p', '1669'])
        self.assertTrue(boot_checks.fulcrum_runs_realtime(run.stdout))
        for bad_pids in ('', '1669\n1700\n'):
            with self.subTest(bad_pids=bad_pids):
                chrt_args.unlink(missing_ok=True)
                bad = subprocess.run(['/bin/sh', '-c', command],
                                     env={**env, 'STUB_PIDS': bad_pids}, text=True, capture_output=True)
                self.assertEqual(bad.returncode, 0, bad.stderr)
                self.assertFalse(chrt_args.exists())
                self.assertFalse(boot_checks.fulcrum_runs_realtime(bad.stdout))


class DesktopOomProtection(unittest.TestCase):
    """Fulcrum and the shell lower oom_score_adj to -900 as root before
    dropping privileges, while Lever and the launcher service stay at 0."""
    NAME = "the kernel's OOM killer spares Fulcrum and the shell"
    GOOD = "compositor -900\nshell -900\nlever 0\nlauncher 0\n"

    def run_script_recording_oom(self, script_name, exec_stub_name):
        tmp = Path(self.enterContext(tempfile.TemporaryDirectory()))
        bin_dir = tmp / 'bin'
        bin_dir.mkdir()
        oom_file = tmp / 'oom_score_adj'
        oom_file.write_text('0\n')
        seen_at_exec = tmp / 'seen'
        text = (rootfs.HERE / 'desktop' / script_name).read_text()
        self.assertIn('/proc/self/oom_score_adj', text)
        write_lines = [line.strip() for line in text.splitlines() if '/proc/self/oom_score_adj' in line]
        self.assertEqual(len(write_lines), 1)
        self.assertFalse(write_lines[0].startswith('('))
        patched = tmp / script_name
        patched.write_text(text.replace('/proc/self/oom_score_adj', str(oom_file)))
        capture_cmd = f'cat {shlex.quote(str(oom_file))} > {shlex.quote(str(seen_at_exec))}'
        stubs = {
            'getent': 'echo "alex:x:1003:1003::/home/alex:/bin/bash"',
            'install': 'true',
            'chown': 'true',
            'openvt': capture_cmd if exec_stub_name == 'openvt' else 'true',
            'chrt': 'true',
            'chpst': capture_cmd if exec_stub_name == 'chpst' else 'true',
        }
        for name, body in stubs.items():
            stub = bin_dir / name
            stub.write_text(f'#!/bin/sh\n{body}\n')
            stub.chmod(0o755)
        wrapper = (
            'test() { if [ "$1" = -S ] && [ "$2" = /run/seatd.sock ]; then return 0; fi; '
            'command test "$@"; }; . "$1"'
        )
        run = subprocess.run(['/bin/sh', '-c', wrapper, 'sh', str(patched)],
                             env={'PATH': f'{bin_dir}:/usr/bin:/bin'}, text=True, capture_output=True)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        return seen_at_exec.read_text()

    def test_compositor_and_shell_write_oom_score_adj_before_dropping_privileges(self):
        self.assertEqual(self.run_script_recording_oom('compositor-run', 'openvt'), '-900\n')
        self.assertEqual(self.run_script_recording_oom('shell-run', 'chpst'), '-900\n')

    def test_launcher_and_lever_leave_oom_score_adj_untouched(self):
        for name in ('launcher-run', 'lever-run'):
            with self.subTest(script=name):
                self.assertNotIn('oom_score_adj', (rootfs.HERE / 'desktop' / name).read_text())

    def test_the_check_passes_when_only_fulcrum_and_shell_are_protected(self):
        self.assertTrue(boot_checks.desktop_oom_scores(self.GOOD))

    def test_the_check_fails_otherwise(self):
        for out in (
            self.GOOD.replace('compositor -900', 'compositor 0'),
            self.GOOD.replace('compositor -900', 'compositor -1000'),
            self.GOOD.replace('compositor -900', 'compositor bad-pid()'),
            self.GOOD.replace('compositor -900', 'compositor '),
            self.GOOD.replace('shell -900', 'shell 0'),
            self.GOOD.replace('shell -900', 'shell -1000'),
            self.GOOD.replace('lever 0', 'lever -900'),
            self.GOOD.replace('lever 0', 'lever 100'),
            self.GOOD.replace('launcher 0', 'launcher -900'),
            self.GOOD.replace('launcher 0', 'launcher '),
            self.GOOD.removeprefix('compositor -900\n'),
            self.GOOD.replace('shell -900\n', ''),
            self.GOOD.replace('lever 0\n', ''),
            self.GOOD.replace('launcher 0\n', ''),
            self.GOOD + 'compositor -900\n',
            self.GOOD + 'extra 0\n',
            '',
        ):
            with self.subTest(out=out):
                self.assertFalse(boot_checks.desktop_oom_scores(out))

    def test_the_check_runs_after_compositor_restart_and_reads_each_services_oom_score_adj(self):
        names = [name for name, *_ in boot_checks.CHECKS]
        pos = names.index(self.NAME)
        self.assertGreater(pos, names.index("the compositor's service restarts"))
        self.assertGreater(pos, names.index("the desktop's services stay up"))
        command = dict((name, command) for name, command, *_ in boot_checks.CHECKS)[self.NAME]
        self.assertEqual(subprocess.run(['sh', '-n', '-c', command]).returncode, 0)

        tmp = Path(self.enterContext(tempfile.TemporaryDirectory()))
        bin_dir = tmp / 'bin'
        bin_dir.mkdir()
        proc_dir = tmp / 'proc'
        for pid, score in (('1669', '-900'), ('2001', '-900'), ('2002', '0'), ('2003', '0')):
            (proc_dir / pid).mkdir(parents=True)
            (proc_dir / pid / 'oom_score_adj').write_text(f'{score}\n')
        pgrep_args = tmp / 'pgrep_args'
        sv_args = tmp / 'sv_args'
        (bin_dir / 'pgrep').write_text(
            f'#!/bin/sh\nprintf "%s\\n" "$@" > {shlex.quote(str(pgrep_args))}\nprintf "%s" "$STUB_COMP_PIDS"\n'
        )
        (bin_dir / 'pgrep').chmod(0o755)
        (bin_dir / 'sv').write_text(
            '#!/bin/sh\n'
            f'printf "%s %s\\n" "$1" "$2" >> {shlex.quote(str(sv_args))}\n'
            'case "$2" in\n'
            '  /var/service/crowbar-shell) printf "%s\\n" "$STUB_SHELL_SV" ;;\n'
            '  /var/service/crowbar-lever) echo "run: /var/service/crowbar-lever: (pid 2002) 12s" ;;\n'
            '  /var/service/crowbar-launcher) echo "run: /var/service/crowbar-launcher: (pid 2003) 12s" ;;\n'
            'esac\n'
        )
        (bin_dir / 'sv').chmod(0o755)
        patched_cmd = command.replace('/proc/', f'{proc_dir}/')
        env = {
            'PATH': f'{bin_dir}:/usr/bin:/bin',
            'STUB_COMP_PIDS': '1669\n',
            'STUB_SHELL_SV': 'run: /var/service/crowbar-shell: (pid 2001) 12s',
        }
        run = subprocess.run(['/bin/sh', '-c', patched_cmd], env=env, text=True, capture_output=True)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(pgrep_args.read_text().splitlines(), ['-x', 'crowbar-composi'])
        self.assertEqual(sv_args.read_text().splitlines(), [
            'status /var/service/crowbar-shell',
            'status /var/service/crowbar-lever',
            'status /var/service/crowbar-launcher',
        ])
        self.assertTrue(boot_checks.desktop_oom_scores(run.stdout))

        for bad_env in (
            {**env, 'STUB_COMP_PIDS': ''},
            {**env, 'STUB_COMP_PIDS': '1669\n1700\n'},
            {**env, 'STUB_SHELL_SV': 'down: /var/service/crowbar-shell: 0s, normally up'},
        ):
            with self.subTest(bad_env=bad_env):
                bad = subprocess.run(['/bin/sh', '-c', patched_cmd], env=bad_env, text=True, capture_output=True)
                self.assertEqual(bad.returncode, 0, bad.stderr)
                self.assertFalse(boot_checks.desktop_oom_scores(bad.stdout))


class PersonEntriesCheck(unittest.TestCase):
    """The launcher gives the shell the person's own launcher entries and
    their icons."""

    NAME = "the launcher service gives the shell an entry in the person's home, with its icon, and no one else"
    GOOD = ("shell-entry 1 /home/crowbar/.local/share/applications/crowbar-check.desktop\n"
            "shell-icon 48 9216 ff0000ff\n"
            "root refused Only the shell may make a request\n"
            "person error [Errno 13] Permission denied\n"
            "gone-entry 0\n")

    def setUp(self):
        self.checks = {name: (command, ok, as_person)
                       for name, command, ok, *as_person in boot_checks.CHECKS}

    def test_it_runs_as_root_writes_as_the_person_and_asks_as_the_shell(self):
        command, _, as_person = self.checks[self.NAME]
        self.assertEqual(as_person, [])
        self.assertIn('chpst -u "$u" sh -c', command)
        self.assertIn("entries crowbar-shell", command)
        self.assertIn('chpst -u "$u" rm -f "$a/crowbar-check.desktop"', command)
        self.assertLess(command.index("rm -f"), command.index("gone-entry"))

    def test_an_entry_listed_with_its_icon_and_refused_to_others_passes(self):
        self.assertTrue(self.checks[self.NAME][1](self.GOOD))

    def test_anything_less_fails(self):
        ok = self.checks[self.NAME][1]
        for old, new in [
            ("shell-entry 1 ", "shell-entry 0 "),
            ("/home/crowbar/.local/share/applications/", "/home/crowbar/elsewhere/"),
            ("shell-icon 48 9216 ff0000ff", "shell-icon 0 0 "),
            ("ff0000ff", "00000000"),
            ("root refused Only the shell may make a request", "root entry 1 /x"),
            ("person error [Errno 13] Permission denied", "person entry 1 /x"),
            ("gone-entry 0", "gone-entry 1"),
            ("shell-entry 1 /home/crowbar/.local/share/applications/crowbar-check.desktop\n", ""),
        ]:
            self.assertFalse(ok(self.GOOD.replace(old, new)), new)
        self.assertFalse(ok("shell-error [Errno 2] No such file or directory\n"))
        self.assertFalse(ok(""))

    def test_the_guests_question_reads_a_reply_as_the_check_expects(self):
        """The guest's Python, run here against a stand-in for the launcher."""
        import base64
        import socket
        import threading
        with tempfile.TemporaryDirectory(dir="/tmp") as folder:
            path = os.path.join(folder, "socket")
            server = socket.socket(socket.AF_UNIX)
            server.bind(path)
            server.listen(2)
            server.settimeout(30)
            red = bytes([255, 0, 0, 255]) * (48 * 48)
            replies = [
                {"ok": True, "omitted": 0, "icons": {"crowbar-check": {
                    "width": 48, "height": 48, "rgba": base64.b64encode(red).decode()}},
                 "entries": [{"id": "crowbar-check.desktop", "path": "/home/x/.local/share/applications/"
                              "crowbar-check.desktop", "text": "", "available": True}]},
                {"ok": False, "error": "Only the shell may make a request"},
            ]
            asked = []

            def serve():
                for n, reply in enumerate(replies):
                    connection, _ = server.accept()
                    with connection:
                        # Only read request for shell (n == 0); non-shell peers are refused immediately before recv.
                        if n == 0:
                            asked.append(connection.recv(4096))
                        connection.sendall(json.dumps(reply).encode() + b"\n")

            def run():
                return subprocess.run(
                    ["python3", "-c", boot_checks.ENTRIES_ASK, path, boot_checks.CHECK_ENTRY, "crowbar-check"],
                    capture_output=True, text=True, timeout=30).stdout

            thread = threading.Thread(target=serve)
            thread.start()
            self.assertEqual(run(), "entry 1 /home/x/.local/share/applications/crowbar-check.desktop\n"
                                    "icon 48 9216 ff0000ff\n")
            self.assertEqual(run(), "refused Only the shell may make a request\n")
            thread.join()
            server.close()
        self.assertEqual(asked, [b'{"op":"launcher_entries"}\n'])


class PortalChecks(unittest.TestCase):
    """The portal, its GTK backend, and ours."""

    UID = image.PERSON_UID
    FILE_CHOOSER = "the portal offers apps a file picker from CrowbarOS, as the person, and only the portals Base serves"
    APPEARANCE = "the portal reports the saved appearance, dark or light, and tells apps when it changes"

    def setUp(self):
        self.checks = {name: (command, ok, as_person)
                       for name, command, ok, *as_person in boot_checks.CHECKS}

    def good_appearance(self):
        return '\n'.join([
            'had 0', 'initial 1', 'dark 1', 'light 2', 'restored 1', 'signals 2 1 ',
            'namespaces org.freedesktop.appearance org.gnome.desktop.interface ',
            'gtk-keys font-name monospace-font-name text-scaling-factor ',
            f'backend {self.UID} {boot_checks.BUS_ADDRESS}', 'desktop CrowbarOS:GNOME',
        ]) + '\n'

    def test_both_run_as_the_person_and_before_the_bus_is_killed(self):
        names = [name for name, *_ in boot_checks.CHECKS]
        kill = names.index('the launcher starts the session bus again after a kill, and logs it')
        for name in (self.FILE_CHOOSER, self.APPEARANCE):
            command, _, as_person = self.checks[name]
            self.assertEqual(as_person, ['person'], name)
            self.assertLess(names.index(name), kill, name)
            self.assertNotIn('session bus', name)
        # Ensure GTK backend is started before Settings is queried so portals.conf blocking is exercised.
        self.assertLess(names.index(self.FILE_CHOOSER), names.index(self.APPEARANCE))
        command = self.checks[self.APPEARANCE][0]
        self.assertIn('org.freedesktop.portal.Settings.ReadOne string:org.freedesktop.appearance '
                      'string:color-scheme', command)
        self.assertIn("member='SettingChanged'", command)
        # Create ~/.config/crowbaros before starting dbus-monitor when no appearance file exists yet.
        self.assertLess(command.index('mkdir -p "$d"; dbus-monitor'), command.index('save nullkeel-dark'))

    def test_the_schemes_apps_are_told_of(self):
        self.assertEqual(boot_checks.changes(['1', '1', '2', '1']), ['2', '1'])
        self.assertEqual(boot_checks.changes(['2', '1', '2', '2']), ['1', '2'])
        self.assertEqual(boot_checks.changes(['1']), [])

    def test_the_portal_follows_the_saved_appearance(self):
        ok = self.checks[self.APPEARANCE][1]
        good = self.good_appearance()
        self.assertTrue(ok(good))
        self.assertTrue(ok(good.replace('had 0', 'had 1').replace('initial 1', 'initial 2')
                           .replace('restored 1', 'restored 2').replace('signals 2 1', 'signals 1 2')))
        for before, after in (('dark 1', 'dark 2'), ('light 2', 'light 1'), ('light 2', 'light Error'),
                              ('restored 1', 'restored 2'), ('initial 1', 'initial 0'),
                              ('initial 1', 'initial org.freedesktop.portal.Error.NotFound'),
                              # Unsaved appearance must default to dark (had 0).
                              ('initial 1', 'initial 2'),
                              ('signals 2 1', 'signals 2'), ('signals 2 1', 'signals 2 2 1'),
                              ('signals 2 1', 'signals '),
                              ('namespaces org.freedesktop.appearance org.gnome.desktop.interface',
                               'namespaces org.freedesktop.appearance'),
                              ('namespaces org.freedesktop.appearance org.gnome.desktop.interface',
                               'namespaces org.freedesktop.appearance org.gnome.desktop.interface '
                               'org.gnome.desktop.wm.preferences'),
                              ('namespaces org.freedesktop.appearance org.gnome.desktop.interface', 'namespaces '),
                              ('text-scaling-factor', 'gtk-theme text-scaling-factor'),
                              ('gtk-keys font-name ', 'gtk-keys '), (' monospace-font-name', ''),
                              (' text-scaling-factor', ''),
                              (f'backend {self.UID}', 'backend 0'),
                              (boot_checks.BUS_ADDRESS, 'unix:path=/tmp/other'),
                              ('desktop CrowbarOS:GNOME', 'desktop GNOME'),
                              ('desktop CrowbarOS:GNOME', 'desktop CrowbarOS')):
            self.assertFalse(ok(good.replace(before, after)), (before, after))
        self.assertFalse(ok(''))

    def test_the_portal_s_keys_are_read_without_their_values(self):
        reply = """\
            method return time=1 sender=:1.9 -> destination=:1.8 serial=7 reply_serial=2
               array [
                  dict entry(
                     string "org.gnome.desktop.interface"
                     array [
                        dict entry(
                           string "text-scaling-factor"
                           variant                         double 1
                        )
                        dict entry(
                           string "font-name"
                           variant                         string "Manrope, 11"
                        )
                        dict entry(
                           string "monospace-font-name"
                           variant                         string "IBM Plex Mono, 11"
                        )
                     ]
                  )
               ]
            """
        keys = subprocess.run(['sh', '-c', boot_checks.PORTAL_KEYS_IN_REPLY], input=reply,
                              capture_output=True, text=True, check=True).stdout
        self.assertEqual(keys.split(), boot_checks.PORTAL_GTK_KEYS)

    def guest_reads_of(self, settings):
        types = {int: 'uint32 {}', float: 'double {:g}', str: 'string "{}"'}
        replies = {}
        for asked in ('', boot_checks.PORTAL_GTK_SETTINGS):
            lines = ['method return time=1 sender=:1.9 -> destination=:1.8 serial=7 reply_serial=2', '   array [']
            for namespace, keys in settings.items():
                if asked in ('', namespace):
                    lines += ['      dict entry(', f'         string "{namespace}"', '         array [']
                    for key, value in keys.items():
                        lines += ['            dict entry(', f'               string "{key}"',
                                  f'               variant {" " * 24}{types[type(value)].format(value)}',
                                  '            )']
                    lines += ['         ]', '      )']
            replies[asked] = '\n'.join([*lines, '   ]'])
        call = f'6 --session --print-reply {boot_checks.PORTAL} org.freedesktop.portal.Settings.ReadAll array:string:'
        answers = ''.join(f"{shlex.quote(call + asked)}) printf '%s\\n' {shlex.quote(reply)};;\n"
                          for asked, reply in replies.items())
        with tempfile.TemporaryDirectory() as tmp:
            stub = Path(tmp) / 'dbus-send'
            stub.write_text(f'#!/bin/sh\ncase "$# $*" in\n{answers}*) echo "unexpected call: $*" >&2; exit 1;;\nesac\n')
            stub.chmod(0o755)
            read = subprocess.run(['sh', '-c', boot_checks.PORTAL_SETTINGS_IN_GUEST], capture_output=True, text=True,
                                  check=True, env={**os.environ, 'PATH': f'{tmp}:{os.environ["PATH"]}'})
        self.assertEqual(read.stderr, '')
        return read.stdout

    def test_the_boot_check_accepts_the_settings_the_portal_serves_and_no_others(self):
        command, ok, _ = self.checks[self.APPEARANCE]
        self.assertIn(boot_checks.PORTAL_SETTINGS_IN_GUEST, command)
        served = json.loads((rootfs.HERE / 'checks/portal_settings.json').read_text())
        appearance, gtk = boot_checks.PORTAL_APPEARANCE_SETTINGS, boot_checks.PORTAL_GTK_SETTINGS
        rest = ''.join(line for line in self.good_appearance().splitlines(keepends=True)
                       if not line.startswith(('namespaces ', 'gtk-keys ')))

        def accepted(settings):
            return ok(rest + self.guest_reads_of(settings))

        self.assertTrue(accepted(served), self.guest_reads_of(served))
        self.assertTrue(accepted({space: dict(reversed(keys.items())) for space, keys in reversed(served.items())}))
        refused = {
            'the appearance alone': {appearance: served[appearance]},
            'the text scaling factor without the fonts': {
                **served, gtk: {'text-scaling-factor': served[gtk]['text-scaling-factor']}},
            'a GTK theme': {**served, gtk: {**served[gtk], 'gtk-theme': 'Adwaita'}},
            'a third namespace': {**served, 'org.gnome.desktop.wm.preferences': {'button-layout': ':close'}},
            "GTK's backend in place of ours": {
                appearance: {'color-scheme': 0},
                gtk: {**served[gtk], 'cursor-theme': 'Adwaita', 'gtk-theme': 'Adwaita', 'icon-theme': 'Adwaita'},
                'org.gnome.desktop.a11y.interface': {'high-contrast': 0}},
            'nothing': {},
            **{f'no {space}': {other: keys for other, keys in served.items() if other != space} for space in served},
            **{f'no {key}': {**served, gtk: {other: value for other, value in served[gtk].items() if other != key}}
               for key in served[gtk]},
        }
        for name, settings in refused.items():
            with self.subTest(name):
                self.assertFalse(accepted(settings), self.guest_reads_of(settings))

    def test_a_service_s_bus_is_read_without_the_id_the_bus_adds(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = subprocess.run(
                ['env', '-i', 'PATH=/usr/bin:/bin', f'HOME={tmp}',
                 f'DBUS_SESSION_BUS_ADDRESS={boot_checks.BUS_ADDRESS},guid=05a60d1f', 'sh', '-c',
                 boot_checks.PORTAL_IN_GUEST + 'sleep 7.0314 & proc "sleep 7.0314"; kill $!'],
                text=True, capture_output=True, check=True).stdout
        self.assertEqual(out.split(), [str(os.getuid()), boot_checks.BUS_ADDRESS])

    def test_the_portal_offers_a_file_chooser_from_crowbar(self):
        ok = self.checks[self.FILE_CHOOSER][1]
        good = ('chooser org.freedesktop.impl.portal.FileChooser \n'
                'gtk org.freedesktop.DBus.Introspectable org.freedesktop.impl.portal.FileChooser '
                'org.freedesktop.impl.portal.Settings \n'
                'portal org.freedesktop.portal.FileChooser org.freedesktop.portal.OpenURI '
                'org.freedesktop.portal.Settings org.freedesktop.portal.Trash \n'
                f'gtk-process {self.UID} {boot_checks.BUS_ADDRESS}\n')
        self.assertTrue(ok(good))
        for before, after in (('org.freedesktop.portal.FileChooser ', ''),
                              ('org.freedesktop.portal.Settings ', ''),
                              ('org.freedesktop.portal.OpenURI ', ''),
                              ('chooser org.freedesktop.impl.portal.FileChooser ', 'chooser '),
                              ('gtk org.freedesktop.DBus.Introspectable org.freedesktop.impl.portal.FileChooser ', 'gtk '),
                              (f'gtk-process {self.UID}', 'gtk-process 0'),
                              (f'gtk-process {self.UID} {boot_checks.BUS_ADDRESS}', 'gtk-process ')):
            self.assertFalse(ok(good.replace(before, after)), before)
        for name in ('Print', 'Notification', 'Inhibit', 'Account', 'Email', 'DynamicLauncher'):
            offered = good.replace('org.freedesktop.portal.Trash', f'org.freedesktop.portal.{name}')
            self.assertFalse(ok(offered), name)

    def test_the_check_saves_through_the_persons_appearance_action(self):
        with tempfile.TemporaryDirectory() as home:
            output = subprocess.check_output(
                ['env', '-i', 'PATH=/usr/bin:/bin', f'HOME={home}', 'sh', '-ec',
                 boot_checks.PORTAL_IN_GUEST + 'crowbar() { echo "$@" > "$HOME/args"; }; save nullkeel-light'])
            self.assertEqual(output, b'')
            self.assertEqual((Path(home) / 'args').read_text().split(),
                             ['appearance', 'set', '--theme', 'nullkeel-light', '--wallpaper',
                              'signal-feather.png', '--reduced-motion', 'true'])

    def test_the_portal_check_restores_the_revision_and_generated_files_on_exit(self):
        for initial in [False, True]:
            with self.subTest(initial=initial), tempfile.TemporaryDirectory() as home:
                config = Path(home) / '.config'
                folder = config / 'crowbaros'
                folder.mkdir(parents=True)
                active = folder / 'appearance/active.json'
                (folder / 'input.json').write_bytes(b'unrelated')
                if initial:
                    active.parent.mkdir(mode=0o700)
                    active.write_bytes(b'original')
                    (active.parent / 'revision-old.json').write_bytes(b'preferences')
                    (active.parent / 'wallpaper-old.rgba').write_bytes(b'pixels')
                    (folder / 'appearance.lock').touch()
                    (config / 'foot').mkdir()
                    (config / 'foot/foot.ini').write_bytes(b'foot')
                before = {p.relative_to(config): p.read_bytes() for p in config.rglob('*') if p.is_file()}
                script = (f'backup_appearance; test "$had" = {int(initial)}; '
                          'mkdir -p "$d/appearance" "$HOME/.config/foot"; touch "$d/appearance.lock"; '
                          'echo changed > "$d/appearance/active.json"; echo new > "$d/appearance/revision-new.json"; '
                          'echo new > "$d/appearance/wallpaper-new.rgba"; '
                          'echo new > "$d/ghostty.conf"; echo new > "$HOME/.config/foot/foot.ini"; '
                          'rm -f "$d/appearance/wallpaper-old.rgba"; exit 17')
                result = subprocess.run(['env', '-i', 'PATH=/usr/bin:/bin', f'HOME={home}', 'sh', '-ec',
                                         boot_checks.PORTAL_IN_GUEST + script])
                self.assertEqual(result.returncode, 17)
                self.assertEqual({p.relative_to(config): p.read_bytes() for p in config.rglob('*') if p.is_file()},
                                 before)
                self.assertEqual(active.parent.exists(), initial)

    def test_the_image_carries_the_portal_its_backends_and_the_portals_file(self):
        packages = rootfs.CFG['packages']
        self.assertIn('xdg-desktop-portal', packages)
        self.assertIn('xdg-desktop-portal-gtk', packages)
        self.assertEqual(image.binaries()['crowbar-portal'], image.TARGET / 'release/crowbar-portal')
        self.assertEqual(image.PROGRAMS['crowbar-portal'], 'base/portal')
        script = image_install_scripts()
        for source, target in (
                ('crowbaros-portals.conf', '/usr/share/xdg-desktop-portal/crowbaros-portals.conf'),
                ('crowbar.portal', '/usr/share/xdg-desktop-portal/portals/crowbar.portal'),
                ('org.freedesktop.impl.portal.desktop.crowbar.service',
                 '/usr/share/dbus-1/services/org.freedesktop.impl.portal.desktop.crowbar.service')):
            self.assertIn(f'"$DESKTOP/{source}"', script)
            self.assertIn(f'"$R{target}"', script)

    def ini(self, name):
        """A desktop file's keys, by section, without its comments."""
        sections, section = {}, None
        for line in (rootfs.HERE / 'desktop' / name).read_text().splitlines():
            if not line.strip() or line.startswith('#'):
                continue
            if line.startswith('['):
                section = sections.setdefault(line.strip('[]'), {})
            else:
                key, _, value = line.partition('=')
                section[key] = value
        return sections

    def test_settings_and_file_pickers_come_from_our_backend(self):
        # default=none stops GTK fallback answering Settings; AppChooser=gtk enables OpenURI while blocking other portals (portals.conf(5)).
        self.assertEqual(self.ini('crowbaros-portals.conf')['preferred'], {
            'default': 'none',
            'org.freedesktop.impl.portal.Settings': 'crowbar',
            'org.freedesktop.impl.portal.FileChooser': 'crowbar',
            'org.freedesktop.impl.portal.AppChooser': 'gtk',
        })
        name = 'org.freedesktop.impl.portal.desktop.crowbar'
        self.assertEqual(self.ini('crowbar.portal'), {'portal': {
            'DBusName': name, 'Interfaces': 'org.freedesktop.impl.portal.Settings;org.freedesktop.impl.portal.FileChooser;'}})
        self.assertEqual(self.ini(f'{name}.service'), {'D-BUS Service': {
            'Name': name, 'Exec': '/usr/local/bin/crowbar-portal'}})
        self.assertIn('crowbar-portal', image.PROGRAMS)
        environment = (rootfs.ROOT / 'base/person/src/app_environment.rs').read_text()
        self.assertIn(f'DESKTOP_NAMES: &str = "{boot_checks.DESKTOP_NAMES}"', environment)
        self.assertIn('("XDG_CURRENT_DESKTOP", DESKTOP_NAMES', environment)
class KeyringChecks(unittest.TestCase):
    """The person's keyring, which the unlock helper unlocks."""

    NAMES = [
        'before any unlock, the person has no keyring and an app reads no secret',
        "the unlock helper makes the person's keyring with their password, and a stored secret reads back",
        'a keyring daemon started again is locked until the unlock helper unlocks it, with no prompt',
        "a login password that is not the keyring's unlocks the desktop, and the keyring stays locked",
        "passwd gives the keyring the person's new password, and locking the desktop leaves it unlocked",
        "the person's password is in no process's arguments and no log",
    ]

    def setUp(self):
        self.checks = {name: (command, ok) for name, command, ok, *_ in boot_checks.CHECKS}

    def ok(self, index):
        return self.checks[self.NAMES[index]][1]

    def assert_each_line_counts(self, ok, good, changes):
        self.assertTrue(ok(good))
        for before, after in changes:
            self.assertFalse(ok(good.replace(before, after)), before)
        self.assertFalse(ok(''))

    def test_the_keyring_checks_run_in_order_after_the_bus_answers_and_before_its_kill(self):
        names = [name for name, *_ in boot_checks.CHECKS]
        at = [names.index(name) for name in self.NAMES]
        self.assertEqual(at, list(range(at[0], at[0] + len(self.NAMES))))
        self.assertLess(names.index('only the person may connect to their session bus'), at[0])
        self.assertLess(at[-1], names.index('the launcher starts the session bus again after a kill, and logs it'))
        for name, command, *_ in boot_checks.CHECKS[:at[0]]:
            self.assertNotIn('crowbar-unlock/socket', command, name)
        for name, step in zip(self.NAMES, ('before', 'unlock', 'restart', 'differ', 'passwd', 'hidden')):
            self.assertTrue(self.checks[name][0].endswith(f'\nstep_{step}\n'), name)
            self.assertIn(f'step_{step}() {{', boot_checks.KEYRING_CHECK)

    def test_before_an_unlock_there_is_no_keyring_and_no_secret(self):
        self.assert_each_line_counts(self.ok(0), 'lookup 1\nsecret \nkeyrings 0\nunlocks 0\n', [
            ('lookup 1', 'lookup 0'), ('secret ', f'secret {boot_checks.KEYRING_SECRET}'),
            ('keyrings 0', 'keyrings 1'), ('unlocks 0', 'unlocks 1')])

    def test_the_unlock_makes_the_keyring_and_a_secret_reads_back(self):
        uid, name = image.PERSON_UID, image.LAB_ACCOUNT['name']
        good = (f'password 0\nreply {{"ok":true}}\nkeyring KEYRING unlocked\nlocked false\nstore 0\n'
                f'lookup {boot_checks.KEYRING_SECRET}\nfile {name} 600\ndaemon-uid {uid}\n'
                f'daemon {boot_checks.KEYRING_DAEMON} \n')
        self.assert_each_line_counts(self.ok(1), good, [
            ('reply {"ok":true}', 'reply {"ok":false,"error":"Wrong password"}'),
            ('KEYRING unlocked', "KEYRING stayed locked: its password is not the login's"),
            ('locked false', 'locked true'), ('store 0', 'store 1'),
            (f'lookup {boot_checks.KEYRING_SECRET}', 'lookup '), (f'file {name} 600', f'file {name} 644'),
            (f'daemon-uid {uid}', 'daemon-uid 0'),
            ('--components=secrets ', '--components=secrets crowbar ')])

    def test_a_restarted_daemon_is_locked_until_the_helper_unlocks_it(self):
        good = (f'restarted-locked true\nrestarted yes\nreply {{"ok":true}}\nkeyring KEYRING unlocked\n'
                f'locked false\nlookup {boot_checks.KEYRING_SECRET}\nprompts 0\nactivations 2\n')
        self.assert_each_line_counts(self.ok(2), good, [
            ('restarted-locked true', 'restarted-locked false'), ('restarted yes\n', ''),
            ('locked false', 'locked true'), (f'lookup {boot_checks.KEYRING_SECRET}', 'lookup '),
            ('prompts 0', 'prompts 1')])

    def test_the_password_is_in_no_arguments_and_no_log(self):
        self.assert_each_line_counts(self.ok(5), 'length 24\narguments 0\nlogs 0\nfiles 1\n', [
            ('arguments 0', 'arguments 1'), ('logs 0', 'logs 2'), ('files 1', 'files 0'),
            ('length 24', 'length 0')])

    def test_passwords_that_differ_unlock_the_desktop_and_leave_the_keyring_locked(self):
        good = 'reply {"ok":true}\nkeyring KEYRING stayed locked: its password is not the login\'s\nlocked true\n'
        self.assert_each_line_counts(self.ok(3), good, [
            ('reply {"ok":true}', 'reply {"ok":false,"error":"Wrong password"}'),
            ("KEYRING stayed locked: its password is not the login's", 'KEYRING unlocked'),
            ('locked true', 'locked false')])

    def test_passwd_rekeys_the_keyring_and_a_lock_leaves_it_unlocked(self):
        good = (f'passwd 0\nrestarted-locked true\nreply {{"ok":true}}\nkeyring KEYRING unlocked\n'
                f'lookup {boot_checks.KEYRING_SECRET}\nlock 0\nlocked-after-lock false\n')
        self.assert_each_line_counts(self.ok(4), good, [
            ('passwd 0', 'passwd 1'), ('KEYRING unlocked', "KEYRING stayed locked: its password is not the login's"),
            (f'lookup {boot_checks.KEYRING_SECRET}', 'lookup '), ('locked-after-lock false', 'locked-after-lock true')])

    def test_the_guest_script_hands_the_password_on_through_input_alone(self):
        """Every use of a file that holds a password reads it into standard
        input or a pipe, writes it, moves or removes the file, or names it to
        `set_password`, which reads it so: none puts what it holds in a
        command's arguments."""
        script = boot_checks.KEYRING_CHECK_PATH.read_text()
        uses = 0
        for line in script.splitlines():
            for use in re.finditer(r'"\$(CHECK_)?FILE[^"]*"', line):
                before = line[:use.start()]
                self.assertRegex(before, r'(<|>|\bcat|\bmv|\brm -f|\bset_password)( "[^"]*")* $', line)
                uses += 1
        self.assertGreater(uses, 10)
        self.assertNotIn('$(cat', script)
        self.assertIn("' < \"${1:-$FILE}\")", script)
        self.assertIn(f'SECRET={boot_checks.KEYRING_SECRET}', script)
        self.assertIn(f"LAB_PASSWORD={image.LAB_ACCOUNT['password']}", boot_checks.KEYRING_CHECK)

    def test_a_keyring_word_is_printed_only_when_the_helper_logged_a_new_one(self):
        script = boot_checks.KEYRING_CHECK_PATH.read_text()
        self.assertIn('[ "$(grep -c \' KEYRING \' "$LOG")" -gt "$n" ] && echo "keyring', script)

    def test_the_image_has_the_keyring_and_passwd_changes_its_password(self):
        self.assertTrue({'gnome-keyring', 'libsecret'} <= set(rootfs.CFG['packages']))
        script = (rootfs.HERE / 'host/image.sh').read_text()
        self.assertIn('test -f "$R/usr/lib/security/pam_gnome_keyring.so"', script)
        self.assertIn("printf 'password\\toptional\\tpam_gnome_keyring.so\\n' >> \"$R/etc/pam.d/passwd\"", script)


class LeverSensitiveEnvBootCheck(unittest.TestCase):
    """Lever's sensitive environment variables in the person's keyring (#631)."""

    NAME = 'Lever keeps sensitive harness env values in the keyring across restart and recovers at unlock'

    def setUp(self):
        self.checks = {name: (command, ok) for name, command, ok, *_ in boot_checks.CHECKS}

    def test_the_check_runs_after_keyring_checks_and_before_the_bus_is_killed(self):
        names = [name for name, *_ in boot_checks.CHECKS]
        pos = names.index(self.NAME)
        self.assertGreater(pos, names.index("the person's password is in no process's arguments and no log"))
        self.assertLess(pos, names.index('the launcher starts the session bus again after a kill, and logs it'))

    def test_the_check_locks_the_desktop_again_as_it_cleans_up(self):
        command = self.checks[self.NAME][0]
        cleanup = command[command.index('cleanup() {'):command.index('trap cleanup EXIT')]
        self.assertIn('/usr/local/bin/crowbar-unlock lock', cleanup)

    def test_every_output_line_is_required(self):
        ok = self.checks[self.NAME][1]
        good = (
            'set-reply ok\n'
            'daemon-locked true\n'
            'locked-state locked\n'
            'locked-send-code locked\n'
            'recovered-state ready\n'
            'recovered-set yes\n'
            'send-reply sent\n'
            'env-match yes\n'
            'file-has-name 1\n'
            'leaked 0\n'
            'remove-reply ok\n'
            'keyring-after-remove gone\n'
            'prompts 0\n'
        )
        self.assertTrue(ok(good))
        for before, after in [
            ('set-reply ok', 'set-reply bad'),
            ('daemon-locked true', 'daemon-locked false'),
            ('locked-state locked', 'locked-state ready'),
            ('locked-send-code locked', 'locked-send-code harness-error'),
            ('recovered-state ready', 'recovered-state locked'),
            ('recovered-set yes', 'recovered-set no'),
            ('send-reply sent', 'send-reply error'),
            ('env-match yes', 'env-match no'),
            ('file-has-name 1', 'file-has-name 0'),
            ('leaked 0', 'leaked 1'),
            ('remove-reply ok', 'remove-reply error'),
            ('keyring-after-remove gone', 'keyring-after-remove still-present'),
            ('prompts 0', 'prompts 1'),
        ]:
            self.assertFalse(ok(good.replace(before, after)), before)
        self.assertFalse(ok(''))

    def test_a_secret_in_any_store_or_its_log_is_a_leak_and_no_store_read_is_no_answer(self):
        script = boot_checks.LEVER_SENSITIVE_ENV_CHECK_PATH.read_text()
        [look] = [code for code in re.findall(r"python3 -c '\n(.*?)\n'", script, re.S) if 'leaked' in code]
        stores = ['lever.sqlite', 'lever-v9-0a1b2c3d.sqlite', 'lever-v9-0a1b2c3d.sqlite-wal', 'lever-v10-0a1b2c3d.sqlite-wal']
        database = 'lever-v9-0a1b2c3d.sqlite'

        def folder(path):
            path.mkdir()

        def broken_link(path):
            path.symlink_to('missing')

        for present, holding, other, leaked in [
                ([], [], None, 'unknown'), (stores, [], None, '0'), (stores, ['lever.log'], None, '1'),
                *((stores, [name], None, '1') for name in stores),
                *(([name], [], None, 'unknown') for name in stores if name != database),
                *(([], [], make, 'unknown') for make in (folder, broken_link)),
                ([database], [], None, '0')]:
            with (self.subTest(present=present, holding=holding, other=other),
                  tempfile.TemporaryDirectory() as home):
                settings, state = Path(home, '.config/crowbaros/lever.json'), Path(home, boot_checks.LEVER_STATE)
                settings.parent.mkdir(parents=True)
                state.mkdir(parents=True)
                settings.write_text('CROWBAR_BOOT_SECRET')
                secret = Path(home, 'secret')
                secret.write_text('a guarded word')
                for name in ['lever.log', *present]:
                    (state / name).write_text('a guarded word' if name in holding else 'nothing')
                if other:
                    other(state / database)
                out = subprocess.check_output([sys.executable, '-c', look, str(secret), home], text=True)
                self.assertEqual(out, f'file-has-name 1\nleaked {leaked}\n')

    def test_the_guest_script_never_passes_the_secret_in_command_arguments(self):
        script = boot_checks.LEVER_SENSITIVE_ENV_CHECK_PATH.read_text()
        self.assertIn('set-instance-secret', script)
        self.assertIn('sv restart /var/service/crowbar-lever', script)
        self.assertIn('remove-instance', script)
        self.assertNotIn('$(cat "$tmp/secret")', script)
class NotificationChecks(unittest.TestCase):
    """The person's notification service and the shell."""

    NAME = "an app's notification reaches the shell through the person's notification service"
    UID = image.PERSON_UID

    def setUp(self):
        checks = {name: (command, ok, as_person) for name, command, ok, *as_person in boot_checks.CHECKS}
        self.command, self.ok, as_person = checks[self.NAME]
        self.as_person = bool(as_person)

    def good(self):
        uid = self.UID
        return '\n'.join([
            'names 2',
            f'process {uid} {uid} {uid} {uid}',
            'activated 1',
            'shell-account 1001',
            'person-group 1003',
            'directory 1001 1003 2750',
            'socket 1001 1003 660 socket',
            'sent 4',
            'dropped 1',
            'connected 1',
            'words 0',
            'lever-heard 1',
            'lever-words 0',
        ]) + '\n'

    def test_a_notification_that_crossed_passes(self):
        self.assertFalse(self.as_person)
        self.assertTrue(self.ok(self.good()))

    def test_each_part_of_the_crossing_is_needed(self):
        good = self.good()
        for before, after in (('names 2', 'names 0'),
                              (f'process {self.UID} {self.UID} {self.UID} {self.UID}', 'process 0 0 0 0'),
                              ('activated 1', 'activated 0'),
                              ('activated 1\n', ''),
                              ('directory 1001 1003 2750', 'directory 1001 1003 2755'),
                              ('directory 1001 1003 2750', 'directory 1001 1001 2750'),
                              ('socket 1001 1003 660 socket', 'socket 1001 1003 666 socket'),
                              ('socket 1001 1003 660 socket', 'socket 1001 1003 660 regular file'),
                              ('sent 4', 'sent '),
                              ('dropped 1', 'dropped 0'),
                              ('connected 1', 'connected 0'),
                              ('words 0', 'words 1'),
                              ('lever-heard 1', 'lever-heard 0'),
                              ('lever-heard 1\n', ''),
                              ('lever-words 0', 'lever-words 1'),
                              ('person-group 1003\n', '')):
            self.assertFalse(self.ok(good.replace(before, after)), before)
        self.assertFalse(self.ok(''))

    def test_the_check_sends_as_the_person_on_their_bus_and_looks_in_the_shells_log(self):
        self.assertIn('chpst -u "$u" env DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1003/bus notify-send -p',
                      self.command)
        self.assertIn('SHELL notification dropped id=$i reason=locked', self.command)
        self.assertIn(boot_checks.SHELL_LOG, self.command)

    def test_the_check_looks_for_lever_hearing_it_in_levers_own_log(self):
        self.assertIn(boot_checks.LEVER_HEARD_NOTIFICATION, self.command)
        self.assertIn(f'"$h/{boot_checks.LEVER_STATE}/lever.log"', self.command)

    def test_the_first_notification_is_sent_once_and_must_cross(self):
        # Retrying send inside the poll loop would mask drops during bus activation.
        send, wait = self.command.index('i=$(send "$m")'), self.command.index('until ')
        self.assertLess(send, wait)
        self.assertEqual(self.command.count('send "$m"'), 1)

    def test_it_runs_while_the_bus_is_up_before_the_bus_is_killed(self):
        names = [name for name, *_ in boot_checks.CHECKS]
        self.assertLess(names.index("the launcher's session bus answers the person in their runtime directory"),
                        names.index(self.NAME))
        self.assertLess(names.index(self.NAME),
                        names.index('the launcher starts the session bus again after a kill, and logs it'))

    def test_after_the_bus_comes_back_one_service_serves_it(self):
        name = 'after the bus is started again, one notification service serves it and reaches the shell'
        checks = {n: (command, ok) for n, command, ok, *_ in boot_checks.CHECKS}
        command, ok = checks[name]
        names = [n for n, *_ in boot_checks.CHECKS]
        self.assertEqual(names.index(name),
                         names.index('the launcher starts the session bus again after a kill, and logs it') + 1)
        self.assertIn(f'pgrep -c -x -f {boot_checks.NOTIFY_PROGRAM}', command)
        self.assertLess(command.index('send crowbar-check-again'), command.index('until '))
        good = 'dropped-before 1\ndropped-after 2\nservices 1\nstopped 1\n'
        self.assertTrue(ok(good))
        for before, after in (('services 1', 'services 2'),
                              ('dropped-after 2', 'dropped-after 1'),
                              ('stopped 1', 'stopped 0'),
                              ('stopped 1\n', '')):
            self.assertFalse(ok(good.replace(before, after)), before)
        self.assertFalse(ok(''))

    def test_the_image_installs_the_service_and_gives_the_shell_its_socket(self):
        self.assertEqual(image.PROGRAMS['crowbar-notify'], 'base/notify')
        self.assertIn('crowbar-notify', image.workspace_programs())
        self.assertIn('libnotify', rootfs.CFG['packages'])
        service = (rootfs.HERE / 'desktop/org.freedesktop.Notifications.service').read_text()
        self.assertIn('Name=org.freedesktop.Notifications\n', service)
        self.assertIn('Exec=/usr/local/bin/crowbar-notify\n', service)
        script = image_install_scripts()
        self.assertIn('"$R/usr/share/dbus-1/services/org.freedesktop.Notifications.service"', script)
        run = (rootfs.HERE / 'desktop/shell-run').read_text()
        self.assertIn('install -d -o crowbar-shell -g "$PERSON_GID" -m 2750 /run/crowbar-notify', run)
        self.assertIn('CROWBAR_NOTIFY_SOCKET=/run/crowbar-notify/socket CROWBAR_NOTIFY_UID=1003', run)


class SudoChecks(unittest.TestCase):
    """No sudo rule takes no password (#567): power goes through the
    root helper and Fulcrum's ask, and the person's sudo takes their password."""

    GOOD_PERSON = (
        'groups crowbar netdev wheel\n'
        'reboot /usr/local/bin/reboot\n'
        'poweroff /usr/local/bin/poweroff\n'
        'no-password /usr/bin/reboot 1\n'
        'no-password /usr/bin/poweroff 1\n'
        'no-password /usr/bin/zzz 1\n'
        'no-password true 1\n'
        'password 0\n'
    )

    def setUp(self):
        self.checks = {name: (command, ok, *rest) for name, command, ok, *rest in boot_checks.CHECKS}
        self.person = boot_checks.person_sudo_takes_a_password
        self.rules = boot_checks.sudoers_has_no_rule_without_a_password

    def test_the_person_check_asks_sudo_only_whether_power_would_run(self):
        command, _, as_person = self.checks["the person's sudo takes their password, for power too"]
        self.assertEqual(as_person, 'person')
        for power in boot_checks.POWER_COMMANDS:
            self.assertIn(f'sudo -n -l {power} ', command)
        self.assertNotIn('sudo -n /usr/bin', command)
        self.assertIn("sudo -S -k -p '' true", command)

    def test_passworded_sudo_with_no_power_rule_passes(self):
        self.assertTrue(self.person(self.GOOD_PERSON))

    def test_a_power_command_with_no_password_or_a_failed_password_fails(self):
        for bad in ('no-password /usr/bin/reboot 0', 'no-password /usr/bin/zzz 0', 'no-password true 0',
                    'password 1', 'groups crowbar netdev', 'reboot /usr/bin/reboot'):
            label = bad.rsplit(' ', 1)[0]
            lines = [line for line in self.GOOD_PERSON.splitlines() if line.rsplit(' ', 1)[0] != label]
            self.assertFalse(self.person('\n'.join(lines + [bad]) + '\n'), bad)
        missing = self.GOOD_PERSON.replace('no-password /usr/bin/zzz 1\n', '')
        self.assertFalse(self.person(missing))

    def test_no_rule_without_a_password_and_a_valid_sudoers_pass(self):
        self.assertTrue(self.rules('visudo 0\n'))
        self.assertFalse(self.rules('rule crowbar ALL=(root) NOPASSWD: /usr/bin/reboot\nvisudo 0\n'))
        self.assertFalse(self.rules('rule Defaults !authenticate\nvisudo 0\n'))
        self.assertFalse(self.rules('visudo 1\n'))

    def test_bases_sudoers_and_power_commands_take_a_password(self):
        sudoers = (rootfs.HERE / 'desktop/sudoers').read_text()
        rules = [line for line in sudoers.splitlines() if line.strip() and not line.lstrip().startswith('#')]
        self.assertEqual(rules, ['%wheel ALL=(ALL:ALL) ALL'])
        power = (rootfs.HERE / 'desktop/power').read_text()
        self.assertIn('exec sudo "/usr/bin/$name" "$@"', power)
        self.assertNotIn('sudo -n', power)
        image_sh = (rootfs.HERE / 'host/image.sh').read_text().splitlines()
        self.assertFalse([line for line in image_sh if 'sed' in line and 'sudoers' in line])


class YoloBootCleanup(unittest.TestCase):
    """A boot removes a timed YOLO mode's rule before any service starts, and
    keeps a rule until turned off."""
    SCRIPT = rootfs.HERE / 'system/05-crowbar-yolo.sh'
    TIMED = 'crowbar ALL=(ALL:ALL) NOTAFTER=20261209200000Z NOPASSWD: ALL\n'
    UNTIL_OFF = 'crowbar ALL=(ALL:ALL) NOPASSWD: ALL\n'

    def boot(self, rule, linked=False):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        sudoers = root / 'etc/sudoers.d'
        sudoers.mkdir(parents=True)
        (sudoers / '10-crowbaros').write_text('%wheel ALL=(ALL:ALL) ALL\n')
        if rule is not None and linked:
            (root / 'elsewhere').write_text(rule)
            (sudoers / '90-crowbaros-yolo').symlink_to(root / 'elsewhere')
        elif rule is not None:
            (sudoers / '90-crowbaros-yolo').write_text(rule)
        self.root = root
        run = subprocess.run(['sh', '-c', 'msg() { printf "%s\\n" "$*"; }; . "$1"', 'sh', str(self.SCRIPT)],
                             env={**os.environ, 'CROWBAR_YOLO_ROOT': str(root)},
                             text=True, capture_output=True)
        self.assertEqual(run.returncode, 0, run.stderr)
        return sorted(path.name for path in sudoers.iterdir()), run.stdout

    def test_a_timed_rule_is_removed(self):
        left, said = self.boot(self.TIMED)
        self.assertEqual(left, ['10-crowbaros'])
        self.assertIn('YOLO mode', said)

    def test_a_rule_until_turned_off_is_kept(self):
        self.assertEqual(self.boot(self.UNTIL_OFF), (['10-crowbaros', '90-crowbaros-yolo'], ''))

    def test_a_link_at_the_rules_path_is_removed_and_what_it_names_is_kept(self):
        for rule in (self.TIMED, self.UNTIL_OFF):
            with self.subTest(rule=rule):
                left, said = self.boot(rule, linked=True)
                self.assertEqual(left, ['10-crowbaros'])
                self.assertIn('YOLO mode', said)
                self.assertEqual((self.root / 'elsewhere').read_text(), rule)

    def test_no_rule_is_fine(self):
        self.assertEqual(self.boot(None), (['10-crowbaros'], ''))

    def test_the_image_installs_it_as_a_core_service(self):
        image_sh = image_install_scripts()
        installed = ('install -m 644 "$REPO_ROOT/base/system/05-crowbar-yolo.sh" '
                     '"$R/etc/runit/core-services/05-crowbar-yolo.sh"')
        self.assertIn(installed, image_sh)
        self.assertNotIn('CROWBAR_YOLO_ROOT=', image_sh)



class MachineIdAtBoot(unittest.TestCase):
    """A boot gives a machine with no ID a random one of its own, keeps an ID
    once written, and points D-Bus at it."""
    SCRIPT = rootfs.HERE / 'system/05-crowbar-machine-id.sh'

    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (self.root / 'etc').mkdir()

    def boot(self):
        run = subprocess.run(['sh', '-c', 'msg() { printf "%s\\n" "$*"; }; '
                              'msg_warn() { printf "warn %s\\n" "$*"; }; . "$1"', 'sh', str(self.SCRIPT)],
                             env={**os.environ, 'CROWBAR_MACHINE_ID_ROOT': str(self.root)},
                             text=True, capture_output=True)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertNotIn('warn', run.stdout)
        machine_id = (self.root / 'etc/machine-id').read_text()
        self.assertRegex(machine_id, r'\A[0-9a-f]{32}\n\Z')
        self.assertEqual(os.readlink(self.root / 'var/lib/dbus/machine-id'), '/etc/machine-id')
        return machine_id, run.stdout

    def test_a_first_boot_writes_an_id_and_links_dbus_to_it(self):
        _, said = self.boot()
        self.assertIn("this machine's ID", said)

    def test_a_later_boot_keeps_the_id(self):
        first, _ = self.boot()
        self.assertEqual(self.boot(), (first, ''))

    def test_two_machines_get_different_ids(self):
        first, _ = self.boot()
        (self.root / 'etc/machine-id').unlink()
        self.assertNotEqual(self.boot()[0], first)

    def test_an_empty_or_damaged_id_is_replaced(self):
        for written in ('', '\n', 'not-an-id\n', 'A' * 32 + '\n', '0' * 31 + '\n', ('0' * 32 + '\n') * 2):
            with self.subTest(written=written):
                (self.root / 'etc/machine-id').unlink(missing_ok=True)
                (self.root / 'etc/machine-id').write_text(written)
                machine_id, said = self.boot()
                self.assertNotEqual(machine_id, written)
                self.assertIn("this machine's ID", said)

    def test_an_id_dbus_wrote_in_its_own_place_gives_way_to_a_link(self):
        dbus = self.root / 'var/lib/dbus'
        dbus.mkdir(parents=True)
        (dbus / 'machine-id').write_text('0' * 32 + '\n')
        self.boot()

    def test_the_image_installs_it_as_a_core_service_and_ships_no_id(self):
        image_sh = (rootfs.HERE / 'host/image.sh').read_text()
        all_scripts = image_install_scripts()
        self.assertIn('install -m 644 "$REPO_ROOT/base/system/05-crowbar-machine-id.sh" '
                      '"$R/etc/runit/core-services/05-crowbar-machine-id.sh"', all_scripts)
        self.assertNotIn('CROWBAR_MACHINE_ID_ROOT=', all_scripts)
        removed = '\nrm -f "$R/etc/machine-id" "$R/var/lib/dbus/machine-id"\n'
        self.assertIn(removed, image_sh)
        at = image_sh.index(removed)
        self.assertGreater(at, image_sh.rindex('chroot "$R"'))
        self.assertLess(at, image_sh.index('mkfs.btrfs'))

    def test_the_boot_check_wants_one_id_in_both_places(self):
        check = boot_checks.machine_has_its_own_id
        good = 'etc 0123456789abcdef0123456789abcdef\ndbus 0123456789abcdef0123456789abcdef\n'
        self.assertTrue(check(good))
        self.assertFalse(check(good.replace('dbus 0123', 'dbus 9123')))
        self.assertFalse(check('etc \ndbus \n'))
        self.assertFalse(check(good.replace('0123456789abcdef', '0123456789ABCDEF')))
        self.assertFalse(check(''))


class IdentityService(unittest.TestCase):
    """The identity service answers in polkit's place as an account of its own."""
    ACCOUNT = 'useradd -r -M -d /var/empty -s /usr/bin/nologin crowbar-identity'

    def test_the_image_installs_the_service_its_account_and_what_the_system_bus_lets_it_hold(self):
        self.assertEqual(image.PROGRAMS['crowbar-identity'], 'base/identity')
        scripts = image_install_scripts()
        self.assertIn(f'chroot "$R" {self.ACCOUNT}\n', (rootfs.HERE / 'host/image.sh').read_text())
        self.assertIn('install -D -m 644 "$DESKTOP/crowbar-identity.conf" '
                      '"$R/usr/share/dbus-1/system.d/crowbar-identity.conf"', scripts)
        self.assertIn('install -m 644 "$REPO_ROOT/base/system/05-crowbar-system-bus.sh" '
                      '"$R/etc/runit/core-services/05-crowbar-system-bus.sh"', scripts)
        policy = ElementTree.parse(rootfs.HERE / 'desktop/crowbar-identity.conf').getroot()
        owners = [(group.attrib, allow.attrib['own']) for group in policy for allow in group if 'own' in allow.attrib]
        self.assertEqual(owners, [({'user': 'crowbar-identity'}, 'org.freedesktop.PolicyKit1')])
        run = (rootfs.HERE / 'desktop/identity-run').read_text()
        self.assertIn('exec chpst -u crowbar-identity:crowbar-identity env -i ', run)
        self.assertIn(self.ACCOUNT, run)

    def test_the_unlock_helper_starts_with_or_without_the_account(self):
        for present in (True, False):
            tools = Path(self.enterContext(tempfile.TemporaryDirectory()))
            for name, body in {'getent': 'exit 0' if present else 'exit 2', 'install': 'echo "install $*"'}.items():
                (tools / name).write_text(f'#!/bin/sh\n{body}\n')
                (tools / name).chmod(0o755)
            script = (rootfs.HERE / 'desktop/unlock-run').read_text().replace('exec /usr/local/bin/', 'echo started ')
            run = subprocess.run(['sh', '-c', script], text=True, capture_output=True,
                                 env={'PATH': f'{tools}:/usr/bin:/bin'})
            self.assertEqual(run.returncode, 0, run.stdout)
            self.assertIn('started crowbar-unlock', run.stdout)
            made = 'install -d -o root -g crowbar-identity -m 0750 /run/crowbar-identity\n'
            self.assertEqual(made in run.stdout, present)

    def test_a_system_bus_folder_that_cannot_be_made_only_warns(self):
        script = (rootfs.HERE / 'system/05-crowbar-system-bus.sh').read_text()
        self.assertIn('install -d -o root -g root -m 0755 /run/dbus ', script)
        for code in (0, 1):
            run = subprocess.run(['sh', '-ec', f'install() {{ return {code}; }}; msg_warn() {{ echo warned; }}; '
                                  f'{script}echo ended'], text=True, capture_output=True)
            self.assertEqual(run.stdout.split(), ['warned', 'ended'] if code else ['ended'])

    def test_the_boot_check_wants_polkits_name_held_by_the_service_alone(self):
        command, passes = next((command, ok) for name, command, ok, *_ in boot_checks.CHECKS
                               if name == "only the identity service answers in polkit's place")
        self.assertEqual(subprocess.run(['sh', '-n'], input=command, text=True).returncode, 0)
        good = ('folder root root 755\nholder crowbar-identity\ntaken refused\n'
                'unknown ((false, false, @a{ss} {}),)\ndirectory root crowbar-identity 750\n'
                'socket root crowbar-identity 660\nmembers 0\n')
        self.assertTrue(passes(good))
        self.assertFalse(passes(''))
        for right, wrong in (('folder root root', 'folder dbus dbus'), ('holder crowbar-identity', 'holder polkitd'),
                             ('taken refused', 'taken yes'), ('((false,', '((true,'), ('750', '755'), ('660', '666'),
                             ('members 0', 'members 1')):
            self.assertFalse(passes(good.replace(right, wrong)), wrong)


class ZramSwap(unittest.TestCase):
    """Every boot turns on one zram device as swap, the smaller of half of RAM
    and 8 GiB, and a failure only warns."""
    SCRIPT = rootfs.HERE / 'system/04-crowbar-zram.sh'
    GIB_KIB = 1024 * 1024

    def boot(self, memory_kib, algorithms='lzo lzo-rle [lz4] zstd', fail=None, container=False):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (root / 'proc').mkdir()
        (root / 'proc/meminfo').write_text(f'MemTotal:       {memory_kib} kB\nMemFree: 1 kB\n')
        zram = root / 'sys/block/zram0'
        zram.mkdir(parents=True)
        (zram / 'comp_algorithm').write_text(algorithms + '\n')
        (zram / 'disksize').write_text('0\n')
        bin_dir = root / 'bin'
        bin_dir.mkdir()
        calls = root / 'calls'
        for name in ('modprobe', 'mkswap', 'swapon'):
            stub = bin_dir / name
            stub.write_text(f'#!/bin/sh\necho "{name} $*" >> "{calls}"\n'
                            + ('exit 1\n' if name == fail else ''))
            stub.chmod(0o755)
        env = {**os.environ, 'CROWBAR_ZRAM_ROOT': str(root), 'PATH': f'{bin_dir}:{os.environ["PATH"]}',
               'IS_CONTAINER': '1' if container else ''}
        run = subprocess.run(['sh', '-c', 'msg() { printf "%s\\n" "$*"; }; '
                              'msg_warn() { printf "warn %s\\n" "$*"; }; . "$1"; echo "ended $?"',
                              'sh', str(self.SCRIPT)], env=env, text=True, capture_output=True)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertIn('ended', run.stdout)
        said = calls.read_text().splitlines() if calls.exists() else []
        return ((zram / 'disksize').read_text().strip(), (zram / 'comp_algorithm').read_text().strip(),
                said, run.stdout, root)

    def test_half_of_ram_below_16_gib(self):
        size, algorithm, said, out, root = self.boot(4 * self.GIB_KIB)
        self.assertEqual(int(size), 2 * self.GIB_KIB * 1024)
        self.assertEqual(algorithm, 'lzo-rle')
        self.assertEqual(said, ['modprobe zram', f'mkswap {root}/dev/zram0',
                                f'swapon -p 100 --discard=pages {root}/dev/zram0'])
        self.assertNotIn('warn', out)

    def test_8_gib_above_16_gib(self):
        for memory in (16 * self.GIB_KIB, 64 * self.GIB_KIB):
            with self.subTest(memory=memory):
                self.assertEqual(int(self.boot(memory)[0]), 8 * self.GIB_KIB * 1024)

    def test_a_kernel_without_lzo_rle_keeps_its_own(self):
        size, algorithm, said, out, _ = self.boot(4 * self.GIB_KIB, algorithms='[lz4] zstd')
        self.assertEqual(algorithm, '[lz4] zstd')
        self.assertEqual(int(size), 2 * self.GIB_KIB * 1024)
        self.assertNotIn('warn', out)

    def test_a_failure_warns_and_the_boot_goes_on(self):
        for step in ('modprobe', 'mkswap', 'swapon'):
            with self.subTest(step=step):
                said, out = self.boot(4 * self.GIB_KIB, fail=step)[2:4]
                self.assertIn('warn Compressed swap in memory (zram) could not be set up', out)
                self.assertTrue(said[-1].startswith(step))

    def test_a_container_sets_up_nothing(self):
        size, _, said, out, _ = self.boot(4 * self.GIB_KIB, container=True)
        self.assertEqual((size, said), ('0', []))
        self.assertNotIn('zram', out)

    def test_the_image_installs_it_as_a_core_service(self):
        image_sh = image_install_scripts()
        installed = ('install -m 644 "$REPO_ROOT/base/system/04-crowbar-zram.sh" '
                     '"$R/etc/runit/core-services/04-crowbar-zram.sh"')
        self.assertIn(installed, image_sh)
        self.assertNotIn('CROWBAR_ZRAM_ROOT=', image_sh)

    def test_the_boot_check_takes_one_zram_swap_at_priority_100(self):
        swaps = 'Filename\t\t\t\tType\t\tSize\t\tUsed\t\tPriority\n'
        memory = 'MemTotal:        4005904 kB\n'
        good = swaps + '/dev/zram0  partition\t2002948\t0\t100\n' + memory
        self.assertTrue(boot_checks.zram_swap_ready(good))
        self.assertTrue(boot_checks.zram_swap_ready(
            swaps + '/dev/zram0  partition\t8388604\t0\t100\nMemTotal: 65536000 kB\n'))
        self.assertFalse(boot_checks.zram_swap_ready(good.replace('\t100\n', '\t-2\n')))
        self.assertFalse(boot_checks.zram_swap_ready(good.replace('2002948', '1000000')))
        self.assertFalse(boot_checks.zram_swap_ready(swaps + memory))
        self.assertFalse(boot_checks.zram_swap_ready(
            good.replace(memory, '/swapfile  file\t1000\t0\t-2\n' + memory)))


class PipeWireStopsWhatItStarted(unittest.TestCase):
    """When PipeWire stops, its service's finish script stops what PipeWire
    left in the service's runit session, the person's pipewire-pulse and
    WirePlumber, and waits for them before the service starts again."""
    FINISH = rootfs.HERE / 'desktop/pipewire-finish'
    NAME = 'restarting PipeWire leaves one pipewire-pulse and one WirePlumber, both new'

    def finish(self, lingering):
        tmp = Path(self.enterContext(tempfile.TemporaryDirectory()))
        bin_dir = tmp / 'bin'
        bin_dir.mkdir()
        record = tmp / 'calls'
        count = tmp / 'count'
        count.write_text('0\n')
        log = f'printf "%s\\n" "$(basename "$0") $*" >> {shlex.quote(str(record))}'
        stubs = {
            'pkill': f'{log}\n[ {lingering} -gt 0 ]',
            'pgrep': (f'{log}\nn=$(($(cat {shlex.quote(str(count))}) + 1)); '
                      f'echo "$n" > {shlex.quote(str(count))}; [ "$n" -lt {lingering} ]'),
            'sleep': 'true',
        }
        for name, body in stubs.items():
            stub = bin_dir / name
            stub.write_text(f'#!/bin/sh\n{body}\n')
            stub.chmod(0o755)
        run = subprocess.run(['/bin/sh', str(self.FINISH)], env={'PATH': f'{bin_dir}:/usr/bin:/bin'},
                             text=True, capture_output=True, timeout=30)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        return record.read_text().splitlines() if record.exists() else []

    def test_nothing_left_means_nothing_to_wait_for(self):
        self.assertEqual(self.finish(0), ['pkill -TERM -u 1003 -s 0'])

    def test_it_stops_the_persons_processes_in_its_session_and_waits_for_them(self):
        calls = self.finish(3)
        self.assertEqual(calls[0], 'pkill -TERM -u 1003 -s 0')
        self.assertEqual(calls[1:], ['pgrep -u 1003 -s 0'] * 3)

    def test_what_outlasts_the_wait_is_killed(self):
        calls = self.finish(99)
        self.assertEqual(calls[0], 'pkill -TERM -u 1003 -s 0')
        self.assertEqual(calls[1:-1], ['pgrep -u 1003 -s 0'] * 10)
        self.assertEqual(calls[-1], 'pkill -KILL -u 1003 -s 0')

    def test_the_image_installs_it_as_the_services_finish(self):
        image_sh = image_install_scripts()
        self.assertIn('install -m 755 "$DESKTOP/pipewire-finish" "$R/etc/sv/crowbar-pipewire/finish"',
                      image_sh)
        self.assertIn(f'PERSON_UID={image.PERSON_UID}\n', self.FINISH.read_text())

    GOOD = 'before 760\npulse 801 95\nwireplumber 1\n'

    def test_the_check_wants_one_new_pulse_under_the_raised_limit_and_one_wireplumber(self):
        check = boot_checks.pipewire_restart_leaves_one_of_each
        self.assertTrue(check(self.GOOD))
        for out in (self.GOOD.replace('pulse 801', 'pulse 760'),
                    self.GOOD + 'pulse 760 0\n',
                    self.GOOD.replace('801 95', '801 0'),
                    self.GOOD.replace('wireplumber 1', 'wireplumber 2'),
                    self.GOOD.replace('before 760', 'before '),
                    ''):
            with self.subTest(out=out):
                self.assertFalse(check(out))

    def test_the_check_runs_after_the_realtime_check_and_its_shell_parses(self):
        names = [name for name, *_ in boot_checks.CHECKS]
        self.assertEqual(names.index(self.NAME),
                         names.index('PipeWire takes realtime priority without RTKit') + 1)
        command = dict((name, command) for name, command, *_ in boot_checks.CHECKS)[self.NAME]
        self.assertEqual(subprocess.run(['sh', '-n', '-c', command]).returncode, 0)

class ImageScriptCheck(unittest.TestCase):
    def test_image_script_unsets_host_tmpdir_before_chroot_grub(self):
        script = (Path(__file__).resolve().parent / 'host/image.sh').read_text()
        self.assertIn('\nunset TMPDIR\n', script)
        self.assertLess(script.index('\nunset TMPDIR\n'), script.index('chroot "$R" grub-mkstandalone'))

    def test_image_script_seeds_home_and_keeps_root_last_partition(self):
        script = (Path(__file__).resolve().parent / 'host/image.sh').read_text()
        seed = script.index('"$R/.crowbar-factory-home.tar"')
        clear_home = script.index('rm -rf "$R/home"')
        mkfs = script.index('mkfs.btrfs -q -f -L "$ROOT_LABEL"')
        self.assertLess(seed, clear_home)
        self.assertLess(clear_home, mkfs)
        esp_part = script.index('name="$ESP_LABEL"')
        root_part = script.index('name="$ROOT_LABEL"')
        self.assertLess(esp_part, root_part)


class BtrfsNoatimeCheck(unittest.TestCase):
    NAME = "Base's Btrfs mounts do not record access times"
    GOOD = (
        '/ rw,noatime,discard=async,space_cache=v2,subvolid=5,subvol=/\n'
        '/home rw,noatime,discard=async,space_cache=v2,subvolid=257,subvol=/.crowbar-store/home\n'
        '/var/log rw,noatime,discard=async,space_cache=v2,subvolid=258,subvol=/.crowbar-store/log\n'
        f'{boot_checks.STORAGE_TOP} rw,noatime,discard=async,space_cache=v2,subvolid=5,subvol=/\n'
    )

    def setUp(self):
        checks = {name: (user, command, ok) for name, user, command, ok in boot_checks.boot_checks()}
        self.user, self.command, self.passes = checks[self.NAME]

    def test_image_fstab_mounts_root_with_noatime(self):
        script = (rootfs.HERE / 'host/image.sh').read_text()
        self.assertIn('LABEL=$ROOT_LABEL\t/\tbtrfs\trw,noatime\t0 0\n', script)
        self.assertNotIn('relatime', script)

    def test_snapshot_mounts_top_level_btrfs_with_noatime(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            storage = root / 'storage'
            top = storage / 'top'
            home = root / 'home'
            tools = root / 'bin'
            tools.mkdir()
            calls = root / 'calls'

            def stub(name, body):
                path = tools / name
                path.write_text('#!/bin/sh\n' + body)
                path.chmod(0o755)

            stub('findmnt', 'echo "/dev/vda2[/.crowbar-store/roots/cur]"\n')
            stub('mountpoint', 'exit 1\n')
            stub('mount', f'printf "mount %s\\n" "$*" >> {shlex.quote(str(calls))}\n')
            stub('stat', 'if [ "$2" = "%i" ]; then echo 256; else echo 1:256; fi\n')

            script = root / 'snapshot-mounts'
            script.write_text(
                (rootfs.HERE / 'system/snapshot-mounts').read_text()
                .replace('/run/crowbar-storage/top', str(top))
                .replace('/run/crowbar-storage', str(storage))
                .replace(' /home', f' {home}')
            )
            env = dict(os.environ, PATH=f'{tools}{os.pathsep}{os.environ["PATH"]}')
            result = subprocess.run(['sh', str(script)], env=env, text=True, capture_output=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(
                calls.read_text().splitlines(),
                [
                    f'mount -t btrfs -o subvolid=5,noatime /dev/vda2 {top}',
                    f'mount --bind {top}/.crowbar-store/home {home}',
                ],
            )

    def test_check_runs_as_root_and_queries_all_btrfs_mounts(self):
        self.assertEqual(self.user, 'root')
        self.assertEqual(boot_checks.BTRFS_NOATIME_MOUNTS, ('/', '/home', '/var/log', boot_checks.STORAGE_TOP))
        with tempfile.TemporaryDirectory() as tmp:
            tools = Path(tmp) / 'bin'
            tools.mkdir()
            findmnt = tools / 'findmnt'
            findmnt.write_text(
                '#!/bin/sh\n'
                '[ "$1" = "-no" ] && [ "$2" = "TARGET,OPTIONS" ] && [ "$3" = "--mountpoint" ] || exit 2\n'
                'printf "%s rw,noatime,space_cache=v2\\n" "$4"\n'
            )
            findmnt.chmod(0o755)
            env = dict(os.environ, PATH=f'{tools}{os.pathsep}{os.environ["PATH"]}')
            result = subprocess.run(['sh', '-c', self.command], env=env, text=True, capture_output=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertTrue(self.passes(result.stdout))

    def test_all_four_mounts_with_noatime_pass(self):
        self.assertTrue(self.passes(self.GOOD))
        self.assertTrue(self.passes(self.GOOD.replace(' rw,', '   rw,')))

    def test_relatime_or_missing_or_partial_token_fails(self):
        lines = self.GOOD.splitlines(keepends=True)
        for index in range(len(lines)):
            with_relatime = list(lines)
            with_relatime[index] = with_relatime[index].replace('noatime', 'relatime')
            self.assertFalse(self.passes(''.join(with_relatime)))

            with_nodiratime = list(lines)
            with_nodiratime[index] = with_nodiratime[index].replace('noatime', 'nodiratime')
            self.assertFalse(self.passes(''.join(with_nodiratime)))

            with_both = list(lines)
            with_both[index] = with_both[index].replace('noatime', 'noatime,relatime')
            self.assertFalse(self.passes(''.join(with_both)))

            missing = lines[:index] + lines[index + 1:]
            self.assertFalse(self.passes(''.join(missing)))

        self.assertFalse(self.passes(''))
        self.assertFalse(self.passes(self.GOOD + '/ rw,noatime\n'))
        self.assertFalse(self.passes(self.GOOD + '/tmp rw,noatime\n'))
        self.assertFalse(self.passes(self.GOOD.replace('rw,noatime', 'rw,foo_noatime')))
        self.assertFalse(self.passes('/\n'))


class BootMenuCheck(unittest.TestCase):
    NAME = 'the boot menu stays hidden unless asked for'

    def setUp(self):
        checks = {name: (command, ok) for name, command, ok, *_ in boot_checks.CHECKS}
        self.command, self.passes = checks[self.NAME]

    def _render_grub_config(self, tmp):
        script = (rootfs.HERE / 'host/image.sh').read_text()
        match = re.search(
            r'cat > "\$R/boot/grub/crowbar-system\.cfg" <<GRUB\n.*?\nGRUB',
            script,
            re.DOTALL,
        )
        self.assertIsNotNone(match)
        root = Path(tmp)
        (root / 'boot/grub').mkdir(parents=True)
        env = {
            **os.environ,
            'R': str(root),
            'KVER': '6.18.64_1',
            'ROOT_LABEL': 'crowbaros-root',
            'KERNEL_ARGS': 'nvidia-drm.modeset=1',
        }
        subprocess.run(['sh', '-eu', '-c', match.group(0)], env=env, check=True)
        return root / 'boot/grub/crowbar-system.cfg'

    def test_generated_config_hides_single_entry_menu_with_one_second_timeout(self):
        with tempfile.TemporaryDirectory() as tmp:
            cfg = self._render_grub_config(tmp)
            text = cfg.read_text()
            lines = text.splitlines()
            self.assertIn('set timeout_style=hidden', lines)
            self.assertIn('set timeout=1', lines)
            self.assertEqual(sum(line.startswith('menuentry ') for line in lines), 1)
            self.assertIn('/boot/grub/crowbar-system.cfg', self.command)
            check_cmd = self.command.replace('/boot/grub/crowbar-system.cfg', shlex.quote(str(cfg)))
            result = subprocess.run(['sh', '-c', check_cmd], text=True, capture_output=True, check=True)
            self.assertTrue(self.passes(result.stdout))

    def test_hidden_one_second_timeout_passes_in_either_order(self):
        self.assertTrue(self.passes('set timeout_style=hidden\nset timeout=1\n'))
        self.assertTrue(self.passes('set timeout=1\nset timeout_style=hidden\n'))

    def test_visible_zero_wrong_or_overridden_timeout_fails(self):
        for bad in (
            'set timeout=2\n',
            'set timeout_style=hidden\nset timeout=0\n',
            'set timeout_style=menu\nset timeout=1\n',
            'set timeout_style=countdown\nset timeout=1\n',
            'set timeout_style=hidden\nset timeout=10\n',
            'set timeout_style=hidden\nset timeout=1\nset timeout=2\n',
            'set timeout_style=hidden\nset timeout_style=menu\nset timeout=1\n',
            'set timeout_style=hidden\n',
            'set timeout=1\n',
            '',
        ):
            with self.subTest(bad=bad):
                self.assertFalse(self.passes(bad))


class SshCheck(unittest.TestCase):
    def setUp(self):
        self.passes = dict((name, ok) for name, _, ok, *_ in boot_checks.CHECKS)['SSH takes keys and no passwords']

    def test_keys_only_passes_in_either_case(self):
        self.assertTrue(self.passes('PasswordAuthentication no\nKbdInteractiveAuthentication no\n'
                                    'PubkeyAuthentication yes\n'))
        self.assertTrue(self.passes('passwordauthentication no\nkbdinteractiveauthentication no\n'
                                    'pubkeyauthentication yes\n'))

    def test_passwords_fail(self):
        self.assertFalse(self.passes('PasswordAuthentication yes\nKbdInteractiveAuthentication no\n'
                                     'PubkeyAuthentication yes\n'))


class UnlockHelperCheck(unittest.TestCase):
    def setUp(self):
        checks = {name: (command, ok) for name, command, ok, *_ in boot_checks.CHECKS}
        self.command, self.passes = checks["the compositor answers the unlock helper's lock"]

    def test_it_runs_the_helper_the_suspend_hook_runs(self):
        hook = (rootfs.ROOT / 'base/desktop/zzz-lock').read_text()
        self.assertIn('/usr/local/bin/crowbar-unlock lock', hook)
        self.assertIn('/usr/local/bin/crowbar-unlock lock', self.command)

    def test_a_lock_the_compositor_answered_passes(self):
        self.assertTrue(self.passes('exit 0\n'))

    def test_a_lock_the_compositor_refused_or_never_answered_fails(self):
        self.assertFalse(self.passes('exit 1\n'))
        self.assertFalse(self.passes(''))

    def test_it_comes_after_the_compositor_is_seen_to_stay_up(self):
        names = [name for name, *_ in boot_checks.CHECKS]
        self.assertLess(names.index("the desktop's services stay up"),
                        names.index("the compositor answers the unlock helper's lock"))


class SuspendHook(unittest.TestCase):
    """`zzz-lock`, run with stand-ins for what it calls."""

    def suspend(self, lock='true', status='exit 4', shell=1001):
        with tempfile.TemporaryDirectory() as temporary:
            tools = Path(temporary)
            (tools / 'asked').write_text('')
            for name, body in {
                'date': 'echo 0',
                'crowbar-unlock': f'[ "$1" = lock ] || exit 9; {lock}',
                'chpst': '[ "$1 $2" = "-u crowbar-shell:crowbar-shell" ] || exit 9; shift 2; exec "$@"',
                'crowbar': f'[ "$*" = "record status --json" ] || exit 9\n'
                           f'[ "$CROWBAR_RECORDER_SOCKET" = /run/crowbar-recorder/surface ] || exit 9\n'
                           f'echo asked >> {tools}/asked; n=$(wc -l < {tools}/asked)\n{status}',
            }.items():
                (tools / name).write_text(f'#!/bin/sh\n{body}\n')
                (tools / name).chmod(0o755)
            hook = tools / 'hook'
            hook.write_text((rootfs.HERE / 'desktop/zzz-lock').read_text().replace('/usr/local/bin/', f'{tools}/'))
            began = time.monotonic()
            run = subprocess.run(['sh', str(hook)], text=True, capture_output=True, timeout=30,
                                 env={'PATH': f'{tools}:/usr/bin:/bin'})
            return run.returncode, len((tools / 'asked').read_text().split()), time.monotonic() - began

    BUSY = 'printf \'{\\n  "state": "%s"\\n}\\n\' '

    def test_it_waits_for_a_recording_to_be_saved(self):
        states = f'if [ "$n" -lt 4 ]; then {self.BUSY}saving; else {self.BUSY}idle; fi'
        code, asked, _ = self.suspend(status=states)
        self.assertEqual((code, asked), (0, 4))

    def test_it_asks_once_when_nothing_records_or_no_recorder_answers(self):
        for status in (f'{self.BUSY}idle', 'exit 4'):
            code, asked, _ = self.suspend(status=status)
            self.assertEqual((code, asked), (0, 1), status)

    def test_a_recorder_that_never_answers_or_never_ends_holds_the_suspend_for_seconds_at_most(self):
        code, asked, took = self.suspend(status='exec sleep 60')
        self.assertEqual((code, asked), (0, 1))
        self.assertLess(took, 15)
        code, _, took = self.suspend(status=f'{self.BUSY}recording')
        self.assertEqual(code, 0)
        self.assertGreater(took, 3)
        self.assertLess(took, 15)

    def test_a_lock_that_failed_is_told_and_waits_for_nothing(self):
        code, asked, _ = self.suspend(lock='exit 3', status=f'{self.BUSY}recording')
        self.assertEqual((code, asked), (3, 0))


class ResumeClockHook(unittest.TestCase):
    """`zzz-clock`, run with a stand-in for `sv` and for the enabled services."""

    def resume(self, enabled, sv='exit 0'):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            if enabled:
                (root / 'service/chronyd').mkdir(parents=True)
            (root / 'asked').write_text('')
            (root / 'sv').write_text(f'#!/bin/sh\necho "$*" >> {root}/asked\n{sv}\n')
            (root / 'sv').chmod(0o755)
            hook = root / 'hook'
            hook.write_text((rootfs.HERE / 'desktop/zzz-clock').read_text().replace('/var/service', f'{root}/service'))
            run = subprocess.run(['sh', str(hook)], text=True, capture_output=True, timeout=10,
                                 env={'PATH': f'{root}:/usr/bin:/bin'})
            return run.returncode, (root / 'asked').read_text().splitlines()

    def test_it_starts_chrony_again_without_waiting_for_it(self):
        self.assertEqual(self.resume(enabled=True), (0, ['t chronyd']))

    def test_a_chrony_that_is_off_or_fails_never_fails_the_resume(self):
        self.assertEqual(self.resume(enabled=False), (0, []))
        self.assertEqual(self.resume(enabled=True, sv='exit 1')[0], 0)


class ClockIsKept(unittest.TestCase):
    GOOD = ('/usr/share/zoneinfo/UTC\nTZif\n'
            '{\n  "synced": false,\n  "last_sync": null\n}\n'
            '{\n  "zone": "UTC",\n  "utc_offset_minutes": 0\n}\n')

    def test_a_zone_and_chronys_answer_pass_before_the_first_sync_and_after(self):
        self.assertTrue(boot_checks.clock_is_kept(self.GOOD))
        self.assertTrue(boot_checks.clock_is_kept(
            self.GOOD.replace('false', 'true').replace('null', '1797922702')))

    def test_no_link_no_zone_file_no_answer_or_another_zone_fails(self):
        for bad in ('',
                    self.GOOD.removeprefix('/usr/share/zoneinfo/UTC'),
                    self.GOOD.replace('TZif', ''),
                    self.GOOD.split('{')[0],
                    self.GOOD.replace('"zone": "UTC"', '"zone": "Europe/Paris"'),
                    self.GOOD.replace('"zone": "UTC"', '"zone": null')):
            self.assertFalse(boot_checks.clock_is_kept(bad), bad)

    def test_the_image_ships_utc_and_starts_chrony(self):
        script = image_install_scripts()
        self.assertIn('ln -s /usr/share/zoneinfo/UTC "$R/etc/localtime"', script)
        self.assertRegex(script, r'\nSYSTEM_SERVICES="[^"]*\bchronyd\b')
        self.assertIn('chrony', rootfs.CFG['packages'])


class NvidiaCheck(unittest.TestCase):
    def setUp(self):
        checks = dict((name, ok) for name, _, ok, *_ in boot_checks.CHECKS)
        self.cmdline = checks["the kernel's command line carries Base's settings"]
        self.module = checks["NVIDIA's module is built, and not loaded without an NVIDIA card"]
        self.suspend = checks["NVIDIA's module saves video memory to the disk across suspend"]

    def test_the_command_line_needs_every_setting(self):
        line = 'BOOT_IMAGE=/boot/vmlinuz-6.18.64_1 root=LABEL=crowbaros-root rw console=ttyS0,115200'
        pstore = ' efi_pstore.pstore_disable=0'
        self.assertTrue(self.cmdline(line + ' nvidia-drm.modeset=1 nvidia-drm.fbdev=1' + pstore + '\n'))
        self.assertFalse(self.cmdline(line + ' nvidia-drm.modeset=1' + pstore + '\n'))
        self.assertFalse(self.cmdline(line + ' nvidia-drm.modeset=10 nvidia-drm.fbdev=1' + pstore + '\n'))
        self.assertFalse(self.cmdline(line + ' nvidia-drm.modeset=1 nvidia-drm.fbdev=1\n'))

    def test_a_built_module_that_is_not_loaded_passes(self):
        self.assertTrue(self.module('/lib/modules/6.18.64_1/kernel/drivers/video/nvidia.ko\n'
                                    'virtio_gpu\nvirtio_net\n'))

    def test_a_loaded_module_fails(self):
        self.assertFalse(self.module('/lib/modules/6.18.64_1/kernel/drivers/video/nvidia.ko\n'
                                     'nvidia_drm\nnvidia_modeset\nnvidia\nvirtio_net\n'))

    def test_a_module_that_is_not_there_fails(self):
        self.assertFalse(self.module('virtio_gpu\nvirtio_net\n'))

    OPTIONS = 'options nvidia NVreg_PreserveVideoMemoryAllocations=1 NVreg_TemporaryFilePath=/var/tmp\n'

    def test_both_options_and_var_tmp_on_the_root_pass(self):
        self.assertTrue(self.suspend(self.OPTIONS + 'options nvidia_drm modeset=1\nbtrfs\n'))

    def test_the_drivers_own_defaults_fail(self):
        self.assertFalse(self.suspend('btrfs\n'))
        self.assertFalse(self.suspend('options nvidia NVreg_PreserveVideoMemoryAllocations=1\nbtrfs\n'))

    def test_var_tmp_in_memory_fails(self):
        self.assertFalse(self.suspend(self.OPTIONS + 'tmpfs\n'))

    def test_a_later_line_that_sets_them_otherwise_fails(self):
        self.assertFalse(self.suspend(self.OPTIONS + 'options nvidia NVreg_TemporaryFilePath=/tmp\nbtrfs\n'))


class LocaleCheck(unittest.TestCase):
    GOOD = "conf en_US.UTF-8\nlang en_US.UTF-8\nhas C\nhas C.utf8\nhas en_US.utf8\nhas POSIX\n"

    def setUp(self):
        checks = {name: (command, ok) for name, command, ok, *_ in boot_checks.CHECKS}
        self.command, self.passes = checks["the person's login has the locale Base sets"]

    def test_the_image_generates_the_locale_that_locale_conf_sets(self):
        script = (rootfs.HERE / 'host/image.sh').read_text()
        self.assertIn('''LOCALE=$(sed -n 's/^LANG=//p' "$R/etc/locale.conf" | tr -d '"')''', script)
        self.assertIn('sed -i "s/^#\\($LOCALE \\)/\\1/" "$R/etc/default/libc-locales"', script)
        self.assertIn('chroot "$R" xbps-reconfigure -f glibc-locales', script)
        self.assertLess(script.index('libc-locales"'), script.index('xbps-reconfigure -f glibc-locales'))
        self.assertLess(script.index('xbps-reconfigure -f glibc-locales'), script.index('mkfs.btrfs'))

    def test_it_asks_a_login_as_the_person_and_reads_what_locale_warns(self):
        self.assertIn('su - "$u"', self.command)
        self.assertIn('locale 2>&1 >/dev/null', self.command)
        self.assertIn('locale -a', self.command)

    def test_the_generated_locale_with_no_warning_passes(self):
        self.assertTrue(self.passes(self.GOOD))

    def test_a_locale_glibc_lacks_fails(self):
        self.assertFalse(self.passes(self.GOOD.replace("has en_US.utf8\n", "") +
                                     "warn locale: Cannot set LC_CTYPE to default locale: No such file or directory\n"))
        self.assertFalse(self.passes(self.GOOD.replace("has en_US.utf8\n", "")))
        self.assertFalse(self.passes(self.GOOD + "warn locale: Cannot set LC_ALL to default locale\n"))

    def test_a_login_without_the_systems_lang_fails(self):
        self.assertFalse(self.passes(self.GOOD.replace("lang en_US.UTF-8", "lang ")))
        self.assertFalse(self.passes(self.GOOD.replace("conf en_US.UTF-8", "conf ")))
        self.assertFalse(self.passes(""))

    def test_glibc_names_a_locale_by_its_charset_in_lowercase_without_dashes(self):
        self.assertEqual(boot_checks.glibc_name("en_US.UTF-8"), "en_US.utf8")
        self.assertEqual(boot_checks.glibc_name("de_DE.ISO-8859-15@euro"), "de_DE.iso885915@euro")
        self.assertEqual(boot_checks.glibc_name("C"), "C")


class DesktopArtwork(unittest.TestCase):
    def test_collection_installs_one_copy_of_each_credited_wallpaper_and_notice(self):
        script = image_install_scripts()
        self.assertIn('sh "$REPO_ROOT/base/host/install-originals.sh" "$REPO_ROOT" "$ROOT_ARG"', script)
        source = rootfs.ROOT / 'libs/crowbar-theme/collection'
        originals = (source / 'originals.txt').read_text().splitlines()
        rows = (source / 'community.txt').read_text().splitlines()
        community = {family: notices for family, *notices in map(str.split, rows)}
        self.assertEqual(originals, sorted(originals))
        self.assertEqual(rows, sorted(rows))
        self.assertEqual((len(originals), len(rows), len(community)), (7, 8, 8))
        families = [*originals, *community]
        self.assertCountEqual(families, [p.parent.name for p in source.glob('*/theme.json')])

        licenses = Path('licenses/crowbaros')
        expected = {licenses / 'themes.LICENSE': rootfs.ROOT / 'LICENSE'}
        for name in ('IBMPlexMono-OFL.txt', 'Manrope-OFL.txt'):
            expected[licenses / name] = rootfs.ROOT / 'libs/crowbar-ui/fonts' / name
        for family in families:
            folder = source / family
            data = json.loads((folder / 'theme.json').read_text())
            files = [Path('theme.json')]
            for artwork in data['wallpapers'].values():
                self.assertEqual(artwork['license'], 'MIT')
                files.append(Path('wallpapers') / artwork['file'])
            if family in community:
                notices = [p.relative_to(folder) for pattern in ('NOTICES*', 'LICENSE*', 'notices/*')
                           for p in folder.glob(pattern) if p.is_file()]
                self.assertTrue(notices, family)
                self.assertCountEqual(notices, map(Path, community[family]))
                files.extend(notices)
            for name in files:
                expected[Path('crowbaros/themes/collection') / family / name] = folder / name

        with tempfile.TemporaryDirectory() as tmp:
            subprocess.run(['sh', rootfs.HERE / 'host/install-originals.sh', rootfs.ROOT, tmp], check=True)
            root = Path(tmp) / 'usr/share'
            self.assertCountEqual([p.relative_to(root) for p in root.rglob('*') if p.is_file()], expected)
            for name, src in expected.items():
                self.assertEqual((root / name).stat().st_mode & 0o777, 0o644, name)
                self.assertEqual((root / name).read_bytes(), src.read_bytes(), name)

    def test_theme_backgrounds_are_large_enough_to_fill_a_display_cleanly(self):
        backgrounds = sorted((rootfs.ROOT / 'base/desktop/themes').glob('*/backgrounds/*.png'))
        self.assertTrue(backgrounds)
        for path in backgrounds:
            header = path.read_bytes()[:24]
            self.assertEqual(header[:8], b'\x89PNG\r\n\x1a\n', path)
            width, height = int.from_bytes(header[16:20], 'big'), int.from_bytes(header[20:24], 'big')
            self.assertGreaterEqual(width, 1920, path)
            self.assertGreaterEqual(height, 1080, path)

    def test_collection_rejects_missing_art_and_missing_or_unsafe_notices(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp) / 'source'
            collection = repo / 'libs/crowbar-theme/collection'
            shutil.copytree(rootfs.ROOT / 'libs/crowbar-theme/collection/catppuccin', collection / 'catppuccin')
            shutil.copytree(rootfs.ROOT / 'libs/crowbar-ui/fonts', repo / 'libs/crowbar-ui/fonts')
            shutil.copy(rootfs.ROOT / 'LICENSE', repo)
            (collection / 'originals.txt').write_text('')
            listing = collection / 'community.txt'
            row = 'catppuccin notices/Catppuccin.txt notices/CrowbarOS.txt\n'
            listing.write_text(row)
            install = ['sh', rootfs.HERE / 'host/install-originals.sh', repo, Path(tmp) / 'root']
            subprocess.run(install, check=True)
            for replacement in ('notices/missing.txt', '../catppuccin/theme.json'):
                with self.subTest(notice=replacement):
                    listing.write_text(row.replace('notices/CrowbarOS.txt', replacement))
                    self.assertNotEqual(subprocess.run(install, capture_output=True).returncode, 0)
            listing.write_text(row)
            next((collection / 'catppuccin/wallpapers').glob('*.webp')).unlink()
            self.assertNotEqual(subprocess.run(install, capture_output=True).returncode, 0)

    def test_themes_share_the_shell_wallpapers(self):
        script = image_install_scripts()
        self.assertIn('cp -a "$DESKTOP/themes/." "$R/usr/share/crowbaros/themes/"', script)
        for name in ('wallpaper.png', 'nightwatch.png', 'quiet-signal.png'):
            installs = [line for line in script.splitlines() if f'/apps/shell/assets/{name}"' in line]
            self.assertEqual(len(installs), 1, name)
            self.assertTrue(installs[0].endswith('"$R/usr/share/crowbaros-shell/"'), name)


class AudioBluetoothAndMpv(unittest.TestCase):
    def test_pipewire_audio_ready_checks_pulse_socket_and_graph(self):
        good = (
            "pulse-socket yes\n"
            "PipeWire 'pipewire-0' [1.6.10, crowbar@crowbaros]\n"
            "Audio\n"
            " ├─ Sinks:\n"
            " │  * 34. Dummy Output [vol: 1.00]\n"
            "Clients:\n"
            "   32. WirePlumber [1.6.10]\n"
        )
        self.assertTrue(boot_checks.pipewire_audio_ready(good))
        self.assertFalse(boot_checks.pipewire_audio_ready(good.replace("pulse-socket yes", "pulse-socket no")))
        self.assertFalse(boot_checks.pipewire_audio_ready(good.replace("WirePlumber", "other")))

    def test_bluetooth_reachable_requires_service_and_dbus_reply(self):
        good = (
            "run: /var/service/bluetoothd: (pid 611) 18s\n"
            "dbus-exit 0\n"
            "method return time=1.0 sender=:1.4 -> destination=:1.9\n"
            "   array [\n"
            "   ]\n"
        )
        self.assertTrue(boot_checks.bluetooth_reachable(good))
        self.assertFalse(boot_checks.bluetooth_reachable(good.replace("dbus-exit 0", "dbus-exit 1")))
        self.assertFalse(boot_checks.bluetooth_reachable(good.replace("run: ", "down: ")))

    def test_viewer_media_defaults_ready_checks_mime_version_conf_and_libs(self):
        good = (
            "video com.crowbaros.Viewer.desktop\n"
            "audio com.crowbaros.Viewer.desktop\n"
            "mpv mpv v0.42.0 Copyright © 2000-2026 mpv/MPlayer/mplayer2 projects\n"
            "conf yes\n"
            "libmpv yes\n"
            "\tlibpipewire-0.3.so.0 => /usr/lib/libpipewire-0.3.so.0 (0x00007f00)\n"
        )
        self.assertTrue(boot_checks.viewer_media_defaults_ready(good))
        self.assertFalse(boot_checks.viewer_media_defaults_ready(good.replace("video com.crowbaros.Viewer.desktop", "video vlc.desktop")))
        self.assertFalse(boot_checks.viewer_media_defaults_ready(good.replace("audio com.crowbaros.Viewer.desktop", "audio ")))
        self.assertFalse(boot_checks.viewer_media_defaults_ready(good.replace("conf yes", "conf no")))
        self.assertFalse(boot_checks.viewer_media_defaults_ready(good.replace("libmpv yes", "libmpv no")))
        self.assertFalse(boot_checks.viewer_media_defaults_ready(good.replace("com.crowbaros.Viewer.desktop", "mpv.desktop")))
        self.assertFalse(boot_checks.viewer_media_defaults_ready(good + "\tlibfoo.so => not found\n"))
        self.assertFalse(boot_checks.viewer_media_defaults_ready(
            good.replace("mpv mpv v0.42.0 Copyright © 2000-2026 mpv/MPlayer/mplayer2 projects",
                         "mpv Error parsing option osd-color (option requires parameter)")))

    def test_mpv_conf_quotes_hash_colors(self):
        conf = (rootfs.HERE / 'desktop/mpv.conf').read_text()
        for line in conf.splitlines():
            stripped = line.strip()
            if not stripped or stripped.startswith('#'):
                continue
            self.assertNotIn('=#', stripped, f'unquoted # in mpv.conf: {line}')

    def test_agent_sign_in_desktop_entry_runs_login_in_foot_and_is_installed(self):
        entry = (rootfs.HERE / 'desktop/com.crowbaros.AgentSignIn.desktop').read_text()
        self.assertIn('[Desktop Entry]', entry)
        self.assertIn('Type=Application', entry)
        self.assertIn('NoDisplay=true', entry)
        self.assertIn('Terminal=false', entry)
        self.assertIn('Exec=foot ', entry)
        self.assertIn('/usr/local/bin/crowbar-agent login', entry)
        image_sh = image_install_scripts()
        self.assertIn('com.crowbaros.AgentSignIn.desktop', image_sh)

    def test_foot_ini_carries_pipe_bindings_and_helper_is_installed(self):
        foot_ini = (rootfs.HERE / 'desktop/foot.ini').read_text()
        self.assertIn('[key-bindings]', foot_ini)
        self.assertIn(boot_checks.FOOT_PIPE_VISIBLE, foot_ini)
        self.assertIn(boot_checks.FOOT_PIPE_SCROLLBACK, foot_ini)
        helper = (rootfs.HERE / 'desktop/crowbar-foot-pipe').read_text()
        self.assertIn('exec /usr/local/bin/crowbar-lever foot-pipe "$@"', helper)
        image_sh = image_install_scripts()
        self.assertIn('install_bin 755 "$DESKTOP/crowbar-foot-pipe" "$R/usr/local/bin/crowbar-foot-pipe"', image_sh)

    def test_gtk_3_prefers_dark_before_an_appearance_is_saved(self):
        settings = (rootfs.HERE / 'desktop/gtk-3.0-settings.ini').read_text()
        self.assertEqual('[Settings]\ngtk-application-prefer-dark-theme=true\n', settings)
        image_sh = image_install_scripts()
        self.assertIn('install -D -m 644 "$DESKTOP/gtk-3.0-settings.ini" "$R/etc/gtk-3.0/settings.ini"', image_sh)

    def test_foot_pipe_bindings_boot_check_parser(self):
        good = "\n".join([
            "helper-exec yes",
            f"cfg {boot_checks.FOOT_PIPE_VISIBLE}",
            f"cfg {boot_checks.FOOT_PIPE_SCROLLBACK}",
            "check-config-rc 0",
        ])
        self.assertTrue(boot_checks.foot_pipe_bindings_ready(good))
        self.assertFalse(boot_checks.foot_pipe_bindings_ready(good.replace("helper-exec yes", "helper-exec no")))
        self.assertFalse(boot_checks.foot_pipe_bindings_ready(good.replace("check-config-rc 0", "check-config-rc 1")))
        self.assertFalse(boot_checks.foot_pipe_bindings_ready(good.replace(boot_checks.FOOT_PIPE_VISIBLE, "cfg other")))
        self.assertFalse(
            boot_checks.foot_pipe_bindings_ready(good.replace(boot_checks.FOOT_PIPE_SCROLLBACK, "cfg other"))
        )


class SharedVmHelpers(unittest.TestCase):
    def test_ssh_args_multiplexes_when_control_dir_exists(self):
        with tempfile.TemporaryDirectory() as temporary:
            sock = vm.ssh_control_path(temporary, 'root')
            args = vm.ssh_args(Path('/key'), 22240, Path('/kh'), 'root', control_path=sock)
            self.assertIn('ControlMaster=auto', args)
            self.assertIn(f'ControlPath={sock}', args)
            missing = vm.ssh_control_path(Path(temporary) / 'missing', 'root')
            plain = vm.ssh_args(Path('/key'), 22240, Path('/kh'), 'root', control_path=missing)
            self.assertNotIn('ControlMaster=auto', plain)

    def test_pid_running_and_stop_guest_lifecycle(self):
        with tempfile.TemporaryDirectory() as tmp:
            pidfile = Path(tmp) / 'qemu.pid'
            self.assertFalse(vm.pid_running(pidfile))
            pidfile.write_text(f'{os.getpid()}\n')
            self.assertTrue(vm.pid_running(pidfile))
            running = [True]
            fallback = []
            result = vm.stop_guest(
                pidfile,
                lambda: running[0],
                lambda: True,
                lambda pid: (fallback.append(pid), running.__setitem__(0, False)),
                grace_steps=1,
                fallback_steps=2,
                interval=0,
            )
            self.assertEqual(result, (os.getpid(), True))
            self.assertEqual(fallback, [os.getpid()])
            self.assertFalse(pidfile.exists())

    def test_stop_guest_skips_grace_wait_when_poweroff_not_sent_and_reports_runaway(self):
        with tempfile.TemporaryDirectory() as tmp:
            pidfile = Path(tmp) / 'qemu.pid'
            pidfile.write_text(f'{os.getpid()}\n')
            sleeps = []
            fallback = []
            result = vm.stop_guest(
                pidfile,
                lambda: True,
                lambda: False,
                lambda pid: fallback.append(pid),
                grace_steps=100,
                fallback_steps=3,
                interval=0.2,
                sleep_fn=sleeps.append,
            )
            self.assertEqual(result, (os.getpid(), False))
            self.assertEqual(fallback, [os.getpid()])
            self.assertEqual(len(sleeps), 3)
            self.assertTrue(pidfile.exists())

    def test_stop_guest_rechecks_liveness_after_final_sleep(self):
        with tempfile.TemporaryDirectory() as tmp:
            pidfile = Path(tmp) / 'qemu.pid'
            pidfile.write_text('12345\n')
            alive = [True]
            fallback = []

            def exit_during_sleep(_interval):
                alive[0] = False

            result = vm.stop_guest(
                pidfile,
                lambda: alive[0],
                lambda: True,
                lambda pid: fallback.append(pid),
                grace_steps=1,
                fallback_steps=1,
                interval=0,
                sleep_fn=exit_during_sleep,
            )
            self.assertEqual(result, (12345, True))
            self.assertEqual(fallback, [])
            self.assertFalse(pidfile.exists())

            pidfile.write_text('12345\n')
            alive = [True]
            result = vm.stop_guest(
                pidfile,
                lambda: alive[0],
                lambda: False,
                lambda pid: fallback.append(pid),
                grace_steps=1,
                fallback_steps=1,
                interval=0,
                sleep_fn=exit_during_sleep,
            )
            self.assertEqual(result, (12345, True))
            self.assertEqual(fallback, [12345])
            self.assertFalse(pidfile.exists())

    def test_void_base_stop_falls_back_to_sigterm_and_errors_if_guest_stays_alive(self):
        with tempfile.TemporaryDirectory() as tmp:
            pidfile = Path(tmp) / 'qemu.pid'
            paths = patch.multiple(void_base, WORK=Path(tmp), SSH_CONTROLS=Path(tmp) / 'controls')
            paths.start()
            self.addCleanup(paths.stop)
            pidfile.write_text('424242\n')
            killed = []
            running_state = [True]

            def fake_kill(pid, sig):
                killed.append((pid, sig))
                running_state[0] = False

            with patch.object(void_base, 'PIDFILE', pidfile), \
                    patch.object(void_base, 'running', lambda: running_state[0]), \
                    patch.object(void_base, 'ssh_up', lambda: False), \
                    patch.object(void_base, 'monitor', side_effect=OSError('monitor gone')), \
                    patch.object(void_base.os, 'kill', side_effect=fake_kill), \
                    patch.object(vm.time, 'sleep', lambda _s: None):
                void_base.stop()
            self.assertEqual(killed, [(424242, void_base.signal.SIGTERM)])
            self.assertFalse(pidfile.exists())

            pidfile.write_text('424242\n')
            with patch.object(void_base, 'PIDFILE', pidfile), \
                    patch.object(void_base, 'running', lambda: True), \
                    patch.object(void_base, 'ssh_up', lambda: False), \
                    patch.object(void_base, 'monitor', side_effect=OSError('monitor gone')), \
                    patch.object(void_base.os, 'kill', lambda _p, _s: None), \
                    patch.object(vm.time, 'sleep', lambda _s: None):
                with self.assertRaises(SystemExit) as error:
                    void_base.stop()
            self.assertIn('424242', str(error.exception))
            self.assertTrue(pidfile.exists())

    def test_wait_for_raises_when_guest_exits_early(self):
        with self.assertRaises(RuntimeError) as error:
            vm.wait_for(lambda: False, lambda: False, timeout=1, what='SSH', serial_log='serial.log', interval=0)
        self.assertIn('QEMU exited', str(error.exception))

    def test_check_preserves_hash_error_if_stop_fails(self):
        with patch.dict(os.environ, CROWBAR_CAPACITY='off'), \
                patch.object(void_base.image, 'preflight', lambda **_kw: None), \
                patch.object(void_base.image, 'build', lambda **_kw: None), \
                patch.object(void_base, 'boot', lambda **_kw: 1.0), \
                patch.object(void_base, 'sha256', side_effect=OSError('I/O error')), \
                patch.object(void_base, 'stop', side_effect=SystemExit('The guest (pid 99) is still running')):
            with self.assertRaises(SystemExit) as error:
                void_base.check()
        self.assertIn('Could not hash', str(error.exception))

    def test_the_guest_is_followed_as_soon_as_it_is_launched(self):
        space = Mock()
        with tempfile.TemporaryDirectory() as temporary, \
                patch.object(void_base, 'PIDFILE', Path(temporary) / 'pid') as pidfile, \
                patch.object(void_base, 'launch', lambda *_a: 0.0), \
                patch.object(void_base, 'wait_for', side_effect=RuntimeError('no login')):
            pidfile.write_text('42\n')
            with self.assertRaises(RuntimeError):
                void_base.boot(space=space)
        space.follow.assert_called_once_with(42)


class VendorAppsChecks(unittest.TestCase):
    """Vendor apps in Base: the image ships the `crowbar`
    command and the recipes, and the boot checks run `crowbar vendor-apps` as
    the person and as root."""
    NAME = 'crowbar vendor-apps installs, lists, and removes a tool as the person, from a stand-in release'
    ROOT = 'crowbar vendor-apps refuses to install or list as root'
    HOME = '/home/crowbar'
    GOOD = (f'uid {image.PERSON_UID}\n'
            'shipped root 644\n'
            'install-rc 0\n'
            f'install-out Using your recipe {HOME}/.config/crowbaros/recipes/crowbar-check-tool.toml.\n'
            "install-out Crowbar Check Tool: A stand-in tool for Base's boot check\n"
            'install-out   Origin:  http://127.0.0.1:40123/repos/stand-in/tool, release v1.0.0\n'
            'install-out   File:    tool.tar.gz\n'
            f"install-out   SHA-256: {'3' * 64} (the checksum its release gives the file)\n"
            'install-out Downloading http://127.0.0.1:40123/download/tool.tar.gz\n'
            'install-out The download matches its SHA-256.\n'
            'install-out No signature was checked: crowbar vendor-apps checks none yet.\n'
            'install-out Installed crowbar-check-tool in ~/.local/share/crowbaros/apps/crowbar-check-tool.\n'
            'install-out Linked ~/.local/bin/crowbar-check-tool.\n'
            'install-out Installed crowbar-check-tool (crowbar-check-tool 1.0.0).\n'
            'run crowbar-check-tool 1.0.0\n'
            f'link {HOME}/.local/share/crowbaros/apps/crowbar-check-tool/tool\n'
            f'home {HOME}\n'
            "list crowbar-check-tool  installed (crowbar-check-tool 1.0.0)  person         "
            "Crowbar Check Tool: A stand-in tool for Base's boot check\n"
            'remove-rc 0\n'
            'data kept\n'
            "void Void's repositories carry ripgrep: install it with `sudo xbps-install ripgrep`.\n"
            'done\n')

    def setUp(self):
        self.checks = {name: (command, ok, as_person) for name, command, ok, *as_person in boot_checks.CHECKS}

    def test_the_image_can_register_and_open_vendor_app_links(self):
        self.assertIn('desktop-file-utils', rootfs.CFG['packages'])
        self.assertIn('glib', rootfs.CFG['packages'])

    def test_void_ghostty_reads_shared_defaults_without_the_appimage_only_options(self):
        folder = rootfs.HERE / 'desktop/ghostty'
        shared = (folder / 'config').read_text().splitlines()
        self.assertNotIn('async-backend = epoll', shared)
        self.assertIn('shell-integration-features = no-cursor', shared)
        self.assertIn('adw-toolbar-style = flat', shared)
        self.assertIn("gtk-titlebar = false", shared)
        for direction in ('up', 'down', 'left', 'right'):
            self.assertIn(f'keybind = super+control+shift+alt+{direction}=resize_split:{direction},100', shared)
        self.assertEqual((folder / 'config.ghostty').read_text().splitlines(), [
            'shell-integration-features = no-cursor,ssh-env',
            'async-backend = epoll',
        ])
        script = (rootfs.HERE / 'host/image.sh').read_text()
        guard = 'if [ ! -e "$config/ghostty/config" ] && [ ! -e "$config/ghostty/config.ghostty" ]; then'
        self.assertIn(guard, script)
        seed = script.split(guard, 1)[1].split('\nfi', 1)[0]
        for name in ('config', 'config.ghostty'):
            self.assertIn(f'"$DESKTOP/ghostty/{name}" "$config/ghostty/{name}"', seed)

    def test_the_image_ships_the_program_and_the_recipes_as_root_s(self):
        self.assertEqual(image.PROGRAMS['crowbar'], 'libs/crowbar-actions/cli')
        self.assertNotIn('crowbar-install', image.PROGRAMS)
        self.assertNotIn('libs/crowbar-vendor-apps', image.PROGRAMS.values())
        self.assertTrue((rootfs.ROOT / 'libs/crowbar-actions/recipes/codex.toml').is_file())
        script = image_install_scripts()
        self.assertIn('install -d "$R/usr/share/crowbaros/recipes"', script)
        self.assertIn('install -m 644 "$REPO_ROOT"/libs/crowbar-actions/recipes/*.toml "$R/usr/share/crowbaros/recipes/"',
                      script)

        for file in ('ghostty.png', 'codex.svg', 'icons.LICENSE'):
            self.assertTrue((rootfs.ROOT / 'libs/crowbar-actions/recipes' / file).is_file())
            self.assertIn(f'install -m 644 "$REPO_ROOT"/libs/crowbar-actions/recipes/*.{file.split(".")[1]} "$R/usr/share/crowbaros/recipes/"',
                          script)
        self.assertIn('install -m 644 "$REPO_ROOT/libs/crowbar-actions/recipes/ICONS.md" "$R/usr/share/crowbaros/recipes/"',
                      script)

    def test_the_names_of_voids_apps_are_the_pinned_ones(self):
        with (patch.object(rootfs, 'pinned', return_value=Path('/unpacked')) as pinned,
              patch.object(image, 'check_catalog_pictures') as check):
            self.assertEqual(image.void_apps(), Path('/unpacked'))
        check.assert_called_once_with(Path('/unpacked'))
        url, digest = rootfs.CFG['void_apps_url'], rootfs.CFG['void_apps_sha256']
        pinned.assert_called_once_with('void-apps', url, digest, 'apps.json')
        self.assertRegex(url, r'^https://github\.com/crowbaros/crowbaros/releases/download/void-apps-[\d-]+/void-apps\.tar\.xz$')
        self.assertRegex(digest, r'^[0-9a-f]{64}$')

    def test_names_that_give_an_app_of_the_catalog_another_apps_picture_are_refused(self):
        app = {'package': 'syncthing', 'entry': 'syncthing-start.desktop', 'icon': 'syncthing.png'}
        page = {'package': 'syncthing', 'entry': 'syncthing-ui.desktop', 'icon': 'syncthing--syncthing-ui.png'}
        swapped = [app | {'icon': page['icon']}, page | {'icon': app['icon']}]
        with tempfile.TemporaryDirectory() as folder:
            names, recipes = Path(folder) / 'names', Path(folder) / 'recipes'
            (names / 'icons').mkdir(parents=True)
            recipes.mkdir()
            shipped = rootfs.ROOT / 'libs/crowbar-actions/recipes'
            for name in ('syncthing.toml', 'tailscale.toml', 'docker.toml', 'slack.toml'):
                shutil.copy(shipped / name, recipes)

            def check(rows):
                (names / 'apps.json').write_text(json.dumps({'schema': 1, 'apps': rows}))
                image.check_catalog_pictures(names, recipes)

            with self.assertRaisesRegex(SystemExit, 'syncthing'):
                check([app, page])
            (names / 'icons/syncthing.png').write_bytes(b'')
            check([app, page])
            for rows in (swapped, [page], [app | {'icon': None}, page], [app | {'package': 'another'}, page]):
                with self.assertRaisesRegex(SystemExit, 'syncthing-start.desktop'):
                    check(rows)
            (recipes / 'syncthing.svg').write_text('')
            check(swapped)

    def test_the_check_runs_as_the_person_and_the_root_check_as_root(self):
        command, _, as_person = self.checks[self.NAME]
        self.assertEqual(as_person, ['person'])
        self.assertEqual(command, (rootfs.HERE / 'checks/vendor_apps_check.sh').read_text())
        self.assertIn('</dev/null', command)
        self.assertNotIn('sudo', command.replace('sudo xbps-install', ''))
        command, _, as_person = self.checks[self.ROOT]
        self.assertEqual(as_person, [])
        self.assertEqual(
            command,
            '/usr/local/bin/crowbar vendor-apps install crowbar-check-tool </dev/null 2>&1; echo "install-rc $?"; '
            '/usr/local/bin/crowbar vendor-apps list </dev/null 2>&1; echo "list-rc $?"')

    def test_the_check_installs_lists_and_removes_through_the_crowbar_command(self):
        command, _, _ = self.checks[self.NAME]
        self.assertIn('PROGRAM=${CROWBAR:-/usr/local/bin/crowbar}\n', command)
        for sent in ('out=$("$PROGRAM" vendor-apps install "$NAME" </dev/null 2>&1)\necho "install-rc $?"\n',
                     '"$PROGRAM" vendor-apps list </dev/null 2>&1 | grep "^$NAME ")',
                     'out=$("$PROGRAM" vendor-apps remove "$NAME" </dev/null 2>&1)\necho "remove-rc $?"\n',
                     '"$PROGRAM" vendor-apps install ripgrep </dev/null 2>&1 | grep "Void\'s repositories")'):
            with self.subTest(sent=sent):
                self.assertIn(sent, command)
        self.assertEqual(command.count('"$PROGRAM"'), 4)
        for name, command, *_ in boot_checks.CHECKS:
            with self.subTest(check=name):
                self.assertNotIn('crowbar-install', name)
                self.assertNotIn('crowbar-install', command)

    def test_the_update_check_keeps_a_new_release_as_ready_and_installs_nothing(self):
        name = ("the update check keeps a stand-in tool's new release as ready, sending no notification "
                "and installing nothing")
        command, ok, as_person = self.checks[name]
        self.assertEqual(command, (rootfs.HERE / 'checks/vendor_updates_check.sh').read_text())
        self.assertEqual(as_person, [])
        good = ('install-rc 0\n'
                'check crowbar-check-tool: v2.0.0 is available; crowbar-check-tool 1.0.0 is installed.\n'
                'ready v2.0.0\n'
                f'owner {image.PERSON_UID} 600\n'
                'cards 0\nfetched 0\nrun crowbar-check-tool 1.0.0\nprocess 1\n'
                'updated crowbar-check-tool 2.0.0\nleft []\ndone\n')
        self.assertTrue(ok(good))
        for before, after in (
                ('install-rc 0', 'install-rc 1'),
                ('v2.0.0 is available', 'v1.0.0 is available'),
                ('check crowbar-check-tool: v2.0.0', 'check crowbar-check-tool is up to date.\nx'),
                ('ready v2.0.0', 'ready '),
                ('ready v2.0.0', 'ready v1.0.0'),
                (f'owner {image.PERSON_UID} 600', f'owner {image.PERSON_UID} 644'),
                (f'owner {image.PERSON_UID} 600', 'owner 0 600'),
                ('cards 0', 'cards 1'),
                ('fetched 0', 'fetched 1'),
                ('run crowbar-check-tool 1.0.0', 'run crowbar-check-tool 2.0.0'),
                ('process 1', 'process 0'),
                ('updated crowbar-check-tool 2.0.0', 'updated crowbar-check-tool 1.0.0'),
                ('left []', 'left [v2.0.0]'),
                ('done\n', '')):
            with self.subTest(before=before, after=after):
                self.assertIn(before, good)
                self.assertFalse(ok(good.replace(before, after, 1)))

    def test_the_vendor_apps_check_replaces_the_old_installer_check(self):
        self.assertTrue((rootfs.HERE / 'checks/vendor_apps_check.sh').is_file())
        self.assertFalse((rootfs.HERE / 'checks/crowbar_install_check.sh').exists())

    def test_what_the_person_s_install_should_show_passes(self):
        _, ok, _ = self.checks[self.NAME]
        self.assertTrue(ok(self.GOOD))

    def test_a_step_that_went_wrong_fails(self):
        _, ok, _ = self.checks[self.NAME]
        for before, after in (
                (f'uid {image.PERSON_UID}', 'uid 0'),
                ('shipped root 644', 'shipped crowbar 644'),
                ('shipped root 644', 'shipped root 666'),
                ('install-rc 0', 'install-rc 1'),
                ('Using your recipe', 'Using the recipe'),
                ("(the checksum its release gives the file)", '(nowhere)'),
                ('The download matches its SHA-256.', 'The download was not checked.'),
                ('install-out No signature was checked', 'install-out A signature was checked'),
                ('install-out Linked', 'install-out Password: \ninstall-out Linked'),
                ("install-out Crowbar Check Tool: A stand-in tool", "install-out Downloading early\ninstall-out Crowbar Check Tool: A stand-in tool"),
                ('run crowbar-check-tool 1.0.0', 'run '),
                (f'link {self.HOME}/.local/share/crowbaros/apps/', 'link /opt/'),
                ('list crowbar-check-tool  installed (crowbar-check-tool 1.0.0)', 'list '),
                ('list crowbar-check-tool  installed (crowbar-check-tool 1.0.0)', 'list crowbar-check-tool  available'),
                ('list crowbar-check-tool  installed (crowbar-check-tool 1.0.0)',
                 'list crowbar-check-tool  installed (no version: it does not run)'),
                ('(crowbar-check-tool 1.0.0)  person ', '(crowbar-check-tool 1.0.0)  shipped'),
                ('remove-rc 0', 'remove-rc 1'),
                ('data kept', 'data '),
                ('data kept', 'left link\ndata kept'),
                ('data kept', 'left folder\ndata kept'),
                ("void Void's repositories carry ripgrep", "void Void's repositories do not carry ripgrep"),
                ('done\n', '')):
            with self.subTest(before=before, after=after):
                self.assertIn(before, self.GOOD)
                self.assertFalse(ok(self.GOOD.replace(before, after, 1)))
        self.assertFalse(ok(''))

    def test_root_is_refused(self):
        _, ok, _ = self.checks[self.ROOT]
        said = ('crowbar: permission-denied: crowbar vendor-apps runs as the person, never as root: '
                'it asks for what an app needs root for\n')
        refused = f'{said}install-rc 5\n{said}list-rc 5\n'
        self.assertTrue(ok(refused))
        for before, after in (
                ('install-rc 5', 'install-rc 0'),
                ('install-rc 5', 'install-rc 2'),
                ('list-rc 5', 'list-rc 0'),
                (f'{said}install-rc 5', 'Installed crowbar-check-tool (crowbar-check-tool 1.0.0).\ninstall-rc 5'),
                (f'{said}install-rc 5',
                 'crowbar: invalid-input: there is no recipe for crowbar-check-tool\ninstall-rc 5'),
                (f'{said}list-rc 5', 'No vendor apps known.\nlist-rc 5'),
                ('permission-denied: ', 'io-error: '),
                (': it asks for what an app needs root for', '')):
            with self.subTest(before=before, after=after):
                self.assertIn(before, refused)
                self.assertFalse(ok(refused.replace(before, after, 1)))
        self.assertFalse(ok(''))


class SystemCopyChecks(unittest.TestCase):
    NAME = 'the person acts as root in a copy of the system and the real one stays as it was'
    DIGEST = 'ab' * 32

    def sample(self, **overrides):
        lines = dict(boot_checks.SYSTEM_COPY_LINES, holds='68051', unreadable='14',
                     digest=f'{self.DIGEST} {self.DIGEST}')
        lines.update({name.replace('_', '-'): value for name, value in overrides.items()})
        return ''.join(f'{name} {value}\n' for name, value in lines.items())

    def test_the_check_runs_as_the_person_and_is_the_script(self):
        [(command, ok, as_person)] = [(command, ok, as_person) for name, command, ok, *as_person
                                      in boot_checks.CHECKS if name == self.NAME]
        self.assertEqual(command, (rootfs.HERE / 'checks/system_copy_check.sh').read_text())
        self.assertEqual(as_person, ['person'])
        self.assertTrue(ok(self.sample()))
        self.assertNotIn('sudo', command)

    def test_every_line_the_script_prints_is_held(self):
        script = (rootfs.HERE / 'checks/system_copy_check.sh').read_text()
        printed = set(re.findall(r'^ *echo "([a-z-]+)[ $]', script, re.M))
        printed |= set(re.findall(r'^print\("([a-z]+)"', script, re.M))
        printed = printed - {'stopped-'} | {'stopped-TERM', 'stopped-KILL'}
        held = {line.split(' ', 1)[0] for line in self.sample().splitlines()}
        self.assertEqual(printed, held)

    def test_it_fails_when_any_line_is_wrong_missing_or_said_twice(self):
        good = self.sample()
        self.assertFalse(boot_checks.a_system_copy_leaves_the_system_alone(''))
        for line in good.splitlines(keepends=True):
            name = line.split(' ', 1)[0]
            for bad in (good.replace(line, ''), good.replace(line, f'{name} wrong\n'), good + line):
                self.assertFalse(boot_checks.a_system_copy_leaves_the_system_alone(bad), bad)
        for bad in ({'digest': f'{self.DIGEST} {"cd" * 32}'}, {'digest': 'None None'},
                    {'holds': '0'}, {'unreadable': '0'}, {'same': 'no'}, {'left': '1'}):
            self.assertFalse(boot_checks.a_system_copy_leaves_the_system_alone(self.sample(**bad)), bad)


class SystemCopyApplyChecks(unittest.TestCase):
    NAME = 'a yes applies what a system copy showed, and a stop partway is on record and undone'
    RECORDED = 'what was applied from a system copy is still on record after a kernel panic'

    def setUp(self):
        self.good = ''.join(f'{name} {value}\n' for name, value in boot_checks.SYSTEM_COPY_APPLY_LINES.items())
        self.good += 'shown This act as root takes your password:\n'
        self.good += ''.join(f'shown {line}\n' for line in boot_checks.SYSTEM_COPY_APPLY_SHOWN)
        self.good += f'shown Password for {image.LAB_ACCOUNT["name"]}:\n'

    def test_the_check_runs_as_the_person_with_their_password(self):
        [(command, ok, as_person)] = [(command, ok, as_person) for name, command, ok, *as_person
                                      in boot_checks.CHECKS if name == self.NAME]
        script = (rootfs.HERE / 'checks/system_copy_apply_check.sh').read_text()
        self.assertEqual(command, f"PASSWORD={shlex.quote(image.LAB_ACCOUNT['password'])}\n{script}")
        self.assertEqual(as_person, ['person'])
        self.assertTrue(ok(self.good))

    def test_every_line_the_script_prints_is_held(self):
        script = (rootfs.HERE / 'checks/system_copy_apply_check.sh').read_text()
        printed = set(re.findall(r'^ *echo "([a-z-]+) ', script, re.M))
        labels = set(re.findall(r'^ *(?:apply|asked) ([a-z]+) (?:yes|no) ', script, re.M))
        printed |= {f'{label}-{end}' for label in labels for end in ('asked', 'rc')} | {'shown'}
        self.assertEqual(printed, {line.split(' ', 1)[0] for line in self.good.splitlines()})

    def test_it_fails_when_any_line_is_wrong_missing_or_said_twice(self):
        ok = boot_checks.a_yes_applies_what_was_shown
        self.assertFalse(ok(''))
        for line in self.good.splitlines(keepends=True):
            name, _, value = line.rstrip('\n').partition(' ')
            if name == 'shown' and value not in boot_checks.SYSTEM_COPY_APPLY_SHOWN:
                continue
            for bad in (self.good.replace(line, '', 1), self.good.replace(line, f'{name} wrong\n', 1),
                        self.good.replace(line, line + line, 1)):
                self.assertFalse(ok(bad), bad)

    def test_the_records_are_read_again_after_the_panic(self):
        [(ok, as_person)] = [(ok, as_person) for name, _, ok, *as_person
                             in boot_checks.AFTER_A_PANIC if name == self.RECORDED]
        self.assertEqual(as_person, ['person'])
        self.assertTrue(ok('applied undone applied undone\n'))
        for bad in ('', 'applied undone applied applying\n', 'applied undone\n'):
            self.assertFalse(ok(bad))


class RootHelperPasswordChecks(unittest.TestCase):
    """Over SSH the person's own act as root takes their password at the
    terminal: the boot check drives `crowbar` as the person over
    SSH, and reads the root helper's log as root."""
    SSH = "over SSH, the person's act as root takes their password at the terminal, and no ask"
    LOG = "the root helper logs which word let the person's act run, and no password"
    GOOD = (f'loginuid {image.PERSON_UID}\n'
            f'uid {image.PERSON_UID}\n'
            'label ssh-check-1764900000\n'
            'no-terminal-rc 4\n'
            'asked 1\n'
            'prompt This act as root takes your password:\n'
            'prompt Create a snapshot\n'
            'prompt A read-only snapshot of the system files. Your home is not in it.\n'
            'prompt Label: ssh-check-1764900000\n'
            f'prompt Password for {image.LAB_ACCOUNT["name"]}:\n'
            'wrong-told 1\n'
            'rc 0\n'
            'echoed 0\n'
            'listed 0\n')
    LOGGED = 'outcome cancelled:caller_disconnected_at_password\noutcome ok:password:wrong=1\nleaked 0\n'

    def setUp(self):
        self.checks = {name: (command, ok, as_person) for name, command, ok, *as_person in boot_checks.CHECKS}

    def test_the_ssh_check_runs_as_the_person_and_the_log_check_as_root(self):
        command, _, as_person = self.checks[self.SSH]
        self.assertEqual(as_person, ['person'])
        self.assertIn(f"PASSWORD={shlex.quote(image.LAB_ACCOUNT['password'])}\n", command)
        self.assertIn(f'WRONG={boot_checks.ROOT_HELPER_WRONG_PASSWORD}\n', command)
        self.assertNotEqual(boot_checks.ROOT_HELPER_WRONG_PASSWORD, image.LAB_ACCOUNT['password'])
        self.assertTrue(command.endswith((rootfs.HERE / 'checks/root_helper_password_check.sh').read_text()))
        self.assertFalse([line for line in command.splitlines() if 'sudo' in line and not line.startswith('#')])
        log_command, _, as_root = self.checks[self.LOG]
        self.assertEqual(as_root, [])
        self.assertIn(boot_checks.ROOT_HELPER_WRONG_PASSWORD, log_command)
        names = [name for name, *_ in boot_checks.CHECKS]
        self.assertEqual(names.index(self.LOG), names.index(self.SSH) + 1, 'the log is read after the SSH check')

    def test_what_a_good_run_shows_passes(self):
        self.assertTrue(self.checks[self.SSH][1](self.GOOD))
        self.assertTrue(self.checks[self.LOG][1](self.LOGGED))

    def test_an_ask_on_the_desktop_an_echo_or_a_password_in_a_log_fails(self):
        ok = self.checks[self.SSH][1]
        for wrong in [
            ('loginuid 1003', 'loginuid 4294967295'),     # unset loginuid (no SSH session)
            ('no-terminal-rc 4', 'no-terminal-rc 0'),
            ('asked 1', 'asked 0'),
            ('prompt Label: ssh-check-1764900000\n', ''),
            ('prompt Create a snapshot\n', 'prompt action: snapshots create\n'),
            ('wrong-told 1', 'wrong-told 0'),
            ('echoed 0', 'echoed 1'),
            ('rc 0', 'rc 5'),
            ('listed 0', 'listed 1'),
        ]:
            self.assertFalse(ok(self.GOOD.replace(*wrong)), wrong)
        logged = self.checks[self.LOG][1]
        self.assertFalse(logged(self.LOGGED.replace('leaked 0', 'leaked 1')))
        self.assertFalse(logged(self.LOGGED.replace('ok:password:wrong=1', 'ok')))   # desktop ask instead of password
        self.assertFalse(logged(self.LOGGED.replace('ok:password:wrong=1', 'ok:password')))
        self.assertFalse(logged('outcome ok:password:wrong=1\nleaked 0\n'))
        self.assertFalse(logged(''))


class AppImageChecks(unittest.TestCase):
    """An AppImage in Base: Base names `fuse`, the lab's image
    holds a pinned AppImage runtime, and the boot check runs a small AppImage
    made with it as the person, through FUSE."""
    NAME = 'the person runs an AppImage, its squashfs mounted through FUSE'
    FILE = '/tmp/tmp.Ab12Cd/check.AppImage'
    GOOD = (f'uid {image.PERSON_UID}\n'
            'fusermount root 4755\n'
            'device 666\n'
            'mksquashfs-rc 0\n'
            f'file {FILE}\n'
            'rc 0\n'
            f'run apprun uid {image.PERSON_UID}\n'
            f'run appimage {FILE}\n'
            'run mounted fuse.check.AppImage\n'
            'run payload read through FUSE\n'
            'run appdir /tmp/.mount_checkAbCdEf\n'
            'left 0\n')

    def setUp(self):
        self.checks = {name: (command, ok, as_person) for name, command, ok, *as_person in boot_checks.CHECKS}

    def test_base_names_fuse_and_only_the_lab_s_image_holds_a_pinned_runtime(self):
        self.assertIn('fuse', rootfs.CFG['packages'])
        self.assertIn('squashfs-tools', rootfs.CFG['lab_packages'])
        self.assertNotIn('squashfs-tools', rootfs.CFG['packages'])
        self.assertEqual(len(rootfs.CFG['appimage_runtime_sha256']), 64)
        self.assertTrue(rootfs.CFG['appimage_runtime_url'].startswith(
            'https://github.com/AppImage/type2-runtime/releases/download/'))
        self.assertNotIn('/continuous/', rootfs.CFG['appimage_runtime_url'])
        script = (rootfs.HERE / 'host/image.sh').read_text()
        self.assertIn('install -D -m 644 "$APPIMAGE_RUNTIME" "$R/usr/local/lib/crowbar-lab/appimage-runtime"',
                      script)
        self.assertNotIn('chmod u-s', script)

    def test_the_check_runs_as_the_person_with_no_password(self):
        command, _, as_person = self.checks[self.NAME]
        self.assertEqual(as_person, ['person'])
        self.assertEqual(command, (rootfs.HERE / 'checks/appimage_check.sh').read_text())
        self.assertIn('/usr/local/lib/crowbar-lab/appimage-runtime', command)
        self.assertNotIn('sudo', command)

    def test_what_the_person_s_run_should_show_passes(self):
        _, ok, _ = self.checks[self.NAME]
        self.assertTrue(ok(self.GOOD))

    def test_a_step_that_went_wrong_fails(self):
        _, ok, _ = self.checks[self.NAME]
        for before, after in (
                (f'uid {image.PERSON_UID}\nfusermount', 'uid 0\nfusermount'),
                ('fusermount root 4755', 'fusermount root 755'),
                ('fusermount root 4755', 'fusermount crowbar 4755'),
                ('device 666', 'device 600'),
                ('mksquashfs-rc 0', 'mksquashfs-rc 1'),
                ('rc 0\nrun', 'rc 127\nrun'),
                (f'run apprun uid {image.PERSON_UID}', 'run apprun uid 0'),
                (f'run appimage {self.FILE}', 'run appimage /elsewhere.AppImage'),
                ('run mounted fuse.check.AppImage', 'run mounted '),
                ('run mounted fuse.check.AppImage', 'run mounted squashfs'),
                ('run payload read through FUSE', 'run payload '),
                ('run appdir /tmp/.mount_checkAbCdEf', 'run appdir /tmp/squashfs-root'),
                ('left 0', 'left 1')):
            with self.subTest(before=before, after=after):
                self.assertIn(before, self.GOOD)
                self.assertFalse(ok(self.GOOD.replace(before, after, 1)))
        self.assertFalse(ok(''))
        self.assertFalse(ok('rc 0\nrun fusermount: mount failed: Operation not permitted\n'))


class Launch(unittest.TestCase):
    """`boot` starts QEMU on a fresh copy of the disk."""

    def gpu(self, window):
        argv = self.command(window)
        return argv[argv.index('-device', argv.index('-vga')) + 1]

    def display(self, window):
        argv = self.command(window)
        return argv[argv.index('-display') + 1]

    def command(self, window):
        commands = []
        with tempfile.TemporaryDirectory() as tmp, \
                patch.object(void_base.image, 'preflight'), \
                patch.object(void_base, 'running', return_value=False), \
                patch.object(void_base.vm, 'prepare_disk'), \
                patch.object(void_base.vm, 'close_ssh_controls') as close_ssh_controls, \
                patch.object(void_base, 'run', side_effect=lambda *argv: commands.append(argv)):
            # Redirect launch() paths to tmp so tests never touch .lab/base or live SSH sockets.
            names = ('BASE_DISK', 'DISK', 'NVRAM', 'SERIAL_SOCK', 'SERIAL_LOG', 'MONITOR_SOCK', 'PIDFILE', 'WORK',
                     'SSH_CONTROLS')
            with patch.multiple(void_base, **{name: Path(tmp) / name for name in names}):
                void_base.BASE_DISK.write_bytes(b'seed')
                void_base.launch(window)
                close_ssh_controls.assert_called_once_with(void_base.SSH_CONTROLS)
        return commands[-1]

    def test_the_window_shows_the_one_display_the_tablet_points_at(self):
        self.assertIn('max_outputs=1', self.gpu(window=True))

    def test_without_a_window_the_second_connector_waits_to_be_plugged(self):
        self.assertIn('max_outputs=2', self.gpu(window=False))

    def test_the_window_falls_back_to_the_host_pointer_where_qemu_blanks_it(self):
        self.assertEqual(self.display(window=True), 'gtk,show-cursor=on')

    def test_a_guest_with_no_window_has_no_display(self):
        self.assertEqual(self.display(window=False), 'none')

    def test_void_base_reexports_helpers_for_lab_callers(self):
        self.assertIs(void_base.run, rootfs.run)
        self.assertIs(void_base.sha256, rootfs.sha256)
        self.assertIs(void_base.binaries, image.binaries)
        self.assertIs(void_base.preflight, image.preflight)
        self.assertIs(void_base.qemu, vm.qemu_command)
        self.assertIs(void_base.boot_checks, boot_checks.boot_checks)


class BootModes(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        work = root / 'work'
        work.mkdir()
        self.saved = root / 'vms/base'
        self.firmware = root / 'vars.fd'
        self.firmware.write_bytes(b'firmware')
        self.commands = []

        def run(*args):
            if args[0] == 'cp':
                subprocess.run(args, check=True)
            else:
                self.commands.append(args)

        for p in (
            patch.multiple(void_base, WORK=work, BASE_DISK=work / 'base.raw', DISK=work / 'disk.raw',
                           NVRAM=work / 'nvram.fd', KEY=work / 'id_ed25519', PERSISTENT=self.saved,
                           SERIAL_SOCK=work / 'serial.sock', SERIAL_LOG=work / 'serial.log',
                           MONITOR_SOCK=work / 'monitor.sock', PIDFILE=work / 'qemu.pid',
                           SSH_CONTROLS=root / 'controls', run=run),
            patch.dict(void_base.CFG, firmware_vars=str(self.firmware), disk_gib=0, persistent_disk_gib=0),
            patch.object(void_base.image, 'preflight'),
        ):
            p.start()
            self.addCleanup(p.stop)
        void_base.BASE_DISK.write_bytes(b'seed')
        void_base.KEY.write_bytes(b'test key')

    def test_saved_guest_survives_clean_boot_rebuild_and_removal_of_the_build(self):
        void_base.launch(window=True, persistent=True)
        disk = self.saved / 'disk.raw'
        nvram = self.saved / 'nvram.fd'
        hosts = self.saved / 'known_hosts'
        self.assertEqual(disk.read_bytes(), b'seed')
        self.assertEqual(nvram.read_bytes(), b'firmware')
        self.assertEqual(self.saved.stat().st_mode & 0o777, 0o700)
        for path in (disk, nvram, hosts, self.saved / 'id_ed25519', void_base.SERIAL_LOG):
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
        self.assertIn(f'file={disk},format=raw,if=virtio,cache=writeback', self.commands[-1])
        self.assertIn(f'if=pflash,format=raw,file={nvram}', self.commands[-1])
        self.assertIn('gtk,show-cursor=on,window-close=off', self.commands[-1])
        disk.write_bytes(b'installed')
        nvram.write_bytes(b'boot order')
        hosts.write_bytes(b'pinned')

        void_base.BASE_DISK.write_bytes(b'rebuilt')
        void_base.KEY.write_bytes(b'new key')
        void_base.launch(window=False)
        self.assertEqual(void_base.DISK.read_bytes(), b'rebuilt')
        self.assertEqual(void_base.NVRAM.read_bytes(), b'firmware')
        self.assertIn(str(void_base.KEY), void_base.ssh_args())
        void_base.DISK.write_bytes(b'throw away')
        void_base.NVRAM.write_bytes(b'throw away')
        void_base.launch(window=False)
        self.assertEqual(void_base.DISK.read_bytes(), b'rebuilt')
        self.assertEqual(void_base.NVRAM.read_bytes(), b'firmware')

        void_base.BASE_DISK.unlink()
        void_base.KEY.unlink()
        void_base.launch(window=False, persistent=True)
        self.assertEqual(disk.read_bytes(), b'installed')
        self.assertEqual(nvram.read_bytes(), b'boot order')
        self.assertEqual(hosts.read_bytes(), b'pinned')
        self.assertEqual((self.saved / 'id_ed25519').read_bytes(), b'test key')
        self.assertIn(str(self.saved / 'id_ed25519'), void_base.ssh_args())
        self.assertIn(f'UserKnownHostsFile={hosts}', void_base.ssh_args())
        self.assertIn(f'file={disk},format=raw,if=virtio,cache=writeback', self.commands[-1])

    def test_failed_first_copy_leaves_no_guest_and_incomplete_saved_state_is_never_replaced(self):
        self.firmware.unlink()
        with self.assertRaises(FileNotFoundError):
            void_base.launch(window=False, persistent=True)
        self.assertFalse(self.saved.exists())
        self.firmware.write_bytes(b'firmware')
        self.saved.mkdir(parents=True)
        disk = self.saved / 'disk.raw'
        disk.write_bytes(b'unique')
        with self.assertRaisesRegex(SystemExit, 'incomplete'):
            void_base.launch(window=False, persistent=True)
        self.assertEqual(disk.read_bytes(), b'unique')
        self.assertEqual(self.commands, [])

    def test_an_empty_host_record_allows_first_contact_but_a_missing_record_stops_boot(self):
        void_base.launch(window=False, persistent=True)
        hosts = self.saved / 'known_hosts'
        self.assertEqual(hosts.read_bytes(), b'')
        void_base.launch(window=False, persistent=True)
        hosts.unlink()
        with self.assertRaisesRegex(SystemExit, 'known_hosts'):
            void_base.launch(window=False, persistent=True)
        self.assertFalse(hosts.exists())
        self.assertEqual(len(self.commands), 2)

    def test_an_unavailable_saved_directory_is_not_a_new_guest(self):
        self.saved.parent.mkdir()
        self.saved.symlink_to('absent', target_is_directory=True)
        with patch.object(vm, 'prepare_disk') as prepare, self.assertRaisesRegex(SystemExit, 'incomplete'):
            void_base.launch(window=False, persistent=True)
        prepare.assert_not_called()
        self.assertTrue(self.saved.is_symlink())

    def test_the_persistent_guests_control_sockets_are_private_even_after_a_build(self):
        void_base.WORK.chmod(0o755)
        void_base.launch(window=False, persistent=True)
        for path in (void_base.SERIAL_SOCK, void_base.MONITOR_SOCK):
            self.assertEqual(path.parent.stat().st_mode & 0o777, 0o700)

    def test_each_mode_uses_its_own_disk_size_only_when_creating_the_disk(self):
        with patch.dict(void_base.CFG, disk_gib=1, persistent_disk_gib=2):
            void_base.launch(window=False, persistent=True)
            void_base.launch(window=False)
        self.assertEqual(void_base.DISK.stat().st_size, 1 << 30)
        void_base.launch(window=False, persistent=True)
        self.assertEqual((self.saved / 'disk.raw').stat().st_size, 2 << 30)

    def test_a_running_guest_blocks_both_modes_before_a_copy(self):
        void_base.PIDFILE.write_text(str(os.getpid()))
        void_base.DISK.write_bytes(b'in use')
        for persistent in (True, False):
            with self.assertRaisesRegex(SystemExit, 'already running'):
                void_base.launch(window=False, persistent=persistent)
        self.assertEqual(void_base.DISK.read_bytes(), b'in use')
        self.assertFalse(self.saved.exists())
        self.assertEqual(self.commands, [])

    def test_only_an_explicit_persistent_boot_uses_the_saved_disk(self):
        for flags, persistent in (([], False), (['--clean'], False), (['--persistent'], True)):
            with patch.object(void_base.sys, 'argv', ['base', 'boot', '--window', *flags]), \
                    patch.object(void_base, 'boot') as boot:
                void_base.main()
                boot.assert_called_once_with(window=True, persistent=persistent)
        with patch.object(void_base.sys, 'argv', ['base', 'boot', '--clean', '--persistent']), \
                patch.object(void_base.sys, 'stderr', io.StringIO()), self.assertRaises(SystemExit):
            void_base.main()

    def test_check_cannot_replace_a_running_guest_or_race_another_launch(self):
        with patch.object(void_base.sys, 'argv', ['base', 'check']), patch.object(void_base, 'check') as check:
            with void_base.guest_lock(), self.assertRaisesRegex(SystemExit, 'in progress'):
                void_base.main()
            void_base.PIDFILE.write_text(str(os.getpid()))
            with self.assertRaisesRegex(SystemExit, 'already running'):
                void_base.main()
            check.assert_not_called()

    def test_stop_does_not_cut_power_to_a_persistent_guest_when_ssh_is_down(self):
        void_base.launch(window=False, persistent=True)
        void_base.PIDFILE.write_text(str(os.getpid()))
        with patch.object(void_base, 'ssh_up', return_value=False), patch.object(void_base, 'monitor') as monitor, \
                self.assertRaisesRegex(SystemExit, 'did not power off'):
            void_base.stop()
        monitor.assert_not_called()
        self.assertTrue(void_base.PIDFILE.is_file())

    def test_ssh_as_the_person_uses_the_running_guests_account_and_never_falls_back_to_root(self):
        void_base.launch(window=False, persistent=True)
        void_base.PIDFILE.write_text(str(os.getpid()))
        with patch.object(void_base.sys, 'argv', ['base', 'ssh', '--person', 'crowbar-agent', 'status']), \
                patch.object(void_base, 'ssh') as ssh, patch.object(os, 'execvp') as execute:
            ssh.return_value = subprocess.CompletedProcess([], 0, stdout='person\n')
            void_base.main()
            ssh.assert_called_once_with(f'id -nu {image.PERSON_UID}')
            argv = execute.call_args.args[1]
            self.assertIn(str(self.saved / 'id_ed25519'), argv)
            self.assertEqual(argv[-2:], ['person@127.0.0.1', 'crowbar-agent status'])
            for code, name in ((1, ''), (0, 'root'), (0, '-option')):
                ssh.return_value = subprocess.CompletedProcess([], code, stdout=name)
                with self.assertRaisesRegex(SystemExit, 'desktop account'):
                    void_base.main()
            execute.assert_called_once()

    def test_desktop_account_lookup_reports_ssh_errors_and_timeouts(self):
        failure = subprocess.CompletedProcess([], 255, stdout='', stderr='Host key verification failed.\n')
        with patch.object(void_base, 'ssh', return_value=failure), \
                self.assertRaisesRegex(SystemExit, 'Host key verification failed'):
            void_base.desktop_account()
        with patch.object(void_base, 'ssh', side_effect=subprocess.TimeoutExpired('ssh', 60)), \
                self.assertRaisesRegex(SystemExit, 'Timed out.*SSH'):
            void_base.desktop_account()


class CrowbarActionsChecks(unittest.TestCase):
    """The `crowbar` command in Base: built from libs/crowbar-actions/cli,
    installed at /usr/local/bin/crowbar, and checked by `crowbar describe`."""

    NAME = 'crowbar is on PATH and describes its actions'
    GOOD_CATALOG = {
        'schema_version': 1,
        'actions': [
            {
                'thing': 'system-copy',
                'act': 'apply',
                'mutates': True,
                'needs_root': True,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'system-copy',
                'act': 'undo',
                'mutates': True,
                'needs_root': True,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'system-copy',
                'act': 'applied',
                'mutates': False,
                'needs_root': True,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'system-copy',
                'act': 'create',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'system-copy',
                'act': 'list',
                'mutates': False,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'system-copy',
                'act': 'run',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'system-copy',
                'act': 'changes',
                'mutates': False,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'system-copy',
                'act': 'discard',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'appearance',
                'act': 'get',
                'mutates': False,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'appearance',
                'act': 'set',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'apps',
                'act': 'list',
                'mutates': False,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'apps',
                'act': 'start',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'input',
                'act': 'get',
                'mutates': False,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'input',
                'act': 'set',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'sound',
                'act': 'get',
                'mutates': False,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'sound',
                'act': 'set',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            *({
                'thing': 'bluetooth',
                'act': act,
                'mutates': act != 'get',
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            } for act in ('get', 'set', 'scan', 'pair', 'connect', 'disconnect', 'remove')),
            {
                'thing': 'network',
                'act': 'get',
                'mutates': False,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'network',
                'act': 'set',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'network',
                'act': 'scan',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'network',
                'act': 'connect',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'network',
                'act': 'disconnect',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'network',
                'act': 'forget',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'displays',
                'act': 'list',
                'mutates': False,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'displays',
                'act': 'configure',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'displays',
                'act': 'keep',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'displays',
                'act': 'revert',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'power',
                'act': 'get',
                'mutates': False,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'power',
                'act': 'set',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'power',
                'act': 'restart',
                'mutates': True,
                'needs_root': True,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'power',
                'act': 'off',
                'mutates': True,
                'needs_root': True,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'power',
                'act': 'sleep',
                'mutates': True,
                'needs_root': True,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'snapshots',
                'act': 'list',
                'mutates': False,
                'needs_root': True,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'snapshots',
                'act': 'create',
                'mutates': True,
                'needs_root': True,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'snapshots',
                'act': 'restore',
                'mutates': True,
                'needs_root': True,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'software',
                'act': 'search',
                'mutates': False,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'software',
                'act': 'show',
                'mutates': False,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'software',
                'act': 'install',
                'mutates': True,
                'needs_root': True,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'software',
                'act': 'remove',
                'mutates': True,
                'needs_root': True,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'software',
                'act': 'update',
                'mutates': True,
                'needs_root': True,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'windows',
                'act': 'list',
                'mutates': False,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'workspaces',
                'act': 'show',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'windows',
                'act': 'move',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'windows',
                'act': 'focus',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'windows',
                'act': 'close',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'services',
                'act': 'list',
                'mutates': False,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'services',
                'act': 'show',
                'mutates': False,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'services',
                'act': 'start',
                'mutates': True,
                'needs_root': True,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'services',
                'act': 'stop',
                'mutates': True,
                'needs_root': True,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'services',
                'act': 'restart',
                'mutates': True,
                'needs_root': True,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'vendor-apps',
                'act': 'list',
                'mutates': False,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'vendor-apps',
                'act': 'show',
                'mutates': False,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'vendor-apps',
                'act': 'save',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'vendor-apps',
                'act': 'install',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'vendor-apps',
                'act': 'remove',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'vendor-apps',
                'act': 'update',
                'mutates': True,
                'needs_root': False,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
            {
                'thing': 'diagnostics',
                'act': 'core',
                'mutates': True,
                'needs_root': True,
                'input_schema': {'type': 'object'},
                'output_schema': {'type': 'object'},
            },
        ],
    }

    def setUp(self):
        self.checks = {name: (command, ok, as_person) for name, command, ok, *as_person in boot_checks.CHECKS}

    def test_the_image_builds_and_ships_crowbar(self):
        self.assertEqual(image.binaries()['crowbar'], image.TARGET / 'release/crowbar')
        self.assertEqual(image.PROGRAMS['crowbar'], 'libs/crowbar-actions/cli')

    def test_the_image_builds_and_ships_lever_settings(self):
        self.assertEqual(image.binaries()['crowbaros-lever-settings'],
                         image.TARGET / 'release/crowbaros-lever-settings')
        self.assertEqual(image.PROGRAMS['crowbaros-lever-settings'], 'apps/lever-settings')
        desktop = rootfs.HERE.parent / 'apps/lever-settings/packaging/com.crowbaros.LeverSettings.desktop'
        text = desktop.read_text()
        self.assertIn('Exec=crowbaros-lever-settings %u', text)
        self.assertIn('Name=Lever Settings', text)
        script = image_install_scripts()
        self.assertIn('apps/lever-settings/packaging/com.crowbaros.LeverSettings.desktop', script)
        studio_desktop = rootfs.HERE.parent / 'apps/studio-settings/packaging/com.crowbaros.StudioSettings.desktop'
        self.assertIn('Exec=crowbaros-studio-settings %u', studio_desktop.read_text())

    def test_boot_check_runs_crowbar_describe_as_the_person(self):
        command, ok, as_person = self.checks[self.NAME]
        self.assertEqual(as_person, ['person'])
        self.assertIn('crowbar describe', command)
        good = 'path /usr/local/bin/crowbar\n' + json.dumps(self.GOOD_CATALOG) + '\n'
        self.assertTrue(ok(good))

        self.assertFalse(ok('path /usr/bin/crowbar\n' + json.dumps(self.GOOD_CATALOG) + '\n'))
        self.assertFalse(ok('path /usr/local/bin/crowbar\nnot json\n'))
        bad_ver = dict(self.GOOD_CATALOG, schema_version=2)
        self.assertFalse(ok('path /usr/local/bin/crowbar\n' + json.dumps(bad_ver) + '\n'))
        missing_set = {'schema_version': 1, 'actions': [self.GOOD_CATALOG['actions'][0]]}
        self.assertFalse(ok('path /usr/local/bin/crowbar\n' + json.dumps(missing_set) + '\n'))
        mutating_get = {
            'schema_version': 1,
            'actions': [
                dict(self.GOOD_CATALOG['actions'][0], mutates=True),
                self.GOOD_CATALOG['actions'][1],
            ],
        }
        self.assertFalse(ok('path /usr/local/bin/crowbar\n' + json.dumps(mutating_get) + '\n'))
        self.assertFalse(ok(''))

    def test_sound_refusal_needs_the_conflict_code_and_its_reason(self):
        refused = "Audio device 4294967295 is gone or has changed.\nset-rc 3\n"
        self.assertTrue(boot_checks.crowbar_sound_refuses_a_missing_device(refused))
        for out in ("set-rc 3\n", refused.replace("rc 3", "rc 0"), refused.replace("rc 3", "rc 4"), ""):
            self.assertFalse(boot_checks.crowbar_sound_refuses_a_missing_device(out), out)

    def test_boot_check_requires_sound_get_and_set_with_their_flags(self):
        _, ok, _ = self.checks[self.NAME]
        actions = self.GOOD_CATALOG['actions']
        for act in ('get', 'set'):
            entry = next(a for a in actions if (a['thing'], a['act']) == ('sound', act))
            others = [a for a in actions if a != entry]
            for bad in ([], [dict(entry, needs_root=True)], [dict(entry, mutates=act == 'get')]):
                catalog = dict(self.GOOD_CATALOG, actions=others + bad)
                self.assertFalse(ok('path /usr/local/bin/crowbar\n' + json.dumps(catalog)), (act, bad))

    def test_boot_check_reads_sound_as_the_person_even_with_no_devices(self):
        command, ok, as_person = self.checks['crowbar sound get reads the audio graph as the person']
        self.assertEqual(as_person, ['person'])
        self.assertEqual(command, f'XDG_RUNTIME_DIR=/run/user/{image.PERSON_UID} crowbar sound get --json')
        self.assertTrue(ok('{"outputs":[],"inputs":[]}'))
        device = dict(id=32, name='Studio Speakers', volume_percent=150, muted=False, is_default=True)
        for group in ('outputs', 'inputs'):
            state = {'outputs': [], 'inputs': []}
            state[group] = [device]
            self.assertTrue(ok(json.dumps(state)))
            for bad in (None, {}, dict(device, id=True), dict(device, name=42), dict(device, muted=1),
                        dict(device, is_default='yes'), dict(device, volume_percent=-1),
                        dict(device, volume_percent=151), dict(device, volume_percent=0.5)):
                state[group] = [bad]
                self.assertFalse(ok(json.dumps(state)), (group, bad))
        for invalid in ('', '[]', '{}', '{"outputs":[]}', '{"outputs":[],"inputs":null}'):
            self.assertFalse(ok(invalid))

    def test_boot_check_requires_every_bluetooth_action_with_its_flags(self):
        _, ok, _ = self.checks[self.NAME]
        actions = self.GOOD_CATALOG['actions']
        bluetooth = [a for a in actions if a['thing'] == 'bluetooth']
        self.assertEqual(len(bluetooth), 7)
        for entry in bluetooth:
            others = [a for a in actions if a != entry]
            for bad in ([], [dict(entry, needs_root=True)], [dict(entry, mutates=not entry['mutates'])]):
                catalog = dict(self.GOOD_CATALOG, actions=others + bad)
                self.assertFalse(ok('path /usr/local/bin/crowbar\n' + json.dumps(catalog)), (entry['act'], bad))

    def test_boot_check_requires_each_network_action_with_its_flags(self):
        _, ok, _ = self.checks[self.NAME]
        actions = self.GOOD_CATALOG['actions']
        for entry in [a for a in actions if a['thing'] == 'network']:
            others = [a for a in actions if a != entry]
            for bad in ([], [dict(entry, needs_root=True)], [dict(entry, mutates=not entry['mutates'])]):
                catalog = dict(self.GOOD_CATALOG, actions=others + bad)
                self.assertFalse(ok('path /usr/local/bin/crowbar\n' + json.dumps(catalog)), (entry['act'], bad))

    def test_boot_check_reads_bluetooth_as_the_person_with_no_adapter(self):
        command, ok, as_person = self.checks[
            'crowbar bluetooth get answers as the person on a machine with no adapter']
        self.assertEqual(as_person, ['person'])
        self.assertEqual(command, 'crowbar bluetooth get --json')
        self.assertTrue(ok('{"adapter":null,"devices":[]}\n'))
        for bad in ('', '[]', '{}', '{"adapter":null}', '{"adapter":{},"devices":[]}',
                    '{"adapter":null,"devices":[{}]}', 'crowbar: unavailable: no'):
            self.assertFalse(ok(bad), bad)

    def test_boot_check_needs_bluetooth_set_refused_as_unavailable_with_its_reason(self):
        _, ok, as_person = self.checks['crowbar bluetooth set is refused as unavailable with no adapter']
        self.assertEqual(as_person, ['person'])
        refused = 'crowbar: unavailable: No Bluetooth adapter was found.\nset-rc 4\n'
        self.assertTrue(ok(refused))
        for bad in ('set-rc 4\n', refused.replace('rc 4', 'rc 0'), refused.replace('rc 4', 'rc 3'),
                    'crowbar: unavailable: Bluetooth service (bluetoothd) is not running.\nset-rc 4\n', ''):
            self.assertFalse(ok(bad), bad)

    def test_boot_check_reads_the_network_with_wifi_or_without(self):
        command, ok, as_person = self.checks['crowbar network get reads the interfaces and Wi-Fi as the person']
        self.assertEqual((command, as_person), ('crowbar network get --json', ['person']))
        link = dict(name='eth0', state='up', addresses=['10.0.2.15/24'])
        absent = dict(status='unavailable', reason='No Wi-Fi adapter detected on this machine.')
        present = dict(status='available', adapter='wlan0', powered=False, networks=[])
        for wifi in (absent, present):
            self.assertTrue(ok(json.dumps(dict(ethernet=[link], wifi=wifi))))
        refused = dict(absent, reason='Permission denied by iwd. Your account must belong to the netdev group.')
        stopped = dict(absent, reason='Wi-Fi service (iwd) is not running.')
        silent = dict(absent, reason='Wi-Fi service (iwd) did not answer in time.')
        for wifi in (None, {}, refused, stopped, silent, dict(present, powered=None), dict(present, networks=None)):
            self.assertFalse(ok(json.dumps(dict(ethernet=[link], wifi=wifi))), wifi)
        for ethernet in (None, [None], [dict(link, state='on')], [dict(link, name=1)]):
            self.assertFalse(ok(json.dumps(dict(ethernet=ethernet, wifi=absent))), ethernet)
        for invalid in ('', '[]', '{}'):
            self.assertFalse(ok(invalid))

    def test_joining_an_absent_network_is_a_conflict_or_unavailable_with_its_reason(self):
        _, ok, as_person = self.checks['crowbar network connect refuses a network that is not there']
        self.assertEqual(as_person, ['person'])
        out_of_range = 'crowbar: conflict: CrowbarOS boot check is not in range.\nconnect-rc 3\n'
        no_adapter = 'crowbar: unavailable: No Wi-Fi adapter detected on this machine.\nconnect-rc 4\n'
        off = ("crowbar: unavailable: Wi-Fi is off. Turn it on with 'crowbar network set --powered true'.\n"
               'connect-rc 4\n')
        for out in (out_of_range, no_adapter, off):
            self.assertTrue(ok(out), out)
        for reason in ('Wi-Fi service (iwd) is not running.', 'Wi-Fi service (iwd) did not answer in time.'):
            out = f'crowbar: unavailable: {reason}\nconnect-rc 4\n'
            self.assertFalse(ok(out), out)
        for out in ('', 'connect-rc 3', 'connect-rc 4', out_of_range.replace('rc 3', 'rc 4'),
                    no_adapter.replace('rc 4', 'rc 0'), no_adapter.replace('rc 4', 'rc 5')):
            self.assertFalse(ok(out), out)

    def test_boot_check_needs_the_actions_on_windows_and_workspaces(self):
        _, ok, _ = self.checks[self.NAME]
        actions = self.GOOD_CATALOG['actions']
        for name in [('windows', 'list'), ('workspaces', 'show'), ('windows', 'move'),
                     ('windows', 'focus'), ('windows', 'close')]:
            without = {'schema_version': 1,
                       'actions': [a for a in actions if (a['thing'], a['act']) != name]}
            self.assertFalse(ok('path /usr/local/bin/crowbar\n' + json.dumps(without) + '\n'), name)
        rooted = {'schema_version': 1,
                  'actions': [dict(a, needs_root=True) if (a['thing'], a['act']) == ('windows', 'move') else a
                              for a in actions]}
        self.assertFalse(ok('path /usr/local/bin/crowbar\n' + json.dumps(rooted) + '\n'))
        listing_mutates = {'schema_version': 1,
                           'actions': [dict(a, mutates=True) if (a['thing'], a['act']) == ('windows', 'list') else a
                                       for a in actions]}
        self.assertFalse(ok('path /usr/local/bin/crowbar\n' + json.dumps(listing_mutates) + '\n'))

    def test_boot_check_validates_crowbar_apps_start_and_cgroup_isolation(self):
        name = "crowbar apps list and start run an app through the launcher outside a thread's control group"
        command, ok, as_person = self.checks[name]
        self.assertEqual(as_person, [])
        self.assertIn('crowbar apps list --json', command)
        self.assertIn('crowbar apps start', command)
        uid = str(image.PERSON_UID)
        listed = json.dumps({
            'apps': [
                {'id': 'foot.desktop', 'name': 'Foot', 'description': '', 'mime_types': []},
                {
                    'id': boot_checks.APPS_START_ENTRY,
                    'name': 'Crowbar Apps Check',
                    'description': 'Temporary boot check app',
                    'mime_types': ['text/plain'],
                },
            ]
        })
        started = json.dumps({
            'id': boot_checks.APPS_START_ENTRY,
            'name': 'Crowbar Apps Check',
            'started': True,
            'for': 'person',
        })
        # Calls carrying CROWBAR_THREAD_ID route to Fulcrum's thread socket instead.
        self.assertNotIn('CROWBAR_THREAD_ID=', command)
        good = '\n'.join([
            f'dir {uid} 700',
            f'socket {uid} 600',
            "root-probe refused Only the person's account may make a request",
            'shell-probe error Permission denied',
            'list-rc 0',
            f'list-json {listed}',
            'caller-cgroup 0::/crowbar-lever/threads/t-appscheck000',
            'start-rc 0',
            f'start-json {started}',
            f'app-uid {uid}',
            'app-cgroup 0::/',
            'app-thread unset',
            'app-wayland wayland-0',
            'app-arg1 /tmp/crowbar-apps-check-file',
            'uri-rc 0',
            'uri-arg1 https://example.org/crowbar-check',
            'link-on-file-rc 2',
            'unknown-rc 2',
        ]) + '\n'
        self.assertTrue(ok(good))
        self.assertFalse(ok(good.replace('"for": "person"', '"for": "agent"')))
        in_thread = good.replace('app-cgroup 0::/', 'app-cgroup 0::/crowbar-lever/threads/t-appscheck000')
        self.assertFalse(ok(in_thread))
        leaked_tid = good.replace('app-thread unset', 'app-thread t-appscheck000')
        self.assertFalse(ok(leaked_tid))
        self.assertFalse(ok(good.replace('app-arg1 /tmp/crowbar-apps-check-file', 'app-arg1 unset')))
        self.assertFalse(ok(good.replace('uri-arg1 https://example.org/crowbar-check', 'uri-arg1 unset')))
        self.assertFalse(ok(good.replace('link-on-file-rc 2', 'link-on-file-rc 0')))
        self.assertFalse(ok(good.replace('unknown-rc 2', 'unknown-rc 0')))

    def test_root_helper_max_fulcrum_act_bytes_matches_compositor_ask(self):
        helper_src = (rootfs.HERE / 'helpers/src/root_helper/mod.rs').read_text()
        ask_src = (rootfs.ROOT / 'compositor/src/model/ask_act.rs').read_text()
        helper_match = re.search(r'const MAX_FULCRUM_ACT_BYTES:\s*usize\s*=\s*([^;]+);', helper_src)
        ask_match = re.search(r'const MAX_ACT_BYTES:\s*usize\s*=\s*([^;]+);', ask_src)
        self.assertIsNotNone(helper_match)
        self.assertIsNotNone(ask_match)
        self.assertEqual(helper_match.group(1).strip(), ask_match.group(1).strip())

    def test_root_helper_max_fulcrum_frame_matches_compositor_ask_frame(self):
        helper_src = (rootfs.HERE / 'helpers/src/root_helper/mod.rs').read_text()
        ask_src = (rootfs.ROOT / 'compositor/src/ask/mod.rs').read_text()
        helper_match = re.search(r'const MAX_FULCRUM_FRAME:\s*usize\s*=\s*([^;]+);', helper_src)
        ask_match = re.search(r'pub const MAX_ASK_FRAME:\s*usize\s*=\s*([^;]+);', ask_src)
        self.assertIsNotNone(helper_match)
        self.assertIsNotNone(ask_match)
        self.assertEqual(helper_match.group(1).strip(), ask_match.group(1).strip())


class KernelBootMenu(unittest.TestCase):
    HOOK = Path(__file__).parent / 'system/kernel-boot-menu'

    def run_hook(self, root):
        return subprocess.run([str(self.HOOK), 'linux6.18', '6.18.10_1'], cwd=root,
                              capture_output=True, text=True, check=False)

    def test_the_hook_runs_after_dkms_and_dracut_and_settles_the_root_it_runs_in(self):
        image_sh = image_install_scripts()
        self.assertIn('"$R/etc/kernel.d/post-install/90-crowbar-boot-menu"', image_sh)
        with tempfile.TemporaryDirectory() as root:
            helper = Path(root) / 'usr/local/bin/crowbar-boot-kernel'
            helper.parent.mkdir(parents=True)
            helper.write_text('#!/bin/sh\necho "$@"; pwd\n')
            helper.chmod(0o755)
            done = self.run_hook(root)
            self.assertEqual(done.returncode, 0, done.stderr)
            self.assertEqual(done.stdout.split(), ['--hook', '.', str(Path(root).resolve())])

    def test_the_boot_menu_asks_for_the_nvidia_modules_the_build_checks(self):
        source = (Path(__file__).parent / 'helpers/src/boot_kernel.rs').read_text()
        stated = re.search(r'const NVIDIA_MODULES: \[&str; \d+\] = \[([^\]]+)\];', source)
        self.assertIsNotNone(stated)
        self.assertEqual(tuple(re.findall(r'"([^"]+)"', stated.group(1))), rootfs.NVIDIA_MODULES)

    def test_the_hook_does_nothing_in_a_root_without_base_helpers(self):
        with tempfile.TemporaryDirectory() as root:
            done = self.run_hook(root)
            self.assertEqual((done.returncode, done.stdout), (0, ''))


class StatedInSeveralPlaces(unittest.TestCase):
    def test_the_persons_user_id_and_each_socket_path_are_the_same_wherever_they_are_stated(self):
        def said(path, pattern, form='{}'):
            values = re.findall(pattern, (rootfs.ROOT / path).read_text(), re.MULTILINE)
            self.assertTrue(values, f'{path} no longer states this as {pattern!r}')
            return f'{path} ({pattern})', {form.format(value) for value in values}

        def const(path, name, form='{}'):
            return said(path, rf'const {name}: &str = "([^"]+)";', form)

        def python(name, value):
            return f'base/boot_checks.py ({name})', {value}

        def in_runtime_dir(path):
            return path.removeprefix(f'/run/user/{image.PERSON_UID}/')

        compositor_run = 'base/desktop/compositor-run'
        shell_run = 'base/desktop/shell-run'
        lever_run = 'base/desktop/lever-run'
        root_helper_run = 'base/desktop/root-helper-run'
        launcher_run = 'base/desktop/launcher-run'
        unlock_rs = 'base/helpers/src/unlock.rs'
        shell_connect_rs = 'base/helpers/src/shell_connect.rs'
        root_helper_rs = 'libs/crowbar-ipc/src/root_helper.rs'
        launcher_rs = 'libs/crowbar-protocol/src/launcher.rs'
        lever_rs = 'libs/crowbar-protocol/src/lever/desktop.rs'
        apps_rs = 'base/person/src/app_environment.rs'
        idle_edition = 'libs/crowbar-actions/src/idle_art/edition.rs'
        default_uid = r'^PERSON_UID="\$\{PERSON_UID:-(\d+)\}"$'
        lever_person_socket = r'^LEVER_PERSON_SOCKET="/run/user/\$PERSON_UID/([^"]+)"$'
        stated = {
            "the person's user ID": [
                ('base/image.py (PERSON_UID)', {str(image.PERSON_UID)}),
                said('base/person/src/account.rs', r'pub const PERSON_UID: u32 = (\d+);'),
                *(said(f'base/desktop/{name}', r'^PERSON_UID=(\d+)$')
                  for name in ('compositor-run', 'launcher-run', 'lever-run', 'pipewire-run', 'root-helper-run',
                               'apps-run')),
                said(compositor_run, r'--apps-uid (\d+)'),
                said(shell_run, r'getent passwd (\d+)'),
                said(shell_run, r'CROWBAR_DISPLAY_UID=(\d+)'),
                said(shell_run, r'CROWBAR_NOTIFY_UID=(\d+)'),
                said(shell_run, r'CROWBAR_QUOTE_UID=(\d+)'),
                *(said(f'base/checks/{name}', default_uid)
                  for name in ('keyring_check.sh', 'lever_sensitive_env_check.sh', 'opencode_stub_check.sh')),
            ],
            "the idle invitation socket": [
                const('base/launcher/src/idle/mod.rs', 'SOCKET'),
                said(compositor_run, r'--idle-art-socket (\S+)'),
                said(launcher_run, r'-g crowbar-compositor -m 0750 (\S+)', '{}/socket'),
                said('base/boot_checks.py', r's=(/run/crowbar-idle/socket);'),
            ],
            "the idle player's edition": [
                const(idle_edition, 'EDITION'),
                said('libs/crowbar-actions/src/idle_art.rs', r'const PLAYER_PATH: &str = "([^"]+)/fjord";'),
                said('base/host/image.sh', r'base/murmuration.py" "\$R([^"]+)"'),
                said('base/boot_checks.py', r'cd (\S+/murmuration) && timeout'),
                *(said(script, r'-f (\S+)/pair\.sha256') for script in (launcher_run, compositor_run)),
            ],
            "the idle player": [
                const(idle_edition, 'PLAYER'),
                said('base/boot_checks.py', r'"\./([^"]+)", "watch", "--desktop-v1"'),
                said('base/murmuration.py', r'^    "([^"]+)": 512 \* MIB,'),
            ],
            "the offline pack": [
                const(idle_edition, 'PACK'),
                said('base/boot_checks.py', r'"--pack", "([^"]+)"'),
                said('base/murmuration.py', r'^    "([^"]+)": 96 \* MIB,'),
            ],
            "the apps' pipe": [
                const('libs/crowbar-actions/src/apps/output.rs', 'APPS_OUTPUT'),
                said('base/desktop/apps-run', r'^ln -sfn "/proc/\$\$/fd/1" (\S+)$'),
                said('base/desktop/apps-finish', r'^rm -f (\S+)$'),
                said('base/boot_checks.py', r'> (/run/crowbar-apps-output)'),
            ],
            "the apps' log": [
                const('libs/crowbar-actions/src/apps/output.rs', 'APPS_LOG'),
                said('base/boot_checks.py', r'(/var/log/crowbar-apps/current)'),
            ],
            "the shell's Wayland socket": [
                said(compositor_run, r'--shell-socket (\S+)'),
                said(shell_run, r'WAYLAND_DISPLAY=(\S+)'),
                const(shell_connect_rs, 'DIRECTORY', '{}/wayland'),
            ],
            "the shell's control socket": [
                said(compositor_run, r'--shell-control-socket (\S+)'),
                const(shell_connect_rs, 'DIRECTORY', '{}/control'),
            ],
            "the apps' Wayland socket": [
                said(compositor_run, r'--apps-socket (\S+)'),
                said(launcher_run, r'^ln -sfn (\S+) '),
            ],
            "the apps' Wayland display": [
                said(launcher_run, r'^ln -sfn \S+ "/run/user/\$PERSON_UID/([^"]+)"$'),
                const(apps_rs, 'WAYLAND_DISPLAY'),
            ],
            "the person's actions socket": [
                said(compositor_run, r'--person-actions-socket (\S+)'),
                const('libs/crowbar-actions/src/windows/door.rs', 'DEFAULT_ACTIONS_SOCKET'),
            ],
            "the Agent's Wayland socket": [
                said(compositor_run, r'--agent-wayland-socket (\S+)'),
                said(lever_run, r'--fulcrum-wayland-socket (\S+)'),
            ],
            "the compositor's unlock socket": [
                said(compositor_run, r'--unlock-socket (\S+)'),
                const(unlock_rs, 'COMPOSITOR'),
            ],
            "the unlock helper's socket": [
                said(shell_run, r'CROWBAR_UNLOCK_SOCKET=(\S+)'),
                const(unlock_rs, 'SOCKET'),
                said('base/checks/keyring_check.sh', r'^s\.connect\("([^"]+)"\)$'),
                said('base/checks/lever_sensitive_env_check.sh', r'^s\.connect\("([^"]+)"\)$'),
            ],
            "the root helper's ask socket": [
                said(compositor_run, r'--root-helper-socket (\S+)'),
                said(root_helper_run, r'--fulcrum-socket (\S+)'),
                const(root_helper_rs, 'DEFAULT_FULCRUM_ASK_SOCKET'),
            ],
            "the root helper's socket": [
                said(root_helper_run, r'(?<!\S)--socket (\S+)'),
                const(root_helper_rs, 'DEFAULT_SOCKET_PATH'),
                python('ROOT_HELPER_SOCKET', boot_checks.ROOT_HELPER_SOCKET),
            ],
            'the Ctrl+Alt+Del socket': [
                said(compositor_run, r'--ctrl-alt-del-socket (\S+)'),
                const('base/helpers/src/ctrl_alt_del.rs', 'SOCKET'),
            ],
            "the launcher's socket for the shell": [
                said(shell_run, r'CROWBAR_LAUNCH_SOCKET=(\S+)'),
                const(launcher_rs, 'SHELL_SOCKET'),
                python('LAUNCH_SOCKET', boot_checks.LAUNCH_SOCKET),
            ],
            "the launcher's socket for the person, in their runtime directory": [
                const(launcher_rs, 'PERSON_SOCKET_IN_RUNTIME_DIR'),
                python('LAUNCHER_PERSON_SOCKET', in_runtime_dir(boot_checks.LAUNCHER_PERSON_SOCKET)),
            ],
            'the settings bridge socket': [
                said(shell_run, r'CROWBAR_DISPLAY_SOCKET=(\S+)'),
                const('libs/crowbar-ipc/src/settings_bridge.rs', 'DEFAULT_SOCKET_PATH'),
            ],
            'the notification socket': [
                said(shell_run, r'CROWBAR_NOTIFY_SOCKET=(\S+)'),
                const('base/notify/src/main.rs', 'SHELL_SOCKET'),
                python('NOTIFY_DIRECTORY', f'{boot_checks.NOTIFY_DIRECTORY}/socket'),
            ],
            'the quote intake socket': [
                said(shell_run, r'CROWBAR_QUOTE_SOCKET=(\S+)'),
                const('libs/crowbar-protocol/src/quote.rs', 'DEFAULT_SOCKET_PATH'),
            ],
            "Lever's socket for the shell": [
                said(lever_run, r'--surface-socket (\S+)'),
                said(shell_run, r'CROWBAR_LEVER_SOCKET=(\S+)'),
                python('LEVER_SURFACE_SOCKET', boot_checks.LEVER_SURFACE_SOCKET),
            ],
            "Lever's socket for the person, in their runtime directory": [
                said(lever_run, r'--person-socket "/run/user/\$PERSON_UID/([^"]+)"'),
                said(lever_rs, r'format!\("/run/user/\{euid\}/([^"]+)"\)'),
                said(lever_rs, r'PathBuf::from\(dir\)\.join\("([^"]+)"\)'),
                said('base/checks/lever_sensitive_env_check.sh', lever_person_socket),
                said('base/checks/opencode_stub_check.sh', lever_person_socket),
                python('LEVER_PERSON_SOCKET', in_runtime_dir(boot_checks.LEVER_PERSON_SOCKET)),
            ],
            "the session bus's socket, in the person's runtime directory": [
                said(apps_rs, r'format!\("/run/user/\{uid\}/([^"]+)"\)'),
                said('base/desktop/pipewire-run', r'^BUS="/run/user/\$PERSON_UID/([^"]+)"$'),
                said('base/desktop/crowbar-session.sh', r'unix:path=/run/user/@PERSON_UID@/([^}]+)\}'),
                said('base/host/image.sh', r'DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/%s/(\S+)'),
                python('BUS_SOCKET', in_runtime_dir(boot_checks.BUS_SOCKET)),
            ],
            "the accessibility bus's socket, in the person's runtime directory": [
                said('base/launcher/src/accessibility_bus.rs', r'format!\("/run/user/\{uid\}/([^"]+)"\)'),
                python('A11Y_SOCKET', in_runtime_dir(boot_checks.A11Y_SOCKET)),
            ],
            "where the snapshot helper mounts the whole of the person's storage": [
                said('base/system/snapshot-mounts', r'^top=(\S+)$'),
                const(root_helper_rs, 'STORAGE_TOP'),
            ],
            "YOLO mode's sudoers rule": [
                said('base/system/05-crowbar-yolo.sh', r'^crowbar_yolo_rule="\$\{CROWBAR_YOLO_ROOT:-\}(\S+)"$'),
                said(root_helper_run, r'--yolo-rule (\S+)$'),
                const('base/helpers/src/root_helper/mod.rs', 'DEFAULT_YOLO_RULE'),
            ],
        }
        agreed = {}
        for what, places in stated.items():
            values = set().union(*(found for _, found in places))
            self.assertEqual(len(values), 1, f'{what} is not the same everywhere: {dict(places)}')
            agreed[what] = values.pop()

        read_from_the_environment = r'env::var(?:_os)?\("(CROWBAR_\w+)"\)'
        named = {
            "the person's user ID": [
                said('apps/shell/src/control_server.rs', read_from_the_environment),
                said('apps/shell/src/notifications/link.rs', read_from_the_environment),
                said('apps/shell/src/quote_intake.rs', read_from_the_environment),
            ],
            "the unlock helper's socket": [said('apps/shell/src/unlock.rs', read_from_the_environment)],
            "the launcher's socket for the shell": [const(launcher_rs, 'SOCKET_ENV')],
            'the settings bridge socket': [const('libs/crowbar-ipc/src/settings_bridge.rs', 'SOCKET_ENV')],
            'the notification socket': [const('libs/crowbar-protocol/src/notifications.rs', 'SOCKET_ENV')],
            'the quote intake socket': [const('libs/crowbar-protocol/src/quote.rs', 'SOCKET_ENV')],
            "Lever's socket for the shell": [const(lever_rs, 'LEVER_SOCKET_ENV')],
        }
        held = set()
        for what, readers in named.items():
            _, given = said(shell_run, rf'\b(CROWBAR_\w+)={re.escape(agreed[what])}(?!\S)')
            read = set().union(*(found for _, found in readers))
            self.assertEqual(given, read, f'{shell_run} gives the shell {what} in a variable '
                                          f'that is not the one read: {dict(readers)}')
            held |= given
        given = set(re.findall(r'\b(CROWBAR_\w+)=', (rootfs.ROOT / shell_run).read_text()))
        self.assertEqual(given, held, f'{shell_run} sets a variable whose name is held to no Rust source')

        made_by = {
            compositor_run: ["the shell's Wayland socket", "the shell's control socket", "the apps' Wayland socket",
                             "the person's actions socket", "the Agent's Wayland socket",
                             "the compositor's unlock socket", "the root helper's ask socket"],
            shell_run: ['the settings bridge socket', 'the notification socket', 'the quote intake socket'],
            lever_run: ["Lever's socket for the shell"],
            root_helper_run: ["the root helper's socket"],
            launcher_run: ["the launcher's socket for the shell"],
            'base/desktop/unlock-run': ["the unlock helper's socket"],
            'base/desktop/ctrl-alt-del-run': ['the Ctrl+Alt+Del socket'],
        }
        for script, sockets in made_by.items():
            made = re.findall(r'^install -d .* (/run/\S+)$', (rootfs.ROOT / script).read_text(), re.MULTILINE)
            for what in sockets:
                self.assertIn(str(Path(agreed[what]).parent), made, f'{script} does not make the directory of {what}')

    def test_chromium_quote_extension_packs_valid_crx3_and_managed_policies(self):
        spec = importlib.util.spec_from_file_location('pack_crx3', rootfs.HERE / 'host/pack-crx3.py')
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)

        ext_dir = rootfs.HERE / 'desktop/chromium-quote'
        manifest = json.loads((ext_dir / 'manifest.json').read_text(encoding='utf-8'))
        self.assertEqual(manifest['manifest_version'], 3)
        self.assertIn('contextMenus', manifest['permissions'])
        self.assertIn('nativeMessaging', manifest['permissions'])
        self.assertIn('scripting', manifest['permissions'])
        self.assertEqual(manifest['action']['default_icon'], manifest['icons'])
        self.assertEqual(set(manifest['icons']), {'16', '32', '48', '128'})
        for size, rel in manifest['icons'].items():
            png = (ext_dir / rel).read_bytes()
            self.assertEqual(png[:8], b'\x89PNG\r\n\x1a\n', rel)
            self.assertEqual(struct.unpack('>II', png[16:24]), (int(size), int(size)), rel)

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            ext_id, version = mod.install_into_root(ext_dir, root, private_key=123456789)
            self.assertRegex(ext_id, r'^[a-p]{32}$')
            self.assertEqual(version, manifest['version'])

            crx_bytes = (root / 'usr/share/crowbaros/chromium-quote/extension.crx').read_bytes()
            verified_id, names = mod.verify_crx3(crx_bytes)
            self.assertEqual(verified_id, ext_id)
            self.assertEqual(
                names,
                {
                    'manifest.json',
                    'background.js',
                    'content.js',
                    'icons/crowbaros-16.png',
                    'icons/crowbaros-32.png',
                    'icons/crowbaros-48.png',
                    'icons/crowbaros-128.png',
                },
            )

            tampered = bytearray(crx_bytes)
            tampered[-1] ^= 0x01
            with self.assertRaises(ValueError):
                mod.verify_crx3(bytes(tampered))

            update_xml = (root / 'usr/share/crowbaros/chromium-quote/update.xml').read_text(encoding='utf-8')
            self.assertIn(f"appid='{ext_id}'", update_xml)
            self.assertIn("codebase='file:///usr/share/crowbaros/chromium-quote/extension.crx'", update_xml)
            self.assertIn(f"version='{version}'", update_xml)

            for policy_rel in (
                'etc/chromium/policies/managed/crowbaros-quote.json',
                'etc/opt/chrome/policies/managed/crowbaros-quote.json',
            ):
                policy = json.loads((root / policy_rel).read_text(encoding='utf-8'))
                self.assertEqual(
                    policy['ExtensionInstallForcelist'],
                    [f'{ext_id};file:///usr/share/crowbaros/chromium-quote/update.xml'],
                )
                self.assertEqual(policy['NativeMessagingAllowlist'], ['com.crowbaros.quote'])

            for native_rel in (
                'etc/chromium/native-messaging-hosts/com.crowbaros.quote.json',
                'etc/opt/chrome/native-messaging-hosts/com.crowbaros.quote.json',
            ):
                native = json.loads((root / native_rel).read_text(encoding='utf-8'))
                self.assertEqual(native['name'], 'com.crowbaros.quote')
                self.assertEqual(native['path'], '/usr/local/lib/crowbaros/crowbar-quote-native-host')
                self.assertEqual(native['type'], 'stdio')
                self.assertEqual(native['allowed_origins'], [f'chrome-extension://{ext_id}/'])

        host_script = (rootfs.HERE / 'desktop/crowbar-quote-native-host').read_text(encoding='utf-8')
        self.assertIn('exec /usr/local/bin/crowbar quote --native-messaging', host_script)
        image_sh = image_install_scripts()
        self.assertIn('pack-crx3.py" --source "$DESKTOP/chromium-quote" --root "$ROOT_ARG"', image_sh)
        self.assertIn('"$DESKTOP/crowbar-quote-native-host" "$R/usr/local/lib/crowbaros/crowbar-quote-native-host"', image_sh)


if __name__ == '__main__':
    unittest.main()

