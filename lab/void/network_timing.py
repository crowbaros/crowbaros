#!/usr/bin/env python3
import argparse
import base64
import gzip
import hashlib
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import signal
import socket
import struct
import subprocess
import sys
import threading
import time
from typing import NamedTuple

REMOVED = ("address", "split", "split-source")
CASES = ("idle", "survives", *REMOVED, "route")
CHILD = ("child-route", "child-survives")
PEERS = ("peers", "joined", "closed", "mixed")
TRIALS = {"claude": (*CASES, "policy", "offline", "scheduled", "command", *CHILD),
          "codex": (*CASES, *PEERS, "partial", "policy", "offline", "command", *CHILD),
          "codex-http": CASES}
PROMPTS = ("First question.", "Second question.")
ANSWERS = ("First answer.", "Second answer.")
CALL = "keep-running"


class Delivery(NamedTuple):
    index: int
    connection: socket.socket
    source: str
    transport: str
    first_answer: bool


def message_texts(item):
    content = item.get("content", [])
    return [content] if isinstance(content, str) else [block.get("text", "") for block in content]


def remembers_answer(body):
    messages = body.get("messages", body.get("input", []))
    return any(item.get("role") == "assistant" and ANSWERS[0] in message_texts(item) for item in messages)


def prompt_number(body):
    messages = body.get("messages", body.get("input", []))
    user = next((item for item in reversed(messages) if item.get("role") == "user"), {})
    texts = message_texts(user)
    for index, prompt in enumerate(PROMPTS):
        if any(prompt == text.strip() for text in texts):
            return index
    return None


def work_for(harness, case):
    if case == "scheduled":
        return "ScheduleWakeup", dict(delaySeconds=900, reason="Read the report.", prompt="Read the report.")
    if case == "command":
        command = """python3 -c 'import os, time; open("pid", "w").write(str(os.getpid())); time.sleep(60)'"""
        if harness == "claude":
            return "Bash", dict(command=command, description="Wait for the check", run_in_background=True)
        return "exec_command", dict(cmd=command, yield_time_ms=500, login=False)
    return None


def reports_work(body):
    for item in reversed(body.get("input", [])):
        if item.get("role") == "user":
            return False
        if item.get("type") == "function_call_output":
            return item.get("call_id") == CALL
    if messages := body.get("messages"):
        blocks = messages[-1]["content"]
        return isinstance(blocks, list) and any(block.get("tool_use_id") == CALL for block in blocks)
    return False


def events(body, index, work=None):
    answer = "Network check" if index is None else ANSWERS[index]
    ident = "call" if work else index
    usage = {"input_tokens": 1, "output_tokens": 1}
    if "messages" in body:
        yield {"type": "message_start", "message": {
            "id": f"msg_{ident}", "type": "message", "role": "assistant", "model": body["model"],
            "content": [], "stop_reason": None, "stop_sequence": None, "usage": usage}}
        if work:
            block = {"type": "tool_use", "id": CALL, "name": work[0], "input": {}}
            delta = {"type": "input_json_delta", "partial_json": json.dumps(work[1])}
        else:
            block = {"type": "text", "text": ""}
            delta = {"type": "text_delta", "text": answer}
        yield {"type": "content_block_start", "index": 0, "content_block": block}
        yield {"type": "content_block_delta", "index": 0, "delta": delta}
        yield {"type": "content_block_stop", "index": 0}
        yield {"type": "message_delta", "delta": {"stop_reason": "tool_use" if work else "end_turn",
                                                 "stop_sequence": None},
               "usage": {"output_tokens": 1}}
        yield {"type": "message_stop"}
    else:
        response = {"id": f"resp_{ident}"}
        yield {"type": "response.created", "response": response}
        if work:
            item = {"id": "work", "type": "function_call", "call_id": CALL,
                    "name": work[0], "arguments": json.dumps(work[1])}
        else:
            item = {"id": f"answer_{index}", "type": "message", "role": "assistant",
                    "content": [{"type": "output_text", "text": answer}]}
        yield {"type": "response.output_item.done", "item": item}
        yield {"type": "response.completed", "response": {**response, "usage": {**usage, "total_tokens": 2}}}


class Model(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def do_HEAD(self):
        self.send_response(204)
        self.end_headers()

    def respond(self, body, transport):
        if self.server.work and reports_work(body):
            return events(body, 0)
        index = prompt_number(body)
        if index is not None:
            self.server.calls.append(Delivery(index, self.connection, self.client_address[0], transport,
                                              remembers_answer(body)))
        return events(body, index, self.server.work if index == 0 else None)

    def do_GET(self):
        if self.headers.get("Upgrade", "").lower() != "websocket":
            self.send_error(404)
            return
        key = (self.headers["Sec-WebSocket-Key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()
        self.send_response(101)
        self.send_header("Upgrade", "websocket")
        self.send_header("Connection", "Upgrade")
        self.send_header("Sec-WebSocket-Accept", base64.b64encode(hashlib.sha1(key).digest()).decode())
        self.end_headers()
        self.close_connection = True
        self.server.websockets.append(self.connection)
        while True:
            try:
                head = self.rfile.read(2)
            except ConnectionResetError:
                return
            if not head:
                return
            if len(head) != 2 or not head[0] & 128 or not head[1] & 128:
                raise RuntimeError("expected a complete, masked WebSocket frame")
            opcode = head[0] & 15
            size = head[1] & 127
            if size in (126, 127):
                size = int.from_bytes(self.rfile.read(2 if size == 126 else 8), "big")
            mask = self.rfile.read(4)
            raw = self.rfile.read(size)
            data = bytes(byte ^ mask[n % 4] for n, byte in enumerate(raw))
            if opcode == 8:
                return
            if opcode == 9:
                self.wfile.write(bytes((138, len(data))) + data)
                continue

            body = json.loads(data)
            if body.get("generate") is False:
                usage = {"input_tokens": 0, "output_tokens": 0, "total_tokens": 0}
                replies = [{"type": "response.created", "response": {"id": "warmup"}},
                           {"type": "response.completed", "response": {"id": "warmup", "usage": usage}}]
            else:
                replies = self.respond(body, "websocket")
            for reply in replies:
                text = json.dumps(reply).encode()
                length = bytes((len(text),)) if len(text) < 126 else b"\x7e" + len(text).to_bytes(2, "big")
                self.wfile.write(b"\x81" + length + text)

    def do_POST(self):
        data = self.rfile.read(int(self.headers["Content-Length"]))
        if self.headers.get("Content-Encoding") == "gzip":
            data = gzip.decompress(data)
        body = json.loads(data)
        stream = "".join(f"event: {event['type']}\ndata: {json.dumps(event)}\n\n"
                         for event in self.respond(body, "http")).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(stream)))
        self.end_headers()
        self.wfile.write(stream)


class IPv6Server(ThreadingHTTPServer):
    address_family = socket.AF_INET6


class Network:
    def __init__(self, ipv6):
        self.ipv6 = ipv6
        self.family = "-6" if ipv6 else "-4"
        self.prefix = "/64" if ipv6 else "/24"
        self.model = "2001:db8:3::1" if ipv6 else "203.0.113.1"
        if ipv6:
            self.links = (("2001:db8:1::1", "2001:db8:1::2"), ("2001:db8:2::1", "2001:db8:2::2"))
        else:
            self.links = (("192.0.2.1", "192.0.2.2"), ("198.51.100.1", "198.51.100.2"))

    def ip(self, *args):
        family = [] if args[0] == "link" else [self.family]
        if self.ipv6 and args[:2] == ("addr", "add"):
            args = (*args, "nodad")
        subprocess.run(["ip", *family, *args], check=True)

    def open(self, extra=False):
        os.unshare(os.CLONE_NEWNET)
        with open("/proc/self/ns/net") as client:
            os.unshare(os.CLONE_NEWNET)
            self.ip("link", "set", "lo", "up")
            self.ip("addr", "add", self.model, "dev", "lo")
            for n, (gateway, _) in enumerate(self.links):
                self.ip("link", "add", f"peer{n}", "type", "veth", "peer", "name", f"path{n}",
                        "netns", f"/proc/{os.getpid()}/fd/{client.fileno()}")
                self.ip("addr", "add", gateway + self.prefix, "dev", f"peer{n}")
                self.ip("link", "set", f"peer{n}", "up")
            server = (IPv6Server if self.ipv6 else ThreadingHTTPServer)((self.model, 0), Model)
            if extra:
                other = "2001:db8:3::2" if self.ipv6 else "203.0.113.2"
                self.ip("addr", "add", other, "dev", "lo")
                self.listener = socket.socket(server.address_family)
                self.listener.bind((other, 0))
                self.listener.listen()
                self.listener.settimeout(3)
            os.setns(client.fileno(), os.CLONE_NEWNET)
        self.ip("link", "set", "lo", "up")
        for n, (_, address) in enumerate(self.links):
            self.ip("addr", "add", address + self.prefix, "dev", f"path{n}")
            self.ip("link", "set", f"path{n}", "up")
        self.ip("route", "add", "default", "via", self.links[0][0])
        server.calls = []
        server.websockets = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        return server

    def check_route(self, connection, available):
        source, port, *_ = connection.getpeername()
        route = subprocess.run(["ip", self.family, "route", "get", connection.getsockname()[0], "from", source,
                                "ipproto", str(socket.IPPROTO_TCP), "sport", str(port),
                                "dport", str(connection.getsockname()[1])], capture_output=True)
        if route.returncode != (0 if available else 2):
            raise RuntimeError("unexpected route for the established TCP connection")

    def change(self, case, server):
        first = server.calls[0].connection
        if established(first):
            self.check_route(first, True)
        if case in ("split", "split-source"):
            self.ip("route", "add", self.model, "via", self.links[1][0])
            self.ip("route", "del", "default")
        elif case != "idle":
            self.ip("route", "replace", "default", "via", self.links[1][0])
        if case in ("survives", "partial") or (case == "policy" and not self.ipv6):
            self.ip("rule", "add", "from", self.links[0][1], "table", "100")
            self.ip("route", "add", "default", "via", self.links[0][0], "table", "100")
        if case == "policy":
            self.ip("rule", "add", "priority", "100", "table", "local")
            self.ip("rule", "del", "priority", "0", "table", "local")
            self.ip("rule", "add", "priority", "10", "iif", "lo", "to", self.links[0][1], "blackhole")
            query = ["ip", self.family, "route", "get", self.links[0][1], "ipproto", str(socket.IPPROTO_TCP),
                     "dport", str(first.getpeername()[1])]
            if subprocess.run(query, capture_output=True).returncode != 2:
                raise RuntimeError("the local lookup still sees the old address")
        if case == "partial":
            spare = [c for c in server.websockets if c is not first and established(c)]
            if len(spare) != 1:
                raise RuntimeError("expected one spare WebSocket")
            self.check_route(spare[0], True)
            self.ip("rule", "add", "from", self.links[0][1], "ipproto", str(socket.IPPROTO_TCP),
                    "sport", str(spare[0].getpeername()[1]), "blackhole")
            self.check_route(spare[0], False)
        if case in REMOVED:
            self.ip("addr", "del", self.links[0][1] + self.prefix, "dev", "path0")
            if case == "split-source":
                other = "2001:db8:1::3" if self.ipv6 else "192.0.2.3"
                self.ip("addr", "add", other + self.prefix, "dev", "path0")
            old = json.loads(subprocess.check_output(["ip", "-j", self.family, "addr", "show", "dev", "path0"]))
            if any(info["local"] == self.links[0][1] for link in old for info in link["addr_info"]):
                raise RuntimeError("the old source address is still assigned")
            if case in ("split", "split-source"):
                if self.ipv6 and established(first):
                    self.check_route(first, True)
                route = subprocess.run(["ip", "-j", self.family, "route", "get", self.links[0][1]],
                                       capture_output=True)
                if case == "split" and route.returncode != 2:
                    raise RuntimeError("expected no route to the old source")
                if case == "split-source" and json.loads(route.stdout)[0]["prefsrc"] != other:
                    raise RuntimeError("expected a different preferred source for the old address")
        if case in ("route", "offline"):
            self.ip("rule", "add", "from", self.links[0][1], "blackhole")
        if case == "offline":
            self.ip("route", "del", "default")
            self.check_route(first, False)
            if subprocess.run(["ip", self.family, "route", "get", self.model], capture_output=True).returncode != 2:
                raise RuntimeError("a new route is still available")
            return
        if established(first) and case not in REMOVED:
            self.check_route(first, case != "route")
        probe = HTTPConnection(self.model, server.server_port, timeout=2)
        try:
            probe.request("HEAD", "/")
            if probe.sock.getsockname()[0] != self.links[case != "idle"][1] or probe.getresponse().status != 204:
                raise RuntimeError("the expected new connection did not reach the Model")
        finally:
            probe.close()

    def restore_route(self, server, thread):
        time.sleep(.75)
        if starts(thread) != 1 or len(server.calls) != 1:
            raise RuntimeError(f"expected an outage, got {starts(thread)} starts and {len(server.calls)} deliveries")
        self.ip("route", "replace", "default", "via", self.links[0][0])
        self.ip("rule", "del", "from", self.links[0][1], "blackhole")
        self.check_route(server.calls[0].connection, True)


def established(connection):
    return connection.fileno() >= 0 and connection.getsockopt(socket.IPPROTO_TCP, socket.TCP_INFO, 1) == b"\x01"


def configure(harness, url, program_override=None):
    claude = harness == "claude"
    program = program_override or ("/tools/claude" if claude else "/tools/codex")
    home = Path("/home/check")
    profile = home / "profile"
    profile.mkdir()
    (home / "surface").mkdir()
    (home / "project").mkdir()
    env = {}
    if claude:
        env = {"ANTHROPIC_API_KEY": "example", "ANTHROPIC_BASE_URL": url,
               "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1", "DISABLE_AUTOUPDATER": "1"}
    else:
        (profile / "config.toml").write_text(f'''model = "gpt-5.5"
model_provider = "scripted"
check_for_update_on_startup = false
[analytics]
enabled = false
[model_providers.scripted]
name = "Scripted"
base_url = "{url}/v1"
wire_api = "responses"
requires_openai_auth = false
supports_websockets = {str(harness == "codex").lower()}
''')
    instance = {"id": "real", "name": "Real", "kind": "claude-code" if claude else "codex", "enabled": True,
                "program": program, "config_dir": str(profile), "env": env}
    (home / "settings").write_text(json.dumps({"version": 8, "instances": [instance], "new_thread": {}}))
    return subprocess.check_output([program, "--version"], text=True, env={**os.environ, **env}).strip()


def receive(stream):
    header = stream.read(4)
    if len(header) != 4:
        raise RuntimeError("Lever disconnected")
    return json.loads(stream.read(struct.unpack(">I", header)[0]))


def ask(stream, **message):
    data = json.dumps(message).encode()
    stream.write(struct.pack(">I", len(data)) + data)
    stream.flush()
    while True:
        frame = receive(stream)
        if frame.get("reply") == "error":
            raise RuntimeError(str(frame))
        if "reply" in frame or "version" in message:
            return frame


def start(peer, child):
    while not Path("person/socket").is_socket():
        if child.poll() is not None:
            raise RuntimeError("Lever exited")
        time.sleep(.01)
    peer.connect("/home/check/person/socket")
    stream = peer.makefile("rwb")
    if ask(stream, version=1) != {"version": 1}:
        raise RuntimeError("unexpected start")
    while True:
        entry = next(i for i in ask(stream, op="instances")["instances"] if i["id"] == "real")
        if entry["state"] == "signed-in":
            break
        time.sleep(.05)
    models = ask(stream, op="models", instance="real", cwd="/home/check/project")
    chosen = [m["id"] for m in models["models"] if "sonnet" in m["id"] or m["id"] == "gpt-5.5"]
    return stream, chosen[0]


def turn(stream, thread, index, model, *, mode=None, restore=None):
    options = {"thread": thread} if thread else {"instance": "real", "model": model, "cwd": "/home/check/project"}
    if mode:
        options["mode"] = mode
    sent = ask(stream, op="send", text="Parent question." if index is None else PROMPTS[index], **options)
    if sent["reply"] != "sent" or sent["turn"] != (2 if thread else 1) or (thread and sent["thread"] != thread):
        raise RuntimeError(str(sent))
    if restore:
        restore()
    answer = ""
    while True:
        frame = receive(stream)
        if frame.get("thread") != sent["thread"] or frame.get("turn") != sent["turn"]:
            continue
        if frame["event"] == "text":
            answer += frame["text"]
        if frame["event"] in ("failed", "interrupted", "stopped"):
            raise RuntimeError(str(frame))
        if frame["event"] == "done":
            if answer != ("Network check" if index is None else ANSWERS[index]):
                raise RuntimeError(f"unexpected answer {answer}")
            return sent["thread"]


def assign(stream, parent, model, thread=None):
    index = int(thread is not None)
    access = {"continue_child": thread} if thread else {"access": "parent"}
    assignment = dict(instance="real", model=model, effort="high", brief=PROMPTS[index], **access)
    receipt = ask(stream, op="delegate", thread=parent, turn=1, key=str(index), assignments=[assignment])
    child = receipt["tasks"][0]["child"]
    if receipt["reply"] != "delegated" or (thread and child != thread):
        raise RuntimeError("expected an assignment on the same child")
    while True:
        rows = ask(stream, op="resume", thread=child)["turns"]
        if rows and rows[-1]["state"] in ("failed", "interrupted", "stopped"):
            raise RuntimeError("the child did not finish the assignment")
        if len(rows) == index + 1 and rows[-1]["state"] == "done":
            if rows[-1]["answer"] != ANSWERS[index]:
                raise RuntimeError("the child did not answer its assignment")
            return child
        time.sleep(.01)


def expire(*_):
    raise TimeoutError


def starts(thread):
    pattern = rf" harness: started Real(?: \(process \d+\))? for {re.escape(thread)}$"
    return len(re.findall(pattern, Path("state/lever.log").read_text(), re.MULTILINE))


def active_work(stream, thread, case):
    if case == "scheduled":
        waits = ask(stream, op="waits", thread=thread)["waits"]
        if len(waits) != 1 or waits[0]["on"] != "session":
            raise RuntimeError("expected one job in the Claude Code session")
        return waits[0]["wait"]
    acts = ask(stream, op="resume", thread=thread)["turns"][0]["acts"]
    running = [act["act"] for act in acts if act["state"] == "background"]
    if len(running) != 1:
        raise RuntimeError("expected one background command")
    pid = int(Path("project/pid").read_text())
    os.kill(pid, 0)
    return running[0], pid


def verify_history(history):
    turns = [(row["turn"], row["message"], row["answer"], row["state"]) for row in history["turns"]]
    if turns != [(i + 1, prompt, ANSWERS[i], "done") for i, prompt in enumerate(PROMPTS)]:
        raise RuntimeError("the thread did not retain exactly the two exchanges")


def check_delivery(harness, case, calls, launches, links):
    persistent = harness != "codex-http"
    reconnect = persistent and case in (*REMOVED, "route", "child-route", "peers", "closed")
    if [call.index for call in calls] != [0, 1]:
        raise RuntimeError("the Model must receive each question once and in order")
    if launches != 1 + reconnect:
        raise RuntimeError("unexpected number of thread harness starts")
    first, second = calls
    reuse = persistent and not reconnect
    if (first.connection is second.connection) != reuse:
        raise RuntimeError("unexpected connection reuse")
    if not reuse and not second.first_answer:
        raise RuntimeError("the Model did not get the previous answer on the new connection")
    expected_source = links[0][1] if reuse or case == "idle" else links[1][1]
    if first.source != links[0][1] or second.source != expected_source:
        raise RuntimeError("unexpected connection source")
    expected = "websocket" if harness == "codex" else "http"
    if first.transport != expected or second.transport != expected:
        raise RuntimeError("unexpected transport")


def prepare_peer(network, case):
    controller = socket.socket(socket.AF_UNIX)
    controller.bind("/home/check/control")
    controller.listen()
    controller.settimeout(3)
    wrapper = Path("/home/check/launch")
    wrapper.write_text(f"""#!/usr/bin/python3
import os, socket, sys
if "app-server" in sys.argv and os.path.exists("/home/check/armed"):
    os.unlink("/home/check/armed")
    other = socket.socket({int(network.listener.family)})
    if {case != "joined"}:
        other.connect({network.listener.getsockname()!r})
    other.set_inheritable(True)
    with socket.socket(socket.AF_UNIX) as control:
        control.connect("/home/check/control")
        socket.send_fds(control, [b"peer"], [other.fileno()])
os.execv("/tools/codex", ["/tools/codex", *sys.argv[1:]])
""")
    wrapper.chmod(0o700)
    return controller, str(wrapper)


def change_peer(network, case, server, controller):
    with controller.accept()[0] as control:
        _, fds, _, _ = socket.recv_fds(control, 4, 1)
    with socket.socket(fileno=fds[0]) as extra:
        extra.settimeout(3)
        if case == "joined":
            network.change("route", server)
            extra.connect(network.listener.getsockname())
        peer = network.listener.accept()[0]
        network.check_route(peer, True)
        if case == "closed":
            peer.close()
            if extra.recv(1):
                raise RuntimeError("the second peer did not close")
    if case != "closed":
        time.sleep(.1)
        if not established(peer):
            raise RuntimeError("Codex did not keep the second socket")
    if case != "joined":
        network.change("route", server)
    if case == "mixed":
        network.ip("rule", "add", "to", peer.getsockname()[0], "table", "100")
        network.ip("route", "add", "default", "via", network.links[0][0], "table", "100")
    if case != "closed":
        network.check_route(peer, case != "peers")
    return peer


def measure(harness, case, idle, limit, family):
    signal.signal(signal.SIGALRM, expire)
    signal.alarm(45)
    network = Network(family == "6")
    server = network.open(case in PEERS)
    server.work = work_for(harness, case)
    host = f"[{network.model}]" if network.ipv6 else network.model
    controller, override = prepare_peer(network, case) if case in PEERS else (None, None)
    version = configure(harness, f"http://{host}:{server.server_port}", override)
    uid = str(os.getuid())
    command = ["setpriv", "--inh-caps=-all", "--ambient-caps=-all", "--no-new-privs", "/tools/crowbar-lever",
               "--settings", "/home/check/settings", "--state", "/home/check/state",
               "--surface-socket", "/home/check/surface/socket", "--shell-uid", uid,
               "--person-socket", "/home/check/person/socket", "--person-uid", uid,
               "--cgroup-dir", "/home/check/no-cgroups"]
    with subprocess.Popen(command) as child, socket.socket(socket.AF_UNIX) as peer:
        try:
            stream, model = start(peer, child)
            if controller:
                Path("armed").touch()
            mode = "full-access" if harness == "claude" else "unrestricted"
            parent = turn(stream, None, None, model, mode=mode) if case in CHILD else None
            began = time.monotonic()
            if parent:
                thread = assign(stream, parent, model)
            else:
                thread = turn(stream, None, 0, model, mode=mode if server.work else None)
            startup = time.monotonic() - began
            signal.alarm(0)
            time.sleep(idle)
            if len(server.calls) != 1 or starts(thread) != 1:
                raise RuntimeError("expected one first question and one thread harness")
            active = active_work(stream, thread, case) if server.work else None
            if controller:
                other = change_peer(network, case, server, controller)
            else:
                network.change("route" if server.work else case.removeprefix("child-"), server)
            first = server.calls[0].connection
            held = established(first)
            if held != (harness != "codex-http"):
                raise RuntimeError("the first connection was not in the expected state at the second send")
            signal.alarm(limit)
            began = time.monotonic()
            try:
                outage = server.work or case in ("offline", "joined", "mixed")
                restore = (lambda: network.restore_route(server, thread)) if outage else None
                if parent:
                    assign(stream, parent, model, thread)
                else:
                    turn(stream, thread, 1, model, restore=restore)
                answered = True
            except TimeoutError:
                answered = False
            finally:
                signal.alarm(0)
            elapsed = time.monotonic() - began
            if answered:
                signal.alarm(10)
                verify_history(ask(stream, op="resume", thread=thread))
                if case in ("joined", "mixed") and not established(other):
                    raise RuntimeError("the surviving peer disconnected")
                if server.work and active_work(stream, thread, case) != active:
                    raise RuntimeError("the original job or command did not survive")
                signal.alarm(0)
            launches = starts(thread)
            calls = server.calls.copy()
            print(json.dumps(dict(harness=harness, version=version, family=family, case=case,
                                  startup_ms=round(startup * 1000, 1), elapsed_ms=round(elapsed * 1000, 1),
                                  answered=answered, established=held, starts=launches,
                                  deliveries=[c.index + 1 for c in calls],
                                  reused=len(calls) > 1 and calls[1].connection is first)), flush=True)
            if answered:
                check_delivery(harness, case, calls, launches, network.links)
            return answered
        finally:
            child.kill()


def run(args, harness, case):
    name = harness.split("-")[0]
    launch = ("import runpy, sys; run = runpy.run_path('/check.py')['measure']; "
              "sys.exit(0 if run(sys.argv[1], sys.argv[2], float(sys.argv[3]), int(sys.argv[4]), sys.argv[5]) else 2)")
    return subprocess.run([
        "bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--hostname", "lab",
        "--ro-bind", "/usr", "/usr",
        *(word for d in ("/bin", "/sbin", "/lib", "/lib64") for word in ("--ro-bind-try", d, d)),
        "--ro-bind", args.lever.resolve(), "/tools/crowbar-lever",
        "--ro-bind", getattr(args, name).resolve(), "/tools/" + name,
        "--ro-bind", str(Path(__file__).resolve()), "/check.py", "--dev", "/dev", "--proc", "/proc",
        "--tmpfs", "/tmp", "--tmpfs", "/home/check", "--chdir", "/home/check",
        "--", "unshare", "--map-current-user", "--net", "--keep-caps", "--",
        "python3", "-I", "-u", "-c", launch, harness, case, str(args.idle), str(args.limit),
        "6" if args.ipv6 else "4"],
        timeout=70 + args.idle + args.limit,
        env={"PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "HOME": "/home/check", "LANG": "C.UTF-8"}).returncode


def main():
    parser = argparse.ArgumentParser(description="Time Lever sends to an isolated scripted Model.")
    parser.add_argument("--harness", choices=TRIALS)
    parser.add_argument("--ipv6", action="store_true", help="use IPv6 for both links and the Model")
    parser.add_argument("--case", choices=sorted(set().union(*TRIALS.values())), action="append")
    parser.add_argument("--idle", type=float, default=2, help="seconds to leave the thread idle")
    parser.add_argument("--limit", type=int, default=20, help="seconds to wait for the next answer")
    parser.add_argument("--runs", type=int, default=1)
    parser.add_argument("--lever", required=True, type=Path)
    parser.add_argument("--claude", type=Path, default=Path("/usr/bin/claude"))
    parser.add_argument("--codex", type=Path, default=Path("/usr/bin/codex"))
    args = parser.parse_args()
    if args.harness and args.case and not set(args.case).issubset(TRIALS[args.harness]):
        parser.error("the selected harness does not support all requested cases")
    if not 0 < args.idle < float("inf") or args.limit < 1 or args.runs < 1:
        parser.error("idle, limit and runs must be positive and finite")
    sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "base"))
    import capacity

    failures = 0
    with capacity.reserve("test", jobs=1):
        for _ in range(args.runs):
            for harness in [args.harness] if args.harness else TRIALS:
                for case in TRIALS[harness]:
                    if not args.case or case in args.case:
                        failures += run(args, harness, case) != 0
    if failures:
        sys.exit(f"{failures} network timing checks failed")


if __name__ == "__main__":
    main()
