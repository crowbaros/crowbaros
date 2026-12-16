from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import MagicMock, Mock, call, patch

import desktop_check
from desktop_session import AGENT_TERMINAL_SETUP, CANVAS
import guest
from scenarios import agent_threads, drawer


class FocusedDrawer(unittest.TestCase):
    def setUp(self):
        self.session = Mock()
        self.session.work = Path('run')
        self.session.check.side_effect = lambda name, passed, *_: self.assertTrue(passed, name)
        self.session.person.return_value = ('person', '/home/person')
        self.session.snapshot.return_value = {'active': {'class': 'foot', 'address': 'terminal'}}

    def capture(self, frames, **kwargs):
        def wait(name, probe, timeout):
            for _ in frames[:-1]:
                self.assertFalse(probe(), name)
            return probe()

        self.session.wait.side_effect = wait
        with patch.object(guest, 'png_pixels', side_effect=[(1280, 960, rows) for rows in frames]):
            return drawer.frame(self.session, 'stage', **kwargs)

    def test_waits_for_two_matching_frames_after_a_blank_stale_or_partial_drawer(self):
        dark = bytes(channel + 1 for channel in CANVAS['dark']) * 1280
        text = bytes((250, 250, 250)) * 1280
        old = [dark] * 800 + [text] * 160
        new = [dark] * 600 + [text] * 360
        partial = [dark] * 601 + [text] * 359
        blink = [*new[:-1], text[:-60] + dark[-60:]]
        self.session.snapshot.return_value = {'active': {'address': ''}}
        self.session.agent_view.return_value = {'drawer_up': True, 'drawer_output': 'Virtual-1'}
        result = self.capture([[dark] * 960, old, old, partial, new, blink],
                              previous=[row[853 * 3:] for row in old[24:]])
        self.assertEqual(result, [row[853 * 3:] for row in blink[24:]])

    def test_a_partly_dismissed_drawer_must_finish_sliding_away(self):
        dark = bytes(CANVAS['dark']) * 1280
        wall = bytes((120, 140, 150)) * 1280
        partial = [wall] * 900 + [dark] * 60
        away = [wall] * 960
        self.session.agent_view.return_value = {'drawer_up': False}
        result = self.capture([partial, partial, away, away], terminal='terminal')
        self.assertEqual(result, [wall[853 * 3:]] * 936)

    def test_a_done_turn_with_stop_still_on_screen_is_not_the_finished_answer(self):
        view = dict(drawer_up=True, controls=[dict(id='copy:md-1-3'), dict(id='stop')],
                    state=dict(thread='one', list_view=False, turns=[dict(state=dict(kind='done'))]))
        self.assertFalse(drawer.completed(view))
        view['controls'].pop()
        self.assertTrue(drawer.completed(view))

    def test_dismissing_the_drawer_must_return_focus_to_the_same_window(self):
        away = [bytes((40, 44, 50)) * 1280] * 960
        self.session.agent_view.return_value = {'drawer_up': False}
        with self.assertRaisesRegex(AssertionError, 'same terminal'):
            self.capture([away, away], terminal='another-window')

    def test_the_short_path_starts_the_stub_without_seeding_the_clipboard(self):
        self.session.snapshot.return_value = {'clients': []}
        self.session.wait.return_value = '1234'
        self.session.work = MagicMock()
        with agent_threads.StubModelSession(self.session, seed_clipboard=False) as stub:
            self.assertEqual(stub.port, '1234')
        self.session.as_app.assert_not_called()

    def drive(self, *, sends=1, reopened='one', leave=True, late=False, project=None):
        session = self.session
        programs = ['crowbaros-shell', 'crowbar-compositor', 'crowbar-lever', 'crowbar-launcher']
        built = {name: f'digest-{name}' for name in programs}
        session.run.return_value = '\n'.join(f'{built[name]}  /usr/local/bin/{name}' for name in programs)

        def wait(name, probe, **kwargs):
            value = probe()
            self.assertTrue(value, name)
            return value

        session.wait.side_effect = wait
        idle = dict(configured=True, connected=True, lever_version='1', harness_started=False,
                    no_harness=False, model=None, models_chosen=False, turns=[], mark='idle')
        reply = next(rule['reply'] for rule in agent_threads._default_stub_script('/tmp', '/home/person')['rules']
                     if rule['match'] == 'show-markdown')
        turn = {'state': {'kind': 'done'}, 'message': drawer.DRAFT, 'answer': reply}

        def view(control, draft='', **state):
            return dict(drawer_up=True, draft=draft, state={**idle, **state},
                        controls=[dict(id=control, x=910, y=130, w=100, h=40)])

        def answer(thread):
            return view('copy:md-1-3', turns=[turn], list_view=False, thread=thread)

        draft = view('send', drawer.DRAFT)
        away = dict(drawer_up=False)
        empty = view('send', thread=None, list_view=False) if leave else answer('one')
        row = view('thread:one', list_view=True, threads=[dict(thread='one', cwd='/home/person', project=project)])
        session.agent_view.side_effect = [
            view('open-lever-settings'), view('send', models=[{'id': 'stub/stub-1'}]),
            draft, away, draft, answer('one'), empty, row, row, answer(reopened), view('close'), away,
        ]
        stub = agent_threads.StubModelSession(session)
        stub.write_opencode_cfg = Mock()
        stub.refresh_lever_models = Mock()
        request = dict(has_tools=True, model='stub-1', prompt=drawer.DRAFT)
        sent = [dict(has_tools=False)] + [request] * sends
        stub.stub_requests = Mock(side_effect=[[], sent, sent + [request] if late else sent])
        with patch.object(drawer, 'frame') as capture, patch.object(drawer, 'StubModelSession') as factory, \
                patch.object(drawer, 'exercise_projects') as projects, patch.object(desktop_check, 'unlock_desktop') as unlock:
            factory.return_value.__enter__.return_value = stub
            desktop_check.ONLY['drawer'](session, built)
        session.run.assert_called_once_with('sha256sum ' + ' '.join('/usr/local/bin/' + name for name in programs))
        unlock.assert_called_once_with(session)
        projects.assert_called_once_with(stub, capture.return_value)
        factory.assert_called_once_with(session, seed_clipboard=False)
        stub.write_opencode_cfg.assert_called_once_with(include_spare=False)
        return [c.args[1] for c in capture.call_args_list]

    def test_the_short_path_types_a_draft_and_clicks_the_row_and_close_on_one_display(self):
        self.assertEqual(self.drive(), ['01-first', '02-ready', '03-draft', '04-away', '05-resumed',
                                        '06-answer', '07-list', '08-reopened', '09-closed'])
        self.assertEqual(self.session.key.call_args_list, [
            call('meta_l', 'ret'), call('ret'), call('meta_l', 'spc'), call('shift', 'ret'), call('meta_l', 'spc'),
            call('meta_l', 'spc'), call('ret'), call('ctrl', 'n'), call('ctrl', 'l'),
        ])
        self.assertEqual(self.session.type.call_args_list,
                         [call(AGENT_TERMINAL_SETUP), call('please'), call('show-markdown')])
        self.assertEqual(self.session.click.call_args_list, [call(960, 150), call(960, 150)])
        self.session.click_v1.assert_not_called()

    def test_a_duplicate_send_fails_even_when_one_answer_is_visible(self):
        with self.assertRaisesRegex(AssertionError, 'one message'):
            self.drive(sends=2)

    def test_opening_another_thread_with_the_same_answer_fails(self):
        with self.assertRaisesRegex(AssertionError, 'same thread'):
            self.drive(reopened='two')

    def test_a_late_duplicate_send_fails(self):
        with self.assertRaisesRegex(AssertionError, 'no further message'):
            self.drive(late=True)

    def test_a_thread_left_open_cannot_prove_that_the_row_reopens_it(self):
        with self.assertRaisesRegex(AssertionError, 'empty composer'):
            self.drive(leave=False)

    def test_the_first_message_stays_outside_projects(self):
        with self.assertRaisesRegex(AssertionError, 'at home without a project'):
            self.drive(project='books')

    def test_the_project_fixture_includes_a_real_repository_and_detects_changes_to_files_and_links(self):
        stub = agent_threads.StubModelSession(self.session)
        self.session.python.side_effect = lambda code, user: subprocess.check_output([sys.executable, '-c', code], text=True)
        with tempfile.TemporaryDirectory() as tmp:
            stub.tmp = tmp
            root = Path(tmp) / 'Folders'
            drawer.project_fixture(stub, str(root))
            self.assertTrue((root / 'CrowbarOS/.git/HEAD').is_file())
            self.assertEqual((root / 'Alias').resolve(), root / 'Manuscript')
            self.assertTrue((root / 'Wait.git/config').is_fifo())
            before = drawer.project_files(stub, str(root))
            target = Path(tmp) / 'home/Projects/Reading'
            target.parent.mkdir(parents=True)
            self.assertEqual(drawer.clone_files(stub, str(target)), 'absent')
            target.mkdir(mode=0o700)
            subprocess.run(['git', '-c', 'core.hooksPath=/dev/null', 'clone', '-q', '--no-local', '--template=',
                            str(root / 'CrowbarOS'), str(target)], check=True, env=dict(
                                PATH='/usr/bin:/bin', GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL='/dev/null'))
            self.assertEqual(drawer.clone_files(stub, str(target)), 'cloned')
            self.assertEqual(self.session.python.call_args.args[1], stub.person)
            target.chmod(0o755)
            self.assertEqual(drawer.clone_files(stub, str(target)), 'not private')
            target.chmod(0o700)
            with patch.object(self.session, 'python', side_effect=lambda code, user: subprocess.check_output(
                    [sys.executable, '-c', 'import os\nos.geteuid = lambda: -1\n' + code], text=True)):
                self.assertEqual(drawer.clone_files(stub, str(target)), 'not private')
            (target / 'ran-setup').touch()
            self.assertEqual(drawer.clone_files(stub, str(target)), 'unexpected')
            target.rename(target.parent / '.crowbar-clone-leftover')
            (target.parent / '.crowbar-clone-leftover').chmod(0o755)
            self.assertEqual(drawer.clone_files(stub, str(target)), 'unexpected staging')
            (target.parent / '.crowbar-clone-leftover').chmod(0o700)
            self.assertEqual(drawer.clone_files(stub, str(target)), 'staging')
            with subprocess.Popen(['git-upload-pack', str(root / 'Wait.git')], stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE) as upload:
                try:
                    self.assertEqual(drawer.clone_files(stub, str(target)), 'cloning')
                finally:
                    upload.kill()
            self.assertEqual(drawer.clone_files(stub, str(target)), 'staging')
            self.assertEqual(drawer.project_files(stub, str(root)), before)
            (root / 'CrowbarOS/src/ui/drawer.txt').write_text('changed')
            after = drawer.project_files(stub, str(root))
            self.assertNotEqual(before, after)
            (root / 'Alias').unlink()
            (root / 'Alias').symlink_to(root / 'other/Manuscript')
            self.assertNotEqual(after, drawer.project_files(stub, str(root)))

    def drive_projects(self, *, duplicate=False, changed=False, restarted=True, early=False, harness=False,
                       selected='book', started=False, duplicate_clone=False, cancelled='absent', failed='absent',
                       checkout='cloned', occupied_changed=False, premature=False):
        session = self.session
        stub = agent_threads.StubModelSession(session)
        stub.stub_requests = Mock(return_value=[])
        root = stub.tmp + '/Folders'
        repo = root + '/CrowbarOS'
        book = root + '/Manuscript'
        art = root + '/Drawings'
        other = root + '/other/Manuscript'
        created = stub.home + '/Projects/drawer-proj'
        repository = dict(id='repo', name='CrowbarOS', primary=repo)
        plain = dict(id='book', name='Manuscript', primary=book)
        extended = dict(plain, folders=[art])
        two = [repository, extended]
        alias = [*two, dict(plain, id='alias', primary=root + '/Alias')] if duplicate else two
        three = [*two, dict(plain, id='second', primary=other)]
        four = [*three, dict(id='new', name='drawer-proj', primary=created)]
        target = stub.home + '/Projects/Reading'
        clone = dict(id='clone', name='Reading', primary=target)
        five = [*four, clone]
        if duplicate_clone:
            five.append(dict(clone, id='extra'))
        stub.lever_surface = Mock(side_effect=[{'harness_started': started}, {'projects': five[::-1] if restarted else four}])
        session.python.side_effect = ['', 'same', 'different' if changed else 'same',
                                      'absent', 'cloning', cancelled, 'absent', failed, 'cloned' if premature else 'absent',
                                      checkout, 'different' if occupied_changed else 'same']
        session.guest.ssh.side_effect = [Mock(returncode=1 if early else 0), Mock(returncode=0)]
        idle = dict(configured=True, connected=True, lever_version='1', harness_started=harness,
                    no_harness=False, model=None, models_chosen=False, turns=[], threads=[], mark='idle')

        def view(control, projects=()):
            return dict(drawer_up=True, state=idle, projects=projects,
                        controls=[dict(id=control, x=910, y=130, w=100, h=40)])

        def go(path, listed):
            return [view('project-use-folder'), view('project-dir:' + path), view('project-dir:' + listed)]

        def details(projects, selected=None):
            return dict(view('project-source:add-folder', projects), inspected_project=selected or projects[-1]['id'])

        choose = view('project-source:folder')
        use = view('project-use-folder')
        close = view('project-close')
        remote = view('project-clone-remote')
        confirm = view('project-clone-confirm')
        error = view('project-clone-error', four)
        session.agent_view.side_effect = [
            choose, *go(repo + '/src/ui', repo), view('project-dir:' + root), details([repository]),
            choose, *go(book, book + '/Chapters'), use, details([repository, plain]),
            view('project-source:add-folder'), *go(art, art + '/Sketches'), use, details(two),
            close, view('add-project'), choose, *go(root + '/Alias', book + '/Chapters'), details(alias, 'book'),
            choose, *go(other, other + '/Chapters'), details(three),
            view('project-source:new'), view('project-name'), details(four),
            view('project:book'), view('project:second'), view('project-source:clone'),
            remote, confirm, view('project-clone-review'), confirm, view('project-clone-cancel'), error,
            remote, confirm, confirm, error, remote, confirm, error, remote, confirm, confirm, details(five),
            close, view('add-project'), view('add-project'),
            view('project:book'), details(five, selected), close, view('open-lever-settings'),
        ]

        def wait(name, probe, **kwargs):
            value = probe()
            self.assertTrue(value, name)
            return value

        session.wait.side_effect = wait
        with patch.object(drawer, 'frame') as capture:
            drawer.exercise_projects(stub, 'first')
        session.run.assert_called_once_with('sv restart /var/service/crowbar-lever')
        self.assertEqual(stub.lever_surface.call_args_list, [call({'op': 'status'}), call({'op': 'projects'})])
        session.click_v1.assert_not_called()
        self.assertIn(call('ctrl', 'ret'), session.key.call_args_list)
        self.assertIn(call('ctrl', 'p'), session.key.call_args_list)
        self.assertEqual(session.type.call_args_list, [call(repo + '/src/ui'), call(book), call(art),
                                                      call(root + '/Alias'), call(other), call('drawer-proj'),
                                                      call(root + '/Wait.git'), call(target), call(repo), call(root + '/Occupied'),
                                                      call(root + '/Missing'), call(target), call(repo)])
        return [c.args[1] for c in capture.call_args_list]

    def test_the_project_walkthrough_uses_both_keys_and_pointer_before_the_first_message(self):
        self.assertEqual(self.drive_projects(), ['01a-add', '01b-repository', '01c-folder', '01d-folders',
                                                 '01e-create', '01f-projects', '01f1-cancelled', '01f2-occupied',
                                                 '01f3-failed', '01f4-review', '01f5-cloned', '01g-restored'])

    def test_the_walkthrough_rejects_a_partial_or_premature_checkout(self):
        with self.assertRaisesRegex(AssertionError, 'cancelling the running clone'):
            self.drive_projects(cancelled='staging')
        with self.assertRaisesRegex(AssertionError, 'a failed clone'):
            self.drive_projects(failed='staging')
        with self.assertRaisesRegex(AssertionError, 'before Git creates anything'):
            self.drive_projects(premature=True)

    def test_the_walkthrough_rejects_a_duplicate_clone_or_changed_files(self):
        with self.assertRaisesRegex(AssertionError, 'exactly one project'):
            self.drive_projects(duplicate_clone=True)
        with self.assertRaisesRegex(AssertionError, 'ran no supplied action'):
            self.drive_projects(checkout='unexpected')
        with self.assertRaisesRegex(AssertionError, 'person owns the 0700 checkout'):
            self.drive_projects(checkout='not private')
        with self.assertRaisesRegex(AssertionError, 'including the occupied folder'):
            self.drive_projects(occupied_changed=True)

    def test_the_walkthrough_rejects_an_alias_duplicate(self):
        with self.assertRaisesRegex(AssertionError, 'opening an alias'):
            self.drive_projects(duplicate=True)

    def test_the_walkthrough_checks_which_same_named_project_reopened(self):
        with self.assertRaisesRegex(AssertionError, 'shows its saved folders'):
            self.drive_projects(selected='second')

    def test_the_walkthrough_rejects_a_changed_fixture(self):
        with self.assertRaisesRegex(AssertionError, 'preserves the files'):
            self.drive_projects(changed=True)

    def test_the_walkthrough_rejects_a_missing_project_after_restart(self):
        with self.assertRaisesRegex(AssertionError, 'restores all five projects'):
            self.drive_projects(restarted=False)

    def test_the_walkthrough_rejects_creating_the_folder_before_confirmation(self):
        with self.assertRaisesRegex(AssertionError, 'before confirmation'):
            self.drive_projects(early=True)

    def test_the_walkthrough_rejects_a_harness_started_by_opening_a_folder(self):
        with self.assertRaisesRegex(AssertionError, 'leave the harness idle'):
            self.drive_projects(harness=True)

    def test_the_walkthrough_asks_lever_even_when_the_drawer_still_reports_idle(self):
        with self.assertRaisesRegex(AssertionError, 'Lever has started no harness'):
            self.drive_projects(started=True)
