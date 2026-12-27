import argparse
from contextlib import redirect_stderr
import copy
import io
from pathlib import Path
import tempfile
import threading
import unittest

import interaction_report
import launch_report
import quiet
from test_interaction_timing import fixture as interaction_fixture

QUIET = {'cpu': 2, 'memory': 0, 'io': 1}
BUSY = {'cpu': 40, 'memory': 0, 'io': 1}


class Host:
    """Replay one set of stall percentages per second. The last one repeats."""

    def __init__(self, *rates):
        self.rates, self.now = rates, 0
        self.totals = dict.fromkeys(quiet.THRESHOLDS, 0)

    def clock(self):
        return self.now

    def sleep(self, seconds):
        for _ in range(seconds):
            rate = self.rates[min(self.now, len(self.rates) - 1)]
            for name, percent in rate.items():
                self.totals[name] = None if percent is None else self.totals[name] + percent * 10_000
            self.now += 1

    def read(self):
        return dict(self.totals)

    def wait(self, limit):
        with redirect_stderr(io.StringIO()) as error:
            state = quiet.wait_until_quiet(limit, clock=self.clock, sleep=self.sleep, read=self.read)
        return state, error.getvalue()

    def watch(self, seconds):
        watch = quiet.Watch(clock=self.clock, read=self.read, interval=3600)
        with watch:
            for _ in range(seconds):
                self.sleep(1)
                watch.sample()
        return watch.summary()


class Readings(unittest.TestCase):
    def test_missing_and_malformed_files_stay_unknown(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp) / 'pressure'
            folder.mkdir()
            (folder / 'cpu').write_text('some avg10=0.01 avg60=0.10 avg300=0.11 total=804\nfull avg10=0.00 total=9\n')
            (folder / 'memory').write_text('some avg10=0.00 total=-5\n')
            self.assertEqual(quiet.read(Path(tmp)), {'cpu': 804, 'memory': None, 'io': None})
            for text in ('', '\n', 'full total=4\n', 'some total\n', 'some total=x\n'):
                (folder / 'cpu').write_text(text)
                self.assertIsNone(quiet.read(Path(tmp))['cpu'], text)

    def test_a_busy_resource_wins_over_an_unknown_one(self):
        self.assertEqual(quiet.classify({'cpu': 11, 'memory': None, 'io': 0}), 'busy')
        self.assertEqual(quiet.classify({'cpu': 0, 'memory': None, 'io': 0}), 'unknown')
        self.assertEqual(quiet.classify(quiet.THRESHOLDS), 'quiet')

    def test_a_counter_that_goes_back_or_no_elapsed_time_is_unknown(self):
        low, high = dict.fromkeys(quiet.THRESHOLDS, 1), dict.fromkeys(quiet.THRESHOLDS, 2)
        self.assertEqual(quiet.percentages(high, low, 1), quiet.unavailable())
        self.assertEqual(quiet.percentages(low, high, 0), quiet.unavailable())


class Waiting(unittest.TestCase):
    def test_a_quiet_host_goes_on_without_a_warning(self):
        self.assertEqual(Host(QUIET).wait(0), ('quiet', ''))

    def test_no_limit_samples_once_and_warns(self):
        host = Host(BUSY)
        state, warning = host.wait(0)
        self.assertEqual((state, host.now), ('busy', 2))
        self.assertIn('cpu 40%', warning)

    def test_a_busy_host_never_waits_past_the_limit(self):
        host = Host(BUSY)
        state, warning = host.wait(9)
        self.assertEqual((state, host.now), ('busy', 8))
        self.assertIn('noisy', warning)

    def test_the_wait_ends_when_the_host_becomes_quiet(self):
        host = Host(BUSY, BUSY, BUSY, BUSY, QUIET)
        self.assertEqual(host.wait(60), ('quiet', ''))
        self.assertEqual(host.now, 6)

    def test_unavailable_pressure_is_unknown_and_does_not_wait(self):
        host = Host(QUIET)
        host.totals = quiet.unavailable()
        state, warning = host.wait(60)
        self.assertEqual((state, host.now), ('unknown', 0))
        self.assertIn('unknown', warning)

    def test_the_option_takes_zero_or_more_seconds(self):
        parser = argparse.ArgumentParser()
        quiet.add_argument(parser)
        self.assertEqual(parser.parse_args([]).wait_quiet, 0)
        self.assertEqual(parser.parse_args(['--wait-quiet', '30']).wait_quiet, 30)
        for bad in ('-1', 'nan', 'inf', 'soon'):
            with self.subTest(bad=bad), redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                parser.parse_args([f'--wait-quiet={bad}'])


class Watching(unittest.TestCase):
    def test_quiet_and_busy_windows(self):
        self.assertEqual(Host(QUIET).watch(4), {'state': 'quiet', **QUIET, 'peak': QUIET})
        self.assertEqual(Host(BUSY).watch(4), {'state': 'busy', **BUSY, 'peak': BUSY})

    def test_a_window_that_turns_busy_keeps_its_worst_sample(self):
        summary = Host(QUIET, QUIET, BUSY).watch(4)
        self.assertEqual((summary['state'], summary['cpu'], summary['peak']['cpu']), ('busy', 21, 40))

    def test_a_short_spike_stays_visible_in_the_peak(self):
        summary = Host(BUSY, QUIET).watch(20)
        self.assertEqual((summary['state'], summary['cpu'], summary['peak']['cpu']), ('quiet', 4, 40))

    def test_unavailable_readings_are_never_zero_or_quiet(self):
        with quiet.Watch(read=quiet.unavailable) as watch:
            pass
        self.assertEqual(watch.summary(), {'state': 'unknown', **quiet.unavailable(), 'peak': quiet.unavailable()})

    def test_the_thread_samples_and_ends_when_the_body_raises(self):
        sampled = threading.Event()
        calls = []

        def read():
            calls.append(None)
            if len(calls) > 1:
                sampled.set()
            return dict.fromkeys(quiet.THRESHOLDS, 0)

        watch = quiet.Watch(read=read, interval=.001)
        with self.assertRaisesRegex(RuntimeError, 'body'), watch:
            self.assertTrue(sampled.wait(5))
            raise RuntimeError('body')
        self.assertFalse(watch.thread.is_alive())
        self.assertEqual(watch.summary()['state'], 'quiet')


def launch_fixture(*values):
    return {'target': 'vm', 'revision': 'abc123', 'dirty': False, 'build': 'fresh', 'runs': len(values),
            'apps': {'editor': {'launcher': launch_report.summarize_runs([{'ms': ms} for ms in values])}},
            'launcher_open': {}}


class Reports(unittest.TestCase):
    cases = ((launch_fixture(100, 900, 90), launch_report.compare_reports, launch_report.format_comparison),
             (interaction_fixture(), interaction_report.compare, interaction_report.comparison_text))

    def test_the_flag_changes_no_figure_and_drops_no_sample(self):
        quiet_run, busy_run = Host(QUIET).watch(3), Host(BUSY).watch(3)
        for report, compare, text in self.cases:
            plain = compare(report, report)
            self.assertEqual(plain['noisy'], {'before': 'not recorded', 'after': 'not recorded'})
            calm, loud = report | {'host_pressure': quiet_run}, report | {'host_pressure': busy_run}
            kept = copy.deepcopy(loud)
            flagged = compare(calm, loud)
            self.assertEqual(loud, kept)
            self.assertEqual(flagged['noisy'], {'after': 'busy'})
            self.assertIn('Noisy comparison (host pressure: after busy)', text(flagged))
            for key in plain.keys() - {'host_pressure', 'noisy'}:
                self.assertEqual(plain[key], flagged[key], key)
            self.assertNotIn('Noisy', text(compare(calm, calm)))

    def test_a_slower_result_and_a_noisy_repeat_are_kept(self):
        calm = {'host_pressure': Host(QUIET).watch(3)}
        before, after = launch_fixture(100, 110) | calm, launch_fixture(100, 900) | calm
        repeat = launch_fixture(90, 120) | {'host_pressure': quiet.recorded({})}
        result = launch_report.compare_reports(before, after, repeat)
        row, = result['series']
        self.assertEqual((row['n'], row['delta_ms'], row['after']['max_ms']), (2, 395, 900))
        self.assertEqual(result['noisy'], {'repeat': 'unknown'})

    def test_a_malformed_record_reads_as_unknown(self):
        for bad in (None, 'quiet', {}, {'state': 'fine'}):
            self.assertEqual(quiet.recorded({'host_pressure': bad})['state'], 'unknown')
        self.assertIn('peak cpu unknown', quiet.describe({'state': 'busy', 'cpu': 40, 'peak': 3}))


if __name__ == '__main__':
    unittest.main()
