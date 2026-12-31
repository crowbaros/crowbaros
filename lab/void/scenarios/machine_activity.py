from concurrent.futures import ThreadPoolExecutor
import shlex

from scenarios import drafts, drawer, side


DEADLINE = '2001-06-01T18:00:00Z'


def start_servers(stub):
    server = side.SCRIPT.parent / 'codex' / 'shared_server.py'
    side.fixture_file(stub, 'shared_server.py', server.read_text())
    command = dict(transport='command', program='/usr/bin/python3',
                   args=[stub.tmp + '/shared_server.py', stub.tmp + '/shared'])
    saved = side.person(stub, op='change-mcp-servers', action='save',
                        setup=dict(name='books', enabled=True, start_with_session=False, target=command))
    stub.session.check('the scripted MCP server is available', saved['reply'] == 'ok')
    probes = started_servers(stub)
    side.fixture_file(stub, 'call-shared', '')
    return probes


def started_servers(stub):
    return {int(pid) for pid in side.read(stub, 'shared.starts').splitlines()}


def server_owners(rows, started):
    servers = {}
    for thread, row in rows.items():
        workers = [p for p in row['processes'] if p['pid'] in started]
        if len(workers) != 1 or workers[0]['role'] != 'mcp-server':
            return None
        servers[thread] = workers[0]['pid']
    if len(servers) == len(started) and set(servers.values()) == started:
        return servers


def run(session):
    with side.scripted_codex(session) as stub, drafts.interruptible_surface(session):
        projects = {}
        for name in ('Atlas', 'Routes'):
            path = stub.tmp + '/' + name
            opened = side.person(stub, op='open-project', path=path, create=True)
            projects[name] = dict(project=opened['project'], cwd=path)
        atlas, routes = projects['Atlas']['project'], projects['Routes']['project']
        resources = {'cpu_percent': {'default': {'maximum': 100}, 'projects': {atlas: {'maximum': 25}}},
                     'memory_mib': {'default': {'maximum': 512}, 'projects': {routes: {'maximum': 256}}}}
        saved = side.person(stub, op='set-delegation', expected={}, delegation={'resources': resources})
        session.check('Lever saved a CPU override for Atlas and a memory override for Routes', saved['reply'] == 'ok')
        probes = start_servers(stub)
        side.person(stub, op='instances')
        side.person(stub, op='models', instance='fixture', cwd=projects['Routes']['cwd'])

        def send(name, text, title):
            options = projects[name] if name else dict(cwd='/tmp')
            sent = side.person(stub, op='send', text=text, instance='fixture', **options)
            session.check('Lever accepted the message', sent['reply'] == 'sent')
            thread = sent['thread']
            side.person(stub, op='rename', thread=thread, title=title)
            if text != 'work':
                session.wait('the scripted answer arrives',
                             lambda: (turns := side.record(stub, thread)['turns']) and turns[0]['state'] == 'done')
            return thread

        home = send(None, 'late usage', 'Check the notes')
        parent = send('Routes', 'Review the route', 'Review the route')
        task = side.delegate(stub, parent, 'route', 'wait', purpose='Compare the stops', deadline=DEADLINE)
        child = session.wait('an assigned route starts',
                             lambda: next((item['thread'] for item in snapshot(stub)['threads']
                                           if item.get('parent') == parent and item['working']), None))
        session.check('the child has its own task', not task.get('child') or task['child'] == child)
        script = 'import time\nuntil = time.process_time() + 0.6\nwhile time.process_time() < until: pass'
        atlas_thread = send('Atlas', 'Run here: python3 -c ' + shlex.quote(script), 'Build the index')
        again = side.person(stub, op='send', thread=atlas_thread, text='work')
        session.check('a second turn starts in Atlas', again['reply'] == 'sent')
        review(stub, atlas, routes, home, parent, child, atlas_thread, probes)


def snapshot(stub):
    frame = side.person(stub, op='inspect-activity', request=1, query={'action': 'read'})
    return frame['report']


def kernel_confirms(session, project, cpu, memory, throttles):
    folder = shlex.quote('/sys/fs/cgroup/crowbar-lever/threads/.projects/' + project)
    controls = session.run(f'cd {folder} && cat cpu.max memory.max cpu.stat')
    try:
        cpu_max, memory_max, *stats = controls.splitlines()
        quota, period = map(int, cpu_max.split())
        counters = dict(line.split() for line in stats)
        return (period > 0 and 100 * quota == cpu * period and int(memory_max) == memory * 1024 * 1024
                and throttles is not None and 0 <= throttles <= int(counters['nr_throttled']))
    except (KeyError, ValueError):
        return False


def review(stub, atlas, routes, home, parent, child, index, probes):
    session = stub.session

    def ready():
        report = snapshot(stub)
        rows = {r['thread']: r for r in report['threads']}
        if (set(rows) == {home, parent, child, index} and rows[index]['working'] and rows[child]['working']
                and rows[parent]['attached_work'] and rows[child]['processes']
                and any(p.get('name') == 'sleep' for p in rows[index]['processes'])):
            servers = server_owners(rows, started_servers(stub) - probes)
            if servers:
                return report, rows, servers

    report, rows, servers = session.wait('Activity lists the project and ungrouped owners of the servers and command',
                                         ready, timeout=45)
    session.check('only the assigned task has a due time and it keeps working after it',
                  rows[child]['timing']['deadline']['seconds_until_due'] < 0 and
                  all('deadline' not in rows[t]['timing'] for t in (parent, home, index)))
    session.check('the ungrouped thread keeps its reported tokens without a price',
                  rows[home].get('project') is None and rows[home]['usage'] == {'tokens': {'scope': 'session', 'count': 3222}})
    pids = []
    for thread, project in [(index, atlas), (child, routes), (parent, routes), (home, None)]:
        for process in rows[thread]['processes']:
            pid = process['pid']
            pids.append(pid)
            group = '/crowbar-lever/threads/' + (f'.projects/{project}/' if project else '') + thread
            path = session.run(f'cat /proc/{pid}/cgroup').strip().removeprefix('0::')
            session.check('the process belongs to the displayed project and thread',
                          process.get('project') == project and (path == group or path.startswith(group + '/')))
    session.check('every process is counted once', len(pids) == len(set(pids)))
    session.check('each thread owns its own scripted MCP server', set(servers) == {index, child, parent, home})
    measured = {project['project']: project for project in report['projects']}
    for project, cpu, memory in [(atlas, 25, 512), (routes, 100, 256)]:
        row = measured[project]
        session.check('the displayed CPU and memory limits match the kernel and both counters are available',
                      row['cpu_applied'] and row['memory_applied'] and row['memory_bytes'] > 0 and row['cpu_ms'] > 0
                      and row['budget'] == {'cpu_percent': {'maximum': cpu}, 'memory_mib': {'maximum': memory}}
                      and kernel_confirms(session, project, cpu, memory, row['throttles']))
    session.check('Atlas reached its CPU limit', measured[atlas]['throttles'] > 0)
    terminal = stub.crowbar_agent('activity')
    session.check('the terminal reports the same activity, attribution and limit',
                  '2 working · 0 waiting · 2 finished' in terminal and '25% of one core · limit reached' in terminal
                  and 'Reported session tokens 3222 · Cost unknown' in terminal
                  and all(terminal.count(f'PID {pid} ·') == 1 for pid in pids)
                  and all(f'MCP server · PID {pid} ·' in terminal for pid in servers.values()))
    scope = stub.crowbar_agent('activity --stop ' + parent)
    session.check('previewing the parent includes only its own work and the child',
                  parent in scope and child in scope and home not in scope and index not in scope
                  and 'End processes in this session' in scope and '--confirm' in scope and ready())

    def visible(control):
        return session.wait('the drawer shows ' + control, lambda: stub.control(session.agent_view(), control))

    def select(thread):
        targets = [r['thread'] for r in snapshot(stub)['threads']]
        session.key('home')
        for _ in range(targets.index(thread)):
            session.key('down')
        visible('activity-thread:' + thread)

    def frame(stage, control):
        visible(control)
        return drawer.frame(session, 'activity-' + stage, dialog_control=control)

    session.key('ctrl', 'shift', 'a')
    frame('01-owners', 'activity-thread:' + index)
    select(child)
    frame('02-deadline', 'activity-thread:' + child)
    session.key('ret')
    session.wait('Enter opens the thread that started the selected work',
                 lambda: side.visible(session.agent_view(), child))
    frame('03-owner', 'send')
    session.key('ctrl', 'shift', 'a')
    visible('activity-thread:' + index)
    select(index)
    session.key('tab')
    session.key('ret')
    frame('04-preview', 'activity-stop')
    session.key('esc')
    visible('activity-preview:' + index)
    session.check('Cancel leaves the command and the other project running', bool(ready()))
    session.run(f'echo activity > {drafts.RELAY}/cut')
    session.key('ret')
    session.wait('after a dropped preview the drawer discards earlier owners',
                 lambda: (v := session.agent_view()) and not v['state']['connected']
                 and not any(c.startswith('activity-thread:') for c in side.controls(v)))
    frame('05-offline', 'activity-close')
    session.run(f'rm {drafts.RELAY}/paused')
    frame('06-reconnected', 'activity-thread:' + index)
    session.check('a new connection starts outside confirmation', 'activity-stop' not in side.controls(session.agent_view()))
    select(index)
    session.key('tab')
    session.key('ret')
    visible('activity-stop')
    session.key('tab')
    session.key('ret')
    session.wait('only Atlas stops and its native command is gone',
                 lambda: stopped(stub, index, child) and 'activity-preview:' + index not in side.controls(session.agent_view()))
    scoped = session.wait('the selected MCP server exits',
                          lambda: servers_after_stop(stub, index, servers))
    session.check('Stop ends the Atlas server and leaves all three other MCP servers in place', scoped)
    select(index)
    frame('07-stopped', 'activity-thread:' + index)
    session.key('esc')
    session.wait('Escape returns to the selected delegate', lambda: side.visible(session.agent_view(), child))
    saved_action(stub, atlas, select, frame)


def saved_action_owner(report, project, thread):
    row = next((r for r in report['threads'] if r['thread'] == thread), None)
    if not row or row.get('project') != project or not row['working'] or row.get('turn'):
        return None
    actions = row.get('actions', [])
    if len(actions) != 1 or actions[0]['name'] != 'Check the index':
        return None
    processes = [p for p in row['processes'] if p['role'] == 'project-action' and p.get('project') == project]
    if len(processes) == 1 and processes[0].get('name') == 'sleep':
        return actions[0]['run'], processes[0]['pid']


def saved_action(stub, project, select, frame):
    session = stub.session
    saved = side.person(stub, op='update-project', project=project,
                        scripts=[dict(id='check', name='Check the index', command='exec sleep 45')])
    session.check('Atlas has a saved project action', saved['reply'] == 'project-updated')
    launched = side.person(stub, op='launch-thread', project=project, title='Index checks',
                           instance='fixture', mode='unrestricted')
    session.check('the action has its own idle thread', launched['reply'] == 'thread-launched')
    thread = launched['thread_id']

    with ThreadPoolExecutor(max_workers=1) as worker:
        action = worker.submit(side.person, stub, op='run-project-script', project=project, script_id='check',
                               expected_revision=saved['revision'], thread_id=thread)
        run, pid = session.wait('Activity names the action before the first message',
                                lambda: saved_action_owner(snapshot(stub), project, thread))
        group = f'0::/crowbar-lever/threads/.projects/{project}/{thread}/project-action'
        session.check('the action process belongs to the reviewed thread',
                      session.run(f'cat /proc/{pid}/cgroup').strip() == group)
        preview = stub.crowbar_agent('activity --stop ' + thread)
        session.check('the terminal names the action and run in the Stop preview',
                      f'Cancel project action Check the index ({run})' in preview and 'exec sleep' not in preview)
        session.key('ctrl', 'shift', 'a')
        session.wait('the drawer offers to stop the saved action',
                     lambda: stub.control(session.agent_view(), 'activity-preview:' + thread))
        select(thread)
        frame('08-action', 'activity-thread:' + thread)
        session.key('tab')
        session.key('ret')
        frame('09-action-preview', 'activity-stop')
        session.key('tab')
        session.key('ret')
        ended = action.result(timeout=15)
        session.check('confirming Stop cancels the reviewed action',
                      ended.get('run_id') == run and ended.get('status') == 'stopped')

    def ended_in_both_views():
        row = next((r for r in snapshot(stub)['threads'] if r['thread'] == thread), None)
        controls = side.controls(session.agent_view())
        return (row and not row['working'] and not row.get('actions') and not row['processes']
                and 'activity-thread:' + thread in controls and 'activity-preview:' + thread not in controls
                and session.guest.ssh(f'test ! -e /proc/{pid}', check=False).returncode == 0)

    session.wait('the stopped action leaves no work in its thread', ended_in_both_views)
    session.key('esc')


def stopped(stub, index, child):
    rows = {r['thread']: r for r in snapshot(stub)['threads']}
    return (rows[index]['outcome'] == 'stopped' and not rows[index]['working']
            and not any(p.get('name') == 'sleep' for p in rows[index]['processes']) and rows[child]['working'])


def servers_after_stop(stub, index, servers):
    rows = {row['thread']: row for row in snapshot(stub)['threads']}
    remaining = {thread: pid for thread, pid in servers.items() if thread != index}
    processes = rows.pop(index)['processes']
    if any(p['role'] == 'mcp-server' for p in processes):
        return False
    if any(p['pid'] == servers[index] for row in rows.values() for p in row['processes']):
        return False
    if server_owners(rows, set(remaining.values())) != remaining:
        return False
    return stub.session.guest.ssh(f'test ! -e /proc/{servers[index]}', check=False).returncode == 0
