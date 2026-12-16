import base64
from contextlib import nullcontext
from pathlib import Path
import unittest
from unittest.mock import Mock, call, patch

import desktop_check
from desktop_session import CANVAS
import guest
from scenarios import documents


class DocumentChecks(unittest.TestCase):
    def setUp(self):
        self.session = Mock()
        self.session.work = Path('run')
        self.session.person.return_value = ('person', '/home/person')
        self.session.backup_config.return_value = nullcontext('/tmp/with space')
        self.session.check.side_effect = lambda name, passed, *_: self.assertTrue(passed, name)
        self.session.wait.side_effect = self.wait

    def wait(self, name, probe, **kwargs):
        value = probe()
        self.assertTrue(value, name)
        return value

    def run_check(self, app):
        programs = ['crowbaros-' + app, 'crowbaros-shell', 'crowbar-compositor']
        built = {name: 'digest-' + name for name in programs}
        digests = '\n'.join(f'{built[name]}  /usr/local/bin/{name}' for name in programs)
        run = self.session.run.side_effect
        self.session.run.side_effect = lambda cmd: digests if cmd.startswith('sha256sum ') else run(cmd)
        with patch.object(desktop_check, 'unlock_desktop') as unlock, patch.object(documents, 'frame') as capture:
            capture.side_effect = [[bytes([v]) * 2000] for v in range(0, 210, 30)]
            desktop_check.ONLY[app](self.session, built)
        unlock.assert_called_once_with(self.session)
        self.session.run.assert_any_call('sha256sum ' + ' '.join('/usr/local/bin/' + name for name in programs))
        return [c.args[4] for c in capture.call_args_list]

    def test_frame_ignores_the_dock_and_waits_out_a_stale_or_partial_document(self):
        dark = bytes(1280 * 3)
        white = bytes([255]) * len(dark)
        old = [dark] * 960
        stale = [dark] * 900 + [white] * 60
        partial = [dark] * 180 + [white] * 780
        ready = [dark] * 200 + [white] * 760
        frames = [stale, stale, partial, ready, ready]
        self.session.snapshot.return_value = self.editor_window()

        def wait(name, probe, **kwargs):
            for _ in frames[:-1]:
                self.assertFalse(probe(), name)
            result = probe()
            self.assertTrue(result, name)
            return result

        self.session.wait.side_effect = wait
        with patch.object(guest, 'png_pixels', side_effect=[(1280, 960, rows) for rows in frames]):
            documents.frame(self.session, 'Editor', 'notes.md', 'one', '03-edited', lambda body: True,
                            [row[64 * 3:940 * 3] for row in old[80:670]])

    def test_wrong_document_or_lost_focus_fails(self):
        for key, wrong in [('address', 'two'), ('class', 'other'), ('title', 'other.md — Editor')]:
            window = self.editor_window()
            window['active'][key] = wrong
            self.session.snapshot.return_value = window
            self.session.wait.side_effect = None
            with self.subTest(key=key), self.assertRaisesRegex(AssertionError, 'keyboard focus'):
                documents.frame(self.session, 'Editor', 'notes.md', 'one', '01-open', lambda body: True)

    def editor_window(self):
        return {'active': {'address': 'one', 'title': 'notes.md — Editor', 'class': 'com.crowbaros.Editor'}}

    def editor(self, *, early=False, stale=False, crlf=False):
        saved = documents.NOTE.replace('draft', 'ready')
        original = documents.NOTE.replace('\n', '\r\n') if crlf else documents.NOTE
        reads = iter([saved if early else original, saved, saved])

        def read(cmd):
            note = next(reads)
            if cmd.startswith('cat '):
                return note.replace('\r\n', '\n')
            self.assertEqual(cmd, "base64 '/tmp/with space/notes.md'")
            return base64.encodebytes(note.encode()).decode()

        self.session.run.side_effect = read
        self.session.clipboard.return_value = (documents.NOTE if stale else saved).encode()
        self.session.snapshot.side_effect = [self.editor_window(), {'clients': []}] * 2
        return self.run_check('editor')

    def test_a_blank_editor_cannot_pass_as_a_reopened_note(self):
        canvas = bytes(CANVAS['dark']) * 876
        background = bytes([40]) * len(canvas)
        body = [background] * 80 + [canvas] * 510
        self.assertFalse(documents.note_visible(body))
        body[150] = bytes([220]) * 600 + canvas[600:]
        self.assertTrue(documents.note_visible(body))

    def test_edit_cancel_close_preview_save_and_reopen(self):
        self.assertEqual(self.editor(), ['01-open', '02-replace', '03-edited', '04-discard', '05-preview',
                                         '06-saved', '07-reopened'])
        self.assertEqual(self.session.key.call_args_list, [
            call('ctrl', 'h'), call('ctrl', 'w'), call('ctrl', 'shift', 'p'), call('ctrl', 'shift', 'p'),
            call('ctrl', 's'), call('ctrl', 'w'), call('ctrl', 'a'), call('ctrl', 'c'), call('ctrl', 'w')])
        self.assertEqual(self.session.type.call_args_list, [call('draft'), call('ready')])
        self.assertEqual(self.session.tap.call_args_list, [call('ret'), call('ret'), call('esc')])
        self.assertEqual([c.args[0] for c in self.session.as_app.call_args_list],
                         ["xdg-open '/tmp/with space/notes.md'"] * 2)

    def test_unsaved_edit_must_not_reach_disk(self):
        with self.assertRaisesRegex(AssertionError, 'untouched'):
            self.editor(early=True)

    def test_a_line_ending_change_before_save_is_detected(self):
        with self.assertRaisesRegex(AssertionError, 'untouched'):
            self.editor(crlf=True)

    def test_reopening_must_show_the_saved_text(self):
        with self.assertRaisesRegex(AssertionError, 'reopened buffer'):
            self.editor(stale=True)
