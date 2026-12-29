#!/usr/bin/env python3
"""A scripted Model for the real Claude Code and OpenCode.

Usage: model_stub.py claude CALLS FOLDER
       model_stub.py opencode CALLS FOLDER

Prints its loopback port. A session told to `Make the calls` makes each tool
call in CALLS, a JSON list of `{"name", "arguments"}`, one per request. Its
answer is then a JSON list of what each tool said, with the names of the tools
it was offered last. A tool that finds others says their names.

For Claude Code it is the address in ANTHROPIC_BASE_URL. OpenCode has the
address of its provider built in, so for it this is an HTTPS proxy that answers
as `opencode.ai` itself, with the certificate it leaves in FOLDER, and refuses
every other name.
"""
import gzip
import http.server
import itertools
import json
from pathlib import Path
import ssl
import subprocess
import sys
import time

STYLE = sys.argv[1]
MESSAGES = itertools.count(1)
CALLS = json.loads(sys.argv[2])
HOSTS = ("opencode.ai", "models.opencode.ai")
MODEL = {"id": "example-free", "name": "Example Free", "attachment": False, "reasoning": True, "tool_call": True,
         "temperature": True, "release_date": "2026-01-01", "last_updated": "2026-01-01",
         "modalities": {"input": ["text"], "output": ["text"]}, "open_weights": True,
         "cost": {"input": 0, "output": 0}, "limit": {"context": 200000, "output": 32000},
         "reasoning_options": [{"type": "effort", "values": ["low", "medium", "high"]}]}
CATALOG = {"opencode": {"id": "opencode", "name": "OpenCode", "env": ["OPENCODE_API_KEY"],
                        "npm": "@ai-sdk/openai-compatible", "api": "https://opencode.ai/zen/v1",
                        "doc": "https://opencode.ai/docs", "models": {MODEL["id"]: MODEL}}}


def text(content):
    if isinstance(content, str):
        return content
    return "".join(part.get("text", part.get("tool_name", part["type"])) for part in content or [])


def results(messages):
    for message in messages:
        if message["role"] == "tool":
            yield text(message["content"])
        elif isinstance(message["content"], list):
            yield from (text(part.get("content")) for part in message["content"] if part["type"] == "tool_result")


def reminder(request, tools):
    messages = request["messages"]
    said = list(results(messages))
    key = "mcp__crowbar__set_wait" if STYLE == "claude" else "crowbar_set_wait"
    if STYLE == "claude" and key not in tools and not said:
        return {"id": "load", "name": "ToolSearch", "arguments": {"query": f"select:{key}"}}, None
    offered = [tool.get("function", tool) for tool in request["tools"]]
    description = next((t.get("description", "") for t in offered if t["name"] == key), "")
    if "reminder" not in description.lower() or "restart" not in description.lower():
        return None, f"No guidance for reminders in {description}"
    if not said or (STYLE == "claude" and len(said) == 1 and key in said[0]):
        return {"id": "reminder", "name": key, "arguments": {
            "on": "time", "in_minutes": 8, "note": "Remind me to read the draft."}}, None
    return None, said[-1]


def asked(message, prompt):
    if message["role"] != "user":
        return False
    content = message["content"]
    if isinstance(content, str):
        return content.strip() == prompt
    return any(part["type"] == "text" and part["text"].strip() == prompt for part in content)


def inspect_jobs(messages, tools):
    start = next((i for i in reversed(range(len(messages)))
                  if asked(messages[i], "Check for scheduled jobs.")), None)
    if start is None:
        return None, "No inspection prompt"
    if len(messages) - start > 8:
        return None, "CronList was unavailable after tool search"
    inspected = False
    for message in messages[start:]:
        if not isinstance(message["content"], list):
            continue
        for part in message["content"]:
            if message["role"] == "assistant" and part["type"] == "tool_use":
                inspected = part["id"] == "inspect_jobs" and part["name"] == "CronList"
            if (inspected and message["role"] == "user" and part["type"] == "tool_result"
                    and part["tool_use_id"] == "inspect_jobs" and not part.get("is_error")):
                return None, text(part["content"])
    if inspected:
        return None, "No result for the inspection"
    if "CronList" not in tools:
        return {"id": "load_list", "name": "ToolSearch", "arguments": {"query": "select:CronList"}}, None
    return {"id": "inspect_jobs", "name": "CronList", "arguments": {}}, None


def check_native_child(messages):
    question = "Can the assistant schedule a review?"
    start = next((i for i in reversed(range(len(messages)))
                  if messages[i]["role"] == "user" and question in text(messages[i]["content"])), None)
    if start is None:
        return None
    said = list(results(messages[start:]))
    if STYLE == "opencode":
        steps = [
            ("execute", {"code": "return (await search({namespace:'automation'})).items.map(t=>t.path)"}),
            ("execute", {"code": "return await tools.automation.create({name:'Review',trigger:{type:'at',at:'in 4 hours'},"
                         "action:{type:'prompt',prompt:'Review the book.'}})"}),
        ]
    else:
        steps = [
            ("ToolSearch", {"query": "select:CronCreate,ScheduleWakeup", "max_results": 2}),
            ("CronCreate", {"cron": "12 8 * * *", "prompt": "Review the book.", "recurring": True}),
            ("ScheduleWakeup", {"delaySeconds": 900, "reason": "Review the book.", "prompt": "Read the draft."}),
        ]
    if len(said) < len(steps):
        name, arguments = steps[len(said)]
        return {"id": f"child_{len(said)}", "name": name, "arguments": arguments}, None
    with open(f"{sys.argv[3]}/schedule-results.json", "w", encoding="utf-8") as output:
        json.dump(said, output)
    return None, "I checked the scheduling tools."


def wait_for_file(name):
    path = Path(sys.argv[3], "work", name)
    deadline = time.monotonic() + 25
    while not path.exists() and time.monotonic() < deadline:
        time.sleep(0.05)
    return path.exists()


def review_on_report(messages):
    said = list(results(messages))
    if not said:
        return {"id": "start", **CALLS[0]}, None
    count = 2 if "parallel" in CALLS[0] else 1
    reports = sum(text(m["content"]).count("<task-notification>") for m in messages if m["role"] == "user")
    if not reports:
        return None, "Waiting for the draft."
    if reports < count:
        return None, "Waiting for the other draft."
    said = said[count:]
    if len(said) + 1 < len(CALLS):
        return {"id": f"review_{len(said)}", **CALLS[len(said) + 1]}, None
    try:
        tasks = json.loads(said[2])["tasks"]
    except (ValueError, KeyError, TypeError):
        return None, json.dumps(said[1:])
    index = len(said) + 1 - len(CALLS)
    if index < len(tasks) and wait_for_file("reviews-ready"):
        return {"id": f"read_{index}", "name": "mcp__crowbar__task_result",
                "arguments": {"task": tasks[index]["task"]}}, None
    return None, json.dumps(said[1:])


def check_targets(messages):
    said = list(results(messages))
    if not said:
        return {"id": "search", "name": "ToolSearch",
                "arguments": {"query": "select:mcp__crowbar__delegate_targets"}}, None
    if len(said) == 1:
        return {"id": "targets", "name": "mcp__crowbar__delegate_targets", "arguments": {}}, None
    return None, said[-1]


def opencode_report(messages):
    said = list(results(messages))
    if not said:
        return {"id": "launch", **CALLS[0]}, None
    if "sessionID" not in said[0]:
        return None, said[0]
    if not Path(sys.argv[3], "work", "draft-ready").exists():
        return None, "Waiting for the draft."
    if len(said) == 1:
        return {"id": "targets", "name": "crowbar_delegate_targets", "arguments": {}}, None
    return None, said[-1]


def step(request):
    """The next call to make, or the text to answer with."""
    tools = [tool.get("function", tool)["name"] for tool in request.get("tools") or []]
    body = json.dumps(request["messages"])
    if STYLE == "opencode" and tools:
        if any(asked(m, "Find reviewers after the helper reports.") for m in request["messages"]):
            return opencode_report(request["messages"])
        if "Inspect the draft as a helper." in body:
            return None, "The draft is ready." if wait_for_file("draft-ready") else "No draft."
    if tools and "Can the assistant schedule a review?" in body:
        if check := check_native_child(request["messages"]):
            return check
    if tools and "Remind me to read the draft in eight minutes." in body:
        return reminder(request, tools)
    if tools and "List separate reminders." in body:
        said = list(results(request["messages"]))
        if not said:
            code = "return await tools.automation.list({})"
            return {"id": "inspect", "name": "execute", "arguments": {"code": code}}, None
        return None, said[-1]
    if STYLE == "opencode" and tools and any(asked(m, "Read the timetable.") for m in request["messages"]):
        with open(f"{sys.argv[3]}/delivered", "w", encoding="utf-8") as output:
            output.write("Reminder received")
        return None, "The notes are ready."
    if tools and "Set a separate reminder." in body:
        said = list(results(request["messages"]))
        if not said:
            code = ("return await tools.automation.create({name:'Independent reminder',"
                    "trigger:{type:'at',at:'in 45 seconds'},action:{type:'prompt',prompt:'Read the timetable.'}})")
            return {"id": "outside", "name": "execute", "arguments": {"code": code}}, None
        return None, said[-1]
    if STYLE == "claude" and tools and "Check for scheduled jobs." in body:
        return inspect_jobs(request["messages"], tools)
    if STYLE == "claude" and tools:
        user = next((message for message in reversed(request["messages"]) if message["role"] == "user"), None)
        for index, message in enumerate(request["messages"]):
            if asked(message, "Check who can review the draft."):
                return check_targets(request["messages"][index:])
            if asked(message, "Check the draft in the background."):
                if not wait_for_file("draft-ready"):
                    return None, "No draft."
                if "parallel" not in CALLS[0]:
                    call, answer = check_targets(request["messages"][index:])
                    if call:
                        return call, None
                    Path(sys.argv[3], "helper-answer").write_text(answer, encoding="utf-8")
                return None, "The draft is ready."
        for part in ("heading", "ending"):
            if user and asked(user, f"Review the {part}."):
                return None, f"The {part} is clear."
        if any(asked(m, "Review when the background work reports.") for m in request["messages"]):
            return review_on_report(request["messages"])
        if user and asked(user, "Read the next draft."):
            return None, "The next draft is ready."
    if not tools or "Make the calls" not in body:
        return None, "ready"
    said = list(results(request["messages"]))
    if len(said) < len(CALLS):
        call = {"id": f"call_{len(said)}", **CALLS[len(said)]}
        if call["name"] == "shared_book":
            call["name"] = next((name for name in tools if "lever_books_" in name and name.endswith("_shared_book")), "")
            if not call["name"]:
                return None, "Missing the shared book tool."
        if call["name"] == "CronDelete" and call["arguments"]["id"] == "$listed":
            call["arguments"] = {"id": said[-1].split(" — ")[0]}
        return call, None
    return None, json.dumps([*said, json.dumps(sorted(tools))])


def claude(request):
    call, answer = step(request)
    if call:
        block = {"type": "tool_use", "id": call["id"], "name": call["name"], "input": {}}
        delta = {"type": "input_json_delta", "partial_json": json.dumps(call["arguments"])}
    else:
        block, delta = {"type": "text", "text": ""}, {"type": "text_delta", "text": answer}
    blocks = [(block, delta)]
    if call and call.get("parallel"):
        other = call["parallel"]
        blocks.append(({"type": "tool_use", "id": "parallel", "name": other["name"], "input": {}},
                       {"type": "input_json_delta", "partial_json": json.dumps(other["arguments"])}))
    events = []
    for index, (item, change) in enumerate(blocks):
        events.extend((
            {"type": "content_block_start", "index": index, "content_block": item},
            {"type": "content_block_delta", "index": index, "delta": change},
            {"type": "content_block_stop", "index": index},
        ))
    for event in (
        {"type": "message_start", "message": {
            "id": f"msg_{next(MESSAGES)}", "type": "message", "role": "assistant", "model": request["model"], "content": [],
            "stop_reason": None, "stop_sequence": None, "usage": {"input_tokens": 1, "output_tokens": 1}}},
        *events,
        {"type": "message_delta", "delta": {"stop_reason": "tool_use" if call else "end_turn", "stop_sequence": None},
         "usage": {"output_tokens": 1}},
        {"type": "message_stop"},
    ):
        yield f"event: {event['type']}\ndata: {json.dumps(event)}\n\n"


def opencode(request):
    call, answer = step(request)
    delta = {"role": "assistant", "content": answer}
    if call:
        delta = {"role": "assistant", "tool_calls": [{
            "index": 0, "id": call["id"], "type": "function",
            "function": {"name": call["name"], "arguments": json.dumps(call["arguments"])}}]}
    base = {"id": "answer", "object": "chat.completion.chunk", "created": 1, "model": request["model"]}
    ended = {"index": 0, "delta": {}, "finish_reason": "tool_calls" if call else "stop"}
    for chunk in (
        {**base, "choices": [{"index": 0, "delta": delta, "finish_reason": None}]},
        {**base, "choices": [ended], "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}},
    ):
        yield f"data: {json.dumps(chunk)}\n\n"
    yield "data: [DONE]\n\n"


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def reply(self, body, kind="application/json"):
        self.send_response(200)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def body(self):
        if self.headers.get("transfer-encoding", "").lower() != "chunked":
            data = self.rfile.read(int(self.headers.get("content-length", 0)))
        else:
            data = b""
            while size := int(self.rfile.readline(), 16):
                data += self.rfile.read(size)
                self.rfile.readline()
            self.rfile.readline()
        return gzip.decompress(data) if self.headers.get("content-encoding") == "gzip" else data

    def do_CONNECT(self):
        if self.path.partition(":")[0] not in HOSTS:
            return self.send_error(403)
        self.send_response(200)
        self.end_headers()
        self.connection = CONTEXT.wrap_socket(self.connection, server_side=True)
        self.rfile = self.connection.makefile("rb")
        self.wfile = self.connection.makefile("wb", 0)

    def do_HEAD(self):
        self.send_response(200)
        self.send_header("content-length", "0")
        self.end_headers()

    def do_GET(self):
        self.reply(json.dumps(CATALOG if "api.json" in self.path else {}).encode())

    def do_POST(self):
        request = json.loads(self.body() or b"{}")
        if "count_tokens" in self.path:
            self.reply(b'{"input_tokens":1}')
        elif "messages" in request:
            events = claude(request) if STYLE == "claude" else opencode(request)
            self.reply("".join(events).encode(), "text/event-stream")
        else:
            self.reply(b"{}")


class Server(http.server.ThreadingHTTPServer):
    def handle_error(self, request, client_address):
        if not isinstance(sys.exception(), OSError):
            super().handle_error(request, client_address)


if STYLE == "opencode":
    certificate, key = (f"{sys.argv[3]}/{name}.pem" for name in ("certificate", "key"))
    subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes",
                    "-days", "2", "-subj", "/CN=opencode.ai", "-addext",
                    "subjectAltName=" + ",".join(f"DNS:{host}" for host in HOSTS),
                    "-keyout", key, "-out", certificate], check=True, stderr=subprocess.DEVNULL)
    CONTEXT = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    CONTEXT.load_cert_chain(certificate, key)
server = Server(("127.0.0.1", 0), Handler)
print(server.server_port, flush=True)
server.serve_forever()
