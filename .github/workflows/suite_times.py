import os
from pathlib import Path
import re
import sys


COLOR = re.compile(r'\x1b\[[0-9;]*[mK]')
BINARY = re.compile(
    r'Running (?:unittests (src/(?:lib|main)\.rs)|.*) \(.*?/'
    r'(?:build/([A-Za-z0-9_-]+)/[a-f0-9]+/out/)?([A-Za-z0-9_-]+)-[a-f0-9]+\)'
)
RESULT = re.compile(
    r'test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; '
    r'\d+ measured; \d+ filtered out; finished in (\d+(?:\.\d+)?)s'
)


def suites(lines):
    name = None
    for raw in lines:
        sys.stdout.buffer.write(raw)
        line = COLOR.sub('', raw.decode(errors='replace')).strip()
        if binary := BINARY.fullmatch(line):
            source, package, target = binary.groups()
            name = f'{package} / {source or target}' if package else target
        elif docs := re.fullmatch(r'Doc-tests ([A-Za-z0-9_-]+)', line):
            name = docs[1] + ' docs'
        elif name and (result := RESULT.fullmatch(line)):
            passed, failed, ignored, seconds = result.groups()
            yield name, seconds, passed, failed, ignored
            name = None


def write(suites, title):
    rows = sorted(suites, key=lambda row: float(row[1]), reverse=True)
    if rows and (destination := os.environ.get('GITHUB_STEP_SUMMARY')):
        with Path(destination).open('a') as summary:
            print(f'### {title}\n', file=summary)
            print('| Suite | Seconds | Passed | Failed | Ignored |', file=summary)
            print('| --- | ---: | ---: | ---: | ---: |', file=summary)
            for row in rows:
                print('| ' + ' | '.join(row) + ' |', file=summary)
            print(file=summary)


if __name__ == '__main__':
    write(suites(sys.stdin.buffer), sys.argv[1])
