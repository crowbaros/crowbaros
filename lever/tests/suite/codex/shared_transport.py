import base64
import hashlib
import json
import os
import select
import subprocess
import sys
import threading
import time
from pathlib import Path
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


case = sys.argv[1]
if case == "server":
    request = json.loads(sys.stdin.readline())
    print("private-invalid-output", flush=True)
    sys.exit(0)

started = threading.Event()
retrying = threading.Event()
reconnect_failed = threading.Event()
startup_changed = threading.Event()
cancelled = threading.Event()
answered = threading.Event()
release = threading.Event()
reused = case in ("reuse-number", "reuse-string")
question_id = 7 if case == "reuse-number" else "question"
answers = []
initialized = 0
seen = []
list_requests = []
capabilities = {}


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, status, data=b"", kind="application/json", session=None):
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(data)))
        if session:
            self.send_header("Mcp-Session-Id", str(session))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        global initialized, capabilities
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        method = request.get("method")
        session = self.headers.get("Mcp-Session-Id")
        if method == "initialize":
            assert not session
            if case == "lazy-http" and not started.is_set():
                started.set()
                self.reply(503)
                return
            if case == "lazy-http" and len(list_requests) == 4 and not reconnect_failed.is_set():
                reconnect_failed.set()
                self.reply(503)
                return
            initialized += 1
            capabilities = request["params"]["capabilities"]
            result = {"capabilities": {"tools": {}}, "protocolVersion": "2025-06-18"}
            message = {"jsonrpc": "2.0", "id": request["id"], "result": result}
            self.reply(200, json.dumps(message).encode(), session=initialized)
            return
        assert session == str(initialized)
        if method == "notifications/initialized":
            self.reply(202)
            return
        if method == "notifications/cancelled":
            assert request["params"]["requestId"] == 2
            cancelled.set()
            self.reply(202)
            return
        if not method:
            assert request["id"] == question_id
            if reused:
                answers.append((session, request["result"]["action"]))
                if request["result"]["action"] != "cancel":
                    self.reply(202)
                    return
            elif "elicitation" in capabilities:
                assert request["result"] == {"action": "decline"}
            else:
                assert request["error"]["code"] == -32601
            answered.set()
            self.reply(202)
            return
        if case == "cancel" and method == "tools/list":
            list_requests.append(request["id"])
            result = {"tools": [tool("next")], "nextCursor": "following"}
            reply = {"jsonrpc": "2.0", "id": request["id"], "result": result}
            self.reply(200, json.dumps(reply).encode())
            return
        if case == "lazy-http" and method == "ping":
            self.reply(200, json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": {}}).encode())
            return
        if case == "lazy-http" and method == "tools/list":
            assert request["id"] not in (1, 2) and request["id"] not in list_requests
            if not startup_changed.is_set():
                startup_changed.set()
                stale = {"jsonrpc": "2.0", "id": request["id"], "result": {"tools": []}}
                data = f"data: {json.dumps(changed())}\n\ndata: {json.dumps(stale)}\n\n"
                self.reply(200, data.encode(), "text/event-stream")
                return
            list_requests.append(request["id"])
            if len(list_requests) == 2:
                self.reply(503)
                return
            if len(list_requests) == 3:
                retrying.set()
                assert release.wait(6)
            if len(list_requests) == 4:
                self.reply(404)
                return
            name = "next" if seen else "check"
            result = {"tools": [tool("renewed" if len(list_requests) in (5, 6) else name)]}
            reply = {"jsonrpc": "2.0", "id": request["id"], "result": result}
            if len(list_requests) > 11:
                self.reply(503)
                return
            if len(list_requests) == 6 or len(list_requests) >= 8:
                data = f"data: {json.dumps(changed())}\n\ndata: {json.dumps(reply)}\n\n"
                self.reply(200, data.encode(), "text/event-stream")
                return
            self.reply(200, json.dumps(reply).encode())
            return
        assert method == "tools/call"
        seen.append(request["id"])
        if case == "expired" and session == "1" or (case == "late" or reused) and request["id"] == 3:
            self.reply(404)
            return
        if case in ("cancel", "cancel-close") and request["id"] == 2:
            started.set()
            assert cancelled.wait(6)
            if case == "cancel-close":
                return
        result = {"jsonrpc": "2.0", "id": request["id"], "result": {"content": []}}
        if case == "lazy-http" or case == "cancel" and request["id"] == 4:
            data = f"data: {json.dumps(changed())}\n\ndata: {json.dumps(result)}\n\n"
            self.reply(200, data.encode(), "text/event-stream")
            return
        if case in ("question", "unsupported") or case == "late" and request["id"] == 2 or reused:
            question = {"jsonrpc": "2.0", "id": question_id, "method": "elicitation/create",
                        "params": {"message": "Choose", "requestedSchema": {"type": "object"}}}
            initial = f"id: start\ndata: \n\ndata: {json.dumps(question)}\n\n".encode()
            final = f"data: {json.dumps(result)}\n\n".encode()
            self.send_response(200)
            self.send_header("Content-Type", "Text/Event-Stream; charset=utf-8")
            self.send_header("Content-Length", str(len(initial) + len(final)))
            self.end_headers()
            self.wfile.write(initial)
            assert (release if case == "late" or reused and session == "1" else answered).wait(8)
            self.wfile.write(final)
            return
        self.reply(200, json.dumps(result).encode())


def send(identifier, method, **params):
    message = {"jsonrpc": "2.0", "method": method, "params": params}
    if identifier is not None:
        message["id"] = identifier
    write(message)


def write(message):
    child.stdin.write(json.dumps(message).encode() + b"\n")
    child.stdin.flush()


def receive(timeout=4):
    assert select.select([child.stdout], [], [], timeout)[0], "No reply from the MCP helper"
    data = child.stdout.readline()
    assert data and b"private-invalid-output" not in data
    return json.loads(data)


def tool(name):
    return {"name": name, "inputSchema": {"type": "object"}}


def changed():
    return {"jsonrpc": "2.0", "method": "notifications/tools/list_changed"}


def local_server():
    assert not any(k.startswith("CROWBAR_MCP_") for k in os.environ)
    with Path("starts").open("a") as log:
        print(os.getpid(), file=log)
    ids = set()
    for line in sys.stdin:
        request = json.loads(line)
        if "id" in request:
            assert request["id"] not in ids
            ids.add(request["id"])
        method = request["method"]
        if method == "initialize":
            if Path("slow").exists():
                time.sleep(30)
            result = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {"listChanged": True}}}
        elif method == "notifications/initialized":
            continue
        elif method == "tools/list":
            if Path("fail-list").exists():
                Path("fail-list").unlink()
                error = {"code": -32603, "message": "Try again"}
                print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "error": error}), flush=True)
                continue
            result = {"tools": [tool(Path("current").read_text())]}
            if Path("interrupt-list").exists():
                Path("interrupt-list").unlink()
                print(json.dumps(changed()), flush=True)
                result = {"tools": []}
            if request.get("params", {}).get("cursor") == "mine":
                result["nextCursor"] = "following"
        elif method == "notifications/cancelled":
            assert request["params"]["requestId"] == 42
            Path("cancelled").touch()
            print(json.dumps({"jsonrpc": "2.0", "id": 42, "result": {"content": []}}), flush=True)
            continue
        else:
            assert method == "tools/call"
            name = request["params"]["name"]
            assert name == Path("current").read_text()
            with Path("seen").open("a") as calls:
                print(request["id"], file=calls)
            if request["id"] == 42:
                Path("holding").touch()
                continue
            if request["id"] == 7:
                Path("current").write_text("next")
                Path("interrupt-list").touch()
                print(json.dumps(changed()), flush=True)
                if select.select([sys.stdin], [], [], 0.25)[0]:
                    time.sleep(11)
            if request["id"] == 12:
                Path("current").write_text("renewed")
                Path("fail-list").touch()
                print(json.dumps(changed()), flush=True)
            if request["id"] == "eager":
                print(json.dumps(changed()), flush=True)
            if request["id"] == 5:
                result = {"isError": True, "content": [{"type": "text", "text": "Book missing"}]}
            else:
                result = {"content": [{"type": "text", "text": name}]}
        print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)


if case == "lazy-server":
    local_server()
    sys.exit(0)


def wait_for(path):
    limit = time.monotonic() + 5
    while not Path(path).exists():
        assert time.monotonic() < limit, path
        time.sleep(0.01)


def command_case():
    global child
    target = {"transport": "command", "program": sys.executable, "args": [__file__, "lazy-server"]}
    setup = {"name": "books", "target": target, "enabled": True}
    config = {"id": "0123456789ab", "revision": "a" * 32, "setup": setup}
    folder = Path.cwd() / "saved"
    folder.mkdir(mode=0o700)
    env = dict(os.environ, CROWBAR_MCP_TOOLS=base64.b64encode(os.fsencode(folder)).decode())

    def reserve():
        setup_id = hashlib.sha256(json.dumps(config, separators=(",", ":"), ensure_ascii=False).encode()).hexdigest()
        path = folder / (setup_id + ".json")
        path.touch(mode=0o600)
        return path

    def start():
        global child
        env["CROWBAR_MCP_SERVER"] = base64.b64encode(json.dumps(config).encode()).decode()
        child = subprocess.Popen([sys.argv[2], "mcp-server"], env=env, stdin=subprocess.PIPE,
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=0)
        send("init", "initialize", protocolVersion="2025-06-18", capabilities={})
        assert receive()["result"]["capabilities"]["tools"]["listChanged"]
        send(None, "notifications/initialized")
        send(1, "tools/list")
        return receive()

    def stop():
        child.stdin.close()
        assert child.wait(timeout=5) == 0
        if Path("starts").exists():
            for pid in Path("starts").read_text().splitlines():
                assert not Path("/proc", pid).exists(), "Server outlived its thread"

    saved = reserve()
    Path("current").write_text("read")
    try:
        if case == "lazy-cancel":
            Path("slow").touch()
            assert "error" in start()
            send(2, "tools/call", name="read")
            wait_for("starts")
            send("list", "tools/list")
            assert "error" in receive()
            saved.write_text(json.dumps({
                "setup": saved.name, "program": "", "checked": {"secs_since_epoch": 1, "nanos_since_epoch": 0},
                "tools": {"definitions": [tool("earlier")]}
            }))
            send("updated", "tools/list")
            assert receive()["result"]["tools"] == [tool("earlier")]
            send(None, "notifications/cancelled", requestId=2)
            send(3, "ping")
            assert receive()["id"] == 3
            assert not Path("seen").exists()
            assert not Path("/proc", Path("starts").read_text().strip()).exists()
            Path("slow").unlink()
            send(42, "tools/call", name="read")
            assert receive() == changed()
            wait_for("holding")
            send(None, "notifications/cancelled", requestId=42)
            send(43, "tools/call", name="read")
            assert receive()["id"] == 43
            assert Path("cancelled").exists()
            assert Path("seen").read_text().splitlines() == ["42", "43"]
            assert len(Path("starts").read_text().splitlines()) == 2
            stop()
            return
        assert "error" in start() and not Path("starts").exists()
        Path("interrupt-list").touch()
        send(2, "tools/call", name="read")
        send(3, "tools/call", name="read")
        for expected in (2, 3):
            answer = receive()
            assert answer["id"] == expected and answer["result"]["content"][0]["text"] == "read", answer
        assert len(Path("starts").read_text().splitlines()) == 1
        stop()
        assert start()["result"]["tools"] == [tool("read")]
        send(4, "ping")
        assert receive()["id"] == 4
        assert len(Path("starts").read_text().splitlines()) == 1
        stop()
        assert start()["result"]["tools"] == [tool("read")]
        send(5, "tools/call", name="read")
        assert receive()["result"]["isError"]
        send(7, "tools/call", name="read")
        answer = receive(15)
        assert answer.get("id") == 7 and answer.get("result", {}).get("content") == [
            {"type": "text", "text": "read"}
        ], answer
        assert receive() == changed()
        send(8, "tools/list")
        assert receive()["result"]["tools"] == [tool("next")]
        send(9, "tools/call", name="read")
        assert "no longer" in receive()["error"]["message"]
        send(12, "tools/call", name="next")
        assert receive()["id"] == 12
        assert receive() == changed()
        send(13, "tools/list")
        assert receive()["result"]["tools"] == [tool("renewed")]
        send(14, "tools/call", name="renewed")
        assert receive()["id"] == 14
        assert len(Path("starts").read_text().splitlines()) == 2
        stop()
        assert start()["result"]["tools"] == [tool("renewed")]
        Path("current").write_text("new")
        send(10, "tools/call", name="renewed")
        assert receive() == changed()
        assert "no longer" in receive()["error"]["message"]
        send(11, "tools/list")
        assert receive()["result"]["tools"] == [tool("new")]
        calls = ["2", "3", "5", "7", "12", "14"]
        assert Path("seen").read_text().splitlines() == calls
        stop()
        executable = Path.cwd() / "missing-program"
        target["program"] = str(executable)
        retry_saved = reserve()
        assert "error" in start()
        send("missing", "tools/call", name="read")
        failure = receive()
        assert failure["id"] == "missing" and "Program not found" in failure["error"]["message"], failure
        executable.symlink_to(sys.executable)
        send("retry", "tools/call", name="new")
        assert receive()["id"] == "retry"
        assert Path("seen").read_text().splitlines() == calls + ["retry"]
        stop()
        assert json.loads(retry_saved.read_text())["program"] == json.loads(saved.read_text())["program"]
        setup["start_with_session"] = True
        assert start()["result"]["tools"] == [tool("new")]
        send("eager", "tools/call", name="new")
        replies = [receive(), receive()]
        assert changed() in replies and any(r.get("id") == "eager" for r in replies), replies
        send("page", "tools/list", cursor="mine")
        assert receive()["result"]["nextCursor"] == "following"
        stop()
    finally:
        child.kill()
        child.wait()


if case in ("lazy", "lazy-cancel"):
    command_case()
    sys.exit(0)


with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    target = {"transport": "http", "address": f"http://127.0.0.1:{server.server_port}/mcp"}
    if case == "invalid":
        target = {"transport": "command", "program": sys.executable, "args": [__file__, "server"]}
    setup = {"name": "books", "target": target, "enabled": True, "start_with_session": case != "lazy-http"}
    config = {"id": "0123456789ab", "revision": "a" * 32, "setup": setup}
    env = dict(os.environ, CROWBAR_MCP_SERVER=base64.b64encode(json.dumps(config).encode()).decode())
    with subprocess.Popen([sys.argv[2], "mcp-server"], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, bufsize=0) as child:
        try:
            supported = {} if case == "unsupported" else {"elicitation": {}}
            send(1, "initialize", protocolVersion="2025-06-18",
                 capabilities={**supported, "experimental": {"other": {}}, "tasks": {}})
            hello = receive()
            if case == "lazy-http":
                assert initialized == 0
                send(None, "notifications/initialized")
                send(12, "tools/list")
                assert "error" in receive() and initialized == 0
                send("failed", "tools/call", name="check")
                failed = receive()
                assert failed.get("id") == "failed" and "error" in failed and not seen, failed
                send(2, "tools/call", name="check")
                replies = [receive(), receive()]
                assert changed() in replies and any(r.get("id") == 2 for r in replies), replies
                assert initialized == 1 and seen == [2] and capabilities == supported
                send(13, "tools/list")
                assert retrying.wait(4)
                send(14, "tools/list")
                send(None, "notifications/cancelled", requestId=13)
                send(15, "ping")
                assert receive()["id"] == 15
                release.set()
                fresh = receive()
                assert fresh.get("id") == 14 and fresh["result"]["tools"] == [tool("next")], fresh
                send(16, "tools/list")
                assert receive()["result"]["tools"] == [tool("next")]
                assert len(list_requests) == 3 and seen == [2] and initialized == 1
                send(17, "tools/call", name="next")
                replies = [receive(), receive()]
                assert changed() in replies and any(r.get("id") == 17 and "result" in r for r in replies), replies
                send(18, "tools/list")
                failure = receive()
                assert failure.get("id") == 18 and "error" in failure and reconnect_failed.is_set(), failure
                send(19, "tools/call", name="next")
                replies = [receive(), receive()]
                assert changed() in replies and any(r.get("id") == 19 and "result" in r for r in replies), replies
                send(20, "tools/list")
                assert receive()["result"]["tools"] == [tool("renewed")]
                assert len(list_requests) == 5 and seen == [2, 17, 19] and initialized == 2
                send(21, "tools/call", name="renewed")
                replies = [receive(), receive()]
                assert changed() in replies and any(r.get("id") == 21 and "result" in r for r in replies), replies
                send(22, "tools/list")
                assert receive()["result"]["tools"] == [tool("next")]
                assert len(list_requests) == 7 and seen == [2, 17, 19, 21] and initialized == 2
                send(23, "tools/call", name="next")
                replies = [receive(), receive()]
                assert changed() in replies and any(r.get("id") == 23 and "result" in r for r in replies), replies
                assert len(list_requests) == 9
                send(24, "tools/list")
                failure = receive()
                assert failure["id"] == 24 and "kept changing" in failure["error"]["message"], failure
                assert len(list_requests) == 11
            elif case == "invalid":
                assert hello["id"] == 1 and "error" in hello and "MCP" in hello["error"]["message"]
                assert child.wait(timeout=4) != 0
                assert b"private-invalid-output" not in child.stderr.read()
            else:
                assert hello["id"] == 1 and "result" in hello
                assert capabilities == supported
                send(None, "notifications/initialized")
                send(2, "tools/call", name="check")
                if case == "expired":
                    assert "session" in receive()["error"]["message"].lower()
                    send(3, "tools/call", name="next")
                    answer = receive()
                    assert answer["id"] == 3 and "result" in answer
                    assert initialized == 2 and seen == [2, 3]
                elif reused:
                    old = receive()
                    assert old["method"] == "elicitation/create"
                    send(3, "tools/call", name="expired")
                    assert "session" in receive()["error"]["message"].lower()
                    send(4, "tools/call", name="next")
                    current = receive()
                    assert current["method"] == "elicitation/create" and initialized == 2
                    assert current["id"] != old["id"]
                    for item, action in ((old, "decline"), (current, "cancel"), (current, "decline")):
                        write({"jsonrpc": "2.0", "id": item["id"], "result": {"action": action}})
                    assert receive()["id"] == 4 and answered.is_set()
                    child.stdin.close()
                    release.set()
                    assert child.wait(timeout=4) == 0
                    assert answers == [("2", "cancel")], answers
                elif case == "late":
                    question = receive()
                    assert question["method"] == "elicitation/create"
                    send(3, "tools/call", name="expired")
                    assert "session" in receive()["error"]["message"].lower()
                    send(4, "tools/call", name="next")
                    assert receive()["id"] == 4 and initialized == 2
                    write({"jsonrpc": "2.0", "id": question["id"], "result": {"action": "decline"}})
                    child.stdin.close()
                    release.set()
                    assert child.wait(timeout=4) == 0
                    assert not answered.is_set(), "sent the old answer to the new session"
                elif case in ("cancel", "cancel-close"):
                    assert started.wait(4)
                    send(None, "notifications/cancelled", requestId=2)
                    if case == "cancel-close":
                        child.stdin.close()
                    assert cancelled.wait(4)
                    if case == "cancel-close":
                        assert child.wait(timeout=4) == 0
                    else:
                        send(3, "tools/call", name="next")
                        answer = receive()
                        assert answer["id"] == 3 and "result" in answer
                        send(4, "tools/call", name="next")
                        replies = [receive(), receive()]
                        assert changed() in replies and any(r.get("id") == 4 for r in replies), replies
                        send(5, "tools/list", cursor="mine")
                        reply = receive()
                        assert reply["result"]["nextCursor"] == "following" and list_requests == [5], reply
                elif case in ("question", "unsupported"):
                    answer = receive()
                    if "elicitation" in capabilities:
                        assert answer["method"] == "elicitation/create"
                        write({"jsonrpc": "2.0", "id": answer["id"], "result": {"action": "decline"}})
                        answer = receive()
                    assert answer["id"] == 2 and "result" in answer and answered.is_set()
        finally:
            child.kill()
            child.wait()
    server.shutdown()
