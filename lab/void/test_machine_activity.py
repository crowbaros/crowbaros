import unittest
from unittest.mock import Mock, patch

import desktop_check
from scenarios import machine_activity as activity


class MachineActivity(unittest.TestCase):
    def test_the_route_checks_the_shell_lever_and_terminal_builds(self):
        with patch.object(desktop_check, 'run_drawer') as run:
            desktop_check.ONLY['machine-activity']('desktop', 'built')
            run.assert_called_once_with('desktop', 'built', activity)

    def test_project_limits_must_match_kernel_values_and_local_throttle_counts(self):
        session = Mock()
        session.run.return_value = '12500 50000\n536870912\nusage_usec 800000\nnr_throttled 4\n'
        self.assertTrue(activity.kernel_confirms(session, 'atlas', 25, 512, 3))
        self.assertIn('/sys/fs/cgroup/crowbar-lever/threads/.projects/atlas', session.run.call_args.args[0])
        self.assertFalse(activity.kernel_confirms(session, 'atlas', 100, 512, 3))
        self.assertFalse(activity.kernel_confirms(session, 'atlas', 25, 256, 3))
        self.assertFalse(activity.kernel_confirms(session, 'atlas', 25, 512, 5))
        self.assertFalse(activity.kernel_confirms(session, 'atlas', 25, 512, None))
        for output in ['', 'max 50000\n536870912\nnr_throttled 4\n',
                       '12500 50000\nmax\nnr_throttled 4\n', '12500 50000\n536870912\n']:
            session.run.return_value = output
            self.assertFalse(activity.kernel_confirms(session, 'atlas', 25, 512, 0))

    def test_the_scripted_servers_need_distinct_pids_and_matching_roles(self):
        first = dict(pid=31, role='mcp-server')
        second = dict(pid=42, role='mcp-server')
        rows = {'atlas': dict(processes=[dict(pid=30, role='harness'), first]),
                'routes': dict(processes=[second, dict(pid=43, role='mcp-server')])}
        self.assertEqual(activity.server_owners(rows, {31, 42}), {'atlas': 31, 'routes': 42})
        for started in [{31}, {31, 42, 43}, {30, 42}, {31, 42, 99}]:
            self.assertIsNone(activity.server_owners(rows, started))
        for wrong in [[], [first], [first, second], [dict(second, role='process')]]:
            self.assertIsNone(activity.server_owners(dict(rows, routes=dict(processes=wrong)), {31, 42}))

    def test_the_saved_action_needs_its_own_run_and_a_process_in_the_idle_thread(self):
        action = dict(run='a-check', name='Check the index')
        process = dict(pid=31, project='atlas', role='project-action', name='sleep')
        row = dict(thread='index', project='atlas', working=True, actions=[action], processes=[process])

        def owner(**changes):
            return activity.saved_action_owner(dict(threads=[dict(row, **changes)]), 'atlas', 'index')

        self.assertEqual(owner(), ('a-check', 31))
        for wrong in [dict(working=False), dict(project='routes'), dict(turn=1), dict(thread='book'),
                      dict(actions=[]), dict(actions=[action, action]), dict(processes=[]),
                      dict(processes=[dict(process, project='routes')]), dict(processes=[dict(process, role='other')])]:
            self.assertIsNone(owner(**wrong))

    def test_stop_needs_the_original_other_server_and_confirmation_the_selected_one_exited(self):
        stub = Mock()
        query = stub.session.guest.ssh
        query.return_value.returncode = 0
        servers = {'atlas': 31, 'routes': 42}
        atlas = dict(thread='atlas', processes=[])
        routes = dict(thread='routes', processes=[dict(pid=42, role='mcp-server')])
        with patch.object(activity, 'snapshot', return_value=dict(threads=[atlas, routes])):
            self.assertTrue(activity.servers_after_stop(stub, 'atlas', servers))
            query.assert_called_once_with('test ! -e /proc/31', check=False)
            query.return_value.returncode = 1
            self.assertFalse(activity.servers_after_stop(stub, 'atlas', servers))
            query.return_value.returncode = 0
            atlas['processes'] = [dict(pid=31, role='mcp-server')]
            self.assertFalse(activity.servers_after_stop(stub, 'atlas', servers))
            atlas['processes'] = []
            routes['processes'].append(dict(pid=31, role='mcp-server'))
            self.assertFalse(activity.servers_after_stop(stub, 'atlas', servers))
            routes['processes'] = [dict(pid=80, role='mcp-server')]
            self.assertFalse(activity.servers_after_stop(stub, 'atlas', servers))


if __name__ == '__main__':
    unittest.main()
