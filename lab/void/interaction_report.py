"""Reduce observed Editor responses and wheel bursts to comparable measurements."""
import math
import statistics

from launch_report import comparison_header, comparison_sources, describe, source
import quiet


def distribution(values):
    ordered = sorted(values)
    if not ordered:
        raise ValueError('no samples')
    return {'n': len(ordered), 'median': round(statistics.median(ordered), 2),
            'p95': round(ordered[math.ceil(len(ordered) * .95) - 1], 2), 'max': round(ordered[-1], 2)}


def intervals(times):
    if not times or any(type(t) not in (float, int) or not math.isfinite(t) or t < 0 for t in times):
        raise ValueError('expected finite nonnegative timestamps')
    gaps = [b - a for a, b in zip(times, times[1:])]
    if any(gap <= 0 for gap in gaps):
        raise ValueError('timestamps must increase')
    return gaps


def summarize(report):
    trace = report['trace']
    workload = report['workload']
    for key in ('keys', 'clicks', 'scroll'):
        if len(trace[key]) != workload['runs'] or not trace[key]:
            raise ValueError(f'incomplete {key} workload')
    sample_gaps = []
    for sample in trace['keys'] + trace['clicks'] + trace['scroll']:
        sample_gaps.extend(intervals([0, *sample['polls_ms']]))
    metrics = {}
    for key, name in [('keys', 'key_to_glyph_ms'), ('clicks', 'click_to_preview_ms')]:
        metrics[name] = distribution(sample['polls_ms'][-1] for sample in trace[key])

    metrics['click_to_preview_ms']['first'] = round(trace['clicks'][0]['polls_ms'][-1], 2)
    gaps, drive, stalls = [], [], []
    for burst in trace['scroll']:
        sent, updates = burst['sent_ms'], burst['updates_ms']
        if any(type(burst[key]) is not int or burst[key] < 0 for key in ('start_row', 'end_row')):
            raise ValueError('expected nonnegative integer row numbers')
        if len(sent) != workload['steps'] or burst['end_row'] <= burst['start_row']:
            raise ValueError('incomplete scroll burst')
        if len(updates) < 2 or burst['polls_ms'][-1] < sent[-1]:
            raise ValueError('insufficient visible scroll updates or incomplete sampling')
        drive.extend(intervals(sent))
        pauses = intervals(updates)
        if updates[0] < sent[0] or not set(updates).issubset(burst['polls_ms']):
            raise ValueError('scroll updates must come from sampled frames')
        if updates[-1] < sent[-1]:
            pauses.append(sent[-1] - updates[-1])
        stalls.append(sum(pause > 50 for pause in pauses))
        gaps.extend(pauses)
    metrics['wheel_to_motion_ms'] = distribution(b['updates_ms'][0] - b['sent_ms'][0] for b in trace['scroll'])
    metrics['scroll_gap_ms'] = distribution(gaps)
    metrics['gaps_over_50ms'] = distribution(stalls)
    metrics['updates_per_burst'] = distribution(len(b['updates_ms']) for b in trace['scroll'])
    metrics['rows_per_burst'] = distribution(b['end_row'] - b['start_row'] for b in trace['scroll'])
    metrics['wheel_interval_ms'] = distribution(drive)
    metrics['sample_interval_ms'] = distribution(sample_gaps)
    return metrics


def matched_metrics(before, after):
    if before['target'] != after['target'] or before['workload'] != after['workload']:
        raise ValueError('expected the same target, fixture, run count and input schedule')
    if any(report['build'] != 'fresh' for report in (before, after)):
        raise ValueError('comparison requires fresh builds')
    new = summarize(after)
    for left, right in zip(before['trace']['scroll'], after['trace']['scroll'], strict=True):
        if any(abs(left[key] - right[key]) > 1 for key in ('start_row', 'end_row')):
            raise ValueError('scroll positions differ by more than one row')
    return new


def compare(before, after, repeat=None):
    result = comparison_sources(before, after, repeat)
    old, new = summarize(before), matched_metrics(before, after)
    baseline = matched_metrics(before, repeat) if repeat is not None else None
    changes = {}
    for name, left in old.items():
        right = new[name]
        changes[name] = {'before': left, 'after': right}
        fields = [field for field in left if field != 'n']
        if baseline:
            changes[name]['repeat'] = baseline[name]
            changes[name]['baseline_spread'] = {
                field: abs(round(baseline[name][field] - left[field], 2)) for field in fields}
        for field in fields:
            delta = round(right[field] - left[field], 2)
            changes[name][field + '_delta'] = delta
            changes[name][field + '_pct'] = round(100 * delta / left[field], 1) if left[field] else None
    resolution = max(metrics['sample_interval_ms']['p95'] for metrics in (old, new, baseline) if metrics)
    result['guidance'] += (f' Sampling p95 ({resolution:.2f} ms) is only a lower bound on timing uncertainty.'
                           ' Check wheel and sampling intervals for changes in pacing.')
    result |= {'workload': before['workload'], 'sample_p95_ms': resolution, 'metrics': changes}
    return result | quiet.compare(before, after, repeat)


def summary_text(report):
    lines = [describe(source(report)), f"{'metric':22} {'n':>5} {'median':>9} {'p95':>9} {'max':>9}"]
    for name, row in report['metrics'].items():
        lines.append(f"{name:22} {row['n']:5} {row['median']:9.2f} {row['p95']:9.2f} {row['max']:9.2f}")
    lines.append(f"First Preview {report['metrics']['click_to_preview_ms']['first']:.2f} ms")
    lines.append(f'Host pressure: {quiet.describe(quiet.recorded(report))}')
    return '\n'.join(lines)


def comparison_text(result):
    lines = comparison_header(result)
    extra = f" {'med spread':>11} {'p95 spread':>11}" if 'repeat' in result else ''
    lines.append(f"{'metric':22} {'old med':>9} {'new med':>9} {'change':>9} {'%':>8} {'old p95':>9} {'new p95':>9}{extra}")
    for name, row in result['metrics'].items():
        pct = row['median_pct']
        percent = f'{pct:+.1f}' if pct is not None else '—'
        if 'repeat' in result:
            spread = row['baseline_spread']
            extra = f" {spread['median']:11.2f} {spread['p95']:11.2f}"
        lines.append(f"{name:22} {row['before']['median']:9.2f} {row['after']['median']:9.2f} "
                     f"{row['median_delta']:+9.2f} {percent:>8} {row['before']['p95']:9.2f} {row['after']['p95']:9.2f}{extra}")
    preview = result['metrics']['click_to_preview_ms']
    lines.append('First Preview ' + '  '.join(
        f"{side}={preview[side]['first']:.2f} ms" for side in ('before', 'repeat', 'after') if side in preview))
    lines.append(result['guidance'])
    lines.extend(quiet.comparison_lines(result))
    return '\n'.join(lines)
