import unittest

from scenarios import archive_windows


def row(at, archived=False, closing=None, window=True, thread='a'):
    return {'at': at, 'windows': [['a', 'route.txt', 1]] if window else [['b', 'other', 1]],
            'threads': {thread: [archived, closing]}}


class ArchiveWindows(unittest.TestCase):
    def test_each_wait_of_a_thread_is_read_from_levers_log(self):
        log = ('1970-01-01T00:00:10.500Z harness: the end of a waits for 1 window(s), asked=true\n'
               '1970-01-01T00:00:11.000Z harness: the end of ab waits for 1 window(s), asked=true\n'
               '1970-01-01T00:00:20.000Z harness: the end of a waits for 2 window(s), asked=true\n')
        self.assertEqual(archive_windows.requests(log, 'a'), [10.5, 20.0])

    def test_the_notice_and_the_end_are_timed_from_the_last_request(self):
        rows = [row(1, closing={'count': 1}), row(9), row(12, closing={'count': 1}),
                row(15, closing={'count': 1}, window=False), row(15.5, archived=True, window=False)]
        self.assertEqual(archive_windows.spans(rows, 'a', 10), (2, 0.5))
        self.assertTrue(archive_windows.noticed(rows, 'a'))

    def test_a_deleted_thread_has_ended_and_one_that_stays_open_has_not(self):
        gone = row(15.5, window=False, thread='b')
        self.assertEqual(archive_windows.spans([row(12), row(15, window=False), gone], 'a', 10), (None, 0.5))
        self.assertEqual(archive_windows.spans([row(12)], 'a', 10), (None, None))
        self.assertFalse(archive_windows.noticed([row(12), gone], 'a'))

    def test_the_notice_names_the_app_the_file_and_the_workspace_once_each(self):
        for windows, count, right in [(['Workspace 1: Editor — route.txt'], 1, True),
                                      (['Workspace 1: Editor — route.txt — Editor'], 1, False),
                                      (['Editor — route.txt'], 1, False), (['Workspace 1: Editor'], 1, False),
                                      (['Workspace 1: Editor — route.txt'], 2, False), ([], 0, False)]:
            closing = {'windows': windows, 'count': count}
            self.assertEqual(archive_windows.names(closing, 'route.txt'), right, closing)

    def test_every_document_has_its_own_rule_and_starts_apart_from_the_turn(self):
        rules = archive_windows.rules()
        self.assertEqual(len({r['match'] for r in rules}), len(archive_windows.FILES) + 1)
        self.assertTrue(all(r['tool_call']['arguments']['command'].startswith('setsid -f ') for r in rules))
