#!/usr/bin/env python3
"""The desktop check's scorecard, and the tool that compares two of them.

Every desktop check run writes a scorecard beside its `results.json`: where
and what it ran, whether each scenario and each check in it passed, failed,
was skipped, or did not run, the timings the lab can read, and the shots it
took. Comparing two tells whether `main` got better or worse between them:

    lab/void/scorecard.py compare A B [--json]
    lab/void/scorecard.py noise RUN RUN RUN... [--write]

A and B are scorecards, or run directories that hold one. `compare` exits 0
when nothing regressed, 1 when something did, and 2 when it could not read a
scorecard. `noise` measures each timing's threshold over repeated runs of one
commit on one target, for `timing_noise.json`. The lab's README describes
each field.
"""
import argparse
import datetime
import json
from pathlib import Path
import re
import statistics
import sys

HERE = Path(__file__).resolve().parent
# The format's version: a scorecard of another is refused, not misread.
FORMAT = 1
# Each timing's noise, by target kind, as `noise --write` measured it.
NOISE_FILE = HERE / 'timing_noise.json'
# The check a scenario skipped as a whole records, with the reason.
SCENARIO_SKIPPED = 'scenario skipped'
NAMES = ('scorecard.json', 'scorecard-not-evidence.json')

TARGET_HOW = "Fulcrum's log: its last `renderer=` line"
PINNED_HOW = "Base's pin, `opencode_version` in base/config.json"
# The fewest runs a threshold is measured over.
NOISE_RUNS = 3


class Unreadable(Exception):
    """A scorecard, or a set of them, the tool cannot use."""


# What each timing is, and, until something in the guest logs a mark for it,
# what it needs. Fulcrum's, the shell's, and the apps' logs carry no time of
# their own, so a timing needs a line that states its own duration, as the
# bar's does.
TIMINGS = {
    'boot-to-unlock-screen': {
        'needs': 'a line in the shell or Fulcrum stating how long after boot the lock screen first drew'},
    'unlock-to-desktop': {
        'needs': 'a line in Fulcrum stating how long after the unlock the unlocked desktop first drew'},
    'super-space-to-agent-surface': {
        'needs': "a line in the shell or Fulcrum stating how long after Super+Space the Agent's surface drew"},
    'ask-to-answer': {
        'needs': 'a line stating how long after an ask was raised its answer took effect'},
    'app-start-to-first-frame': {
        'needs': "a line in Fulcrum stating how long after an app's client connected its window drew its "
                 'first frame, per app'},
    'bar-after-workspaces-change': {
        'pattern': r'layer crowbaros-bar drew ([\d.]+) ms after the workspaces changed',
        'how': "Fulcrum's log: every `layer crowbaros-bar drew N ms after the workspaces changed` line "
               'of the run; the value is their median'},
}


def target(compositor_log, kind):
    """Where the run ran: `vm` or `hardware`, and the renderer and GPU
    Fulcrum chose, from its log."""
    found = {'kind': kind, 'renderer': None, 'gpu': None, 'how': TARGET_HOW}
    for line in compositor_log.splitlines():
        match = re.search(r'crowbar_compositor: renderer=(\w+)(?: gpu=(.*)| reason=(.*))?$', line)
        if match:
            found = {'kind': kind, 'renderer': match[1], 'gpu': match[2], 'how': TARGET_HOW}
            if match[3]:
                found['renderer_reason'] = match[3]
    return found


def timings(compositor_log):
    """Every timing, its samples from the run's logs, and their median."""
    result = {}
    for name, timing in TIMINGS.items():
        if 'pattern' in timing:
            samples = [float(ms) for ms in re.findall(timing['pattern'], compositor_log)]
            result[name] = {'unit': 'ms', 'value': statistics.median(samples) if samples else None,
                            'samples': samples, 'how': timing['how']}
        else:
            result[name] = {'unit': 'ms', 'value': None, 'samples': [], 'how': None, 'needs': timing['needs']}
    return result


def shots(work):
    """The run's captures, by name: the scenarios take each at a fixed point,
    under the same name every run."""
    return sorted(path.stem for path in Path(work).glob('*.png'))


def _check(row):
    if row.get('skipped'):
        result = 'skipped'
    else:
        result = 'pass' if row['passed'] else 'fail'
    return {'name': row['name'], 'result': result, 'detail': row.get('detail', '')}


def _scenario_result(checks, begun):
    if any(c['result'] == 'fail' for c in checks):
        return 'fail'
    if checks and all(c['result'] == 'skipped' for c in checks):
        return 'skipped'
    return 'pass' if begun or checks else 'not run'


def card(rows, *, expected, begun, commit, dirty, evidence, target, only, model, harness, timings, shots,
         written=None):
    """The scorecard of one run, from `results.json`'s rows and what the run
    knows of itself. `expected` are the scenarios it was to run, in order, and
    `begun` those that began."""
    names = list(dict.fromkeys([*expected, *begun, *(r['scenario'] for r in rows if r['scenario'])]))
    scenarios = {}
    for name in names:
        checks = [_check(row) for row in rows if row['scenario'] == name]
        scenarios[name] = {'result': _scenario_result(checks, name in begun), 'checks': checks}
    outside = [_check(row) for row in rows if row['scenario'] is None]
    failed = any(c['result'] == 'fail' for c in outside) or any(
        s['result'] in ('fail', 'not run') for s in scenarios.values())
    return {
        'scorecard': FORMAT,
        'evidence': evidence,
        'commit': commit,
        'dirty': dirty,
        'written': written or datetime.datetime.now(datetime.timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ'),
        'target': target,
        'only': only,
        'model': model,
        'harness': harness,
        'result': 'fail' if failed else 'pass',
        'scenarios': scenarios,
        'outside_scenarios': outside,
        'timings': timings,
        'shots': shots,
    }


def write(path, scorecard):
    Path(path).write_text(json.dumps(scorecard, indent=2) + '\n')


def read(path):
    """A scorecard from its file, or from the run directory that holds it."""
    path = Path(path)
    if path.is_dir():
        found = [path / name for name in NAMES if (path / name).exists()]
        if not found:
            raise Unreadable(f'{path} holds no {" or ".join(NAMES)}')
        path = found[0]
    try:
        scorecard = json.loads(path.read_text())
    except (OSError, ValueError) as error:
        raise Unreadable(f'{path}: {error}') from error
    _usable(scorecard, path)
    return scorecard


def _usable(scorecard, where='a scorecard'):
    """Refuse a scorecard of another format, or one missing what the tool
    reads, so that it is reported as unreadable and never as a regression."""
    if not isinstance(scorecard, dict) or scorecard.get('scorecard') != FORMAT:
        raise Unreadable(f'{where} is not a scorecard of format {FORMAT}')

    def is_check(c):
        return isinstance(c, dict) and all(isinstance(c.get(k), str) for k in ('name', 'result', 'detail'))

    def is_timing(t):
        return isinstance(t, dict) and isinstance(t.get('unit'), str) and (
            t.get('value') is None or isinstance(t.get('value'), (int, float)))

    scenarios, target = scorecard.get('scenarios'), scorecard.get('target')
    whole = (
        isinstance(scorecard.get('evidence'), bool) and isinstance(scorecard.get('dirty'), bool)
        and isinstance(scorecard.get('commit'), str) and isinstance(scorecard.get('written'), str)
        and isinstance(target, dict) and isinstance(target.get('kind'), str)
        and isinstance(scenarios, dict) and all(
            isinstance(s, dict) and isinstance(s.get('result'), str) and isinstance(s.get('checks'), list)
            and all(map(is_check, s['checks'])) for s in scenarios.values())
        and isinstance(scorecard.get('outside_scenarios'), list)
        and all(map(is_check, scorecard['outside_scenarios']))
        and isinstance(scorecard.get('timings'), dict) and all(map(is_timing, scorecard['timings'].values()))
        and isinstance(scorecard.get('shots'), list))
    if not whole:
        raise Unreadable(f'{where} lacks a field a scorecard of format {FORMAT} has, or holds it as another type')


def _keyed(scorecard):
    """Every check, by its scenario, its name, and its turn among checks of
    the same name in that scenario."""
    keyed = {}
    groups = [(None, scorecard.get('outside_scenarios', []))]
    groups += [(name, s['checks']) for name, s in scorecard['scenarios'].items()]
    for scenario, checks in groups:
        turns = {}
        for c in checks:
            turn = turns[c['name']] = turns.get(c['name'], 0) + 1
            keyed[(scenario, c['name'], turn)] = c
    return keyed


def _check_name(name, turn):
    """A check's name, and its turn when the scenario recorded it more than
    once: `opens (2nd)`."""
    if turn == 1:
        return name
    suffix = 'th' if 10 <= turn % 100 <= 20 else {1: 'st', 2: 'nd', 3: 'rd'}.get(turn % 10, 'th')
    return f'{name} ({turn}{suffix})'


def _differences(a, b):
    notes = []
    for field in ('dirty', 'target', 'only', 'model', 'harness'):
        first, second = a.get(field), b.get(field)
        if isinstance(first, dict) and isinstance(second, dict):
            first = {k: v for k, v in first.items() if k != 'how'}
            second = {k: v for k, v in second.items() if k != 'how'}
        if first != second:
            notes.append({'field': field, 'a': a.get(field), 'b': b.get(field)})
    return notes


def _timings_apart(a, b):
    """Why one run's timings say nothing about the other's, or None: they
    ran on different targets, drew with another renderer or GPU, or ran
    different scenarios, and a timing is over all a run did."""
    if a['target']['kind'] != b['target']['kind']:
        return 'runs on different targets'
    if any(a['target'].get(part) != b['target'].get(part) for part in ('renderer', 'gpu')):
        return 'runs on different renderers or GPUs'
    if a.get('only') != b.get('only'):
        return 'runs of different scenarios'
    if a.get('only') is not None:
        return 'runs of one scenario, and noise is measured over the whole suite'
    if _reached(a) != _reached(b):
        return 'runs that did not reach the same scenarios'
    return None


def _reached(scorecard):
    """The scenarios a run got to, whatever came of them."""
    return {name for name, scenario in scorecard['scenarios'].items() if scenario.get('result') != 'not run'}


def compare(a, b, noise):
    """What changed from run A to run B. Regressed: a check fails in B that
    did not fail in A, or a timing is slower by more than its noise."""
    _usable(a, 'A')
    _usable(b, 'B')
    first, second = _keyed(a), _keyed(b)
    newly_failing, newly_passing, skipped_differently = [], [], []
    for key in [*first, *(k for k in second if k not in first)]:
        was = first[key]['result'] if key in first else 'absent'
        now = second[key]['result'] if key in second else 'absent'
        if was == now:
            continue
        scenario, name, turn = key
        # The detail of B's check, or, when only A's was skipped, the reason
        # A's was.
        shown = first[key] if was == 'skipped' and now != 'skipped' or key not in second else second[key]
        entry = {'scenario': scenario, 'check': _check_name(name, turn), 'a': was, 'b': now,
                 'detail': shown['detail']}
        if now == 'fail':
            newly_failing.append(entry)
        elif was == 'fail' and now == 'pass':
            newly_passing.append(entry)
        elif 'skipped' in (was, now):
            skipped_differently.append(entry)
    ran_differently = []
    for name in [*a['scenarios'], *(n for n in b['scenarios'] if n not in a['scenarios'])]:
        was = a['scenarios'].get(name, {}).get('result', 'not run')
        now = b['scenarios'].get(name, {}).get('result', 'not run')
        if was != now and ({'skipped', 'not run'} & {was, now}):
            ran_differently.append({'scenario': name, 'a': was, 'b': now})
    apart = _timings_apart(a, b)
    thresholds = noise.get(b['target']['kind'], {})
    moved = []
    for name in [*a['timings'], *(n for n in b['timings'] if n not in a['timings'])]:
        was = a['timings'].get(name, {}).get('value')
        now = b['timings'].get(name, {}).get('value')
        if was is None and now is None:
            continue
        unit = (a['timings'].get(name) or b['timings'][name])['unit']
        entry = thresholds.get(name)
        # Noise says nothing of a renderer or GPU it was not measured with.
        elsewhere = entry is not None and any(
            entry.get(part) != b['target'].get(part) for part in ('renderer', 'gpu'))
        threshold = None if apart or elsewhere or entry is None else entry.get('threshold')
        timing = {'name': name, 'unit': unit, 'a': was, 'b': now, 'change': None, 'threshold': threshold}
        if was is None or now is None:
            timing['verdict'] = 'measured in one run alone'
        else:
            timing['change'] = round(now - was, 3)
            if apart:
                timing['verdict'] = apart
            elif elsewhere:
                timing['verdict'] = 'noise was measured with another renderer or GPU'
            elif threshold is None:
                timing['verdict'] = 'no measured noise'
            elif timing['change'] > threshold:
                timing['verdict'] = 'slower'
            elif -timing['change'] > threshold:
                timing['verdict'] = 'faster'
            else:
                timing['verdict'] = 'within noise'
        moved.append(timing)
    shots_a, shots_b = set(a.get('shots', [])), set(b.get('shots', []))
    slower = [t for t in moved if t['verdict'] == 'slower']
    return {
        'a': {k: a.get(k) for k in ('commit', 'dirty', 'written', 'result', 'evidence')},
        'b': {k: b.get(k) for k in ('commit', 'dirty', 'written', 'result', 'evidence')},
        'evidence': bool(a['evidence'] and b['evidence']),
        'differences': _differences(a, b),
        'newly_failing': newly_failing,
        'newly_passing': newly_passing,
        'ran_differently': ran_differently,
        'skipped_differently': skipped_differently,
        'timings': moved,
        'shots': {'only_in_a': sorted(shots_a - shots_b), 'only_in_b': sorted(shots_b - shots_a)},
        'regressed': bool(newly_failing or slower),
    }


def _one_line(detail):
    """A detail on one line, so each line of the report starts with what it
    reports. The JSON keeps the detail whole."""
    return ' '.join(detail.split())


def _where(scenario, check):
    return f'{scenario} / {check}' if scenario else f'before any scenario / {check}'


def render(report):
    """The report as lines that each start with what they say."""
    lines = []
    for run in ('a', 'b'):
        summary = report[run]
        changes = ', with changes not committed' if summary['dirty'] else ''
        lines.append(f"{run.upper()}: {summary['commit']}{changes} ({summary['result']}, written {summary['written']})")
    if not report['evidence']:
        lines.append('NOT EVIDENCE: a run made with --no-build is compared')
    for note in report['differences']:
        lines.append(f"DIFFERS: {note['field']}: {json.dumps(note['a'])} -> {json.dumps(note['b'])}")
    for f in report['newly_failing']:
        lines.append(f"NEWLY FAILS: {_where(f['scenario'], f['check'])}" + (f" — {_one_line(f['detail'])}" if f['detail'] else ''))
    for p in report['newly_passing']:
        lines.append(f"NEWLY PASSES: {_where(p['scenario'], p['check'])}")
    for r in report['ran_differently']:
        lines.append(f"RAN DIFFERENTLY: {r['scenario']}: {r['a']} -> {r['b']}")
    for s in report['skipped_differently']:
        lines.append(f"SKIPPED DIFFERENTLY: {_where(s['scenario'], s['check'])}: {s['a']} -> {s['b']}"
                     + (f" — {_one_line(s['detail'])}" if s['detail'] else ''))
    for t in report['timings']:
        values = f"{t['name']} {t['a']} -> {t['b']} {t['unit']}"
        if t['verdict'] in ('slower', 'faster'):
            lines.append(f"{t['verdict'].upper()}: {values} ({t['change']:+.1f}, noise {t['threshold']})")
        elif t['verdict'] == 'within noise':
            lines.append(f"WITHIN NOISE: {values}")
        else:
            lines.append(f"NOT JUDGED: {values}: {t['verdict']}")
    lines += [f'SHOT ONLY IN A: {name}' for name in report['shots']['only_in_a']]
    lines += [f'SHOT ONLY IN B: {name}' for name in report['shots']['only_in_b']]
    if report['regressed']:
        failures = len(report['newly_failing'])
        slower = sum(t['verdict'] == 'slower' for t in report['timings'])
        parts = [f'{failures} new failure' + ('s' if failures > 1 else '')] if failures else []
        parts += [f'{slower} slower timing' + ('s' if slower > 1 else '')] if slower else []
        lines.append('RESULT: regressed: ' + ', '.join(parts))
    else:
        lines.append('RESULT: nothing regressed')
    if not report['evidence']:
        lines[-1] += ' (NOT EVIDENCE)'
    return '\n'.join(lines)


def noise(scorecards):
    """Each timing's threshold, measured over repeated runs of one commit on
    one target: the spread of the runs' values, so that a move larger than
    any seen between runs of the same commit counts."""
    if len(scorecards) < NOISE_RUNS:
        raise Unreadable(f'noise is measured over at least {NOISE_RUNS} runs, not {len(scorecards)}')
    for scorecard in scorecards:
        _usable(scorecard)
        if not scorecard['evidence'] or scorecard['dirty']:
            raise Unreadable('noise is measured over runs that are evidence, of a commit with no changes')
    if len({s['commit'] for s in scorecards}) != 1 or len(
            {(s['target']['kind'], s['target'].get('renderer'), s['target'].get('gpu')) for s in scorecards}) != 1:
        raise Unreadable('noise is measured over runs of one commit on one target, renderer, and GPU')
    if any(s.get('only') is not None for s in scorecards):
        raise Unreadable('noise is measured over runs of the whole suite, not of one scenario')
    if any(s.get('result') != 'pass' or _reached(s) != set(s['scenarios']) for s in scorecards):
        raise Unreadable('noise is measured over runs of the whole suite that passed: a run cut short '
                         'timed other work')
    if len({s['written'] for s in scorecards}) != len(scorecards):
        raise Unreadable('noise is measured over runs that are each different: one was given more than once')
    measured = {}
    for name in TIMINGS:
        values = [s['timings'].get(name, {}).get('value') for s in scorecards]
        if any(v is None for v in values):
            continue
        measured[name] = {'threshold': round(max(values) - min(values), 3), 'unit': 'ms', 'runs': len(values),
                          'commit': scorecards[0]['commit'], 'renderer': scorecards[0]['target'].get('renderer'),
                          'gpu': scorecards[0]['target'].get('gpu')}
    return {'kind': scorecards[0]['target']['kind'], 'timings': measured}


def _read_noise(path):
    """The noise file: for each target kind, each timing's threshold."""
    try:
        held = json.loads(Path(path).read_text())
    except (OSError, ValueError) as error:
        raise Unreadable(f'{path}: {error}') from error
    if not (isinstance(held, dict) and all(
            isinstance(timings, dict) and all(
                isinstance(entry, dict) and isinstance(entry.get('threshold'), (int, float))
                for entry in timings.values())
            for timings in held.values())):
        raise Unreadable(f'{path} does not hold a threshold for each timing, by target')
    return held


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest='command', required=True)
    comparing = commands.add_parser('compare', help='what changed from run A to run B')
    comparing.add_argument('a', help='the earlier scorecard, or its run directory')
    comparing.add_argument('b', help='the later scorecard, or its run directory')
    comparing.add_argument('--json', action='store_true', help='print the report as JSON')
    measuring = commands.add_parser('noise', help="measure each timing's noise over runs of one commit")
    measuring.add_argument('runs', nargs='+', help='scorecards, or run directories, of one commit on one target')
    measuring.add_argument('--write', action='store_true', help='put the thresholds in the noise file')
    for sub in (comparing, measuring):
        sub.add_argument('--noise', default=str(NOISE_FILE), help='the noise file (default: %(default)s)')
    args = parser.parse_args(argv)
    try:
        if args.command == 'compare':
            report = compare(read(args.a), read(args.b), _read_noise(args.noise))
            print(json.dumps(report, indent=2) if args.json else render(report))
            return int(report['regressed'])
        measured = noise([read(path) for path in args.runs])
        print(json.dumps(measured, indent=2))
        if args.write:
            held = _read_noise(args.noise)
            held[measured['kind']] = {**held.get(measured['kind'], {}), **measured['timings']}
            Path(args.noise).write_text(json.dumps(held, indent=2) + '\n')
        return 0
    except Unreadable as error:
        print(f'scorecard.py: {error}', file=sys.stderr)
        return 2


if __name__ == '__main__':
    raise SystemExit(main())
