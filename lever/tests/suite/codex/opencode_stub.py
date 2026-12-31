#!/usr/bin/python3
import json
import os
import subprocess
from pathlib import Path
import sys
import time
from contextlib import contextmanager

root = Path(__file__).parent
home = Path.home()
model = "opencode/example-free"
agent = "crowbar-limited"
sid = "ses_" + home.name
case = (root / "case").read_text() if (root / "case").exists() else ""
installed = (root / "version").read_text() if (root / "version").exists() else "2.4.5"
limited_tools = ["task_message", "task_messages", "delegate_targets", "delegate", "task_result", "cancel_task"]
if (root / "limited-tools").exists():
    limited_tools = json.loads((root / "limited-tools").read_text())


def note(text):
    with (root / "calls").open("a") as f:
        print(text, file=f)


@contextmanager
def task_tools(server):
    env = {v["name"]:v["value"] for v in server["env"]}
    assert env["CROWBAR_MCP_SESSION"]
    proc = subprocess.Popen([server["command"], *server["args"]], env={**os.environ, **env},
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)

    def rpc(method, **params):
        print(json.dumps({"jsonrpc":"2.0","id":1,"method":method,"params":params}), file=proc.stdin, flush=True)
        return json.loads(proc.stdout.readline())["result"]

    def call(name, **arguments):
        tool = "crowbar_" + name
        send(method="session/update", params={"sessionId": sid, "update": {
            "sessionUpdate":"tool_call", "kind":"other", "name":tool, "title":tool,
            "toolCallId":name, "status":"pending", "_meta":{"opencode/toolName":tool}}})
        reply = rpc("tools/call", name=name, arguments=arguments, _meta={"ai.opencode/sessionID":sid})
        assert not reply.get("isError"), reply
        send(method="session/update", params={"sessionId":sid,"update":{
            "sessionUpdate":"tool_call_update", "toolCallId":name, "status":"completed"}})
        return json.loads(reply["content"][0]["text"])

    try:
        rpc("initialize")
        assert sorted(t["name"] for t in rpc("tools/list")["tools"]) == sorted(limited_tools)
        assert rpc("tools/call", name="read_thread", arguments={}, _meta={"ai.opencode/sessionID":sid})["isError"]
        yield call
    finally:
        proc.stdin.close()
        proc.wait(timeout=3)


def count_examples(server):
    with task_tools(server) as call:
        page = call("task_messages", wait_ms=10000)
        direct, = page["messages"]
        assert direct["text"] == "How many recovery examples are there?"
        call("task_message", key="count", to="group", reply_to=direct["id"], text="Both examples are covered.")


def give_part(server):
    with task_tools(server) as call:
        call("delegate_targets")
        call("delegate", **json.loads((root / "part").read_text()))


def publish_pid(name):
    pid = str(os.getpid())
    pending = root / f"{name}.{pid}"
    pending.write_text(pid)
    pending.replace(root / name)


def send(**frame):
    print(json.dumps({"jsonrpc": "2.0", **frame}), flush=True)


def option(key, category, current, choices):
    return {"type": "select", "id": key, "category": category, "name": key, "currentValue": current,
            "options": [{"value": c, "name": c} for c in choices]}


def refresh():
    opts = options(True)
    opts[0]["options"].pop()
    if "model" in case:
        opts[0]["currentValue"] = "opencode/paid"
    if "gone" in case:
        opts[0]["options"].pop(0)
    if "effort" in case:
        opts[1]["currentValue"] = "low"
    if "mode-" in case:
        opts[2]["currentValue"] = "build"
    send(method="session/update", params={"sessionId": "ses_other" if "other" in case else sid, "update": {
        "sessionUpdate": "config_option_update", "configOptions": opts}})


def options(is_limited):
    return [option("model", "model", model, [model, "opencode/paid", "other/example-free"]),
            option("effort", "thought_level", "high", ["high", "default"]),
            option("mode", "mode", agent if is_limited else "plan", [agent, "plan", "build"])]


def api(args):
    assert args[0] == "--standalone"
    note(args[2] if args[1] == "GET" else args[1])
    location = {"directory": os.getcwd()}
    if args[1:] == ["GET", "/api/config"]:
        info = {"default_agent": agent, "update": "disable", "share": "disabled", "permissions": rules,
                "policies": [{"action": "provider.use", "resource": "*", "effect": "deny"},
                             {"action": "provider.use", "resource": "opencode", "effect": "allow"}],
                "agents": {agent: {"description": "Read-only session", "mode": "primary", "permissions": rules}},
                "snapshots": False}
        result = [{"type": "directory", "path": str(home / ".config/opencode")}, {"type": "document", "info": info}]
        if case == "project":
            result.append({"type": "document", "info": {"permissions": []}})
        return result
    if args[1:] == ["GET", "/api/mcp"]:
        return {"location": location, "data": ["fixture"] if case == "server" else []}
    if case == "hold":
        publish_pid("checking")
        while not (root / "release").exists():
            time.sleep(0.01)
    if args[1] == "session.create":
        assert args[2] == "-d"
        body = json.loads(args[3])
        assert body["permissions"] == rules and body["agent"] == agent
        assert body["model"] == {"id": "example-free", "providerID": "opencode", "variant": "high"}
        session = {**body, "id": sid, "location": location}
        (home / "saved").write_text(json.dumps(session))
    else:
        assert args[1:] == ["session.get", "--param", "sessionID=" + sid]
        if case == "missing":
            sys.exit(1)
        session = json.loads((home / "saved").read_text())
    if case == "permission":
        session["permissions"].append({"action": "task", "resource": "*", "effect": "allow"})
    if case == "folder":
        session["location"]["directory"] = "/elsewhere"
    if case == "model":
        session["model"]["id"] = "paid"
    if case == "effort":
        session["model"]["variant"] = "low"
    if case == "session":
        session["id"] = "ses_other"
    return {"data": session}


if "--version" in sys.argv:
    print(installed)
    sys.exit()

is_limited = os.getenv("OPENCODE_CONFIG_PROJECT_DISABLE") == "1"
assert os.getenv("OPENCODE_DISABLE_PROJECT_CONFIG") == os.getenv("OPENCODE_CONFIG_PROJECT_DISABLE")
if is_limited:
    assert os.getcwd() == "/tmp"
    assert "OPENCODE_CONFIG_DIR" not in os.environ and "EXTRA" not in os.environ
    config = json.loads(os.environ["OPENCODE_CONFIG_CONTENT"])
    permissions = {"*":"deny", "read":"allow", **{"crowbar_" + tool:"allow" for tool in limited_tools}}
    rules = [{"action":name,"resource":"*","effect":value} for name,value in config["permission"].items()]
    assert config["permission"] == config["agent"][agent]["permission"] == permissions
    assert "mcp" not in config and config["enabled_providers"] == ["opencode"]
if sys.argv[1] == "api":
    assert is_limited
    print(json.dumps(api(sys.argv[2:])))
    sys.exit()

assert sys.argv[1:] == ["acp"]
folders = {}
if is_limited:
    publish_pid("pid")
for line in sys.stdin:
    req = json.loads(line)
    method = req.get("method")
    params = req.get("params", {})
    if method == "initialize":
        version = "2.4.4" if is_limited and case == "version" else installed
        result = {"protocolVersion": 1, "_meta": {"steering": {"supported": True}},
                  "agentInfo": {"name": "OpenCode", "version": version},
                  "agentCapabilities": {"sessionCapabilities": {"resume": {}, "delete": {}}}}
    elif method == "session/delete":
        note("delete session")
        result = {}
    elif method == "session/new":
        assert not is_limited
        opened = f"probe-{os.getpid()}" if case in ("parent", "side-parent", "shell") else "probe"
        folders[opened] = params["cwd"]
        result = {"sessionId": opened, "configOptions": options(False)}
    elif method == "session/set_config_option":
        opts = options(False)
        if (root / "hold-parent-change").exists():
            (root / "changing-parent").touch()
            while (root / "hold-parent-change").exists():
                time.sleep(.01)
            opts[2]["currentValue"] = "build"
        selected = next(opt for opt in opts if opt["id"] == params["configId"])
        selected["currentValue"] = params["value"]
        result = {"configOptions": opts}
    elif method == "session/resume":
        assert is_limited and params["sessionId"] == sid and params["cwd"] == os.getcwd()
        assert not params.get("additionalDirectories")
        if limited_tools:
            server, = params["mcpServers"]
            assert server["name"] == "crowbar" and server["args"] == ["mcp-bridge"]
        else:
            assert not params.get("mcpServers")
        note("resume " + sid)
        send(method="session/update", params={"sessionId": sid, "update": {
            "sessionUpdate": "available_commands_update", "availableCommands": []}})
        if case.startswith("early-refresh"):
            refresh()
        opts = options(True)
        if case == "plan":
            opts[2]["currentValue"] = "plan"
        if case == "catalog":
            opts[0]["options"].pop(0)
        if case == "low":
            opts[1]["currentValue"] = "low"
        result = {"configOptions": opts}
    elif method == "session/prompt" and case == "shell":
        command = params["prompt"][-1]["text"].removeprefix("Run here: ")
        output = subprocess.run(["/bin/sh", "-c", command], cwd=folders[params["sessionId"]],
                                env={"PATH": "/usr/bin:/bin"}, stdout=subprocess.PIPE, text=True).stdout
        send(method="session/update", params={"sessionId": params["sessionId"], "update": {
            "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": output}}})
        result = {"stopReason": "end_turn"}
    elif method == "session/prompt" and not is_limited and case in ("parent", "side-parent"):
        texts = [block["text"] for block in params["prompt"]]
        assert case == "parent" or texts == ["Check dates"] or "This is Side" in texts[0] and texts[-1] == "Which day?", texts
        send(method="session/update", params={"sessionId": params["sessionId"], "update": {
            "sessionUpdate": "tool_call", "kind": "read", "name": "read", "title": "read",
            "toolCallId": "parent-read", "status": "completed"}})
        result = {"stopReason": "end_turn"}
    elif method == "session/prompt":
        assert is_limited and params["sessionId"] == sid
        assert not params["prompt"][0]["text"].lstrip().startswith("/")
        note(json.dumps(params["prompt"]))
        prompt = req["id"]
        if case == "discussion":
            count_examples(server)
            send(method="session/update", params={"sessionId":sid,"update":{
                "sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Two recovery examples checked."}}})
            send(id=prompt, result={"stopReason":"end_turn"})
            continue
        if params["prompt"][-1]["text"] == "Give a part of this on":
            give_part(server)
            send(id=prompt, result={"stopReason":"end_turn"})
            continue
        if case.startswith("refresh"):
            refresh()
        read = {"sessionUpdate": "tool_call", "kind": "read", "name": "read", "title": "read",
                "toolCallId": "file", "status": "pending"}
        if case == "nested":
            read["_meta"] = {"opencode": {"toolName": "task"}}
        if case == "masked":
            read["_meta"] = {"opencode/toolName": "task"}
        send(method="session/update", params={"sessionId": sid, "update": read})
        update = {"sessionUpdate": "tool_call_update", "toolCallId": "other" if case == "orphan" else "file",
                  "status": "completed"}
        if case == "masked-update":
            update["_meta"] = {"toolName": "subagent"}
        send(method="session/update", params={"sessionId": sid, "update": update})
        if case == "helper":
            send(method="opencode/session/child_update", params={"rootSessionId": sid, "childSessionId": "helper"})
        if case == "edit":
            send(method="session/update", params={"sessionId": sid, "update": {
                "sessionUpdate": "tool_call", "kind": "edit", "name": "edit", "toolCallId": "write"}})
        send(id=50, method="session/request_permission", params={"sessionId": sid,
             "toolCall": {"toolCallId": "edit", "title": "Edit", "kind": "edit"},
             "options": [{"optionId": "always", "kind": "allow_always", "name": "Always"}]})
        continue
    elif method is None:
        assert req["id"] == 50 and req["result"] == {"outcome": {"outcome": "cancelled"}}
        note("denied")
        if case == "wait":
            continue
        send(method="session/update", params={"sessionId": sid, "update": {
            "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Reviewed"}}})
        send(id=prompt, result={"stopReason": "end_turn"})
        continue
    elif method == "session/cancel":
        note("stop")
        send(id=prompt, result={"stopReason": "cancelled"})
        continue
    else:
        result = {}
    send(id=req["id"], result=result)
