from contextlib import redirect_stderr, redirect_stdout
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import interaction_report as report
import interaction_timing as cli
from scenarios import interactions as driver


class Observations(unittest.TestCase):
    def test_a_blink_does_not_count_as_a_glyph_or_preview(self):
        frame = bytearray(220 * 3840)
        for y in range(10):
            frame[(9 + y) * 3840 + 121 * 3 + 1] = 220
        self.assertEqual(driver.typed(frame), 10)
        self.assertFalse(driver.preview(frame))
        now = 0

        def read():
            nonlocal now
            now += 0.006
            if now >= 0.018:
                frame[10 * 3840 + 370:10 * 3840 + 430] = bytes([255]) * 60
            return frame

        with patch.object(driver.time, 'monotonic', lambda: now):
            sample = driver.response(Mock(), read, lambda p: driver.typed(p) > 13, 'glyph')
        self.assertEqual(sample['polls_ms'], [6, 12, 18])
        frame[45 * 3840:50 * 3840] = bytes([255]) * (5 * 3840)
        self.assertTrue(driver.preview(frame))

    def test_missing_visual_response_times_out(self):
        with patch.object(driver.time, 'monotonic', side_effect=[0, 0, 1, 3]):
            with self.assertRaisesRegex(TimeoutError, 'letter'):
                driver.response(Mock(), Mock(), lambda p: False, 'letter')

    def test_a_caret_in_the_scrolling_region_does_not_count_as_motion(self):
        self.assertFalse(driver.rows_moved(bytes(200), bytes([1]) * 20 + bytes(180)))
        self.assertTrue(driver.rows_moved(bytes(200), bytes([1]) * 200))

    def test_invalid_display_or_short_capture_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'screen.ppm'
            for header in (b'P6\n640 480\n255\n', b'P6\n1280 960\n255\n'):
                path.write_bytes(header)
                with self.assertRaises(AssertionError):
                    driver.read_screen(Mock(), path)

    def test_scroll_uses_observed_changes_and_records_actual_input_spacing(self):
        now = 0
        qmp = Mock()

        def read():
            nonlocal now
            now += .005
            return bytes([int(now * 1000 >= 20) + int(now * 1000 >= 45)]) * 200

        with patch.object(driver.time, 'monotonic', lambda: now), patch.object(driver, 'WHEEL_STEPS', 4), \
                patch.object(driver, 'visible_rows', lambda p: p):
            burst, last_rows = driver.scroll(qmp, read)
            self.assertEqual(last_rows, bytes([2]) * 200)
            self.assertEqual(len(burst['sent_ms']), 4)
            self.assertEqual(burst['updates_ms'], [15, 40])
            self.assertEqual(qmp.command.call_count, 4)
            self.assertEqual(burst['sent_ms'][0], 0)
            self.assertGreaterEqual(burst['polls_ms'][-1], burst['sent_ms'][-1] + 200)
            with self.assertRaisesRegex(AssertionError, 'no visible movement'):
                driver.scroll(qmp, read)

    def test_clipboard_checks_the_whole_document(self):
        s = Mock()
        s.clipboard.return_value = b'partial'
        s.check.side_effect = lambda name, passed: self.assertTrue(passed, name)
        with patch.object(driver, 'response'), patch.object(driver, 'preview', return_value=False), \
                patch.object(driver.time, 'sleep'):
            with self.assertRaisesRegex(AssertionError, 'entire edited note'):
                driver.exercise(s, lambda: bytes(220 * 3840), 1)

    def test_a_last_update_after_sampling_invalidates_the_burst(self):
        now = 0
        s = Mock()
        s.clipboard.return_value = ('m' + driver.NOTE).encode()

        def read():
            nonlocal now
            now += .005
            return bytes([int(now >= .025) + int(now >= .050) + int(now >= .310)]) * 200

        def select_row():
            nonlocal now
            now += .300

        s.qmp.click.side_effect = select_row
        with patch.object(driver.time, 'monotonic', lambda: now), patch.object(driver.time, 'sleep'), \
                patch.object(driver, 'response'), patch.object(driver, 'WHEEL_STEPS', 4), \
                patch.object(driver, 'visible_rows', lambda p: p), patch.object(driver, 'current_row', side_effect=[10, 18]):
            with self.assertRaisesRegex(AssertionError, 'after sampling'):
                driver.exercise(s, read, 1)


def fixture():
    return {
        'target': 'vm', 'build': 'fresh', 'dirty': False, 'revision': 'abc123',
        'workload': {'runs': 1, 'steps': 4, 'wheel_hz': 60},
        'trace': {
            'keys': [{'polls_ms': [5, 10, 15]}],
            'clicks': [{'polls_ms': [10, 20, 30]}],
            'scroll': [{'start_row': 10, 'end_row': 18, 'sent_ms': [0, 17, 34, 50],
                        'polls_ms': [5, 10, 20, 30, 40, 50, 250], 'updates_ms': [10, 20, 40]}],
        },
    }


class Reports(unittest.TestCase):
    def test_percentiles_count_only_changed_frames_and_keep_trailing_stalls(self):
        self.assertEqual(report.distribution(range(1, 101))['p95'], 95)
        data = fixture()
        data['trace']['scroll'][0]['updates_ms'] = [10, 20]
        metrics = report.summarize(data)
        self.assertEqual(metrics['wheel_to_motion_ms']['median'], 10)
        self.assertEqual(metrics['scroll_gap_ms']['max'], 30)
        self.assertEqual(metrics['updates_per_burst']['median'], 2)
        self.assertEqual(metrics['rows_per_burst']['median'], 8)
        self.assertEqual(metrics['wheel_interval_ms']['n'], 3)

    def test_mismatched_or_partial_work_is_rejected(self):
        for key, value in [('build', 'reused'), ('target', 'other'), ('workload', {'runs': 2})]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                report.compare(fixture(), fixture() | {key: value})
        for key, value in [('end_row', 10), ('end_row', 15), ('end_row', 18.5), ('start_row', float('nan')),
                           ('sent_ms', [0]), ('updates_ms', [10, 22]),
                           ('updates_ms', [20, 10]), ('polls_ms', [2, float('nan')])]:
            after = fixture()
            after['trace']['scroll'][0][key] = value
            with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                report.compare(fixture(), after)
        for key in ('keys', 'clicks', 'scroll'):
            after = fixture()
            after['trace'][key] = []
            with self.subTest(key=key), self.assertRaises(ValueError):
                report.compare(fixture(), after)

    def test_first_preview_uses_trial_order_and_stays_in_the_median(self):
        before = fixture()
        before['workload']['runs'] = 2
        for samples in before['trace'].values():
            samples.append(samples[0].copy())
        before['trace']['clicks'][1] = {'polls_ms': [10, 20, 30, 40]}
        metrics = report.summarize(before)
        self.assertEqual(metrics['click_to_preview_ms']['median'], 35)
        self.assertIn('First Preview 30.00 ms', report.summary_text(before | {'metrics': metrics}))
        after = before | {'trace': before['trace'] | {'clicks': before['trace']['clicks'][::-1]}}
        result = report.compare(before, after)
        self.assertEqual(result['metrics']['click_to_preview_ms']['first_delta'], 10)
        self.assertIn('First Preview before=30.00 ms  after=40.00 ms', report.comparison_text(result))

    def test_same_revision_shifts_can_exceed_sampling_resolution(self):
        before, repeat = fixture(), fixture()
        for data in (before, repeat):
            data['trace']['scroll'][0]['polls_ms'] = list(range(5, 251, 5))
        before['trace']['clicks'][0]['polls_ms'] = [*range(5, 85, 5), 84.67]
        repeat['trace']['clicks'][0]['polls_ms'] = [*range(5, 71, 5), 71.11]
        text = report.comparison_text(report.compare(before, repeat))
        self.assertIn('same revision', text)
        self.assertIn('--repeat', text)
        result = report.compare(before, before | {'revision': 'different'}, repeat)
        self.assertEqual(result['metrics']['click_to_preview_ms']['baseline_spread']['median'], 13.56)
        self.assertGreater(13.56, result['sample_p95_ms'])
        self.assertIn('13.56', report.comparison_text(result))
        for bad in [{'revision': 'different'}, {'dirty': True}, {'workload': {}}, {'build': 'reused'}]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                report.compare(before, before, repeat | bad)

    def test_output_copy_cannot_stand_in_for_a_second_baseline(self):
        with tempfile.TemporaryDirectory() as tmp:
            paths = [Path(tmp) / name for name in ('interaction-timing.json', 'after.json', 'output.json')]
            for path, data in zip(paths, (fixture(), fixture() | {'revision': 'candidate'}, fixture())):
                path.write_text(json.dumps(data))
            with redirect_stderr(io.StringIO()) as error, redirect_stdout(io.StringIO()), self.assertRaises(SystemExit):
                cli.main(['compare', str(paths[0]), str(paths[1]), '--repeat', str(paths[2])])
            self.assertIn('separate baseline run', error.getvalue())

    def test_offline_comparison_recomputes_deltas_from_raw_events(self):
        changed = fixture()
        changed['trace']['keys'][0]['polls_ms'].append(45)
        changed['metrics'] = {'key_to_glyph_ms': {'median': 1}}
        with tempfile.TemporaryDirectory() as tmp, patch.object(cli.desktop_check, 'run_guest') as boot:
            paths = [Path(tmp) / name for name in ('before.json', 'after.json')]
            for path, data in zip(paths, (fixture(), changed)):
                path.write_text(json.dumps(data))
            args = ['compare', *map(str, paths)]
            with redirect_stdout(io.StringIO()) as output:
                self.assertEqual(cli.main(args + ['--json']), 0)
            key = json.loads(output.getvalue())['metrics']['key_to_glyph_ms']
            self.assertEqual((key['median_delta'], key['p95_pct']), (30, 200))
            with redirect_stdout(io.StringIO()) as output:
                cli.main(args)
            self.assertIn('+30.00', output.getvalue())
            with redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                cli.main(['--runs', '0'])
            boot.assert_not_called()
