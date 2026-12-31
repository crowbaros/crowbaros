import guest
from desktop_session import AGENT_SUMMON, drawer_reached_lever_idle, frames_differ
from scenarios import drawer, lever_settings, side
from scenarios.agent_threads import StubModelSession


SPARE = 'spare/spare-1'
STUB = 'stub/stub-1'


def run(session):
    with StubModelSession(session, seed_clipboard=False) as stub:
        session.key('meta_l', 'ret')
        session.wait('foot opens behind the drawer', lambda: session.snapshot()['active'].get('class') == 'foot')
        session.key(*AGENT_SUMMON)
        session.wait('the drawer reaches idle Lever', lambda: drawer_reached_lever_idle(session.agent_view()))
        stub.write_opencode_cfg(include_spare=False, allow_spare=True)
        stub.refresh_lever_models()
        session.wait('only Stub One is available at home',
                     lambda: (v := session.agent_view()) and stub.control(v, 'send')
                     and [m['id'] for m in v['state']['models']] == [STUB])
        folders = [stub.tmp + '/first/Books', stub.tmp + '/second/Books']
        session.python(f"""
import subprocess
for folder in {folders!r}:
    subprocess.run(['git', 'init', '-q', folder], check=True)
""", stub.person)
        for folder in folders:
            result = stub.lever_surface({'op': 'open-project', 'path': folder})
            session.check('Lever opens an empty project', result.get('reply') == 'project-saved')
        pair = session.wait('both Books projects appear',
                            lambda: (p := session.agent_view().get('projects', [])) and len(p) == 2
                            and {i['primary'] for i in p} == set(folders) and all(i['name'] == 'Books' for i in p) and p)
        other, chosen = pair
        stub.write_opencode_cfg(include_spare=True, folder=chosen['primary'])
        configure(stub, chosen, other)
        exercise(stub, chosen, other)


def photograph(session, name, *, settings=False):
    previous = None

    def settled():
        nonlocal previous
        x, width = (310, 800) if settings else (855, 420)
        frame = session.region('project-preferences-' + name, x, 116, width, 700)
        ready = previous is not None and not frames_differ([previous], [frame])
        previous = frame
        return ready

    session.wait(f'{name} has settled', settled, timeout=15)


def configure(stub, chosen, other):
    session = stub.session

    def query(op, **args):
        return session.ask_framed(f'/run/user/{guest.void_base.PERSON_UID}/crowbar-lever/person',
                                  dict(op=op, instance='opencode', cwd=chosen['primary'], **args),
                                  user=stub.person, timeout=60)

    models = [model['id'] for model in query('models')['models']]
    levels = [effort['id'] for effort in query('efforts', model=SPARE)['efforts']]
    session.check('the folder offers Spare One with High effort', set(models) == {STUB, SPARE} and 'high' in levels)
    session.key('ctrl', 'l')
    session.wait('the second project has a menu', lambda: stub.control(session.agent_view(), 'project-options:' + chosen['id']))
    session.key('down')
    session.key('down')
    session.key('shift', 'f10')

    def project_menu():
        menu = {item for item in side.controls(session.agent_view()) if item.startswith('thread-menu:')}
        return menu if 'thread-menu:project-settings' in menu else None

    menu = session.wait('Shift+F10 offers Project settings', project_menu)
    for _ in range(len(menu) - 1):
        session.key('down')
    photograph(session, '01-menu')
    session.key('ret')
    session.wait('Lever Settings gets the keyboard', lambda: session.snapshot()['active'].get('class') == lever_settings.APP_ID)
    photograph(session, '02-inherited', settings=True)

    expected = {}

    def choose(field, value, options, stage):
        session.key('ret')
        photograph(session, stage, settings=True)
        for _ in range(1 if value is None else options.index(value) + 2):
            session.key('tab')
        session.key('ret')
        if value is None:
            expected.pop(field)
        else:
            expected[field] = value
        session.wait(f'only the second project saves {field}',
                     lambda: saved_together(session.agent_view(), chosen, other, expected))

    session.key('tab')
    session.key('tab')
    choose('instance', 'opencode', ['opencode'], '03-harness')
    session.key('tab')
    choose('model', SPARE, models, '04-model')
    session.key('tab')
    choose('effort', 'high', levels, '05-effort')
    session.key('tab')
    choose('mode', 'ask-first', ['ask-first'], '06-mode')
    choose('mode', None, [], '07-reset')
    photograph(session, '08-saved', settings=True)

    def overrides():
        budgets = side.person(stub, op='instances').get('delegation', {}).get('resources', {})
        return {key: spec['projects'] for key, spec in budgets.items() if 'projects' in spec}

    chosen_limits = {}

    def check_limits(label):
        session.check(label, session.wait(label, lambda: overrides() == chosen_limits))

    session.key('tab')
    for resource, maximum, stage in [('cpu_percent', 25, '08a-cpu'), ('memory_mib', 256, '08b-memory')]:
        session.key('tab')
        session.key('ret')
        photograph(session, stage, settings=True)
        for _ in range(3):
            session.key('tab')
        session.key('ret')
        chosen_limits[resource] = {chosen['id']: {'maximum': maximum}}
        choice = f'{maximum}% CPU' if resource == 'cpu_percent' else f'{maximum} MiB of memory'
        check_limits('only the selected project saves ' + choice)
    session.key('ret')
    session.key('tab')
    session.key('ret')
    del chosen_limits['memory_mib']
    check_limits('resetting memory preserves the CPU override')
    photograph(session, '08c-override', settings=True)
    session.key('shift', 'tab')
    session.key('ret')
    session.key('tab')
    session.key('ret')
    del chosen_limits['cpu_percent']
    check_limits('both project limits inherit again')
    session.check('inspecting, saving and resetting made no Model request', not stub.stub_requests())
    session.key('esc')
    session.wait('Escape closes Lever Settings',
                 lambda: not any(c.get('class') == lever_settings.APP_ID for c in session.snapshot()['clients']))
    session.key(*AGENT_SUMMON)
    session.wait('the drawer takes the keyboard back on the list',
                 lambda: session.agent_view()['state']['list_view'] and not session.snapshot()['active'].get('address'))
    session.key('ctrl', 'shift', 'n')
    session.wait('the same heading starts the new draft',
                 lambda: session.agent_view()['state'].get('cwd') == chosen['primary'])


def saved_together(view, chosen, other, expected):
    rows = {p['id']: p for p in view.get('projects', [])}
    return (rows.get(other['id']) == other and chosen['id'] in rows
            and rows[chosen['id']]['primary'] == chosen['primary'] and rows[chosen['id']].get('start', {}) == expected)


def exercise(stub, chosen, other):
    session = stub.session

    def click(control):
        stub.click_control(control, click=session.click)

    def send(message, model):
        session.key('ret')
        view = session.wait('a fresh thread answers from the chosen project',
                            lambda: (v := session.agent_view()) and v['state'].get('thread') and not v['draft']
                            and answered(v['state'], chosen, message, model) and v, timeout=45)
        return view['state']['thread']

    def retarget(project, models):
        session.key('ctrl', 'shift', 'p')
        click('destination:' + project['id'])
        session.wait('the destination changes with the text intact',
                     lambda: (v := session.agent_view()) and v['state'].get('cwd') == project['primary']
                     and v['draft'] == second and not v['state'].get('thread')
                     and {m['id'] for m in v['state']['models']} == models, timeout=45)

    first = 'read the first chapter'
    second = 'review the next chapter'
    click('picker')
    session.wait('the picker links to Project settings', lambda: stub.control(session.agent_view(), 'picker-settings'))
    photograph(session, '09-sources')
    session.key('esc')
    session.type(first)
    session.wait('the draft has no explicit Model', lambda: (v := session.agent_view()) and v['draft'] == first
                 and not v['state'].get('pending_model') and not v['state'].get('pending_effort'))
    original = send(first, SPARE)
    session.check('the first message reached Spare One with High effort',
                  any(first in r['prompt'] and r['model'] == 'spare-1' and r.get('effort') == 'high'
                      for r in drawer.first_messages(stub.stub_requests())))
    photograph(session, '10-first')
    session.key('ctrl', 'shift', 'n')
    session.wait('another empty draft opens in the project',
                 lambda: (s := session.agent_view()['state']) and s.get('cwd') == chosen['primary'] and not s.get('thread'))
    session.type('/model spare')
    session.wait('only Spare One matches', lambda: stub.listed(session.agent_view()).get('items') == ['choice:' + SPARE])
    session.key('ret')
    session.wait('the explicit Model offers effort levels',
                 lambda: (v := session.agent_view()) and v['draft'] == '/effort ' and v['state']['pending_model'] == SPARE)
    session.type('high')
    session.wait('High is the explicit effort', lambda: stub.listed(session.agent_view()).get('items') == ['choice:high'])
    session.key('ret')
    session.wait('the draft is ready for text', lambda: (v := session.agent_view()) and not v['draft']
                 and v['state'].get('pending_effort') == 'high')
    session.type(second)
    retarget(other, {STUB})
    session.key('ret')
    session.wait('the drawer names the unavailable Model inline',
                 lambda: SPARE in (session.agent_view()['state'].get('error') or ''))
    session.check('the refusal kept the draft and made no second turn',
                  session.agent_view()['draft'] == second and not session.agent_view()['state'].get('thread')
                  and not any(second in r['prompt'] for r in drawer.first_messages(stub.stub_requests())))
    photograph(session, '11-refused')
    click('picker')
    click('picker-model:' + STUB)
    session.wait('Stub One is an explicit choice', lambda: session.agent_view()['state'].get('pending_model') == STUB)
    if stub.control(session.agent_view(), 'picker-settings'):
        session.key('esc')
    retarget(chosen, {SPARE, STUB})
    photograph(session, '12-retargeted')
    next_thread = send(second, STUB)
    session.check('the explicit choice won and each first message reached the stub once',
                  next_thread != original and drawer.separate_starts(stub.stub_requests(), [first, second])
                  and any(second in r['prompt'] and r['model'] == 'stub-1' for r in drawer.first_messages(stub.stub_requests())))
    session.key('ctrl', 'l')
    drawer.expand_project(stub, chosen['id'])
    click('thread:' + original)
    session.wait('the existing thread kept its own choices',
                 lambda: (s := session.agent_view()['state']) and s.get('thread') == original
                 and answered(s, chosen, first, SPARE) and s.get('effort') == 'high')
    photograph(session, '13-original')


def answered(state, project, message, model):
    turns = state.get('turns', [])
    return (len(turns) == 1 and turns[0]['message'] == message and turns[0]['state']['kind'] == 'done'
            and state.get('cwd') == project['primary'] and state.get('model') == model and state.get('mode') == 'full-access'
            and any(t['thread'] == state.get('thread') and t.get('project') == project['id'] for t in state['threads']))
