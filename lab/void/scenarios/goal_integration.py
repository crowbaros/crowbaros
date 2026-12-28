import hashlib
import shlex

from scenarios import drawer, side


def add(stub, project, thread, text):
    key = hashlib.sha256(thread.encode()).hexdigest()[:32]
    saved = side.person(stub, op='change-goal', project=project, version=1, thread=thread, key=key,
                        change=dict(kind='add', turn=1, text=text, stop_when='Wait before publishing'))
    stub.session.check('the conversation has an open goal with a stopping point',
                       saved['reply'] == 'goal-changed' and saved['goal']['state'] == 'open')
    return dict(goal=saved['goal']['goal'], expected_revision=saved['goal']['revision'])


def verified(view, work, point, folder, script):
    receipt = view['receipt']
    goal = receipt.get('goal') or {}
    check = receipt.get('check') or {}
    return (view['current'] and view['check_current'] and view['verified']
            and receipt['point'] == point and receipt['state'] == 'applied'
            and receipt['destination']['path'] == folder and goal.get('goal') == work['goal']
            and goal.get('state') == 'open' and goal.get('current_revision') == work['expected_revision']
            and check.get('goal_revision') == work['expected_revision'] and check.get('script') == script
            and check.get('revision') == view['revision'] and check.get('status') == 'succeeded'
            and check.get('exit_code') == 0 and not check.get('changed') and bool(check.get('files')))


def plain_folder(stub, files):
    session = stub.session
    root = stub.tmp + '/Handout'
    original = 'Board at noon.\nMeet at the gate.\nShow the map.\nUse the ferry.\nPay at the pier.\n'
    mine = original.replace('the pier', 'the office')
    combined = mine.replace('noon', 'nine')
    image = b'P6\n1 1\n255\n\0\0\xff'
    session.python(f"""
from pathlib import Path
root = Path({root!r})
root.mkdir()
(root / 'chapter.txt').write_text({original!r})
(root / 'map.ppm').write_bytes(b'P6\\n1 1\\n255\\n\\0\\xff\\0')
(root / 'blue.ppm').write_bytes({image!r})
""", stub.person)
    project = side.person(stub, op='open-project', path=root)['project']
    sent = side.person(stub, op='send', project=project, conversation=project, draft_key='handout', cwd=root,
                       instance='fixture', text='Read the chapter')
    thread = sent['thread']
    session.wait('the handout conversation is idle',
                 lambda: (turns := side.record(stub, thread).get('turns')) and turns[0]['state'] == 'done')
    work = add(stub, project, thread, 'Check the chapter and map')
    scripts = [dict(id='earlier', name='Check the earlier time', command="grep -Fqx 'Board at noon.' chapter.txt"),
               dict(id='proof', name='Check the handout',
                    command="grep -Fqx 'Board at nine.' chapter.txt && grep -Fqx 'Pay at the office.' chapter.txt && cmp -s map.ppm blue.ppm")]
    revision = side.person(stub, op='update-project', project=project, scripts=scripts)['revision']
    first, second = [side.person(stub, op='create-project-copy', project=project, key=key)['copy']
                     for key in ('words', 'picture')]
    copies = [first['id'], second['id']]
    words, picture = first['working']['path'], second['working']['path']
    session.python(f"""
from pathlib import Path
(Path({words!r}) / 'chapter.txt').write_text({original.replace('noon', 'nine')!r})
(Path({words!r}) / 'map.ppm').write_bytes(b'P6\\n1 1\\n255\\n\\xff\\0\\0')
(Path({picture!r}) / 'map.ppm').write_bytes({image!r})
""", stub.person)
    kept = [files(stub, path) for path in (words, picture)]

    def act(kind, **args):
        return side.person(stub, op='integrate-copies', project=project, goal=work, action=dict(type=kind, **args))

    def terminal(*args):
        return stub.crowbar_agent(shlex.join(args))

    changes = act('compare', copies=copies)['changes']
    competing = [edit['id'] for edit in changes if edit['path'] == 'map.ppm']
    conflict = act('preview', copies=copies, selected=competing)
    session.check('competing images leave no application choice',
                  len(competing) == 2 and not conflict.get('digest') and bool(conflict['files'][0].get('conflict')))
    chosen = [edit['id'] for edit in changes if edit['path'] == 'chapter.txt' or edit['copy'] == copies[1]]
    args = ['integrate', project, *copies, '--for-goal', work['goal'], '--expect', '1',
            '--keep', chosen[0], '--keep', chosen[1]]
    old = act('preview', copies=copies, selected=chosen)
    session.python(f"from pathlib import Path\nPath({root!r}, 'chapter.txt').write_text({mine!r})", stub.person)
    before = files(stub, root)
    stale = act('apply', copies=copies, selected=chosen, preview=old['digest'])
    session.check('an intervening edit invalidates the preview without changing the folder',
                  stale['reply'] == 'error' and files(stub, root) == before)
    preview = terminal(*args)
    digest = preview.split('--apply ')[1].strip()
    applied = terminal(*args, '--apply', digest)
    history = dict(op='integrate-copies', project=project, action=dict(type='history'))
    saved, = side.person(stub, **history)['receipts']
    point = saved['point']
    matches = session.python(f"""
from pathlib import Path
folder = Path({root!r})
print((folder / 'chapter.txt').read_text() == {combined!r} and (folder / 'map.ppm').read_bytes() == {image!r})
""", stub.person)
    session.check('only the selected text and image reached the ordinary folder',
                  'Proposed in copies' in preview and 'Applied · no project check' in applied and matches.strip() == 'True'
                  and set(saved['written']) == {'chapter.txt', 'map.ppm'} and not saved.get('check'))
    failed = act('check', point=point, script='earlier', revision=revision)
    review = act('review', point=point)
    session.check('the failed project check leaves the goal open and the point available',
                  failed['status'] == 'failed' and not review['verified'] and review['current']
                  and review['receipt']['goal']['state'] == 'open' and review['recovery']['digest']
                  and 'project check failed' in terminal('project', project, '--status'))
    args = ['integration', project, point, '--for-goal', work['goal'], '--expect']
    check = ['--check', 'proof', '--revision', revision]
    proof = terminal(*args, '1', *check)
    session.check('the named check covers both files in the destination',
                  'Verified in project' in proof and verified(act('review', point=point), work, point, root, 'proof'))
    terminal('project', project, '--edit-goal', work['goal'], '--expect', '1', 'Check both files before sharing')
    work['expected_revision'] = 2
    prior = act('review', point=point)
    session.check('a new revision requires another check',
                  prior['current'] and prior['check_current'] and not prior['verified']
                  and 'Verified in project' not in terminal('project', project, '--status'))
    terminal(*args, '2', *check)
    final = act('review', point=point)
    session.check('the new check uses the same selection and keeps the failed run on record',
                  verified(final, work, point, root, 'proof') and final['receipt']['goal']['revision'] == 1
                  and final['receipt']['earlier_checks'][0]['run'] == failed['run_id']
                  and len(side.person(stub, **history)['receipts']) == 1
                  and [files(stub, path) for path in (words, picture)] == kept)
    session.key('ctrl', 'l')
    stub.click_control('project-heading:' + project, click=session.click)
    session.wait('the handout conversation opens', lambda: side.visible(session.agent_view(), thread))
    session.key('ctrl', 'shift', 'g')
    drawer.frame(session, 'copies-08-goal', dialog_control='goal-review-result')
    session.key('v')
    drawer.frame(session, 'copies-09-document-and-image', dialog_control='recover-selection')
    session.key('esc')
    drawer.frame(session, 'copies-10-return', dialog_control='goal-review-result')
    session.key('esc')
