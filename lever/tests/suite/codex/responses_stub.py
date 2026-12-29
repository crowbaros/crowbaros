#!/usr/bin/env python3
"""A scripted Model for the real Codex CLI, on the Responses API.

Usage: responses_stub.py plain|code-mode CALLS [PORT]

Prints its loopback port, then answers each request with the next tool call in
CALLS, a JSON list of `{"name", "arguments"}` for the Crowbar bridge, or for
Codex itself with `"native": true` and the `"namespace"` it has, if any. One
with `"side": true` is made only in a Side, on the parent its instructions name,
and one with `"delegate": true` only by a child that was given a task. A call named
`offered` lists the tools the Model was given instead. After the last one, its
answer is a JSON list of what each tool said. Codex lists no
tools in the request of a Model that calls them through code mode. The answer
says so when Codex and the wanted style differ. "Which speed?" is answered with
the service tier the request asks for, "Which guidance?" with whether the
request carries the AGENTS.md of the tests. A helper told to `Keep looking` runs one
short command after another. A message that is `Run` and a JSON list of commands
has them run in turn. `HELPER` in an argument is the helper that the
first call started. When CALLS is the word "developer", each answer lists the
text blocks of the developer messages the Model was sent, without Codex's own
tagged ones. With the word "user" it lists those of the user messages.
"""
import http.server
import json
import re
import sys
import time

CODE_MODE = sys.argv[1] == "code-mode"
CALLS = json.loads(sys.argv[2])
OUTPUTS = ("function_call_output", "custom_tool_call_output")


def said(item):
    output = item["output"]
    text = output if isinstance(output, str) else output[-1].get("text", output[-1]["type"])
    if item["type"] == "custom_tool_call_output":
        try:
            return json.loads(text)["content"][0]["text"]
        except (ValueError, LookupError, TypeError):
            return text
    return text


def names(tools):
    for tool in tools:
        yield from names(tool["tools"]) if "tools" in tool else [tool.get("name", tool["type"])]


def message(text):
    return {"type": "message", "id": "answer", "role": "assistant",
            "content": [{"type": "output_text", "text": text}]}


def told(request):
    blocks = [block["text"] for item in request["input"] if item.get("role") == CALLS
              for block in item["content"]]
    return message(json.dumps([text for text in blocks if CALLS == "user" or not text.lstrip().startswith("<")]))


def ordered(request):
    """The commands the last `Run` message lists, and what was said since."""
    items = request["input"]
    for at in range(len(items) - 1, -1, -1):
        for block in items[at].get("content") or [] if items[at].get("role") == "user" else []:
            if block.get("text", "").startswith("Run ["):
                since = [item for item in items[at:] if item.get("type") in OUTPUTS]
                return json.loads(block["text"].removeprefix("Run ")), since
    return [], []


def reply(request):
    if CALLS in ("developer", "user"):
        return told(request)
    if CALLS and "review" in CALLS[0] and request.get("client_metadata", {}).get("x-openai-subagent") == "guardian":
        outcome = CALLS[0]["review"]
        if outcome == "timeout":
            time.sleep(20)
            outcome = "allow"
        return message(json.dumps({"outcome": outcome}))
    if "Which speed?" in json.dumps(request["input"][-1]):
        return message(request.get("service_tier") or "standard")
    if "Which guidance?" in json.dumps(request["input"][-1]):
        return message("guided" if "Keep entries short." in json.dumps(request) else "unguided")
    commands, since = ordered(request)
    if len(since) < len(commands):
        return {"type": "function_call", "id": f"run-{len(since)}", "call_id": f"run-{len(request['input'])}",
                "name": "exec_command", "arguments": json.dumps({"cmd": commands[len(since)]})}
    if commands:
        return message(json.dumps([said(item) for item in since]))
    if CODE_MODE == bool(request.get("tools")):
        return message("Codex did not offer its tools in the wanted style.")
    outputs = [item for item in request["input"] if item.get("type") in OUTPUTS]
    if CALLS == "github":
        from github_wait import step
        call, answer = step("codex", request, [said(item) for item in outputs], list(names(request.get("tools", []))))
        if not call:
            return message(answer)
        return {"type": "function_call", "id": call["id"], "call_id": call["id"],
                "namespace": "mcp__crowbar" if call["name"] == "set_wait" else None,
                "name": call["name"], "arguments": json.dumps(call["arguments"])}
    beside = re.search(r"alongside thread (t-\w+)", json.dumps(request["input"]))
    delegate = "<delegated-task>" in json.dumps(request["input"])
    calls = [call for call in CALLS if (beside or not call.get("side")) and (delegate or not call.get("delegate"))]
    turn = len(outputs)
    if any(item.get("role") == "user" and "Keep looking" in json.dumps(item) for item in request["input"]):
        return {"type": "function_call", "id": f"look-{turn}", "call_id": f"look-{turn}", "name": "exec_command",
                "arguments": json.dumps({"cmd": "sleep 1"})}
    offered = list(names(request.get("tools", [])))
    if turn == len(calls):
        return message(json.dumps([said(item) for item in outputs] + ([] if CODE_MODE else [json.dumps(offered)])))
    call = calls[turn]
    parent = {"thread_id": beside[1]} if call.get("side") and not call.get("native") else {}
    arguments = json.dumps({**call["arguments"], **parent})
    if '"HELPER"' in arguments:
        arguments = arguments.replace("HELPER", json.loads(said(outputs[0]))["agent_id"])
    native = call.get("native", False)
    if not CODE_MODE:
        return {"type": "function_call", "id": f"item-{turn}", "call_id": f"call-{turn}",
                "namespace": call.get("namespace") if native else "mcp__crowbar",
                "name": call["name"], "arguments": arguments}
    tool = call["name"] if native else f"mcp__crowbar__{call['name']}"
    script = f"text(JSON.stringify(await tools.{tool}({arguments})));"
    if call["name"] == "offered":
        script = "text(JSON.stringify(ALL_TOOLS.map(tool => tool.name)));"
    if call["name"] == "shared_book":
        script = ("const entry = ALL_TOOLS.find(t => t.name.startsWith('mcp__lever_books_') && "
                  "t.name.endsWith('__shared_book')); text(JSON.stringify(await tools[entry.name]({})));")
    return {"type": "custom_tool_call", "id": f"item-{turn}", "call_id": f"call-{turn}",
            "name": "exec", "input": script}


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        usage = {"input_tokens": 1, "input_tokens_details": None, "output_tokens": 1,
                 "output_tokens_details": None, "total_tokens": 2}
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for event in (
            {"type": "response.created", "response": {"id": "response"}},
            {"type": "response.output_item.done", "item": reply(request)},
            {"type": "response.completed", "response": {"id": "response", "usage": usage}},
        ):
            self.wfile.write(f"event: {event['type']}\ndata: {json.dumps(event)}\n\n".encode())


server = http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[3]) if len(sys.argv) > 3 else 0), Handler)
print(server.server_port, flush=True)
server.serve_forever()
