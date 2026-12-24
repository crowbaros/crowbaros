#!/usr/bin/env python3
"""A scripted Model for the real Claude Code CLI, on the Messages API.

Prints its loopback port. A prompt of "What is set?" gets a JSON answer with
what the request asks of the Model. "Start a helper" runs a workflow of one
subagent, whose own request waits until it is stopped. "Run these: " takes a
JSON list of tool names and inputs, runs them side by side and answers with
what they returned.
"""
import contextlib
import http.server
import json
import time
import uuid

WORKFLOW = """export const meta = { name: 'wait', description: 'Wait', phases: [{ title: 'Wait' }] }
phase('Wait')
return await agent('Helper waits', { label: 'waiter', phase: 'Wait' })
"""


def said(message):
    content = message["content"]
    return content if isinstance(content, str) else " ".join(b.get("text", b["type"]) for b in content)


def last_words(request):
    recent = []
    for message in reversed(request["messages"]):
        if message["role"] == "assistant":
            break
        if message["role"] == "user":
            recent.append(said(message))
    return " ".join(recent)


def ultracode(request):
    told = " ".join(said(message) for message in request["messages"] if message["role"] == "system")
    return told.rfind("Ultracode is on") > told.rfind("Ultracode is off")


def text(words):
    return [({"type": "text", "text": ""}, {"type": "text_delta", "text": words})], "end_turn"


def calls(*wanted):
    return [({"type": "tool_use", "id": f"toolu_{uuid.uuid4().hex}", "name": name, "input": {}},
             {"type": "input_json_delta", "partial_json": json.dumps(arguments)}) for name, arguments in wanted], "tool_use"


def returned(request):
    content = request["messages"][-1]["content"]
    results = [] if isinstance(content, str) else [b for b in content if b["type"] == "tool_result"]
    return [result["content"] for result in results]


def reply(request):
    words = last_words(request)
    names = [tool["name"] for tool in request.get("tools", [])]
    if "Helper waits" in words:
        time.sleep(60)
    elif "Start a helper" in words and "Workflow" in names:
        return calls(("Workflow", {"script": WORKFLOW}))
    elif returned(request):
        return text(json.dumps(returned(request)))
    elif "Run these: " in words and "Bash" in names:
        return calls(*json.JSONDecoder().raw_decode(words.split("Run these: ")[-1])[0])
    elif "What is set?" in words and names:
        return text(json.dumps({
            "speed": request.get("speed", "standard"),
            "effort": request.get("output_config", {}).get("effort"),
            "ultracode": ultracode(request),
        }))
    return text("Done")


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def answer(self, body, kind="application/json"):
        self.send_response(200)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        with contextlib.suppress(BrokenPipeError):
            self.wfile.write(body)

    def do_HEAD(self):
        self.answer(b"")

    def do_GET(self):
        self.answer(b"{}")

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])) or b"{}")
        if not self.path.startswith("/v1/messages?") and self.path != "/v1/messages":
            return self.answer(b'{"input_tokens": 1}')
        blocks, reason = reply(request)
        usage = {"input_tokens": 1, "output_tokens": 1}
        message = {"id": "msg_stub", "type": "message", "role": "assistant", "model": request["model"],
                   "content": [], "stop_reason": None, "stop_sequence": None, "usage": usage}
        if not request.get("stream"):
            whole = {**message, "content": [{"type": "text", "text": "Done"}], "stop_reason": "end_turn"}
            return self.answer(json.dumps(whole).encode())
        events = (
            {"type": "message_start", "message": message},
            *(event for index, (block, delta) in enumerate(blocks) for event in (
                {"type": "content_block_start", "index": index, "content_block": block},
                {"type": "content_block_delta", "index": index, "delta": delta},
                {"type": "content_block_stop", "index": index},
            )),
            {"type": "message_delta", "delta": {"stop_reason": reason, "stop_sequence": None}, "usage": usage},
            {"type": "message_stop"},
        )
        self.answer("".join(f"event: {e['type']}\ndata: {json.dumps(e)}\n\n" for e in events).encode(),
                    "text/event-stream")


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
print(server.server_port, flush=True)
server.serve_forever()
