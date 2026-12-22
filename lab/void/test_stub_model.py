"""Unit tests for the Python OpenAI-compatible stub Model."""
import json
from pathlib import Path
import tempfile
import threading
import unittest
import urllib.request

import stub_model


class StubModelTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.log = Path(self.tmp.name) / "requests.jsonl"
        self.script = {
            "models": ["stub-1", "stub-2"],
            "rules": [
                {
                    "match": "run-whoami",
                    "reasoning": "Let me check whoami.",
                    "tool_call": {
                        "name": "shell",
                        "arguments": {"command": "id -un && id -u", "description": "Check user"},
                    },
                    "after_tool": "Ran as ({model}): {tool_output}",
                },
                {
                    "match": "hello",
                    "reply": "Hi from {model}!",
                },
                {
                    "match": "make-fail",
                    "error": {"status": 400, "message": "Stub model declined this turn"},
                },
            ],
            "default_reply": "Default ({model}): {prompt}",
        }
        self.server = stub_model.start_server(self.script, log_path=self.log)
        self.port = self.server.server_address[1]
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)

    def _get(self, path):
        with urllib.request.urlopen(f"http://127.0.0.1:{self.port}{path}") as resp:
            return resp.status, json.loads(resp.read().decode("utf-8"))

    def _post(self, path, payload):
        req = urllib.request.Request(
            f"http://127.0.0.1:{self.port}{path}",
            data=json.dumps(payload).encode("utf-8"),
            headers={"Content-Type": "application/json"},
            method="POST",
        )
        with urllib.request.urlopen(req) as resp:
            return resp.status, resp.headers.get("Content-Type", ""), resp.read().decode("utf-8")

    def test_health_and_models_endpoints(self):
        status, body = self._get("/health")
        self.assertEqual((status, body), (200, {"ok": True}))
        status, body = self._get("/v1/models")
        self.assertEqual(status, 200)
        self.assertEqual([m["id"] for m in body["data"]], ["stub-1", "stub-2"])

    def test_streaming_text_reply_and_request_log(self):
        status, ctype, raw = self._post("/v1/chat/completions", {
            "model": "stub-2",
            "stream": True,
            "messages": [{"role": "user", "content": "say hello"}],
            "tools": [{"type": "function", "function": {"name": "shell"}}],
        })
        self.assertEqual(status, 200)
        self.assertIn("text/event-stream", ctype)
        events = [line.removeprefix("data: ") for line in raw.splitlines() if line.startswith("data: ")]
        self.assertEqual(events[-1], "[DONE]")
        parsed = [json.loads(e) for e in events[:-1]]
        text = "".join(ch["choices"][0]["delta"].get("content", "") for ch in parsed)
        self.assertEqual(text, "Hi from stub-2!")
        self.assertEqual(parsed[-1]["choices"][0]["finish_reason"], "stop")

        logged = [json.loads(line) for line in self.log.read_text().splitlines()]
        self.assertEqual(len(logged), 1)
        self.assertEqual(logged[0]["model"], "stub-2")
        self.assertEqual(logged[0]["prompt"], "say hello")
        self.assertEqual(logged[0]["images"], 0)

    def test_the_log_counts_the_pictures_a_person_sends(self):
        picture = {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}}
        self._post("/v1/chat/completions", {
            "model": "stub-2",
            "messages": [
                {"role": "assistant", "content": [picture]},
                {"role": "user", "content": [{"type": "text", "text": "say hello"}, picture, picture]},
            ],
        })
        [logged] = [json.loads(line) for line in self.log.read_text().splitlines()]
        self.assertEqual((logged["prompt"], logged["images"]), ("say hello", 2))

    def test_tool_call_and_follow_up_reply(self):
        status, _, raw = self._post("/v1/chat/completions", {
            "model": "stub-1",
            "stream": True,
            "messages": [{"role": "user", "content": "please run-whoami"}],
            "tools": [{"type": "function", "function": {"name": "shell"}}],
        })
        self.assertEqual(status, 200)
        events = [json.loads(line.removeprefix("data: "))
                  for line in raw.splitlines()
                  if line.startswith("data: ") and line != "data: [DONE]"]
        tool_deltas = [ch["choices"][0]["delta"]["tool_calls"][0]
                       for ch in events if "tool_calls" in ch["choices"][0]["delta"]]
        self.assertEqual(len(tool_deltas), 1)
        self.assertEqual(tool_deltas[0]["function"]["name"], "shell")
        self.assertEqual(json.loads(tool_deltas[0]["function"]["arguments"])["command"], "id -un && id -u")
        self.assertEqual(events[-1]["choices"][0]["finish_reason"], "tool_calls")

        status, _, raw2 = self._post("/v1/chat/completions", {
            "model": "stub-1",
            "stream": False,
            "messages": [
                {"role": "user", "content": "please run-whoami"},
                {"role": "assistant", "tool_calls": [{"id": "call_stub_1", "type": "function", "function": {"name": "shell", "arguments": "{}"}}]},
                {"role": "tool", "tool_call_id": "call_stub_1", "content": "crowbar\n1003\n"},
            ],
            "tools": [{"type": "function", "function": {"name": "shell"}}],
        })
        self.assertEqual(status, 200)
        body2 = json.loads(raw2)
        self.assertEqual(body2["choices"][0]["message"]["content"], "Ran as (stub-1): crowbar\n1003")

    def test_calls_after_the_first_go_out_one_by_one_as_each_is_answered(self):
        self.script["rules"].insert(0, {
            "match": "record-it",
            "tool_call": {"name": "start", "arguments": {}},
            "then": [{"name": "stop", "arguments": {"now": True}}],
            "after_tool": "Then: {tool_output}",
        })
        messages = [{"role": "user", "content": "record-it"}, {"role": "tool", "content": "an earlier turn's"},
                    {"role": "user", "content": "record-it"}]
        said = []
        for output in ("started", "stopped", None):
            _, _, raw = self._post("/v1/chat/completions", {
                "model": "stub-1", "stream": False, "messages": messages,
                "tools": [{"type": "function", "function": {"name": "start"}}],
            })
            message = json.loads(raw)["choices"][0]["message"]
            said.append([(c["id"], c["function"]["name"]) for c in message.get("tool_calls") or []]
                        or message["content"])
            messages += [{"role": "assistant"}, {"role": "tool", "content": output}]
        self.assertEqual(said, [[("call_stub_1", "start")], [("call_stub_1_1", "stop")], "Then: stopped"])

    def test_a_tool_call_held_until_a_file_goes_out_once_the_file_is_there(self):
        gate = Path(self.tmp.name) / "gate"
        self.script["rules"].insert(0, {
            "match": "held-read",
            "hold_until": str(gate),
            "tool_call": {"name": "read", "arguments": {"path": "/tmp/x"}},
            "after_tool": "Read: {tool_output}",
        })
        answered = threading.Event()
        result = {}

        def ask():
            result["reply"] = self._post("/v1/chat/completions", {
                "model": "stub-1",
                "stream": False,
                "messages": [{"role": "user", "content": "please held-read"}],
                "tools": [{"type": "function", "function": {"name": "read"}}],
            })
            answered.set()

        threading.Thread(target=ask, daemon=True).start()
        status, _, raw = self._post("/v1/chat/completions", {
            "model": "stub-1",
            "stream": False,
            "messages": [{"role": "user", "content": "say hello"}],
        })
        self.assertEqual((status, json.loads(raw)["choices"][0]["message"]["content"]), (200, "Hi from stub-1!"))
        self.assertFalse(answered.wait(0.5), "the held call went out before its file was there")
        gate.touch()
        self.assertTrue(answered.wait(5), "the held call never went out")
        body = json.loads(result["reply"][2])
        self.assertEqual(body["choices"][0]["message"]["tool_calls"][0]["function"]["name"], "read")

    def test_a_tool_calls_arguments_come_from_its_file_when_the_call_is_made(self):
        args_file = Path(self.tmp.name) / "args.json"
        self.script["rules"].insert(0, {
            "match": "read-later",
            "tool_call": {"name": "crowbar_read_tree", "arguments": {"id": "unknown"},
                          "arguments_file": str(args_file)},
        })
        body = {
            "model": "stub-1",
            "messages": [{"role": "user", "content": "please read-later"}],
            "tools": [{"type": "function", "function": {"name": "crowbar_read_tree"}}],
        }
        before = stub_model.decide_response(self.script, body)
        self.assertEqual(json.loads(before["arguments"]), {"id": "unknown"})
        args_file.write_text('{"id": "0x2a"}\n')
        after = stub_model.decide_response(self.script, body)
        self.assertEqual(json.loads(after["arguments"]), {"id": "0x2a"})

    def test_title_generation_request_with_no_tools_never_emits_tool_call(self):
        status, _, raw = self._post("/v1/chat/completions", {
            "model": "stub-1",
            "stream": False,
            "messages": [
                {"role": "system", "content": "Generate a short title for this conversation."},
                {"role": "user", "content": "please run-whoami"},
            ],
        })
        self.assertEqual(status, 200)
        body = json.loads(raw)
        self.assertEqual(body["choices"][0]["finish_reason"], "stop")
        self.assertEqual(body["choices"][0]["message"]["content"], "Stub thread")

    def test_error_rule_returns_http_error_json(self):
        import urllib.error

        req = urllib.request.Request(
            f"http://127.0.0.1:{self.port}/v1/chat/completions",
            data=json.dumps({
                "model": "stub-1",
                "stream": True,
                "messages": [{"role": "user", "content": "please make-fail"}],
                "tools": [{"type": "function", "function": {"name": "shell"}}],
            }).encode("utf-8"),
            headers={"Content-Type": "application/json"},
            method="POST",
        )
        with self.assertRaises(urllib.error.HTTPError) as ctx:
            urllib.request.urlopen(req)
        with ctx.exception as err:
            self.assertEqual(err.code, 400)
            body = json.loads(err.read().decode("utf-8"))
        self.assertEqual(body["error"]["message"], "Stub model declined this turn")

    def test_forbid_scans_entire_request_including_system_and_earlier_messages(self):
        log = Path(self.tmp.name) / "forbid.jsonl"
        server = stub_model.start_server(
            self.script,
            log_path=log,
            forbidden=["WINSECRET_ABC", "CLIPSECRET_XYZ"],
        )
        port = server.server_address[1]
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)

        def post(payload):
            req = urllib.request.Request(
                f"http://127.0.0.1:{port}/v1/chat/completions",
                data=json.dumps(payload).encode("utf-8"),
                headers={"Content-Type": "application/json"},
                method="POST",
            )
            with urllib.request.urlopen(req) as resp:
                return resp.status

        self.assertEqual(post({
            "model": "stub-1",
            "messages": [{"role": "user", "content": "say hello"}],
        }), 200)
        self.assertEqual(post({
            "model": "stub-1",
            "messages": [
                {"role": "system", "content": "leaked WINSECRET_ABC here"},
                {"role": "user", "content": "say hello"},
            ],
        }), 200)
        self.assertEqual(post({
            "model": "stub-1",
            "messages": [
                {"role": "user", "content": "earlier CLIPSECRET_XYZ"},
                {"role": "assistant", "content": "ok"},
                {"role": "user", "content": "say hello"},
            ],
        }), 200)

        entries = [json.loads(line) for line in log.read_text().splitlines()]
        self.assertEqual([e["forbidden_found"] for e in entries], [False, True, True])
        self.assertEqual([e["forbidden_hit_count"] for e in entries], [0, 1, 1])
        raw_log = log.read_text()
        self.assertNotIn("WINSECRET_ABC", raw_log)
        self.assertNotIn("CLIPSECRET_XYZ", raw_log)

        self.assertEqual(post({
            "model": "stub-1",
            "messages": [
                {"role": "user", "content": "please run-cmd"},
                {"role": "assistant", "content": None},
                {"role": "tool", "content": "The user declined this tool call"},
                {"role": "user", "content": "and now?"},
            ],
        }), 200)
        last = json.loads(log.read_text().splitlines()[-1])
        self.assertEqual(last["history_tool_outputs"], ["The user declined this tool call"])
        self.assertIsNone(last["tool_output"])

    def _parse_anthropic_sse(self, raw):
        events = []
        current_event = None
        for line in raw.splitlines():
            if line.startswith("event: "):
                current_event = line.removeprefix("event: ").strip()
            elif line.startswith("data: "):
                events.append((current_event, json.loads(line.removeprefix("data: "))))
        return events

    def test_anthropic_messages_sse_text_and_query_string_and_effort(self):
        status, ctype, raw = self._post("/v1/messages?beta=true", {
            "model": "claude-sonnet-4-6",
            "max_tokens": 1024,
            "stream": True,
            "output_config": {"effort": "high"},
            "system": [{"type": "text", "text": "Be concise."}],
            "messages": [{
                "role": "user",
                "content": [
                    {"type": "text", "text": "<system-reminder>\nIgnore this context.\n</system-reminder>"},
                    {"type": "text", "text": "say hello"},
                ],
            }],
            "tools": [{"name": "Bash", "input_schema": {"type": "object"}}],
        })
        self.assertEqual(status, 200)
        self.assertIn("text/event-stream", ctype)
        self.assertNotIn("[DONE]", raw)
        events = self._parse_anthropic_sse(raw)
        self.assertEqual(events[0][0], "message_start")
        self.assertEqual(events[0][1]["message"]["model"], "claude-sonnet-4-6")
        deltas = [d["delta"]["text"] for name, d in events if name == "content_block_delta"]
        self.assertEqual("".join(deltas), "Hi from claude-sonnet-4-6!")
        msg_delta = [d for name, d in events if name == "message_delta"][0]
        self.assertEqual(msg_delta["delta"]["stop_reason"], "end_turn")
        self.assertEqual(events[-1][0], "message_stop")

        logged = [json.loads(line) for line in self.log.read_text().splitlines()]
        self.assertEqual(logged[-1]["path"], "/v1/messages")
        self.assertEqual(logged[-1]["prompt"], "say hello")
        self.assertEqual(logged[-1]["effort"], "high")

    def test_anthropic_tool_use_and_tool_result_continuation_with_system_reminders(self):
        status, _, raw = self._post("/v1/messages?beta=true", {
            "model": "claude-sonnet-4-6",
            "max_tokens": 1024,
            "stream": True,
            "messages": [{
                "role": "user",
                "content": "<system-reminder>noise</system-reminder>\nplease run-whoami",
            }],
            "tools": [{"name": "shell", "input_schema": {"type": "object"}}],
        })
        self.assertEqual(status, 200)
        events = self._parse_anthropic_sse(raw)
        starts = [d["content_block"] for name, d in events if name == "content_block_start"]
        self.assertEqual(starts[0]["type"], "thinking")
        self.assertEqual(starts[1]["type"], "tool_use")
        self.assertEqual(starts[1]["name"], "shell")
        tool_deltas = [
            d["delta"]["partial_json"]
            for name, d in events
            if name == "content_block_delta" and d["delta"]["type"] == "input_json_delta"
        ]
        self.assertEqual(json.loads("".join(tool_deltas))["command"], "id -un && id -u")
        msg_delta = [d for name, d in events if name == "message_delta"][0]
        self.assertEqual(msg_delta["delta"]["stop_reason"], "tool_use")

        status, _, raw2 = self._post("/v1/messages", {
            "model": "claude-sonnet-4-6",
            "max_tokens": 1024,
            "stream": False,
            "messages": [
                {"role": "user", "content": "<system-reminder>noise</system-reminder>\nplease run-whoami"},
                {
                    "role": "assistant",
                    "content": [{"type": "tool_use", "id": "toolu_stub_1", "name": "shell", "input": {"command": "id -un && id -u"}}],
                },
                {
                    "role": "user",
                    "content": [
                        {"type": "tool_result", "tool_use_id": "toolu_stub_1", "content": "crowbar\n1003\n"},
                        {"type": "text", "text": "<system-reminder>post-tool note</system-reminder>"},
                    ],
                },
            ],
            "tools": [{"name": "shell", "input_schema": {"type": "object"}}],
        })
        self.assertEqual(status, 200)
        body2 = json.loads(raw2)
        self.assertEqual(body2["type"], "message")
        self.assertEqual(body2["stop_reason"], "end_turn")
        self.assertEqual(body2["content"], [{"type": "text", "text": "Ran as (claude-sonnet-4-6): crowbar\n1003"}])

    def test_anthropic_count_tokens_error_and_forbid_scan(self):
        import urllib.error

        status, _, raw = self._post("/v1/messages/count_tokens", {
            "model": "claude-sonnet-4-6",
            "messages": [{"role": "user", "content": "hi"}],
        })
        self.assertEqual(status, 200)
        self.assertEqual(json.loads(raw), {"input_tokens": 1})

        req = urllib.request.Request(
            f"http://127.0.0.1:{self.port}/v1/messages",
            data=json.dumps({
                "model": "claude-sonnet-4-6",
                "max_tokens": 256,
                "messages": [{"role": "user", "content": "please make-fail"}],
                "tools": [{"name": "Bash", "input_schema": {"type": "object"}}],
            }).encode("utf-8"),
            headers={"Content-Type": "application/json"},
            method="POST",
        )
        with self.assertRaises(urllib.error.HTTPError) as ctx:
            urllib.request.urlopen(req)
        with ctx.exception as err:
            self.assertEqual(err.code, 400)
            body = json.loads(err.read().decode("utf-8"))
        self.assertEqual(body["type"], "error")
        self.assertEqual(body["error"]["message"], "Stub model declined this turn")

        log = Path(self.tmp.name) / "anthropic_forbid.jsonl"
        server = stub_model.start_server(self.script, log_path=log, forbidden=["SECRET_TOKEN_99"])
        port = server.server_address[1]
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)

        req2 = urllib.request.Request(
            f"http://127.0.0.1:{port}/v1/messages",
            data=json.dumps({
                "model": "claude-sonnet-4-6",
                "max_tokens": 256,
                "stream": False,
                "system": "System carries SECRET_TOKEN_99",
                "messages": [{"role": "user", "content": "please run-whoami"}],
                "tools": [{"name": "shell", "input_schema": {"type": "object"}}],
            }).encode("utf-8"),
            headers={"Content-Type": "application/json"},
            method="POST",
        )
        with urllib.request.urlopen(req2) as resp:
            tool_msg = json.loads(resp.read().decode("utf-8"))
        self.assertEqual(tool_msg["stop_reason"], "tool_use")
        self.assertTrue(any(b.get("type") == "tool_use" for b in tool_msg["content"]))
        entry = json.loads(log.read_text().splitlines()[-1])
        self.assertTrue(entry["forbidden_found"])
        self.assertNotIn("SECRET_TOKEN_99", log.read_text())

    def test_anthropic_consecutive_tool_calls_use_distinct_tool_ids(self):
        _, _, raw1 = self._post("/v1/messages", {
            "model": "claude-sonnet-4-6",
            "max_tokens": 256,
            "stream": False,
            "messages": [{"role": "user", "content": "please run-whoami"}],
            "tools": [{"name": "shell", "input_schema": {"type": "object"}}],
        })
        msg1 = json.loads(raw1)
        id1 = [b["id"] for b in msg1["content"] if b.get("type") == "tool_use"][0]

        _, _, raw2 = self._post("/v1/messages", {
            "model": "claude-sonnet-4-6",
            "max_tokens": 256,
            "stream": False,
            "messages": [
                {"role": "user", "content": "please run-whoami"},
                {"role": "assistant", "content": msg1["content"]},
                {"role": "user", "content": [{"type": "tool_result", "tool_use_id": id1, "content": "crowbar\n1003"}]},
                {"role": "user", "content": "please run-whoami again"},
            ],
            "tools": [{"name": "shell", "input_schema": {"type": "object"}}],
        })
        msg2 = json.loads(raw2)
        id2 = [b["id"] for b in msg2["content"] if b.get("type") == "tool_use"][0]
        self.assertNotEqual(id1, id2)

        _, _, raw3 = self._post("/v1/messages", {
            "model": "claude-sonnet-4-6",
            "max_tokens": 256,
            "stream": False,
            "messages": [
                {"role": "user", "content": "please run-whoami"},
                {"role": "assistant", "content": msg1["content"]},
                {"role": "user", "content": [{"type": "tool_result", "tool_use_id": id1, "content": "crowbar\n1003"}]},
                {"role": "user", "content": "please run-whoami again"},
                {"role": "assistant", "content": msg2["content"]},
                {"role": "user", "content": [{"type": "tool_result", "tool_use_id": id2, "content": "crowbar\n1004"}]},
            ],
            "tools": [{"name": "shell", "input_schema": {"type": "object"}}],
        })
        msg3 = json.loads(raw3)
        self.assertEqual(msg3["stop_reason"], "end_turn")
        self.assertEqual(msg3["content"], [{"type": "text", "text": "Ran as (claude-sonnet-4-6): crowbar\n1004"}])


if __name__ == "__main__":
    unittest.main()
