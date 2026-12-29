import base64
import json
import os
import select
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


case = sys.argv[1]
if case == "server":
    request = json.loads(sys.stdin.readline())
    print("private-invalid-output", flush=True)
    sys.exit(0)

started = threading.Event()
cancelled = threading.Event()
answered = threading.Event()
release = threading.Event()
reused = case in ("reuse-number", "reuse-string")
question_id = 7 if case == "reuse-number" else "question"
answers = []
initialized = 0
seen = []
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


def receive():
    assert select.select([child.stdout], [], [], 4)[0], "No reply from the MCP helper"
    data = child.stdout.readline()
    assert data and b"private-invalid-output" not in data
    return json.loads(data)


with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    target = {"transport": "http", "address": f"http://127.0.0.1:{server.server_port}/mcp"}
    if case == "invalid":
        target = {"transport": "command", "program": sys.executable, "args": [__file__, "server"]}
    setup = {"name": "books", "target": target, "enabled": True}
    config = {"id": "0123456789ab", "revision": "a" * 32, "setup": setup}
    env = dict(os.environ, CROWBAR_MCP_SERVER=base64.b64encode(json.dumps(config).encode()).decode())
    with subprocess.Popen([sys.argv[2], "mcp-server"], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, bufsize=0) as child:
        try:
            supported = {} if case == "unsupported" else {"elicitation": {}}
            send(1, "initialize", protocolVersion="2025-06-18",
                 capabilities={**supported, "experimental": {"other": {}}, "tasks": {}})
            hello = receive()
            if case == "invalid":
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
