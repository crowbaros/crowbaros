"""Match a compact notification dock overlap to fresh desktop captures."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import struct
import subprocess
import zlib

import guest
from scenarios import compact_notifications as compact


def require(condition, message):
    if not condition:
        raise ValueError(message)


def read(folder, name):
    return json.loads((folder / name).read_text())


def inspect_run(folder, case, *, failing):
    theme, scale = compact.CASES[case]
    prefix = f'notifications-{case}'
    run = read(folder, 'run.json')
    revision = run['revision']
    require(run['dirty'] is False and re.fullmatch('[0-9a-f]{40}', revision), 'need a clean build')
    log = (folder / 'desktop.log').read_text()
    marker = f'Notification profile compact at {revision} (dirty=False)'
    require(marker in log and 'NOT EVIDENCE' not in log, 'need a fresh compact run at the recorded revision')

    results = read(folder, 'results.json')
    stack = compact.clearance_check(prefix + '-stack')
    names = [row['name'] for row in results if row['passed'] is True]
    failed = [row['name'] for row in results if row['passed'] is not True]
    summary = f'RESULT: {len(names)} passed, {len(failed)} failed'
    require(summary in log and f'{"FAIL" if failing else "PASS"}: {stack}' in log, 'desktop log and checks disagree')
    require(all(type(row['passed']) is bool for row in results), 'invalid check result')
    require(compact.BUILD_CHECK in names and compact.RESTORE_CHECK in names, 'missing build or display check')
    require(failed == ([stack] if failing else []) and names.count(stack) == int(not failing),
            f'expected only the {case} stack to fail' if failing else f'need passing checks for {case}')

    baseline = compact.read_pixels(folder / f'{prefix}-before.png')
    capture = folder / f'{prefix}-stack.png'
    pixels = compact.read_pixels(capture)
    boxes = compact.card_bounds(baseline, pixels)
    matching = [row for row in results if row['name'] == stack]
    require(len(matching) == 1 and matching[0]['detail'] == str(boxes), 'stack capture and recorded bounds disagree')
    require(len(boxes) == 3 and all(compact.has_canvas(pixels, box, theme) for box in boxes),
            f'need three distinct {theme} cards')
    bottom = boxes[-1][3]
    dock = compact.dock_top(scale)
    if failing:
        require(bottom > dock, 'the captured stack does not overlap the dock')
    else:
        measurements = read(folder, 'measurements.json')
        require(measurements['built'] is True and measurements['dirty'] is False
                and measurements['revision'] == revision and measurements['profile'] == 'compact',
                'measurements belong to another run')
        selected = [row for row in measurements['cases'] if row['capture'] == prefix]
        require(len(selected) == 1, f'need exactly one measurement for {case}')
        sample = selected[0]
        require(sample['theme'] == theme and sample['percent'] == scale * 100 // 120
                and sample['size'] == list(compact.SIZE) and sample['bounds'] == [list(box) for box in boxes],
                'the recorded measurements do not match the captured stack')
        require(bottom < dock, 'the stack still touches the dock')
    return {'revision': revision, 'capture': capture.name, 'sha256': hashlib.sha256(capture.read_bytes()).hexdigest(),
            'bottom': bottom, 'dock_top': dock, 'clearance': dock - bottom}


def report(issue, case, before, after=None, head=None):
    theme, scale = compact.CASES[case]
    text = issue['title'] + '\n' + (issue['body'] or '')
    require(type(issue['number']) is int and issue['number'] > 0, 'need an issue number')
    require(re.search(r'\b640\s*[x×]\s*400\b', text, re.I) and re.search(rf'\b{scale * 100 // 120}\s*%', text),
            'the report must name this compact display and percentage')
    themes = set(re.findall(r'\b(?:light|dark)\b', text.lower()))
    require(not themes or theme in themes, 'different reported theme')
    require('notification' in text.lower() and 'dock' in text.lower(), 'need a notification dock report')
    result = {'issue': issue['number'], 'signature': f'shell/notifications/dock/640x400/{case}',
              'before': inspect_run(before, case, failing=True)}
    if after is not None:
        result['after'] = inspect_run(after, case, failing=False)
        require(result['after']['revision'] == head, 'the passing run must match the revision being reviewed')
        require(result['before']['revision'] != head, 'both runs have the same revision')
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('issue', type=Path, help='gh issue view output with number, title and body')
    parser.add_argument('--case', required=True, choices=compact.CASES, metavar='THEME-PERCENT')
    parser.add_argument('--before', type=Path, required=True, help='failing desktop run directory')
    parser.add_argument('--after', type=Path, help='passing desktop run directory at HEAD')
    args = parser.parse_args()
    try:
        head = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=guest.ROOT, text=True).strip()
        result = report(json.loads(args.issue.read_text()), args.case, args.before, args.after, head)
    except (OSError, subprocess.CalledProcessError, ValueError, TypeError, KeyError, struct.error, zlib.error) as error:
        parser.error(str(error))
    print(json.dumps(result, indent=2))


if __name__ == '__main__':
    main()
