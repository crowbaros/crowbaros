import unittest
from unittest.mock import Mock, patch

import desktop_check
from scenarios import linked_goals, linked_projects


class LinkedProjects(unittest.TestCase):
    def test_only_a_fresh_matching_build_reaches_the_drawer(self):
        session = Mock()
        session.check.side_effect = lambda label, ok: self.assertTrue(ok, label)
        built = {name: 'digest-' + name for name in ('crowbaros-shell', 'crowbar-compositor', 'crowbar-lever',
                                                     'crowbar-agent', 'crowbar-launcher')}
        session.run.return_value = '\n'.join(f'{digest}  /usr/local/bin/{name}' for name, digest in built.items())
        for name, scenario in [('linked-projects', linked_projects), ('linked-goals', linked_goals)]:
            with (self.subTest(name=name), patch.object(desktop_check, 'unlock_desktop'),
                  patch.object(scenario, 'run') as run):
                route = desktop_check.ONLY[name]
                route(session, built)
                for program in built:
                    with self.assertRaises(AssertionError):
                        route(session, {**built, program: 'other'})
                run.assert_called_once_with(session)

    def test_already_paired_guests_never_open_a_route(self):
        session = Mock()
        with (patch.object(linked_projects.side, 'scripted_codex'),
              patch.object(linked_projects.drafts, 'open_drawer'),
              patch.object(linked_projects.side, 'person', return_value={'local': {'id': 'existing'}}),
              patch.object(linked_projects, 'owner') as owner):
            for route in (linked_projects, linked_goals):
                with self.subTest(route=route), self.assertRaisesRegex(RuntimeError, 'disposable'):
                    route.run(session)
            owner.assert_not_called()

    def test_follow_up_stop_uses_the_qemu_page_down_key_until_the_control_is_visible(self):
        session = Mock()
        visible = Mock(side_effect=[False, True])
        with patch.object(linked_goals.time, 'sleep'):
            linked_goals.reveal(session, visible)
        session.key.assert_called_once_with('pgdn')
        self.assertEqual(visible.call_count, 2)

    def test_the_goal_needs_a_recorded_check_on_the_bound_remote_turn(self):
        goal = dict(goal='goal', revision=1, place=dict(folder='/Book'))
        view = dict(state='done', machine=dict(id='owner'), check='finished', goal=goal, child=dict(turn=1))
        paired = dict(view=view, revision=1, excerpt='Read the findings')

        def reported(task):
            return linked_goals.reported(task, 'goal', 'owner', '/Book')

        self.assertTrue(reported(dict(paired=paired)))
        self.assertFalse(reported(dict(paired=paired, child=dict(turn=1))))
        for change in (dict(check=None), dict(check='failed'), dict(state='working'), dict(child=dict(turn=2)),
                       dict(machine=dict(id='origin')), dict(goal=dict(goal, revision=2)),
                       dict(goal=dict(goal, place=dict(folder='/Other'))), dict(goal=dict(goal, copy=dict(id='draft')))):
            with self.subTest(change=change):
                self.assertFalse(reported(dict(paired=dict(paired, view=view | change))))

    def test_the_remote_check_needs_exactly_the_submitted_messages_finished_in_order_on_the_owner(self):
        folder = '/work/Book'
        messages = ['First', 'Next']
        turns = [dict(state='done', message=m) for m in messages]
        record = dict(instance='fixture', cwd=folder, turns=turns)
        self.assertTrue(linked_projects.owned(record, folder, messages))
        for change in (dict(instance='other'), dict(cwd='/other/Book'), dict(turns=turns[:1]),
                       dict(turns=list(reversed(turns))), dict(turns=turns + turns),
                       dict(turns=[turns[0], dict(turns[1], state='working')])):
            self.assertFalse(linked_projects.owned(record | change, folder, messages))
