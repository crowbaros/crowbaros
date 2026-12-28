import json
import time

from scenarios import copy_integration, drafts, drawer, goal_integration, side
from desktop_session import frames_differ

ANSWERS = ['Allow once', 'Allow in separate copies', 'Decline']
REPAIR = 'Run here: sed -i s/noon/nine/ chapter.txt; sh check'
CHECK = 'Run here: sh check'
PASSED = 'The check passes.'
FAILED = 'The check fails.'
PREPARING = 'Preparing a copy of Guide for the delegate.'
REFUSED = 'A copy could not be made. Commit 000000000000 is not in '
STOPPED = 'The work was stopped before it began. No task was given and the project was left as it is.'
MANY = 120000

GUIDE = """
from pathlib import Path
import subprocess
root = Path({root!r})
root.mkdir()
(root / 'chapter.txt').write_text('The ferry leaves at noon.\\n')
(root / 'check').write_text("grep -q 'at nine' chapter.txt && echo 'The check passes.' || echo 'The check fails.'\\n")
for args in (['init', '-q', '-b', 'main'], ['add', '.'], ['commit', '-q', '-m', 'Start the guide']):
    subprocess.run(['git', '-c', 'user.name=Sample', '-c', 'user.email=sample@example.org', *args], cwd=root, check=True)
(root / 'chapter.txt').write_text({chapter!r})
(root / 'ideas.txt').write_text('A map of the harbor\\n')
"""
DIGESTS = """
from pathlib import Path
import hashlib, json
root = Path({root!r})
digests = {{}}
for path in sorted(root.rglob('*')):
    name = path.relative_to(root)
    content = path.read_bytes() if path.is_file() else b''
    digests.setdefault(name.parts[0], hashlib.sha256()).update(str(name).encode() + b'\\0' + content + b'\\0')
print(json.dumps({{name: digest.hexdigest() for name, digest in digests.items()}}))
"""
PHOTOS = """
from pathlib import Path
folder = Path({root!r}) / 'photos'
folder.mkdir()
for n in range({many}):
    (folder / f'{{n}}.txt').write_text(f'Photo {{n}}\\n')
"""


def files(stub, folder):
    return json.loads(stub.session.python(DIGESTS.format(root=folder), stub.person))


def names_in(stub, folder):
    return stub.session.python(f"""
from pathlib import Path
folder = Path({folder!r})
print('\\n'.join(sorted(p.name for p in folder.iterdir())) if folder.is_dir() else '')
""", stub.person).split()


def repaired_alone(original, repaired, beside):
    given, corrected, other = ({name: digest for name, digest in folder.items() if name != '.git'}
                               for folder in (original, repaired, beside))
    return (other == given and corrected.keys() == given.keys()
            and [name for name in given if corrected[name] != given[name]] == ['chapter.txt'])


def assignment(purpose, brief, **options):
    return dict(side.TARGET, purpose=purpose, brief=brief, **options)


def tasks_of(view, turn=None):
    return [t for n, given in enumerate(view['state']['turns'], 1) if turn in (None, n) for t in given.get('tasks', [])]


def in_own_copies(view, parent, states):
    tasks = tasks_of(view)
    places = {(t.get('copy') or {}).get('copy_path') for t in tasks}
    if (side.visible(view, parent) and [t['state'] for t in tasks] == states and None not in places
            and len(places) == len(tasks)):
        return tasks
    return None


def told_as_its_own(task):
    changes = task.get('changes') or {}
    return changes.get('unattributed') == ['chapter.txt'] and changes.get('alone') is True


def progress(view):
    return [n['text'] for turn in view['state']['turns'] for n in turn.get('notes', []) if n.get('progress')]


def one_refused(view, parent, turn):
    tasks = tasks_of(view, turn)
    if not side.visible(view, parent) or [t['state'] for t in tasks] != ['done', 'refused']:
        return False
    beside, refused = tasks
    return (beside['excerpt'] == FAILED and not any(t.get('copy') for t in tasks) and not refused.get('child')
            and (refused.get('error') or '').startswith(REFUSED))


def stopped_before_it_began(view, parent, turn, draft):
    turns = view['state']['turns']
    return (side.visible(view, parent) and len(turns) == turn and turns[-1]['state']['kind'] == 'stopped'
            and not turns[-1].get('tasks') and view['draft'] == draft)


def reveal_copy(stub):
    """Points at the header's labels from right to left until a tooltip of five lines shows, which only the copy has."""
    session = stub.session
    end = stub.control(session.agent_view(), 'change-view')
    y = end['y'] + end['h'] / 2
    fourth_and_fifth_line = (853, int(y) + 70, 427, 40)
    session.qmp.pointer(0.2, 0.5)
    time.sleep(1)
    before = session.region('copies-pointer', *fourth_and_fifth_line)
    for x in range(int(end['x']) - 12, 870, -12):
        session.qmp.pointer(x / 1280, y / 960)
        time.sleep(0.8)
        now = session.region('copies-pointer', *fourth_and_fifth_line)
        if frames_differ([before], [now], channels=1500):
            return
    raise AssertionError('no tooltip about the copy appeared in the header')


def run(session):
    with side.scripted_codex(session) as stub:
        guide = stub.tmp + '/Guide'
        session.python(GUIDE.format(root=guide, chapter=copy_integration.START), stub.person)
        asks = side.person(stub, op='set-delegation', expected={}, delegation={'when': 'only-when-i-ask'})
        session.check('Lever asks before the Agent gives work', asks['reply'] == 'ok')
        project = side.person(stub, op='open-project', path=guide)
        session.check('Lever saves the project', project['reply'] == 'project-saved')
        drafts.open_drawer(session)
        exercise(stub, open_parent(stub, guide, project['project']), guide, project['project'])
        goal_integration.plain_folder(stub, files)


def open_parent(stub, guide, project):
    session = stub.session
    sent = side.person(stub, op='send', text='Read the chapter', cwd=guide, project=project,
                       conversation=project, draft_key='guide-review', instance='fixture')
    session.check('Lever accepts the first message', sent['reply'] == 'sent')
    parent = sent['thread']
    side.person(stub, op='instances')
    side.person(stub, op='models', instance='fixture', cwd=guide)
    if not session.agent_view()['state']['list_view']:
        session.key('ctrl', 'l')
    stub.click_control('project-heading:' + project, click=session.click)
    session.wait('the parent opens with its answer',
                 lambda: (v := session.agent_view()) and side.visible(v, parent)
                 and [t['state']['kind'] for t in v['state']['turns']] == ['done'])
    return parent


def removed_group(view, parent, expected):
    tasks = in_own_copies(view, parent, ['done'] * len(expected))
    return bool(tasks and [t['id'] for t in tasks] == expected
                and all(t['copy'].get('copy_removed') is True for t in tasks))


def remove_group(stub, parent, repair, plan, copies):
    session = stub.session
    review = 'review-group-copies:' + repair['group']
    expected = [repair['id'], plan['id']]
    saved = [side.record(stub, t['child']['thread']) for t in (repair, plan)]
    names = names_in(stub, copies)

    def click(name):
        stub.click_control(name, click=session.click)

    def ask_again():
        click(review)
        click('remove-copies')
        session.wait('Lever asks separately about the edits', lambda: 'discard-copy-work' in side.controls(session.agent_view()))

    click(review)
    session.wait('Lever offers a decision for both copies', lambda: 'remove-copies' in side.controls(session.agent_view()))
    shown = drawer.frame(session, 'copies-04a-review', min_canvas=0.02)
    click('remove-copies')
    session.wait('the second decision is ready', lambda: 'discard-copy-work' in side.controls(session.agent_view()))
    drawer.frame(session, 'copies-04b-discard', previous=shown, min_canvas=0.02)
    session.key('esc')
    session.wait('Escape leaves both tasks in view without a decision',
                 lambda: review in side.controls(session.agent_view()) and 'work-folder-close' not in side.controls(session.agent_view()))
    session.check('both copies remain, with the repair', names_in(stub, copies) == names
                  and files(stub, repair['copy']['copy_path'])['chapter.txt'] != files(stub, plan['copy']['copy_path'])['chapter.txt'])
    ask_again()
    click('discard-copy-work')
    session.wait('Lever removes both folders and marks both tasks',
                 lambda: 'manage-copies' in side.controls(session.agent_view())
                 and removed_group(session.agent_view(), parent, expected) and not names_in(stub, copies))
    click('work-folder-close')
    session.wait('the parent keeps both results without a removal action',
                 lambda: removed_group(session.agent_view(), parent, expected)
                 and not {review, 'work-folder-close'}.intersection(side.controls(session.agent_view())))
    drawer.frame(session, 'copies-04c-removed', min_canvas=0.20)
    for earlier in saved:
        thread = earlier['thread']
        kept = side.record(stub, thread)
        session.check('the child still has its answer and says the copy is gone',
                      kept.get('copy_removed') is True and kept['turns'][-1]['answer'] == earlier['turns'][-1]['answer'])
        refused = side.person(stub, op='send', thread=thread, text='Continue')
        session.check('Lever points to a new thread in the project',
                      refused['reply'] == 'error' and 'new thread in the project' in refused.get('message', ''))


def exercise(stub, parent, guide, project):
    session = stub.session
    copies = f'{stub.home}/.local/state/crowbaros/lever/copies'

    def give(key, *assignments, text='Run the council', goal=None):
        request = dict(key=key, purpose='Correct the guide', report='group', assignments=assignments)
        side.fixture_file(stub, 'council', json.dumps(request))
        side.fixture_file(stub, 'plan-' + key, json.dumps(dict(calls=[dict(name='delegate', arguments=request)], then='hold')))
        scope = {}
        if goal:
            scope = dict(conversation=project, draft_key='give-' + key, goal=goal,
                         expected_mode=side.record(stub, parent)['mode'], workspace=dict(type='root', folder=guide))
        sent = side.person(stub, op='send', text=text, thread=parent, **scope)
        session.check('Lever accepts the message', sent['reply'] == 'sent')
        ask = session.wait('the card asks about the work',
                           lambda: (v := session.agent_view()) and side.visible(v, parent) and stub.waiting_request(v))
        return sent['turn'], ask

    def latest():
        if 'newest' in side.controls(session.agent_view()):
            stub.click_control('newest', click=session.click)
            session.wait('the latest turn is in view', lambda: 'newest' not in side.controls(session.agent_view()))

    original = files(stub, guide)
    work = goal_integration.add(stub, project, parent, 'Check the combined chapter')
    turn, ask = give('repair', assignment('Correct the ferry time', REPAIR),
                     assignment('Plan the next chapter', 'part 1'), goal=work)
    session.check('the card offers copies as its second answer', [a['name'] for a in ask['answers']] == ANSWERS)
    card = drawer.frame(session, 'copies-01-card', min_canvas=0.05)
    session.key('alt', '2')
    repair, plan = session.wait('Alt+2 starts both tasks in copies of their own',
                                lambda: in_own_copies(session.agent_view(), parent, ['done', 'working']), timeout=60)
    session.check('no turn says that a copy is being made once both have begun', not progress(session.agent_view()))
    session.wait('the file its command changed is told as the work of the finished task',
                 lambda: told_as_its_own(tasks_of(session.agent_view())[0]))
    repaired = files(stub, repair['copy']['copy_path'])
    beside = files(stub, plan['copy']['copy_path'])
    session.check('the check passes in the first copy', repair['excerpt'] == PASSED)
    session.check('the repair is in the first copy alone, and the project is the same byte for byte',
                  repaired_alone(original, repaired, beside) and files(stub, guide) == original)
    listed = stub.crowbar_agent('tasks ' + parent)
    session.check('the terminal names both copies',
                  listed.count(' · own copy') == 2 and all(t['copy']['copy_path'] in listed for t in (repair, plan)))
    latest()
    rows = drawer.frame(session, 'copies-02-rows', previous=card, min_canvas=0.20)

    stub.click_control('task:' + repair['id'], click=session.click)
    child = repair['child']['thread']
    session.wait('the first task opens', lambda: side.visible(session.agent_view(), child)
                 and 'ask-promotion' in side.controls(session.agent_view()))
    header = drawer.frame(session, 'copies-03-header', previous=rows, min_canvas=0.20)
    reveal_copy(stub)
    drawer.frame(session, 'copies-04-tooltip', previous=header, min_canvas=0.20)
    session.qmp.pointer(0.2, 0.5)
    session.key('esc')
    session.wait('Escape returns to the parent', lambda: side.visible(session.agent_view(), parent))

    def returned(turn, answer):
        last = side.record(stub, parent)['turns'][-1]
        return last['turn'] == turn and last.get('origin') == 'task-result' and last['state'] == 'done' and answer in last['answer']

    side.fixture_file(stub, 'release-1', '')
    session.wait('both results return to the parent',
                 lambda: in_own_copies(session.agent_view(), parent, ['done', 'done']) and returned(turn + 1, PASSED))

    latest()
    original, point = copy_integration.run(stub, work, project, guide, repair, plan, files)
    remove_group(stub, parent, repair, plan, copies)
    kept_result = side.person(stub, op='integrate-copies', project=project, action=dict(type='review', point=point))
    session.check('the same recovered selection and its check survive removal of both copies',
                  kept_result['receipt']['state'] == 'recovered' and kept_result['receipt']['restored'] == ['chapter.txt']
                  and kept_result['receipt']['check']['status'] == 'succeeded'
                  and {source['copy'] for source in kept_result['receipt']['sources']}
                  == {task['copy']['copy_id'] for task in (repair, plan)})
    session.check('the project is unchanged after removing the copies', files(stub, guide) == original)
    briefs = side.read(stub, 'briefs')
    kept = names_in(stub, copies)
    turn, _ = give('missing', assignment('Check the project', CHECK, workspace={'type': 'root'}),
                   assignment('Check the first edition', REPAIR, workspace={'type': 'copy', 'compare_with': '0' * 40}))
    session.key('alt', '1')
    session.wait('the copy that cannot be made refuses its own task alone',
                 lambda: one_refused(session.agent_view(), parent, turn))
    session.wait('the check of the project returns', lambda: returned(turn + 1, FAILED))
    session.check('the refused task has no brief and no copy, and the project is unchanged',
                  side.read(stub, 'briefs') == briefs + CHECK + '\n'
                  and names_in(stub, copies) == kept and files(stub, guide) == original)
    briefs = side.read(stub, 'briefs')
    latest()
    before = drawer.frame(session, 'copies-05-refused', min_canvas=0.20)

    session.python(PHOTOS.format(root=guide, many=MANY), stub.person)
    larger = files(stub, guide)
    session.type(side.NOTES)
    session.wait('the draft is in the message box', lambda: session.agent_view()['draft'] == side.NOTES)
    turn, _ = give('stopped', assignment('Correct the ferry time', REPAIR, workspace={'type': 'copy'}),
                   text='Follow plan stopped')
    session.key('alt', '1')
    session.wait('the turn says that a copy is being made',
                 lambda: (v := session.agent_view()) and progress(v) == [PREPARING]
                 and 'stop' in side.controls(v))
    drawer.frame(session, 'copies-06-preparing', previous=before, min_canvas=0.20)
    session.check('the copy is still being made',
                  len(names_in(stub, copies)) == len(kept) + 1 and not tasks_of(session.agent_view(), turn))
    stub.click_control('stop', click=session.click)
    session.wait('Stop ends the turn with no task and leaves the draft',
                 lambda: (v := session.agent_view()) and stopped_before_it_began(v, parent, turn, side.NOTES)
                 and not progress(v))
    session.wait('the unfinished copy is gone', lambda: names_in(stub, copies) == kept)
    session.check('the parent hears that the work was stopped before it began', STOPPED in side.read(stub, 'said-' + parent))
    session.check('no brief was sent and the project is unchanged',
                  side.read(stub, 'briefs') == briefs and files(stub, guide) == larger)
    latest()
    drawer.frame(session, 'copies-07-stopped', min_canvas=0.20)
