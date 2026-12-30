import json
import shlex
import time

from scenarios import delegate_copies, drafts, drawer, side


ORIGINAL = 'The ferry leaves at dawn.\nBoard at the pier.\nBring a map.\n'
LATER = 'The ferry leaves at noon.\nBoard at the pier.\nBring my notes.\n'
UNDONE = LATER.replace('noon', 'dawn')


def run(session):
    with side.scripted_codex(session) as stub:
        side.fixture_file(stub, 'review-edits', '')
        guide = stub.tmp + '/Guide'
        session.python(f"""
from pathlib import Path
guide = Path({guide!r})
guide.mkdir()
(guide / 'chapter.txt').write_text({ORIGINAL!r})
(guide / 'key.txt').write_text('West\\n')
""", stub.person)
        project = side.person(stub, op='open-project', path=guide)
        session.check('Lever opens the guide', project['reply'] == 'project-saved')
        drafts.open_drawer(session)
        parent = delegate_copies.open_parent(stub, guide, project['project'])
        exercise(stub, parent, guide)


def agrees(text, group, conflict):
    return (f'--group {group} --restore ' in text and 'chapter.txt  put back, keeping later edits' in text
            and ('key.txt  stays' if conflict else 'key.txt  put back') in text and 'Send proof' in text
            and 'The Agent ran 1 command or tool.' in text and 'messages already sent' in text and '--include' not in text)


def exercise(stub, parent, guide):
    session = stub.session
    assignments = [delegate_copies.assignment(title, title, workspace={'type': 'root'})
                   for title in ('Update the crossing', 'Correct the key')]
    receipt = side.person(stub, op='delegate', thread=parent, turn=1, key='edit-guide', purpose='Edit the guide',
                          report='group', assignments=assignments)
    session.check('Lever gives both tasks to children of this turn',
                  receipt.get('reply') == 'delegated' and len(receipt.get('tasks', [])) == 2
                  and all(task.get('child') for task in receipt['tasks']))
    group = receipt['group']
    session.wait('both tasks finish in the guide',
                 lambda: [t['state'] for t in delegate_copies.tasks_of(session.agent_view())] == ['done', 'done'])

    def compared():
        review = side.person(stub, op='preview-recovery-point', thread=parent, scope={'kind': 'group', 'group': group})
        return review.get('turns') == 2 and [f['outcome'] for f in review['files']] == ['restores', 'restores']

    session.wait('both reported changes have a saved comparison before the later edit', compared)
    session.python(f"""
from pathlib import Path
guide = Path({guide!r})
(guide / 'chapter.txt').write_text({LATER!r})
(guide / 'aside.txt').write_text('Mine')
""", stub.person)

    def files():
        return json.loads(session.python(f"""
from pathlib import Path
import json
guide = Path({guide!r})
print(json.dumps({{path.name: path.read_text() for path in guide.glob('*.txt')}}))
""", stub.person))

    def terminal():
        return stub.crowbar_agent('files-before ' + shlex.quote(parent) + ' --group ' + shlex.quote(group))

    def see(control):
        return session.wait(f'the drawer shows {control}',
                            lambda: (v := session.agent_view()) and side.visible(v, parent)
                            and control in side.controls(v) and v)

    previous = None

    def capture(stage):
        nonlocal previous
        previous = drawer.frame(session, 'undo-' + stage, previous=previous, min_canvas=0.16)

    def select(tabs):
        for _ in range(tabs):
            session.tap('tab')
            time.sleep(0.15)
        session.tap('ret')

    def review():
        see('undo-choose')
        session.tap('ret')
        see('undo-group:' + group)
        select(3)
        see('undo-apply')

    initial = {'chapter.txt': LATER, 'key.txt': 'East\n', 'aside.txt': 'Mine'}
    session.check('the terminal reviews both tasks and names the external effect', agrees(terminal(), group, False))
    stub.click_control('change-view', click=session.click)
    see('undo-choose')
    stub.click_control('undo-choose', click=session.click)
    see('undo-group:' + group)
    capture('01-choices')
    select(3)
    see('undo-apply')
    capture('02-group')
    session.tap('esc')
    see('undo-choose')
    session.check('Escape cancels without writing any file', files() == initial)
    capture('03-cancel')
    review()
    session.python(f"from pathlib import Path\nPath({guide + '/key.txt'!r}).write_text('My route\\n')", stub.person)
    later = dict(initial, **{'key.txt': 'My route\n'})
    select(1)
    see('undo-stale')
    see('undo-conflict:1')
    session.check('the stale review writes nothing and the terminal agrees on the conflict',
                  files() == later and agrees(terminal(), group, True))
    capture('04-conflict')
    select(1)
    session.wait('the drawer offers to take back the undo',
                 lambda: any(key.startswith('undo-restore:') for key in side.controls(session.agent_view())))
    session.check('only the chapter goes back, keeping the later line, conflicting key and unrelated file',
                  files() == dict(later, **{'chapter.txt': UNDONE}))
    capture('05-result')
    select(1)
    review_back = see('undo-apply')
    session.check('the take-back review does not offer its own receipt again',
                  not any(key.startswith('undo-restore:') for key in side.controls(review_back)))
    capture('06-take-back')
    select(1)
    session.wait('the drawer shows the result of taking back the undo',
                 lambda: any(key.startswith('undo-restore:') for key in side.controls(session.agent_view())))
    session.check('the reviewed undo restores just the selected chapter edit', files() == later)
    capture('07-returned')
