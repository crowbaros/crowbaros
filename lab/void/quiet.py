"""Coarse CPU, memory and I/O pressure on this host around a timing run."""
import argparse
import math
from pathlib import Path
import sys
import threading
import time

THRESHOLDS = {'cpu': 10, 'memory': 1, 'io': 10}
STATES = ('quiet', 'busy', 'unknown')
WINDOW_SECONDS = 2
WATCH_SECONDS = 1


def stalled(text):
    """Return the cumulative microseconds on the "some" line, or None."""
    for line in text.splitlines():
        kind, *fields = line.split() or ['']
        if kind == 'some':
            total = dict(field.partition('=')[::2] for field in fields).get('total', '')
            return int(total) if total.isascii() and total.isdigit() else None
    return None


def read(proc=Path('/proc')):
    """Return cumulative stalled microseconds per resource, None where unavailable."""
    totals = {}
    for name in THRESHOLDS:
        try:
            totals[name] = stalled((proc / 'pressure' / name).read_text(encoding='ascii'))
        except (OSError, ValueError):
            totals[name] = None
    return totals


def unavailable():
    """Return the reading for a machine whose pressure this host cannot see."""
    return dict.fromkeys(THRESHOLDS)


def percentages(before, after, seconds):
    """Return the whole percent of the time each resource stalled work, or None."""
    result = unavailable()
    for name in THRESHOLDS:
        old, new = before[name], after[name]
        if seconds > 0 and old is not None and new is not None and new >= old:
            result[name] = min(100, round((new - old) / (seconds * 10_000)))
    return result


def classify(percent):
    """Return busy, quiet or unknown. Quiet needs a reading for every resource."""
    if any(percent[name] is not None and percent[name] > limit for name, limit in THRESHOLDS.items()):
        return 'busy'
    return 'unknown' if None in percent.values() else 'quiet'


def figures(percent):
    values = ((name, percent.get(name)) for name in THRESHOLDS)
    return ', '.join(f'{name} {value}%' if type(value) is int else f'{name} unknown' for name, value in values)


def warn(message):
    print(f'Warning: {message}', file=sys.stderr, flush=True)


def wait_until_quiet(limit=0, *, clock=time.monotonic, sleep=time.sleep, read=read):
    """Wait up to limit seconds for a quiet host, then warn and go on.

    At least one sample is taken. Unknown pressure ends the wait at once.
    """
    deadline = clock() + limit
    while True:
        started, before = clock(), read()
        if before == unavailable():
            warn('host pressure is unknown. Timings cannot be checked for noise.')
            return 'unknown'
        sleep(WINDOW_SECONDS)
        percent = percentages(before, read(), clock() - started)
        state = classify(percent)
        if state == 'quiet':
            return state
        if state == 'unknown' or clock() + WINDOW_SECONDS > deadline:
            warn(f'host pressure is {state} ({figures(percent)}). Timings may be noisy.')
            return state


class Watch:
    """Record host pressure while the body of a with statement runs."""

    def __init__(self, *, clock=time.monotonic, read=read, interval=WATCH_SECONDS):
        self.clock, self.read, self.interval = clock, read, interval
        self.stop = threading.Event()
        self.thread = threading.Thread(target=self.run, daemon=True)
        self.samples = []

    def __enter__(self):
        self.sample()
        self.thread.start()
        return self

    def __exit__(self, *error):
        self.stop.set()
        self.thread.join()
        self.sample()

    def run(self):
        while not self.stop.wait(self.interval):
            self.sample()

    def sample(self):
        self.samples.append((self.clock(), self.read()))

    def peak(self):
        spans = [(end - start, percentages(before, after, end - start))
                 for (start, before), (end, after) in zip(self.samples, self.samples[1:])]
        if len(spans) > 1 and spans[-1][0] < self.interval / 2:
            spans.pop()
        return {name: max((row[name] for _, row in spans if row[name] is not None), default=None)
                for name in THRESHOLDS}

    def summary(self):
        """Return the state and percentages over the window, with the worst sample."""
        (start, before), (end, after) = self.samples[0], self.samples[-1]
        percent = percentages(before, after, end - start)
        return {'state': classify(percent), **percent, 'peak': self.peak()}


def seconds(text):
    value = float(text)
    if not math.isfinite(value) or value < 0:
        raise argparse.ArgumentTypeError('expected zero or more seconds')
    return value


def add_argument(parser):
    """Add --wait-quiet to a timing command."""
    parser.add_argument('--wait-quiet', type=seconds, default=0, metavar='SECONDS',
                        help='wait up to this long for a quiet host before timing, then go on (default: 0, only warn)')


def recorded(report):
    """Return a report's pressure summary, or an unknown one if it has none."""
    summary = report.get('host_pressure')
    if isinstance(summary, dict) and summary.get('state') in STATES:
        return summary
    return {'state': 'unknown', **unavailable(), 'peak': unavailable()}


def describe(summary):
    """Return one line with the state, the percentages and the worst sample."""
    peak = summary.get('peak')
    return f"{summary['state']} ({figures(summary)}; peak {figures(peak if isinstance(peak, dict) else {})})"


def compare(before, after, repeat=None):
    """Return each side's pressure and why any side makes the comparison noisy."""
    sides = {'before': before, 'after': after} | ({'repeat': repeat} if repeat is not None else {})
    pressure = {side: recorded(report) for side, report in sides.items()}
    noisy = {side: summary['state'] if 'host_pressure' in sides[side] else 'not recorded'
             for side, summary in pressure.items() if summary['state'] != 'quiet'}
    return {'host_pressure': pressure, 'noisy': noisy}


def comparison_lines(result):
    """Return the text lines for a comparison's host pressure and noise flag."""
    lines = [f'Host pressure {side}: {describe(summary)}' for side, summary in result['host_pressure'].items()]
    if result['noisy']:
        reasons = ', '.join(f'{side} {reason}' for side, reason in result['noisy'].items())
        lines.append(f'Noisy comparison (host pressure: {reasons}). All samples are kept. '
                     'Repeat on a quiet host before claiming a change.')
    return lines
