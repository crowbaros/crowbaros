import unittest
from contextlib import contextmanager
from unittest.mock import Mock, call, patch

import desktop_check
from scenarios import side


def drawer(thread=None, *, text='', controls=(), source=None, turns=()):
    return {'drawer_up': True, 'controls': [{'id': c} for c in controls], 'draft': text,
            'state': {'list_view': False, 'loading': False, 'thread': thread, 'side': source,
                      'turns': [{'state': {'kind': kind}} for kind in turns], 'sending': False}}


class Side(unittest.TestCase):
    def test_the_standalone_scenario_checks_the_same_build_as_the_drawer(self):
        with patch.object(desktop_check, 'run_drawer') as run:
            desktop_check.ONLY['side']('desktop', 'built')
            run.assert_called_once_with('desktop', 'built', side)

    def test_the_guest_has_one_scripted_adapter_and_restores_settings_on_failure(self):
        session = Mock()
        folder = '/tmp/scripted'
        session.person.return_value = ('person', '/home/person')

        @contextmanager
        def backup(paths, prefix):
            self.assertEqual(paths, ['crowbaros/lever.json'])
            self.assertEqual(prefix, 'crowbar-side-')
            yield folder

        session.backup_config = backup
        with self.assertRaisesRegex(RuntimeError, 'capture failed'):
            with side.scripted_codex(session) as stub:
                self.assertEqual(stub.tmp, folder)
                raise RuntimeError('capture failed')
        config = side.settings(folder)
        self.assertEqual(config['version'], 8)
        instance, = config['instances']
        self.assertEqual((instance['kind'], instance['program'], instance['args'], instance['config_dir']),
                         ('codex', '/usr/bin/python3', ['/tmp/scripted/codex_stub.py'], folder))
        self.assertEqual(session.guest.ssh.call_args.kwargs['input'], side.SCRIPT.read_text())
        self.assertEqual(session.run.call_args_list, [call('sv stop crowbar-lever'), call('sv start crowbar-lever')] * 2)

    def test_a_task_counts_as_given_only_when_lever_started_it(self):
        stub = Mock()
        started = dict(task='t-1', child='child', access='commands', mode='read-only+never', overlaps=[])
        accepted = dict(reply='delegated', thread='parent', turn=2, key='check', group='g-1')
        stub.session.ask_framed.return_value = dict(accepted, tasks=[started])
        self.assertEqual(side.delegate(stub, 'parent', 'check', 'Read it.', turn=2, access='commands'),
                         dict(started, group='g-1'))
        self.assertEqual(stub.session.ask_framed.call_args.args[1], dict(
            op='delegate', thread='parent', turn=2, key='check',
            assignments=[dict(instance='fixture', model='fixture', effort='high', brief='Read it.', access='commands')]))
        for reply in (dict(accepted, tasks=[dict(task='t-1', refusal='No access')]),
                      dict(reply='error', code='invalid-request', message='No access')):
            stub.session.ask_framed.return_value = reply
            with self.subTest(reply=reply), self.assertRaisesRegex(AssertionError, 'No access'):
                side.delegate(stub, 'parent', 'check', 'Read it.')

    def test_an_empty_side_is_a_different_state_from_a_quoted_draft_or_a_send(self):
        draft = drawer(controls=['side-back', 'send'])
        self.assertTrue(side.open_draft(draft, ''))
        self.assertFalse(side.open_draft(drawer(), ''))
        selected = drawer(controls=['side-back', 'send', 'staged-quote:11'])
        self.assertFalse(side.open_draft(selected, ''))
        self.assertTrue(side.open_draft(selected, '', 1))
        selected['state']['sending'] = True
        self.assertFalse(side.open_draft(selected, '', 1))

    def test_selects_the_answer_below_a_quote_with_the_same_link(self):
        stub = Mock()
        session = stub.session
        session.wait.side_effect = lambda _, ready: ready()
        view = drawer(controls=['thread-link:t-a', 'thread-link:t-a', 'thread-link:t-b'])
        for button, y in zip(view['controls'], [80, 240, 320]):
            button.update(x=900, y=y, w=120, h=20)
        session.agent_view.return_value = view
        with patch.object(side.time, 'sleep'):
            side.select_link(stub, 't-a', 'add-to-conversation')
        self.assertEqual(session.qmp.pointer.call_args_list,
                         [call(901 / 1280, 250 / 960), call(1019 / 1280, 250 / 960)])

    def test_only_the_matching_attached_turn_can_satisfy_a_capture(self):
        origin = {'thread': 'p', 'turn': 2, 'context': 'handoff', 'independent': False}
        live = drawer('child', source=origin, turns=['working'])
        self.assertEqual(side.attached(live, 'p', 2, 'handoff', 'working'), 'child')
        for field, wrong in [('thread', 'another'), ('turn', 1), ('context', 'native'), ('independent', True)]:
            live['state']['side'] = {**origin, field: wrong}
            self.assertIsNone(side.attached(live, 'p', 2, 'handoff', 'working'))
        live['state']['side'] = origin
        self.assertIsNone(side.attached(live, 'p', 2, 'handoff', 'done'))
        live['state']['loading'] = True
        self.assertIsNone(side.attached(live, 'p', 2, 'handoff', 'working'))

    def test_access_and_destination_come_from_the_record(self):
        parent = {'thread': 'p', 'mode': 'unrestricted', 'instance': 'fixture',
                  'model': 'fixture', 'effort': 'high', 'cwd': '/tmp'}
        saved = {**parent, 'thread': 'child', 'side': {'thread': 'p'}}
        self.assertTrue(side.like_parent(saved, parent))
        self.assertFalse(side.like_parent(saved, {**parent, 'thread': 'another'}))
        for field in ('mode', 'model', 'effort', 'cwd', 'instance'):
            self.assertFalse(side.like_parent({**saved, field: 'changed'}, parent))

    def test_copy_evidence_checks_the_source_destination_and_branch_even_if_the_cwd_matches(self):
        parent = dict(thread='p', mode='ask-first', instance='fixture', model='fixture', effort='high',
                      cwd='/copy', copy_id='c-one', copy_path='/copy', copy_source='/book',
                      copy_branch='edition')
        child = dict(parent, thread='child', side={'thread': 'p'})
        self.assertTrue(side.like_parent(child, parent))
        for field in ('copy_id', 'copy_path', 'copy_source', 'copy_branch'):
            self.assertFalse(side.like_parent({**child, field: 'different'}, parent))
            self.assertFalse(side.like_parent({k: v for k, v in child.items() if k != field}, parent))

    def test_only_the_original_project_and_copy_in_the_list_prove_the_shared_destination(self):
        parent = dict(thread='p', project='p-one', copy_id='c-one')
        child = dict(parent, thread='child')
        expected = ('p', 'child', 'p-one', 'c-one')
        self.assertTrue(side.listed_in_copy([parent, child], *expected))
        for change in (dict(project='other'), dict(copy_id='other'), dict(copy_removed=True)):
            self.assertFalse(side.listed_in_copy([parent, {**child, **change}], *expected))
            self.assertFalse(side.listed_in_copy([{**parent, **change}, child], *expected))
