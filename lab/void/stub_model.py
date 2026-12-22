#!/usr/bin/env python3
"""OpenAI and Anthropic-compatible scripted stub Model for CrowbarOS lab checks.

Speaks `/v1/chat/completions` (OpenAI streaming SSE and non-streaming JSON),
`/v1/messages` and `/v1/messages/count_tokens` (Anthropic Messages API
streaming SSE and non-streaming JSON), `/v1/models`, and `/health` using only
the Python standard library. Installed only in lab images (`--lab-account`),
never in a person's image.

Usage:
    stub_model.py --script <path> [--host 127.0.0.1] [--port 0]
                  [--port-file <path>] [--log <path>]
"""
import argparse
import http.server
import json
import os
from pathlib import Path
import re
import signal
import sys
import threading
import time


HOLD_LIMIT_S = 120
SYSTEM_REMINDER_RE = re.compile(r"<system-reminder>.*?</system-reminder>", re.DOTALL)


def _extract_text(content):
    """Extracts plain text from an OpenAI message `content` field."""
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        parts = []
        for item in content:
            if isinstance(item, dict) and isinstance(item.get("text"), str):
                parts.append(item["text"])
        return "\n".join(parts)
    return ""


def _count_images(messages):
    """How many pictures the person's messages carry."""
    return sum(isinstance(item, dict) and item.get("type") == "image_url"
               for msg in messages if isinstance(msg, dict) and msg.get("role") == "user"
               and isinstance(msg.get("content"), list) for item in msg["content"])


def _latest_turn(messages):
    """Returns `(system_text, prompt_text, tool_output)` for the latest turn.

    Only tool outputs that appear *after* the latest user message belong to
    this turn, so a tool call on an earlier turn does not mask a new turn.
    """
    system_parts = []
    last_user_idx = -1
    user_parts = []
    for idx, msg in enumerate(messages):
        if not isinstance(msg, dict):
            continue
        role = msg.get("role")
        if role == "system":
            system_parts.append(_extract_text(msg.get("content", "")))
        elif role == "user":
            text = _extract_text(msg.get("content", ""))
            if text:
                if last_user_idx != idx - 1:
                    user_parts = []
                user_parts.append(text)
                last_user_idx = idx
    prompt_text = "\n".join(user_parts)
    tool_output = None
    if last_user_idx >= 0:
        for msg in messages[last_user_idx + 1:]:
            if isinstance(msg, dict) and msg.get("role") == "tool":
                tool_output = _extract_text(msg.get("content", ""))
    return "\n".join(system_parts), prompt_text, tool_output


def _outputs_in_turn(messages):
    """How many tool outputs came after the latest user message."""
    last_user = max((n for n, m in enumerate(messages) if isinstance(m, dict) and m.get("role") == "user"), default=-1)
    return sum(isinstance(m, dict) and m.get("role") == "tool" for m in messages[last_user + 1:])


def _tool_outputs(messages):
    """Every tool output in the conversation so far, in order: what the
    harness told the Model of each act, a refused one included."""
    return [
        _extract_text(msg.get("content", ""))
        for msg in messages
        if isinstance(msg, dict) and msg.get("role") == "tool"
    ]


def _strip_system_reminders(text):
    return SYSTEM_REMINDER_RE.sub("", text).strip()


def _extract_anthropic_system(system):
    if isinstance(system, str):
        return system
    if isinstance(system, list):
        parts = []
        for item in system:
            if isinstance(item, dict) and isinstance(item.get("text"), str):
                parts.append(item["text"])
        return "\n".join(parts)
    return ""


def _extract_anthropic_tool_result(block):
    content = block.get("content")
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        parts = []
        for item in content:
            if isinstance(item, dict) and isinstance(item.get("text"), str):
                parts.append(item["text"])
        return "\n".join(parts)
    return ""


def _latest_turn_anthropic(body):
    """Returns `(system_text, prompt_text, tool_output)` for an Anthropic Messages body.

    Anthropic carries `tool_result` blocks inside `role == "user"` messages; a
    `tool_result`-only user turn (plus optional `<system-reminder>` blocks) keeps
    the current user prompt intact and updates `tool_output`.
    """
    system_text = _extract_anthropic_system(body.get("system"))
    messages = body.get("messages") or []
    prompt_parts = []
    tool_output = None
    for msg in messages:
        if not isinstance(msg, dict) or msg.get("role") != "user":
            continue
        content = msg.get("content", "")
        if isinstance(content, str):
            cleaned = _strip_system_reminders(content)
            if cleaned:
                prompt_parts = [cleaned]
                tool_output = None
            continue
        if isinstance(content, list):
            user_texts = []
            saw_tool_result = False
            last_tool_text = None
            for item in content:
                if not isinstance(item, dict):
                    continue
                kind = item.get("type")
                if kind == "tool_result":
                    saw_tool_result = True
                    last_tool_text = _extract_anthropic_tool_result(item)
                elif kind == "text" and isinstance(item.get("text"), str):
                    cleaned = _strip_system_reminders(item["text"])
                    if cleaned:
                        user_texts.append(cleaned)
            if user_texts:
                prompt_parts = user_texts
                tool_output = last_tool_text if saw_tool_result else None
            elif saw_tool_result:
                tool_output = last_tool_text
    return system_text, "\n".join(prompt_parts), tool_output


def _tool_outputs_anthropic(messages):
    """Every `tool_result` output in an Anthropic conversation, in order."""
    out = []
    for msg in messages:
        if not isinstance(msg, dict) or msg.get("role") != "user":
            continue
        content = msg.get("content")
        if not isinstance(content, list):
            continue
        for item in content:
            if isinstance(item, dict) and item.get("type") == "tool_result":
                out.append(_extract_anthropic_tool_result(item))
    return out


def _is_title_request(system_text, has_tools):
    """Detects OpenCode's background title-generation chat requests."""
    if has_tools:
        return False
    lowered = system_text.lower()
    return "title" in lowered or "summarize" in lowered


def _is_anthropic_auxiliary_request(body, system_text, has_tools):
    """Detects Claude Code warmup, quota, or title-generation calls without tools."""
    if has_tools:
        return False
    if body.get("max_tokens") == 1:
        return True
    lowered = system_text.lower()
    return any(word in lowered for word in ("title", "summarize", "topic", "quota", "classifier"))


def _render(template, *, model, prompt, tool_output):
    return (
        template
        .replace("{model}", model)
        .replace("{prompt}", prompt)
        .replace("{tool_output}", (tool_output or "").strip())
    )


def _match_rule(script, *, model, system_text, prompt, tool_output, has_tools, default_tool_id, answered=0):
    matched = None
    for rule in script.get("rules", []):
        needle = rule.get("match")
        if (needle is None or needle in prompt) and rule.get("match_system", "") in system_text:
            matched = rule
            break

    if matched is not None:
        if matched.get("error"):
            err = matched["error"]
            return {
                "kind": "error",
                "status": int(err.get("status", 400)),
                "message": str(err.get("message", "Stub model error")),
                "type": str(err.get("type", "invalid_request_error")),
            }
        # The calls after the first, each made once the one before it is answered.
        calls = [matched["tool_call"], *matched.get("then", [])] if matched.get("tool_call") else []
        if has_tools and (tool_output is None or 0 < answered < len(calls)) and calls:
            call = calls[answered] if tool_output is not None else calls[0]
            args = call.get("arguments", {})
            # Read arguments written at runtime (e.g. dynamically assigned window IDs).
            args_file = call.get("arguments_file")
            if args_file and Path(args_file).exists():
                args = Path(args_file).read_text(encoding="utf-8").strip()
            args_json = args if isinstance(args, str) else json.dumps(args)
            return {
                "kind": "tool_call",
                "id": str(call.get("id") or (f"{default_tool_id}_{answered}" if answered else default_tool_id)),
                "name": str(call["name"]),
                "arguments": args_json,
                "reasoning": matched.get("reasoning"),
                # Gate releasing the tool call until the test creates this sentinel file.
                "hold_until": call.get("hold_until") or (None if answered else matched.get("hold_until")),
            }
        if tool_output is not None and "after_tool" in matched:
            return {
                "kind": "text",
                "text": _render(matched["after_tool"], model=model, prompt=prompt, tool_output=tool_output),
            }
        if "reply" in matched:
            return {
                "kind": "text",
                "text": _render(matched["reply"], model=model, prompt=prompt, tool_output=tool_output),
                "reasoning": matched.get("reasoning"),
            }

    if tool_output is not None:
        template = script.get("default_after_tool", "Tool output: {tool_output}")
    else:
        template = script.get("default_reply", "Stub ({model}): {prompt}")
    return {
        "kind": "text",
        "text": _render(template, model=model, prompt=prompt, tool_output=tool_output),
    }


def decide_response(script, body):
    """Decides a response for an OpenAI `/v1/chat/completions` body."""
    model = str(body.get("model") or "stub-1")
    messages = body.get("messages") or []
    tools = body.get("tools") or []
    has_tools = bool(tools)
    system_text, prompt, tool_output = _latest_turn(messages)

    if _is_title_request(system_text, has_tools):
        return {"kind": "text", "text": script.get("title_reply", "Stub thread")}

    return _match_rule(
        script,
        model=model,
        system_text=system_text,
        prompt=prompt,
        tool_output=tool_output,
        has_tools=has_tools,
        default_tool_id="call_stub_1",
        answered=_outputs_in_turn(messages),
    )


def decide_anthropic_response(script, body, default_tool_id="toolu_stub_1"):
    """Decides a response for an Anthropic `/v1/messages` body."""
    model = str(body.get("model") or "stub-1")
    tools = body.get("tools") or []
    has_tools = bool(tools)
    system_text, prompt, tool_output = _latest_turn_anthropic(body)

    if _is_anthropic_auxiliary_request(body, system_text, has_tools):
        return {"kind": "text", "text": script.get("title_reply", "Stub thread")}

    return _match_rule(
        script,
        model=model,
        system_text=system_text,
        prompt=prompt,
        tool_output=tool_output,
        has_tools=has_tools,
        default_tool_id=default_tool_id,
    )


def make_handler(script, log_path=None, forbidden=None):
    forbidden_terms = [term for term in (forbidden or []) if term]
    log_lock = threading.Lock()
    counter_lock = threading.Lock()
    counter = [0]
    tool_counter = [0]

    def next_id():
        with counter_lock:
            counter[0] += 1
            return f"chatcmpl-stub-{counter[0]}"

    def next_tool_id():
        with counter_lock:
            tool_counter[0] += 1
            return f"toolu_stub_{tool_counter[0]}"

    def append_log(entry):
        if not log_path:
            return
        with log_lock:
            with open(log_path, "a", encoding="utf-8") as handle:
                handle.write(json.dumps(entry) + "\n")
                handle.flush()

    class StubHandler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, fmt, *args):
            pass

        def _send_json(self, status, payload):
            raw = json.dumps(payload).encode("utf-8")
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)

        def do_GET(self):
            path = self.path.split("?", 1)[0]
            if path == "/health":
                self._send_json(200, {"ok": True})
                return
            if path in ("/v1/models", "/models"):
                models = script.get("models") or ["stub-1"]
                self._send_json(200, {
                    "object": "list",
                    "data": [
                        {"id": m, "object": "model", "created": 1, "owned_by": "crowbar-stub"}
                        for m in models
                    ],
                })
                return
            self._send_json(404, {"error": {"message": f"unknown path {path}"}})

        def do_POST(self):
            path = self.path.split("?", 1)[0]
            if path in ("/v1/messages/count_tokens", "/messages/count_tokens"):
                length = int(self.headers.get("Content-Length", "0"))
                _ = self.rfile.read(length)
                self._send_json(200, {"input_tokens": 1})
                return
            if path in ("/v1/messages", "/messages"):
                self._handle_anthropic_messages(path)
                return
            if path not in ("/v1/chat/completions", "/chat/completions"):
                self._send_json(404, {"error": {"message": f"unknown path {path}"}})
                return
            self._handle_openai_chat(path)

        def _read_post_json(self):
            length = int(self.headers.get("Content-Length", "0"))
            raw = self.rfile.read(length)
            raw_text = raw.decode("utf-8", errors="replace")
            try:
                return raw_text, json.loads(raw_text)
            except ValueError as err:
                self._send_json(400, {"error": {"message": f"invalid json: {err}"}})
                return raw_text, None

        def _handle_anthropic_messages(self, path):
            raw_text, body = self._read_post_json()
            if body is None:
                return
            model = str(body.get("model") or "stub-1")
            stream = bool(body.get("stream", False))
            messages = body.get("messages") or []
            _, prompt, tool_output = _latest_turn_anthropic(body)
            decision = decide_anthropic_response(script, body, default_tool_id=next_tool_id())
            forbidden_hit_count = sum(1 for term in forbidden_terms if term in raw_text)
            output_cfg = body.get("output_config")
            effort = output_cfg.get("effort") if isinstance(output_cfg, dict) else None
            append_log({
                "path": path,
                "model": model,
                "stream": stream,
                "has_tools": bool(body.get("tools")),
                "effort": effort,
                "prompt": prompt,
                "tool_output": tool_output,
                "history_tool_outputs": _tool_outputs_anthropic(messages),
                "decision": decision["kind"],
                "forbidden_found": forbidden_hit_count > 0,
                "forbidden_hit_count": forbidden_hit_count,
            })

            hold = decision.get("hold_until")
            if hold:
                deadline = time.monotonic() + HOLD_LIMIT_S
                while not Path(hold).exists() and time.monotonic() < deadline:
                    time.sleep(0.05)

            msg_id = next_id().replace("chatcmpl-stub-", "msg_stub_")
            if decision["kind"] == "error":
                self._send_json(decision["status"], {
                    "type": "error",
                    "error": {
                        "type": decision["type"],
                        "message": decision["message"],
                    },
                })
                return

            if stream:
                events = [
                    ("message_start", {
                        "type": "message_start",
                        "message": {
                            "id": msg_id,
                            "type": "message",
                            "role": "assistant",
                            "model": model,
                            "content": [],
                            "stop_reason": None,
                            "stop_sequence": None,
                            "usage": {
                                "input_tokens": 10,
                                "cache_creation_input_tokens": 0,
                                "cache_read_input_tokens": 0,
                                "output_tokens": 0,
                            },
                        },
                    }),
                ]
                idx = 0
                reasoning = decision.get("reasoning")
                if reasoning:
                    events.append(("content_block_start", {
                        "type": "content_block_start",
                        "index": idx,
                        "content_block": {"type": "thinking", "thinking": ""},
                    }))
                    events.append(("content_block_delta", {
                        "type": "content_block_delta",
                        "index": idx,
                        "delta": {"type": "thinking_delta", "thinking": reasoning},
                    }))
                    events.append(("content_block_stop", {"type": "content_block_stop", "index": idx}))
                    idx += 1
                if decision["kind"] == "tool_call":
                    events.append(("content_block_start", {
                        "type": "content_block_start",
                        "index": idx,
                        "content_block": {
                            "type": "tool_use",
                            "id": decision["id"],
                            "name": decision["name"],
                            "input": {},
                        },
                    }))
                    events.append(("content_block_delta", {
                        "type": "content_block_delta",
                        "index": idx,
                        "delta": {"type": "input_json_delta", "partial_json": decision["arguments"]},
                    }))
                    events.append(("content_block_stop", {"type": "content_block_stop", "index": idx}))
                    stop_reason = "tool_use"
                else:
                    events.append(("content_block_start", {
                        "type": "content_block_start",
                        "index": idx,
                        "content_block": {"type": "text", "text": ""},
                    }))
                    events.append(("content_block_delta", {
                        "type": "content_block_delta",
                        "index": idx,
                        "delta": {"type": "text_delta", "text": decision["text"]},
                    }))
                    events.append(("content_block_stop", {"type": "content_block_stop", "index": idx}))
                    stop_reason = "end_turn"
                events.append(("message_delta", {
                    "type": "message_delta",
                    "delta": {"stop_reason": stop_reason, "stop_sequence": None},
                    "usage": {"output_tokens": 5},
                }))
                events.append(("message_stop", {"type": "message_stop"}))
                payload = "".join(
                    f"event: {name}\ndata: {json.dumps(data)}\n\n" for name, data in events
                )
                encoded = payload.encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.send_header("Cache-Control", "no-cache")
                self.send_header("Content-Length", str(len(encoded)))
                self.end_headers()
                self.wfile.write(encoded)
                self.wfile.flush()
                return

            content = []
            reasoning = decision.get("reasoning")
            if reasoning:
                content.append({"type": "thinking", "thinking": reasoning})
            if decision["kind"] == "tool_call":
                try:
                    parsed_input = json.loads(decision["arguments"])
                except ValueError:
                    parsed_input = {}
                content.append({
                    "type": "tool_use",
                    "id": decision["id"],
                    "name": decision["name"],
                    "input": parsed_input,
                })
                stop_reason = "tool_use"
            else:
                content.append({"type": "text", "text": decision["text"]})
                stop_reason = "end_turn"
            self._send_json(200, {
                "id": msg_id,
                "type": "message",
                "role": "assistant",
                "model": model,
                "content": content,
                "stop_reason": stop_reason,
                "stop_sequence": None,
                "usage": {"input_tokens": 10, "output_tokens": 5},
            })

        def _handle_openai_chat(self, path):
            raw_text, body = self._read_post_json()
            if body is None:
                return

            model = str(body.get("model") or "stub-1")
            stream = bool(body.get("stream", False))
            messages = body.get("messages") or []
            _, prompt, tool_output = _latest_turn(messages)
            decision = decide_response(script, body)
            forbidden_hit_count = sum(1 for term in forbidden_terms if term in raw_text)
            append_log({
                "path": path,
                "model": model,
                "stream": stream,
                "has_tools": bool(body.get("tools")),
                "effort": body.get("reasoning_effort"),
                "prompt": prompt,
                "images": _count_images(messages),
                "tool_output": tool_output,
                "history_tool_outputs": _tool_outputs(messages),
                "decision": decision["kind"],
                "forbidden_found": forbidden_hit_count > 0,
                "forbidden_hit_count": forbidden_hit_count,
            })

            hold = decision.get("hold_until")
            if hold:
                deadline = time.monotonic() + HOLD_LIMIT_S
                while not Path(hold).exists() and time.monotonic() < deadline:
                    time.sleep(0.05)

            cmpl_id = next_id()
            created = int(time.time())

            if decision["kind"] == "error":
                self._send_json(decision["status"], {
                    "error": {
                        "message": decision["message"],
                        "type": decision["type"],
                    }
                })
                return

            if stream:
                chunks = []
                reasoning = decision.get("reasoning")
                if reasoning:
                    chunks.append({
                        "id": cmpl_id,
                        "object": "chat.completion.chunk",
                        "created": created,
                        "model": model,
                        "choices": [{
                            "index": 0,
                            "delta": {"role": "assistant", "reasoning_content": reasoning},
                            "finish_reason": None,
                        }],
                    })
                if decision["kind"] == "tool_call":
                    chunks.append({
                        "id": cmpl_id,
                        "object": "chat.completion.chunk",
                        "created": created,
                        "model": model,
                        "choices": [{
                            "index": 0,
                            "delta": {
                                "role": "assistant",
                                "tool_calls": [{
                                    "index": 0,
                                    "id": decision["id"],
                                    "type": "function",
                                    "function": {
                                        "name": decision["name"],
                                        "arguments": decision["arguments"],
                                    },
                                }],
                            },
                            "finish_reason": None,
                        }],
                    })
                    finish = "tool_calls"
                else:
                    chunks.append({
                        "id": cmpl_id,
                        "object": "chat.completion.chunk",
                        "created": created,
                        "model": model,
                        "choices": [{
                            "index": 0,
                            "delta": {"role": "assistant", "content": decision["text"]},
                            "finish_reason": None,
                        }],
                    })
                    finish = "stop"
                chunks.append({
                    "id": cmpl_id,
                    "object": "chat.completion.chunk",
                    "created": created,
                    "model": model,
                    "choices": [{"index": 0, "delta": {}, "finish_reason": finish}],
                })
                payload = "".join(f"data: {json.dumps(ch)}\n\n" for ch in chunks) + "data: [DONE]\n\n"
                encoded = payload.encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.send_header("Cache-Control", "no-cache")
                self.send_header("Content-Length", str(len(encoded)))
                self.end_headers()
                self.wfile.write(encoded)
                self.wfile.flush()
                return

            if decision["kind"] == "tool_call":
                message = {
                    "role": "assistant",
                    "content": None,
                    "tool_calls": [{
                        "id": decision["id"],
                        "type": "function",
                        "function": {
                            "name": decision["name"],
                            "arguments": decision["arguments"],
                        },
                    }],
                }
                finish = "tool_calls"
            else:
                message = {"role": "assistant", "content": decision["text"]}
                finish = "stop"
            self._send_json(200, {
                "id": cmpl_id,
                "object": "chat.completion",
                "created": created,
                "model": model,
                "choices": [{"index": 0, "message": message, "finish_reason": finish}],
                "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2},
            })

    return StubHandler


def start_server(script, host="127.0.0.1", port=0, log_path=None, forbidden=None):
    handler = make_handler(script, log_path=log_path, forbidden=forbidden)
    return http.server.ThreadingHTTPServer((host, port), handler)


def main(argv=None):
    parser = argparse.ArgumentParser(description="OpenAI-compatible scripted stub Model")
    parser.add_argument("--script", required=True, type=Path, help="JSON script path")
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=0)
    parser.add_argument("--port-file", type=Path, default=None)
    parser.add_argument("--log", type=Path, default=None)
    parser.add_argument("--forbid", action="append", default=[], help="Sentinel checked against full raw request body")
    args = parser.parse_args(argv)

    script = json.loads(args.script.read_text(encoding="utf-8"))
    server = start_server(script, host=args.host, port=args.port, log_path=args.log, forbidden=args.forbid)
    bound_port = server.server_address[1]

    if args.port_file is not None:
        args.port_file.parent.mkdir(parents=True, exist_ok=True)
        part = args.port_file.with_name(args.port_file.name + f".{os.getpid()}.tmp")
        part.write_text(f"{bound_port}\n", encoding="utf-8")
        part.replace(args.port_file)

    def stop_handler(_signum, _frame):
        threading.Thread(target=server.shutdown, daemon=True).start()

    signal.signal(signal.SIGTERM, stop_handler)
    signal.signal(signal.SIGINT, stop_handler)

    try:
        server.serve_forever()
    finally:
        server.server_close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
