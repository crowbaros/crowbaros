import json
from pathlib import Path
import select
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import Mock, patch

import desktop_check
from desktop_session import DesktopSession
from scenarios import draft_relay, drafts
from scenarios.agent_threads import StubModelSession


def send(peer, data):
    payload = json.dumps(data).encode()
    peer.sendall(struct.pack('>I', len(payload)) + payload)


class DraftRelay(unittest.TestCase):
    def test_another_connection_must_wait_for_the_interrupted_drawer_to_restart(self):
        with tempfile.TemporaryDirectory() as path, socket.socket(socket.AF_UNIX) as listener:
            root = Path(path)
            upstream = str(root / 'lever')
            listener.bind(upstream)
            listener.listen()
            listener.settimeout(10)
            with subprocess.Popen([sys.executable, draft_relay.__file__, path, upstream]) as relay:
                try:
                    deadline = time.monotonic() + 20
                    while not (root / 'ready').exists():
                        self.assertIsNone(relay.poll())
                        self.assertLess(time.monotonic(), deadline)
                        time.sleep(0.01)
                    (root / 'cut').write_text('before')
                    with socket.socket(socket.AF_UNIX) as drawer:
                        drawer.settimeout(10)
                        drawer.connect(str(root / 'socket'))
                        with listener.accept()[0] as lever:
                            lever.settimeout(10)
                            send(drawer, {'op': 'send', 'draft_key': 'attempt'})
                            self.assertEqual(draft_relay.frame(lever)[1]['draft_key'], 'attempt')
                            send(lever, {'reply': 'sent', 'thread': 't-1', 'turn': 1})
                            self.assertEqual(drawer.recv(1), b'')
                    self.assertTrue((root / 'paused').is_file())
                    with socket.socket(socket.AF_UNIX) as drawer:
                        drawer.settimeout(10)
                        drawer.connect(str(root / 'socket'))
                        send(drawer, {'version': 1})
                        self.assertEqual(select.select([listener], [], [], 0.2)[0], [])
                        (root / 'paused').unlink()
                        with listener.accept()[0] as lever:
                            lever.settimeout(10)
                            self.assertEqual(draft_relay.frame(lever)[1], {'version': 1})
                            send(lever, {'version': 1})
                            self.assertEqual(draft_relay.frame(drawer)[1], {'version': 1})
                finally:
                    relay.terminate()

    def test_a_saved_move_loses_its_acknowledgement_but_no_earlier_event(self):
        with tempfile.TemporaryDirectory() as path:
            root = Path(path)
            (root / 'cut').write_text('move')
            drawer, downstream = socket.socketpair()
            lever, upstream = socket.socketpair()
            with drawer, downstream, lever, upstream:
                lever.settimeout(10)
                drawer.settimeout(10)
                worker = threading.Thread(target=draft_relay.forward, args=(root, downstream, upstream), daemon=True)
                worker.start()
                request = {'op': 'move-to-project', 'thread': 'one', 'turns': 1}
                send(drawer, request)
                self.assertEqual(draft_relay.frame(lever)[1], request)
                event = {'event': 'threads'}
                send(lever, event)
                self.assertEqual(draft_relay.frame(drawer)[1], event)
                send(lever, {'reply': 'project-saved', 'project': 'two'})
                worker.join(10)
                self.assertFalse(worker.is_alive())
                downstream.close()
                self.assertEqual(drawer.recv(1), b'')
                self.assertEqual(json.loads((root / 'paused').read_text()), {'when': 'move', 'thread': 'one', 'key': None})
                self.assertEqual(json.loads((root / 'events').read_text()), {'op': 'move-to-project', 'thread': 'one'})

    def test_each_cut_forwards_exactly_the_expected_frames(self):
        for when in ('unsent', 'before', 'after'):
            with self.subTest(when=when), tempfile.TemporaryDirectory() as path:
                root = Path(path)
                (root / 'cut').write_text(when)
                drawer, downstream = socket.socketpair()
                lever, upstream = socket.socketpair()
                with drawer, lever, upstream, downstream:
                    drawer.settimeout(10)
                    lever.settimeout(10)
                    relay = threading.Thread(target=draft_relay.forward, args=(root, downstream, upstream), daemon=True)
                    relay.start()
                    for source, destination, data in [
                            (drawer, lever, {'version': 1}), (lever, drawer, {'version': 1}),
                            (drawer, lever, {'op': 'resolve-draft', 'key': 'earlier'}),
                            (lever, drawer, {'reply': 'draft-resolved', 'thread': None}),
                            (drawer, lever, {'op': 'models'}), (lever, drawer, {'reply': 'models'})]:
                        send(source, data)
                        self.assertEqual(draft_relay.frame(destination)[1], data)
                    message = {'op': 'send', 'draft_key': 'attempt', 'text': 'a private message'}
                    send(drawer, message)
                    if when != 'unsent':
                        self.assertEqual(draft_relay.frame(lever)[1], message)
                        event = {'event': 'activity'}
                        send(lever, event)
                        self.assertEqual(draft_relay.frame(drawer)[1], event)
                        reply = {'reply': 'sent', 'thread': 'result', 'turn': 1}
                        send(lever, reply)
                        if when == 'after':
                            self.assertEqual(draft_relay.frame(drawer)[1], reply)
                    relay.join(10)
                    self.assertFalse(relay.is_alive())
                    self.assertFalse((root / 'cut').exists())
                    downstream.close()
                    upstream.close()
                    self.assertEqual(drawer.recv(1), b'')
                    self.assertEqual(lever.recv(1), b'')
                    self.assertEqual(json.loads((root / 'paused').read_text()), {
                        'when': when, 'key': 'attempt', 'thread': None if when == 'unsent' else 'result',
                    })
                    self.assertEqual([json.loads(line) for line in (root / 'events').read_text().splitlines()], [
                        {'op': 'resolve-draft', 'key': 'earlier'}, {'op': 'send', 'key': 'attempt'},
                    ])


class DraftJourney(unittest.TestCase):
    @patch('desktop_session.time.sleep', return_value=None)
    def test_a_model_search_releases_each_letter_before_waiting_for_the_guest(self, _sleep):
        stub = Mock()
        session = stub.session
        session.type.side_effect = lambda text: DesktopSession.type(session, text)
        session.wait.side_effect = InterruptedError
        with self.assertRaises(InterruptedError):
            drafts.pick(stub, 'spare', 'spare/spare-1', effort='high')
        self.assertEqual([tap.args for tap in session.tap.call_args_list],
                         [(key,) for key in ('slash', 'm', 'o', 'd', 'e', 'l', 'spc', 's', 'p', 'a', 'r', 'e')])

    def test_returning_from_the_window_waits_until_the_compositor_shows_the_drawer(self):
        session = Mock()
        session.agent_view.return_value = {'drawer_up': True, 'popped_out': False, 'drawer_output': 'Virtual-1'}
        session.snapshot.return_value = {'active': {'address': ''}}
        session.count.side_effect = [2, 2, 3]

        def wait(_name, probe):
            session.key.assert_called_once_with('ctrl', 'o')
            self.assertFalse(probe())
            self.assertTrue(probe())

        session.wait.side_effect = wait
        drafts.show_drawer(session, 'ctrl', 'o')
        self.assertEqual(session.count.call_count, 3)

    def test_the_list_reveals_a_folded_project_after_restart_and_keeps_all_drafts_distinct(self):
        session = Mock()
        session.person.return_value = ('person', '/home/person')
        stub = StubModelSession(session)
        ids = ['draft:first', 'draft:second', 'draft:home']
        controls = ['project-disclosure:other', 'new-thread-in:other', 'project-disclosure:book',
                    'new-thread-in:book', 'project-heading:none', ids[2]]
        listed = False

        def view():
            return dict(state=dict(list_view=listed), controls=[
                dict(id=cid, x=860, y=120 + i * 32, w=110, h=30) for i, cid in enumerate(controls)
            ] if listed else [])

        def key(*keys):
            nonlocal listed
            self.assertEqual(keys, ('ctrl', 'l'))
            listed = True

        def expand(x, y):
            self.assertEqual((x, y), (915, 199))
            controls[4:4] = ['project-details:book', *ids[:2]]

        def wait(name, probe, **kwargs):
            result = probe()
            self.assertTrue(result, name)
            return result

        session.agent_view.side_effect = view
        session.wait.side_effect = wait
        session.key.side_effect = key
        session.click.side_effect = expand
        for _ in range(2):
            self.assertEqual(drafts.listing(stub, 'book', ids), view())
        session.key.assert_called_once_with('ctrl', 'l')
        session.click.assert_called_once()
        for mismatch in [ids[:2], [ids[0], ids[0], ids[2]]]:
            with self.assertRaisesRegex(AssertionError, 'each Draft row once'):
                drafts.listing(stub, 'book', mismatch)

    def test_a_restarted_shell_must_reach_the_compositor_before_the_drawer_shortcut(self):
        session = Mock()
        session.agent_view.side_effect = [
            {'drawer_up': False, 'state': {'connected': False}},
            {'drawer_up': False},
            {'drawer_up': True, 'popped_out': False, 'drawer_output': 'Virtual-1'},
        ]
        session.count.side_effect = [0, 1]
        session.run.side_effect = ['10', '', '11']
        session.wait.side_effect = lambda name, probe: self.assertTrue(probe(), name)
        session.key.side_effect = lambda *keys: session.ready.assert_called_once_with()
        session.snapshot.return_value = {'active': {'address': ''}}
        drafts.restart_shell(session, connected=False)
        session.key.assert_called_once_with('meta_l', 'l')

    def test_the_quote_must_be_visible_before_the_shortcut_opens_the_draft(self):
        stub = Mock()
        session = stub.session
        session.ask_framed.return_value = {'reply': 'ok'}
        session.region.side_effect = [b'wallpaper', b'wallpaper', b'quote']

        def wait(_name, probe):
            self.assertFalse(probe())
            session.key.assert_not_called()
            self.assertTrue(probe())

        session.wait.side_effect = wait
        session.key.side_effect = InterruptedError
        with self.assertRaises(InterruptedError):
            drafts.stage(stub, 'draft:1', '/work/note')
        session.key.assert_called_once_with('ctrl', 'ret')
        self.assertEqual(session.region.call_count, 3)

    def test_only_drafts_uses_the_drawer_build_and_the_recovery_scenario(self):
        with patch.object(desktop_check, 'run_drawer') as run:
            desktop_check.ONLY['drafts']('session', 'build')
            run.assert_called_once_with('session', 'build', drafts)

    def test_each_draft_must_keep_its_own_destination_choices_and_staging(self):
        a, b, c = 'draft:1', 'draft:2', 'draft:3'
        project = dict(id='p-1', primary='/work')
        note = '/work/intro.txt'
        first = dict(id=a, project=project, inherited_instance=False, instance='opencode',
                     model='spare/spare-1', effort='high')
        second = dict(id=b, project=project, inherited_instance=False, instance='work',
                      model='stub/stub-1', effort='low')
        home = dict(id=c, project=None, inherited_instance=True, instance='opencode', model=None, effort=None)
        quotes = [dict(markdown=drafts.SOURCE, source=dict(file_path=note))]
        record = dict(drafts=[first, second, home], quotes={a: quotes}, documents={a: [dict(path=note)]}, pending=None)

        def intact(home_instance='opencode', **changes):
            return drafts.intact({**record, **changes}, a, b, c, 'p-1', '/work', note, home_instance=home_instance)

        self.assertTrue(intact())
        self.assertFalse(intact(drafts=[first, second, dict(home, inherited_instance=False)]))
        self.assertFalse(intact(drafts=[dict(first, inherited_instance=True), second, home]))
        self.assertFalse(intact(drafts=[first, dict(second, inherited_instance=True), home]))
        self.assertFalse(intact(drafts=[first, second, second]))
        self.assertFalse(intact(drafts=[first, second, home, home]))
        self.assertFalse(intact(drafts=[first, dict(second, project=None), home]))
        self.assertFalse(intact(drafts=[first, dict(second, instance='opencode'), home]))
        offline = [first, second, dict(home, instance='work')]
        self.assertTrue(intact('work', drafts=offline))
        self.assertFalse(intact('work'))
        self.assertFalse(intact(drafts=offline))
        self.assertFalse(intact(drafts=[first, second, dict(home, model='spare/spare-1')]))
        self.assertFalse(intact(drafts=[first, second, dict(home, effort='high')]))
        self.assertFalse(intact(quotes={b: quotes}))
        self.assertFalse(intact(documents={c: [dict(path=note)]}))
        self.assertFalse(intact(pending=dict(owner=a)))

    def test_a_recovered_plain_text_reply_needs_the_same_turn_and_visible_answer(self):
        turn = dict(turn=1, message='What time?', answer='Dawn', state=dict(kind='done'))
        state = dict(thread='one', list_view=False, turns=[turn])
        view = dict(drawer_up=True, controls=[dict(id='reply-copy:1')], state=state)
        self.assertTrue(drafts.same_reply(view, 'one', turn))
        self.assertFalse(drafts.same_reply(view, 'two', turn))
        self.assertFalse(drafts.same_reply(dict(view, controls=[]), 'one', turn))
        for turns in ([], [turn, turn], [dict(turn, answer='Noon')], [dict(turn, message='When?')],
                      [dict(turn, turn=2)], [dict(turn, state=dict(kind='working'))]):
            self.assertFalse(drafts.same_reply(dict(view, state=dict(state, turns=turns)), 'one', turn))

    def test_recovery_must_not_restore_a_live_permission(self):
        self.assertTrue(drafts.no_access(dict(state={})))
        for field in ('active_allowances', 'active_uses', 'active_streams', 'root_allowances', 'yolo_mode'):
            self.assertFalse(drafts.no_access(dict(state={field: ['t-1']})))


if __name__ == '__main__':
    unittest.main()
