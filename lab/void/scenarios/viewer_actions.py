import json
import shlex

from desktop_session import AGENT_SUMMON, drawer_reached_lever_idle
from scenarios import apps, default_apps, documents, project_desktop, visual_quote
from scenarios.agent_threads import StubModelSession


def run(session):
    with session.backup_config((), prefix='viewer-actions-') as root:
        apps.write_viewer_fixtures(session, root)
        apps.write_media_fixtures(session, root)
        pdf = root + '/sample.pdf'
        video = root + '/Clips/Colors.mp4'
        match = headless(session, root, pdf, video)
        citations(session, pdf, match)
        playback(session, video)
        proofing(session, root)


def headless(session, root, pdf, video):
    user, home = session.person()

    def read(*args):
        command = ['chpst', '-u', user, 'env', '-i', 'HOME=' + home, 'PATH=/usr/local/bin:/usr/bin:/bin',
                   'crowbar', 'viewer', *args, '--json']
        return json.loads(session.run(shlex.join(command)))

    session.check('Viewer reads a picture without a display', read('info', root + '/sample.png')['width'] == 320)
    session.check('The outline ends on page twelve', read('info', pdf)['outline'][-1]['page'] == 12)
    session.check('The movie has three chapters', len(read('info', video)['chapters']) == 3)
    crop = read('page', pdf, '--page', '2', '--dpi', '144', '--region', '70,180,220,90', '-o', root + '/crop.png')
    session.check('The cropped PDF has the requested dimensions', (crop['width'], crop['height']) == (220, 90))
    grab = read('frame', video, '--at', '5', '-o', root + '/frame.png')
    session.check('A saved frame has the movie dimensions', (grab['width'], grab['height']) == (320, 180))
    matches = read('text', pdf, '--search', 'The next page - 12')['matches']
    session.check('The match has a page and a box',
                  len(matches) == 1 and matches[0]['page'] == 12 and len(matches[0]['bounds']) == 1)
    return matches[0]


def act(session, *args):
    command = ['chpst', '-u', session.person()[0], 'crowbar-launcher', 'as-app', 'crowbar', *args, '--json']
    return json.loads(session.run(shlex.join(command)))


def window(session):
    viewers = [w for w in act(session, 'windows', 'list')['windows'] if w['app_id'] == 'com.crowbaros.Viewer']
    return viewers[0]['id'] if len(viewers) == 1 else None


def citations(session, pdf, match):
    def page(number):
        session.key('ctrl', 'shift', 'c')
        return f'Viewer - page {number}'.encode() in session.clipboard('text/plain;charset=utf-8')

    opened = act(session, 'viewer', 'open', pdf, '--page', '2')
    session.check('Open starts Viewer', opened['status'] == 'started')
    address = session.wait('Viewer opens the PDF', lambda: documents.focused(session, 'Viewer', 'sample.pdf'))
    wid = session.wait('One Viewer window has an ID', lambda: window(session))
    session.wait('Page two is readable', lambda: page(2))
    session.capture('viewer-actions-01-open')
    jump = act(session, 'viewer', 'jump', wid, '--page', str(match['page']), '--highlight', match['text'])
    session.check('Viewer acknowledges the citation', jump['status'] == 'jumped' and jump['window'] == wid)
    session.wait('The cited page is readable', lambda: page(12))
    session.wait('The title in the blue banner is highlighted', lambda: session.region(
        'viewer-actions-02-match', 280, 250, 660, 415).count(bytes((53, 130, 156))) > 4500)
    act(session, 'viewer', 'jump', wid, '--page', '3', '--highlight', '36,237,193,44')
    session.wait('The third page is readable', lambda: page(3))
    session.wait('The rectangle is highlighted below the banner', lambda: session.region(
        'viewer-actions-03-rectangle', 280, 500, 660, 165).count(bytes((175, 237, 245))) > 16000)
    session.check('Both citations keep the original window and focus',
                  documents.focused(session, 'Viewer', 'sample.pdf') == address and window(session) == wid)
    documents.close_document(session, 'Viewer', 'q')


def playback(session, video):
    def position():
        return int(default_apps.player_property(session, 'Position').split()[-1]) // 1000

    def status():
        return default_apps.player_property(session, 'PlaybackStatus')

    opened = act(session, 'viewer', 'open', video, '--at', '1')
    session.check('Open starts the movie', opened['status'] == 'started')
    address = session.wait('Viewer opens the movie', lambda: documents.focused(session, 'Viewer', 'Colors.mp4'))
    wid = session.wait('One movie window has an ID', lambda: window(session))
    session.wait('The movie opens at one second', lambda: 950 <= position() <= 1050)
    session.tap('spc')
    session.wait('The movie plays', lambda: 'Playing' in status())
    jumped = act(session, 'viewer', 'jump', wid, '--at', '00:05.000')
    session.wait('Jump pauses the movie', lambda: 'Paused' in status() and 4950 <= position() <= 5050)
    session.wait('The paused frame is blue', lambda: documents.frame_color(
        session.region('viewer-actions-04-frame', 250, 250, 500, 240), 2) > 235000)
    session.check('The movie keeps focus at the cited time',
                  jumped['status'] == 'jumped' and documents.focused(session, 'Viewer', 'Colors.mp4') == address)
    documents.close_document(session, 'Viewer', 'q')


def proofing(session, root):
    act(session, 'viewer', 'open', root + '/sample.pdf', '--page', '2')
    address = session.wait('The citation target opens', lambda: documents.focused(session, 'Viewer', 'sample.pdf'))
    wid = session.wait('The citation target has a window ID', lambda: window(session))
    names = [root + '/' + name for name in ('first.png', 'second.png', 'third.png')]
    prepare = ('cd ' + shlex.quote(root)
               + ' && cp sample.png first.png && cp sibling.png second.png && cp frame.png third.png')
    rules = [
        {'match': 'prepare drafts', 'tool_call': {'name': 'shell', 'arguments': {
            'command': prepare, 'description': 'Prepare three pictures'}}, 'after_tool': 'Three drafts are ready.'},
        {'match': 'offer a page', 'tool_call': {'name': 'crowbar_viewer_jump', 'arguments': {
            'window': wid, 'page': 12, 'highlight': 'The next page - 12'}}, 'after_tool': 'Check the final page.'},
        {'match': 'offer drafts', 'tool_call': {'name': 'crowbar_viewer_compare', 'arguments': {
            'paths': names, 'mode': 'grid', 'for': 'person'}}, 'after_tool': 'Choose a draft in Viewer.'},
        {'match': 'use this one', 'reply': 'I have your choice.'},
        {'match': 'open privately', 'tool_call': {'name': 'crowbar_viewer_open', 'arguments': {
            'paths': [root + '/sample.pdf'], 'page': 3}}, 'after_tool': 'The page is on my workspace.'},
    ]
    with StubModelSession(session, seed_clipboard=False, rules=rules) as stub:
        session.key(*AGENT_SUMMON)
        session.wait('The drawer reaches Lever', lambda: drawer_reached_lever_idle(session.agent_view()))
        stub.write_opencode_cfg(include_spare=False)
        stub.refresh_lever_models()
        session.wait('Only the scripted local Model is ready',
                     lambda: (v := session.agent_view()) and stub.control(v, 'send')
                     and [m['id'] for m in v['state']['models']] == ['stub/stub-1'])
        session.type('prepare drafts')
        session.wait('The request is ready', lambda: session.agent_view()['draft'] == 'prepare drafts')
        session.tap('ret')
        tid = session.wait('The thread starts', lambda: session.agent_view()['state']['thread'])
        stub.finish_pwd_turn(tid, root, 'Prepare drafts', first=True, click=session.click)
        stub.lever_surface({'op': 'rename', 'thread': tid, 'title': 'Visual review'})
        session.wait('The thread has a name', lambda: any(
            t['thread'] == tid and t['title'] == 'Visual review' for t in session.agent_view()['state']['threads']))
        offered_jump(stub, tid, address, wid)
        inspect(stub, tid)
        pick(stub, tid, names[1])
        project_desktop.act(stub, tid, 'open privately')
        session.wait('A direct open stays in this thread', lambda: any(
            c.get('thread') == tid and c['workspace']['id'] == 0 and c['title'] == 'sample.pdf — Viewer'
            for c in session.snapshot()['clients']))
        session.check('The personal workspace stays active',
                      session.snapshot()['workspace'] == 1 and not session.snapshot().get('visiting'))
        session.capture('viewer-actions-10-private')
        project_desktop.click(stub, 'agent-workspace')
        session.wait('Visit the thread workspace', lambda: session.snapshot().get('visiting') == tid)
        session.capture('viewer-actions-11-visit')


def offer(stub, tid, message):
    session = stub.session
    previous = {c['id'] for c in session.agent_view()['controls']}
    project_desktop.act(stub, tid, message)
    return session.wait('The drawer offers Inspect in Viewer', lambda: next((
        c['id'] for c in session.agent_view()['controls']
        if c['id'].startswith('viewer-inspect:') and c['id'] not in previous), None))


def offered_jump(stub, tid, address, wid):
    session = stub.session
    control = offer(stub, tid, 'offer a page')
    highlight = bytes((53, 130, 156))
    session.check('The offered jump leaves the page and drawer focus alone',
                  session.region('viewer-actions-04a-citation', 250, 240, 510, 200).count(highlight) < 100
                  and not session.snapshot()['active']['address'])
    project_desktop.click(stub, control)
    session.wait('Clicking the card reveals the cited words', lambda: session.region(
        'viewer-actions-04b-highlight', 250, 240, 510, 200).count(highlight) > 2000)
    session.check('Activating a jump preserves the window and keeps focus in the drawer',
                  window(session) == wid and not session.snapshot()['active']['address'])
    project_desktop.close_drawer(stub)
    session.wait('The cited window regains focus', lambda: documents.focused(session, 'Viewer', 'sample.pdf') == address)
    session.key('ctrl', 'shift', 'c')
    session.check('The original window is on page twelve',
                  b'Viewer - page 12' in session.clipboard('text/plain;charset=utf-8'))
    documents.close_document(session, 'Viewer', 'q')
    session.key(*AGENT_SUMMON)
    picker = session.wait('The original thread returns', lambda: (v := session.agent_view()) and v['drawer_up']
                          and v['state']['thread'] == tid and not v['state']['loading'] and stub.control(v, 'picker'))
    session.click(picker['x'] + 32, picker['y'] - 20)


def inspect(stub, tid):
    session = stub.session
    control = offer(stub, tid, 'offer drafts')
    desktop = session.snapshot()
    session.check('Offering a comparison leaves the drawer in control',
                  not any(c['class'] == 'com.crowbaros.Viewer' for c in desktop['clients'])
                  and not desktop['active']['address'] and not desktop.get('visiting'))
    session.capture('viewer-actions-05-offer')
    project_desktop.click(stub, control)
    session.wait('One click opens the personal comparison', lambda: any(
        c['class'] == 'com.crowbaros.Viewer' and c['workspace']['id'] == 1 and not c.get('thread')
        for c in session.snapshot()['clients']))
    project_desktop.click(stub, 'new-thread')
    session.wait('A different draft is active', lambda: not session.agent_view()['state']['thread'])
    project_desktop.close_drawer(stub)


def pick(stub, tid, winner):
    session = stub.session
    address = session.wait('Compare takes focus', lambda: documents.focused(session, 'Viewer', 'Compare'))
    documents.frame(session, 'Viewer', 'Compare', address, 'actions-06-grid',
                    lambda rows: min(documents.proofing_colors(rows)[:2]) > 8000
                    and documents.frame_color(b''.join(rows), 2) > 12000)
    session.tap('right')
    session.tap('p')
    before = len(project_desktop.turns(stub))
    visual_quote.opening(session, 'viewer-actions-07-winner', lambda: session.key('ctrl', 'shift', 'a'))
    session.type('use this one')
    session.capture('viewer-actions-08-review')
    session.key('ctrl', 'ret')
    review = session.wait('The pick returns to the originating thread',
                          lambda: (v := session.agent_view()) and v['drawer_up'] and v['state']['thread'] == tid
                          and any(c['id'].startswith('staged-quote:') for c in v['controls']) and v)
    session.check('Staging the pick sends nothing', len(project_desktop.turns(stub)) == before
                  and len(review['state']['turns']) == 3)
    session.capture('viewer-actions-09-staged')
    project_desktop.click(stub, 'send')
    sent = session.wait('The local thread receives the decision',
                        lambda: (v := session.agent_view()) and project_desktop.completed(v, tid, 4) and v, timeout=60)
    message = sent['state']['turns'][-1]['message']
    session.check('The sent decision identifies the picked file',
                  winner in message and 'Picked variant 2 of 3' in message and 'use this one' in message)
