import hashlib
import io
import json
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import system_files
from system_files import Refused

SITE = 'https://example.org/debian'
KEY = 'https://example.org/key.asc'
RECIPE = f'''
[origin]
apt = "{SITE}"
suite = "stable"
component = "main"
packages = ["app", "app-cli"]

[assets]
x86_64 = "amd64"

[links]
app = "app"
cli = "cli"

[desktop]
entry = "app.desktop"

[system]
files = "app"
from = "opt/App"
leave = ["install.sh", "tool"]

[system.also]
cli = "usr/bin/cli"
'''
FILES = {'./opt/App/app': (0o755, b'\x7fELF one'), './opt/App/helper': (0o755, b'helps'),
         './opt/App/lib/data': (0o644, b'data'), './opt/App/install.sh': (0o755, b'chmod 4755 app'),
         './opt/App/tool': (0o755, b'\x7fELF tool'), './usr/share/applications/app.desktop': (0o664, b'entry')}


def ar(members):
    package = b'!<arch>\n'
    for name, data in members:
        package += f'{name:<16}{0:<12}{0:<6}{0:<6}{100644:<8}{len(data):<10}`\n'.encode() + data
        package += b'\n' * (len(data) % 2)
    return package


def tar(files, links=(), folders=()):
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode='w:xz') as archive:
        for path in folders:
            member = tarfile.TarInfo(path)
            member.type, member.mode = tarfile.DIRTYPE, 0o755
            archive.addfile(member)
        for path, (mode, data) in files.items():
            member = tarfile.TarInfo(path)
            member.mode, member.size = mode, len(data)
            archive.addfile(member, io.BytesIO(data))
        for path in links:
            member = tarfile.TarInfo(path)
            member.type, member.linkname = tarfile.SYMTYPE, 'app'
            archive.addfile(member)
    return raw.getvalue()


def deb(files, script=b'groupadd app', links=(), folders=()):
    return ar([('debian-binary', b'2.0\n'), ('control.tar.xz', tar({'./postinst': (0o755, script)})),
               ('data.tar.xz', tar(files, links, folders))])


class Maker:
    """A maker's repository, and the keys it could be signed with."""

    def __init__(self, folder):
        self.home, self.reached = folder / 'gpg', {}
        self.home.mkdir(mode=0o700)
        self.keys = [self.key(name) for name in ('maker', 'other')]
        self.reached[KEY] = self.gpg('--armor', '--export', 'maker@example.org')

    def gpg(self, *args, data=None):
        return subprocess.run(['gpg', '--homedir', self.home, '--batch', '--yes', '--quiet', '--passphrase', '', *args],
                              input=data, capture_output=True, check=True).stdout

    def key(self, name):
        self.gpg('--quick-generate-key', f'{name}@example.org', 'ed25519', 'sign', 'never')
        listed = self.gpg('--with-colons', '--list-keys', f'{name}@example.org').decode()
        return next(line.split(':')[9] for line in listed.splitlines() if line.startswith('fpr:'))

    def publish(self, version='2.0', files=FILES, signer='maker', cli='9.1-1', pool='pool/', **more):
        packages = {('app', version): deb(files, **more), ('app-cli', cli): deb({'./usr/bin/cli': (0o755, b'cli')})}
        index = ''
        for (name, version), data in packages.items():
            path = f'{pool}{name}-{version.rpartition(":")[2]}.deb'
            self.reached[f'{SITE}/{path}'] = data
            index += (f'Package: {name}\nVersion: {version}\nDepends: x\nFilename: {path}\nSize: {len(data)}\n'
                      f'SHA256: {hashlib.sha256(data).hexdigest()}\nDescription: \n Words: more\n\n')
        self.reached[f'{SITE}/dists/stable/main/binary-amd64/Packages'] = index.encode()
        self.sign(index.encode(), signer)

    def sign(self, index, signer='maker', head='Suite: stable', sums='SHA256'):
        release = (f'{head}\nDate: Thu, 17 Dec 2026 15:14:02 UTC\n'
                   f'MD5Sum:\n {"0" * 32} 1 main/binary-amd64/Packages\nSHA256:\n'
                   f' {"0" * 64} 1 main/binary-amd64/Packages.gz\n{sums}:\n'
                   f' {hashlib.sha256(index).hexdigest()} {len(index):>8} main/binary-amd64/Packages\n').replace(
                       'SHA256:\nSHA256:\n', 'SHA256:\n')
        self.reached[f'{SITE}/dists/stable/InRelease'] = self.gpg('--local-user', f'{signer}@example.org', '--clearsign',
                                                                 data=release.encode())

    def fetch(self, url):
        if url not in self.reached:
            raise Refused(f'{url} could not be fetched')
        return url, self.reached[url]


class SystemFiles(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(scratch.cleanup)
        self.folder = Path(scratch.name)
        self.addCleanup(lambda: subprocess.run(['gpgconf', '--homedir', self.folder / 'gpg', '--kill', 'all']))
        self.maker = Maker(self.folder)
        (self.folder / 'app.toml').write_text(RECIPE)
        self.list({'title': 'App', 'folder': '/opt/App', 'special': {'helper': {'mode': '2755', 'group': 'app'}},
                   'release': {'version': '1.0', 'packages': {}, 'files': 0, 'bytes': 0, 'list_sha256': ''}})

    def list(self, rule):
        (self.folder / 'app.json').write_text(json.dumps(rule))

    def look(self):
        packages = tempfile.TemporaryDirectory(dir=self.folder)
        self.addCleanup(packages.cleanup)
        with mock.patch.object(system_files, 'fetch', self.maker.fetch):
            return system_files.look('app', Path(packages.name), self.folder, self.folder,
                                     {'app': (KEY, self.maker.keys[0])})

    def refused(self, why):
        with self.assertRaisesRegex(Refused, why):
            self.look()

    def test_a_release_is_listed_as_the_installer_and_the_root_helper_read_it(self):
        self.maker.publish()
        rule, _ = self.look()
        app, cli, helper, data = (hashlib.sha256(data).hexdigest()
                                  for data in (b'\x7fELF one', b'cli', b'helps', b'data'))
        text = (f'{app}  0755 root app\n{cli}  0755 root cli\n'
                f'{helper}  2755 app helper\n{data}  0644 root lib/data\n')
        release = rule['release']
        self.assertEqual((release['version'], release['files'], release['bytes']), ('2.0', 4, 20))
        self.assertEqual(release['list_sha256'], hashlib.sha256(text.encode()).hexdigest())
        package = self.maker.reached[f'{SITE}/pool/app-cli-9.1-1.deb']
        self.assertEqual(release['packages']['app-cli'], {
            'version': '9.1-1', 'path': 'pool/app-cli-9.1-1.deb', 'sha256': hashlib.sha256(package).hexdigest(),
            'bytes': len(package)})
        self.list(rule)
        again, said = self.look()
        self.assertEqual(again, rule)
        self.assertIn('CrowbarOS lists the newest release, App 2.0.', said)

    def test_only_what_the_maker_signed_is_listed(self):
        self.maker.publish(signer='other')
        self.refused('not signed with the key')
        self.maker.publish()
        signed = dict(self.maker.reached)
        index, package = f'{SITE}/dists/stable/main/binary-amd64/Packages', f'{SITE}/pool/app-2.0.deb'
        for changed, why in [(index, 'Packages is not what the maker signed'), (package, 'is not what the maker signed')]:
            self.maker.reached = {**signed, changed: signed[changed].replace(b'a', b'b', 1)}
            self.refused(why)
        release = f'{SITE}/dists/stable/InRelease'
        self.maker.reached = {**signed, release: signed[release].replace(b'Suite: stable', b'Suite: stale')}
        self.refused('not signed with the key')
        self.maker.reached = {**signed, KEY: self.maker.gpg('--armor', '--export', 'other@example.org')}
        self.refused('not signed with the key')

    def test_words_around_the_signed_ones_are_never_read(self):
        self.maker.publish()
        forged = b'Package: app\nVersion: 3.0\nFilename: pool/evil.deb\nSize: 1\nSHA256: ' + b'0' * 64 + b'\n\n'
        release = f'{SITE}/dists/stable/InRelease'
        lie = f'SHA256:\n {hashlib.sha256(forged).hexdigest()} {len(forged)} main/binary-amd64/Packages\n\n'.encode()
        self.maker.reached[release] = lie + self.maker.reached[release]
        self.maker.reached[f'{SITE}/dists/stable/main/binary-amd64/Packages'] = forged
        with self.assertRaises(Refused):
            self.look()

    def test_only_a_release_of_the_suite_the_recipe_names_and_still_in_date_is_listed(self):
        self.maker.publish()
        index = self.maker.reached[f'{SITE}/dists/stable/main/binary-amd64/Packages']
        for head, why in [('Suite: beta', "of 'beta'"), ('Suite: beta\nCodename: sid', "of 'beta'"),
                          ('Origin: stable', 'of no suite'),
                          ('Suite: stable\nValid-Until: Fri, 18 Dec 2026 15:14:02 UTC', 'until Fri, 18 Dec 2026'),
                          ('Suite: stable\nValid-Until: soon', 'until soon')]:
            with self.subTest(head):
                self.maker.sign(index, head=head)
                self.refused(why)
        for head in ['Suite: stable', 'Suite: 12\nCodename: stable',
                     'Suite: stable\nValid-Until: Fri, 18 Dec 2076 15:14:02 UTC']:
            with self.subTest(head):
                self.maker.sign(index, head=head)
                self.assertIn('The index is of Thu, 17 Dec 2026 15:14:02 UTC.', self.look()[1])

    def test_a_sum_from_another_part_of_the_release_is_never_taken(self):
        self.maker.publish()
        index = self.maker.reached[f'{SITE}/dists/stable/main/binary-amd64/Packages']
        self.maker.sign(index, sums='Withdrawn')
        self.refused('names no main/binary-amd64/Packages')

    def test_an_older_release_is_never_listed(self):
        self.maker.publish('10.0')
        self.list(self.look()[0])
        for app, cli, why in [('9.9', '9.1-1', 'app 9.9, and CrowbarOS lists the newer 10.0'),
                              ('10.0', '8.10-2', 'app-cli 8.10-2, and CrowbarOS lists the newer 9.1-1'),
                              ('10.1', '9.1-0', 'app-cli 9.1-0, and CrowbarOS lists the newer 9.1-1'),
                              ('10.1', '9.1', 'app-cli 9.1, and CrowbarOS lists the newer 9.1-1')]:
            with self.subTest(why):
                self.maker.publish(app, cli=cli)
                self.refused(f'offers {why}')
        for app, cli in [('10.0', '9.1-10'), ('10.0', '10.0-1'), ('10.0', '1:1.0-1')]:
            with self.subTest(cli):
                self.maker.publish(app, cli=cli)
                rule, said = self.look()
                self.assertEqual(rule['release']['packages']['app-cli']['version'], cli)
                self.assertRegex(said, rf'app-cli {cli} at \S+, and CrowbarOS lists 9\.1-1\.')

    def test_a_release_root_could_not_put_in_place_is_refused(self):
        program = FILES['./opt/App/app']
        for files, more, why in [
            (FILES, {'links': ['./opt/App/link']}, 'opt/App/link is no plain file'),
            ({path: held for path, held in FILES.items() if 'helper' not in path}, {}, 'hold no helper'),
            ({**FILES, './opt/App/cli': program}, {}, 'hold cli twice'),
            ({**FILES, './opt/App/two words': program}, {}, 'plain path'),
            ({**FILES, './opt/App/a/../app2': program}, {}, 'plain path'),
            ({**FILES, **{f'./opt/App/{number}': program for number in range(256)}}, {}, '256 files at most'),
            ({path: held for path, held in FILES.items() if path != './opt/App/app'}, {}, 'no program app'),
            ({**FILES, './opt/App/app': (0o644, b'words')}, {}, 'no program app'),
            ({**FILES, './opt/App/helper': (0o644, b'words')}, {}, 'no program helper'),
            ({path: held for path, held in FILES.items() if 'desktop' not in path}, {}, 'no launcher entry'),
        ]:
            with self.subTest(why):
                self.maker.publish(files=files, **more)
                self.refused(why)

    def test_a_package_or_a_key_that_is_none_is_refused_and_a_path_without_a_folder_is_not(self):
        self.maker.publish(pool='')
        self.assertEqual(self.look()[0]['release']['packages']['app']['path'], 'app-2.0.deb')
        whole = deb(FILES)
        parts = [('debian-binary', b'2.0\n'), ('control.tar.xz', tar({})), ('data.tar.xz', tar(FILES))]
        for package in [b'', whole[:-4], whole[:90], ar(parts[:2]), ar([*parts, ('data.tar.xz', tar({}))]),
                        ar([*parts, ('control.tar', tar({}))]), whole.replace(b'4         `', b'-60       `', 1),
                        whole.replace(b'4         `', b'4x        `', 1), whole.replace(b'`\n', b'``', 1),
                        ar([*parts[:2], ('data.tar.xz', b'words')])]:
            with self.subTest(package[:80]), self.assertRaises(Refused):
                system_files.archives(package)
        self.maker.reached[KEY] = b'<html>'
        self.refused('no key')

    def test_what_lies_outside_the_folder_is_told_when_it_comes_goes_or_changes_its_mode(self):
        self.maker.publish()
        first, said = self.look()
        self.assertIn('Outside opt/App, where root puts nothing:\n  usr/share/applications/app.desktop: 0664, new', said)
        self.list(first)
        files = {**FILES, './usr/share/applications/app.desktop': (0o4755, b'entry'),
                 **{f'./usr/share/{number}': (0o644, b'') for number in range(40)},
                 './usr/bin/another': (0o4755, b'\x7fELF'), './etc/cron.d/app\n  all is well': (0o644, b'* * * * *')}
        self.maker.publish('2.1', files, links=['./usr/bin/linked'])
        said = self.look()[1]
        for line in ['  usr/bin/another: 4755, new', '  usr/bin/linked: 0644, a link to app, new',
                     "  'etc/cron.d/app\\n  all is well': 0644, new",
                     '  usr/share/applications/app.desktop: 0664 was, 4755 is', '  usr/share/39: 0644, new']:
            self.assertIn(line, said)
        self.list(self.look()[0])
        self.maker.publish('2.2')
        said = self.look()[1]
        self.assertIn('  usr/bin/another: 4755, gone', said)
        self.maker.publish('2.3', {**FILES, './opt/App/lib/data': (0o644, b'more')})
        self.list(self.look()[0])
        self.maker.publish('2.4')
        self.assertNotIn('Outside', self.look()[1])

    def test_a_first_release_is_told_by_its_files_and_not_by_the_folders_above_them(self):
        self.maker.publish(folders=['./', './opt/', './opt/App/', './usr/', './usr/share/', './usr/share/applications/'])
        _, told = self.look()[1].split('Outside opt/App, where root puts nothing:\n')
        self.assertEqual(told, '  usr/share/applications/app.desktop: 0664, new')

    def test_what_changed_since_the_last_release_is_told(self):
        self.maker.publish()
        self.list(self.look()[0])
        files = {**FILES, './opt/App/app': (0o755, b'\x7fELF two'), './opt/App/lib/data': (0o755, b'data'),
                 './opt/App/new': (0o644, b'new'), './opt/App/tool': (0o755, b'\x7fELF more')}
        self.maker.publish('2.1', files, script=b'groupadd another')
        said = self.look()[1]
        for line in ['CrowbarOS lists another release than the newest, App 2.1.',
                     'app 2.1 at pool/app-2.1.deb, and CrowbarOS lists 2.0.', '1 of 4 files have other contents.',
                     'New files:\n  new',
                     '  lib/data: 0644 root was, 0755 root is', 'something new:\n  postinst of app']:
            self.assertIn(line, said)
        self.assertNotIn('tool', said)
        self.assertNotIn('Files that went', said)
        del self.maker.reached[f'{SITE}/pool/app-2.0.deb']
        self.assertIn('What changed is not known', self.look()[1])

    def test_each_app_with_system_files_has_a_rule_a_key_and_the_text_the_script_writes(self):
        recipes = {path.stem: tomllib.loads(path.read_text()) for path in system_files.RECIPES.glob('*.toml')}
        with_files = {name for name, recipe in recipes.items() if 'system' in recipe}
        self.assertEqual(with_files, set(system_files.SIGNERS))
        self.assertEqual(with_files, {path.stem for path in system_files.RULES.glob('*.json')})
        for name in with_files:
            text = (system_files.RULES / f'{name}.json').read_text()
            self.assertEqual(text, system_files.written(json.loads(text)))


if __name__ == '__main__':
    unittest.main()
