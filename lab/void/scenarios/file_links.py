from desktop_session import AGENT_SUMMON, drawer_reached_lever_idle
from scenarios.agent_threads import StubModelSession
from scenarios.drawer import frame
from scenarios.project_desktop import click, close_drawer


ROOT = '/tmp/crowbar-file-links'
WORK = ROOT + '/Books'
QUESTION = 'Where are the reading notes?'
ANSWER = f"""[Drafts](file://{WORK}/Drafts)

[Script](./review.sh)

[Shortcut](shortcut.txt)

[Missing](./lost%20page.txt:9)

[Notes](Reading%20list.txt:42)

[Bundle](pages.zip)"""
DRAFT = 'keep these notes'


def run(session):
    with StubModelSession(session, tmp=ROOT, seed_clipboard=False, rules=[{'match': QUESTION, 'reply': ANSWER}]) as stub:
        session.key(*AGENT_SUMMON)
        session.wait('the drawer reaches idle Lever', lambda: drawer_reached_lever_idle(session.agent_view()))
        stub.write_opencode_cfg(include_spare=False)
        stub.refresh_lever_models()
        session.wait('the local Model is ready', lambda: (v := session.agent_view()) and stub.control(v, 'send')
                     and [m['id'] for m in v['state']['models']] == ['stub/stub-1'])
        session.python(f"""
from pathlib import Path
from zipfile import ZipFile
work = Path({WORK!r})
(work / 'Drafts').mkdir(parents=True)
(work / 'Reading list.txt').write_text('Read the last chapter.')
with ZipFile(work / 'pages.zip', 'w') as bundle:
    bundle.writestr('page.txt', 'First page')
script = work / 'review.sh'
script.write_text('#!/bin/sh\\ntouch {ROOT}/ran\\n')
script.chmod(0o755)
(work / 'review.desktop').write_text('[Desktop Entry]\\nType=Application\\nName=Review\\nExec=/usr/bin/touch {ROOT}/ran\\n')
(work / 'shortcut.txt').symlink_to('review.desktop')
""", stub.person)
        exercise(stub)


def check_window(stub, stage, app, title, selected=None):
    session = stub.session
    window = session.wait(f'{app} opens {title} for the person', lambda: next(
        (c for c in session.snapshot()['clients'] if c['class'] == 'com.crowbaros.' + app
         and c['title'] == title and not c.get('thread')), None))
    close_drawer(stub)
    session.wait(f'{app} has the keyboard', lambda: session.snapshot()['active']['address'] == window['address'])
    session.capture('drawer-file-links-' + stage)
    if selected:
        session.key('ctrl', 'alt', 'c')
        session.wait('Files selected ' + selected, lambda: session.clipboard_history()[:1] == [WORK + '/' + selected])
    session.key('ctrl', 'w' if app == 'Editor' else 'q')
    session.wait(f'{app} closes', lambda: all(c['address'] != window['address'] for c in session.snapshot()['clients']))
    session.key(*AGENT_SUMMON)
    session.wait('the same draft comes back', lambda: (v := session.agent_view()) and v['drawer_up'] and v['draft'] == DRAFT)


def exercise(stub):
    session = stub.session
    sent = stub.lever_surface({'op': 'send', 'cwd': WORK, 'text': QUESTION})
    session.check('Lever accepted one scripted message', sent['reply'] == 'sent')
    thread = sent['thread']
    session.wait('the thread completes', lambda: any(t['thread'] == thread and t['state'] == 'done'
                                                    for t in session.agent_view()['state']['threads']), timeout=45)
    session.key('ctrl', 'l')
    click(stub, 'thread:' + thread)
    links = session.wait('the answer has six file links', lambda: answer_links(session.agent_view(), thread))
    session.type(DRAFT)
    session.wait('the draft is unsent', lambda: session.agent_view()['draft'] == DRAFT)
    frame(session, 'file-links-01-answer')
    for _ in range(3):
        session.key('shift', 'tab')
    session.key('shift', 'f10')
    session.wait('the keyboard opens all three file actions', lambda: all(
        stub.control(session.agent_view(), 'thread-menu:' + item) for item in ['open-link', 'show-in-files', 'copy-link']))
    frame(session, 'file-links-02-menu')
    session.key('down')
    session.key('ret')
    check_window(stub, '03-show', 'Files', 'Files — ' + WORK, 'pages.zip')
    click(stub, links[4])
    check_window(stub, '04-document', 'Editor', 'Reading list.txt — Editor')
    click(stub, links[0])
    check_window(stub, '05-folder', 'Files', 'Files — ' + WORK + '/Drafts')
    for index, stage, name in [(1, '06-program', 'review.sh'), (2, '07-shortcut', 'shortcut.txt')]:
        click(stub, links[index])
        check_window(stub, stage, 'Files', 'Files — ' + WORK, name)
    click(stub, links[3])
    session.wait('the missing link offers its path', lambda: stub.control(session.agent_view(), 'copy-unopened-link'))
    frame(session, 'file-links-08-missing')
    click(stub, 'copy-unopened-link')
    session.wait('Copy path gives the resolved path without the line number',
                 lambda: session.clipboard_history()[:1] == [WORK + '/lost page.txt'])
    session.check('the script and shortcut did not run',
                  session.python(f"from pathlib import Path; print(Path('{ROOT}/ran').exists())", stub.person).strip() == 'False')
    session.check('Show in Files left the archive intact',
                  session.python(f"from pathlib import Path; print(Path('{WORK}/pages').exists())", stub.person).strip() == 'False')
    session.check('the draft stayed unsent', session.agent_view()['draft'] == DRAFT
                  and sum(r['has_tools'] for r in stub.stub_requests()) == 1)


def answer_links(view, thread):
    state = view['state']
    if state.get('thread') != thread or len(state['turns']) != 1 or state['turns'][0]['answer'].strip() != ANSWER:
        return None
    links = [c for c in view['controls'] if c['id'].startswith('link:md-')]
    return [c['id'] for c in sorted(links, key=lambda c: c['y'])] if len(links) == 6 else None
