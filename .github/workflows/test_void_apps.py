"""Tests for the job that collects the names and icons of Void's apps.

A small repository stands in for Void: an index, a file index in Git and real
packages, compressed with zstd or xz, read through the same calls as the real
one. The pictures are drawn by the real tools where they are installed, as they
are in the job itself.
"""
import contextlib
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import textwrap
import unittest
from unittest import mock
import urllib.error
import urllib.parse
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parent))
import void_apps
from void_apps import App, Edition, Icon, Refused, Unread

ROOT = Path(__file__).resolve().parents[2]
TOOLS = shutil.which('rsvg-convert') and (shutil.which('magick') or shutil.which('convert'))
draws = unittest.skipUnless(TOOLS, 'The drawing tools are not installed here.')
unpacks = unittest.skipUnless(shutil.which('zstd') and shutil.which('xz') and shutil.which('prlimit'),
                              'The unpacking tools are not installed here.')
APPS = '/usr/share/applications'
HICOLOR = '/usr/share/icons/hicolor'
PAPIRUS = '/usr/share/icons/Papirus/64x64/apps'


def picture(colour='red', extra='', head=''):
    return (f'{head}<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" '
            f'height="10"><rect width="10" height="10" fill="{colour}"/>{extra}</svg>').encode()


def png(width=96, height=96, pixel=b'\xff\x00\x00\xff', notes=b''):
    def part(kind, body):
        return struct.pack('>I', len(body)) + kind + body + struct.pack('>I', zlib.crc32(kind + body))
    rows = (b'\0' + pixel * width) * height
    return (b'\x89PNG\r\n\x1a\n' + part(b'IHDR', struct.pack('>IIBBBBB', width, height, 8, 6, 0, 0, 0)) + notes
            + part(b'IDAT', zlib.compress(rows)) + part(b'IEND', b''))


def entry(name='An app', icon='app', **more):
    keys = {'Type': 'Application', 'Name': name, 'Comment': 'It does things', 'Exec': 'app', 'Icon': icon, **more}
    return ('[Desktop Entry]\n' + ''.join(f'{key}={value}\n' for key, value in keys.items() if value is not None)
            ).encode()


def packed(files, tool='zstd', extra=(), start='.'):
    """A package: its files in order, a link written as a string."""
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode='w', format=tarfile.PAX_FORMAT) as archive:
        for path, data in files.items():
            member = tarfile.TarInfo(start + path)
            if isinstance(data, str):
                member.type, member.linkname = tarfile.SYMTYPE, data
                data = b''
            member.size = len(data)
            archive.addfile(member, io.BytesIO(data))
        for member in extra:
            archive.addfile(member)
    return subprocess.run([tool, '-qc'], input=raw.getvalue(), check=True, capture_output=True).stdout


class Reply(io.BytesIO):
    def __init__(self, data):
        super().__init__(data)
        self.given = 0

    def read1(self, size=-1):
        data = super().read1(size)
        self.given += len(data)
        return data


class Endless:
    """What a server sends without end: the start of a package, then frames that unpack to nothing."""

    def __init__(self, start):
        self.start, self.given = start, 0

    def __enter__(self):
        return self

    def __exit__(self, *_):
        pass

    def read1(self, size):
        if self.given > 64 << 20:
            raise AssertionError('It is still being read.')
        frame = self.start or b'\x50\x2a\x4d\x18' + struct.pack('<I', 1 << 15) + bytes(1 << 15)
        data, self.start = frame[:size], frame[size:]
        self.given += len(data)
        return data

    read = read1


class Void:
    """A repository of Void's, and what was asked of it."""

    def __init__(self):
        self.packages, self.asked, self.broken, self.late, self.unlisted = {}, [], set(), {}, set()
        self.add('papirus-icon-theme', {f'{PAPIRUS}/plain.svg': picture('blue'), f'{PAPIRUS}/locked.svg': picture('blue')},
                 licence='GPL-3.0-or-later')
        self.add('base-files', {'/usr/share/licenses/GPL-3': b'The GNU GPL.'}, licence='Public Domain')

    def add(self, name, files, version='1.0_1', licence='MIT', repository='main', tool='zstd', **facts):
        data = packed(files, tool)
        self.packages[name] = {'files': files, 'data': data, 'repository': repository, 'facts': {
            'pkgver': f'{name}-{version}', 'license': licence, 'homepage': f'https://example.org/{name}',
            'short_desc': f'The {name} package', 'architecture': 'x86_64', 'filename-size': len(data),
            'filename-sha256': hashlib.sha256(data).hexdigest(), 'sourcepkg': name, **facts}}

    def update(self, name, files, late=True, **facts):
        """A new version of a package, which the file index does not list yet when it is late."""
        old = self.packages[name]
        self.add(name, files, **{'version': '2_1', 'licence': old['facts']['license'],
                                 'sourcepkg': old['facts']['sourcepkg'], **facts})
        if late:
            self.late[name] = old

    def open(self, url, timeout):
        path = urllib.parse.unquote(url.removeprefix(void_apps.REPOSITORIES['main'] + '/'))
        name = path.rpartition('/')[2]
        self.asked.append(name)
        if name == 'x86_64-repodata':
            repository = 'nonfree' if path.startswith('nonfree/') else 'main'
            index = {name: package['facts'] for name, package in self.packages.items()
                     if package['repository'] == repository}
            return Reply(packed({'index.plist': plistlib.dumps(index)}, start=''))
        for package in self.packages.values():
            if name == f'{package["facts"]["pkgver"]}.x86_64.xbps' and name not in self.broken:
                return Reply(package['data'])
        raise urllib.error.URLError('Not Found')

    def file_index(self, folder):
        for name, package in {**self.packages, **self.late}.items():
            if name in self.unlisted:
                continue
            lines = [f'{path} -> {data}' if isinstance(data, str) else path for path, data in package['files'].items()]
            Path(folder, package['facts']['pkgver']).write_text('\n'.join(lines) + '\n')
        git = ['git', '-C', folder, '-c', 'user.name=A test', '-c', 'user.email=test@example.org']
        env = {**os.environ, 'GIT_CONFIG_GLOBAL': os.devnull, 'GIT_CONFIG_SYSTEM': os.devnull}
        for command in (['init', '-q'], ['add', '-A'], ['commit', '-q', '-m', 'files']):
            subprocess.run([*git, *command], check=True, env=env)

    def build(self, last=None, rules='rules'):
        self.asked = []
        with tempfile.TemporaryDirectory() as folder:
            index = Path(folder, 'index')
            index.mkdir()
            self.file_index(index)
            with mock.patch.object(void_apps.OPENER, 'open', self.open), \
                    mock.patch.object(void_apps, 'FILE_INDEX', str(index)), \
                    mock.patch.object(void_apps.time, 'sleep'):
                work = void_apps.Build(void_apps.read_void(folder), last or Edition(), rules, lambda text: None).run()
        return work, work.edition()

    def opened(self):
        return {name.removesuffix('.x86_64.xbps') for name in self.asked} - {'x86_64-repodata'}


def colour(icon):
    """The middle of an icon."""
    flat = subprocess.run([shutil.which('magick') or 'convert', 'png:-', '-depth', '8', 'rgba:-'], input=icon.png,
                          check=True, capture_output=True).stdout
    return tuple(flat[4 * (48 * 96 + 48):][:3])


RED, BLUE = (255, 0, 0), (0, 0, 255)


@draws
@unpacks
class Collecting(unittest.TestCase):
    def setUp(self):
        self.void = Void()

    def apps(self, last=None):
        work, edition = self.void.build(last)
        return {app.entry: app for app in edition.apps}, work, edition

    def test_an_app_gets_its_name_line_categories_and_icon_from_its_package(self):
        self.void.add('krita', {f'{APPS}/org.kde.krita.desktop': entry('Krita', 'krita', Categories='Qt;Graphics;;Qt;'),
                                f'{HICOLOR}/scalable/apps/krita.svg': picture()})
        app = self.apps()[0]['org.kde.krita.desktop']
        self.assertEqual((app.package, app.pkgver, app.name, app.line, app.categories),
                         ('krita', 'krita-1.0_1', 'Krita', 'It does things', ('Qt', 'Graphics')))
        self.assertEqual(colour(app.icon), RED)
        self.assertEqual((app.icon.package, app.icon.version, app.icon.licence, app.icon.file, app.icon.sha256),
                         ('krita', '1.0_1', 'MIT', f'{HICOLOR}/scalable/apps/krita.svg',
                          hashlib.sha256(picture()).hexdigest()))

    def test_an_old_package_compressed_with_xz_is_read_too(self):
        self.void.add('old', {f'{APPS}/old.desktop': entry('Old', 'old'), '/usr/share/pixmaps/old.png': png(48, 48)},
                      tool='xz')
        self.assertEqual(colour(self.apps()[0]['old.desktop'].icon), RED)

    def test_an_entry_and_an_icon_that_are_links_are_followed_in_the_package(self):
        self.void.add('office', {
            f'{APPS}/writer.desktop': '/usr/lib/office/writer.desktop',
            '/usr/share/pixmaps/writer.svg': '../../lib/office/writer.svg',
            '/usr/lib/office/writer.desktop': entry('Writer', 'writer'), '/usr/lib/office/writer.svg': picture()})
        app = self.apps()[0]['writer.desktop']
        self.assertEqual((app.name, app.icon.file), ('Writer', '/usr/lib/office/writer.svg'))

    def test_links_that_lead_away_or_around_give_nothing(self):
        self.void.add('odd', {
            f'{APPS}/away.desktop': '../../../../etc/passwd', f'{APPS}/round.desktop': 'round.desktop',
            f'{APPS}/odd.desktop': entry('Odd', 'odd'), '/usr/share/pixmaps/odd.svg': '/etc/shadow'})
        apps, work, _ = self.apps()
        self.assertEqual((list(apps), apps['odd.desktop'].icon, work.unread), (['odd.desktop'], None, {}))
        self.assertEqual(set(work.without), {('odd', 'away.desktop'), ('odd', 'round.desktop')})

    def test_an_entry_that_is_a_link_into_a_package_beside_it_is_followed(self):
        for name in ('writer', 'calc', 'hidden'):
            self.void.add(f'office-{name}', {f'{APPS}/{name}.desktop': f'/usr/lib/office/{name}.desktop'},
                          sourcepkg='office', short_desc=f'The {name}')
        files = {'/usr/lib/office/writer.desktop': entry('Writer', 'writer', Comment=None),
                 '/usr/lib/office/calc.desktop': entry('Calc', 'calc'),
                 '/usr/lib/office/hidden.desktop': entry(NoDisplay='true'), '/usr/share/pixmaps/writer.svg': picture()}
        self.void.add('office-common', files, sourcepkg='office')
        apps, work, last = self.apps()
        self.assertEqual({(app.package, app.name) for app in apps.values()},
                         {('office-writer', 'Writer'), ('office-calc', 'Calc')})
        self.assertEqual((apps['writer.desktop'].line, apps['writer.desktop'].icon.package, work.unread),
                         ('The writer', 'office-common', {}))
        self.void.add('office-writer', self.void.packages['office-writer']['files'], version='2_1', sourcepkg='office')
        self.void.broken = {'office-common-1.0_1.x86_64.xbps'}
        apps, work, second = self.apps(last)
        self.assertEqual((apps['writer.desktop'].pkgver, list(work.unread)), ('office-writer-1.0_1', ['office-common']))
        self.assertNotIn('office-writer-2_1', second.read)

    def test_only_packages_with_an_entry_are_opened(self):
        self.void.add('library', {'/usr/lib/library.so': b'x'})
        self.void.add('app', {f'{APPS}/app.desktop': entry(), f'{HICOLOR}/scalable/apps/app.svg': picture()})
        self.apps()
        self.assertEqual(self.void.opened(), {'app-1.0_1', 'base-files-1.0_1'})

    def test_an_icon_elsewhere_in_the_package_or_beside_it_is_found(self):
        self.void.add('self', {f'{APPS}/self.desktop': entry('Self', 'self'), '/usr/share/self/art/self.svg': picture()})
        self.void.add('suite-tool', {f'{APPS}/tool.desktop': entry('Tool', 'tool')}, sourcepkg='suite')
        self.void.add('suite-data', {'/usr/share/pixmaps/tool.svg': picture(),
                                     '/usr/share/licenses/suite-data/COPYING': b'As you like.'}, sourcepkg='suite')
        self.void.add('needy', {f'{APPS}/needy.desktop': entry('Needy', 'needy')}, run_depends=['needy-art>=1_1'])
        self.void.add('needy-art', {'/usr/share/pixmaps/needy.svg': picture()})
        self.void.add('stranger', {'/usr/share/pixmaps/alone.svg': picture()})
        self.void.add('alone', {f'{APPS}/alone.desktop': entry('Alone', 'alone')})
        apps, _, edition = self.apps()
        self.assertEqual(apps['self.desktop'].icon.file, '/usr/share/self/art/self.svg')
        self.assertEqual(apps['tool.desktop'].icon.package, 'suite-data')
        self.assertEqual(apps['needy.desktop'].icon.package, 'needy-art')
        self.assertIsNone(apps['alone.desktop'].icon)
        self.assertEqual(edition.licences['suite-data'], {'COPYING': b'As you like.'})

    def test_an_icon_that_may_not_be_taken_gives_way_to_the_themes_of_that_name(self):
        files = {f'{APPS}/locked.desktop': entry('Locked', 'locked'), f'{HICOLOR}/scalable/apps/locked.svg': picture()}
        for facts in ({'licence': 'custom:EULA'}, {'licence': 'GPL-3.0-only, CC-BY-NC-4.0'}, {'licence': ''},
                      {'licence': 'MIT', 'repository': 'nonfree'}, {'licence': 'custom:other'}):
            with self.subTest(facts):
                self.void.add('locked', files, **facts)
                app = self.apps()[0]['locked.desktop']
                self.assertEqual((app.name, app.icon.package, app.icon.licence),
                                 ('Locked', 'papirus-icon-theme', 'GPL-3.0-or-later'))
                self.assertEqual(colour(app.icon), BLUE)

    def test_an_icon_made_for_one_background_is_left_for_one_that_shows_on_any(self):
        self.void.add('white', {f'{APPS}/white.desktop': entry('White', 'plain'),
                                '/usr/share/icons/material-dark/scalable/apps/plain.svg': picture('white')})
        self.void.add('glyph', {f'{APPS}/glyph.desktop': entry('Glyph', 'edit-paste')})
        theme = self.void.packages['papirus-icon-theme']['files']
        self.void.add('papirus-icon-theme', theme | {
            '/usr/share/icons/Papirus/24x24/actions/edit-paste.svg': picture('#444')}, licence='GPL-3.0-or-later')
        apps = self.apps()[0]
        self.assertEqual((colour(apps['white.desktop'].icon), apps['glyph.desktop'].icon), (BLUE, None))

    def test_the_file_that_cannot_be_drawn_gives_way_to_the_next(self):
        self.void.add('app', {f'{APPS}/app.desktop': entry(), f'{HICOLOR}/scalable/apps/app.svg': b'<svg',
                              f'{HICOLOR}/256x256/apps/app.png': png()[:-20], f'{HICOLOR}/32x32/apps/app.png': png(32, 32)})
        self.assertEqual(self.apps()[0]['app.desktop'].icon.file, f'{HICOLOR}/32x32/apps/app.png')

    def test_an_app_with_no_icon_is_kept_and_named_in_the_summary(self):
        self.void.add('bare', {f'{APPS}/bare.desktop': entry('Bare', None)}, licence='custom:other')
        apps, work, edition = self.apps()
        self.assertEqual((apps['bare.desktop'].name, apps['bare.desktop'].icon), ('Bare', None))
        text = void_apps.summary(edition, work, '7.30 MB', 61.4)
        self.assertIn('### No icon (1)\n\n- `bare` `bare.desktop`\n', text)
        self.assertIn('### Licences to review (1)\n\n- `bare`: `custom:other`\n', text)
        for row in ('| Apps | 1 in 1 packages |', '| Archive | 7.30 MB |', '| Time | 61 s |', '| Read | 0.00 GB |'):
            self.assertIn(row, text)

    def test_what_has_not_changed_is_kept_and_its_package_is_not_opened(self):
        app = {f'{APPS}/{{}}.desktop': entry(), f'{HICOLOR}/scalable/apps/app.svg': picture(),
               '/usr/share/licenses/{}/COPYING': b'As you like.'}
        for name in ('one', 'two'):
            self.void.add(name, {path.format(name): data for path, data in app.items()})
        self.void.add('hidden', {f'{APPS}/hidden.desktop': entry(NoDisplay='true')})
        self.void.add('gone', {f'{APPS}/gone.desktop': entry()})
        first = self.apps()[2]
        del self.void.packages['gone']
        self.void.add('two', {f'{APPS}/two.desktop': entry('Two again'), '/usr/share/pixmaps/app.svg': picture('blue')},
                      version='1.1_1')
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder, 'last.tar.xz')
            void_apps.save(first, '2026-01-01', path)
            apps, _, second = self.apps(void_apps.load(path))
        self.assertEqual(self.void.opened(), {'two-1.1_1', 'base-files-1.0_1'})
        self.assertEqual(sorted(apps), ['one.desktop', 'two.desktop'])
        self.assertEqual(apps['one.desktop'], next(app for app in first.apps if app.package == 'one'))
        self.assertEqual((apps['two.desktop'].name, colour(apps['two.desktop'].icon)), ('Two again', BLUE))
        self.assertEqual(second.licences['one'], first.licences['one'])
        self.assertEqual(second.read, {'one-1.0_1': set(), 'two-1.1_1': set(), 'hidden-1.0_1': set()})

    def test_a_kept_icon_is_read_again_when_where_it_came_from_changes(self):
        self.void.add('plain', {f'{APPS}/plain.desktop': entry('Plain', 'plain')})
        self.void.add('tool', {f'{APPS}/tool.desktop': entry('Tool', 'tool')}, sourcepkg='suite')
        self.void.add('art', {'/usr/share/pixmaps/tool.svg': picture()}, sourcepkg='suite')
        self.void.add('own', {f'{APPS}/own.desktop': entry('Own', 'own'), '/usr/share/pixmaps/own.svg': picture()})
        last = self.apps()[2]
        self.void.add('papirus-icon-theme', {f'{PAPIRUS}/plain.svg': picture()}, version='2_1', licence='GPL-3.0-only')
        self.void.add('art', {'/usr/share/pixmaps/tool.svg': picture('blue')}, version='2_1', sourcepkg='suite')
        apps = self.apps(last)[0]
        self.assertEqual((colour(apps['plain.desktop'].icon), colour(apps['tool.desktop'].icon)), (RED, BLUE))
        self.assertNotIn('own-1.0_1', self.void.opened())
        self.void.build(last, rules='other rules')
        self.assertIn('own-1.0_1', self.void.opened())

    def test_a_package_that_cannot_be_read_keeps_what_it_had_and_is_tried_again(self):
        files = {f'{APPS}/app.desktop': entry('Before'), '/usr/share/pixmaps/app.svg': picture()}
        self.void.add('app', files)
        last = self.apps()[2]
        self.void.add('app', files | {f'{APPS}/app.desktop': entry('After')}, version='2_1')
        self.void.broken = {'app-2_1.x86_64.xbps'}
        apps, work, second = self.apps(last)
        self.assertEqual((apps['app.desktop'].name, list(work.unread)), ('Before', ['app']))
        self.assertEqual(self.void.asked.count('app-2_1.x86_64.xbps'), 4)
        self.void.broken = set()
        self.assertEqual(self.apps(second)[0]['app.desktop'].name, 'After')

    def test_an_app_the_file_index_is_behind_on_keeps_what_it_had_until_it_is_listed(self):
        def files(name):
            return {f'{APPS}/app.desktop': entry(name), '/usr/share/pixmaps/app.svg': picture(),
                    '/usr/share/licenses/app/COPYING': b'As you like.'}
        self.void.add('app', files('Before'))
        self.void.add('library', {'/usr/share/licenses/library/COPYING': b'As you like.'})
        last = self.apps()[2]
        self.void.update('app', files('After'))
        self.void.update('library', {})
        apps, work, second = self.apps(last)
        self.assertEqual((apps, second.licences), ({'app.desktop': last.apps[0]}, last.licences))
        self.assertEqual((work.waiting, work.unread, second.read), ({'app'}, {}, {}))
        self.assertIn("### Waiting for Void's file index (1)\n\n- `app-2_1`\n", void_apps.summary(second, work, '', 0))
        apps, work, _ = self.apps()
        self.assertEqual((apps, work.waiting), ({}, {'app'}))
        self.void.late = {}
        apps, work, third = self.apps(second)
        self.assertEqual((apps['app.desktop'].name, work.waiting, third.read), ('After', set(), {'app-2_1': set()}))
        self.void.update('app', {})
        self.void.late = {}
        self.assertEqual(self.apps(third)[0], {})

    def test_an_icon_stays_when_the_package_it_comes_from_cannot_be_read(self):
        art = {'/usr/share/pixmaps/tool.svg': picture(), '/usr/share/licenses/art/COPYING': b'As you like.'}
        app = {f'{APPS}/tool.desktop': entry('Tool', 'tool')}
        self.void.add('tool', app, sourcepkg='suite')
        self.void.add('art', art, sourcepkg='suite')
        last = self.apps()[2]
        self.void.update('tool', {f'{APPS}/tool.desktop': entry('Tool again', 'tool')}, late=False)
        self.void.broken = {'art-1.0_1.x86_64.xbps'}
        unread = self.apps(last)
        self.void.broken = set()
        self.void.update('art', {'/usr/share/pixmaps/tool.svg': picture('blue')})
        late = self.apps(last)
        for apps, work, edition in (unread, late):
            self.assertEqual((apps['tool.desktop'].name, apps['tool.desktop'].icon), ('Tool again', last.apps[0].icon))
            self.assertEqual((edition.licences, edition.read), (last.licences, {}))
        self.assertEqual([(list(work.unread), work.waiting) for _, work, _ in (unread, late)],
                         [(['art'], set()), ([], {'art'})])
        self.assertIsNone(self.apps()[0]['tool.desktop'].icon)
        self.void.late = {}
        apps, _, edition = self.apps(late[2])
        self.assertEqual((colour(apps['tool.desktop'].icon), edition.read), (BLUE, {'tool-2_1': {'art-2_1'}}))

    def test_a_linked_entry_stays_when_the_file_index_is_behind_on_the_package_it_leads_into(self):
        self.void.add('writer', {f'{APPS}/writer.desktop': '/usr/lib/office/writer.desktop',
                                 f'{APPS}/other.desktop': entry('Other')}, sourcepkg='office')
        common = {'/usr/lib/office/writer.desktop': entry('Writer', 'writer'), '/usr/share/pixmaps/writer.svg': picture()}
        self.void.add('common', common, sourcepkg='office')
        last = self.apps()[2]
        self.void.update('common', common)
        self.void.update('writer', {**self.void.packages['writer']['files'], f'{APPS}/other.desktop': entry('New')},
                         late=False)
        apps, work, second = self.apps(last)
        self.assertEqual((apps['writer.desktop'], apps['other.desktop'].name), (last.apps[1], 'New'))
        self.assertEqual((work.waiting, work.unread, second.read), ({'common'}, {}, {}))

    def test_a_linked_entry_waits_for_a_file_the_file_index_does_not_list_yet(self):
        linked = {f'{APPS}/writer.desktop': '/usr/lib/writer.desktop'}
        for before in ({}, {'/usr/share/pixmaps/other.svg': picture()}):
            with self.subTest(before):
                self.void.add('writer', {f'{APPS}/writer.desktop': entry('Old')}, run_depends=['common>=1_1'])
                self.void.add('common', before)
                last = self.apps()[2]
                self.void.update('writer', linked, late=False, run_depends=['common>=2_1'])
                self.void.update('common', {'/usr/lib/writer.desktop': entry('New')})
                apps, work, second = self.apps(last)
                self.assertEqual((apps['writer.desktop'].name, work.waiting, work.gone()), ('Old', {'common'}, {}))
                self.assertEqual(second.read, {})
                self.void.late = {}
                apps, work, third = self.apps(second)
                self.assertEqual((apps['writer.desktop'].name, work.waiting), ('New', set()))
                self.assertIn('common-2_1', third.read['writer-2_1'])

    def test_a_linked_entry_that_leads_nowhere_is_tried_again_until_it_leads_somewhere(self):
        files = {'/usr/lib/writer.desktop': entry('Writer')}
        self.void.add('writer', {f'{APPS}/writer.desktop': '/usr/lib/writer.desktop'}, run_depends=['common>=1_1'])
        self.void.add('common', files)
        first = self.apps()[2]
        self.void.update('common', {}, late=False)
        for last in (first, self.apps(first)[2]):
            apps, work, edition = self.apps(last)
            self.assertEqual((apps, work.waiting, edition.read), ({}, set(), {}))
            self.assertIn('- `writer` `writer.desktop`: `it leads to', void_apps.summary(edition, work, '', 0))
        self.void.update('common', files, late=False, version='3_1')
        self.assertEqual(self.apps(edition)[0]['writer.desktop'].name, 'Writer')
        del self.void.packages['common']
        apps, _, edition = self.apps(first)
        self.assertEqual(apps, {})
        self.void.add('common', files)
        self.assertEqual(self.apps(edition)[0]['writer.desktop'].name, 'Writer')

    def test_what_came_from_a_package_the_file_index_lost_stays_for_one_run(self):
        self.void.add('writer', {f'{APPS}/writer.desktop': '/usr/lib/writer.desktop'}, sourcepkg='office')
        self.void.add('tool', {f'{APPS}/tool.desktop': entry('Tool', 'tool')}, sourcepkg='office')
        self.void.add('plain', {f'{APPS}/plain.desktop': entry('Plain', 'plain')})
        files = {'/usr/lib/writer.desktop': entry('Writer', 'tool'), '/usr/share/pixmaps/tool.svg': picture()}
        self.void.add('common', files, sourcepkg='office')
        last = self.apps()[2]
        for name in ('common', 'papirus-icon-theme'):
            self.void.update(name, self.void.packages[name]['files'], late=False)
        self.void.unlisted = {'common', 'papirus-icon-theme'}
        _, work, second = self.apps(last)
        self.assertEqual((second.apps, second.read, work.waiting), (last.apps, {}, self.void.unlisted))
        self.assertEqual(self.apps(second)[1].waiting, set())
        self.void.unlisted = set()
        apps = self.apps(second)[0]
        self.assertEqual([apps[f'{name}.desktop'].icon.version for name in ('writer', 'tool', 'plain')], ['2_1'] * 3)

    def test_an_icon_that_moves_to_a_package_the_file_index_is_behind_on_is_found_later(self):
        self.void.add('tool', {f'{APPS}/tool.desktop': entry('Tool', 'tool'), '/usr/share/pixmaps/tool.svg': picture()},
                      sourcepkg='suite')
        self.void.add('art', {}, sourcepkg='suite')
        last = self.apps()[2]
        self.void.update('tool', {f'{APPS}/tool.desktop': entry('Tool', 'tool')}, late=False)
        self.void.update('art', {'/usr/share/pixmaps/tool.svg': picture('blue')})
        _, work, second = self.apps(last)
        self.assertEqual((work.waiting, second.read), ({'art'}, {}))
        self.void.late = {}
        self.assertEqual(colour(self.apps(second)[0]['tool.desktop'].icon), BLUE)

    def test_the_themes_icons_and_the_common_licences_stay_when_the_file_index_is_behind_on_them(self):
        self.void.add('plain', {f'{APPS}/plain.desktop': entry('Plain', 'plain')})
        last = self.apps()[2]
        for name in ('papirus-icon-theme', 'base-files'):
            self.void.update(name, self.void.packages[name]['files'])
        self.void.add('locked', {f'{APPS}/locked.desktop': entry('Locked', 'locked')})
        apps, work, second = self.apps(last)
        self.assertEqual((apps['plain.desktop'].icon, apps['locked.desktop'].icon), (last.apps[0].icon, None))
        self.assertEqual((second.licences, second.read), (last.licences, {}))
        self.assertEqual((work.waiting, work.unread), ({'papirus-icon-theme', 'base-files'}, {}))
        with self.assertRaisesRegex(Refused, 'licences in base-files-2_1'):
            self.apps()
        self.void.late = {}
        apps, _, third = self.apps(second)
        self.assertEqual((apps['plain.desktop'].icon.version, colour(apps['locked.desktop'].icon)), ('2_1', BLUE))
        self.assertEqual(third.read, dict.fromkeys(('plain-1.0_1', 'locked-1.0_1'), {'papirus-icon-theme-2_1'}))

    def test_an_entry_in_a_folder_below_is_found_and_named_as_launchers_name_it(self):
        self.void.add('godots', {f'{APPS}/org.example.Godots.desktop/godots.desktop': entry('Godots', None),
                                 f'{APPS}/screensavers/hidden.desktop': entry(NoDisplay='true'),
                                 f'{APPS}/screensavers/.dotted.desktop': entry(),
                                 '/usr/share/pixmaps/godots.svg': picture()})
        self.void.add('linked', {f'{APPS}/below/linked.desktop': '/usr/lib/linked.desktop'}, sourcepkg='suite')
        self.void.add('beside', {'/usr/lib/linked.desktop': entry('Linked')}, sourcepkg='suite')
        apps, _, last = self.apps()
        self.assertEqual(list(apps), ['org.example.Godots.desktop-godots.desktop', 'below-linked.desktop'])
        self.assertEqual(colour(apps['org.example.Godots.desktop-godots.desktop'].icon), RED)
        self.assertEqual(self.apps(last)[0], apps)

    def test_an_icon_the_theme_is_about_to_add_is_waited_for(self):
        self.void.add('fresh', {f'{APPS}/fresh.desktop': entry('Fresh', 'fresh')})
        theme = self.void.packages['papirus-icon-theme']['files']
        self.void.update('papirus-icon-theme', theme | {f'{PAPIRUS}/fresh.svg': picture()})
        apps, work, last = self.apps()
        self.assertEqual((apps['fresh.desktop'].icon, work.waiting, last.read), (None, {'papirus-icon-theme'}, {}))
        self.void.late = {}
        self.assertEqual(colour(self.apps(last)[0]['fresh.desktop'].icon), RED)

    def test_a_package_that_asks_for_too_much_keeps_what_it_had_and_the_run_goes_on(self):
        files = {f'{APPS}/app.desktop': entry('Before'), '/usr/share/pixmaps/app.svg': picture()}
        self.void.add('app', files)
        self.void.add('other', {f'{APPS}/other.desktop': entry('Other', 'app'), '/usr/share/pixmaps/app.svg': picture()})
        last = self.apps()[2]
        files[f'{APPS}/app.desktop'] = entry('After')
        many = range(void_apps.MOST_WANTED + 1)
        licence = '/usr/share/licenses/app'
        for why, more, drawing in (
                ('licence files are too large', {f'{licence}/{number}': bytes(1 << 20) for number in range(3)}, 120),
                ('licence files are too large', {f'{licence}/COPYING': bytes(void_apps.MOST_LICENCE + 1)}, 120),
                ('launcher entries', {f'{APPS}/{number}.desktop': entry() for number in many[:void_apps.MOST_ENTRIES]}, 120),
                ('icons and licences', {f'/usr/share/pixmaps/{number}.png': b'' for number in many}, 120),
                ('longer to draw', {f'{HICOLOR}/{size}x{size}/apps/app.png': b'x' for size in (32, 48, 64)}, -1)):
            with self.subTest(why), mock.patch.object(void_apps, 'MOST_DRAWING', drawing):
                self.void.add('app', files | more, version='2_1')
                self.void.add('other', {f'{APPS}/other.desktop': entry('Other', None)}, version='2_1')
                apps, work, edition = self.apps(last)
                self.assertIn(why, work.unread['app'])
                self.assertEqual((apps['app.desktop'], apps['other.desktop'].pkgver), (last.apps[0], 'other-2_1'))
                self.assertEqual(edition.read, {'other-2_1': {'papirus-icon-theme-1.0_1'}})

    def test_a_file_name_that_would_break_a_list_is_passed_over(self):
        self.void.add('app', {f'{APPS}/app.desktop': entry(), '/usr/share/a\tb/app.svg': picture('blue'),
                              '/usr/share/a\x85b/app.svg': picture('blue'), '/usr/share/a b/app.svg': picture(),
                              f'/usr/share/{"a" * void_apps.MOST_PATH}/app.svg': picture('blue'),
                              f'{APPS}/a\tb.desktop': png(), f'{APPS}/{"a" * 200}.desktop': entry(),
                              '/usr/share/icons/hicolor/96x96/apps/app.png': f'{APPS}/a\tb.desktop'})
        _, work, edition = self.apps()
        self.assertEqual(([app.icon.file for app in edition.apps], work.unread), (['/usr/share/a b/app.svg'], {}))
        self.assertEqual(set(work.without.values()), {'its file has an odd name'})
        with tempfile.TemporaryDirectory() as folder:
            void_apps.save(edition, '2026-12-25', Path(folder, 'archive'))
            self.assertEqual(void_apps.load(Path(folder, 'archive')), edition)

    def test_a_version_the_archive_could_not_hold_costs_only_its_own_package(self):
        def add(version, name='After'):
            self.void.add('app', {f'{APPS}/app.desktop': entry(name), '/usr/share/pixmaps/app.svg': picture()}, version)
        self.void.add('other', {f'{APPS}/other.desktop': entry('Other'), '/usr/share/pixmaps/app.svg': picture()})
        add('1_1', 'Before')
        last = self.apps()[2]
        for version, name in (('2.6~beta_2', 'After'), ('2+13~14+v1.0.0_3', 'After'), ('2 6_1', 'Before'),
                              ('2^6_1', 'Before'), ('2$(id)_1', 'Before')):
            with self.subTest(version), tempfile.TemporaryDirectory() as folder:
                add(version)
                apps, work, edition = self.apps(last)
                self.assertEqual((apps['app.desktop'].name, 'other.desktop' in apps), (name, True))
                self.assertEqual(work.unread, {} if name == 'After' else {'app': 'its name or version has an odd form'})
                void_apps.save(edition, '2026-12-25', Path(folder, 'archive'))
                self.assertEqual(void_apps.load(Path(folder, 'archive')), edition)
        self.assertEqual(void_apps.code('app-2.6~beta_2'), '`app-2.6~beta_2`')
        self.assertEqual(len(void_apps.code('a' * 500)), void_apps.MOST_NAMED + 2)

    def test_an_app_that_is_gone_is_named_with_the_reason(self):
        for name in ('removed', 'unlisted', 'hidden', 'renamed', 'large', 'same', 'cut'):
            self.void.add(name, {f'{APPS}/{name}.desktop': entry(name)})
        last = self.apps()[2]
        del self.void.packages['removed']
        self.void.unlisted = {'unlisted'}
        for name, files in {'unlisted': {}, 'hidden': {f'{APPS}/hidden.desktop': entry(NoDisplay='true')},
                            'renamed': {f'{APPS}/new.desktop': entry()}, 'cut': {f'{APPS}/cut.desktop': '/gone'},
                            'large': {f'{APPS}/large.desktop': entry() + b'#' * void_apps.MOST_ENTRY,
                                      f'{APPS}/an odd name.desktop': entry()}}.items():
            self.void.add(name, files, version='2_1')
        apps, work, edition = self.apps(last)
        self.assertEqual(sorted(apps), ['new.desktop', 'same.desktop'])
        self.assertEqual({entry: why for (_, entry), why in work.gone().items()}, {
            'removed.desktop': 'Void no longer has the package',
            'unlisted.desktop': "Void's file index lists nothing for the package",
            'hidden.desktop': 'no launcher shows it', 'renamed.desktop': 'the package no longer has this entry',
            'large.desktop': 'it is over 64 KiB, or not a plain file',
            'cut.desktop': 'it leads to a file no package beside it has'})
        text = void_apps.summary(edition, work, '', 0)
        self.assertIn('### Gone since the last archive (6)\n\n- `cut` `cut.desktop`: `it leads', text)
        unused = text.partition('### Entries that could not be used (3)\n\n')[2].partition('\n\n')[0]
        self.assertEqual(sorted(line.split('`')[3] for line in unused.splitlines()),
                         ['an odd name.desktop', 'cut.desktop', 'large.desktop'])

    def test_an_icon_brings_the_licence_text_of_its_project_or_is_named_without_one(self):
        def add(name, licence, texts=(), **facts):
            self.void.add(name, {f'{APPS}/{name}.desktop': entry(name, name), f'/usr/share/pixmaps/{name}.svg': picture(),
                                 **{f'/usr/share/licenses/{name}/{text}': text.encode() for text in texts}},
                          licence=licence, **facts)
        home = {'homepage': 'https://example.org/project'}
        add('suite-gui', 'MIT', sourcepkg='suite')
        add('suite', 'MIT', ['COPYING'], sourcepkg='suite')
        add('tool-gtk', 'BSD-3-Clause', run_depends=['stranger>=1_1', 'sounds>=1_1', 'tool>=1_1'], **home)
        add('stranger', 'BSD-3-Clause', ['STRANGER'])
        add('sounds', 'CC-BY-4.0', ['SOUNDS'], **home)
        add('tool', 'BSD-3-Clause', ['TOOL'], **home)
        add('common', 'GPL-3.0-or-later')
        add('bare', 'GPL-3.0-only, EPL-1.0')
        _, work, last = self.apps()
        self.assertEqual((last.licences['suite-gui'], last.licences['tool-gtk']),
                         ({'COPYING': b'COPYING'}, {'TOOL': b'TOOL'}))
        self.assertEqual(work.without_text(), {'bare': ['EPL-1.0']})
        self.assertIn('### Licences with no text (1)\n\n- `bare`: `EPL-1.0`\n', void_apps.summary(last, work, '', 0))
        _, work, second = self.apps(last)
        self.assertEqual((second, work.without_text()), (last, {'bare': ['EPL-1.0']}))
        self.assertEqual(self.void.opened(), {'base-files-1.0_1'})
        self.void.add('suite-gui', self.void.packages['suite-gui']['files'], version='2_1', sourcepkg='suite')
        self.void.broken = {'suite-1.0_1.x86_64.xbps'}
        self.assertEqual(self.apps(last)[2].licences, last.licences)

    def test_an_app_that_waits_keeps_an_icon_whose_package_and_licence_text_are_gone(self):
        app = {f'{APPS}/tool.desktop': entry('Tool', 'tool')}
        self.void.add('tool', app, sourcepkg='suite')
        self.void.add('art', {'/usr/share/pixmaps/tool.svg': picture()}, sourcepkg='suite')
        last = self.apps()[2]
        self.void.update('tool', app)
        del self.void.packages['art']
        _, work, second = self.apps(last)
        self.assertEqual((second.apps, work.without_text()), (last.apps, {'art': ['MIT']}))
        self.void.unlisted = {'base-files'}
        self.assertEqual(self.apps(last)[2].licences, last.licences)

    def test_the_themes_own_licence_comes_with_its_icons(self):
        self.void.add('plain', {f'{APPS}/plain.desktop': entry('Plain', 'plain')})
        theme = self.void.packages['papirus-icon-theme']['files']
        self.void.add('papirus-icon-theme', theme | {'/usr/share/licenses/papirus-icon-theme/LICENSE': b'Free.'},
                      licence='GPL-3.0-or-later')
        self.assertEqual(self.apps()[2].licences['papirus-icon-theme'], {'LICENSE': b'Free.'})

    def test_a_linked_entry_is_read_again_when_the_package_it_leads_into_changes(self):
        self.void.add('writer', {f'{APPS}/writer.desktop': '/usr/lib/writer.desktop',
                                 '/usr/share/pixmaps/writer.svg': picture()}, sourcepkg='office')
        self.void.add('common', {'/usr/lib/writer.desktop': entry('Old', 'writer')}, sourcepkg='office')
        apps, _, last = self.apps()
        self.assertEqual((apps['writer.desktop'].name, apps['writer.desktop'].icon.package), ('Old', 'writer'))
        self.void.add('common', {'/usr/lib/writer.desktop': entry('New', 'writer')}, version='2_1', sourcepkg='office')
        self.assertEqual(self.apps(last)[0]['writer.desktop'].name, 'New')

    def test_a_package_that_cannot_be_read_mixes_nothing_of_its_new_version_in(self):
        def files(target):
            return {f'{APPS}/writer.desktop': target, f'{APPS}/other.desktop': entry('Other')}
        self.void.add('writer', files('/usr/lib/old.desktop'), sourcepkg='office')
        self.void.add('common', {f'/usr/lib/{name}.desktop': entry(name) for name in ('old', 'new')}, sourcepkg='office')
        last = self.apps()[2]
        self.void.update('writer', files('/usr/lib/new.desktop'), late=False)
        self.void.broken = {'writer-2_1.x86_64.xbps'}
        _, work, second = self.apps(last)
        self.assertEqual((second.apps, list(work.unread), second.read), (last.apps, ['writer'], {}))

    def test_an_icon_that_is_a_link_to_nothing_is_not_waited_for(self):
        self.void.add('tool', {f'{APPS}/tool.desktop': entry('Tool', 'tool')}, sourcepkg='suite')
        self.void.add('art', {'/usr/share/pixmaps/tool.svg': picture()}, sourcepkg='suite')
        last = self.apps()[2]
        self.void.update('tool', self.void.packages['tool']['files'], late=False)
        self.void.update('art', {'/usr/share/pixmaps/tool.svg': '/nowhere.svg'}, late=False)
        apps, work, second = self.apps(last)
        self.assertEqual((apps['tool.desktop'].icon, work.unread, work.waiting), (None, {}, set()))
        self.assertEqual(second.read, {'tool-2_1': {'papirus-icon-theme-1.0_1'}})

    def test_a_neighbours_picture_that_takes_too_long_leaves_the_last_icon(self):
        self.void.add('tool', {f'{APPS}/tool.desktop': entry('Tool', 'tool')}, sourcepkg='suite')
        self.void.add('art', {'/usr/share/pixmaps/tool.svg': picture()}, sourcepkg='suite')
        last = self.apps()[2]
        self.void.update('tool', self.void.packages['tool']['files'], late=False)
        with mock.patch.object(void_apps, 'MOST_DRAWING', -1):
            apps, work, second = self.apps(last)
        self.assertEqual((apps['tool.desktop'].icon, list(work.unread), second.read), (last.apps[0].icon, ['art'], {}))

    def test_an_icon_whose_kind_is_in_capitals_is_found(self):
        self.void.add('old', {f'{APPS}/old.desktop': entry('Old', 'old'), '/usr/share/pixmaps/old.PNG': png()})
        self.assertEqual(self.apps()[0]['old.desktop'].icon.file, '/usr/share/pixmaps/old.PNG')

    def test_the_very_file_an_entry_names_comes_before_another_of_that_name(self):
        self.void.add('tool', {f'{APPS}/tool.desktop': entry('Tool', '/usr/share/tool/logo.svg'),
                               f'{APPS}/gone.desktop': entry('Gone', '/usr/share/gone/logo.svg'),
                               '/usr/share/pixmaps/logo.svg': picture('blue'), '/usr/share/tool/logo.svg': picture(),
                               f'{APPS}/bad.desktop': entry('Bad', '/usr/share/bad/logo.svg'),
                               '/usr/share/bad/logo.svg': b'<svg'})
        apps = self.apps()[0]
        self.assertEqual([colour(apps[f'{name}.desktop'].icon) for name in ('tool', 'gone', 'bad')], [RED, BLUE, BLUE])

    def test_one_package_with_an_odd_picture_does_not_end_the_run(self):
        odd = picture(head='<?xml version="1.0" encoding="ansi"?>')
        self.void.add('odd', {f'{APPS}/odd.desktop': entry('Odd', 'odd'), '/usr/share/pixmaps/odd.svg': odd})
        self.assertIsNone(self.apps()[0]['odd.desktop'].icon)

    def test_a_small_package_is_held_to_the_index_and_a_large_one_is_left_early(self):
        files = {f'{APPS}/app.desktop': entry(), '/usr/share/pixmaps/app.svg': picture(), '/usr/lib/app': os.urandom(7 << 20)}
        self.void.add('app', files)
        self.void.packages['app']['facts']['filename-sha256'] = '0' * 64
        work = self.apps()[1]
        self.assertIn('SHA-256', work.unread['app'])
        with mock.patch.object(void_apps, 'WHOLE', 0):
            apps, work, _ = self.apps()
        self.assertEqual((apps['app.desktop'].name, work.unread), ('An app', {}))
        self.assertLess(work.bytes, 5 << 20)

    def test_a_server_that_sends_more_than_the_index_says_or_never_ends_is_left(self):
        start = subprocess.run(['zstd', '-qc'], input=tarfile.TarInfo('app').tobuf(), check=True,
                               capture_output=True).stdout
        for size, whole, seconds, why in ((1 << 20, 0, 600, 'larger than'), (1 << 20, 8 << 20, 600, 'larger than'),
                                          (-5, 8 << 20, 600, 'larger than'), (1 << 40, 0, 0, 'takes longer')):
            package = void_apps.Package('app-1_1', 'app', 'main', '', '', '', 'x86_64', size, '', '', ())
            with self.subTest(size=size, whole=whole), \
                    mock.patch.object(void_apps.OPENER, 'open', lambda *_, **__: Endless(start)), \
                    mock.patch.object(void_apps, 'WHOLE', whole), mock.patch.object(void_apps.time, 'sleep'), \
                    mock.patch.object(void_apps, 'MOST_READING', seconds), self.assertRaisesRegex(Unread, why):
                void_apps.read_package(package, {f'{APPS}/app.desktop'})


@unpacks
class Reading(unittest.TestCase):
    """What a package may not do to the job."""

    WANTED = f'{APPS}/app.desktop'

    def read(self, files, extra=(), wanted=(WANTED,)):
        return void_apps.wanted_files(io.BytesIO(packed(files, extra=extra)), set(wanted))[0]

    def test_a_file_larger_than_its_kind_may_be_is_not_read(self):
        icon = '/usr/share/pixmaps/app.png'
        found = self.read({self.WANTED: b'x' * (void_apps.MOST_ENTRY + 1), icon: b'x' * void_apps.MOST_IMAGE},
                          wanted=(self.WANTED, icon))
        self.assertEqual(list(found), [icon])

    def test_what_unpacks_without_end_is_left(self):
        with mock.patch.object(void_apps, 'MOST_UNPACKED', 1 << 20), self.assertRaisesRegex(Unread, 'unpacks to more'):
            self.read({'/usr/lib/bomb': bytes(4 << 20), self.WANTED: b''})

    def test_too_many_files_or_too_many_bytes_wanted_are_left(self):
        with mock.patch.object(void_apps, 'MOST_MEMBERS', 3), self.assertRaisesRegex(Unread, 'more files'):
            self.read({**{f'/{number}': b'' for number in range(9)}, self.WANTED: b''})
        icons = {f'/usr/share/pixmaps/{number}.png': b'x' * 1000 for number in range(9)}
        with mock.patch.object(void_apps, 'MOST_HELD', 5000), self.assertRaisesRegex(Unread, 'larger than'):
            self.read(icons, wanted=icons)

    def test_a_header_of_any_size_is_not_held_in_memory(self):
        for kind in (tarfile.GNUTYPE_LONGNAME, tarfile.XHDTYPE):
            raw = tarfile.TarInfo('long')
            raw.type, raw.size = kind, void_apps.MOST_HEADER + 1
            data = subprocess.run(['zstd', '-qc'], input=raw.tobuf() + bytes(4 << 20), check=True,
                                  capture_output=True).stdout
            with self.subTest(kind), self.assertRaisesRegex(Unread, 'a header'):
                void_apps.wanted_files(io.BytesIO(data), {self.WANTED})

    def test_headers_no_package_has_are_left(self):
        def block(kind, body=b'', name='x'):
            member = tarfile.TarInfo(name)
            member.type, member.size = kind, len(body)
            return member.tobuf(tarfile.GNU_FORMAT) + body + bytes(-len(body) % 512)

        def records(**pairs):
            return b''.join(b'%d %s=%s\n' % (len(key) + len(value) + 5, key.encode(), value) for key, value in pairs.items())
        file = block(tarfile.REGTYPE, name='.' + self.WANTED)
        sparse = bytearray(block(tarfile.GNUTYPE_SPARSE))
        sparse[482] = 1
        sparse[148:156] = b'%06o\0 ' % tarfile.calc_chksums(bytes(sparse[:512]))[0]
        more = (bytes(504) + b'\1' + bytes(7)) * 1000
        header = records(path=b'y')
        for name, raw, why in (
                ('one after another', block(tarfile.XHDTYPE, header) * 2000, 'more headers'),
                ('long names one after another', block(tarfile.GNUTYPE_LONGNAME, b'y\0') * 2000, 'more headers'),
                ('a size that is no number', block(tarfile.XHDTYPE, records(**{'GNU.sparse.realsize': b'zz'})), 'damaged'),
                ('for the whole archive', block(tarfile.XGLTYPE, header), 'whole archive'),
                ('a sparse file', bytes(sparse) + more, 'sparse'),
                ('a sparse file with a map', block(tarfile.XHDTYPE, records(**{'GNU.sparse.map': b'zz'})), 'sparse'),
                ('a sparse file with a size', block(tarfile.XHDTYPE, records(**{'GNU.sparse.size': b'zz'})), 'sparse'),
                ('a sparse file of its own kind', block(tarfile.XHDTYPE, records(
                    **{'GNU.sparse.major': b'1', 'GNU.sparse.minor': b'0'})) + block(tarfile.REGTYPE, b'zz\n'), 'sparse')):
            data = subprocess.run(['zstd', '-qc'], input=raw + file + bytes(1024), check=True, capture_output=True).stdout
            with self.subTest(name), self.assertRaisesRegex(Unread, why):
                void_apps.wanted_files(io.BytesIO(data), {self.WANTED})
        long = (block(tarfile.XHDTYPE, header) + block(tarfile.REGTYPE)) * 20
        data = subprocess.run(['zstd', '-qc'], input=long + file + bytes(1024), check=True, capture_output=True).stdout
        self.assertEqual(void_apps.wanted_files(io.BytesIO(data), {self.WANTED})[0], {self.WANTED: b''})

    def test_a_link_a_device_or_a_second_file_in_a_wanted_place_gives_nothing(self):
        for kind in (tarfile.SYMTYPE, tarfile.LNKTYPE, tarfile.FIFOTYPE, tarfile.CHRTYPE):
            member = tarfile.TarInfo('.' + self.WANTED)
            member.type, member.linkname = kind, '/etc/passwd'
            with self.subTest(kind):
                self.assertEqual(self.read({}, extra=[member]), {})
        self.assertEqual(self.read({'/../..' + self.WANTED: b'away', self.WANTED: b'here'}), {self.WANTED: b'here'})

    def test_a_package_cut_short_or_not_a_package_says_so(self):
        whole = packed({'/usr/lib/app': os.urandom(1 << 20), self.WANTED: b'x'})
        for data in (whole[:len(whole) // 2], b'', b'not a package', whole[:4] + b'x' * 100):
            with self.subTest(len(data)), self.assertRaises(Unread):
                void_apps.wanted_files(io.BytesIO(data), {self.WANTED})


class Drawing(unittest.TestCase):
    def test_an_svg_that_names_another_file_or_grows_is_refused(self):
        bomb = '<!DOCTYPE svg [<!ENTITY a "aaaaaaaaaa"><!ENTITY b "&a;&a;&a;&a;">]>'
        for name, data in {
                'a file': picture(extra='<image xlink:href="file:///etc/passwd"/>'),
                'a path': picture(extra='<image href="../../secret.png"/>'),
                'an address': picture(extra='<use href="https://example.org/a.svg#b"/>'),
                'a style sheet': picture(head='<?xml-stylesheet href="a.css"?>'),
                'an entity in an entity': picture(extra='<text>&b;</text>', head=bomb),
                'an entity from a file': picture(head='<!DOCTYPE svg [<!ENTITY a SYSTEM "file:///etc/passwd">]>'),
                'a long entity': picture(head=f'<!DOCTYPE svg [<!ENTITY a "{"a" * 257}">]>'),
                'an encoding of its own': picture(head='<?xml version="1.0" encoding="ansi"?>'),
                'a type of its own': picture(head='<!DOCTYPE svg SYSTEM "https://example.org/a.dtd">'),
                'a type from a file': picture(head='<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "file:///etc/passwd">'),
                'an SVG inside it': picture(extra='<image href=" data:image/svg+xml;base64,PHN2Zz4="/>'),
                'something inside it': picture(extra='<image href="data:;base64,PHN2Zz4="/>'),
                'not XML': b'<svg', 'nothing': b''}.items():
            with self.subTest(name):
                self.assertFalse(void_apps.plain_svg(data))
        for name, data in {
                'a part of itself': picture(extra='<use xlink:href="#a"/>'),
                'a picture inside it': picture(extra='<image xlink:href="data:image/png;base64,"/>'),
                'a link to a page': picture(extra='<a href="https://example.org"/>'),
                "the W3C's own type": picture(head='<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" '
                                              '"http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd">'),
                "Illustrator's entities": picture(head='<!DOCTYPE svg [<!ENTITY ns "http://ns.adobe.com/">]>')}.items():
            with self.subTest(name):
                self.assertTrue(void_apps.plain_svg(data))

    def test_a_picture_too_large_or_of_another_kind_never_reaches_a_tool(self):
        with mock.patch.object(void_apps, 'run_tool') as tool:
            for data in (png(void_apps.MOST_EDGE + 1, 1), png(0, 0), b'GIF89a' + bytes(50), b'\x89PNG\r\n\x1a\n',
                         gzip.compress(bytes(void_apps.MOST_IMAGE + 1)), b'\x1f\x8bnot gzip',
                         b'/* XPM */\nstatic char *a[] = {\n"99999 1 1 1",', b'push graphic-context\nviewbox 0 0 9 9'):
                self.assertEqual(void_apps.draw(data), b'')
            tool.assert_not_called()

    @draws
    def test_each_kind_of_picture_becomes_a_square_with_nothing_else_in_it(self):
        xpm = b'/* XPM */\nstatic char *a[] = {\n"2 1 1 1",\n"a c #ff0000",\n"aa"};\n'
        note = struct.pack('>I', 1) + b'orNT\1' + struct.pack('>I', zlib.crc32(b'orNT\1'))
        for name, data in {'svg': picture(), 'svgz': gzip.compress(picture()), 'png': png(300, 200),
                           'png with notes': png(notes=note), 'small png': png(8, 16), 'xpm': xpm}.items():
            with self.subTest(name):
                drawn = void_apps.draw(data)
                self.assertTrue(void_apps.decoded(drawn))
                self.assertEqual(colour(Icon(drawn, *[''] * 6)), RED)

    @draws
    def test_a_file_that_an_svgs_style_names_is_not_opened(self):
        with tempfile.TemporaryDirectory() as folder:
            style, paint = Path(folder, 'blue.css'), Path(folder, 'blue.svg')
            style.write_text('rect { fill: blue !important }')
            paint.write_text('<svg xmlns="http://www.w3.org/2000/svg"><linearGradient id="a"><stop stop-color="blue"/>'
                             '</linearGradient></svg>')
            for name, data in {
                    'a style sheet': picture(extra=f'<style>@import url("file://{style}");</style>'),
                    'a path to one': picture(extra=f'<style>@import "{style}";</style>'),
                    'a paint': picture(f'url(file://{paint}#a) red')}.items():
                with self.subTest(name):
                    self.assertEqual(colour(Icon(void_apps.draw(data), *[''] * 6)), RED)
            inside = picture(extra='<style>rect { fill: blue !important }</style>')
            self.assertEqual(colour(Icon(void_apps.draw(inside), *[''] * 6)), BLUE)

    @draws
    def test_an_empty_or_damaged_picture_is_no_icon(self):
        for data in (b'<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9"/>', png(pixel=bytes(4)),
                     png()[:-30], picture()[:-3]):
            self.assertEqual(void_apps.draw(data), b'')

    @unpacks
    def test_a_tool_that_takes_too_much_is_stopped(self):
        for name, command in {'time': ['sh', '-c', 'while :; do :; done'],
                              'memory': [sys.executable, '-c', 'import mmap; mmap.mmap(-1, 2 << 30)'],
                              'a file': ['sh', '-c', f'head -c {void_apps.MOST_ARCHIVED + 1} /dev/zero > {{}}']}.items():
            with self.subTest(name), tempfile.NamedTemporaryFile() as file:
                command = [part.replace('{}', file.name) for part in command]
                done = subprocess.run(void_apps.limited(command, 1), stderr=subprocess.DEVNULL, timeout=60)
                self.assertNotEqual(done.returncode, 0)

    def test_only_a_whole_square_picture_with_no_notes_is_accepted(self):
        good = png()
        self.assertTrue(void_apps.decoded(good))
        note = struct.pack('>I', 1) + b'tEXta' + struct.pack('>I', zlib.crc32(b'tEXta'))
        self.assertEqual(void_apps.without_notes(png(notes=note)), good)
        for name, data in {'another size': png(95, 96), 'notes': png(notes=note), 'more after it': good + b'x',
                           'cut short': good[:-1], 'a changed byte': good[:60] + b'\xff' + good[61:],
                           'nothing': b''}.items():
            with self.subTest(name):
                self.assertEqual(void_apps.decoded(data), b'')


class Entries(unittest.TestCase):
    def test_what_the_launcher_would_not_show_is_left_out(self):
        for more in ({'NoDisplay': 'true'}, {'Hidden': 'true'}, {'Type': 'Link'}, {'OnlyShowIn': 'GNOME;KDE;'},
                     {'NotShowIn': 'CrowbarOS;'}, {'Exec': None}):
            with self.subTest(more):
                self.assertEqual(void_apps.read_entry(entry(**more)), {})
        for more in ({'NoDisplay': 'false'}, {'OnlyShowIn': 'GNOME;CrowbarOS;'}, {'NotShowIn': 'GNOME;'},
                     {'Exec': None, 'DBusActivatable': 'true'}, {'Terminal': 'true'}):
            with self.subTest(more):
                self.assertEqual(void_apps.read_entry(entry(**more))['Name'], 'An app')

    def test_only_the_english_of_the_main_group_is_read(self):
        text = b'Name=Before\n[Desktop Entry]\nType=Application\nExec=a\nName=Right\nName[fr]=Faux\n#Name=No\n' \
               b'[Desktop Action new]\nName=Wrong\n'
        self.assertEqual(void_apps.read_entry(text)['Name'], 'Right')

    def test_text_keeps_to_one_line_with_no_controls(self):
        self.assertEqual(void_apps.cleaned(' A\x00 \u202eb\u200b\n\tc\x1b[0m ', 60), 'A b c[0m')
        self.assertEqual(void_apps.cleaned('x' * 61, 60), 'x' * 59 + '…')
        self.assertEqual(void_apps.cleaned('é' * 60, 60), 'é' * 60)

    def test_text_has_no_character_for_which_the_desktop_would_pass_the_app_over(self):
        rules = (ROOT / 'libs/crowbar-ipc/src/root_helper/unseen.rs').read_text().partition('#[cfg(test)]')[0]
        named = [(int(first, 16), int(last or first, 16)) for first, last in
                 re.findall(r"'\\u\{(\w+)\}'(?:\.\.='\\u\{(\w+)\}')?", rules)]
        for known in (0x202E, 0x2028, 0x2800, 0x3164, 0xE0041):
            self.assertTrue(any(first <= known <= last for first, last in named), hex(known))
        for first, last in [*named, (0, 0x1F), (0x7F, 0xA0)]:
            for c in map(chr, range(first, last + 1)):
                self.assertIn(void_apps.cleaned(f'a{c}b', 60), ('ab', 'a b'), ascii(c))

    def test_icons_are_tried_in_the_launchers_order_for_the_size_drawn(self):
        here = [f'{HICOLOR}/scalable/apps/a.svg', f'{HICOLOR}/96x96/apps/a.png', f'{HICOLOR}/256x256/apps/a.png',
                f'{HICOLOR}/64x64/apps/a.png', f'{HICOLOR}/16x16/apps/a.png', '/usr/share/icons/a.png',
                '/usr/share/pixmaps/a.svg', '/usr/share/pixmaps/a.png', '/usr/share/pixmaps/a.xpm',
                '/usr/share/icons/other/48x48/apps/a.png', '/opt/a/a.png', f'{HICOLOR}/symbolic/apps/a.svg']
        self.assertEqual(void_apps.places(dict.fromkeys(reversed([*here, '/opt/a/ab.png', '/opt/a.txt']), ''), 'a'), here)
        self.assertEqual(void_apps.places(dict.fromkeys(here, ''), '/opt/a/a.png')[0], '/opt/a/a.png')
        self.assertEqual(void_apps.places(dict.fromkeys(here, ''), 'a.xpm')[0], '/usr/share/pixmaps/a.xpm')
        self.assertEqual(void_apps.places({'/opt/org.example.App.svg': ''}, 'org.example.App'),
                         ['/opt/org.example.App.svg'])

    def test_every_licence_of_a_package_must_be_free_or_reviewed_for_that_package(self):
        def allowed(licence, name='app', repository='main'):
            return void_apps.allowed(
                void_apps.Package(f'{name}-1_1', name, repository, licence, '', '', '', 0, '', '', ()))
        for licence in ('MIT', 'GPL-2.0-or-later, CC-BY-SA-4.0', '(GPL-2.0-only OR MIT) AND Zlib', 'MIT,\n ISC'):
            self.assertTrue(allowed(licence), licence)
        for licence in ('', ' ', 'MIT, custom:mine', 'CC-BY-ND-3.0', 'GPL-2.0-only OR custom:EULA', 'mit'):
            self.assertFalse(allowed(licence), licence)
        self.assertTrue(allowed('custom:other', 'tvbrowser'))
        self.assertFalse(allowed('custom:other', 'another'))
        self.assertFalse(allowed('MIT', repository='nonfree'))

    def test_each_review_has_a_reason_and_no_licence_is_both_taken_and_refused(self):
        self.assertFalse(void_apps.REVIEWED.keys() & void_apps.REFUSED.keys())
        self.assertFalse(void_apps.FREE & (void_apps.REVIEWED.keys() | void_apps.REFUSED.keys()))
        self.assertFalse([name for name in void_apps.FREE if re.search('-N[CD]', name)])
        for packages, reason in void_apps.REVIEWED.values():
            self.assertTrue(packages.split() and reason.endswith('.'))
        self.assertTrue(all(reason.endswith('.') for reason in void_apps.REFUSED.values()))

    def test_a_needed_package_is_named_without_its_version(self):
        for needed, name in {'a>=1.0_1': 'a', 'a-b-1.0_1': 'a-b', 'virtual?a-1_1': 'virtual?a', 'a<2': 'a', 'a': 'a',
                             'gtk+3>=3.0_1': 'gtk+3', 'a-b>=1.0_1': 'a-b'}.items():
            self.assertEqual(void_apps.without_version(needed), name)


def edition(count=3, drawn=None, **changes):
    drawn = count if drawn is None else drawn
    apps = [App(f'app{number}', f'app{number}-1_1', 'app.desktop', f'App {number}', 'A line', ('Game',),
                Icon(png(), f'app{number}', '1_1', 'MIT', 'https://example.org', '/a.png', '0' * 64)
                if number < drawn else None) for number in range(count)]
    return Edition(**{'apps': apps, 'licences': {'app0': {'COPYING': b'text'}}, 'rules': 'r',
                      'read': {'app0-1_1': {'t-1_1'}, 'app1-1_1': set()}, **changes})


class Archive(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.path = Path(scratch.name, void_apps.ARCHIVE)

    def test_an_edition_comes_back_as_it_was_saved_and_saves_the_same_bytes(self):
        second = App('app0', 'app0-1_1', 'app.other.desktop', 'Näme', '', (), edition().apps[0].icon)
        whole = edition(drawn=2)
        whole.apps.insert(1, second)
        void_apps.save(whole, '2026-12-25', self.path)
        self.assertEqual((void_apps.load(self.path), void_apps.load(self.path).made), (whole, '2026-12-25'))
        before = self.path.read_bytes()
        void_apps.save(void_apps.load(self.path), '2026-12-25', self.path)
        self.assertEqual(self.path.read_bytes(), before)
        with tarfile.open(self.path) as archive:
            self.assertEqual(archive.getnames(), [
                'README', 'SOURCES.tsv', 'apps.json', 'build.json', 'icons/app0--app.other.png', 'icons/app0.png',
                'icons/app1.png', 'licenses/app0/COPYING'])
            rows = json.load(archive.extractfile('apps.json'))
            sources = archive.extractfile('SOURCES.tsv').read().decode().splitlines()
        self.assertEqual((rows['schema'], rows['made']), (1, '2026-12-25'))
        self.assertEqual(rows['apps'][0], {
            'package': 'app0', 'pkgver': 'app0-1_1', 'entry': 'app.desktop', 'name': 'App 0', 'line': 'A line',
            'categories': ['Game'], 'icon': 'app0.png'})
        self.assertEqual(sources[1].split('\t'),
                         ['app0.png', 'app0', '1_1', 'MIT', 'https://example.org', '/a.png', '0' * 64])

    def test_an_archive_with_anything_else_in_it_is_refused(self):
        void_apps.save(edition(), '2026-12-25', self.path)
        with tarfile.open(self.path) as archive:
            files = {member.name: archive.extractfile(member).read() for member in archive}
        rows = json.loads(files['apps.json'])

        def row(**change):
            return void_apps.compact({**rows, 'apps': [{**rows['apps'][0], **change}, *rows['apps'][1:]]})
        link = tarfile.TarInfo('icons/link.png')
        link.type, link.linkname = tarfile.SYMTYPE, '/etc/passwd'
        for name, change, extra in (
                ('a path that leaves', {'../a': b''}, ()), ('a file of another kind', {'run.sh': b''}, ()),
                ('a link', {}, [link]), ('an icon no app names', {'icons/more.png': png()}, ()),
                ('a damaged icon', {'icons/app0.png': png()[:-1]}, ()), ('no list', {'apps.json': None}, ()),
                ('a list that is not one', {'apps.json': b'[]'}, ()), ('another schema', {'apps.json': b'{"schema":2}'}, ()),
                ('a list too large', {'apps.json': files['apps.json'] + b' ' * void_apps.MOST_APPS}, ()),
                ('a long name', {'apps.json': row(name='x' * 61)}, ()), ('no name', {'apps.json': row(name='')}, ()),
                ('a control character', {'apps.json': row(line='a\x1bb')}, ()),
                ('a package that is a path', {'apps.json': row(package='../a')}, ()),
                ('an icon that is a path', {'apps.json': row(icon='../README')}, ()),
                ('sources cut short', {'SOURCES.tsv': files['SOURCES.tsv'][:-80]}, ())):
            with self.subTest(name):
                with tarfile.open(self.path, 'w:xz') as archive:
                    for path, data in {**files, **change}.items():
                        if data is not None:
                            member = tarfile.TarInfo(path)
                            member.size = len(data)
                            archive.addfile(member, io.BytesIO(data))
                    for member in extra:
                        archive.addfile(member)
                with self.assertRaises(Refused):
                    void_apps.load(self.path)
        void_apps.save(edition(), '2026-12-25', self.path)
        for limit in ('MOST_ARCHIVE', 'MOST_ARCHIVED'):
            with self.subTest(limit), mock.patch.object(void_apps, limit, 200), self.assertRaises(Refused):
                void_apps.load(self.path)
        self.path.write_bytes(b'not an archive')
        with self.assertRaises(Refused):
            void_apps.load(self.path)

    def test_an_edition_that_lost_too_much_is_refused(self):
        with mock.patch.object(void_apps, 'LEAST_APPS', 100):
            void_apps.check(edition(191, 160), edition(200, 168), {})
            for found, last, unread in ((edition(189), edition(200), {}), (edition(99), Edition(), {}),
                                        (edition(200, 159), edition(200, 168), {}), (edition(200, 150), Edition(), {}),
                                        (edition(200), edition(200), dict.fromkeys(range(16), ''))):
                with self.assertRaises(Refused):
                    void_apps.check(found, last, unread)

    @draws
    @unpacks
    def test_a_build_that_fails_leaves_nothing_to_publish(self):
        void = Void()
        void.add('app', {f'{APPS}/app.desktop': entry(), '/usr/share/pixmaps/app.svg': picture()})
        with tempfile.TemporaryDirectory() as folder, mock.patch.object(void_apps.OPENER, 'open', void.open), \
                mock.patch.object(void_apps, 'FILE_INDEX', f'{folder}/index'), \
                contextlib.redirect_stdout(io.StringIO()) as said:
            Path(folder, 'index').mkdir()
            void.file_index(Path(folder, 'index'))
            out, told = Path(folder, 'out'), Path(folder, 'summary.md')
            with self.assertRaisesRegex(Refused, 'Only 1 apps'):
                void_apps.build(out, None, told)
            self.assertEqual((list(out.iterdir()), told.exists()), ([], False))
            self.assertIn('| Archive | Refused |', said.getvalue())
            with mock.patch.object(void_apps, 'LEAST_APPS', 1):
                last = Path(folder, 'last')
                last.write_bytes(b'damaged')
                with self.assertRaisesRegex(Refused, 'last cannot be read'):
                    void_apps.build(out, last, told)
                self.assertEqual((list(out.iterdir()), told.exists()), ([], False))
                void_apps.build(out, last, told, fresh=True)
                self.assertIn('| Before | Left aside, as this run was asked to.', told.read_text())
                void_apps.build(out, Path(folder, 'none'), told)
                self.assertIn('| Before | There is no earlier archive |', told.read_text())
                self.assertIn('| Apps | 1 in 1 packages |', told.read_text())
                made = out / void_apps.ARCHIVE
                digest = hashlib.sha256(made.read_bytes()).hexdigest()
                self.assertEqual((out / f'{void_apps.ARCHIVE}.sha256').read_text(), f'{digest}  {void_apps.ARCHIVE}\n')
                again = Path(folder, 'again')
                void_apps.build(again, made, told)
                self.assertEqual(list(again.iterdir()), [])
                self.assertIn('| Before | 1 |', told.read_text())
                self.assertIn('| Archive | The same as the last one, so there is nothing to publish |', told.read_text())

    def test_nothing_from_a_package_can_give_the_runner_a_command(self):
        def build(*asked):
            print('::error::from a package')
            self.assertEqual(asked, (Path('out'), None, None, True))
        for env, lines in (({'GITHUB_ACTIONS': 'true'}, r'::stop-commands::[0-9a-f]{32}\n::error::'), ({}, '::error::')):
            with self.subTest(env), mock.patch.object(void_apps, 'build', build), \
                    mock.patch.dict(os.environ, env), mock.patch.object(sys, 'argv', ['', 'build', 'out', '--fresh']), \
                    contextlib.redirect_stdout(io.StringIO()) as said:
                if not env:
                    os.environ.pop('GITHUB_ACTIONS', None)
                void_apps.main()
                self.assertRegex(said.getvalue(), '^' + lines)


class Pinning(unittest.TestCase):
    """`last` and `pin`, with a stand-in for gh."""

    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.folder = Path(scratch.name)
        self.published = self.folder / 'published'
        self.published.mkdir()
        archive = self.published / void_apps.ARCHIVE
        void_apps.save(edition(), '2026-12-25', archive)
        self.digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        (self.published / f'{void_apps.ARCHIVE}.sha256').write_text(f'{self.digest}  {void_apps.ARCHIVE}\n')
        gh = self.folder / 'bin/gh'
        gh.parent.mkdir()
        gh.write_text(textwrap.dedent('''\
            #!/bin/sh
            if [ "$1" = api ]; then cat "$PUBLISHED/releases"; exit; fi
            [ "$1 $2 $3" = "release download void-apps-2026-12-25-9" ] || exit 1
            while [ "$1" != --dir ]; do shift; done
            cp "$PUBLISHED"/void-apps.tar.xz* "$2"
        '''))
        gh.chmod(0o755)
        self.releases('2026-12-18T05:00:00Z void-apps-2026-12-18-10', '2026-12-25T05:00:00Z void-apps-2026-12-25-9')
        env = mock.patch.dict(os.environ, PUBLISHED=str(self.published), PATH=f'{gh.parent}:{os.environ["PATH"]}')
        env.start()
        self.addCleanup(env.stop)
        said = contextlib.redirect_stdout(io.StringIO())
        said.__enter__()
        self.addCleanup(said.__exit__, None, None, None)

    def releases(self, *lines):
        (self.published / 'releases').write_text('\n'.join(lines))

    def test_pin_writes_the_newest_release_and_leaves_the_rest_of_the_file_alone(self):
        config = self.folder / 'config.json'
        before = (ROOT / 'base/config.json').read_text()
        config.write_text(before)
        void_apps.pin(config)
        after = config.read_text()
        self.assertEqual(json.loads(after), {
            **json.loads(before), 'void_apps_sha256': self.digest, 'void_apps_url':
            'https://github.com/crowbaros/crowbaros/releases/download/void-apps-2026-12-25-9/void-apps.tar.xz'})
        kept = [line for line in after.splitlines() if 'void_apps_' not in line]
        self.assertEqual(kept, [line for line in before.splitlines() if 'void_apps_' not in line])
        void_apps.pin(config)
        self.assertEqual(config.read_text(), after)

    def test_a_release_that_is_not_what_it_says_is_not_pinned(self):
        config = self.folder / 'config.json'
        config.write_text('{\n  "packages": []\n}\n')
        with (self.published / void_apps.ARCHIVE).open('ab') as archive:
            archive.write(b'x')
        with self.assertRaisesRegex(Refused, 'does not match'):
            void_apps.pin(config)
        self.releases()
        with self.assertRaisesRegex(Refused, 'No archive'):
            void_apps.pin(config)
        self.assertEqual(config.read_text(), '{\n  "packages": []\n}\n')

    def test_the_last_archive_is_fetched_when_there_is_one(self):
        target = self.folder / 'last'
        void_apps.fetch_last(target)
        self.assertEqual(void_apps.load(target), edition())
        self.releases()
        void_apps.fetch_last(self.folder / 'none')
        self.assertFalse((self.folder / 'none').exists())


class Workflow(unittest.TestCase):
    TEXT = (ROOT / '.github/workflows/void-apps.yml').read_text()

    def test_no_pull_request_starts_it_and_only_publishing_can_write(self):
        head, _, jobs = self.TEXT.partition('\njobs:\n')
        build, _, publish = jobs.partition('\n  publish:\n')
        self.assertRegex(head, r'on:\n  schedule:\n    - cron: "\d+ \d+ \* \* \d"\n  workflow_dispatch:\n    inputs:\n      fresh:\n')
        self.assertIn('permissions:\n  contents: read\n\n', head)
        self.assertNotIn('permissions:', build)
        self.assertIn("    if: github.repository == 'crowbaros/crowbaros'\n", build)
        self.assertIn('    permissions:\n      contents: write\n    steps:', publish)
        self.assertEqual(self.TEXT.count('write'), 1)
        self.assertNotIn('secrets', self.TEXT)
        self.assertNotIn('void-apps', (ROOT / '.github/workflows/ci.yml').read_text())

    def test_what_publishes_runs_nothing_of_ours_and_needs_a_whole_build_on_main(self):
        publish = self.TEXT.partition('\n  publish:\n')[2]
        self.assertIn("    needs: build\n    if: github.ref == 'refs/heads/main' && needs.build.outputs.changed == 'true'\n",
                      publish)
        self.assertNotIn('checkout', publish)
        self.assertNotIn('python', publish)
        self.assertLess(publish.index('sha256sum -c'), publish.index('gh release create'))
        self.assertIn('--prerelease --latest=false', publish)
        self.assertIn(f'tag="{void_apps.TAG}$', publish)
        self.assertNotIn('continue-on-error', self.TEXT)
        self.assertNotIn('always()', self.TEXT)

    def test_only_a_run_started_by_hand_leaves_the_last_archive_aside_and_only_a_new_one_is_published(self):
        self.assertIn('      - name: Fetch the last archive\n        if: ${{ !inputs.fresh }}\n', self.TEXT)
        script = textwrap.dedent(self.TEXT.partition("        id: build\n")[2].partition('run: |\n')[2].partition(
            '\n\n')[0])
        with tempfile.TemporaryDirectory() as folder:
            tool = Path(folder, 'python3')
            tool.write_text('#!/bin/sh\necho "$@" > "$RUNNER_TEMP/asked"\nmkdir -p "$3"\necho told > "$3/summary.md"\n'
                            '[ -z "$MADE" ] || echo made > "$3/void-apps.tar.xz"\n')
            tool.chmod(0o755)
            for fresh, made in (('', ''), ('--fresh', 'made')):
                out = Path(folder, f'out{made}')
                out.touch()
                env = {'PATH': f'{folder}:{os.environ["PATH"]}', 'RUNNER_TEMP': f'{folder}/temp{made}', 'FRESH': fresh,
                       'MADE': made, 'GITHUB_OUTPUT': str(out), 'GITHUB_STEP_SUMMARY': f'{folder}/summary{made}'}
                Path(env['RUNNER_TEMP']).mkdir()
                subprocess.run(['bash', '-euo', 'pipefail', '-c', script], check=True, env=env)
                self.assertEqual(out.read_text(), 'changed=true\n' if made else '')
                asked = Path(env['RUNNER_TEMP'], 'asked').read_text().split()
                self.assertEqual(('--fresh' in asked, '' in asked, '--last' in asked), (bool(fresh), False, True))

    def test_every_job_ends_on_a_hosted_runner_with_pinned_actions(self):
        for line in ('runs-on: ubuntu-24.04', 'runs-on:', '\n    timeout-minutes:'):
            self.assertEqual(self.TEXT.count(line), 2)
        actions = re.findall(r'uses: (\S+)', self.TEXT)
        self.assertEqual(len(actions), 3)
        for action in actions:
            self.assertRegex(action, r'^actions/[\w/-]+@[0-9a-f]{40}$')
        for script in re.findall(r'run: (?:\|\n)?(.*(?:\n {10}.*)*)', self.TEXT):
            self.assertNotIn('${{', script)


if __name__ == '__main__':
    unittest.main()
