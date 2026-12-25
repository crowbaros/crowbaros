import subprocess
import tempfile
import time
import unittest
from pathlib import Path

WRAPPER = Path(__file__).parent / 'desktop/xdg-open'
UPSTREAM = Path('/usr/bin/xdg-open')


class OpenLinks(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.env = dict(WAYLAND_DISPLAY='wayland-test', HOME=temporary.name,
                        PATH=f'{temporary.name}:/usr/bin:/bin', BROWSER='/bin/false',
                        XDG_CONFIG_HOME=temporary.name, XDG_DATA_HOME=temporary.name,
                        XDG_DATA_DIRS=temporary.name, XDG_CONFIG_DIRS=temporary.name)

    def test_https_link_returns_with_browser_running_and_output_pipes_closed(self):
        self.check_browser('https://example.org/login?a=1&b=x%20y#test')

    def test_http_scheme_is_case_insensitive(self):
        self.check_browser('HtTp://example.org/path?q=x+y%2Fz')

    def check_browser(self, url):
        apps = self.root / 'applications'
        apps.mkdir()
        browser = self.root / 'browser'
        browser.write_text("""#!/bin/sh
echo started
echo started >&2
printf '%s\\n' "$@" > "$HOME/link"
touch "$HOME/ready"
while [ -d "$HOME" ] && [ ! -f "$HOME/release" ]; do sleep 0.05; done
touch "$HOME/done"
""")
        browser.chmod(0o755)
        scheme = url.split(':', 1)[0].lower()
        handler = f'x-scheme-handler/{scheme}'
        (apps / 'browser.desktop').write_text(
            '[Desktop Entry]\nType=Application\nName=Browser\nExec=browser %u\n'
            f'MimeType={handler};\n')
        (self.root / 'mimeapps.list').write_text(
            f'[Default Applications]\n{handler}=browser.desktop\n')
        try:
            result = subprocess.run([WRAPPER, url], env=self.env, capture_output=True, timeout=30)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual((result.stdout, result.stderr), (b'', b''))
            self.wait_for('ready')
            self.assertEqual((self.root / 'link').read_text(), url + '\n')
            self.assertFalse((self.root / 'done').exists())
        finally:
            (self.root / 'release').touch()
        self.wait_for('done')

    def wait_for(self, name):
        for _ in range(1000):
            if (self.root / name).exists():
                return
            time.sleep(0.02)
        self.fail(f'Browser did not create {name}')

    def test_missing_browser_reports_failure_without_printing_the_link(self):
        url = 'https://example.org/login?code=private'
        result = subprocess.run([WRAPPER, url], env=self.env, capture_output=True, timeout=30)
        self.assertEqual(result.returncode, 4)
        self.assertIn(b'browser', result.stderr)
        self.assertNotIn(url.encode(), result.stderr + result.stdout)

    @unittest.skipUnless(UPSTREAM.is_file(), 'xdg-utils is not installed')
    def test_other_calls_keep_xdg_utils_output_and_status(self):
        env = dict(self.env, BROWSER='/bin/echo')
        headless = dict(env, WAYLAND_DISPLAY='')
        url = 'https://example.org/'
        for session, args in [(env, []), (env, ['--version']), (env, [url, 'extra']),
                              (env, [self.root / 'missing file']), (env, ['mailto:a@example.org']),
                              (headless, [url])]:
            with self.subTest(args=args):
                expected, actual = [
                    subprocess.run([program, *args], env=session, capture_output=True, timeout=30)
                    for program in (UPSTREAM, WRAPPER)
                ]
                self.assertEqual(actual.returncode, expected.returncode)
                self.assertEqual(actual.stdout, expected.stdout)
                self.assertEqual(actual.stderr, expected.stderr)
