#!/usr/bin/env python3
"""Time list, wheel, new draft and first key in a disposable CrowbarOS drawer.

  lab/void/project_timing.py --baseline --size large --output .lab/before.json
  lab/void/project_timing.py --size large --output .lab/after.json
  lab/void/project_timing.py compare .lab/before.json .lab/after.json --repeat .lab/baseline2.json

Use --baseline on builds without durable projects. See project-timing.md.
"""
import argparse
import hashlib
import json
import math
from pathlib import Path
import subprocess
import sys

import desktop_check
import guest
from interaction_report import distribution, intervals
from launch_report import comparison_sources, describe, read_reports, source
from scenarios import project_timing as drawer


RUNS = range(1, 31)


def workload(size, runs, scroll=True):
    folders, rows = drawer.fixture(size)
    fixture = drawer.seed_script('lever.sqlite', folders, rows, long=True) if size == 'long' else rows
    return {'scenario': 'project-drawer-v1', 'size': size, 'folders': len(folders), 'threads': len(rows),
            'fixture_sha256': hashlib.sha256(json.dumps(fixture).encode()).hexdigest(),
            'runs': runs, 'scroll': scroll, 'display': [1280, 960]}


def summarize(report):
    work = report['workload']
    runs = work['runs']
    scroll = work['scroll']
    if (type(scroll) is not bool or type(runs) is not int or runs not in RUNS
            or work != workload(work['size'], runs, scroll)):
        raise ValueError('invalid drawer workload')
    if report['projects'] not in (0, work['folders']) or report['idle'] != {'harness_starts': 0, 'model_requests': 0}:
        raise ValueError('expected a complete fixture and idle navigation')
    metrics, gaps = {}, []
    if set(report['trace']) != set(drawer.actions(scroll, work['size'] == 'long')):
        raise ValueError('unexpected drawer actions')
    for action in drawer.actions(scroll, work['size'] == 'long'):
        samples = report['trace'][action]
        if len(samples) != runs or any(not sample['polls_ms'] for sample in samples):
            raise ValueError(f'incomplete {action} workload')
        for sample in samples:
            gaps.extend(intervals([0, *sample['polls_ms']]))
            if action == 'scroll':
                distance = sample['distance_px']
                if type(distance) not in (int, float) or not math.isfinite(distance) or distance <= 0:
                    raise ValueError('expected a visible row or heading to move in the wheel direction')
        metrics[action + '_ms'] = distribution(sample['polls_ms'][-1] for sample in samples)
    metrics['sample_interval_ms'] = distribution(gaps)
    return metrics


def compare(before, after, repeat=None):
    result = comparison_sources(before, after, repeat)
    if repeat is not None and before['projects'] != repeat['projects']:
        raise ValueError('baseline runs must use the same project setup')
    reports = {'before': before, 'after': after}
    if repeat is not None:
        reports['repeat'] = repeat
    metrics = {}
    for side, report in reports.items():
        if report['build'] != 'fresh' or report['target'] != 'vm' or report['workload'] != before['workload']:
            raise ValueError('expected fresh builds with the same fixture and run count')
        for name, row in summarize(report).items():
            metrics.setdefault(name, {})[side] = row
        for a, b in zip(before['trace'].get('scroll', []), report['trace'].get('scroll', []), strict=True):
            if abs(a['distance_px'] - b['distance_px']) > 1:
                raise ValueError('wheel distances differ by more than one pixel')
        result[side].update(projects=report['projects'], base=report.get('base'))
    for row in metrics.values():
        for stat in ('median', 'p95'):
            row[stat + '_delta'] = round(row['after'][stat] - row['before'][stat], 2)
            if repeat is not None:
                row[stat + '_spread'] = abs(round(row['repeat'][stat] - row['before'][stat], 2))
    resolution = max(metrics['sample_interval_ms'][side]['p95'] for side in reports)
    result['guidance'] += f' Treat shifts within sampling p95 ({resolution:.2f} ms) as inconclusive.'
    return result | {'workload': before['workload'], 'metrics': metrics}


def summary(report):
    def stats(data):
        return f"n={data['n']} median={data['median']:.2f} p95={data['p95']:.2f}"

    work = report['workload']
    lines = [f"{work['size']}  {work['folders']} folders  {work['threads']} threads  {work['runs']} trials"]
    sources = [(side, report[side]) for side in ('before', 'repeat', 'after') if side in report]
    for side, info in sources or [('', report)]:
        base = (info.get('base') or 'unknown')[:12]
        lines.append(f"{side:6} {describe(source(info))}  base={base}  projects={info['projects']}")
    for name, row in report['metrics'].items():
        if 'before' not in row:
            lines.append(f'{name:18} {stats(row)}')
            continue
        line = (f"{name:18} {stats(row['before'])} → {stats(row['after'])}"
                f"  Δ median={row['median_delta']:+.2f} p95={row['p95_delta']:+.2f}")
        if 'repeat' in row:
            line += f"  baseline spread median={row['median_spread']:.2f} p95={row['p95_spread']:.2f}"
        lines.append(line)
    if 'guidance' in report:
        lines.append(report['guidance'])
    return '\n'.join(lines)


def compare_files(argv):
    parser = argparse.ArgumentParser(prog='project_timing.py compare', description='Compare saved reports offline.')
    parser.add_argument('before', type=Path)
    parser.add_argument('after', type=Path)
    parser.add_argument('--repeat', type=Path, help='another clean run of the baseline')
    parser.add_argument('--json', action='store_true')
    args = parser.parse_args(argv)
    try:
        result = compare(*read_reports(args))
        print(json.dumps(result, indent=2) if args.json else summary(result))
    except (OSError, ValueError, KeyError, TypeError, AttributeError, OverflowError) as error:
        parser.error(f'cannot compare drawer reports: {error}')
    return 0


def measure(session, built, args):
    vm = session.guest
    session.evidence.echo = False
    try:
        desktop_check.unlock_desktop(session)
        desktop_check.check_programs(session, built,
                                     ('crowbaros-shell', 'crowbar-compositor', 'crowbar-lever', 'crowbar-launcher'),
                                     'Shell, Fulcrum, Lever and the launcher service match the build')
        observed = drawer.run(session, args.size, args.baseline, args.runs, args.scroll)
    finally:
        session.evidence.echo = True
    base = subprocess.run(['git', 'merge-base', vm.revision, 'origin/main'], cwd=guest.ROOT,
                          capture_output=True, text=True).stdout.strip()
    report = {'revision': vm.revision, 'base': base or None, 'dirty': vm.dirty, 'target': 'vm',
              'build': 'fresh' if args.build else 'reused', 'workload': workload(args.size, args.runs, args.scroll),
              **observed}
    report['metrics'] = summarize(report)
    path = session.work / 'project-timing.json'
    path.write_text(json.dumps(report, indent=2) + '\n', encoding='utf-8')
    session.log(summary(report))
    session.log(f'Wrote {path}')
    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_bytes(path.read_bytes())
        session.log(f'Wrote {args.output}')


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    if argv and argv[0] == 'compare':
        return compare_files(argv[1:])
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    guest.add_arguments(parser)
    parser.add_argument('--size', choices=drawer.SIZES, default='small', help='small (2/20), large (30/600) or long (one thread of 160 turns)')
    parser.add_argument('--baseline', action='store_true', help='seed the same folders and threads without projects')
    parser.add_argument('--no-scroll', dest='scroll', action='store_false', help='measure only the keyboard paths')
    parser.add_argument('--runs', type=int, choices=RUNS, default=8, metavar='N', help='1–30 trials (default 8)')
    parser.add_argument('--output', type=Path, help='also copy the report to this path')
    args = parser.parse_args(argv)
    return desktop_check.run_guest(args.build, lambda session, built: measure(session, built, args))


if __name__ == '__main__':
    raise SystemExit(main())
