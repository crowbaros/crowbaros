"""Report the scheduled harness tests on one issue.

Usage: harness_issue.py RESULTS RUN

RESULTS holds a folder `harness-NAME` with `result.json` from each job, and
RUN is the address of the run. The open issue this script made is found by
the mark its body starts with. It is made when something fails and updated
while something does. A comment is added only when what fails has changed, or
once when nothing does. A person closes it. Everything in a result may have
been written by a downloaded program, so it is only ever shown as text.
"""
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import unicodedata

MARK = '<!-- harness-releases -->'
FAILING = re.compile(r'<!-- failing: (\w+) -->')
AUTHOR = 'github-actions[bot]'
NAMES = {'codex': 'Codex', 'opencode': 'OpenCode', 'claude': 'Claude Code', 'antigravity': 'Antigravity'}
TITLE = 'Lever · The latest release of a harness fails its scheduled test'
GUIDE = 'docs/development/lever-harness-releases.md'
MOST_FAILURES = 40
MOST_DETAILS = 10
MOST_DETAIL = 800


def words(text, most):
    """One line of plain words, to show as code so that GitHub acts on none."""
    return ' '.join(re.sub(r'[^\w .,()’-]', ' ', str(text)).split())[:most].strip() or 'Unnamed'


def fenced(text):
    """A block of text that cannot end its own fence."""
    kept = ''.join(char for char in str(text).replace('`', "'")
                   if char in '\n\t' or not unicodedata.category(char).startswith('C'))
    kept = kept.strip()
    return f'```text\n{kept if len(kept) <= MOST_DETAIL else kept[:MOST_DETAIL] + "…"}\n```'


def version(text):
    return text if isinstance(text, str) and re.fullmatch(r'\d[\w.-]{0,40}', text, re.ASCII) else 'of unknown version'


def read(folder, harness):
    """The release a job tested, the last one tested, and what failed. What a
    comparison found comes first, because it names the cause."""
    path = folder / f'harness-{harness}' / 'result.json'
    try:
        if path.stat().st_size > 1024 * 1024:
            raise ValueError
        result = json.loads(path.read_text())
        failures = [(words(failure['ability'], 100), failure['detail'], list(map(str, failure.get('changes', []))))
                    for failure in result['failures']]
        return (version(result['version']), version(result['tested']),
                sorted(failures, key=lambda failure: not failure[2]))
    except (OSError, ValueError, LookupError, TypeError, AttributeError):
        return version(''), version(''), [('Finishing the test', 'The job ended before it gave a result.', [])]


def failing(results):
    """What fails, whichever release it fails on. What a failed test said
    differs from run to run, so only what a comparison found is part of it."""
    found = sorted((harness, ability, changes) for harness, (_, _, failures) in results.items()
                   for ability, _, changes in failures)
    return hashlib.sha256(json.dumps(found).encode()).hexdigest()[:16] if found else 'nothing'


def sections(results, details):
    for harness, (latest, tested, failures) in results.items():
        if not failures:
            continue
        yield f'### {NAMES[harness]} {latest}\n\nThe last tested release is {tested}.\n'
        for place, (ability, detail, changes) in enumerate(failures[:MOST_FAILURES]):
            shown = place < MOST_DETAILS and (details or changes)
            yield f'- `{ability}`' + (f'\n\n{fenced(detail)}\n' if shown else '')
        if len(failures) > MOST_FAILURES:
            yield f'- {len(failures) - MOST_FAILURES} more in the run.'


def report(results, run, repository):
    return '\n'.join([
        MARK, f'<!-- failing: {failing(results)} -->',
        f'Lever was tested with the latest release of each harness, with no account. [The last run]({run}) failed:\n',
        *sections(results, True),
        f'\n[What to do](https://github.com/{repository}/blob/main/{GUIDE}) says how to look into a failure and how '
        'to accept a release. This issue is updated while a test fails. It does not close itself.'])


def github(method, path, body=None):
    command = ['gh', 'api', '--method', method, path]
    if method == 'GET':
        command += ['--paginate', '--slurp']
    else:
        command += ['--input', '-']
    done = subprocess.run(command, input=json.dumps(body) if body else None, text=True, stdout=subprocess.PIPE,
                          check=True)
    return json.loads(done.stdout)


def find(repository):
    pages = github('GET', f'repos/{repository}/issues?creator=github-actions%5Bbot%5D&state=open&per_page=100')
    ours = [issue for page in pages for issue in page
            if issue['user']['login'] == AUTHOR and (issue['body'] or '').startswith(MARK)
            and 'pull_request' not in issue]
    return min(ours, key=lambda issue: issue['number'], default=None)


def main():
    folder, run = Path(sys.argv[1]), sys.argv[2]
    repository = os.environ['GITHUB_REPOSITORY']
    results = {harness: read(folder, harness) for harness in NAMES}
    now = failing(results)
    issue = find(repository)
    body = report(results, run, repository)
    if issue is None:
        if now != 'nothing':
            github('POST', f'repos/{repository}/issues', {'title': TITLE, 'body': body})
        return
    path = f'repos/{repository}/issues/{issue["number"]}'
    before = FAILING.search(issue['body'])
    if now == 'nothing':
        if before and before[1] == now:
            return
        body = FAILING.sub(f'<!-- failing: {now} -->', issue['body'], count=1)
        comment = f'Every test passed in [the last run]({run}). Close this issue if nothing is left to do.'
    else:
        comment = '\n'.join([f'What fails has changed. [The last run]({run}) failed:\n', *sections(results, False)])
    if not before or before[1] != now:
        github('POST', f'{path}/comments', {'body': comment})
    github('PATCH', path, {'body': body})


if __name__ == '__main__':
    main()
