"""Run this runner's share of Lever's tests, then run the few that failed again,
each on its own.

SUITE names the share, such as `Lever 2 of 3`. The test programs list their
own tests, and the runners take turns through that list. Program tests outside the
library and `tests/`, and documentation tests, run on the first runner.

A test that passes on its own was upset by the load, not by the change, so it
does not fail the job. The job names it. Everything else that goes wrong
still fails the job: a test that fails twice, more than RETRIES failures on
this runner, a build error, or a test program that ends before it reports.
"""
import os
from pathlib import Path
import re
import subprocess
import sys
import time

import suite_times


CARGO = ['cargo', 'test', '--locked', '--all-features', '-p', 'crowbar-lever']
RETRIES = 5
TARGET = re.compile(r'Running (?:tests/(\w+)(?:/main)?\.rs|unittests src/(lib)\.rs) \(')
STARTED = re.compile(r'(?:Running|Doc-tests) ')
RUNNING = re.compile(r'running \d+ tests?')
FAILED = re.compile(r'test ([\w:]+) \.\.\. FAILED')
LISTED = re.compile(r'(.+): test')
SHARE = re.compile(r'Lever (\d+) of (\d+)')


def target_of(line):
    found = TARGET.match(line)
    return None if not found else ('--lib',) if found[2] else ('--test', found[1])


def listed_tests(output):
    """Each listed test with the target that runs it, or None for the rest."""
    target = None
    tests = []
    for raw in output.splitlines():
        line = suite_times.COLOR.sub('', raw).strip()
        if STARTED.match(line):
            target = target_of(line)
        elif listed := LISTED.fullmatch(line):
            tests.append((target, listed[1]))
    return tests


def share_of(tests, share, shares):
    """Cargo's arguments for each program this runner starts, and how many tests it must run."""
    named = [test for test in tests if test[0]]
    programs = {}
    for target, name in named[share - 1::shares]:
        programs.setdefault(target, []).append(name)
    runs = [[*target, '--no-fail-fast', '--', '--exact', *names] for target, names in programs.items()]
    count = sum(map(len, programs.values()))
    if share == 1 and len(named) < len(tests):
        runs += [['--bins', '--no-fail-fast'], ['--doc', '--no-fail-fast']]
        count += len(tests) - len(named)
    return runs, count


class Failures:
    """The failed tests of a run, read from what Cargo prints. A test may start its
    own program again, and what that copy printed is shown when the test fails.
    The copy's lines do not count."""

    def __init__(self):
        self.tests = []
        self.counted = 0
        self.ran = 0
        self.unfinished = 0
        self.target = None
        self.copies = -1

    def read(self, lines):
        for raw in lines:
            line = suite_times.COLOR.sub('', raw.decode(errors='replace')).strip()
            if STARTED.match(line):
                self.unfinished += 1
                self.target = target_of(line)
                self.copies = -1
            elif RUNNING.fullmatch(line):
                self.copies += 1
            elif self.copies > 0:
                self.copies -= bool(suite_times.RESULT.fullmatch(line))
            elif failed := FAILED.fullmatch(line):
                self.tests.append((self.target, failed[1]))
            elif result := suite_times.RESULT.fullmatch(line):
                self.copies = -1
                self.unfinished -= 1
                self.counted += int(result[2])
                self.ran += sum(int(result[n]) for n in (1, 2, 3))
            yield raw

    def can_run_again(self):
        return (0 < len(self.tests) <= RETRIES and len(self.tests) == self.counted and not self.unfinished
                and all(target for target, _ in self.tests))


def passes_alone(target, name):
    command = [*CARGO, *target, '--', '--exact', name]
    result = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    sys.stdout.buffer.write(result.stdout)
    sys.stdout.buffer.flush()
    return result.returncode == 0 and b'test result: ok. 1 passed; 0 failed;' in result.stdout


def report(names):
    for name in names:
        print(f'::warning title=Flaky test::{name} failed with the others and passed on its own.')
    if destination := os.environ.get('GITHUB_STEP_SUMMARY'):
        with Path(destination).open('a') as summary:
            print('### Flaky tests\n\nThese failed with the others and passed on their own.\n', file=summary)
            for name in names:
                print(f'- `{name}`', file=summary)
            print(file=summary)


def run(commands, codes):
    for command in commands:
        with subprocess.Popen([*CARGO, *command], stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as cargo:
            yield from cargo.stdout
        codes.append(cargo.returncode)


def reminders():
    started = time.monotonic()
    command = ['--lib', '--test', 'in_process', '--no-fail-fast', '--',
               'service::reminder::tests::', 'recovery::reminder::']
    codes = []
    rows = list(suite_times.suites(run([command], codes)))
    suite_times.write(rows, 'Queued reminders')
    print(f'Queued reminders took {time.monotonic() - started:.2f}s including compilation.')
    if codes[0]:
        return codes[0]
    if len(rows) != 2 or any(int(passed) == 0 for _, _, passed, _, _ in rows):
        print('Expected both transition and service tests for queued reminders.')
        return 1
    return 0


def main():
    if sys.argv[1:] == ['--reminders']:
        return reminders()
    suite = os.environ['SUITE']
    share, shares = map(int, SHARE.fullmatch(suite).groups())
    if share == 1 and reminders():
        return 1
    listing = subprocess.run([*CARGO, '--', '--list'], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    output = listing.stdout.decode(errors='replace')
    if listing.returncode:
        print(output)
        return listing.returncode
    tests = listed_tests(output)
    commands, count = share_of(tests, share, shares)
    print(f'{suite} runs {count} of {len(tests)} tests.', flush=True)
    if not count:
        print('No tests were listed for this runner.')
        return 1
    failures = Failures()
    codes = []
    suite_times.write(suite_times.suites(failures.read(run(commands, codes))), suite)
    failed = next((code for code in codes if code), 0)
    if not failed and failures.ran != count:
        print(f'Expected {count} tests, but {failures.ran} ran.')
        return 1
    if not failed:
        return 0
    if not failures.can_run_again() or failures.ran != count:
        return failed
    print(f'\nRunning {len(failures.tests)} failed tests again, each on its own.', flush=True)
    again = [name for target, name in failures.tests if not passes_alone(target, name)]
    if again:
        print('\nFailed twice: ' + ', '.join(again))
        return failed
    report([name for _, name in failures.tests])
    return 0


if __name__ == '__main__':
    sys.exit(main())
