"""Run every Lever test, then run the few that failed again, each on its own.

A test that passes on its own was upset by the load, not by the change, so it
does not fail the job. The job names it. Everything else that goes wrong
still fails the job: a test that fails twice, more than RETRIES failures, a
build error, or a test program that ends before it reports.
"""
import os
from pathlib import Path
import re
import subprocess
import sys

import suite_times


CARGO = ['cargo', 'test', '--locked', '--all-features', '-p', 'crowbar-lever']
RETRIES = 5
TARGET = re.compile(r'Running (?:tests/(\w+)(?:/main)?\.rs|unittests src/(lib)\.rs) \(')
STARTED = re.compile(r'(?:Running|Doc-tests) ')
FAILED = re.compile(r'test ([\w:]+) \.\.\. FAILED')


class Failures:
    """The failed tests of a run, read from what Cargo prints."""

    def __init__(self):
        self.tests = []
        self.counted = 0
        self.unfinished = 0
        self.target = None

    def read(self, lines):
        for raw in lines:
            line = suite_times.COLOR.sub('', raw.decode(errors='replace')).strip()
            if STARTED.match(line):
                self.unfinished += 1
                found = TARGET.match(line)
                self.target = None if not found else ['--lib'] if found[2] else ['--test', found[1]]
            elif failed := FAILED.fullmatch(line):
                self.tests.append((self.target, failed[1]))
            elif result := suite_times.RESULT.fullmatch(line):
                self.unfinished -= 1
                self.counted += int(result[2])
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


def main():
    failures = Failures()
    with subprocess.Popen([*CARGO, '--no-fail-fast'], stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as cargo:
        suite_times.write(suite_times.suites(failures.read(cargo.stdout)), 'Lever')
    if cargo.returncode == 0:
        return 0
    if not failures.can_run_again():
        return cargo.returncode
    print(f'\nRunning {len(failures.tests)} failed tests again, each on its own.', flush=True)
    again = [name for target, name in failures.tests if not passes_alone(target, name)]
    if again:
        print('\nFailed twice: ' + ', '.join(again))
        return cargo.returncode
    report([name for _, name in failures.tests])
    return 0


if __name__ == '__main__':
    sys.exit(main())
