import unittest
from unittest.mock import Mock, patch

import desktop_check
from scenarios import project_organization as organization
from scenarios import project_timing


class ProjectOrganization(unittest.TestCase):
    def test_the_focused_check_runs_the_small_fixture_on_a_verified_drawer_with_the_scripted_model(self):
        session = Mock()
        built = Mock()
        threads = [dict(thread='old')]
        projects = [dict(id='one'), dict(id='two')]
        session.agent_view.return_value = dict(drawer_up=True, projects=projects, state=dict(
            connected=True, threads=threads, models_chosen=True, models=[dict(id='stub/stub-1')]))
        session.wait.side_effect = lambda _, probe: probe()
        with (patch.object(desktop_check, 'unlock_desktop') as unlock,
              patch.object(desktop_check, 'check_programs') as check,
              patch.object(organization, 'StubModelSession') as factory,
              patch.object(project_timing, 'seed', return_value=(2, threads)) as seed,
              patch.object(organization, 'exercise') as exercise):
            desktop_check.ONLY['project-organization'](session, built)
            stub = factory.return_value.__enter__.return_value
        unlock.assert_called_once_with(session)
        self.assertEqual(check.call_args.args[:2], (session, built))
        self.assertIn('crowbar-lever', check.call_args.args[2])
        factory.assert_called_once_with(session, tmp=project_timing.ROOT, seed_clipboard=False)
        stub.write_opencode_cfg.assert_called_once_with(include_spare=False)
        stub.refresh_lever_models.assert_called_once_with()
        seed.assert_called_once_with(stub, 'small', False)
        exercise.assert_called_once_with(stub, *projects, threads)

    def test_scope_order_and_paging_are_measured_on_screen_including_duplicate_and_unexpected_rows(self):
        paths, rows = project_timing.fixture('small')
        for path in paths:
            ids = [key for key, _, folder, _ in rows if path == folder]
            matches = [key for key, title, folder, _ in rows if path == folder and '001' in title]
            self.assertEqual(matches[-5:], ids[5:])
            self.assertTrue(any(folder != path and '001' in title for _, title, folder, _ in rows))
            shown = ['project-heading:one', *['thread:' + key for key in ids[:5]], 'show-more:one', 'all-projects']

            def valid(controls):
                bounds = [dict(id=key, y=20 * i) for i, key in enumerate(controls)]
                view = dict(state=dict(list_view=True), controls=bounds[::-1])
                return organization.listing(view, ['one'], ids[:5], focused=True, more=True)

            self.assertTrue(valid(shown))
            for bad in [shown[::-1], shown[:-1], shown[:-2] + shown[-1:], shown[1:],
                        shown + shown[1:2], shown + ['project-heading:two'], shown + ['thread:' + ids[-1]]]:
                self.assertFalse(valid(bad))

    def test_restart_requires_the_selection_and_keyboard_row_to_survive_independently(self):
        place = dict(expanded=['one'], pages={'one': 1}, focus='thread:last', filter='')
        history = dict(list=place, focused='one', manual=['two', 'one'], selected={'Thread': 'older'})
        record = dict(active=None, listed=True, history=history)

        def valid(changes):
            return organization.saved(dict(record, history=dict(history, **changes)), 'one', 'two', 'older', 'last')

        self.assertTrue(valid({}))
        for change in [dict(focused='two'), dict(manual=None), dict(selected={'Thread': 'last'}),
                       dict(list=dict(place, focus='thread:older')), dict(list=dict(place, expanded=[])),
                       dict(list=dict(place, pages={})), dict(list=dict(place, filter='001'))]:
            self.assertFalse(valid(change))
