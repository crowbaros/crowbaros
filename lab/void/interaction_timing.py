#!/usr/bin/env python3
"""Time keys, clicks and scrolling on a disposable CrowbarOS desktop.

  lab/void/interaction_timing.py --output .lab/before.json
  lab/void/interaction_timing.py --output .lab/after.json
  lab/void/interaction_timing.py compare .lab/before.json .lab/after.json [--repeat baseline2.json] [--json]

The clock runs from QMP input to observed Editor pixels. The report includes
actual wheel and screen sampling intervals. Run on the same quiet host.
"""
import argparse
import hashlib
import json
from pathlib import Path
import sys

import desktop_check
import guest
import interaction_report
from launch_report import read_reports
import quiet
from scenarios import interactions


def compare(argv):
    parser = argparse.ArgumentParser(prog='interaction_timing.py compare',
                                     description='Compare two saved reports offline. Time deltas are after minus before.')
    parser.add_argument('before', type=Path)
    parser.add_argument('after', type=Path)
    parser.add_argument('--repeat', type=Path, help='second clean run of the baseline to show variation')
    parser.add_argument('--json', action='store_true')
    args = parser.parse_args(argv)
    try:
        result = interaction_report.compare(*read_reports(args))
        print(json.dumps(result, indent=2) if args.json else interaction_report.comparison_text(result))
    except (OSError, ValueError, KeyError, TypeError, IndexError, OverflowError) as error:
        parser.error(f'cannot compare interaction reports: {error}')
    return 0


def measure(session, built, args):
    vm = session.guest
    session.evidence.echo = False
    try:
        desktop_check.unlock_desktop(session)
        desktop_check.check_programs(session, built, ('crowbaros-editor', 'crowbaros-shell', 'crowbar-compositor'),
                                     'Editor, shell and Fulcrum match the build')
        quiet.wait_until_quiet(args.wait_quiet)
        with quiet.Watch() as watch:
            trace = interactions.run(session, args.runs)
    finally:
        session.evidence.echo = True
    workload = {'scenario': 'editor-v1', 'runs': args.runs, 'steps': interactions.WHEEL_STEPS,
                'wheel_hz': interactions.WHEEL_HZ, 'display': [1280, 960],
                'note_sha256': hashlib.sha256(interactions.NOTE.encode()).hexdigest()}
    report = {'revision': vm.revision, 'dirty': vm.dirty, 'target': 'vm',
              'build': 'fresh' if args.build else 'reused', 'workload': workload, 'trace': trace,
              'host_pressure': watch.summary()}
    report['metrics'] = interaction_report.summarize(report)
    path = session.work / 'interaction-timing.json'
    path.write_text(json.dumps(report, indent=2) + '\n', encoding='utf-8')
    session.log(interaction_report.summary_text(report))
    session.log(f'Wrote {path}')
    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_bytes(path.read_bytes())
        session.log(f'Wrote {args.output}')


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    if argv and argv[0] == 'compare':
        return compare(argv[1:])
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    guest.add_arguments(parser)
    quiet.add_argument(parser)
    parser.add_argument('--runs', type=int, default=8, choices=range(1, 11),
                        help='keys, Preview clicks and scroll bursts per guest (default: 8)')
    parser.add_argument('--output', type=Path, help='also copy the report to this path')
    args = parser.parse_args(argv)
    return desktop_check.run_guest(args.build, lambda session, built: measure(session, built, args))


if __name__ == '__main__':
    raise SystemExit(main())
