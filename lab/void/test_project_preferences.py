import unittest
from unittest.mock import Mock, call, patch

import desktop_check
from scenarios import project_preferences as check
from scenarios.agent_threads import StubModelSession


class ProjectPreferences(unittest.TestCase):
    def setUp(self):
        self.first = dict(id='p-first', name='Books', primary='/first/Books')
        self.second = dict(id='p-second', name='Books', primary='/second/Books')
        self.session = Mock()
        self.session.check.side_effect = lambda label, ok: self.assertTrue(ok, label)
        self.session.wait.side_effect = self.wait
        self.stub = Mock(session=self.session, person='person')
        self.stub.control = StubModelSession.control
        self.stub.listed = StubModelSession.listed
        self.capture = self.enterContext(patch.object(check, 'photograph'))

    def wait(self, label, probe, **kwargs):
        value = probe()
        self.assertTrue(value, label)
        return value

    def test_a_fresh_build_of_both_apps_is_required_for_the_short_path(self):
        app = 'crowbaros-lever-settings'
        programs = ['crowbaros-shell', 'crowbar-compositor', 'crowbar-lever', app, 'crowbar-launcher']
        built = {name: f'digest-{name}' for name in programs}
        self.session.run.return_value = '\n'.join(f'{built[name]}  /usr/local/bin/{name}' for name in programs)
        with patch.object(desktop_check, 'unlock_desktop') as unlock, patch.object(check, 'run') as run:
            route = desktop_check.ONLY['project-preferences']
            route(self.session, built)
            unlock.assert_called_once_with(self.session)
            run.assert_called_once_with(self.session)
            with self.assertRaisesRegex(AssertionError, 'Lever Settings'):
                route(self.session, {**built, app: 'another-version'})
            run.assert_called_once()

    def configure(self, *, wrong_target=False, wrong_return=False, wrong_limit=False, lost_cpu=False, preceding=11):
        session = self.session
        owner = self.first if wrong_limit else self.second
        cpu = dict(projects={owner['id']: dict(maximum=25)})
        memory = dict(projects={owner['id']: dict(maximum=256)})
        cpu_only = dict(delegation=dict(resources=dict(cpu_percent=cpu)))
        self.stub.stub_requests.return_value = []
        session.ask_framed.side_effect = [
            dict(models=[dict(id=check.STUB), dict(id=check.SPARE)]),
            dict(efforts=[dict(id='low'), dict(id='medium'), dict(id='high')]),
            cpu_only, dict(delegation=dict(resources=dict(cpu_percent=cpu, memory_mib=memory))),
            {} if lost_cpu else cpu_only, {},
        ]
        session.snapshot.side_effect = [dict(active={'class': check.lever_settings.APP_ID}),
                                         dict(clients=[]), dict(active=dict(address=''))]

        def saved(**start):
            projects = [self.first, dict(self.second, start=start)]
            if wrong_target:
                projects = [dict(self.first, start=start), self.second]
            return dict(projects=projects)

        final = dict(instance='opencode', model=check.SPARE, effort='high')
        session.agent_view.side_effect = [
            dict(controls=[dict(id='project-options:p-second')]),
            dict(controls=[dict(id='project-options:p-second'), dict(id='thread-menu:project-settings'),
                           *[dict(id=f'thread-menu:item-{n}') for n in range(preceding)]]),
            saved(instance='opencode'), saved(instance='opencode', model=check.SPARE),
            saved(**final), saved(**final, mode='ask-first'), saved(**final),
            dict(state=dict(list_view=True)),
            dict(state=dict(cwd=(self.first if wrong_return else self.second)['primary'])),
        ]
        check.configure(self.stub, self.second, self.first)

    def test_menu_and_keyboard_follow_the_actual_folder_offer_and_reset_one_choice(self):
        self.configure()
        self.assertEqual(self.session.key.call_args_list,
                         [call('ctrl', 'l'), call('down'), call('down'), call('shift', 'f10')] + [call('down')] * 11 + [call('ret'), call('tab')]
                         + [key for tabs in [2, 3, 4, 2] for key in [call('tab'), call('ret'), *[call('tab')] * tabs, call('ret')]]
                         + [call('ret'), call('tab'), call('ret'), call('tab')]
                         + [call('tab'), call('ret'), *[call('tab')] * 3, call('ret')] * 2
                         + [call('ret'), call('tab'), call('ret'), call('shift', 'tab'), call('ret'), call('tab'), call('ret')]
                         + [call('esc'), call('meta_l', 'l'), call('ctrl', 'shift', 'n')])
        calls = self.session.ask_framed.call_args_list
        self.assertEqual([c.args[1]['cwd'] for c in calls[:2]], ['/second/Books'] * 2)
        self.assertEqual([c.args[1] for c in calls[2:]], [{'op': 'instances'}] * 4)
        checks = [c.args[0] for c in self.session.check.call_args_list]
        self.assertEqual(checks[1:5], ['only the selected project saves 25% CPU',
                                      'only the selected project saves 256 MiB of memory',
                                      'resetting memory preserves the CPU override',
                                      'both project limits inherit again'])
        frames = [c.args[1].split('-')[0] for c in self.capture.call_args_list]
        self.assertEqual(frames, [f'{i:02}' for i in range(1, 9)] + ['08a', '08b', '08c'])

    def test_a_shorter_menu_still_reaches_its_last_entry(self):
        self.configure(preceding=5)
        self.assertEqual(self.session.key.call_args_list[4:10], [call('down')] * 5 + [call('ret')])

    def test_a_namesake_cannot_take_the_edit_or_the_returning_keyboard(self):
        with self.assertRaisesRegex(AssertionError, 'second project saves'):
            self.configure(wrong_target=True)
        with self.assertRaisesRegex(AssertionError, 'only the selected project saves 25% CPU'):
            self.configure(wrong_limit=True)
        with self.assertRaisesRegex(AssertionError, 'resetting memory preserves'):
            self.configure(lost_cpu=True)
        with self.assertRaisesRegex(AssertionError, 'same heading'):
            self.configure(wrong_return=True)

    def exercise(self, *, extra=False, changed=False, lost=False):
        one = 'read the first chapter'
        two = 'review the next chapter'

        def draft(text, project, models, **state):
            return dict(draft=text, state=dict(cwd=project['primary'], models=[dict(id=m) for m in models], **state))

        def answer(tid, text, model, effort):
            return draft('', self.second, [], thread=tid, model=model, mode='full-access', effort=effort,
                         turns=[dict(message=text, state=dict(kind='done'))],
                         threads=[dict(thread=tid, project=self.second['id'])])

        refused = draft('' if lost else two, self.first, [check.STUB], error=f'{check.SPARE} is unavailable')
        self.session.agent_view.side_effect = [
            dict(controls=[dict(id='picker-settings')]),
            draft(one, self.second, []), answer('a', one, check.SPARE, 'high'),
            draft('', self.second, []), dict(list=dict(items=['choice:' + check.SPARE])),
            draft('/effort ', self.second, [], pending_model=check.SPARE),
            dict(list=dict(items=['choice:high'])), draft('', self.second, [], pending_effort='high'),
            draft(two, self.first, [check.STUB]), refused, refused, refused,
            draft(two, self.first, [check.STUB], pending_model=check.STUB), dict(controls=[]),
            draft(two, self.second, [check.STUB, check.SPARE]), answer('b', two, check.STUB, None),
            dict(state=dict(list_view=True), controls=[dict(id='project-disclosure:p-second'), dict(id='new-thread-in:p-second')]),
            dict(controls=[dict(id='project-details:p-second')]),
            answer('a', one, check.SPARE, 'low' if changed else 'high'),
        ]
        start = dict(has_tools=True, model='spare-1', effort='high', prompt=one)
        retry = dict(has_tools=True, model='stub-1', prompt=two)
        self.stub.stub_requests.side_effect = [[start], [start, retry] if extra else [start], [start, retry], [start, retry]]
        check.exercise(self.stub, self.second, self.first)
        self.assertEqual([c.args[0] for c in self.stub.click_control.call_args_list[-2:]],
                         ['project-disclosure:p-second', 'thread:a'])

    def test_the_refusal_preserves_the_draft_and_the_original_thread_keeps_its_effort(self):
        self.exercise()
        self.assertEqual([c.args[1][:2] for c in self.capture.call_args_list], [f'{i:02}' for i in range(9, 14)])
        for failure in ['lost', 'extra', 'changed']:
            label = 'existing thread' if failure == 'changed' else 'refusal kept'
            with self.subTest(failure=failure), self.assertRaisesRegex(AssertionError, label):
                self.exercise(**{failure: True})

    def test_a_capture_waits_for_the_changing_menu_to_settle(self):
        self.doCleanups()
        self.session.region.side_effect = [bytes(320), bytes([255]) * 320, bytes([255]) * 319 + bytes(1)]
        self.session.wait.side_effect = lambda label, probe, **_: self.assertEqual(
            [probe(), probe(), probe()], [False, False, True], label)
        check.photograph(self.session, '04-model', settings=True)
