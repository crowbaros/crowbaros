"""First-frame timing summaries and offline comparisons."""
import json
import math
import statistics

import quiet


def statistics_ms(runs):
    values = [run['ms'] for run in runs]
    if not values:
        raise ValueError('cannot summarize an empty list of runs')
    if any(type(ms) not in (int, float) or not math.isfinite(ms) or ms < 0 for ms in values):
        raise ValueError('expected finite, nonnegative launch times in ms')
    return {
        'first_ms': values[0],
        'median_ms': round(statistics.median(values), 1),
        'min_ms': min(values),
        'max_ms': max(values),
    }


def summarize_runs(runs):
    return {**statistics_ms(runs), 'runs': runs}


def series(report):
    for name, modes in report['apps'].items():
        for mode, stats in modes.items():
            if len(stats['runs']) != report['runs']:
                raise ValueError(f"{name} {mode} expected {report['runs']} samples")
            yield (name, mode), stats['runs']
    if len({len(stats['runs']) for stats in report['launcher_open'].values()}) > 1:
        raise ValueError('launcher sample counts differ between modes')
    for kind, stats in report['launcher_open'].items():
        yield ('launcher-open', kind), stats['runs']


def source(report):
    return {'target': report['target'], 'revision': report['revision'], 'dirty': report['dirty'],
            'build': report.get('build', 'unknown')}


def describe(info):
    revision = (info['revision'] or 'unknown')[:12]
    state = {False: 'clean', True: 'dirty', None: 'unknown'}[info['dirty']]
    label = f"{info['target']}  revision={revision}  tree={state}  build={info['build']}"
    if info['build'] != 'fresh' or info['dirty'] is not False:
        label += '  (unverified build)'
    return label


def measurements(stats):
    return (f"median={stats['median_ms']:.1f} ms  first={stats['first_ms']:.1f} ms  "
            f"range={stats['min_ms']:.1f}–{stats['max_ms']:.1f} ms")


def format_summary(report):
    lines = [describe(source(report))]
    for (name, mode), runs in series(report):
        lines.append(f'{name:16s} {mode:10s} n={len(runs)}  {measurements(statistics_ms(runs))}')
    lines.append(f'Host pressure: {quiet.describe(quiet.recorded(report))}')
    return '\n'.join(lines)


def read_reports(args):
    paths = [args.before, args.after]
    if args.repeat:
        paths.append(args.repeat)
    return [json.loads(path.read_text(encoding='utf-8')) for path in paths]


def comparison_sources(before, after, repeat):
    result = {'before': source(before), 'after': source(after)}
    if repeat is not None:
        if repeat in (before, after):
            raise ValueError('use a separate baseline run for --repeat')
        if not before['revision'] or before['revision'] != repeat['revision'] or any(
                data['dirty'] is not False or data.get('build') != 'fresh' for data in (before, repeat)):
            raise ValueError('baseline and repeat must be fresh clean builds of the same revision')
        result['repeat'] = source(repeat)
        guidance = 'Changes within the observed baseline spread are inconclusive. Repeat promising results.'
    else:
        guidance = 'A single pair cannot establish a speedup. Use --repeat with another baseline run.'
    if before['revision'] and before['revision'] == after['revision'] and before['dirty'] is after['dirty'] is False:
        guidance = 'Both runs use the same revision. Differences show run variation. ' + guidance
    result['guidance'] = guidance
    return result


def comparison_header(result):
    return [f"{side:6s}  {describe(result[side])}" for side in ('before', 'repeat', 'after') if side in result]


def compare_series(before, after):
    if before['target'] != after['target']:
        raise ValueError('target types differ')
    if any(report.get('build') == 'reused' for report in (before, after)):
        raise ValueError('a --no-build run may use a stale image, rerun with a fresh build')
    old, new = dict(series(before)), dict(series(after))
    if not old or list(old) != list(new):
        raise ValueError('expected the same apps and modes in the same order')
    rows = []
    for (name, mode), runs in old.items():
        current = new[name, mode]
        if len(runs) != len(current):
            raise ValueError(f'{name} {mode} sample counts differ')
        left, right = statistics_ms(runs), statistics_ms(current)
        delta = round(right['median_ms'] - left['median_ms'], 1)
        base = left['median_ms']
        rows.append({'name': name, 'mode': mode, 'n': len(runs), 'before': left, 'after': right,
                     'delta_ms': delta, 'delta_pct': round(100 * delta / base, 1) if base else None})
    return rows


def compare_reports(before, after, repeat=None):
    result = comparison_sources(before, after, repeat)
    rows = compare_series(before, after)
    if repeat is not None:
        for row, baseline in zip(rows, compare_series(before, repeat), strict=True):
            row['repeat'] = baseline['after']
            row['baseline_spread_ms'] = abs(baseline['delta_ms'])
    return result | {'series': rows} | quiet.compare(before, after, repeat)


def format_comparison(comparison):
    lines = comparison_header(comparison)
    for row in comparison['series']:
        percent = row['delta_pct']
        change = f'{percent:+.1f}%' if percent is not None else 'no percentage for zero baseline'
        lines.append(f"{row['name']} {row['mode']}  n={row['n']}  median change={row['delta_ms']:+.1f} ms ({change})")
        if 'repeat' in row:
            lines.append(f"  baseline median spread={row['baseline_spread_ms']:.1f} ms")
        lines.extend(f'  {side:6s}  {measurements(row[side])}' for side in ('before', 'repeat', 'after') if side in row)
    lines.append(comparison['guidance'])
    lines.extend(quiet.comparison_lines(comparison))
    return '\n'.join(lines)
