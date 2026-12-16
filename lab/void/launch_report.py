"""First-frame timing summaries and offline comparisons."""
import math
import statistics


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
    return '\n'.join(lines)


def compare_reports(before, after):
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
    return {'before': source(before), 'after': source(after), 'series': rows}


def format_comparison(comparison):
    lines = [f"{side:6s}  {describe(comparison[side])}" for side in ('before', 'after')]
    for row in comparison['series']:
        percent = row['delta_pct']
        change = f'{percent:+.1f}%' if percent is not None else 'no percentage for zero baseline'
        lines.append(f"{row['name']} {row['mode']}  n={row['n']}  median change={row['delta_ms']:+.1f} ms ({change})")
        lines.extend(f'  {side:6s}  {measurements(row[side])}' for side in ('before', 'after'))
    return '\n'.join(lines)
