import itertools
import os
import unittest
from unittest.mock import Mock, patch

import network_timing as lab


class NetworkTiming(unittest.TestCase):
    def test_a_reset_between_websocket_messages_closes_only_that_connection(self):
        handler = Mock()
        handler.headers = {"Upgrade": "websocket", "Sec-WebSocket-Key": "example"}
        handler.rfile.read.side_effect = ConnectionResetError
        lab.Model.do_GET(handler)
        handler.rfile.read.assert_called_once_with(2)
        handler.rfile.read.side_effect = None
        handler.rfile.read.return_value = b"\x81"
        with self.assertRaises(RuntimeError):
            lab.Model.do_GET(handler)

    def test_no_link_or_route_command_before_both_namespaces_exist(self):
        for outcomes in ([PermissionError], [None, PermissionError]):
            with self.subTest(outcomes=outcomes), patch.object(os, "CLONE_NEWNET", 1, create=True), \
                    patch.object(os, "unshare", side_effect=outcomes, create=True), patch.object(lab.Network, "ip") as ip:
                with self.assertRaises(PermissionError):
                    lab.Network(False).open()
                ip.assert_not_called()

    def test_only_a_question_in_the_last_user_message_counts(self):
        first, second = lab.PROMPTS
        for field in ("input", "messages"):
            with self.subTest(field=field):
                messages = [{"role": "user", "content": first}]
                body = {field: messages}
                self.assertEqual(lab.prompt_number(body), 0)
                messages.append({"role": "assistant", "content": second})
                messages.append({"role": "user", "content": [{"text": "Write a title for " + first}]})
                self.assertIsNone(lab.prompt_number(body))
                messages.append({"role": "user", "content": [{"text": "Context"}, {"text": second}]})
                self.assertEqual(lab.prompt_number(body), 1)
                self.assertIsNone(lab.prompt_number({field: []}))

    def test_the_model_must_receive_one_of_each_question_in_order(self):
        links = lab.Network(False).links
        requests = [lab.Delivery(i, self, links[0][1], "http", False) for i in range(2)]
        for size in range(5):
            for sequence in itertools.product(requests, repeat=size):
                with self.subTest(indices=[call.index for call in sequence]):
                    if list(sequence) == requests:
                        lab.check_delivery("claude", "idle", sequence, 1, links)
                    else:
                        with self.assertRaises(RuntimeError):
                            lab.check_delivery("claude", "idle", sequence, 1, links)

    def test_a_tool_result_finishes_the_first_answer_without_hiding_a_later_send(self):
        for field, result in [
            ("input", {"type": "function_call_output", "call_id": lab.CALL}),
            ("messages", {"role": "user", "content": [{"type": "tool_result", "tool_use_id": lab.CALL}]}),
        ]:
            messages = [{"role": "user", "content": lab.PROMPTS[0]}, result]
            if field == "input":
                messages.append({"role": "developer", "content": "Keep the command running."})
            self.assertTrue(lab.reports_work({field: messages}))
            for prompt in lab.PROMPTS:
                messages.append({"role": "user", "content": prompt})
                self.assertFalse(lab.reports_work({field: messages}))

    def test_connection_identity_source_transport_and_thread_starts_are_independent(self):
        links = lab.Network(True).links
        first = lab.Delivery(0, object(), links[0][1], "websocket", False)
        second = first._replace(index=1)
        new = second._replace(connection=object(), source=links[1][1], first_answer=True)
        preserved = ("idle", "partial", "policy", "survives", "command", "offline", "child-survives", "mixed", "joined")
        replaced = ("route", "address", "split", "split-source", "child-route", "peers", "closed")
        self.assertEqual(set(lab.TRIALS["codex"]), set(preserved + replaced))
        for case in preserved + replaced:
            expected, starts = (second, 1) if case in preserved else (new, 2)
            with self.subTest(case=case):
                lab.check_delivery("codex", case, [first, expected], starts, links)
                with self.assertRaises(RuntimeError):
                    lab.check_delivery("codex", case, [first, expected], 3 - starts, links)
                other = new if expected is second else second
                for wrong in (expected._replace(connection=other.connection), expected._replace(source=other.source),
                              expected._replace(transport="http")):
                    with self.assertRaises(RuntimeError):
                        lab.check_delivery("codex", case, [first, wrong], starts, links)
        http = [call._replace(transport="http") for call in (first, new)]
        lab.check_delivery("codex-http", "address", http, 1, links)
        with self.assertRaises(RuntimeError):
            lab.check_delivery("codex-http", "address", http, 2, links)
        with self.assertRaises(RuntimeError):
            lab.check_delivery("codex", "route", [first, new._replace(first_answer=False)], 2, links)

    def test_a_new_connection_needs_the_first_answer_from_the_assistant(self):
        for field in ("messages", "input"):
            for content in (lab.ANSWERS[0], [{"text": lab.ANSWERS[0]}]):
                with self.subTest(field=field, content=content):
                    for role in ("user", "assistant", "developer"):
                        body = {field: [{"role": role, "content": content}]}
                        self.assertEqual(lab.remembers_answer(body), role == "assistant")

    def test_both_original_turns_must_be_saved_once(self):
        first, second = [dict(turn=i + 1, message=prompt, answer=lab.ANSWERS[i], state="done")
                         for i, prompt in enumerate(lab.PROMPTS)]
        lab.verify_history({"turns": [first, second]})
        for turns in ([second], [first, second, second], [second, first], [first, dict(second, state="failed")]):
            with self.assertRaises(RuntimeError):
                lab.verify_history({"turns": turns})


if __name__ == "__main__":
    unittest.main()
