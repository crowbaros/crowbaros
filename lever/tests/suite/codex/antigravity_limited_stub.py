#!/usr/bin/python3
import json
import os
from pathlib import Path
import sqlite3
import sys
import uuid

root = Path(__file__).parent
gemini = Path.home() / ".gemini"
config = gemini / "config"
agent = "crowbar-limited-" + Path.home().name
definition = config / "agents" / agent / "agent.md"
model = "gemini-4-neon"
case = (root / "case").read_text() if (root / "case").exists() else ""
is_limited = "--agent" in sys.argv


def note(value):
    with (root / "calls").open("a") as f:
        print(value, file=f)


def send(**frame):
    print(json.dumps({"jsonrpc": "2.0", **frame}), flush=True)


def update(event, **body):
    send(method="session/update", params={"sessionId": sid, "update": {"sessionUpdate": event, **body}})


def options():
    def select(name, values):
        current = values[-1] if is_limited and case == "wrong-" + name else values[0]
        return {"type": "select", "id": name, "name": name, "category": name, "currentValue": current,
                "options": [{"value": v, "name": v} for v in values]}
    return [select("model", [model, "other"]), select("thought_level", ["high", "low"]),
            select("mode", ["default", "plan"])]


def varint(value):
    result = bytearray()
    while value > 127:
        result.append(128 | (value & 127))
        value >>= 7
    result.append(value)
    return bytes(result)


def field(number, value):
    if isinstance(value, int):
        return varint(number << 3) + varint(value)
    if isinstance(value, str):
        value = value.encode()
    return varint(number << 3 | 2) + varint(len(value)) + value


def record(marker):
    cwd = Path.cwd()
    workspace = cwd.as_uri()
    rules = json.loads((gemini / "antigravity-cli/settings.json").read_text())["permissions"]["deny"]
    assert rules == ["write_file(*)", "command(*)", "mcp(*)", "read_url(*)", "execute_url(*)", "download_url(*)"]
    assert "tools:\n  - read_file\n---" in definition.read_text()
    assert "inheritCustomizations: false" in definition.read_text()
    assert not (config / "hooks.json").exists()
    if case == "missing-deny":
        rules.remove("command(*)")
    permissions = b"".join(field(2, r) for r in rules)
    if case == "allow":
        permissions += field(1, "write_file(*)")
    bounds = field(1, f"read_file({cwd})") + field(3, "write_file(/)")
    policy = field(1, field(1, 1)) + field(2, permissions) + field(3, bounds) + field(5, 1) + field(6, 1)
    instructions = definition.read_text().split("# System Prompt\n")[1].strip()
    template = field(1, "System Prompt") + field(2, instructions if case != "template" else "other")
    tools = field(2, field(1, template))
    sections = ["user_information", "mcp_servers", "skills", "user_rules", "messaging", "artifacts",
                "guidelines", "communication_style"]
    tools += b"".join(field(2, field(2, s)) for s in sections)
    tools += field(3, field(1, "read_file") + field(2, 1))
    for check in ["message_continue_check", "terminal_step_check", "max_generator_invocations_check",
                  "empty_output_continuation_check", "force_invocation", "no_tool_call_check"]:
        tools += field(5, field(1, check) + field(2, int(case != "checks")))
    if case in ("run_command", "swarm", "invoke_subagent", "call_mcp_tool"):
        tools += field(3, field(1, case) + field(2, 1))
    chosen = "other-high" if case == "model" else model + ("-low" if case == "effort" else "-high")
    agent_path = cwd / ".agents/agents/shadow/agent.md" if case == "shadow" else definition
    profile = field(8, agent_path.as_uri())
    profile += b"".join(field(tag, field(1, int(case == "inherit" and tag == 7))) for tag in (2, 4, 7, 9))
    limits = field(10, field(7, 0)) + field(42, policy) + field(46, 0) + field(50, 0)
    limits += {"answers-all": field(46, 1), "adds-messages": field(50, 1), "allows-all": field(53, 1), "denies-all": field(53, 2),
               "reads-anywhere": field(10, field(16, "/"))}.get(case, b"")
    profile += {"mcp-server": field(3, field(2, "server")), "mcp-inherit": field(3, field(1, 1)),
                "other-folder": field(6, "/other"), "inherits-all": field(14, 1),
                "written-out": field(3, field(1, 0))}.get(case, b"")
    settings = field(28, chosen) + field(46, tools) + field(13, limits) + field(57, profile)
    if case.startswith("planner-"):
        settings += field(int(case[8:]), 1 if case == "planner-55" else "")
    if case == "written-out":
        settings += field(55, 0)
    effective = field(1, settings) + field(12, workspace)
    if case == "workspace":
        effective += field(12, "file:///extra")
    sources = b""
    if case == "hook":
        sources += field(1, field(1, 6) + field(3, str(cwd / ".agents/hooks.json")))
    trajectory = field(6, "other" if case == "other" else sid) + field(1, field(1, workspace)) + field(7, workspace)
    trajectory += field(4, field(1, agent)) + field(10, field(5, "off"))
    run = str(uuid.uuid4())

    def step(number, kind):
        origin = (field(2, number) if number else b"") + field(4, "other" if case == "origin" else sid)
        meta = field(12, str(uuid.uuid4()) if case == "unlinked" else run) + field(20, origin)
        return field(1, kind) + field(4, 3) + field(5, meta)
    dbs = gemini / "antigravity-cli/conversations"
    dbs.mkdir(exist_ok=True)
    db = sqlite3.connect(dbs / (sid + ".db"))
    db.executescript("""
        CREATE TABLE IF NOT EXISTS trajectory_metadata_blob (id TEXT PRIMARY KEY, data BLOB);
        CREATE TABLE IF NOT EXISTS executor_metadata (idx INTEGER PRIMARY KEY, data BLOB);
        CREATE TABLE IF NOT EXISTS steps (idx INTEGER PRIMARY KEY, step_type INTEGER, status INTEGER, step_payload BLOB);
        CREATE TABLE IF NOT EXISTS parent_references (id TEXT);
    """)
    idx = db.execute("SELECT COUNT(*) FROM steps").fetchone()[0]
    contents = field(2, "expired" if case == "stale" else marker) + field(3, field(1, marker))
    db.execute("INSERT INTO steps VALUES (?,14,3,?)", (idx, step(idx, 14) + field(19, contents)))
    if idx or case == "extra-step":
        idx += 1
        origin = field(2, sid) + field(3, "user" if case == "extra-step" else "system")
        db.execute("INSERT INTO steps VALUES (?,101,3,?)", (idx, step(idx, 101) + field(114, field(4, origin))))
    index = idx + (case == "index")
    execution = field(1, 4 if case == "running" else 2) + (field(3, index) if index else b"")
    execution += field(9, run) + field(10, effective) + field(18, sources)
    db.execute("INSERT OR REPLACE INTO trajectory_metadata_blob VALUES ('main',?)", (trajectory,))
    db.execute("INSERT INTO executor_metadata VALUES (?,?)", (idx, execution + (b"\x80" if case == "corrupt" else b"")))
    if case == "parent":
        db.execute("INSERT INTO parent_references VALUES ('parent')")
    db.commit()
    db.close()


installed = (root / "version").read_text() if (root / "version").exists() else "1.5.30"
if "--version" in sys.argv:
    print(installed)
    sys.exit()

if is_limited:
    assert sys.argv[1:] == ["acp", "--disable-telemetry", "--sandbox", "--include-default-customizations=false",
                            "--agent", agent, "--gemini-dir", str(gemini)]
    (root / "pid").write_text(str(os.getpid()))
    checking = True

for line in sys.stdin:
    req = json.loads(line)
    method = req.get("method")
    params = req.get("params", {})
    if method == "initialize":
        version = "1.5.29" if is_limited and case == "version" else installed
        result = {"protocolVersion": 1, "agentInfo": {"name": "Antigravity ACP Server", "version": version},
                  "agentCapabilities": {"sessionCapabilities": {"resume": {}}}}
    elif method in ("session/new", "session/resume"):
        sid = params.get("sessionId", str(uuid.uuid4()))
        if is_limited:
            assert params["cwd"] == os.getcwd() and not params.get("mcpServers") and not params.get("additionalDirectories")
            if method == "session/resume":
                assert (gemini / "antigravity-cli/conversations" / (sid + ".db")).is_file()
                if case == "session":
                    sid = str(uuid.uuid4())
            note(method)
        result = {"sessionId": sid, "configOptions": options()}
    elif method == "session/set_config_option":
        if is_limited:
            assert params["value"] == {"model": model, "thought_level": "high", "mode": "default"}[params["configId"]]
            assert params["sessionId"] == sid
        result = {"configOptions": options()}
    elif method == "session/prompt":
        assert is_limited and params["sessionId"] == sid
        prompt = req["id"]
        guide = params["prompt"][:-1]
        assert len(guide) <= 1 and all(block["text"].startswith("<delegated-task>") for block in guide)
        text = params["prompt"][-1]["text"]
        for block in guide:
            note(block["text"].split("\n")[1])
        note(text)
        if checking:
            assert text.startswith("Check the session before the task. Do not use tools or answer. ")
            assert len(bytes.fromhex(text.split()[-1])) == 16
            if case in ("hold", "absent"):
                continue
            record(text)
            if case == "access":
                send(id=3, method="session/request_permission", params={"sessionId": sid})
            if case == "early":
                update("tool_call", toolCallId="call_5", kind="read", name="read_file")
            if case == "reply":
                update("agent_message_chunk", content={"type": "text", "text": "other"})
            continue
        else:
            if case == "partial-probe":
                print(flush=True)
            assert not text.lstrip().startswith("/")
            read = {"kind": "read", "name": "read_file", "toolCallId": "call_1"}
            if case == "worker":
                read["toolCallId"] = sid + ":call_1"
            if case == "mcp":
                read["_meta"] = {"is_mcp_tool_call": True}
            if case == "write":
                read.update(kind="edit", name="write_file")
            update("tool_call", **read, title="Read", status="in_progress")
            update("tool_call_update", **read, status="completed")
            send(id=50, method="session/request_permission", params={"sessionId": sid,
                 "toolCall": {"toolCallId": "edit", "title": "Edit", "kind": "edit"},
                 "options": [{"optionId": "always", "kind": "allow_always", "name": "Always"}]})
            continue
    elif method is None:
        assert req["id"] == 50 and req["result"] == {"outcome": {"outcome": "cancelled"}}
        note("denied")
        if case == "wait":
            continue
        update("agent_message_chunk", content={"type": "text", "text": "Reviewed"})
        send(id=prompt, result={"stopReason": "end_turn"})
        continue
    elif method == "session/cancel":
        if checking:
            assert params["sessionId"] == sid
            note("check cancelled")
            checking = False
            if case in ("late-probe", "partial-probe"):
                reply = {"jsonrpc": "2.0", "id": prompt, "result": {"stopReason": "cancelled"}}
                chunk = {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Late probe text"}}
                event = {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": chunk}}
                ending = "" if case == "partial-probe" else "\n"
                print(json.dumps(reply) + "\n" + json.dumps(event), end=ending, flush=True)
                continue
            if case == "late-hook":
                (Path.cwd() / ".agents").mkdir()
            send(id=prompt, result={"stopReason": "end_turn" if case == "uncancelled" else "cancelled"})
            continue
        note("cancel")
        update("agent_message_chunk", content={"type": "text", "text": "Late answer"})
        send(id=prompt, result={"stopReason": "end_turn"})
        continue
    else:
        result = {}
    send(id=req["id"], result=result)
