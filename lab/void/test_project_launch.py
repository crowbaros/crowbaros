import unittest
from unittest.mock import Mock, patch

import desktop_check
from scenarios import project_launch


class ProjectLaunch(unittest.TestCase):
    def test_the_desktop_route_checks_the_terminal_client_and_the_drawer(self):
        session = Mock()
        session.check.side_effect = lambda label, ok: self.assertTrue(ok, label)
        built = {name: 'digest-' + name for name in ('crowbaros-shell', 'crowbar-compositor', 'crowbar-lever',
                                                     'crowbar-agent', 'crowbar-launcher')}
        session.run.return_value = '\n'.join(f'{digest}  /usr/local/bin/{name}' for name, digest in built.items())
        with patch.object(desktop_check, 'unlock_desktop'), patch.object(project_launch, 'run') as run:
            route = desktop_check.ONLY['project-launch']
            route(session, built)
            run.assert_called_once_with(session)
            for key in ('crowbaros-shell', 'crowbar-agent', 'crowbar-lever'):
                with self.assertRaises(AssertionError):
                    route(session, {**built, key: 'wrong-version'})
            run.assert_called_once()

    def test_a_plain_reply_counts_only_in_the_open_thread_with_one_finished_message(self):
        turn = dict(message='Check the ending', state=dict(kind='done'))
        state = dict(turns=[turn], thread='t-one', loading=False, list_view=False)
        view = dict(state=state, drawer_up=True, controls=[dict(id='reply-copy:1')])
        self.assertTrue(project_launch.completed(view, 'Check the ending'))
        self.assertFalse(project_launch.completed(view, 'Other message'))
        for turns in ([], [turn, turn], [dict(turn, state=dict(kind='working'))]):
            self.assertFalse(project_launch.completed(dict(view, state=dict(state, turns=turns)), 'Check the ending'))

    def test_terminal_replay_needs_one_known_thread_no_focus_change_and_the_same_link(self):
        link = '[Review](crowbar-thread://t-garden)'
        threads = [dict(thread=name) for name in ('source', 'books', 'garden', 't-garden')]

        def replay(retry=link, saved=threads, drawer=False, focus='terminal'):
            stub = Mock()
            stub.crowbar_agent.side_effect = ['Use crowbar-agent projects', link, retry]
            session = stub.session
            session.check.side_effect = lambda label, ok: self.assertTrue(ok, label)
            session.wait.side_effect = lambda label, probe: self.assertTrue(probe(), label)
            session.agent_view.return_value = dict(drawer_up=drawer, state=dict(threads=saved))
            session.snapshot.return_value = dict(active=dict(address=focus))
            project_launch.terminal_launch(stub, 'terminal')
            self.assertEqual(stub.crowbar_agent.call_args_list[-1], stub.crowbar_agent.call_args_list[-2])

        replay()
        for changes in [dict(retry=link.replace('garden', 'other')), dict(saved=threads + [dict(thread='extra')]),
                        dict(saved=threads[:-1] + [dict(thread='wrong')]), dict(drawer=True), dict(focus='other')]:
            with self.subTest(changes=changes), self.assertRaises(AssertionError):
                replay(**changes)
