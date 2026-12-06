"""Tests for the desktop check's scorecard: what a run writes, and the tool
that compares two runs, with scorecards made up for the test."""
import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest

import scorecard


def check(name, result='pass', detail=''):
    return {'name': name, 'result': result, 'detail': detail}


def made_up(**changes):
    """A scorecard as a suite run on the VM writes one: two scenarios that
    passed, and one the run did not reach."""
    card = {
        'scorecard': scorecard.FORMAT,
        'evidence': True,
        'commit': 'a' * 40,
        'dirty': False,
        'written': '2026-12-06T10:00:00Z',
        'target': {'kind': 'vm', 'renderer': 'gles', 'gpu': 'virgl', 'how': scorecard.TARGET_HOW},
        'only': None,
        'model': 'stub',
        'harness': {'name': 'opencode', 'version': '2.0.1', 'how': scorecard.PINNED_HOW},
        'result': 'fail',
        'scenarios': {
            'boot-lock': {'result': 'pass', 'checks': [check('the session starts locked'),
                                                       check('a wrong password does not unlock')]},
            'apps-dark': {'result': 'pass', 'checks': [check('Editor opens'), check('Viewer opens')]},
            'snapshots': {'result': 'not run', 'checks': []},
        },
        'outside_scenarios': [],
        'timings': {
            'bar-after-workspaces-change': {'unit': 'ms', 'value': 24.0, 'samples': [23.5, 24.0, 25.0],
                                            'how': 'made up'},
            'boot-to-unlock-screen': {'unit': 'ms', 'value': None, 'samples': [], 'how': None,
                                      'needs': 'a mark'},
        },
        'shots': ['apps-dark-editor', 'final-or-failure'],
    }
    for key, value in changes.items():
        card[key] = value
    return card


NOISE = {'vm': {'bar-after-workspaces-change': {'threshold': 3.0, 'unit': 'ms', 'runs': 5,
                                                'commit': 'b' * 40, 'renderer': 'gles', 'gpu': 'virgl'}},
         'hardware': {}}


class Results(unittest.TestCase):
    """What `card` makes of `results.json`'s rows: each scenario and each
    check passes, fails, is skipped, or did not run."""

    def card(self, rows, expected=('boot-lock', 'apps-dark', 'snapshots'), begun=None):
        if begun is None:
            begun = list(dict.fromkeys(row['scenario'] for row in rows if row['scenario']))
        return scorecard.card(rows, expected=list(expected), begun=begun, commit='a' * 40, dirty=False,
                              evidence=True, target=scorecard.target('', 'vm'), only=None, model='stub',
                              harness={'name': 'opencode', 'version': '2.0.1', 'how': scorecard.PINNED_HOW},
                              timings=scorecard.timings(''), shots=[])

    def row(self, scenario, name, passed=True, detail='', skipped=False):
        result = {'scenario': scenario, 'name': name, 'passed': None if skipped else passed, 'detail': detail}
        if skipped:
            result['skipped'] = True
        return result

    def test_a_scenario_whose_checks_all_pass_passes(self):
        card = self.card([self.row('boot-lock', 'locked'), self.row('boot-lock', 'unlocks')])
        self.assertEqual(card['scenarios']['boot-lock'],
                         {'result': 'pass', 'checks': [check('locked'), check('unlocks')]})
        self.assertEqual(card['result'], 'fail', 'the suite did not reach its other scenarios')

    def test_a_failed_check_fails_its_scenario_and_the_rest_did_not_run(self):
        card = self.card([self.row('boot-lock', 'locked'),
                          self.row('apps-dark', 'Editor opens', False, 'no window')])
        self.assertEqual(card['scenarios']['apps-dark']['result'], 'fail')
        self.assertEqual(card['scenarios']['apps-dark']['checks'], [check('Editor opens', 'fail', 'no window')])
        self.assertEqual(card['scenarios']['snapshots'], {'result': 'not run', 'checks': []})
        self.assertEqual(card['result'], 'fail')

    def test_every_scenario_that_ran_and_passed_passes_the_run(self):
        card = self.card([self.row(name, 'ok') for name in ('boot-lock', 'apps-dark', 'snapshots')])
        self.assertEqual(card['result'], 'pass')

    def test_the_scenarios_are_in_the_order_expected(self):
        card = self.card([self.row('apps-dark', 'ok'), self.row('boot-lock', 'ok')])
        self.assertEqual(list(card['scenarios']), ['boot-lock', 'apps-dark', 'snapshots'])

    def test_a_skipped_check_is_skipped_with_its_reason_and_its_scenario_still_passes(self):
        card = self.card([self.row('boot-lock', 'locked'),
                          self.row('boot-lock', 'Wi-Fi', detail='the VM has no Wi-Fi', skipped=True)])
        self.assertEqual(card['scenarios']['boot-lock'],
                         {'result': 'pass', 'checks': [check('locked'),
                                                       check('Wi-Fi', 'skipped', 'the VM has no Wi-Fi')]})

    def test_a_scenario_whose_only_rows_are_skipped_is_skipped(self):
        card = self.card([self.row('boot-lock', 'ok'), self.row('apps-dark', 'ok'),
                          self.row('snapshots', scorecard.SCENARIO_SKIPPED, detail='no second disk',
                                   skipped=True)])
        self.assertEqual(card['scenarios']['snapshots']['result'], 'skipped')
        self.assertEqual(card['result'], 'pass', 'a skip is not a failure')

    def test_a_scenario_that_began_and_recorded_nothing_passed(self):
        card = self.card([self.row('boot-lock', 'ok')], begun=['boot-lock', 'apps-dark'])
        self.assertEqual(card['scenarios']['apps-dark'], {'result': 'pass', 'checks': []})

    def test_a_row_recorded_before_any_scenario_began_is_kept_outside_them(self):
        card = self.card([self.row(None, 'smoke run completed', False, 'TimeoutError()')])
        self.assertEqual(card['outside_scenarios'], [check('smoke run completed', 'fail', 'TimeoutError()')])
        self.assertTrue(all(s['result'] == 'not run' for s in card['scenarios'].values()))
        self.assertEqual(card['result'], 'fail')

    def test_a_scenario_not_expected_is_still_scored(self):
        card = self.card([self.row('boot-lock', 'ok'), self.row('portal', 'ok')], expected=['boot-lock'],
                         begun=['boot-lock'])
        self.assertEqual(list(card['scenarios']), ['boot-lock', 'portal'])
        self.assertEqual(card['scenarios']['portal'], {'result': 'pass', 'checks': [check('ok')]})
        card = self.card([], expected=['boot-lock'], begun=['boot-lock', 'portal'])
        self.assertEqual(list(card['scenarios']), ['boot-lock', 'portal'])


class WhereItRan(unittest.TestCase):
    """The target and renderer come from Fulcrum's own log."""

    def test_the_renderer_and_gpu_fulcrum_chose_are_read_from_its_log(self):
        log = ('INFO crowbar_compositor: DRM device opened path=/dev/dri/card0\n'
               'INFO crowbar_compositor: renderer=gles gpu=virgl (Mesa 25.1)\n')
        self.assertEqual(scorecard.target(log, 'vm'),
                         {'kind': 'vm', 'renderer': 'gles', 'gpu': 'virgl (Mesa 25.1)', 'how': scorecard.TARGET_HOW})

    def test_a_cpu_renderer_keeps_its_reason_and_names_no_gpu(self):
        log = 'INFO crowbar_compositor: renderer=cpu reason=no EGL display\n'
        self.assertEqual(scorecard.target(log, 'vm')['renderer'], 'cpu')
        self.assertIsNone(scorecard.target(log, 'vm')['gpu'])
        self.assertEqual(scorecard.target(log, 'vm')['renderer_reason'], 'no EGL display')

    def test_after_fulcrum_restarts_the_last_choice_counts(self):
        log = ('INFO crowbar_compositor: renderer=cpu reason=FULCRUM_RENDERER\n'
               'INFO crowbar_compositor: renderer=gles gpu=virgl\n')
        self.assertEqual(scorecard.target(log, 'vm')['renderer'], 'gles')

    def test_another_programs_line_that_mentions_a_renderer_is_not_fulcrums_choice(self):
        log = ('INFO crowbar_compositor: renderer=gles gpu=virgl\n'
               'MESA: debug: selected renderer=llvmpipe\n'
               'libEGL warning: renderer=zink\n')
        self.assertEqual((scorecard.target(log, 'vm')['renderer'], scorecard.target(log, 'vm')['gpu']),
                         ('gles', 'virgl'))

    def test_a_log_without_the_line_leaves_both_unknown(self):
        self.assertEqual(scorecard.target('', 'hardware'),
                         {'kind': 'hardware', 'renderer': None, 'gpu': None, 'how': scorecard.TARGET_HOW})


class Timings(unittest.TestCase):
    def test_every_timing_the_issue_names_is_on_the_card(self):
        self.assertEqual(set(scorecard.timings('')), set(scorecard.TIMINGS))
        self.assertEqual(set(scorecard.TIMINGS), {
            'boot-to-unlock-screen', 'unlock-to-desktop', 'super-space-to-agent-surface',
            'ask-to-answer', 'app-start-to-first-frame', 'bar-after-workspaces-change'})

    def test_the_bars_draws_are_read_from_fulcrums_log_and_their_median_is_the_value(self):
        log = ''.join(f'INFO crowbar_compositor: layer crowbaros-{layer} drew {ms} ms after the workspaces changed\n'
                      for layer, ms in [('bar', 24.1), ('dock', 9.0), ('bar', 40.0), ('bar', 23.5)])
        bar = scorecard.timings(log)['bar-after-workspaces-change']
        self.assertEqual(bar['samples'], [24.1, 40.0, 23.5])
        self.assertEqual(bar['value'], 24.1)
        self.assertEqual(bar['unit'], 'ms')
        self.assertIn('crowbaros-bar drew', bar['how'])

    def test_a_timing_with_no_source_says_what_it_needs_and_has_no_value(self):
        for name, timing in scorecard.timings('').items():
            if name == 'bar-after-workspaces-change':
                continue
            self.assertIsNone(timing['value'], name)
            self.assertIsNone(timing['how'], name)
            self.assertTrue(timing['needs'], name)

    def test_a_run_with_no_bar_draws_has_no_bar_value(self):
        self.assertIsNone(scorecard.timings('')['bar-after-workspaces-change']['value'])


class Shots(unittest.TestCase):
    def test_the_shots_are_the_runs_captures_by_name(self):
        with tempfile.TemporaryDirectory() as work:
            for name in ('b-light.png', 'a-dark.png', 'desktop.log', 'results.json'):
                (Path(work) / name).write_text('')
            self.assertEqual(scorecard.shots(work), ['a-dark', 'b-light'])


class Compare(unittest.TestCase):
    """Two made-up scorecards, compared."""

    def test_two_runs_alike_regressed_nothing(self):
        report = scorecard.compare(made_up(), made_up(), NOISE)
        self.assertFalse(report['regressed'])
        for key in ('newly_failing', 'newly_passing', 'ran_differently', 'skipped_differently'):
            self.assertEqual(report[key], [], key)

    def test_a_check_that_passed_and_now_fails_regressed(self):
        b = made_up()
        b['scenarios']['apps-dark'] = {'result': 'fail', 'checks': [check('Editor opens'),
                                                                     check('Viewer opens', 'fail', 'no window')]}
        report = scorecard.compare(made_up(), b, NOISE)
        self.assertEqual(report['newly_failing'],
                         [{'scenario': 'apps-dark', 'check': 'Viewer opens', 'a': 'pass', 'b': 'fail',
                           'detail': 'no window'}])
        self.assertTrue(report['regressed'])

    def test_a_check_new_in_b_that_fails_is_a_new_failure(self):
        b = made_up()
        b['scenarios']['apps-dark']['checks'].append(check('Monitor opens', 'fail'))
        report = scorecard.compare(made_up(), b, NOISE)
        self.assertEqual([(f['check'], f['a']) for f in report['newly_failing']], [('Monitor opens', 'absent')])

    def test_a_check_that_failed_in_both_is_not_new(self):
        a, b = made_up(), made_up()
        for card in (a, b):
            card['scenarios']['apps-dark']['checks'][1] = check('Viewer opens', 'fail')
        self.assertEqual(scorecard.compare(a, b, NOISE)['newly_failing'], [])

    def test_a_check_that_failed_and_now_passes_newly_passes_and_did_not_regress(self):
        a = made_up()
        a['scenarios']['apps-dark'] = {'result': 'fail', 'checks': [check('Editor opens', 'fail')]}
        report = scorecard.compare(a, made_up(), NOISE)
        self.assertEqual(report['newly_passing'],
                         [{'scenario': 'apps-dark', 'check': 'Editor opens', 'a': 'fail', 'b': 'pass',
                           'detail': ''}])
        self.assertFalse(report['regressed'])

    def test_a_check_recorded_twice_is_compared_by_its_turn(self):
        a, b = made_up(), made_up()
        a['scenarios']['apps-dark']['checks'] = [check('opens'), check('opens')]
        b['scenarios']['apps-dark']['checks'] = [check('opens'), check('opens', 'fail')]
        [failure] = scorecard.compare(a, b, NOISE)['newly_failing']
        self.assertEqual((failure['check'], failure['a']), ('opens (2nd)', 'pass'))

    def test_a_turn_is_named_as_an_ordinal(self):
        self.assertEqual([scorecard._check_name('opens', n) for n in (1, 2, 3, 4, 11, 12, 13, 21, 22, 23)],
                         ['opens', 'opens (2nd)', 'opens (3rd)', 'opens (4th)', 'opens (11th)', 'opens (12th)',
                          'opens (13th)', 'opens (21st)', 'opens (22nd)', 'opens (23rd)'])

    def test_a_scenario_that_ran_in_one_run_and_not_the_other_is_reported_and_did_not_regress(self):
        b = made_up()
        b['scenarios']['snapshots'] = {'result': 'pass', 'checks': [check('boots the snapshot')]}
        report = scorecard.compare(made_up(), b, NOISE)
        self.assertEqual(report['ran_differently'], [{'scenario': 'snapshots', 'a': 'not run', 'b': 'pass'}])
        self.assertFalse(report['regressed'])

    def test_skips_that_differ_are_reported_with_their_reason(self):
        b = made_up()
        b['scenarios']['apps-dark'] = {'result': 'skipped', 'checks': [
            check(scorecard.SCENARIO_SKIPPED, 'skipped', 'hardware has no second display')]}
        b['scenarios']['boot-lock']['checks'][1] = check('a wrong password does not unlock', 'skipped', 'why')
        report = scorecard.compare(made_up(), b, NOISE)
        self.assertEqual(report['ran_differently'], [{'scenario': 'apps-dark', 'a': 'pass', 'b': 'skipped'}])
        self.assertEqual(report['skipped_differently'], [
            {'scenario': 'boot-lock', 'check': 'a wrong password does not unlock', 'a': 'pass', 'b': 'skipped',
             'detail': 'why'},
            {'scenario': 'apps-dark', 'check': scorecard.SCENARIO_SKIPPED, 'a': 'absent', 'b': 'skipped',
             'detail': 'hardware has no second display'}])
        self.assertFalse(report['regressed'])

    def test_a_check_skipped_in_a_and_passing_in_b_keeps_the_reason_it_was_skipped(self):
        a = made_up()
        a['scenarios']['boot-lock']['checks'][1] = check('a wrong password does not unlock', 'skipped', 'why')
        [entry] = scorecard.compare(a, made_up(), NOISE)['skipped_differently']
        self.assertEqual((entry['a'], entry['b'], entry['detail']), ('skipped', 'pass', 'why'))

    def test_a_failure_before_any_scenario_began_is_a_new_failure(self):
        b = made_up(outside_scenarios=[check('smoke run completed', 'fail', 'TimeoutError()')])
        [failure] = scorecard.compare(made_up(), b, NOISE)['newly_failing']
        self.assertEqual((failure['scenario'], failure['check']), (None, 'smoke run completed'))

    def timing(self, a, b, noise=NOISE, name='bar-after-workspaces-change'):
        first, second = made_up(), made_up()
        first['timings'][name]['value'] = a
        second['timings'][name]['value'] = b
        report = scorecard.compare(first, second, noise)
        return next(t for t in report['timings'] if t['name'] == name), report

    def test_a_timing_slower_by_more_than_its_noise_regressed(self):
        timing, report = self.timing(24.0, 30.0)
        self.assertEqual(timing, {'name': 'bar-after-workspaces-change', 'unit': 'ms', 'a': 24.0, 'b': 30.0,
                                  'change': 6.0, 'threshold': 3.0, 'verdict': 'slower'})
        self.assertTrue(report['regressed'])

    def test_a_timing_faster_by_more_than_its_noise_did_not_regress(self):
        timing, report = self.timing(24.0, 20.0)
        self.assertEqual(timing['verdict'], 'faster')
        self.assertFalse(report['regressed'])

    def test_a_timing_within_its_noise_did_not_move(self):
        timing, report = self.timing(24.0, 27.0)
        self.assertEqual(timing['verdict'], 'within noise')
        self.assertFalse(report['regressed'])

    def test_a_timing_with_no_measured_noise_is_not_judged(self):
        timing, report = self.timing(24.0, 90.0, noise={'vm': {}, 'hardware': {}})
        self.assertEqual((timing['verdict'], timing['threshold']), ('no measured noise', None))
        self.assertFalse(report['regressed'])

    def test_the_noise_is_the_targets_own(self):
        first, second = made_up(), made_up()
        for card in (first, second):
            card['target'] = {**card['target'], 'kind': 'hardware'}
        second['timings']['bar-after-workspaces-change']['value'] = 90.0
        timing = scorecard.compare(first, second, NOISE)['timings'][0]
        self.assertEqual(timing['verdict'], 'no measured noise')

    def test_a_timing_across_two_targets_is_not_judged_and_says_so(self):
        noise = {**NOISE, 'hardware': NOISE['vm']}
        second = made_up(target={**made_up()['target'], 'kind': 'hardware'})
        second['timings']['bar-after-workspaces-change']['value'] = 90.0
        timing = scorecard.compare(made_up(), second, noise)['timings'][0]
        self.assertEqual((timing['verdict'], timing['threshold']), ('runs on different targets', None))

    def test_a_timing_from_another_renderer_or_gpu_is_not_judged_and_says_so(self):
        for part, other in (('renderer', 'pixman'), ('gpu', 'llvmpipe')):
            second = made_up(target={**made_up()['target'], part: other})
            second['timings']['bar-after-workspaces-change']['value'] = 90.0
            report = scorecard.compare(made_up(), second, NOISE)
            timing = report['timings'][0]
            self.assertEqual((timing['verdict'], timing['threshold']),
                             ('runs on different renderers or GPUs', None), part)
            self.assertFalse(report['regressed'], part)

    def test_a_timing_from_a_suite_run_and_a_run_of_one_scenario_is_not_judged_and_says_so(self):
        # The bar's timing is over every change of workspace in the run, and
        # the suite and one scenario alone make different ones.
        second = made_up(only='apps-dark')
        second['timings']['bar-after-workspaces-change']['value'] = 90.0
        report = scorecard.compare(made_up(), second, NOISE)
        timing = report['timings'][0]
        self.assertEqual((timing['verdict'], timing['threshold']), ('runs of different scenarios', None))
        self.assertFalse(report['regressed'])

    def test_timings_of_two_runs_of_one_scenario_are_not_judged_as_noise_is_the_suites(self):
        first, second = made_up(only='apps-dark'), made_up(only='apps-dark')
        second['timings']['bar-after-workspaces-change']['value'] = 90.0
        report = scorecard.compare(first, second, NOISE)
        timing = report['timings'][0]
        self.assertEqual((timing['verdict'], timing['threshold']),
                         ('runs of one scenario, and noise is measured over the whole suite', None))
        self.assertFalse(report['regressed'])

    def test_timings_of_runs_that_reached_different_scenarios_are_not_judged(self):
        second = made_up()
        second['scenarios']['snapshots'] = {'result': 'pass', 'checks': [check('a snapshot is taken')]}
        second['timings']['bar-after-workspaces-change']['value'] = 90.0
        report = scorecard.compare(made_up(), second, NOISE)
        timing = report['timings'][0]
        self.assertEqual((timing['verdict'], timing['threshold']),
                         ('runs that did not reach the same scenarios', None))
        self.assertFalse(report['regressed'])

    def test_noise_measured_with_another_renderer_or_gpu_judges_nothing(self):
        # Two runs alike, on a renderer the noise was not measured with.
        for entry in ({'renderer': 'pixman', 'gpu': 'llvmpipe'}, {'renderer': 'gles', 'gpu': 'another'}, {}):
            measured = {k: v for k, v in NOISE['vm']['bar-after-workspaces-change'].items()
                        if k not in ('renderer', 'gpu')}
            noise = {'vm': {'bar-after-workspaces-change': {**measured, 'threshold': 876.0, **entry}},
                     'hardware': {}}
            timing, report = self.timing(24.0, 100.0, noise=noise)
            self.assertEqual((timing['verdict'], timing['threshold']),
                             ('noise was measured with another renderer or GPU', None), entry)
            self.assertFalse(report['regressed'])

    def test_a_timing_measured_in_one_run_alone_is_not_judged(self):
        timing, report = self.timing(24.0, None)
        self.assertEqual(timing['verdict'], 'measured in one run alone')
        self.assertFalse(report['regressed'])

    def test_a_timing_measured_in_neither_run_is_left_out(self):
        report = scorecard.compare(made_up(), made_up(), NOISE)
        self.assertEqual([t['name'] for t in report['timings']], ['bar-after-workspaces-change'])

    def test_shots_taken_in_one_run_alone_are_listed(self):
        report = scorecard.compare(made_up(), made_up(shots=['final-or-failure', 'apps-light']), NOISE)
        self.assertEqual(report['shots'], {'only_in_a': ['apps-dark-editor'], 'only_in_b': ['apps-light']})

    def test_a_run_that_is_not_evidence_makes_the_comparison_not_evidence(self):
        self.assertTrue(scorecard.compare(made_up(), made_up(), NOISE)['evidence'])
        self.assertFalse(scorecard.compare(made_up(evidence=False), made_up(), NOISE)['evidence'])

    def test_differences_in_what_ran_are_noted(self):
        b = made_up(commit='c' * 40, only='portal', model='real',
                    harness={'name': 'claude-code', 'version': '2.1.300', 'how': 'x'},
                    target={'kind': 'hardware', 'renderer': 'gles', 'gpu': 'GeForce', 'how': 'x'})
        notes = scorecard.compare(made_up(), b, NOISE)['differences']
        self.assertEqual([note['field'] for note in notes], ['target', 'only', 'model', 'harness'])

    def test_a_run_with_changes_not_committed_is_noted(self):
        report = scorecard.compare(made_up(), made_up(dirty=True), NOISE)
        self.assertTrue(report['b']['dirty'])
        self.assertIn('dirty', [note['field'] for note in report['differences']])

    def test_a_scorecard_of_another_format_is_refused(self):
        with self.assertRaises(scorecard.Unreadable):
            scorecard.compare(made_up(scorecard=scorecard.FORMAT + 1), made_up(), NOISE)


class CommandLine(unittest.TestCase):
    """`scorecard.py compare A B`, as a person or a skill runs it."""

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.dir = Path(temporary.name)
        self.noise = self.dir / 'noise.json'
        self.noise.write_text(json.dumps(NOISE))

    def write(self, name, card):
        path = self.dir / name
        path.write_text(json.dumps(card))
        return path

    def run_main(self, *argv):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            try:
                code = scorecard.main(list(argv))
            except SystemExit as error:
                code = error.code
        return code, out.getvalue(), err.getvalue()

    def regressed(self):
        b = made_up()
        b['scenarios']['apps-dark'] = {'result': 'fail', 'checks': [check('Editor opens', 'fail', 'no window')]}
        b['timings']['bar-after-workspaces-change']['value'] = 40.0
        b['result'] = 'fail'
        return b

    def test_nothing_regressed_exits_zero(self):
        a, b = self.write('a.json', made_up()), self.write('b.json', made_up())
        code, out, _ = self.run_main('compare', str(a), str(b), '--noise', str(self.noise))
        self.assertEqual(code, 0)
        self.assertIn('RESULT: nothing regressed', out)

    def test_a_regression_exits_one_and_says_what_regressed(self):
        a, b = self.write('a.json', made_up()), self.write('b.json', self.regressed())
        code, out, _ = self.run_main('compare', str(a), str(b), '--noise', str(self.noise))
        self.assertEqual(code, 1)
        self.assertIn('NEWLY FAILS: apps-dark / Editor opens — no window', out)
        self.assertIn('SLOWER: bar-after-workspaces-change 24.0 -> 40.0 ms (+16.0, noise 3.0)', out)
        self.assertIn('RESULT: regressed: 1 new failure, 1 slower timing', out)

    def test_json_prints_the_report_for_a_skill_with_the_same_exit_status(self):
        a, b = self.write('a.json', made_up()), self.write('b.json', self.regressed())
        code, out, _ = self.run_main('compare', str(a), str(b), '--noise', str(self.noise), '--json')
        self.assertEqual(code, 1)
        report = json.loads(out)
        self.assertTrue(report['regressed'])
        self.assertEqual(report['newly_failing'][0]['check'], 'Editor opens')

    def test_a_run_directory_stands_for_the_scorecard_in_it(self):
        run = self.dir / 'run'
        run.mkdir()
        (run / 'scorecard.json').write_text(json.dumps(made_up()))
        a = self.write('a.json', made_up())
        code, _, _ = self.run_main('compare', str(a), str(run), '--noise', str(self.noise))
        self.assertEqual(code, 0)

    def test_a_run_directory_with_no_build_stands_for_its_not_evidence_scorecard(self):
        run = self.dir / 'run'
        run.mkdir()
        (run / 'scorecard-not-evidence.json').write_text(json.dumps(made_up(evidence=False)))
        a = self.write('a.json', made_up())
        code, out, _ = self.run_main('compare', str(a), str(run), '--noise', str(self.noise))
        self.assertEqual(code, 0)
        self.assertIn('NOT EVIDENCE', out)

    def test_a_scorecard_that_cannot_be_read_exits_two(self):
        a = self.write('a.json', made_up())
        code, _, err = self.run_main('compare', str(a), str(self.dir / 'missing.json'), '--noise', str(self.noise))
        self.assertEqual(code, 2)
        self.assertIn('missing.json', err)

    def test_a_scorecard_missing_its_fields_exits_two_not_one(self):
        a = self.write('a.json', made_up())
        broken = made_up()
        broken['scenarios'] = {'boot-lock': {'result': 'pass'}}
        for name, card in (('truncated.json', {'scorecard': scorecard.FORMAT}), ('broken.json', broken),
                           ('list.json', [1])):
            with self.subTest(name):
                code, _, err = self.run_main('compare', str(a), str(self.write(name, card)),
                                             '--noise', str(self.noise))
                self.assertEqual(code, 2)
                self.assertIn(name, err)

    def test_a_noise_file_that_is_not_thresholds_by_target_exits_two(self):
        a, b = self.write('a.json', made_up()), self.write('b.json', made_up())
        for name, noise in (('list.json', []), ('null.json', {'vm': None}),
                            ('entry.json', {'vm': {'bar-after-workspaces-change': {'threshold': 'x'}}})):
            with self.subTest(name):
                code, _, err = self.run_main('compare', str(a), str(b), '--noise', str(self.write(name, noise)))
                self.assertEqual(code, 2)
                self.assertIn(name, err)

    def test_a_detail_of_many_lines_stays_on_its_own_line(self):
        b = made_up()
        b['scenarios']['apps-dark']['checks'][1] = check('Viewer opens', 'fail', 'exit 1\nno window\n  at x')
        a, b = self.write('a.json', made_up()), self.write('b.json', b)
        _, out, _ = self.run_main('compare', str(a), str(b), '--noise', str(self.noise))
        self.assertIn('NEWLY FAILS: apps-dark / Viewer opens — exit 1 no window at x\n', out)

    def test_the_lines_say_what_ran_differently_and_what_was_not_judged(self):
        b = made_up(shots=['final-or-failure'])
        b['scenarios']['snapshots'] = {'result': 'pass', 'checks': [check('boots')]}
        b['scenarios']['boot-lock']['checks'][1] = check('a wrong password does not unlock', 'skipped', 'why')
        b['timings']['bar-after-workspaces-change']['value'] = 90.0
        a, b = self.write('a.json', made_up()), self.write('b.json', b)
        empty = self.dir / 'empty.json'
        empty.write_text(json.dumps({'vm': {}, 'hardware': {}}))
        code, out, _ = self.run_main('compare', str(a), str(b), '--noise', str(empty))
        self.assertEqual(code, 0)
        self.assertIn('RAN DIFFERENTLY: snapshots: not run -> pass', out)
        self.assertIn('SKIPPED DIFFERENTLY: boot-lock / a wrong password does not unlock: pass -> skipped — why',
                      out)
        self.assertIn('NOT JUDGED: bar-after-workspaces-change 24.0 -> 90.0 ms: '
                      'runs that did not reach the same scenarios', out)
        self.assertIn('SHOT ONLY IN A: apps-dark-editor', out)


class Noise(unittest.TestCase):
    """How each timing's noise is measured: over repeated runs of one commit
    on one target."""

    def runs(self, values, **changes):
        """Runs of the whole suite that passed, each with its bar timing."""
        cards = []
        for n, value in enumerate(values):
            card = made_up(written=f'2026-12-06T10:0{n}:00Z', result='pass', **changes)
            card['scenarios']['snapshots'] = {'result': 'pass', 'checks': [check('a snapshot is taken')]}
            card['timings']['bar-after-workspaces-change']['value'] = value
            cards.append(card)
        return cards

    def test_a_run_that_failed_or_did_not_reach_every_scenario_is_refused(self):
        # A run cut short made fewer changes of workspace: its timing is of
        # other work, and would go into the noise.
        cards = self.runs([24.0, 25.0, 900.0])
        cards[2]['scenarios']['snapshots'] = {'result': 'not run', 'checks': []}
        cards[2]['result'] = 'fail'
        with self.assertRaises(scorecard.Unreadable) as refused:
            scorecard.noise(cards)
        self.assertIn('passed', str(refused.exception))

    def test_the_threshold_is_the_spread_of_the_runs(self):
        measured = scorecard.noise(self.runs([24.0, 26.5, 25.0]))
        self.assertEqual(measured, {'kind': 'vm', 'timings': {'bar-after-workspaces-change': {
            'threshold': 2.5, 'unit': 'ms', 'runs': 3, 'commit': 'a' * 40, 'renderer': 'gles',
            'gpu': 'virgl'}}})

    def test_fewer_than_three_runs_measure_nothing(self):
        with self.assertRaises(scorecard.Unreadable):
            scorecard.noise(self.runs([24.0, 26.0]))

    def test_runs_of_different_commits_or_targets_are_refused(self):
        cards = self.runs([24.0, 25.0, 26.0])
        cards[2] = {**cards[2], 'commit': 'c' * 40}
        with self.assertRaises(scorecard.Unreadable):
            scorecard.noise(cards)
        cards = self.runs([24.0, 25.0, 26.0])
        cards[1] = {**cards[1], 'target': {**cards[1]['target'], 'kind': 'hardware'}}
        with self.assertRaises(scorecard.Unreadable):
            scorecard.noise(cards)

    def test_a_run_of_one_scenario_is_refused(self):
        # A timing is over all a run did: one scenario's run among whole
        # suites would put its different work into the noise.
        cards = self.runs([24.0, 25.0, 900.0])
        cards[2] = {**cards[2], 'only': 'apps-dark'}
        with self.assertRaises(scorecard.Unreadable) as refused:
            scorecard.noise(cards)
        self.assertIn('whole suite', str(refused.exception))
        with self.assertRaises(scorecard.Unreadable):
            scorecard.noise(self.runs([24.0, 25.0, 26.0], only='apps-dark'))

    def test_one_run_given_more_than_once_is_refused(self):
        card = self.runs([24.0])[0]
        with self.assertRaises(scorecard.Unreadable):
            scorecard.noise([card, card, card])

    def test_runs_on_different_renderers_or_gpus_are_refused(self):
        for field, value in (('renderer', 'cpu'), ('gpu', 'another')):
            cards = self.runs([24.0, 25.0, 26.0])
            cards[1] = {**cards[1], 'target': {**cards[1]['target'], field: value}}
            with self.assertRaises(scorecard.Unreadable, msg=field):
                scorecard.noise(cards)

    def test_runs_that_are_not_evidence_or_not_committed_are_refused(self):
        for changes in ({'evidence': False}, {'dirty': True}):
            with self.assertRaises(scorecard.Unreadable, msg=changes):
                scorecard.noise(self.runs([24.0, 25.0, 26.0], **changes))

    def test_a_timing_some_runs_lack_is_not_measured(self):
        measured = scorecard.noise(self.runs([24.0, None, 26.0]))
        self.assertEqual(measured['timings'], {})

    def test_write_puts_the_targets_thresholds_in_the_noise_file(self):
        with tempfile.TemporaryDirectory() as directory:
            noise_file = Path(directory) / 'noise.json'
            noise_file.write_text(json.dumps({'vm': {}, 'hardware': {'x': {'threshold': 1}}}))
            paths = []
            for n, card in enumerate(self.runs([24.0, 26.5, 25.0])):
                paths.append(Path(directory) / f'{n}.json')
                paths[-1].write_text(json.dumps(card))
            with contextlib.redirect_stdout(io.StringIO()):
                code = scorecard.main(['noise', *map(str, paths), '--noise', str(noise_file), '--write'])
            self.assertEqual(code, 0)
            held = json.loads(noise_file.read_text())
            self.assertEqual(held['vm']['bar-after-workspaces-change']['threshold'], 2.5)
            self.assertEqual(held['hardware'], {'x': {'threshold': 1}})

    def test_the_noise_file_in_the_repository_holds_no_value_not_measured(self):
        held = json.loads(scorecard.NOISE_FILE.read_text())
        self.assertEqual(set(held), {'vm', 'hardware'})
        for kind, timings in held.items():
            for name, entry in timings.items():
                self.assertIn(name, scorecard.TIMINGS)
                self.assertGreaterEqual(entry['runs'], 3, (kind, name))
                self.assertEqual(len(entry['commit']), 40, (kind, name))


class Readme(unittest.TestCase):
    def test_the_readme_describes_every_field_of_the_scorecard(self):
        readme = (Path(__file__).parent / 'README.md').read_text()
        section = readme[readme.index('### The scorecard'):readme.index('### One scenario at a time')]
        for field in [*made_up(), *made_up()['target'], 'renderer_reason', 'needs']:
            self.assertTrue(f'`{field}`' in section, f'the README does not describe `{field}`')
        for name in scorecard.TIMINGS:
            self.assertTrue(f'`{name}`' in section, f'the README does not describe `{name}`')
        for words in ('scorecard.py compare', 'scorecard.py noise', 'timing_noise.json', 'session.skip(',
                      'skip={'):
            self.assertTrue(words in section, f'the README does not say {words!r}')


if __name__ == '__main__':
    unittest.main()
