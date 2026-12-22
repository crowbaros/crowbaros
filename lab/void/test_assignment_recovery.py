import itertools
import unittest
from unittest.mock import patch

import desktop_check
from scenarios import assignment_recovery as recovery


class AssignmentRecovery(unittest.TestCase):
    def test_recovery_checks_the_build_and_runs_in_the_drawer(self):
        with patch.object(desktop_check, 'run_drawer') as drawer:
            desktop_check.ONLY['assignment-recovery']('session', 'build')
            drawer.assert_called_once_with('session', 'build', recovery)

    def test_one_ordered_report_must_account_for_each_answer_once(self):
        def reported(parts, state='done'):
            return dict(origin='task-result', state=state,
                        answer='\n'.join(f'Finding {n} (child-{n} turn 2)' for n in parts))

        plain = dict(origin='person')
        for length in range(5):
            for parts in itertools.product([1, 2, 3], repeat=length):
                with self.subTest(parts=parts):
                    self.assertEqual(recovery.report_saved([plain, reported(parts)]), parts == (1, 2, 3))
        full = reported((1, 2, 3))
        self.assertFalse(recovery.report_saved([plain, full, full]))
        self.assertFalse(recovery.report_saved([reported((1, 2, 3), 'interrupted')]))
        self.assertFalse(recovery.report_saved([plain]))

    def test_terminal_choices_distinguish_uncertain_work_and_keep_duplicates(self):
        commands = ['crowbar-agent recover parent --task one', 'crowbar-agent recover parent --remaining group',
                    'crowbar-agent recover parent --send-again two', 'crowbar-agent recover parent --return group']
        for order in itertools.permutations(commands):
            text = 'Review · group · turn 2 · Report on hold\n  ' + '\n    '.join(order)
            self.assertEqual(recovery.recovery_commands(text), sorted(commands))
            self.assertEqual(recovery.recovery_commands(text + '\n  ' + order[0]), sorted([*commands, order[0]]))
        self.assertEqual(recovery.recovery_commands('Stopped. No report will be sent.'), [])
