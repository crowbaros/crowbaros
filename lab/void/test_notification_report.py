import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import guest
import notification_report
from scenarios import compact_notifications as compact


class DockReport(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.before = Path(temp.name) / 'old'
        self.after = Path(temp.name) / 'new'
        self.issue = dict(number=15, title='Notifications hide the dock', body='640×400 at 300% in Dark. Private text.')
        self.head = 'b' * 40
        self.images = {}
        self.run_files(self.before, 'a' * 40, [108, 180, 252], False)
        self.run_files(self.after, self.head, [75, 132, 189], True)
        pixels = patch.object(guest, 'png_pixels', side_effect=self.images.__getitem__)
        pixels.start()
        self.addCleanup(pixels.stop)

    def run_files(self, folder, revision, tops, passed):
        folder.mkdir()
        name = 'notifications-dark-300'
        clear = compact.clearance_check(name + '-stack')
        boxes = [(36, top, 603, top + 54) for top in tops]
        checks = [dict(name=compact.BUILD_CHECK, passed=True), dict(name=clear, passed=passed, detail=str(boxes)),
                  dict(name=compact.RESTORE_CHECK, passed=True)]
        (folder / 'results.json').write_text(json.dumps(checks))
        (folder / 'run.json').write_text(json.dumps(dict(revision=revision, dirty=False)))
        (folder / 'desktop.log').write_text(
            f'Notification profile compact at {revision} (dirty=False)\n'
            f'{"PASS" if passed else "FAIL"}: {clear}\nRESULT: {2 + passed} passed, {1 - passed} failed\n')
        blank = [bytes(640 * 3)] * 400
        filled = blank.copy()
        for left, top, right, bottom in boxes:
            row = bytes(left * 3) + bytes(compact.CANVAS['dark']) * (right - left) + bytes((640 - right) * 3)
            filled[top:bottom] = [row] * (bottom - top)
        for stage, rows in [('before', blank), ('stack', filled)]:
            path = folder / f'{name}-{stage}.png'
            path.write_bytes(b'frame')
            self.images[path] = (640, 400, rows)
        if passed:
            sample = dict(capture=name, theme='dark', percent=300, size=[640, 400], bounds=boxes)
            data = dict(profile='compact', built=True, dirty=False, revision=revision, cases=[sample])
            (folder / 'measurements.json').write_text(json.dumps(data))

    def report(self):
        return notification_report.report(self.issue, 'dark-300', self.before, self.after, self.head)

    def test_match_the_overlap_to_the_fix_without_echoing_the_report_or_local_paths(self):
        first = notification_report.report(self.issue, 'dark-300', self.before)
        self.assertNotIn('after', first)
        self.issue['number'] += 1
        pair = self.report()
        self.assertEqual(pair['signature'], first['signature'])
        self.assertEqual((pair['before']['clearance'], pair['after']['clearance']), (-50, 13))
        self.assertNotIn('Private', json.dumps(pair))
        self.assertNotIn(str(self.before), json.dumps(pair))

    def test_reports_from_other_displays_scales_or_themes_do_not_match(self):
        for body in ('1280x800 at 300%', '640x400 at 200%', 'Light 640×400 300%'):
            self.issue['body'] = body
            with self.subTest(body=body), self.assertRaises(ValueError):
                self.report()

    def test_reject_wrong_revisions_unrelated_failures_and_inconsistent_artifacts(self):
        for folder, file, old, new in [
            (self.before, 'run.json', 'false', 'true'),
            (self.before, 'desktop.log', 'RESULT', 'NOT EVIDENCE'),
            (self.before, 'results.json', 'dark-300-stack', 'unrelated'),
            (self.after, 'measurements.json', self.head, 'c' * 40),
            (self.after, 'measurements.json', '243', '299'),
            (self.after, 'measurements.json', 'true', 'false'),
        ]:
            path = folder / file
            contents = path.read_text()
            with self.subTest(file=file, change=new), self.assertRaises(ValueError):
                path.write_text(contents.replace(old, new))
                self.report()
            path.write_text(contents)
        self.head = 'd' * 40
        with self.assertRaisesRegex(ValueError, 'revision being reviewed'):
            self.report()

    def test_a_passing_stack_cannot_be_reused_as_the_failure(self):
        name = 'notifications-dark-300-stack.png'
        self.images[self.before / name] = self.images[self.after / name]
        with self.assertRaisesRegex(ValueError, 'recorded bounds'):
            self.report()
