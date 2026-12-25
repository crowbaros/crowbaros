"""Collect the name, line, categories and icon of every app in Void's packages.

Usage: void_apps.py last ARCHIVE
       void_apps.py build FOLDER [--last ARCHIVE] [--fresh] [--summary FILE]
       void_apps.py pin

`last` fetches the last published archive to ARCHIVE, or nothing when there is
none. `build` writes `void-apps.tar.xz` and its SHA-256 to FOLDER. Void's file
index says which packages have a launcher entry, and each is read only as far
as its last wanted file. What ARCHIVE has for a package that has not changed is
kept, so only the others are read. When nothing at all has changed, no archive
is written. An ARCHIVE that cannot be read ends the run, unless `--fresh` says
to leave it aside. Nothing from a package is run or installed.
`pin` writes the address and SHA-256 of the last published archive to
`base/config.json`.

`build` needs git, zstd, xz, prlimit, rsvg-convert and ImageMagick. `last` and
`pin` need gh.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import contextlib
from dataclasses import dataclass, field, replace
from datetime import datetime, timezone
import hashlib
import http.client
import io
from itertools import takewhile
import json
import math
import os
from pathlib import Path
import plistlib
import posixpath
import re
import secrets
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import unicodedata
import urllib.parse
from xml.parsers import expat
import zlib

from harnesses import OPENER, Refused

ROOT = Path(__file__).resolve().parents[2]
PUBLISHER = 'crowbaros/crowbaros'
TAG = 'void-apps-'
ARCHIVE = 'void-apps.tar.xz'
REPOSITORIES = {'main': 'https://repo-fastly.voidlinux.org/current',
                'nonfree': 'https://repo-fastly.voidlinux.org/current/nonfree'}
FILE_INDEX = 'https://repo-default.voidlinux.org/xlocate/xlocate.git'
THEME = 'papirus-icon-theme'
COMMON_LICENCES = 'base-files'
SCHEMA = 1

READERS = 12
MIB = 1 << 20
WHOLE = 8 * MIB
MOST_INDEX = 128 * MIB
MOST_UNPACKED = 8 << 30
MOST_MEMBERS = 500_000
MOST_HEADER = MIB
MOST_HEADERS = 8
MOST_ENTRY = 64 << 10
MOST_ENTRIES = 100
MOST_WANTED = 2000
MOST_NAMED = 120
MOST_PATH = 500
MOST_LICENCE = MIB
MOST_LICENCES = 2 * MIB
MOST_IMAGE = 4 * MIB
MOST_HELD = 64 * MIB
MOST_EDGE = 4096
MOST_ENTITY = 256
MOST_ARCHIVE = 16 * MIB
MOST_ARCHIVED = 64 * MIB
MOST_APPS = MIB
MOST_NAME, MOST_LINE = 60, 120
MOST_UNREAD = 15
MOST_READING, MOST_UNPACKING, MOST_DRAWING = 600, 120, 120
LEAST_APPS = 1000
LEAST_KEPT = 0.95
LEAST_DRAWN = 0.8
EDGE = 96

ENTRY = re.compile(r'/usr/share/applications/((?:.+/)?[^/.][^/]*\.desktop)')
STANDARD = re.compile(r'/usr/share/(?:icons/hicolor/(?:scalable|\d+x\d+)/apps|icons|pixmaps)/[^/]+')
IN_COLOUR = re.compile(r'/usr/share/icons/Papirus/(?:48x48|64x64)/.+')
FOR_ONE_BACKGROUND = re.compile('/icons/[^/]*-(?:dark|light)/', re.I)
LICENCE = re.compile(r'/usr/share/licenses/(.+)')
SAFE = r'[A-Za-z0-9][A-Za-z0-9+._@-]*'
VERSIONED = r'[A-Za-z0-9][A-Za-z0-9+._@~-]*'
ARCHIVED = re.compile(rf'README|apps\.json|build\.json|SOURCES\.tsv|icons/{SAFE}\.png|licenses/{SAFE}/{SAFE}')
NAMED = re.compile(r'[A-Za-z0-9][A-Za-z0-9+._@-]{0,149}')
UNSEEN = re.compile('[\u034f\u115f\u1160\u17b4\u17b5\u180b-\u180f\u2800\u3164\ufe00-\ufe0f\uffa0\ufffc\U000e0100-\U000e01ef]')
W3C_DTD = re.compile(r'https?://www\.w3\.org/[\w/.-]+\.dtd')
INSIDE = re.compile(r'#|$|data:image/(?:png|jpe?g|gif|webp)[;,]', re.I)
HIDDEN = 'no launcher shows it'
KINDS = ('svg', 'png', 'svgz', 'xpm')
BEFORE_A_MEMBER = (tarfile.XHDTYPE, tarfile.SOLARIS_XHDTYPE, tarfile.GNUTYPE_LONGNAME, tarfile.GNUTYPE_LONGLINK)
COLUMNS = ('icon', 'package', 'version', 'licence', 'homepage', 'file', 'sha256')
UNPACKERS = ((b'\x28\xb5\x2f\xfd', ('zstd', '-dcq', '--memory=128MB')),
             (b'\xfd7zXZ\x00', ('xz', '-dcq', '--memlimit-decompress=256MiB')))
README = f'''The icons in this archive were drawn at {EDGE} pixels from the packages of Void Linux.

SOURCES.tsv names, for each icon, the package and version it comes from, that
package's licence and homepage, and the file in it, with the file's SHA-256.
licenses/ holds the licence files those packages carry, those of a package from
the same project for one that carries none, and the common licences from Void's
{COMMON_LICENCES}. The source of each version is named by its template in
https://github.com/void-linux/void-packages.
'''

FREE = frozenset('''
0BSD AFL-2.1 AFL-3.0 AGPL-3.0-only AGPL-3.0-or-later Apache-1.1 Apache-2.0 APSL-2.0 Artistic-1.0 Artistic-1.0-Perl
Artistic-2.0 BSD-1-Clause BSD-2-Clause BSD-2-Clause-Patent BSD-3-Clause BSD-4-Clause BSL-1.0 CC-BY-2.0 CC-BY-2.5
CC-BY-3.0 CC-BY-4.0 CC-BY-SA-2.0 CC-BY-SA-2.5 CC-BY-SA-3.0 CC-BY-SA-4.0 CC0-1.0 CDDL-1.0 CECILL-2.0 CECILL-2.1 CECILL-B
CECILL-C ClArtistic CPL-1.0 ECL-2.0 EPL-1.0 EPL-2.0 EUPL-1.1 EUPL-1.2 FSFAP FTL GFDL-1.1-only GFDL-1.1-or-later
GFDL-1.2-only GFDL-1.2-or-later GFDL-1.3-only GFDL-1.3-or-later GPL-1.0-only GPL-1.0-or-later GPL-2.0-only
GPL-2.0-or-later GPL-3.0-only GPL-3.0-or-later HPND ICU IJG ISC LGPL-2.0-only LGPL-2.0-or-later LGPL-2.1-only
LGPL-2.1-or-later LGPL-3.0-only LGPL-3.0-or-later LPPL-1.2 LPPL-1.3a LPPL-1.3c MIT MIT-0 MPL-1.1 MPL-2.0 MS-PL NCSA
OFL-1.0 OFL-1.1 OpenSSL OSL-2.1 OSL-3.0 PHP-3.01 PostgreSQL PSF-2.0 Python-2.0 QPL-1.0 Ruby SGI-B-2.0 Sleepycat SMLNJ
Unicode-3.0 Unicode-DFS-2016 Unlicense UPL-1.0 Vim W3C WTFPL X11 Zlib ZPL-2.1
'''.split())

REVIEWED = {
    'BSD': ('ykpers-gui', 'The text of BSD-2-Clause.'),
    'GPL-2': ('darkplaces rox trojita warsow', 'An older name of GPL-2.0.'),
    'GPL-3': ('trojita', 'An older name of GPL-3.0.'),
    'GPL-3.0-linking-exception': ('srain', 'GPL-3.0 with leave to link.'),
    'JasPer-2.0': ('OpenCPN', 'The rights of MIT. Asks for its notice and forbids use of its name.'),
    'LPPL-1.0': ('tvbrowser', 'One hyphenation file, under that version or any later.'),
    'Nokia-Qt-exception-1.1': ('keepassxc', 'Adds a permission to LGPL-2.1.'),
    'Public Domain': ('evilwm', 'Any use that keeps its notices.'),
    'Unicode-DFS-2015': ('gucharmap', 'The rights of MIT. Asks for its notice.'),
    'WxWindows-exception-3.1': ('OpenCPN', 'Adds a permission to the LGPL.'),
    'chromium-bsu': ('chromium-bsu', 'The text of ClArtistic.'),
    'custom:ARRL': ('tqsl', 'The conditions of BSD-2-Clause, and none of its trademarks in a name.'),
    'custom:Expat': ('git-annex', 'The text of MIT.'),
    'custom:GPL-2.0-LGPL-2.0-Exception': ('cups', 'Adds a permission to Apache-2.0.'),
    'custom:GPL-2.0-or-later with OpenSSL-exception': ('john', 'Adds a permission to GPL-2.0-or-later.'),
    'custom:MIT-twitter': ('git-annex', 'The text of MIT.'),
    'custom:PublicDomain': ('netrek-client-cow', 'Any use that keeps its notices.'),
    'custom:PyMOL': ('pymol', 'Any use that keeps its notice and leaves its maker out of advertising.'),
    'custom:QtCompany-GPL-Exception-1.0': ('qtcreator', 'Adds a permission to GPL-3.0.'),
    'custom:Zlib-like': ('teeworlds', 'The text of Zlib, with the pictures under CC-BY-SA-3.0.'),
    'custom:icon-license': ('git-annex', 'Its logo: free to use, change and pass on, with credit.'),
    'custom:jupyterlab': ('jupyterlab', 'The text of BSD-3-Clause.'),
    'custom:other': ('tvbrowser', 'The texts of Zlib, BSD-3-Clause, HPND and CC-BY-SA-2.5.'),
    'custom:xfig': ('xfig', 'The rights of MIT. Asks for its notice.'),
    'x11vnc-openssl-exception': ('x11vnc', 'Adds a permission to GPL-2.0-or-later.'),
}
REFUSED = {
    'CC-BY-NC-SA-4.0': 'Not for commercial use.',
    'CC-BY-ND-3.0': 'Allows no changed copy, and an icon drawn at another size is one.',
    'OpenSpades-Non-GPL-Pak-License': 'Only inside OpenSpades, and not for commercial use.',
    'custom: Proprietary license': "Steam's agreement: personal use alone.",
    'custom: proprietary': 'Cave Story is free of charge, and gives no right to change or pass on.',
    'custom:EPSON': 'Forbids changes.',
    'custom:EULA': "Sublime's agreement: only the whole program may be passed on.",
    'custom:NVIDIA Proprietary': 'Only the whole unchanged driver may be passed on.',
    'custom:Proprietary': 'Opera and Vivaldi give no right to pass on a part.',
    'custom:Sustainable Use License': 'Not for commercial use.',
    'custom:WAQFv2': 'Limits what the work may be used for.',
    'custom:music-sound-copyright': "Crack Attack's music may be passed on, but not changed.",
    'custom:nmap': 'Limits who may pass it on, and with what.',
    'custom:resource': "Xye's skin, its icon among it, may go only in a product that is itself open.",
}


class Unread(Exception):
    """A package could not be read, and why."""


class Unused(Exception):
    """A launcher entry gives no app, and why."""


@dataclass
class Package:
    pkgver: str
    name: str
    repository: str
    licence: str
    homepage: str
    line: str
    architecture: str
    size: int
    sha256: str
    source: str
    needs: tuple
    listed: bool = False
    behind: bool = False
    drawing: float = 0
    files: dict = field(default_factory=dict)
    older: dict = field(default_factory=dict)


@dataclass(frozen=True)
class Icon:
    png: bytes
    package: str
    version: str
    licence: str
    homepage: str
    file: str
    sha256: str

    @property
    def pkgver(self):
        return f'{self.package}-{self.version}'


@dataclass(frozen=True)
class App:
    package: str
    pkgver: str
    entry: str
    name: str
    line: str
    categories: tuple
    icon: Icon | None = None


@dataclass
class Edition:
    apps: list = field(default_factory=list)
    licences: dict = field(default_factory=dict)
    rules: str = ''
    read: dict = field(default_factory=dict)
    made: str = field(default='', compare=False)


@dataclass
class Need:
    app: App
    value: str
    places: list


class Header(tarfile.TarInfo):
    """A member's header, refused when it asks for more than any real one: a long
    name or its like that is too large or one of many, and what no package has,
    a header for the whole archive or a sparse file."""

    def _proc_member(self, archive):
        if self.type not in tarfile.REGULAR_TYPES and self.size > MOST_HEADER:
            raise Unread('a header in it is too large')
        if self.type == tarfile.XGLTYPE:
            raise Unread('it has a header for the whole archive')
        archive.headers = getattr(archive, 'headers', 0) + 1 if self.type in BEFORE_A_MEMBER else 0
        if archive.headers > MOST_HEADERS:
            raise Unread('it has more headers for one file than any package should')
        return super()._proc_member(archive)

    def _proc_sparse(self, *_):
        raise Unread('it has a sparse file')

    _proc_gnusparse_00 = _proc_gnusparse_01 = _proc_gnusparse_10 = _proc_sparse


class Bounded(io.RawIOBase):
    """What a source gives, up to a number of bytes and a moment."""

    def __init__(self, source, most, until, why):
        self.source, self.left, self.until, self.why = source, most, until, why

    def readable(self):
        return True

    def readinto(self, buffer):
        if time.monotonic() > self.until:
            raise Unread('it takes longer to read than any package should')
        data = self.source.read1(min(len(buffer), 1 << 16))
        self.left -= len(data)
        if self.left < 0:
            raise Unread(self.why)
        buffer[:len(data)] = data
        return len(data)


class Feed(threading.Thread):
    """Passes what `source` gives to a program, and counts it."""

    def __init__(self, start, source, program):
        super().__init__(daemon=True)
        self.start_bytes, self.source, self.program = start, source, program
        self.count, self.failure = 0, None

    def run(self):
        data = self.start_bytes
        with contextlib.suppress(BrokenPipeError), self.program:
            while data:
                self.count += len(data)
                self.program.write(data)
                try:
                    data = self.source.read(1 << 16)
                except (OSError, http.client.HTTPException, Unread) as error:
                    self.failure = error
                    return


def limited(command, seconds=20, memory=1 << 30):
    return ['prlimit', f'--cpu={seconds}', f'--as={memory}', '--core=0', f'--fsize={MOST_ARCHIVED}', '--', *command]


@contextlib.contextmanager
def members(source, most, until):
    """The members of a compressed archive, and what feeds it."""
    start = source.read(6)
    command = next((command for magic, command in UNPACKERS if start.startswith(magic)), None)
    if not command:
        raise Unread('it is not compressed with zstd or xz')
    with subprocess.Popen(limited(command, MOST_UNPACKING), stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL) as program:
        feed = Feed(start, source, program.stdin)
        feed.start()
        try:
            unpacked = Bounded(program.stdout, most, until, 'it unpacks to more than any package should')
            yield tarfile.open(fileobj=unpacked, mode='r|', tarinfo=Header), feed
        except (tarfile.TarError, ValueError) as error:
            raise Unread(str(feed.failure or f'it is damaged: {error}')) from error
        finally:
            program.kill()
            feed.join()


def most(path):
    if path.endswith('.desktop'):
        return MOST_ENTRY
    return MOST_LICENCE if LICENCE.fullmatch(path) else MOST_IMAGE


def wanted_files(source, wanted, until=math.inf):
    """The wanted files of a package, and how many of its bytes were read."""
    left, found, held = set(wanted), {}, 0
    if not left:
        return {}, 0
    with members(source, MOST_UNPACKED, until) as (archive, feed):
        for count, member in enumerate(iter(archive.next, None)):
            archive.members.clear()
            if count == MOST_MEMBERS:
                raise Unread('it has more files than any package should')
            path = '/' + member.name.removeprefix('.').lstrip('/')
            if path not in left:
                continue
            left.discard(path)
            if member.isfile() and member.size <= most(path):
                held += member.size
                if held > MOST_HELD:
                    raise Unread('its icons are larger than any should be')
                found[path] = archive.extractfile(member).read()
            if not left:
                break
        if left:
            raise Unread(str(feed.failure or f'{min(left)} is not in it'))
        return found, feed.count


def fetch(url, most, until):
    with OPENER.open(url, timeout=60) as reply:
        return Bounded(reply, most, until, f'{url} is larger than expected').readall()


def patiently(act):
    for wait in (2, 8, 30, None):
        try:
            return act()
        except (OSError, http.client.HTTPException, Unread) as error:
            if wait is None:
                raise Unread(str(error) or repr(error)) from error
            time.sleep(wait)


def read_package(package, wanted):
    """The wanted files of a package. A small one is read whole and held to its SHA-256."""
    name = urllib.parse.quote(f'{package.pkgver}.{package.architecture}.xbps', safe='+')
    url = f'{REPOSITORIES[package.repository]}/{name}'
    until = time.monotonic() + MOST_READING

    def once():
        if package.size > WHOLE:
            with OPENER.open(url, timeout=60) as reply:
                source = io.BufferedReader(Bounded(reply, package.size, until, 'it is larger than the index says'))
                return wanted_files(source, wanted, until)
        data = fetch(url, package.size, until)
        if hashlib.sha256(data).hexdigest() != package.sha256:
            raise Unread('it does not match the SHA-256 in the index')
        return wanted_files(io.BytesIO(data), wanted, until)[0], len(data)
    return patiently(once)


def read_index(repository):
    until = time.monotonic() + MOST_READING
    data = patiently(lambda: fetch(f'{REPOSITORIES[repository]}/x86_64-repodata', MOST_INDEX, until))
    with members(io.BytesIO(data), 2 * MOST_INDEX, until) as (archive, _):
        for member in archive:
            if member.name == 'index.plist' and member.size <= MOST_INDEX:
                return plistlib.loads(archive.extractfile(member).read())
    raise Refused(f"Void's index of {repository} holds no packages.")


def without_version(needed):
    name = re.split('[<>=]', needed)[0]
    return name if name != needed else re.sub(r'-[^-]*_\d+$', '', name)


def read_void(folder):
    """Every package by name, with those of its files that matter here. The file
    index is made after the packages, so for one that has just been updated it may
    still list the version before. Those files are kept apart, as `older`."""
    packages = {}
    for repository in REPOSITORIES:
        for name, facts in read_index(repository).items():
            if name not in packages:
                packages[name] = Package(
                    facts['pkgver'], name, repository, facts.get('license', ''), facts.get('homepage', ''),
                    facts.get('short_desc', ''), facts['architecture'], facts['filename-size'],
                    facts['filename-sha256'], facts.get('sourcepkg', name),
                    tuple(map(without_version, facts.get('run_depends', ()))))
    current = {package.pkgver: package for package in packages.values()}
    git = ['git', '-c', 'core.hooksPath=/dev/null']
    index = Path(folder, 'xlocate.git')
    env = {**os.environ, 'GIT_CONFIG_GLOBAL': os.devnull, 'GIT_CONFIG_SYSTEM': os.devnull, 'GIT_TERMINAL_PROMPT': '0'}
    subprocess.run([*git, 'clone', '-q', '--bare', '--single-branch', FILE_INDEX, index], check=True, env=env,
                   timeout=600)
    listing = subprocess.run([*git, '-C', index, 'ls-tree', '-z', '--name-only', 'HEAD'], check=True, env=env,
                             capture_output=True, text=True).stdout
    names = set(listing.split('\0'))
    for package in packages.values():
        package.listed = package.pkgver in names
    behind = {name: packages[name] for name in (pkgver.rpartition('-')[0] for pkgver in names)
              if name in packages and not packages[name].listed}
    for package in behind.values():
        package.behind = True
    listed = subprocess.Popen(
        [*git, '-C', index, 'grep', '-a', '-i', '-E',
         rf'\.(desktop|{"|".join(KINDS)})( -> .*)?$|^/usr/share/licenses/', 'HEAD'], stdout=subprocess.PIPE, env=env)
    with listed:
        for line in listed.stdout:
            _, pkgver, path = line.decode(errors='replace').rstrip('\n').split(':', 2)
            path, _, target = path.strip().partition(' -> ')
            if (len(path) > MOST_PATH or not path.isprintable() or '\ufffd' in path) and not ENTRY.fullmatch(path):
                continue
            if pkgver in current:
                current[pkgver].files[path] = target
            elif package := behind.get(pkgver.rpartition('-')[0]):
                package.older[path] = target
    if listed.returncode:
        raise Refused("Void's file index could not be read.")
    return packages


def resolved(files, path):
    """The file a path leads to in its own package."""
    for _ in range(5):
        if path not in files:
            return None
        if not files[path]:
            return path
        path = posixpath.normpath(posixpath.join(posixpath.dirname(path), files[path]))
        if not path.isprintable() or '\ufffd' in path:
            return None
    return None


def stem(name):
    name = posixpath.basename(name)
    start, _, kind = name.rpartition('.')
    return start if start and kind.lower() in (*KINDS, 'ico', 'jpg') else name


def order(path, value):
    """Where a file comes among those an entry's Icon= may mean: the launcher's
    order, for the size drawn here, then anywhere else in the package."""
    folder, name = posixpath.split(path)
    size = re.search(r'/(\d+)x\d+', folder)
    edge = int(size[1]) if size else 0
    kind = name.rpartition('.')[2].lower()
    places = ('/usr/share/icons/hicolor/scalable/apps', None, '/usr/share/icons', '/usr/share/pixmaps')
    if path == value or name == value and folder in places[2:]:
        place = 0
    elif STANDARD.fullmatch(path):
        place = 1 + places.index(folder if folder in places else None)
    else:
        place = 9 if 'symbolic' in path else 7 if folder.endswith('/apps') else 8
    return place, edge if edge >= EDGE else 1 << 16 if not edge and kind == 'svg' else (1 << 17) - edge, \
        KINDS.index(kind), path


def places(files, value):
    """The files an entry's Icon= may mean, best first."""
    if not value:
        return []
    wanted = stem(value)
    return sorted((path for path in files if stem(path) == wanted and path.rpartition('.')[2].lower() in KINDS
                   and not FOR_ONE_BACKGROUND.search(path)), key=lambda path: order(path, value))


def licences(licence):
    """The licences an expression names, each by itself."""
    parts = re.split(r',|\bOR\b|\bAND\b|\bWITH\b', licence.replace('(', ' ').replace(')', ' '))
    return [part.strip() for part in parts if part.strip()]


def not_free(package):
    """The licences of a package that are not known to let its icon be copied and changed."""
    return [name for name in licences(package.licence)
            if name not in FREE and package.name not in REVIEWED.get(name, ('',))[0].split()]


def allowed(package):
    return package.repository != 'nonfree' and bool(licences(package.licence)) and not not_free(package)


def cleaned(text, most):
    text = UNSEEN.sub('', text)
    text = ''.join(' ' if unicodedata.category(c) in ('Zs', 'Zl', 'Zp') or c in '\t\r\n' else c for c in text
                   if c in '\t\r\n' or unicodedata.category(c) not in ('Cc', 'Cf', 'Cs', 'Co', 'Cn'))
    text = ' '.join(text.split())
    return text if len(text) <= most else text[:most - 1].rstrip() + '…'


def unescaped(text):
    return re.sub(r'\\([snrt\\])', lambda found: '\\' if found[1] == '\\' else ' ', text)


def read_entry(data):
    """The keys of a launcher entry's main group, or nothing when the launcher would not show it."""
    keys, main = {}, False
    for line in data.decode(errors='replace').splitlines():
        line = line.strip()
        if line.startswith('['):
            main = line == '[Desktop Entry]'
        elif main and not line.startswith('#') and '=' in line:
            key, _, value = line.partition('=')
            keys[key.strip()] = value.strip()
    shown = keys.get('OnlyShowIn', '')
    hidden = (keys.get('Type') != 'Application' or 'true' in (keys.get('NoDisplay'), keys.get('Hidden'))
              or shown and 'CrowbarOS' not in shown.split(';') or 'CrowbarOS' in keys.get('NotShowIn', '').split(';')
              or not keys.get('Exec') and keys.get('DBusActivatable') != 'true')
    return {} if hidden else keys


def plain_svg(data):
    """Whether an SVG links to no other file, holds no other SVG and has no
    entity that grows. It may name the W3C's own DTD, which nothing opens. Its
    style may still name a file, which rsvg-convert does not open for a picture
    it gets on standard input."""
    parser = expat.ParserCreate()

    def doctype(name, system, public, inside):
        if system and not W3C_DTD.fullmatch(system):
            raise ValueError(name)

    def entity(name, parameter, value, base, system, public, notation):
        if value is None or len(value) > MOST_ENTITY or '&' in value or '%' in value:
            raise ValueError(name)

    def element(name, attributes):
        if name.rpartition(':')[2] == 'a':
            return
        for key, value in attributes.items():
            if key.rpartition(':')[2] == 'href' and not INSIDE.match(value.strip()):
                raise ValueError(name)

    def instruction(target, text):
        if target == 'xml-stylesheet':
            raise ValueError(target)

    parser.StartDoctypeDeclHandler, parser.EntityDeclHandler = doctype, entity
    parser.StartElementHandler = element
    parser.ProcessingInstructionHandler = instruction
    try:
        parser.Parse(data, True)
    except (ValueError, LookupError, expat.ExpatError):
        return False
    return True


def size_of(data):
    """The kind and size of a picture, from its own first bytes."""
    if data.startswith(b'\x89PNG\r\n\x1a\n') and data[12:16] == b'IHDR' and len(data) > 24:
        return 'png', *struct.unpack('>II', data[16:24])
    header = re.search(rb'"\s*(\d{1,5})\s+(\d{1,5})\s+\d{1,6}\s+\d{1,2}[\s"]', data[:4096])
    if data.lstrip().startswith(b'/* XPM */') and header:
        return 'xpm', int(header[1]), int(header[2])
    return '', 0, 0


def run_tool(command, data):
    env = {'PATH': os.environ['PATH'], 'LC_ALL': 'C.UTF-8', 'HOME': '/nonexistent', 'MAGICK_THREAD_LIMIT': '1',
           'RAYON_NUM_THREADS': '1'}
    try:
        done = subprocess.run(limited(command), input=data, capture_output=True, env=env, cwd='/', timeout=60)
    except subprocess.TimeoutExpired:
        return b''
    return done.stdout if done.returncode == 0 else b''


def draw(data):
    """A picture as a square PNG, or nothing when it is unsafe, damaged or empty."""
    if data.startswith(b'\x1f\x8b'):
        unpacker = zlib.decompressobj(31)
        try:
            data = unpacker.decompress(data, MOST_IMAGE)
        except zlib.error:
            return b''
        if unpacker.unconsumed_tail:
            return b''
    kind, width, height = size_of(data)
    if not kind:
        if not plain_svg(data):
            return b''
        data = run_tool(['rsvg-convert', '-a', '-w', str(EDGE), '-h', str(EDGE)], data)
        kind, width, height = size_of(data)
    if not kind or not 0 < width <= MOST_EDGE or not 0 < height <= MOST_EDGE:
        return b''
    square = f'{EDGE}x{EDGE}'
    drawn = run_tool([shutil.which('magick') or 'convert', '-limit', 'memory', '256MiB', '-limit', 'map', '256MiB',
                      '-limit', 'disk', '0', '-limit', 'width', str(MOST_EDGE), '-limit', 'height', str(MOST_EDGE),
                      '-background', 'none', f'{kind}:-', '-resize', square, '-gravity',
                      'center', '-extent', square, '-alpha', 'background', '-strip', 'PNG32:-'], data)
    drawn = without_notes(drawn)
    pixels = decoded(drawn)
    return drawn if pixels and any(pixels[row + 1:row + 1 + 4 * EDGE].strip(b'\0')
                                   for row in range(0, len(pixels), 1 + 4 * EDGE)) else b''


def chunks(png):
    """The parts of a PNG, or nothing when any is damaged."""
    parts, at = [], 8
    while png.startswith(b'\x89PNG\r\n\x1a\n') and at + 12 <= len(png):
        length, kind = struct.unpack('>I4s', png[at:at + 8])
        body, check = png[at + 8:at + 8 + length], png[at + 8 + length:at + 12 + length]
        if check != struct.pack('>I', zlib.crc32(kind + body)):
            return []
        parts.append((kind, body))
        at += 12 + length
    return parts if at == len(png) else []


def without_notes(png):
    """A PNG with its picture alone."""
    return png[:8] + b''.join(struct.pack('>I', len(body)) + kind + body + struct.pack('>I', zlib.crc32(kind + body))
                              for kind, body in chunks(png) if kind in (b'IHDR', b'IDAT', b'IEND'))


def decoded(png):
    """The rows of a square RGBA PNG, each after its filter, or nothing when it is anything else."""
    parts = chunks(png)
    header = struct.pack('>IIBBBBB', EDGE, EDGE, 8, 6, 0, 0, 0)
    if parts[:1] != [(b'IHDR', header)] or parts[-1:] != [(b'IEND', b'')] or any(
            kind != b'IDAT' for kind, _ in parts[1:-1]):
        return b''
    unpacker, whole = zlib.decompressobj(), EDGE * (1 + 4 * EDGE)
    try:
        rows = unpacker.decompress(b''.join(body for _, body in parts[1:-1]), whole + 1)
    except zlib.error:
        return b''
    if len(rows) != whole or not unpacker.eof or any(rows[row] > 4 for row in range(0, whole, 1 + 4 * EDGE)):
        return b''
    return rows


def draw_first(package, paths, found):
    """The first of these files that can be drawn."""
    for path in paths:
        file = resolved(package.files, path)
        data = found.get(file)
        if not data:
            continue
        if package.drawing > MOST_DRAWING:
            raise Unread('its pictures take longer to draw than any should')
        began = time.monotonic()
        png = draw(data)
        package.drawing += time.monotonic() - began
        if png:
            return Icon(png, package.name, package.pkgver.rpartition('-')[2], cleaned(package.licence, 400),
                        cleaned(package.homepage, 400), file, hashlib.sha256(data).hexdigest())
    return None


def licence_files(package):
    return {path for path in package.files if LICENCE.fullmatch(path) and resolved(package.files, path) == path}


def is_common(licence, common):
    """Whether the common licences have the text of this one."""
    name = re.sub('-(only|or-later)$', '', licence)
    return name in common or name.removesuffix('.0') in common


def open_package(package, wanted, texts=()):
    """The wanted files of a package, those of its licences in `texts` by the
    name each has in the archive, and how many bytes were read."""
    if not re.fullmatch(SAFE, package.name) or not re.fullmatch(VERSIONED, package.pkgver):
        raise Unread('its name or version has an odd form')
    wanted = wanted | set(texts)
    if len(wanted) > MOST_WANTED:
        raise Unread('it has more icons and licences than any package should')
    found, count = read_package(package, wanted)
    if any(path not in found for path in texts) or sum(len(found[path]) for path in texts) > MOST_LICENCES:
        raise Unread('its licence files are too large, or not plain files')
    kept = {}
    for path in texts:
        name = LICENCE.fullmatch(path)[1].removeprefix(f'{package.name}/')
        kept[re.sub(r'[^A-Za-z0-9+._-]', '-', name).lstrip('+._-') or 'licence'] = found[path]
    return found, kept, count


def entry_id(path):
    """What a launcher calls the entry at a path."""
    return ENTRY.fullmatch(path)[1].replace('/', '-')


def read_app(package, path, data):
    """The app a launcher entry is for and what it calls its icon."""
    if data is None:
        raise Unused(f'it is over {MOST_ENTRY >> 10} KiB, or not a plain file')
    keys = read_entry(data)
    if not keys:
        raise Unused(HIDDEN)
    name = cleaned(unescaped(keys.get('Name', '')), MOST_NAME)
    if not name:
        raise Unused('it has no name')
    line = unescaped(keys.get('Comment') or keys.get('GenericName') or package.line)
    categories = dict.fromkeys(part.strip() for part in keys.get('Categories', '').split(';'))
    names = unescaped(keys.get('Icon', '')), posixpath.basename(path).removesuffix('.desktop')
    value = next((name for name in names if places(package.files, name)), names[0] or names[1])
    return App(package.name, package.pkgver, entry_id(path), name, cleaned(line, MOST_LINE),
               tuple(part for part in categories if re.fullmatch('[A-Za-z0-9-]{1,40}', part))[:20]), value


def read_apps(package):
    """The visible apps of a package, what an icon still has to be found for, why
    its other entries give no app, its licence files, and how many bytes were read."""
    entries = {path: resolved(package.files, path) for path in sorted(package.files) if ENTRY.fullmatch(path)}
    if len(entries) > MOST_ENTRIES:
        raise Unread('it has more launcher entries than any package should')
    without = {entry_id(path): 'its file has an odd name' for path in entries if not NAMED.fullmatch(entry_id(path))}
    entries = {path: file for path, file in entries.items() if file and entry_id(path) not in without}
    wanted, texts = set(entries.values()), set()
    if allowed(package):
        texts = licence_files(package)
        wanted |= {resolved(package.files, path) for path in package.files
                   if STANDARD.fullmatch(path) and path.rpartition('.')[2].lower() in KINDS} - {None}
    found, texts, count = open_package(package, wanted, texts)
    apps, needs = [], []
    for path, file in entries.items():
        try:
            app, value = read_app(package, path, found.get(file))
        except Unused as error:
            without[entry_id(path)] = str(error)
            continue
        candidates = places(package.files, value) if allowed(package) else []
        ready = list(takewhile(STANDARD.fullmatch, candidates))
        app = replace(app, icon=draw_first(package, ready, found))
        apps.append(app)
        if not app.icon:
            needs.append(Need(app, value, candidates[len(ready):][:3]))
    return apps, needs, without, texts, count


def in_turn(pool, act, items):
    """What `act` gives for each item, or why it was not read."""
    def one(item):
        try:
            return act(item)
        except Unread as error:
            return error
    return zip(items, pool.map(one, items))


class Build:
    """One run. `read` has each package that was read whole, with the others its
    apps came from: what the last edition has for it stays while none of them changes.
    A package in `unread` failed. One in `late` is ahead of the file index, or has
    nothing there though the last edition used it. `waiting` has those of them that
    matter here. An app that needed one of either keeps what it had, and is not in `read`."""

    def __init__(self, packages, last, rules, say=print):
        self.packages, self.last, self.rules, self.say = packages, last, rules, say
        self.current = {package.pkgver for package in packages.values()}
        self.apps, self.licences, self.read, self.bytes = {}, {}, {}, 0
        self.unread, self.waiting, self.without = {}, set(), {}
        used = {pkgver.rpartition('-')[0] for others in last.read.values() for pkgver in others}
        self.late = {package.name for package in packages.values()
                     if package.behind or not package.listed and package.name in used}
        self.before = {}
        for app in last.apps:
            self.before.setdefault(app.package, {})[app.entry] = app

    def unchanged(self, package):
        """Whether what the last edition has for a package would come out the same."""
        others = self.last.read.get(package.pkgver)
        return self.last.rules == self.rules and others is not None and others <= self.current

    def before_of(self, package):
        return self.before.get(package.name, {}).values()

    def keep(self, apps):
        for app in apps:
            self.apps[app.package, app.entry] = app
            if app.icon and app.icon.package in self.last.licences:
                self.licences.setdefault(app.icon.package, self.last.licences[app.icon.package])

    def keep_entry(self, package, path):
        self.keep(app for app in self.before_of(package) if app.entry == entry_id(path))

    def keep_icon(self, app, sources):
        """Gives an app the last edition's icon when that came from one of these packages."""
        last = self.before.get(app.package, {}).get(app.entry)
        if not last or not last.icon or last.icon.package not in sources:
            return False
        self.keep([replace(app, icon=last.icon)])
        return True

    def miss(self, package, error):
        self.unread[package.name] = str(error)
        self.read.pop(package.pkgver, None)
        self.say(f'{package.pkgver} was not read: {error}')

    def uses(self, name, other):
        """Has a package read again when this other one changes."""
        if name != other:
            self.read.get(self.packages[name].pkgver, set()).add(self.packages[other].pkgver)

    def again(self, name, late=()):
        """Has a package read again in the next run, by when the file index may have caught up with these others."""
        self.waiting |= set(late)
        self.read.pop(self.packages[name].pkgver, None)

    def open_all(self, pool, wanted, texts=licence_files):
        """What `open_package` gives for each package with wanted files, without those that could not be read."""
        def read(package):
            return open_package(package, wanted[package.name], texts(package))
        opened = {}
        for package, result in in_turn(pool, read, [self.packages[name] for name in wanted]):
            if isinstance(result, Unread):
                self.miss(package, result)
            else:
                opened[package.name] = result[:2]
                self.bytes += result[2]
        return opened

    def run(self):
        having, changed = [], []
        for package in self.packages.values():
            if any(map(ENTRY.fullmatch, package.older)):
                self.again(package.name, {package.name})
                self.keep(self.before_of(package))
            if not any(map(ENTRY.fullmatch, package.files)):
                continue
            having.append(package)
            if self.unchanged(package):
                self.keep(self.before_of(package))
                self.read[package.pkgver] = self.last.read[package.pkgver]
            else:
                changed.append(package)
        changed.sort(key=lambda package: -package.size)
        self.say(f'{len(having)} packages have a launcher entry. Reading {len(changed)}.')
        with ThreadPoolExecutor(READERS) as pool:
            whole, needs = self.read_changed(pool, changed)
            needs += self.follow(pool, whole)
            needs = self.look(pool, needs, self.beside)
            for need in needs:
                self.uses(need.app.package, THEME)
            self.look(pool, needs, self.in_theme())
            self.read_licences(pool)
        return self

    def read_changed(self, pool, changed):
        """Reads these packages. Gives back those that could be read, and what their apps still need."""
        whole, needs = [], []
        for done, (package, result) in enumerate(in_turn(pool, read_apps, changed), 1):
            if isinstance(result, Unread):
                self.miss(package, result)
                self.keep(self.before_of(package))
                continue
            apps, more, without, self.licences[package.name], count = result
            self.apps.update({(app.package, app.entry): app for app in apps})
            self.without.update({(package.name, entry): why for entry, why in without.items()})
            self.read[package.pkgver] = set()
            self.bytes += count
            whole.append(package)
            needs += more
            if done % 100 == 0:
                self.say(f'{done} of {len(changed)} read, {self.bytes / 1e9:.1f} GB')
        return whole, needs

    def follow(self, pool, packages):
        """The apps whose launcher entry is a link into a package beside theirs. Gives back what they need."""
        wanted, links, needs = {}, [], []
        for package in packages:
            for path, target in package.files.items():
                key = package.name, ENTRY.fullmatch(path) and entry_id(path)
                if not key[1] or key in self.without or resolved(package.files, path):
                    continue
                file = posixpath.normpath(posixpath.join(posixpath.dirname(path), target))
                beside = self.related(package)
                late = self.late.intersection(beside)
                owner = next((name for name in beside if self.packages[name].files.get(file) == ''), '')
                if owner:
                    wanted.setdefault(owner, set()).add(file)
                    links.append((package, path, owner, file))
                elif late:
                    self.again(package.name, late)
                    self.keep_entry(package, path)
                else:
                    self.again(package.name)
                    self.without[key] = 'it leads to a file no package beside it has'
        opened = self.open_all(pool, wanted, lambda package: ())
        for package, path, owner, file in links:
            if owner not in opened:
                self.again(package.name)
                self.keep_entry(package, path)
                continue
            self.uses(package.name, owner)
            try:
                app, value = read_app(package, path, opened[owner][0].get(file))
            except Unused as error:
                self.without[package.name, entry_id(path)] = str(error)
                continue
            self.apps[app.package, app.entry] = app
            needs.append(Need(app, value, places(package.files, value)[:3] if allowed(package) else []))
        return needs

    def related(self, package):
        """The packages built from the same source, and those this one needs."""
        beside = [other for other in self.packages.values() if other.source == package.source]
        needed = [self.packages[name] for name in package.needs if name in self.packages]
        return [other for other in dict.fromkeys(other.name for other in beside + needed) if other != package.name]

    def beside(self, need):
        """Where an icon may be elsewhere in an app's package or in one beside it, and which of those are late."""
        offers, late = [(need.app.package, path) for path in need.places], set()
        for name in self.related(self.packages[need.app.package]) if need.value else ():
            other = self.packages[name]
            if allowed(other):
                offers += [(name, path) for path in places(other.files, need.value)[:3]]
                late |= self.late & {name}
        return offers[:6], late

    def in_theme(self):
        """Where an icon may be in the theme. While the file index is behind on it, any may be."""
        theme = self.packages[THEME]
        files = [path for path in theme.files if IN_COLOUR.fullmatch(path)]
        late = self.late & {THEME}
        return lambda need: ([(THEME, path) for path in places(files, need.value)[:3]], late)

    def look(self, pool, needs, where):
        """Gives each app the first icon that can be drawn of those `where` offers. Gives back the apps with none.
        When a package that may have one is late or could not be read, the last edition's icon from there stays."""
        wanted, choices = {}, []
        for need in needs:
            offers, late = where(need)
            files = [(name, resolved(self.packages[name].files, path)) for name, path in offers]
            files = [(name, file) for name, file in files if file]
            choices.append((need.app, files, late))
            for name, file in files:
                wanted.setdefault(name, set()).add(file)
        opened, left = self.open_all(pool, wanted), []
        for need, (app, files, late) in zip(needs, choices):
            icon = None
            for name, file in files:
                if name in opened and not icon:
                    try:
                        icon = draw_first(self.packages[name], [file], opened[name][0])
                    except Unread as error:
                        self.miss(self.packages[name], error)
                        del opened[name]
            unsure = late | {name for name, _ in files} - opened.keys()
            if unsure:
                self.again(app.package, late)
            if icon:
                self.apps[app.package, app.entry] = replace(app, icon=icon)
                self.licences[icon.package] = opened[icon.package][1]
                self.uses(app.package, icon.package)
            elif not self.keep_icon(app, unsure):
                left.append(need)
        return left

    def read_licences(self, pool):
        """The common licences, and a text for each icon whose own package has none."""
        common = self.packages[COMMON_LICENCES]
        if common.name in self.late:
            self.waiting.add(common.name)
        else:
            opened = self.open_all(pool, {common.name: set()})
            self.licences.update({name: texts for name, (_, texts) in opened.items()})
        self.licences[common.name] = self.licences.get(common.name) or self.last.licences.get(common.name)
        if not self.licences[common.name]:
            raise Refused(f'The licences in {common.pkgver} could not be read, and no earlier archive has them.')
        sources = {name: source for name in self.without_text()
                   if name in self.packages and (source := self.same_project(self.packages[name]))}
        opened = self.open_all(pool, {source: set() for source in sources.values()})
        for name, source in sources.items():
            self.licences[name] = opened[source][1] if source in opened else self.last.licences.get(name, {})

    def same_project(self, package):
        """A package with licence files that is built from the same source, or that this one
        needs and has the same homepage and licence."""
        def same(other):
            return other.source == package.source or package.homepage and (
                (other.homepage, other.licence) == (package.homepage, package.licence))
        return next((name for name in self.related(package)
                     if licence_files(self.packages[name]) and same(self.packages[name])), None)

    def without_text(self):
        """The packages with an icon here that have no licence file, and which of their licences are not common ones."""
        lacking = {app.icon.package: [name for name in licences(app.icon.licence)
                                      if not is_common(name, self.licences[COMMON_LICENCES])]
                   for app in self.apps.values() if app.icon and not self.licences.get(app.icon.package)}
        return {name: lacking[name] for name in sorted(lacking) if lacking[name]}

    def gone(self):
        """The last edition's apps that are not in this one, and why."""
        def why(package, entry):
            if package not in self.packages:
                return 'Void no longer has the package'
            if not self.packages[package].listed:
                return "Void's file index lists nothing for the package"
            return self.without.get((package, entry), 'the package no longer has this entry')
        return {(app.package, app.entry): why(app.package, app.entry) for app in self.last.apps
                if (app.package, app.entry) not in self.apps}

    def edition(self):
        apps = [self.apps[key] for key in sorted(self.apps)]
        used = {app.icon.package for app in apps if app.icon} | {COMMON_LICENCES}
        return Edition(apps, {name: files for name, files in self.licences.items() if name in used and files},
                       self.rules, self.read)


def compact(value):
    return json.dumps(value, ensure_ascii=False, separators=(',', ':')).encode()


def save(edition, made, path):
    """Writes an edition as one archive, the same bytes for the same edition."""
    files, rows, sources, seen = {'README': README.encode()}, [], ['\t'.join(COLUMNS)], set()
    for app in edition.apps:
        name = f'{app.package}--{app.entry.removesuffix(".desktop")}.png' if app.package in seen else f'{app.package}.png'
        seen.add(app.package)
        rows.append({'package': app.package, 'pkgver': app.pkgver, 'entry': app.entry, 'name': app.name,
                     'line': app.line, 'categories': app.categories, 'icon': name if app.icon else None})
        if app.icon:
            if f'icons/{name}' in files:
                raise Refused(f'Two icons would be named {name}.')
            files[f'icons/{name}'] = app.icon.png
            sources.append('\t'.join([name, *(getattr(app.icon, column) for column in COLUMNS[1:])]))
    files['apps.json'] = compact({'schema': SCHEMA, 'made': made, 'apps': rows})
    files['build.json'] = compact({
        'rules': edition.rules, 'read': {pkgver: sorted(edition.read[pkgver]) for pkgver in sorted(edition.read)}})
    files['SOURCES.tsv'] = ('\n'.join(sources) + '\n').encode()
    for package, texts in edition.licences.items():
        files.update({f'licenses/{package}/{name}': data for name, data in texts.items()})
    with tarfile.open(path, 'w:xz', format=tarfile.PAX_FORMAT) as archive:
        for name in sorted(files):
            member = tarfile.TarInfo(name)
            member.size, member.mode = len(files[name]), 0o644
            archive.addfile(member, io.BytesIO(files[name]))


def load(path):
    """An archive's edition. Anything in it that is not as `save` writes it refuses the whole."""
    if path.stat().st_size > MOST_ARCHIVE:
        raise Refused(f'{path.name} is larger than {MOST_ARCHIVE // MIB} MiB.')
    files, held = {}, 0
    try:
        with tarfile.open(path, 'r:xz', tarinfo=Header) as archive:
            for member in archive:
                held += member.size
                if not member.isreg() or not ARCHIVED.fullmatch(member.name) or member.name in files \
                        or held > MOST_ARCHIVED:
                    raise Refused(f'{path.name} holds something it should not: {ascii(member.name)}')
                files[member.name] = archive.extractfile(member).read()
        if len(files['apps.json']) > MOST_APPS:
            raise Refused(f'apps.json is larger than {MOST_APPS // MIB} MiB.')
        listed, build = json.loads(files['apps.json']), json.loads(files['build.json'])
        header, *lines = files['SOURCES.tsv'].decode().splitlines()
        sources = {line.split('\t')[0]: dict(zip(COLUMNS[1:], line.split('\t')[1:], strict=True)) for line in lines}
        if listed['schema'] != SCHEMA or header != '\t'.join(COLUMNS) or len(sources) != len(lines):
            raise Refused(f'{path.name} is not laid out as this script writes it.')
        apps = [read_row(row, files, sources) for row in listed['apps']]
        icons = {row['icon'] for row in listed['apps'] if row['icon']}
        if icons != sources.keys() or {f'icons/{name}' for name in icons} != {
                name for name in files if name.startswith('icons/')} or len(icons) != sum(
                    app.icon is not None for app in apps):
            raise Refused(f'The icons in {path.name} are not those its apps name.')
        kept = {}
        for name, data in files.items():
            if name.startswith('licenses/'):
                _, package, text = name.split('/')
                kept.setdefault(package, {})[text] = data
        read = {pkgver: set(others) for pkgver, others in build['read'].items()}
        return Edition(apps, kept, str(build['rules']), read, str(listed['made']))
    except (KeyError, TypeError, ValueError, AttributeError, tarfile.TarError, EOFError, OSError, Unread) as error:
        raise Refused(f'{path.name} cannot be read: {error!r}') from error


def read_row(row, files, sources):
    texts = [row[key] for key in ('package', 'pkgver', 'entry', 'name', 'line', *(['icon'] if row['icon'] else []))]
    if not all(isinstance(text, str) for text in [*texts, *row['categories']]) or not row['name'] \
            or cleaned(row['name'], MOST_NAME) != row['name'] or cleaned(row['line'], MOST_LINE) != row['line'] \
            or not all(re.fullmatch(SAFE, row[key]) for key in ('package', 'entry')) \
            or not re.fullmatch(VERSIONED, row['pkgver']):
        raise Refused(f'An app is not as it should be: {ascii(row)[:300]}')
    icon = None
    if row['icon']:
        png = files[f'icons/{row["icon"]}']
        if not decoded(png):
            raise Refused(f'The icon {row["icon"]} is not a {EDGE} pixel PNG.')
        icon = Icon(png, **sources[row['icon']])
    return App(row['package'], row['pkgver'], row['entry'], row['name'], row['line'], tuple(row['categories']), icon)


def check(edition, last, unread):
    """Refuses an edition that lost apps or icons, as one made from half an index would have."""
    apps, drawn = len(edition.apps), sum(app.icon is not None for app in edition.apps)
    before, drawn_before = len(last.apps), sum(app.icon is not None for app in last.apps)
    if len(unread) > MOST_UNREAD:
        raise Refused(f'{len(unread)} packages could not be read.')
    if apps < max(LEAST_APPS, LEAST_KEPT * before):
        raise Refused(f'Only {apps} apps were found. The last file has {before}.')
    if drawn < max(LEAST_DRAWN * apps, LEAST_KEPT * drawn_before):
        raise Refused(f'Only {drawn} of {apps} apps have an icon. In the last file {drawn_before} do.')


def code(text):
    return '`' + re.sub(r'[^\w :/.,+()@~-]', '?', text[:MOST_NAMED], flags=re.ASCII) + '`'


def summary(edition, build, archive, seconds, before=''):
    """What a run did, in Markdown. `before` says why there was nothing to compare with."""
    apps = edition.apps
    none = [app for app in apps if not app.icon]
    themed = sum(app.icon is not None and app.icon.package == THEME for app in apps)
    unknown = {name: [licence for licence in not_free(build.packages[name]) if licence not in REFUSED]
               for name in sorted({app.package for app in apps} & build.packages.keys())}
    unused = {key: why for key, why in build.without.items() if why != HIDDEN}
    lines = ['## Void apps', '', '| | |', '| --- | --- |',
             f'| Apps | {len(apps)} in {len({app.package for app in apps})} packages |',
             f'| Before | {before or len(build.last.apps)} |',
             f'| Icons | {len(apps) - len(none)}, {themed} of them from {THEME} |',
             f'| Archive | {archive} |',
             f'| Read | {build.bytes / 1e9:.2f} GB |', f'| Time | {seconds:.0f} s |']
    for title, rows in (
            ('Gone since the last archive', build.gone()),
            ('Not read', {(name,): why for name, why in build.unread.items()}),
            ("Waiting for Void's file index", {(build.packages[name].pkgver,): '' for name in sorted(build.waiting)}),
            ('Entries that could not be used', unused),
            ('Licences to review', {(name,): ', '.join(names) for name, names in unknown.items() if names}),
            ('Licences with no text', {(name,): ', '.join(names) for name, names in build.without_text().items()}),
            ('No icon', {(app.package, app.entry): '' for app in none})):
        if rows:
            lines += ['', f'### {title} ({len(rows)})', '']
            lines += [f'- {" ".join(map(code, names))}' + (f': {code(why[:200])}' if why else '')
                      for names, why in rows.items()]
    return '\n'.join(lines) + '\n'


def build(folder, last_path, summary_path, fresh=False):
    began = time.monotonic()
    folder.mkdir(parents=True, exist_ok=True)
    last, before = Edition(), ''
    if fresh:
        before = 'Left aside, as this run was asked to. Nothing was compared.'
    elif last_path and last_path.exists():
        last = load(last_path)
    else:
        before = 'There is no earlier archive'
    rules = hashlib.sha256(Path(__file__).read_bytes()).hexdigest()[:16]
    with tempfile.TemporaryDirectory() as scratch:
        work = Build(read_void(scratch), last, rules, lambda text: print(text, flush=True)).run()
        edition = work.edition()
        try:
            check(edition, last, work.unread)
        except Refused:
            print(summary(edition, work, 'Refused', time.monotonic() - began, before))
            raise
        archive = 'The same as the last one, so there is nothing to publish'
        if edition != last:
            made = Path(scratch, ARCHIVE)
            save(edition, datetime.now(timezone.utc).date().isoformat(), made)
            load(made)
            archive, digest = f'{made.stat().st_size / 1e6:.2f} MB', hashlib.sha256(made.read_bytes()).hexdigest()
            shutil.copyfile(made, folder / ARCHIVE)
            (folder / f'{ARCHIVE}.sha256').write_text(f'{digest}  {ARCHIVE}\n')
    text = summary(edition, work, archive, time.monotonic() - began, before)
    print(text)
    if summary_path:
        summary_path.write_text(text)


def last_release():
    """The tag of the last published archive, or nothing."""
    listed = subprocess.run(
        ['gh', 'api', '--paginate', f'repos/{PUBLISHER}/releases?per_page=100', '--jq',
         f'.[] | select((.draft | not) and (.tag_name | startswith("{TAG}"))) | .published_at + " " + .tag_name'],
        check=True, capture_output=True, text=True).stdout.splitlines()
    return max(listed).split(' ', 1)[1] if listed else ''


def download(tag, folder):
    """The archive of a release, and its SHA-256, which must be the one published beside it."""
    subprocess.run(['gh', 'release', 'download', tag, '--repo', PUBLISHER, '--dir', folder, '--pattern', ARCHIVE,
                    '--pattern', f'{ARCHIVE}.sha256'], check=True)
    path = Path(folder, ARCHIVE)
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    if Path(folder, f'{ARCHIVE}.sha256').read_text() != f'{digest}  {ARCHIVE}\n':
        raise Refused(f'The archive of {tag} does not match its SHA-256.')
    return path, digest


def fetch_last(target):
    tag = last_release()
    if not tag:
        print('No archive has been published yet.')
        return
    with tempfile.TemporaryDirectory() as folder:
        shutil.copyfile(download(tag, folder)[0], target)
    print(f'The last archive is {tag}.')


def pin(config=ROOT / 'base/config.json'):
    tag = last_release()
    if not tag:
        raise Refused('No archive has been published yet.')
    with tempfile.TemporaryDirectory() as folder:
        archive, digest = download(tag, folder)
        load(archive)
    text = config.read_text()
    values = {'void_apps_url': f'https://github.com/{PUBLISHER}/releases/download/{tag}/{ARCHIVE}',
              'void_apps_sha256': digest}
    for key, value in values.items():
        line = f'  "{key}": {json.dumps(value)},\n'
        text, found = re.subn(rf'^  "{key}": ".*",\n', lambda _: line, text, flags=re.M)
        if not found:
            text = text.replace('  "packages": [', f'{line}  "packages": [', 1)
    if json.loads(text) != {**json.loads(config.read_text()), **values}:
        raise Refused(f'{config.name} is not laid out as expected, so it was left alone.')
    config.write_text(text)
    print(f'Pinned {tag}.')


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest='command', required=True)
    commands.add_parser('last').add_argument('archive', type=Path)
    building = commands.add_parser('build')
    building.add_argument('folder', type=Path)
    building.add_argument('--last', type=Path)
    building.add_argument('--fresh', action='store_true')
    building.add_argument('--summary', type=Path)
    commands.add_parser('pin')
    asked = parser.parse_args()
    try:
        if asked.command == 'last':
            fetch_last(asked.archive)
        elif asked.command == 'build':
            if os.environ.get('GITHUB_ACTIONS'):
                print(f'::stop-commands::{secrets.token_hex(16)}', flush=True)
            build(asked.folder, asked.last, asked.summary, asked.fresh)
        else:
            pin()
    except (Refused, Unread) as error:
        sys.exit(str(error))


if __name__ == '__main__':
    main()
