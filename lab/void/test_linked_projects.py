import unittest
from unittest.mock import Mock, patch

import desktop_check
from scenarios import linked_projects


class LinkedProjects(unittest.TestCase):
    def test_only_a_fresh_matching_build_reaches_the_drawer(self):
        session = Mock()
        session.check.side_effect = lambda label, ok: self.assertTrue(ok, label)
        built = {name: 'digest-' + name for name in ('crowbaros-shell', 'crowbar-compositor', 'crowbar-lever',
                                                     'crowbar-agent', 'crowbar-launcher')}
        session.run.return_value = '\n'.join(f'{digest}  /usr/local/bin/{name}' for name, digest in built.items())
        with patch.object(desktop_check, 'unlock_desktop'), patch.object(linked_projects, 'run') as run:
            route = desktop_check.ONLY['linked-projects']
            route(session, built)
            for name in built:
                with self.assertRaises(AssertionError):
                    route(session, {**built, name: 'other'})
            run.assert_called_once_with(session)

    def test_already_paired_guests_never_open_a_route(self):
        session = Mock()
        with (patch.object(linked_projects.side, 'scripted_codex'),
              patch.object(linked_projects.drafts, 'open_drawer'),
              patch.object(linked_projects.side, 'person', return_value={'local': {'id': 'existing'}}),
              patch.object(linked_projects, 'owner') as owner):
            with self.assertRaisesRegex(RuntimeError, 'disposable'):
                linked_projects.run(session)
            owner.assert_not_called()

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
