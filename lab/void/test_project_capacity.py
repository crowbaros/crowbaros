import unittest
from unittest.mock import patch

import desktop_check
from scenarios import project_capacity as capacity


class ProjectCapacity(unittest.TestCase):
    def test_the_route_checks_the_shell_lever_and_terminal_builds(self):
        with patch.object(desktop_check, 'run_drawer') as run:
            desktop_check.ONLY['project-capacity']('desktop', 'built')
            run.assert_called_once_with('desktop', 'built', capacity)

    def test_counts_without_the_right_owner_order_revision_and_wait_reason_are_not_enough(self):
        running = [('index', 'independent', None, None)]
        waiting = [('references', 'book', 'first', 1), ('ending', 'book', 'second', 2)]
        tasks = [dict(task='index', parent='independent'),
                 dict(task='references', parent='book', goal='first', revision=1, position=1,
                      waiting_for=capacity.REASON),
                 dict(task='ending', parent='book', goal='second', revision=2, position=2,
                      waiting_for=capacity.REASON)]
        queue = dict(running=1, waiting=2, limit=1, source='project', tasks=tasks)
        self.assertTrue(capacity.matches(queue, running, waiting))
        for change in [dict(running=2), dict(waiting=1), dict(limit=2), dict(source='default'),
                       dict(tasks=tasks[::-1]), dict(tasks=tasks[:-1]), dict(tasks=tasks + [tasks[1]])]:
            self.assertFalse(capacity.matches({**queue, **change}, running, waiting))
        for wrong in [dict(task='references'), dict(parent='other'), dict(goal='first'), dict(revision=1),
                      dict(position=1), dict(waiting_for='Waiting'), dict(brief='private')]:
            altered = tasks[:2] + [{**tasks[2], **wrong}]
            self.assertFalse(capacity.matches(dict(queue, tasks=altered), running, waiting))

    def test_terminal_status_preserves_the_limit_source_and_each_eligible_position(self):
        running = [('index', 'independent', None, None)]
        waiting = [('references', 'book', 'first', 1), ('ending', 'book', 'second', 2)]
        status = f"""Project delegates · 1 running · 2 waiting
Limit 1 · Project setting · Estimated cost unknown
index  Index · Parent independent · Running
references  Citations · Revision 1 · {capacity.REASON} · Queue position 1
ending  Draft · Revision 2 · {capacity.REASON} · Queue position 2"""
        self.assertTrue(capacity.in_terminal(status, running, waiting))
        for before, after in [('2 waiting', '1 waiting'), ('Project setting', 'Default'), ('unknown', '0'),
                              ('Parent independent', 'Parent other'), ('Revision 2', 'Revision 1'),
                              ('position 2', 'position 1'), ('ending ', 'ending-2 '), (capacity.REASON, 'Waiting')]:
            self.assertFalse(capacity.in_terminal(status.replace(before, after), running, waiting))
        self.assertFalse(capacity.in_terminal(status + '\n' + capacity.DRAFT, running, waiting))


if __name__ == '__main__':
    unittest.main()
