import copy
import json
import unittest
from unittest.mock import Mock, call, patch

import desktop_check
import stub_model
from desktop_session import qmp_keys_for_text
from scenarios import project_desktop as projects


class ProjectDesktop(unittest.TestCase):
    def setUp(self):
        self.session = Mock()
        self.session.wait.side_effect = self.wait
        self.session.check.side_effect = lambda name, passed, *_: self.assertTrue(passed, name)
        self.stub = Mock(session=self.session)

    def wait(self, name, probe, **_):
        value = probe()
        self.assertTrue(value, name)
        return value

    def test_only_project_desktop_checks_the_real_build_then_runs_the_script(self):
        programs = ['crowbaros-shell', 'crowbar-compositor', 'crowbar-lever', 'crowbar-agent',
                    'crowbar-launcher', 'crowbar', 'crowbaros-files', 'crowbaros-editor', 'crowbaros-viewer']
        built = {program: 'digest-' + program for program in programs}
        self.session.run.return_value = '\n'.join(f'{built[p]}  /usr/local/bin/{p}' for p in programs)
        run = desktop_check.ONLY['project-desktop']
        with patch.object(desktop_check, 'unlock_desktop') as unlock, patch.object(projects, 'run') as exercise:
            run(self.session, built)
            unlock.assert_called_once_with(self.session)
            exercise.assert_called_once_with(self.session)
            self.session.run.return_value = self.session.run.return_value.replace('digest-crowbaros-editor', 'stale')
            with self.assertRaisesRegex(AssertionError, 'match the build'):
                run(self.session, built)
            exercise.assert_called_once()

    def test_script_uses_named_actions_and_the_two_live_personal_window_ids(self):
        cases = [(projects.OPEN, 'crowbar_apps_open_folder', {'app': 'files', 'path': projects.ATLAS}),
                 (projects.MOVE, 'crowbar_windows_move', {'window': 'editor', 'workspace': 2}),
                 (projects.READ, 'crowbar_read_terminal', {'id': 'foot', 'scope': 'visible'})]
        script = {'rules': projects.script()}
        for text, name, arguments in cases:
            self.assertTrue(qmp_keys_for_text(text))
            body = {'tools': [name], 'messages': [{'role': 'user', 'content': text}]}
            with patch('stub_model.Path.exists', return_value=True), \
                    patch('stub_model.Path.read_text', return_value=json.dumps(arguments)) as read:
                decision = stub_model.decide_response(script, body)
            self.assertEqual((decision['kind'], decision['name']), ('tool_call', name))
            self.assertEqual(json.loads(decision['arguments']), arguments)
            self.assertEqual(read.called, name != 'crowbar_apps_open_folder')
            body['messages'].append({'role': 'tool', 'content': 'Result'})
            self.assertIn('Result', stub_model.decide_response(script, body)['text'])

    def test_project_shortcuts_wait_until_the_drawer_is_shown_and_takes_the_keyboard(self):
        self.session.shell_log.side_effect = ['', 'SHELL launcher open=true']
        self.session.count.side_effect = [1, 1, 2, 2]
        self.session.snapshot.side_effect = [{'active': {'address': 'files'}}, {'active': {'address': ''}}]
        menu = {'drawer_up': True, 'inspected_project': 'p-a', 'controls': [{'id': 'project-files:p-a:0'}]}
        self.session.agent_view.return_value = menu

        def wait(name, probe):
            if 'saved project' in name:
                self.assertFalse(probe())
                self.assertFalse(probe())
            return self.wait(name, probe)

        self.session.wait.side_effect = wait
        self.assertEqual(projects.launcher(self.stub, 'atlas', 'p-a'), menu)
        self.assertEqual(self.session.type.call_args_list, [call('atlas'), call('details')])
        self.assertEqual(self.session.key.call_args_list, [call('meta_l'), call('tab'), call('ret')])

    def folder_menu(self, recover=True):
        rows = ['project-source:add-folder', 'project-new-thread:p-a', 'open-lever-settings', 'project-files:p-a:0',
                'project-terminal:p-a:0']
        if recover:
            rows.append('recover-folder:' + projects.ATLAS)
        rows.extend(['project-files:p-a:1', 'project-terminal:p-a:1', 'recover-folder:' + projects.MAPS])
        controls = [{'id': name, 'y': y} for y, name in enumerate(rows)]
        controls.insert(0, {'id': 'close', 'y': -1})
        menu = {'drawer_up': True, 'inspected_project': 'p-a', 'controls': controls[::-1]}
        self.session.agent_view.side_effect = [menu, {'drawer_up': False}, {'drawer_up': False}]

    def test_each_terminal_must_report_its_own_folder_and_take_the_keyboard(self):
        for index, folder, steps in [(0, projects.ATLAS, 4), (1, projects.MAPS, 7)]:
            with self.subTest(folder=folder):
                self.session.key.reset_mock()
                self.folder_menu()
                before = {'clients': [{'address': 'existing', 'class': 'foot'}]}
                started = {'clients': before['clients'] + [{'address': 'new', 'class': 'foot'}]}
                focused = {'active': {'address': 'new'}}
                self.session.snapshot.side_effect = [before, started, focused, focused] * 2
                self.session.guest.ssh.return_value.stdout = folder + '\n'
                self.assertEqual(projects.open_folder(self.stub, 'p-a', index, 'terminal', folder, keyboard=True), 'new')
                self.assertEqual(self.session.key.call_args_list, [call('down')] * steps + [call('ret')] * 2)
                self.session.type.assert_called_with(f'pwd > {projects.ROOT}/pwd-{index}')
                self.session.agent_view.side_effect = None
                self.session.agent_view.return_value = {'drawer_up': False}
                self.session.guest.ssh.return_value.stdout = projects.BEACON + '\n'
                with self.assertRaisesRegex(AssertionError, 'terminal runs in'):
                    projects.open_folder(self.stub, 'p-a', index, 'terminal', folder)

    def test_keyboard_reaches_the_second_folder_with_or_without_a_recovery_action(self):
        for recover in [False, True]:
            with self.subTest(recover=recover):
                self.session.key.reset_mock()
                self.folder_menu(recover)
                files = {'address': 'files', 'class': 'com.crowbaros.Files', 'title': 'Files — ' + projects.MAPS}
                focused = {'active': files}
                self.session.snapshot.side_effect = [{'clients': []}, {'clients': [files]}, focused, focused]
                projects.open_folder(self.stub, 'p-a', 1, 'files', projects.MAPS, keyboard=True)
                self.assertEqual(self.session.key.call_args_list, [call('down')] * (5 + recover) + [call('ret')])

    def test_a_matching_title_on_an_old_or_agent_window_cannot_prove_a_personal_launch(self):
        for address, owner, title in [('old', None, projects.MAPS), ('new', 'agent', projects.MAPS),
                                      ('new', None, projects.ATLAS)]:
            before = {'clients': [{'address': 'old'}]}
            client = dict(address=address, thread=owner, title='Files — ' + title)
            client['class'] = 'com.crowbaros.Files'
            self.session.snapshot.side_effect = [before, {'clients': [client]}]
            with self.assertRaisesRegex(AssertionError, 'chosen folder'):
                projects.open_folder(self.stub, 'p-a', 1, 'files', projects.MAPS)
            self.stub.click_control.assert_called_with('project-files:p-a:1', click=self.session.click)

    def test_the_launcher_must_focus_a_fresh_personal_files_window_at_the_match_without_sending(self):
        self.session.agent_view.return_value = {'drawer_up': False}
        files = {'address': 'new', 'class': 'com.crowbaros.Files', 'title': 'Files — ' + projects.MAPS}
        old = dict(files, address='old')
        before = {'clients': [old], 'active': old}

        def launch(window, *, focus='new', sent=False):
            self.session.snapshot.side_effect = [before, {'clients': [old, window], 'active': dict(window, address=focus)}]
            self.stub.stub_requests.side_effect = [[], [{'has_tools': True}] if sent else []]
            with patch.object(projects, 'capture'), patch.object(projects, 'search_launcher') as search:
                projects.open_matching_folder(self.stub)
                search.assert_called_once_with(self.session, '@field maps')

        launch(files)
        self.assertEqual(self.session.key.call_args_list, [call('tab'), call('down'), call('down'), call('ret')])
        for data in [dict(window=old, focus='old'), dict(window=files, focus='old'),
                     dict(window=dict(files, thread='agent')), dict(window=dict(files, title='Files — ' + projects.ATLAS)),
                     dict(window=files, sent=True)]:
            with self.subTest(data=data), self.assertRaisesRegex(AssertionError, 'Files opens'):
                launch(**data)

    @staticmethod
    def review():
        project = dict(id='p-a', primary=projects.ATLAS)
        thread = dict(thread='one', cwd=projects.ATLAS, project='p-a')
        return dict(drawer_up=True, projects=[project], draft='',
                    controls=[dict(id='project:p-a'), dict(id='staged-quote:2'), dict(id='send')],
                    state=dict(thread='one', threads=[thread], cwd=projects.ATLAS, list_view=False, sending=False,
                               loading=False, turns=[dict(message='First')]))

    def test_review_requires_the_exact_destination_and_one_unsent_quote(self):
        view = self.review()
        self.assertTrue(projects.in_review(view, projects.ATLAS, 'p-a', 'one'))
        self.assertFalse(projects.in_review(view, projects.BEACON, 'p-a', 'one'))
        self.assertFalse(projects.in_review(view, projects.ATLAS, 'p-b', 'one'))
        self.assertFalse(projects.in_review(view, projects.ATLAS, 'p-a', 'two'))
        for changed in [dict(sending=True), dict(loading=True), dict(list_view=True)]:
            self.assertFalse(projects.in_review(dict(view, state={**view['state'], **changed}), projects.ATLAS, 'p-a', 'one'))
        view['controls'].pop(1)
        self.assertFalse(projects.in_review(view, projects.ATLAS, 'p-a', 'one'))
        view['controls'] += [dict(id='staged-quote:1'), dict(id='staged-quote:3')]
        self.assertFalse(projects.in_review(view, projects.ATLAS, 'p-a', 'one'))
        self.assertTrue(projects.at_destination(view, projects.ATLAS, 'p-a'))
        view['state']['threads'][0]['project'] = 'p-b'
        self.assertFalse(projects.at_destination(view, projects.ATLAS, 'p-a'))

    def drive_quote(self, *, early=False, extra=False, window='editor', path=projects.NOTES,
                    comment='Review the Editor reference'):
        self.session.key.reset_mock()
        self.session.snapshot.side_effect = [{'active': {'address': 'editor'}}, {'active': {'address': ''}}]
        view = self.review()
        sent = copy.deepcopy(view)
        message = (f'From Editor (window id: {window}, app_id: com.crowbaros.Editor, file: {path}:2):'
                   f'\n> The crossing\n\n{comment}')
        if extra:
            message += '\n> Other words'
        sent['state']['turns'].append(dict(message=message, state=dict(kind='done')))
        self.session.agent_view.side_effect = [view, sent]
        request = dict(has_tools=True, prompt=message)
        self.stub.stub_requests.side_effect = [[], [request] if early else [], [request]]
        with patch.object(projects, 'capture'):
            return projects.quote(self.stub, {projects.ATLAS: 'p-a'}, projects.ATLAS, 'editor', 'Editor',
                                  'The crossing', '10', thread='one')

    def test_review_precedes_send_and_the_prompt_must_match_its_source(self):
        self.assertEqual(self.drive_quote(), 'one')
        self.assertEqual(self.session.key.call_args_list, [call('ctrl', 'shift', 'a'), call('ctrl', 'p'),
                                                           call('ret'), call('ctrl', 'ret'), call('ret')])
        with self.assertRaisesRegex(AssertionError, 'sends nothing'):
            self.drive_quote(early=True)
        for change in [dict(extra=True), dict(window='another'), dict(path=projects.NOTES.replace('  ', ' ')),
                       dict(comment='RReview the Editor reference'), dict(comment='')]:
            with self.assertRaisesRegex(AssertionError, 'exactly the quoted material'):
                self.drive_quote(**change)

    def test_the_files_quote_preserves_each_path_and_only_the_selected_paths(self):
        first, second = projects.FILES
        excerpt = '\n'.join(projects.FILES)
        message = f'From Files\n> {first}\n> {second}\n\nReview'
        self.assertTrue(projects.quoted_only(message, excerpt))
        for changed in [message.replace('  ', ' '), message.replace('\n> ', ' '), message + '\n> Unselected']:
            self.assertFalse(projects.quoted_only(changed, excerpt))

    def test_the_move_is_sent_by_pointer_once_typing_has_stopped(self):
        view = self.review()
        view['draft'] = ''
        sent = copy.deepcopy(view)
        sent['state']['turns'].append(dict(state=dict(kind='done')))
        self.session.agent_view.side_effect = [view, dict(view, draft=projects.MOVE), sent]
        actions = Mock()
        with patch('time.sleep') as pause:
            actions.attach_mock(pause, 'pause')
            actions.attach_mock(self.stub.click_control, 'click')
            projects.act(self.stub, 'one', projects.MOVE)
        self.session.key.assert_not_called()
        self.assertEqual(actions.mock_calls, [call.pause(5), call.click('send', click=self.session.click)])

    def test_show_window_must_reach_the_target_and_leave_the_exact_request_waiting(self):
        ask = dict(request='read', kind='use_window', target='map', state='waiting')
        turn = dict(share_requests=[ask])
        state = dict(thread='one', turns=[turn])
        self.stub.control.side_effect = projects.StubModelSession.control

        def inspect(window, **changes):
            self.session.snapshot.return_value = dict(active=dict(address=window))
            self.session.agent_view.side_effect = [dict(drawer_up=False),
                                                   dict(drawer_up=True, controls=[dict(id='share-answer:read:no')],
                                                        state={**state, **changes})]
            with patch.object(projects, 'capture'):
                projects.inspect_window(self.stub, 'one', ask)

        inspect('map')
        self.stub.click_control.assert_called_once_with('show-window:read', click=self.session.click)
        self.session.key.assert_called_once_with(*projects.AGENT_SUMMON)
        with self.assertRaisesRegex(AssertionError, 'requested terminal'):
            inspect('other')
        for change in [dict(thread='two'), dict(active_allowances=['a']), dict(active_uses=['a']),
                       dict(turns=[dict(turn, shares=['delivered'])]),
                       dict(turns=[dict(share_requests=[dict(ask, target='other')])]),
                       dict(turns=[dict(share_requests=[dict(ask, state='answered')])])]:
            with self.assertRaisesRegex(AssertionError, 'unanswered'):
                inspect('map', **change)

    def test_refusal_needs_a_real_denial_and_no_private_data_in_any_request(self):
        share = dict(state='answered', kind='use_window', target='terminal', answer='no')
        turn = dict(share_requests=[share])
        state = dict(turns=[turn])
        view = dict(state=state)
        request = dict(has_tools=True, prompt=projects.READ, tool_output='The person chose not to share the window.',
                       forbidden_found=False, history_tool_outputs=[])
        self.assertTrue(projects.refused(view, 'terminal', [request]))
        self.assertFalse(projects.refused(view, 'other', [request]))
        self.assertFalse(projects.refused(view, 'terminal', []))
        for change in [dict(forbidden_found=True), dict(history_tool_outputs=['<shared-terminal>']),
                       dict(prompt=projects.READ + ' ' + projects.HELD), dict(tool_output=None), dict(has_tools=False)]:
            self.assertFalse(projects.refused(view, 'terminal', [{**request, **change}]))
        for change in [dict(active_allowances=['a']), dict(active_uses=['a']),
                       dict(turns=[dict(turn, shares=['delivered'])]),
                       dict(turns=[dict(share_requests=[dict(share, answer='once')])])]:
            self.assertFalse(projects.refused(dict(state={**state, **change}), 'terminal', [request]))

    def test_project_conversations_require_the_exact_threads_with_no_extra_starts(self):
        first = dict(project='atlas', thread='index', conversation=True)
        second = dict(project='beacon', thread='notes', conversation=True)
        other = dict(project='atlas', thread='pdf')
        bindings = {'atlas': 'index', 'beacon': 'notes'}
        self.assertTrue(projects.bound_conversations([other, second, first], bindings))
        for rows in [[first, second], [first, second, other, other], [first, second, first],
                     [first, second, dict(other, conversation=True)],
                     [dict(first, project='beacon'), second, other],
                     [dict(first, conversation=False), second, dict(other, conversation=True)]]:
            with self.subTest(rows=rows):
                self.assertFalse(projects.bound_conversations(rows, bindings))

    def test_starting_the_goal_check_focuses_the_empty_message_box_before_typing(self):
        self.stub.control.side_effect = projects.StubModelSession.control
        self.session.agent_view.return_value = dict(controls=[dict(id='send', x=1224, y=910, w=28, h=28)])
        projects.start_goal_check(self.stub, 'Keep this map draft')
        self.session.assert_has_calls([call.click(1000, 858), call.type('Keep this map draft')])

    def test_goal_check_rejects_another_owner_turn_revision_order_or_draft(self):
        first = dict(goal='first', text='Check labels', done_when='All checked', stop_when='Before printing',
                     state='open', revision=3, change='reopen', actor='drawer')
        second = dict(goal='second', text='Use the south key', done_when=None, stop_when=None,
                      state='open', revision=2, change='edit', actor='terminal')
        expected = [first, second]
        rows = [dict(goal, turn=7, source='Check the maps') for goal in expected]
        page = dict(reply='project-goals', version=1, project='atlas', thread='maps', idle=True,
                    latest=dict(turn=7, message='Check the maps', shortened=False), goals=rows)

        def matches(**changes):
            return projects.goals_match({**page, **changes}, 'atlas', 'maps', 7, 'Check the maps', expected)

        self.assertTrue(matches())
        for change in [dict(thread='draft'), dict(project='beacon'), dict(idle=False), dict(goals=rows[::-1]),
                       dict(goals=rows + [rows[1]]), dict(next=3), dict(latest=None), dict(version=2)]:
            self.assertFalse(matches(**change))
        for field, value in [('goal', 'other'), ('revision', 1), ('text', 'Unsent draft'), ('turn', 1),
                             ('source', 'Elsewhere'), ('state', 'finished'), ('actor', 'drawer'),
                             ('stop_when', 'Unexpected'), ('change', 'add')]:
            self.assertFalse(matches(goals=[rows[0], {**rows[1], field: value}]), field)

    def test_review_needs_the_same_goal_order_source_and_result_in_both_clients(self):
        edit = dict(goal='g-key', revision=2)
        resumed = dict(goal='g-labels', revision=5)
        result = dict(thread='t-atlas', turn=9, state='done', revision=2, excerpt='South map key ready', answered=True)
        review = dict(kind='review', result=result, requests=[])
        waiting = dict(kind='waiting', requests=[])
        rows = {'g-key': review, 'g-labels': waiting}
        text = ('g-key\nReady to review\nSouth map key ready\ncrowbar-thread://t-atlas#turn-9-reply\n'
                'crowbar-thread://t-atlas#turn-7\ng-labels\n')

        def matches(status=rows, output=text):
            page = dict(thread='t-atlas', status=status)
            return projects.goal_review_matches(page, output, 't-atlas', 9, 7, edit, resumed)

        self.assertTrue(matches())
        for field, value in [('thread', 't-beacon'), ('turn', 8), ('revision', 1), ('state', 'working'),
                             ('excerpt', 'No answer'), ('answered', False)]:
            other = dict(review, result={**result, field: value})
            self.assertFalse(matches({**rows, 'g-key': other}))
        for other in [{}, {**rows, 'g-extra': review}, {**rows, 'g-labels': review},
                      {**rows, 'g-key': dict(review, requests=[{}])}]:
            self.assertFalse(matches(other))
        for other in [text.replace('turn-9-reply', 'turn-9'), text.replace('turn-7', 'turn-77'),
                      text.replace('Ready to review', 'Waiting'), 'g-labels\n' + text, text + projects.MAP_DRAFT]:
            self.assertFalse(matches(output=other))

    def test_the_script_holds_the_first_goals_tool_call_but_answers_the_other_goal(self):
        script = {'rules': projects.script()}

        def decision(message):
            return stub_model.decide_response(script, {'tools': ['crowbar_set_wait'],
                                                       'messages': [{'role': 'user', 'content': message}]})

        active = decision(projects.LABELS)
        self.assertEqual((active['kind'], active['name'], active['hold_until']),
                         ('tool_call', 'crowbar_set_wait', projects.RELEASE))
        self.assertEqual(json.loads(active['arguments']), dict(on='notification_arrived', repeat=True))
        self.assertEqual(decision(projects.KEY)['text'], 'South map key ready')
        self.assertEqual(decision(projects.LABELS + '\n' + projects.KEY)['text'], 'South map key ready')
        self.assertEqual(decision(projects.KEY + '\n' + projects.EAST_KEY)['text'], 'East map key ready')
        self.assertTrue(qmp_keys_for_text(projects.EAST_KEY))
        proof = decision(projects.WAIT_FOR_PROOF)
        self.assertEqual((proof['kind'], proof['name']), ('tool_call', 'crowbar_set_wait'))
        self.assertEqual(json.loads(proof['arguments']), dict(on='file_changed', path='proof.txt', note=projects.PROOF_NOTE))
        returned = decision('[A wait you set came: proof.txt changes.]')
        self.assertEqual(returned['text'], projects.PROOF_ANSWER)

    def test_the_proof_step_can_allow_only_the_expected_wait_once(self):
        args = dict(on='file_changed', path='proof.txt', note=projects.PROOF_NOTE)
        ask = dict(request='r-proof', state='waiting', title='crowbar_set_wait', detail=json.dumps(args),
                   answers=[dict(answer='once'), dict(answer='always')])

        def permission(*requests, thread='t-atlas', turn=11, message=projects.WAIT_FOR_PROOF):
            last = dict(turn=turn, message=message, requests=requests)
            return projects.proof_permission(dict(state=dict(thread=thread, turns=[last])), 't-atlas', 11)

        self.assertEqual(permission(ask), 'answer:r-proof:once')
        self.assertIsNone(permission(ask, thread='t-other'))
        self.assertIsNone(permission(ask, turn=10))
        self.assertIsNone(permission(ask, message=projects.LABELS))
        self.assertIsNone(permission(ask, ask))
        for change in [dict(title='crowbar_read_terminal'), dict(state='answered'),
                       dict(answers=[dict(answer='always')]), dict(detail=json.dumps(dict(args, repeat=True))),
                       dict(detail=json.dumps(dict(args, path='different.txt')))]:
            self.assertIsNone(permission({**ask, **change}))

    def test_proof_return_requires_one_observation_in_the_right_folder_and_the_exact_turn(self):
        work = dict(thread='t-book', revision=4, source_turn=3, return_turn=4, wait='w-map',
                    folder=projects.ATLAS, state='returned', observed='proof.txt · created · 9 bytes.')
        status = 'w-map Returned · Observed · proof.txt · 9 bytes crowbar-thread://t-book#turn-4'

        def matches(rows, state='open', text=status):
            return projects.proof_return(dict(state=state, continuations=rows), 't-book', 'w-map', 3, text)

        self.assertTrue(matches([work]))
        self.assertFalse(matches([work, work]))
        self.assertFalse(matches([work], state='finished'))
        self.assertFalse(matches([work], text=status.replace('turn-4', 'turn-3')))
        for change in [dict(source_turn=4), dict(return_turn=3), dict(thread='t-other'), dict(revision=3),
                       dict(copy='c-map'), dict(folder=projects.BEACON), dict(state='pending'), dict(observed='')]:
            self.assertFalse(matches([{**work, **change}]), change)

    def test_routed_work_must_keep_the_actual_destination_and_review_every_superseded_turn(self):
        place = dict(thread='t-maps', instance='reviewer', mode='ask-first')

        def route(revision, turn):
            return dict(destination=dict(thread=place['thread'], turn=turn), source_turn=turn, state='done',
                        revision=revision, sent=True, instance=place['instance'], mode=place['mode'])

        new = route(3, 9)
        old = dict(route(2, 8), review=True)

        def matches(routes, earlier=False):
            return projects.goal_routes_match(dict(routes=routes, earlier_routes=earlier), place,
                                              [(3, 9, False), (2, 8, True)])

        self.assertTrue(matches([new, old]))
        self.assertFalse(matches([new, old], True))
        for routes in [[], [old], [old, new], [new, old, old], [dict(new, review=True), old]]:
            self.assertFalse(matches(routes))
        for change in [dict(destination=dict(thread='t-other', turn=8)), dict(destination=new['destination']),
                       dict(revision=1), dict(source_turn=7), dict(instance='other'), dict(mode='full-access'),
                       dict(copy='c-1'), dict(independent=True), dict(task='task-1'), dict(review=False),
                       dict(state='working'), dict(sent=False), dict(uncertain=True)]:
            self.assertFalse(matches([new, {**old, **change}]), change)

    def test_the_scoped_stop_requires_exactly_the_expected_prompts_without_private_or_late_work(self):
        active = dict(prompt=projects.LABELS, decision='tool_call', forbidden_found=False, tool_output=None)
        other = dict(active, prompt=projects.KEY, decision='text')
        self.assertTrue(projects.only_goal_prompts([active, other]))
        for requests in [[], [active], [active, other, other], [other, active],
                         [active, dict(other, tool_output='wait accepted')], [dict(active, decision='text'), other],
                         [dict(active, forbidden_found=True), other],
                         [active, dict(other, prompt=projects.DROPPED + '\n' + projects.KEY)],
                         [active, dict(other, prompt=projects.MAP_DRAFT + '\n' + projects.KEY)]]:
            self.assertFalse(projects.only_goal_prompts(requests))

    def test_busy_work_must_belong_to_the_right_goal_and_keep_its_original_source(self):
        scope = dict(turn=8, queued=1, groups=0, working=0, starting=0, waits=0, reports=0, background=0)
        goals = [dict(goal='first', revision=3, scope=scope), dict(goal='second', revision=2, scope=None)]
        rows = [dict(goal, turn=7, source='Check the maps') for goal in goals]
        page = dict(reply='project-goals', version=1, project='atlas', thread='maps', idle=False,
                    latest=dict(turn=8, message=projects.LABELS, shortened=False), goals=rows)

        def matches(**changes):
            return projects.goals_match({**page, **changes}, 'atlas', 'maps', 7, 'Check the maps', goals,
                                        idle=False, latest=(8, projects.LABELS))

        self.assertTrue(matches())
        self.assertFalse(matches(idle=True))
        self.assertFalse(matches(latest=dict(turn=7, message='Check the maps', shortened=False)))
        self.assertFalse(matches(goals=[dict(rows[0], turn=8), rows[1]]))
        self.assertFalse(matches(goals=[dict(rows[0], scope=None), dict(rows[1], scope=scope)]))
        self.assertFalse(matches(goals=[dict(rows[0], scope=dict(scope, queued=2)), rows[1]]))

    def test_returning_to_the_draft_reveals_its_project_only_if_folded(self):
        for folded in [True, False]:
            with self.subTest(folded=folded):
                self.stub.click_control.reset_mock()
                self.stub.control.side_effect = projects.StubModelSession.control
                heading = 'project-disclosure:beacon'
                listing = dict(drawer_up=True, state=dict(list_view=True), controls=[dict(id=heading), dict(id='new-thread-in:beacon')])
                expanded = dict(listing, controls=listing['controls'] + [dict(id='project-details:beacon'), dict(id='draft:1')])
                state = dict(cwd=projects.BEACON, thread=None, turns=[], threads=[{}, {}, {}])
                draft = dict(draft=projects.HELD, controls=[], state=state)
                self.session.agent_view.return_value = listing if folded else expanded

                def open_row(control, **_):
                    self.session.agent_view.return_value = expanded if control == heading else draft

                self.stub.click_control.side_effect = open_row
                self.stub.stub_requests.return_value = []
                with patch.object(projects, 'capture'):
                    projects.restore_draft(self.stub, 'beacon')
                actions = ([heading] if folded else []) + ['draft:1']
                self.assertEqual(self.stub.click_control.call_args_list,
                                 [call(action, click=self.session.click) for action in actions])
