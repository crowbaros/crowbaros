import unittest
from unittest.mock import patch

import desktop_check
from scenarios import task_messages


class TaskMessages(unittest.TestCase):
    def test_the_scenario_uses_the_drawer_build(self):
        with patch.object(desktop_check, 'run_drawer') as run:
            desktop_check.ONLY['task-messages']('desktop', 'built')
            run.assert_called_once_with('desktop', 'built', task_messages)

    def test_terminal_keeps_one_copy_in_order_without_the_childs_decision(self):
        for waiting in (True, False):
            lines = ['  Draft · working · Waiting for you', '  crowbar-agent stop-group parent check'] if waiting else []
            lines.extend(piece for pair in task_messages.EXCHANGE for piece in pair)
            text = '\n'.join(lines)
            self.assertTrue(task_messages.in_terminal(text, waiting))
            for wrong in (text + '\n' + lines[-1], '\n'.join(reversed(lines)), '\n'.join(lines[:-1]),
                          text + '\n' + task_messages.DECISION):
                self.assertFalse(task_messages.in_terminal(wrong, waiting))
            self.assertFalse(task_messages.in_terminal(text, not waiting))

    def test_the_drawer_must_keep_the_original_sender_and_destination_with_every_message(self):
        draft = dict(thread='draft', turn=1)
        other = dict(thread='examples', turn=1)
        members = [(draft, 'parent', 'question'), (dict(thread='parent', turn=2), 'draft', 'answer'),
                   (draft, 'examples', 'message'), (other, None, 'message')]
        entries = [dict(id=i + 1, sender=sender, to=to, origin=draft, kind=kind,
                        reply_to=i or None, text=task_messages.EXCHANGE[i][1])
                   for i, (sender, to, kind) in enumerate(members)]

        def matches(messages, requests=None):
            tasks = [dict(group='check', child=draft, state='working', waiting=True, discussion=dict(messages=messages)),
                     dict(group='check', child=other, state='done')]
            state = dict(thread='parent', list_view=False, loading=False, turns=[dict(tasks=tasks, requests=requests)])
            return task_messages.in_drawer(dict(state=state), 'parent', True)

        self.assertEqual(matches(entries), 'draft')
        self.assertIsNone(matches(entries, [dict(state='waiting')]))
        self.assertIsNone(matches(entries[:-1]))
        for change in (dict(sender=draft), dict(to='draft'), dict(origin=other), dict(reply_to=1), dict(kind='answer')):
            self.assertIsNone(matches(entries[:-1] + [dict(entries[-1], **change)]))
