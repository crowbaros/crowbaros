"""The compositor check boots Base's image and clears its desktop services."""
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

import compositor_check
import guest

base = guest.void_base


class FakeGuest:
    def __init__(self, work, revision='deadbeef', dirty=False):
        self.work = Path(work)
        self.revision = revision
        self.dirty = dirty
        self.commands = []
        self.started = False
        self.waited = False
        self.stopped = False
        self.discarded = False

    def discard_disk(self):
        self.discarded = True
        return True

    def running(self):
        return self.started and not self.stopped

    def start(self):
        self.started = True

    def wait_ssh(self):
        self.waited = True

    def stop(self):
        self.stopped = True

    def ssh(self, command, check=True, timeout=120, user='root', input=None):
        self.commands.append(command)
        return subprocess.CompletedProcess([], 0, '', '')


class CompositorOnBase(unittest.TestCase):
    def test_uses_bases_lab_account_and_person_uid(self):
        self.assertEqual(compositor_check.PERSON, base.LAB_ACCOUNT['name'])
        self.assertEqual(compositor_check.PERSON_UID, base.PERSON_UID)
        self.assertIn(f'HOME=/home/{base.LAB_ACCOUNT["name"]}', compositor_check.AS_APP)

    def test_apps_and_shell_refused_match_policy_source(self):
        self.assertEqual(
            set(compositor_check.apps_refused()),
            compositor_check.APPS_REFUSED_EXPECTED,
        )
        self.assertEqual(
            set(compositor_check.shell_refused()),
            compositor_check.SHELL_REFUSED_EXPECTED,
        )

    def test_the_guest_and_fulcrums_suite_expect_the_same_app_globals(self):
        source = (guest.ROOT / "compositor/tests/suite/table.rs").read_text()
        table = source.split("const EVERY_CLIENT:", 1)[1].split("];", 1)[0]
        names = set(re.findall(r'"([a-z0-9_]+)"', table))
        self.assertEqual(compositor_check.EVERY_CLIENT | {"zwp_linux_dmabuf_v1"}, names)
        self.assertIn("crowbar_app_tree_v1", names)

    def test_stop_desktop_services_stops_base_services_and_clears_boot_sockets(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        vm = FakeGuest(temporary.name)
        ev = compositor_check.Evidence(vm)
        self.addCleanup(ev.stream.close)
        compositor_check.stop_desktop_services(ev)
        joined = '\n'.join(vm.commands)
        for service in ('crowbar-shell', 'crowbar-compositor', 'crowbar-launcher',
                        'crowbar-unlock', 'crowbar-ctrl-alt-del', 'crowbar-lever'):
            self.assertIn(service, joined)
        [down] = [command for command in vm.commands if command.startswith('sv down ')]
        self.assertIn('crowbar-lever', down.split())
        [cleared] = [command for command in vm.commands if command.startswith('rm -rf ')]
        self.assertLess(vm.commands.index(down), vm.commands.index(cleared))
        self.assertIn(f'/run/user/{compositor_check.PERSON_UID}', cleared.split())
        self.assertGreater(len('crowbar-compositor'), 15)
        self.assertIn('pidof crowbar-compositor', joined)
        self.assertNotIn('pkill -x', joined)
        self.assertIn('/run/crowbar-trusted', joined)
        self.assertIn('/run/crowbar-apps', joined)

    def test_a_service_that_is_down_counts_as_stopped_while_its_log_service_runs(self):
        self.assertFalse(compositor_check.any_running(
            'down: crowbar-launcher: 0s, normally up; run: log: (pid 612) 120s\n'
            'down: crowbar-shell: 1s, normally up; run: log: (pid 611) 120s\n'))
        self.assertTrue(compositor_check.any_running(
            'down: crowbar-shell: 1s, normally up; run: log: (pid 611) 120s\n'
            'run: crowbar-launcher: (pid 700) 3s; run: log: (pid 612) 120s\n'))

    def test_the_lab_waits_for_the_boot_compositors_finish_script(self):
        self.assertTrue(compositor_check.any_running(
            'down: crowbar-shell: 1s, normally up; run: log: (pid 611) 120s\n'
            'finish: crowbar-compositor: (pid 700) 0s, want down; run: log: (pid 612) 120s\n'))
        self.assertFalse(compositor_check.any_running(
            'down: crowbar-compositor: 0s, normally up; finish: log: (pid 612) 0s\n'))

    def test_pgrep_and_pkill_exact_names_fit_kernel_15_char_comm_limit(self):
        void_dir = Path(compositor_check.__file__).parent
        files = [*sorted(void_dir.glob('*.py')), *sorted((void_dir / 'scenarios').glob('*.py'))]
        pattern = re.compile(r"(?:pgrep|pkill)\s+(?:-[^\s]+\s+)*-x\s+['\"]?([A-Za-z0-9_.-]+)")
        for path in files:
            source = path.read_text(encoding='utf-8')
            for match in pattern.finditer(source):
                self.assertLessEqual(len(match.group(1)), 15, f'{path}: {match.group(0)}')
        self.assertIn('pidof crowbar-compositor', Path(compositor_check.__file__).read_text(encoding='utf-8'))

    def test_the_tree_checks_start_levers_tree_driver_as_a_program_of_its_own_and_stop_it_by_that_name(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        vm = FakeGuest(temporary.name)
        ev = compositor_check.Evidence(vm)
        self.addCleanup(ev.stream.close)
        with patch.object(compositor_check, 'wait_for', return_value=None):
            compositor_check.run_tree_checks(ev, qmp=None)
        self.assertEqual(compositor_check.TREE_DRIVER, '/usr/local/bin/crowbar-tree-driver')
        self.assertIn(Path(compositor_check.TREE_DRIVER).name, base.binaries())
        self.assertIn("crowbaros-calc", base.binaries())
        self.assertTrue(any(f"{compositor_check.AS_LAUNCHED_APP} /usr/local/bin/crowbaros-calc "
                            in command for command in vm.commands))
        started = (f'{compositor_check.AS_LAUNCHED_APP} /usr/local/bin/crowbar-tree-driver '
                   '/run/crowbar/compositor-agent/wayland /tmp/tree-driver.sock '
                   '</dev/null >/tmp/tree-driver.out 2>&1')
        [start] = [command for command in vm.commands if 'setsid' in command and 'tree-driver.sock' in command]
        self.assertEqual(start, f'rm -f /tmp/tree-driver.sock; cd /tmp && setsid -f {started}; true')
        [stop] = [command for command in vm.commands if command.startswith('pkill ')]
        [pattern] = re.findall(r"pkill -f '([^']*tree-driver[^']*)'", stop)
        self.assertEqual(pattern, '[c]rowbar-tree-driver')
        self.assertTrue(re.search(pattern, started))
        self.assertFalse(re.search(pattern, stop))
        self.assertNotIn('crowbar-lever', '\n'.join(vm.commands))
        self.assertIn("Lever's bridge binds the tree bridge on Lever's own connection", ev.failed())

    def test_calculator_needs_the_named_controls_their_live_states_and_a_place_in_the_window(self):
        def node(role, name, states=(), value=""):
            return {"role": role, "name": name, "states": states, "value": value, "rect": [10, 20, 30, 40]}

        rect = {"width": 900, "height": 760}
        key = node("button", "7")
        copy = node("button", "Copy result", ["disabled"])
        field = node("text_input", "Expression", ["editable"])
        result = node("status", "Result 0")
        nodes = [node("button", "Standard", ["selected"]), key, field, result, copy]
        reply = {"ok": True, "nodes": nodes}
        read = compositor_check.calculator_key
        self.assertIs(read(reply, rect, ""), key)
        for missing in nodes:
            partial = dict(reply, nodes=[n for n in nodes if n != missing])
            self.assertIsNone(read(partial, rect, ""))
        for target in ([0, 0, 0, 40], [899, 0, 30, 40], [0, -1, 30, 40]):
            with patch.dict(key, rect=target):
                self.assertIsNone(read(reply, rect, ""))
        field["value"] = "7"
        self.assertIsNone(read(reply, rect, "7"))
        result["name"] = "Result 7"
        self.assertIsNone(read(reply, rect, "7"))
        copy["states"] = []
        self.assertIs(read(reply, rect, "7"), key)

    def test_calculator_checks_the_first_read_after_each_draw(self):
        window = {"id": "w7", "rect": {"width": 900, "height": 760}}
        root = {"depth": 0, "role": "window"}
        mode = {"depth": 1, "role": "button", "name": "Scientific", "actions": ["click"], "rect": [2, 3, 24, 16]}
        sin = dict(mode, name="sin(")
        standard = {"ok": True, "nodes": [root, mode], "watched": False,
                    "commands": ["calc::Standard", "calc::Scientific"]}
        scientific = dict(standard, drawn=True, nodes=[root, mode, sin])

        def run(second):
            ev = Mock()
            tree = Mock(side_effect=[standard, second, dict(standard, drawn=True)])
            compositor_check.check_calculator_frames(ev, tree, window)
            self.assertEqual([c.args[0] for c in tree.call_args_list],
                             ["read t-tree w7", "key-read t-tree w7 Alt+2", "key-read t-tree w7 Alt+1"])
            self.assertEqual(ev.check.call_count, 3)
            return [c.args[1] for c in ev.check.call_args_list]

        self.assertEqual(run(scientific), [True, True, True])
        for fault in ({"drawn": False}, {"watched": True}, {"commands": ["calc::Scientific"]},
                      {"nodes": [root, mode]}, {"nodes": [root, mode, root, sin]},
                      {"nodes": [root, dict(mode, actions=[]), sin]},
                      {"nodes": [root, dict(mode, rect=[901, 3, 24, 16]), sin]}):
            with self.subTest(fault=fault):
                self.assertEqual(run(dict(scientific, **fault)), [True, False, True])

    def test_a_bridge_click_uses_the_given_offer_once_even_on_an_uncertain_result(self):
        button = {"id": 9, "actions": ["click"], "states": []}
        reply = {"ok": True, "revision": "offer"}
        tree = Mock(return_value={"ok": False, "reason": "unavailable"})
        click = compositor_check.click_tree_button
        for frame, control in [(dict(reply, ok=False), button), (dict(reply, revision=""), button),
                               (reply, None), (reply, dict(button, actions=["focus"])),
                               (reply, dict(button, states=["disabled"]))]:
            self.assertFalse(click(tree, "0x8", frame, control)["ok"])
        tree.assert_not_called()
        self.assertEqual(click(tree, "0x8", reply, button), tree.return_value)
        tree.assert_called_once_with("act t-tree 0x8 offer 9 click")

    def test_calculator_acts_use_the_advertised_command_then_the_control_from_the_new_frame(self):
        def frame(revision, mode, expression):
            nodes = [{"role": "button", "name": mode, "states": ["selected"]},
                     {"role": "text_input", "name": "Expression", "value": expression},
                     {"role": "status", "name": f"Result {expression or '0'}"},
                     {"role": "button", "name": "7", "id": 17, "actions": ["click"], "states": []}]
            if mode == "Scientific":
                nodes.append({"role": "button", "name": "sin("})
            return {"ok": True, "revision": revision, "watched": False, "nodes": nodes,
                    "commands": ["calc::Scientific"]}

        standard = frame("one", "Standard", "")
        scientific = frame("two", "Scientific", "")
        seven = frame("three", "Scientific", "7")
        accepted = {"ok": True, "drawn": True}
        stale = {"ok": False, "reason": "invalid_request"}
        read = "read t-tree 0x7"
        command = "act t-tree 0x7 one calc::Scientific"
        expected = [read, command, read, command, "act t-tree 0x7 two 17 click", read]

        def run(replies, requests, passes):
            ev = Mock()
            tree = Mock(side_effect=replies)
            with patch.object(compositor_check, "wait_for", side_effect=lambda ev, what, probe, timeout: probe()):
                compositor_check.check_calculator_acts(ev, tree, {"id": "0x7"})
            self.assertEqual([call.args[0] for call in tree.call_args_list], requests)
            self.assertEqual(all(call.args[1] for call in ev.check.call_args_list), passes)

        run([standard, accepted, scientific, stale, accepted, seven], expected, True)
        run([dict(standard, commands=[])], [read], False)
        run([standard, {"ok": False}], expected[:2], False)
        run([standard, accepted, dict(scientific, revision="one")], expected[:3], False)
        run([standard, accepted, scientific, accepted], expected[:4], False)
        with patch.dict(scientific["nodes"][3], actions=[]):
            run([standard, accepted, scientific, stale], expected[:4], False)
        run([standard, accepted, scientific, stale, accepted, scientific], expected, False)
        with patch.dict(seven["nodes"][2], name="Result 0"):
            run([standard, accepted, scientific, stale, accepted, seven], expected, False)

    def main(self, *arguments, passes=True, stopped=None):
        """Run the check's `main` on a guest that is not there, with one
        check that passes or fails, and then what stops the run, if anything."""
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        vm = FakeGuest(temporary.name, revision='abc1234', dirty=True)

        def run_checks(ev, built, trees_only=False):
            self.assertEqual(trees_only, "--trees" in arguments)
            ev.check('stub', passes)
            if stopped:
                raise stopped

        with patch.object(base, 'preflight'), \
                patch.object(guest.Guest, 'create', return_value=vm), \
                patch.object(guest, 'build_base', return_value={
                    'crowbar-compositor': 'aaa', 'crowbar-probe': 'bbb',
                    'crowbar-tree-driver': 'eee', 'crowbaros-calc': 'fff'}) as build_base, \
                patch.object(compositor_check, 'run_checks', side_effect=run_checks), \
                patch.object(sys, 'argv', ['compositor_check.py', *arguments]):
            try:
                code = compositor_check.main()
            except BaseException as error:
                code = error
        [log] = vm.work.glob('compositor-*.log')
        return vm, code, build_base, log.read_text()

    def test_the_tree_route_builds_and_boots_a_fresh_guest(self):
        vm, code, build, _ = self.main("--trees")
        self.assertEqual(code, 0)
        self.assertTrue(vm.started and vm.stopped and vm.discarded)
        self.assertTrue(build.call_args.kwargs["build"])

    def test_a_run_that_fails_keeps_its_disk(self):
        vm, code, _, _ = self.main(passes=False)
        self.assertEqual(code, 1)
        self.assertFalse(vm.discarded)

    def test_a_run_stopped_partway_did_not_pass_and_keeps_its_disk(self):
        for stopped in (KeyboardInterrupt(), SystemExit(1), RuntimeError('the guest went away')):
            vm, code, _, log = self.main(stopped=stopped)
            self.assertFalse(vm.discarded, stopped)
            self.assertTrue(vm.stopped)
            self.assertIn('RESULT: 1 passed, 1 failed', log)
            # A person's Ctrl-C still ends the program as one.
            self.assertEqual(code, 1 if isinstance(stopped, Exception) else stopped)

    def test_a_run_with_no_build_says_it_is_not_evidence(self):
        vm, code, build_base, log = self.main('--no-build')
        self.assertEqual(code, 0)
        build_base.assert_called_once_with(vm.work / 'build.log', build=False)
        self.assertEqual(log.count(guest.NOT_EVIDENCE), 2)
        self.assertIn('RESULT (NOT EVIDENCE): 1 passed, 0 failed', log)
        self.assertNotIn('NOT EVIDENCE', self.main()[3])

    def test_main_builds_base_boots_isolated_run_and_stops_guest(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        vm = FakeGuest(temporary.name, revision='abc1234', dirty=True)
        seen = {}

        def fake_run_checks(ev, built, trees_only=False):
            self.assertFalse(trees_only)
            seen['vm'] = ev.vm
            seen['built'] = built
            ev.check('stub', True)

        with patch.object(base, 'preflight') as preflight, \
                patch.object(guest.Guest, 'create', return_value=vm) as create, \
                patch.object(guest, 'build_base', return_value={
                    'crowbar-compositor': 'aaa',
                    'crowbar-probe': 'bbb',
                    'crowbaros-shell': 'ccc',
                    'crowbaros-studio-settings': 'ddd',
                    'crowbar-tree-driver': 'eee',
                    'crowbaros-calc': 'fff',
                }) as build_base, \
                patch.object(compositor_check, 'run_checks', side_effect=fake_run_checks), \
                patch.object(sys, 'argv', ['compositor_check.py']):
            code = compositor_check.main()

        self.assertEqual(code, 0)
        preflight.assert_called_once_with(vm=True, build=True)
        self.assertEqual(create.call_args.args[0], guest.ROOT / '.lab/void-compositor-checks')
        build_base.assert_called_once_with(vm.work / 'build.log', build=True)
        self.assertTrue(vm.started)
        self.assertTrue(vm.waited)
        self.assertTrue(vm.stopped)
        self.assertTrue(vm.discarded)
        self.assertEqual(seen['vm'], vm)
        self.assertEqual(seen['built'], {
            'crowbar-compositor': 'aaa', 'crowbar-probe': 'bbb',
            'crowbar-tree-driver': 'eee', 'crowbaros-calc': 'fff',
        })
        logs = list(vm.work.glob('compositor-*.log'))
        self.assertEqual(len(logs), 1)
        log = logs[0].read_text()
        self.assertIn('CrowbarOS commit abc1234, with changes that are not committed', log)


if __name__ == '__main__':
    unittest.main()
