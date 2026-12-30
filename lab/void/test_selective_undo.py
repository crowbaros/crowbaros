import unittest

import desktop_check
from scenarios import selective_undo


class SelectiveUndo(unittest.TestCase):
    def test_the_route_checks_each_task_the_group_and_the_irreversible_effect(self):
        self.assertIs(desktop_check.ONLY['selective-undo'], desktop_check.run_selective_undo)
        common = ['chapter.txt  put back, keeping later edits', 'messages already sent', 'Send proof',
                  'The Agent ran 1 command or tool.', 'files-before parent --group guide --restore ab']
        for conflict, key in [(True, 'key.txt  stays'), (False, 'key.txt  put back')]:
            lines = common + [key]
            review = '\n'.join(lines)
            self.assertTrue(selective_undo.agrees(review, 'guide', conflict))
            self.assertFalse(selective_undo.agrees(review, 'other', conflict))
            self.assertFalse(selective_undo.agrees(review, 'guide', not conflict))
            self.assertFalse(selective_undo.agrees(review + ' --include', 'guide', conflict))
            for line in lines:
                self.assertFalse(selective_undo.agrees(review.replace(line, ''), 'guide', conflict))
