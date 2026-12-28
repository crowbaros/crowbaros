from scenarios import drawer, goal_integration, side


START = 'The ferry leaves at noon.\nBring a coat.\nMeet at the pier.\nBring a map.\nBuy a ticket.\n'
ANOTHER = START.replace('noon', 'ten').replace('pier', 'gate')
MINE = START.replace('Buy a ticket.', 'Buy a ticket online.')
BOTH = MINE.replace('noon', 'nine').replace('pier', 'gate')
LATER = 'Ask for a window seat.'
DRAFT = 'Other plans'
CHECK = dict(id='chapter', name='Check the chapter',
             command="grep -Fqx 'The ferry leaves at nine.' chapter.txt && grep -Fqx 'Meet at the gate.' chapter.txt "
                     "&& grep -Fqx 'Buy a ticket online.' chapter.txt")


def selection(changes, repair, plan):
    wanted = {(repair, 1), (plan, 3)}
    rows = [(c['copy'], c.get('line')) for c in changes if c['path'] == 'chapter.txt' and not c.get('blocked')]
    if len(changes) != 3 or set(rows) != wanted | {(plan, 1)}:
        raise AssertionError('Expected two ferry times and one meeting place')
    return [row in wanted for row in rows]


def combined(receipt, project, guide, first, second):
    return (receipt['state'] == 'applied' and receipt['project'] == project
            and receipt['destination']['path'] == guide and receipt['written'] == ['chapter.txt']
            and not receipt['left'] and {s['copy'] for s in receipt['sources']} == {first, second}
            and len(receipt['selected']) == 2
            and {(c['copy'], c['path'], c['line']) for c in receipt['selected']}
            == {(first, 'chapter.txt', 1), (second, 'chapter.txt', 3)})


def run(stub, work, project, guide, repair, plan, files):
    session = stub.session
    first, second = (task['copy']['copy_id'] for task in (repair, plan))
    folders = [task['copy']['copy_path'] for task in (repair, plan)]
    review = 'review-group-copies:' + repair['group']
    original = files(stub, guide)

    def edit(folder, text):
        session.python(f"from pathlib import Path\nPath({folder!r}, 'chapter.txt').write_text({text!r})", stub.person)

    def has_chapter(text):
        check = f"from pathlib import Path\nprint(Path({guide!r}, 'chapter.txt').read_text() == {text!r})"
        now = files(stub, guide)
        return (session.python(check, stub.person).strip() == 'True'
                and now == dict(original, **{'chapter.txt': now['chapter.txt']}))

    def action(kind, **fields):
        reply = side.person(stub, op='integrate-copies', project=project, action=dict(type=kind, **fields))
        if reply.get('reply') != 'copy-integration':
            raise AssertionError(reply.get('message', 'No copy result'))
        return reply

    def wait(name):
        session.wait('the drawer shows ' + name, lambda: name in side.controls(session.agent_view()))

    def click(name):
        stub.click_control(name, click=session.click)

    def primary(name, frame):
        wait(name)
        session.key('shift', 'tab')
        drawer.frame(session, frame, dialog_control=name)
        session.key('ret')

    def close():
        session.key('esc')
        session.wait('Escape restores the parent with its draft',
                     lambda: (v := session.agent_view()) and review in side.controls(v)
                     and 'work-folder-close' not in side.controls(v) and v['draft'] == DRAFT)

    edit(folders[1], ANOTHER)
    edit(guide, MINE)
    saved_copies = [files(stub, folder) for folder in folders]
    updated = side.person(stub, op='update-project', project=project, scripts=[CHECK])
    session.check('Lever saves a separate check for the combined chapter', updated['reply'] == 'project-updated')
    listed = side.person(stub, op='review-copies', type='group', group=repair['group'])
    copies = [row['copy']['id'] for row in listed['copies']]
    shown = action('compare', copies=copies)
    choose = selection(shown['changes'], first, second)
    compared = stub.crowbar_agent('integrate ' + ' '.join([project, *copies]))
    session.check('the terminal offers the same three edits as the drawer',
                  all(c['id'] in compared for c in shown['changes']))
    session.check('the assignment identifies the goal and the passing copy check leaves the project unverified',
                  shown['goal']['goal'] == work['goal'] and shown['goal']['revision'] == work['expected_revision']
                  and 'Proposed in copies' in compared and 'Verified in project' not in compared)
    session.type(DRAFT)
    session.wait('the draft is in the message box', lambda: session.agent_view()['draft'] == DRAFT)

    def preview(capture=False):
        if capture:
            click(review)
        else:
            session.key('ctrl', 'shift', 'g')
            wait('goal-copies')
            session.key('p')
            for copy in copies:
                click('compare-copy:' + copy)
        click('compare-copies')
        wait('keep-change:' + shown['changes'][0]['id'])
        for keep in choose:
            session.key('tab')
            if keep:
                session.key('ret')
                wait('preview-selection')
        if capture:
            drawer.frame(session, 'copies-04a-0-choose', dialog_control='preview-selection')
        click('preview-selection')
        wait('apply-selection')

    preview(capture=True)
    drawer.frame(session, 'copies-04a-1-preview', dialog_control='apply-selection')
    close()
    session.check('cancelling keeps both copies and the intervening edit with no recovery point',
                  has_chapter(MINE) and [files(stub, folder) for folder in folders] == saved_copies
                  and not action('history')['receipts'])
    drawer.frame(session, 'copies-04a-2-cancel', min_canvas=0.20)
    proposed = stub.crowbar_agent('integrate ' + ' '.join([project, *copies, '--for-goal', work['goal'], '--expect', '1']))
    session.check('the goal offers both copies as proposals and keeps the stopping point',
                  'Proposed in copies' in proposed and 'Wait before publishing' in proposed
                  and all(c['id'] in proposed for c in shown['changes']) and has_chapter(MINE))
    preview()
    primary('apply-selection', 'copies-04a-3-apply')
    saved = session.wait('the chosen chapter is in the project',
                         lambda: (rows := action('history')['receipts']) and rows[0]['state'] == 'applied' and rows[0])
    point = saved['point']
    session.check('the selected ferry time and meeting place are applied before the project is checked',
                  combined(saved, project, guide, first, second) and has_chapter(BOTH) and not saved.get('check')
                  and saved['goal']['goal'] == work['goal'] and saved['goal']['revision'] == 1)
    applied = stub.crowbar_agent(f'project {project} --status')
    session.check('the copy check never verifies the combined chapter',
                  point in applied and 'Applied · no project check' in applied and 'Verified in project' not in applied)
    primary('integration:' + point, 'copies-04a-4-saved')
    wait('recover-selection')
    session.key('tab')
    drawer.frame(session, 'copies-04a-5-check', dialog_control='check-integration:chapter')
    session.key('ret')
    session.wait('the named check passes in the original',
                 lambda: ((action('history')['receipts'][0].get('check') or {}).get('status') == 'succeeded'))
    wait('recover-selection')
    checked = action('review', point=point)
    session.check('the check matches the selected version and the saved command',
                  goal_integration.verified(checked, work, point, guide, CHECK['id']))
    drawer.frame(session, 'copies-04a-6-passed', dialog_control='recover-selection')
    terminal = stub.crowbar_agent(f'integration {project} {point}')
    session.check('the terminal can reopen the same saved check',
                  point in terminal and 'Verified in project' in terminal and checked['receipt']['check']['run'] in terminal)
    session.key('esc')
    wait('goal-review-result')
    drawer.frame(session, 'copies-04a-6-goal', dialog_control='goal-review-result')
    close()
    edit(guide, BOTH + LATER + '\n')
    after = action('review', point=point)
    session.check('the earlier check stays on record and no longer covers the changed chapter',
                  not after['current'] and not after['check_current'] and not after['verified']
                  and after['receipt']['check']['status'] == 'succeeded'
                  and 'destination changed' in stub.crowbar_agent(f'project {project} --status'))
    click(review)
    click('saved-results')
    click('integration:' + point)
    primary('recover-selection', 'copies-04a-7-recover')
    session.wait('the recovery is on record', lambda: action('history')['receipts'][0]['state'] == 'recovered')
    wait('manage-copies')
    drawer.frame(session, 'copies-04a-8-recovered', dialog_control='manage-copies')
    close()
    session.check('recovery removes only the selection and keeps both later edits, the index and the two copies',
                  has_chapter(MINE + LATER + '\n') and [files(stub, folder) for folder in folders] == saved_copies)
    stub.empty_the_box()
    return files(stub, guide), point
