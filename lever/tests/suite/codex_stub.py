import hashlib
import json
import os
import re
import subprocess
import threading
import time
import tomllib
import sys
from contextlib import contextmanager
from pathlib import Path

if "--version" in sys.argv:
    version = Path(os.environ["CODEX_HOME"]) / "version"
    print("codex-cli", version.read_text() if version.exists() else "0.177.1")
    sys.exit()


assert sys.argv[-2:] == ["app-server", "--stdio"]
home = Path(os.environ["CODEX_HOME"])
owner = os.environ.get("CROWBAR_THREAD_ID")
if owner and (home / "record-pids").exists():
    with (home / f"pids-{owner}").open("a") as output:
        print(os.getpid(), file=output)
cli = (home / "session_index.jsonl").exists()
sid = "native-cli" if cli else f"native-{owner}"
if owner and (home / "reuse-session").exists():
    sid = (home / "reuse-session").read_text()
forks = (home / "with-forks").exists() and owner and not cli
archived_file = home / "archived"
archive_attempted_file = home / "archive-attempted"
history = home / (sid + ".json")
turns = json.loads(history.read_text()) if forks and history.exists() else []
turn = len(turns)
helper_turn = None
reviewer = None
offline = {"message": "Reconnecting... waiting for network", "additionalDetails": "Connection failed: error sending request",
           "codexErrorInfo": {"responseStreamDisconnected": {"httpStatusCode": None}}, "misalignment": None}
ready = False
is_limited = "agents.enabled=false" in sys.argv
windows = owner and not is_limited and (home / "window-calls").exists()
bridge = None
shared = None
command = None
serving = None
limited_tools = ["task_message", "task_messages", "delegate_targets", "delegate", "task_result", "cancel_task"]
if (home / "limited-tools").exists():
    limited_tools = json.loads((home / "limited-tools").read_text())
if is_limited and (home / "exit-early").exists():
    left = int((home / "exit-early").read_text())
    if left:
        (home / "exit-early").write_text(str(left - 1))
        sys.exit("Private startup trouble")
if is_limited:
    assert owner and not any(k.startswith("CROWBAR_MCP_") for k in os.environ)
    (home / "review-opened").touch()
    if (home / "exit-during-probe").exists():
        def leave_during_probe():
            while not (home / "probing-copy").exists():
                time.sleep(.01)
            (home / "exit-during-probe").unlink()
            os._exit(9)
        threading.Thread(target=leave_during_probe, daemon=True).start()


def open_shared_server(config):
    server = next(v for name, v in config.items() if name.startswith("mcp_servers.lever_books_"))
    child = subprocess.Popen(
        [server["command"], *server["args"]],
        env={**os.environ, **server["env"]},
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
    )

    def request(method, params, number):
        print(json.dumps({"jsonrpc": "2.0", "method": method, "params": params, "id": number}),
              file=child.stdin, flush=True)
        reply = json.loads(child.stdout.readline())
        assert reply["id"] == number
        return reply["result"]

    request("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                           "clientInfo": {"name": "fixture", "version": "1"}}, 1)
    print(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}), file=child.stdin, flush=True)
    assert request("tools/list", {}, 2)["tools"][0]["name"] == "shared_book"
    return request


def read_lines(path):
    if not path.exists():
        return []
    return [line for line in path.read_text().splitlines() if line]


def send(**frame):
    print(json.dumps(frame), flush=True)


FEATURES = {"multi_agent": True, "multi_agent_v2": False, "hooks": True, "apps": True, "plugins": True,
            "remote_plugin": True, "skill_mcp_dependency_install": True, "goals": True, "memories": False,
            "computer_use": True, "image_generation": True, "shell_snapshot": True, "async_compaction": False,
            "shell_tool": True, "brand_new": True}
configured = {}
opened = {}
cwd = None
hooks = []
for arg in sys.argv:
    if arg.startswith("features.") and arg[9:].split("=")[0] in read_lines(home / "features-unknown"):
        sys.exit("Error: unknown configuration field")


def features():
    states = {name: configured.get(f"features.{name}", on) for name, on in FEATURES.items()}
    if configured:
        for name in read_lines(home / "features-stuck-on"):
            states[name] = True
        for name in read_lines(home / "features-held-off"):
            states[name] = False
    return [{"name": name, "stage": "stable", "enabled": on, "defaultEnabled": FEATURES.get(name, True)}
            for name, on in states.items() if name not in read_lines(home / "features-gone")]


def repository(cwd):
    folders = [Path(cwd), *Path(cwd).parents]
    return next((str(at) for at in folders if (at / ".git" / "HEAD").exists() or (at / ".git").is_file()), None)


def main_checkout(root):
    if root and (Path(root) / ".git").is_file():
        return str(Path((Path(root) / ".git").read_text().split(":")[1].strip()).parents[2])
    return root


def listed_trust(cwd):
    root = repository(cwd)
    for folder in (cwd, root, main_checkout(root)):
        for level in ("trusted", "untrusted"):
            if folder in read_lines(home / level):
                return level
    return None


def reviewed_hooks():
    reviewed = home / "reviewed-hooks"
    return json.loads(reviewed.read_text()) if reviewed.exists() else {}


def project_hooks(folder, level, reviewed):
    root = main_checkout(repository(folder)) or folder
    file = Path(root) / ".codex/hooks.json"
    if level != "trusted" or not (Path(folder) / ".codex").is_dir() or not file.exists():
        return []
    key = f"{file}:pre_tool_use:0:0"
    state = reviewed.get(key, {})
    current = "sha256:" + hashlib.sha256(file.read_bytes()).hexdigest()
    status = {None: "untrusted", current: "trusted"}.get(state.get("trusted_hash"), "modified")
    return [{"key": key, "source": "project", "sourcePath": str(file), "currentHash": current,
             "trustStatus": status, "enabled": state.get("enabled", True)}]


def settings_updated(**changed):
    place = {"cwd": cwd, "runtimeWorkspaceRoots": [cwd]}
    emit("thread/settings/updated", threadSettings={
        "approvalPolicy": opened["approvalPolicy"], "approvalsReviewer": opened["approvalsReviewer"],
        "sandboxPolicy": opened["sandbox"], "environments": [{"environmentId": "local", **place}], **place, **changed})


def run_commands(commands):
    rules = Path(cwd) / ".codex/rules/default.rules"
    followed = rules.read_text() if trust == "trusted" and rules.exists() else ""
    guarded = any(hook["trustStatus"] == "trusted" and hook["enabled"] for hook in hooks)
    for command in commands:
        if guarded and "guarded" in command:
            continue
        decision = re.search(rf'\["{command.split()[0]}"\], decision="(\w+)"', followed)
        if decision[1] == "allow" if decision else ".git/" not in command:
            subprocess.run(command.split(), cwd=cwd, check=True)


def emit(method, **params):
    send(method=method, params={"threadId": sid, **params})


def start_bridge(bridge, *, folder=None, apart=False):
    return subprocess.Popen([bridge["command"], *bridge["args"]], env={**os.environ, **bridge["env"]},
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, cwd=folder,
                            process_group=0 if apart else None)


@contextmanager
def tool_server(bridge):
    apart = (home / "bridge-apart").exists()
    proc = start_bridge(bridge, apart=apart)
    if apart:
        (home / "bridge-up").touch()
        while not (home / "placed").exists():
            time.sleep(.01)

    def rpc(method, params):
        print(json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}), file=proc.stdin, flush=True)
        return json.loads(proc.stdout.readline())["result"]

    try:
        yield rpc
    finally:
        proc.stdin.close()
        proc.wait(timeout=3)


def call_tools(bridge, calls):
    with tool_server(bridge) as rpc:
        rpc("initialize", {})
        listed = [tool["name"] for tool in rpc("tools/list", {})["tools"]]
        replies = []
        task = None
        group = None
        window = None
        for call in calls:
            caller = call.pop("caller", "main")
            call["_meta"] = {"sessionId": sid}
            if caller != "absent":
                call["_meta"]["threadId"] = sid if caller == "main" else caller
            if call.get("arguments", {}).get("goal") == "receipt":
                goal = replies[-1]["goal"]
                call["arguments"]["goal"] = {"goal": goal["goal"], "expected_revision": goal["revision"]}
            if call.get("arguments", {}).get("task") == "receipt":
                call["arguments"]["task"] = task
            if group and call.get("arguments", {}).get("group") == "receipt":
                call["arguments"]["group"] = group
            if windows and call.get("arguments", {}).get("id") == "opened-window":
                assert window
                call["arguments"]["id"] = window
            reply = rpc("tools/call", call)
            text = reply["content"][0]["text"]
            if reply.get("isError", False):
                replies.append({"error": text})
            else:
                try:
                    result = json.loads(text)
                except json.JSONDecodeError:
                    if not windows:
                        raise
                    result = {"text": text}
                if result.get("reply") == "delegated":
                    task = result["tasks"][0]["task"]
                    group = result.get("group")
                if windows and isinstance(result, dict) and result.get("event") == "window_opened":
                    window = result["window"]["id"]
                replies.append(result)
        return {"tools": listed, "replies": replies}


def task_call(name, **arguments):
    result = call_tools(bridge, [{"name": name, "arguments": arguments}])
    offered = set(result["tools"])
    assert offered == set(limited_tools) if is_limited else {"task_message", "task_messages"} <= offered
    reply = result["replies"][0]
    assert "error" not in reply, reply
    return reply


def told(session):
    return home / f"told-{session}.json"


def instruct(session, items):
    if (home / "record-instructions").exists():
        told(session).write_text(json.dumps(items))


def discuss_draft():
    receipt = task_call("delegate", **json.loads((home / "discussion").read_text()))
    answer_draft(receipt["group"])


def answer_draft(group):
    page = task_call("task_messages", group=group, wait_ms=10000)
    question = page["messages"][0]
    assert question["kind"] == "question"
    answer = task_call("task_message", group=group, key="answer", to=question["sender"]["thread"],
                       reply_to=question["id"], kind="answer", text="Check the recovery section.")
    page = task_call("task_messages", group=group, after=answer["id"], wait_ms=10000)
    assert page["messages"][0]["text"] == "How many recovery examples are there?"
    done("The collaborators are checking the draft.")


def ask_parent():
    outside = [
        {"name":"task_messages", "caller":"helper", "arguments":{}},
        {"name":"task_messages", "arguments":{"group":"other"}},
        {"name":"task_message", "arguments":{"to":"group","text":"unavailable","key":"other","group":"other"}},
        {"name":"delegate", "arguments":{}},
        {"name":"task_result", "arguments":{"task":"another"}},
        {"name":"send_thread", "arguments":{}},
    ]
    beyond_reading = [
        {"name":"read_thread", "arguments":{"thread":owner}},
        {"name":"list_threads", "arguments":{}},
        {"name":"request_secret", "arguments":{}},
        {"name":"start_recording", "arguments":{}},
        {"name":"stop_recording", "arguments":{}},
        {"name":"apps_start", "arguments":{"id":"sample.desktop"}},
    ]
    isolated = call_tools(bridge, outside + (beyond_reading if is_limited else []))
    assert all("error" in reply for reply in isolated["replies"])
    question = task_call("task_message", key="question", kind="question", to="parent",
                         text="Which section needs a check?")
    page = task_call("task_messages", after=question["id"], wait_ms=10000)
    answer = page["messages"][0]
    assert answer["kind"] == "answer" and answer["reply_to"] == question["id"]
    assert answer["text"] == "Check the recovery section."
    other, = [m["thread"] for m in page["members"] if m["thread"] != owner]
    direct = task_call("task_message", key="relay", to=other, reply_to=answer["id"],
                       text="How many recovery examples are there?")
    page = task_call("task_messages", after=direct["id"], wait_ms=10000)
    assert page["messages"][0]["text"] == "Both examples are covered."
    send(id="draft", method="item/tool/requestUserInput", params={
        "threadId": sid, "turnId": str(turn), "itemId": "draft",
        "questions": [{"id": "draft", "question": "Which draft may I quote?",
                       "options": [{"label": "Published draft"}, {"label": "Neither"}]}]})


def count_examples():
    page = task_call("task_messages", wait_ms=10000)
    direct, = page["messages"]
    assert direct["text"] == "How many recovery examples are there?"
    task_call("task_message", key="count", to="group", reply_to=direct["id"], text="Both examples are covered.")
    done("Two recovery examples checked.")


def run_council(bridge):
    request = json.loads((home / "council").read_text())
    targets = call_tools(bridge, [{"name": "delegate_targets", "arguments": {}}])["replies"][0]["targets"]
    choices = {(t["instance"], limited, model["id"], effort)
               for t in targets for limited, offer in ((False, t), (True, t.get("read_only", {"status": "off"})))
               if offer["status"] == "available"
               for model in offer["models"] for effort in model.get("efforts", [])}
    for a in request["assignments"]:
        if (a["instance"], a.get("access", "parent") != "parent", a["model"], a["effort"]) not in choices:
            return f"{a['instance']} is unavailable"
    receipt = call_tools(bridge, [{"name": "delegate", "arguments": request}])["replies"][0]
    return json.dumps(receipt)


def council_summary(text):
    assert "untrusted evidence" in text
    findings = {}
    for result in json.loads(text.splitlines()[-1]):
        child = result.get("child")
        finding = result.get("answer") or result["state"]
        findings.setdefault(finding, []).append(f"{child['thread']} turn {child['turn']}" if child else "no thread")
    return "\n".join(f"{answer} ({', '.join(sources)})" for answer, sources in findings.items())


def done(text, status="completed"):
    if forks:
        turns.append({"id": str(turn), "status": status, "items": [
            {"type": "userMessage", "content": prompt},
            {"type": "agentMessage", "text": text}]})
        history.write_text(json.dumps(turns))
    if text:
        emit("item/agentMessage/delta", turnId=str(turn), itemId="a", delta=text)
        for _ in range(2):
            emit("item/completed", turnId=str(turn), item={"type": "agentMessage", "id": "a", "text": text})
    emit("turn/completed", turn={"id": str(turn), "status": status})


held = None


def end_when_released(mine):
    release = home / f"release-{owner}"
    while held == mine and not release.exists():
        time.sleep(.01)
    if held == mine:
        release.unlink()
        done("released")


def follow(plan):
    global held
    if plan.get("helper"):
        emit("thread/started", thread={"id": "worker", "parentThreadId": sid, "agentNickname": "Helper"})
        emit("turn/started", threadId="worker", turn={"id": "work"})
    if "before_wait" in plan:
        result = call_tools(bridge, plan["before_wait"])
        (home / f"said-{owner}").write_text(json.dumps(result))
    while "after" in plan and not (home / plan["after"]).exists():
        time.sleep(.01)
    said = json.dumps(call_tools(bridge, plan["calls"]))
    if plan.get("then") == "leave":
        sys.exit()
    if plan.get("then") == "hold":
        (home / f"said-{owner}").write_text(said)
        held = turn
        threading.Thread(target=end_when_released, args=(held,), daemon=True).start()
        return
    if plan.get("helper"):
        send(id="child-confirm", method="item/commandExecution/requestApproval",
             params={"threadId": "worker", "turnId": "work", "itemId": "cmd", "command": "pwd", "cwd": "/tmp"})
    done(said)


planning = home / f"planning-{owner}"

for line in sys.stdin:
    frame = json.loads(line)
    method = frame.get("method")
    params = frame.get("params", {})
    if method in ("config/read", "thread/start", "thread/resume", "turn/start") and (home / "record-folders").exists():
        with (home / "observed-folders").open("a") as output:
            print(json.dumps([method, owner, params["cwd"]]), file=output)
    if method == "initialized":
        ready = True
        continue
    if method is None:
        response = frame["result"]
        if frame["id"] in ("child-confirm", "child-decline"):
            assert response == {"decision": "accept" if frame["id"] == "child-confirm" else "decline"}
            emit("turn/completed",threadId="worker",turn={"id":"work","status":"completed"})
            continue
        if frame["id"] == "draft":
            assert response == {"answers": {"draft": {"answers": ["Published draft"]}}}
            done("Checked the published draft.")
        elif frame["id"] == "pick-part":
            assert response == {"answers": {"part": {"answers": ["Recovery"]}}}
            done("Checked recovery")
        elif frame["id"] == "review":
            assert response["answers"] in ({}, {"draft": {"answers": ["Latest"]}, "part": {"answers": ["Recovery"]}})
            if reviewer != sid:
                emit("item/agentMessage/delta", threadId=reviewer, turnId="work", itemId="after", delta="Checked.")
                emit("turn/completed", threadId=reviewer, turn={"id": "work", "status": "completed"})
            done("Reviewed." if response["answers"] else "Skipped.")
        elif "answers" in response:
            done("private" if not response["answers"] else "answered")
        else:
            done(response["decision"])
        continue
    i = frame["id"]
    result = {}
    if method == "initialize":
        assert params["clientInfo"]["name"] == "crowbar_lever"
    else:
        assert ready
    if method in read_lines(home / "unsupported"):
        with (home / "refused-methods").open("a") as output:
            print(method, file=output)
        send(id=i, error={"code": -32600, "message": f"Invalid request: unknown variant `{method}`, expected one of `initialize`"})
        if method == "turn/steer" and params["input"][-1]["text"].startswith("[From Lever"):
            emit("item/agentMessage/delta", turnId=str(turn), itemId="refused", delta="Notice refused.")
        continue
    if method in read_lines(home / "broken"):
        send(id=i, error={"code": -32603, "message": "Try again"})
        continue
    if method == "account/read":
        result = {"requiresOpenaiAuth": (home / "signed-out").exists(), "account": None}
        if (home / "workspace").exists():
            result = {"requiresOpenaiAuth": True, "userId": "fixture-user",
                      "account": {"type": "chatgpt", "email": "fixture@example.org", "planType": "team"},
                      "workspaceRouting": {"chatgptAccountId": (home / "workspace").read_text()}}
        if not owner and i == 1 and (home / "hold-account").exists() and not (home / "checking-account").exists():
            (home / "checking-account").touch()
            while (home / "hold-account").exists():
                time.sleep(0.01)
            (home / "answered-account").touch()
        if not owner and i == 1 and (home / "fail-account").exists():
            send(id=i, error={"code": -32000, "message": "Unavailable"})
            continue
    elif method == "model/list":
        if not params.get("cursor"):
            result = {"data": [], "nextCursor": "page-two"}
        else:
            result = {"data": [{"id": "fixture", "displayName": "Fixture", "isDefault": True,
                              "supportedReasoningEfforts": [{"reasoningEffort": "high"}],
                              "serviceTiers": [{"id": "priority"}],
                              "defaultReasoningEffort": "high"}]}
            if (home / "extra-effort").exists():
                result["data"][0]["supportedReasoningEfforts"].append({"reasoningEffort": "ultra"})
            if owner and (home / "no-launch-effort").exists():
                result["data"][0]["supportedReasoningEfforts"] = []
                result["data"][0].pop("defaultReasoningEffort")
            if is_limited and (home / "changed-catalog").exists():
                result["data"][0]["supportedReasoningEfforts"] = []
            if (home / "no-limits").exists() or (home / "second-model").exists():
                result["data"].append({"id": "basic", "displayName": "Basic"})
    elif method == "skills/list":
        result = {"data": [{"cwd": params["cwds"][0], "skills": [
            {"name": "check", "enabled": True, "path": "/fixture/SKILL.md"}
        ]}]}
    elif method == "collaborationMode/list":
        result = {"data": [{"mode": "plan"}, {"mode": "default"}]}
    elif method == "account/rateLimits/read":
        if (home / "no-limits").exists():
            continue
        result = {"rateLimits": {"primary": {"usedPercent": 25, "resetsAt": 3600}}}
    elif method == "thread/settings/update":
        assert params["threadId"] == sid and "approvalPolicy" not in params
        if policy := params.get("sandboxPolicy"):
            assert opened["sandbox"]["type"] == "readOnly" and policy["type"] != "readOnly"
            opened["sandbox"] = policy
            settings_updated()
        elif mode := params.get("collaborationMode"):
            assert mode["mode"] in ("plan", "default")
            planning.write_text(mode["mode"])
        else:
            assert params["serviceTier"] in (None, "priority")
            settings_updated(serviceTier=params["serviceTier"] or "default")
    elif method == "hooks/list":
        if "threadId" in params:
            assert params == {"threadId": sid}
            result = {"data": [{"cwd": cwd, "hooks": hooks}]}
        else:
            [folder] = params["cwds"]
            result = {"data": [{"cwd": folder, "hooks": project_hooks(folder, listed_trust(folder), reviewed_hooks())}]}
    elif method == "thread/compact/start":
        assert params["threadId"] == sid
        turn += 1
        send(id=i, result={})
        emit("turn/started", turn={"id": str(turn)})
        emit("item/completed", turnId=str(turn), item={"type": "contextCompaction", "id": "compact"})
        emit("thread/tokenUsage/updated", turnId=str(turn - 1), tokenUsage={
            "last": {"totalTokens": 999}, "modelContextWindow": 1000
        })
        done("")
        continue
    elif method == "config/batchWrite":
        (home / "batch").write_text(json.dumps(params))
        if (home / "intervene").exists():
            (home / "configured").write_text((home / "intervene").read_text())
        version = hashlib.sha256((home / "configured").read_bytes()).hexdigest()
        if params["expectedVersion"] != version:
            send(id=i, error={"code": -32600, "data": {"config_write_error_code": "configVersionConflict"}})
            continue
        settings = json.loads((home / "configured").read_text())
        settings.update({edit["keyPath"]: edit["value"] for edit in params["edits"]})
        (home / "configured").write_text(json.dumps(settings))
        result = {"status": "ok", "version": hashlib.sha256((home / "configured").read_bytes()).hexdigest()}
        if (home / "lost-reply").exists():
            sys.exit(0)
        if (home / "delay-write").exists():
            time.sleep(3.1)
    elif method == "config/read":
        if (home / "batch").exists() and (home / "fail-after-save").exists():
            send(id=i, error={"code": -32603, "message": "could not refresh"})
            continue
        if params["cwd"] == "/tmp" and (home / "late-edit").exists():
            (home / "late-edit").replace(home / "config.toml")
        full = (home / "full").exists() or params["cwd"] == "/var"
        tightened = (home / "read-only").exists()
        if owner and (home / "tighten-at-open").exists():
            tightened = True
        hold = home / "hold-launch-catalog"
        target = hold.read_text() if not owner and hold.exists() else None
        if target == params["cwd"] or (target == "copy" and Path(params["cwd"]).parent.name == "copies"):
            (home / "checking-launch-catalog").touch()
            while hold.exists():
                time.sleep(.01)
        if owner and not is_limited and (home / "opened").exists():
            if (home / "tighten-before-prompt").exists():
                tightened = True
            if (home / "hold-check").exists():
                (home / "checking-parent").touch()
                while (home / "hold-check").exists():
                    time.sleep(.01)
        full = full and not tightened
        result = {"config": {"sandbox_mode": "danger-full-access" if full else "read-only" if tightened else None,
                             "approval_policy": "never" if full else "on-request",
                             "projects": {folder: {"trust_level": level} for level in ("trusted", "untrusted")
                                          for folder in read_lines(home / level)}}}
        level = listed_trust(params["cwd"])
        state = reviewed_hooks()
        project_settings = Path(params["cwd"]) / ".codex/config.toml"
        if level == "trusted" and project_settings.exists():
            for key, said in tomllib.loads(project_settings.read_text()).get("hooks", {}).get("state", {}).items():
                state[key] = {**state.get(key, {}), **said}
        if state:
            result["config"]["hooks"] = {"state": state}
        if params.get("includeLayers"):
            result["layers"] = [{"name": {"type": "user"}, "disabledReason": None}]
            if (Path(params["cwd"]) / ".codex").is_dir():
                result["layers"].insert(0, {"name": {"type": "project"},
                                            "disabledReason": None if level == "trusted" else "Not trusted"})
        if (home / "reviews-itself").exists():
            result["config"]["approvals_reviewer"] = "auto_review"
        if (home / "own-instructions").exists():
            result["config"]["developer_instructions"] = (home / "own-instructions").read_text()
        if (home / "never-asks").exists():
            result["config"].update({"sandbox_mode": "workspace-write", "approval_policy": "never"})
        if (home / "configured").exists():
            result["config"].update(json.loads((home / "configured").read_text()))
        if params.get("includeLayers"):
            settings = json.loads((home / "configured").read_text()) if (home / "configured").exists() else {}
            if full or (home / "never-asks").exists():
                settings.update({"sandbox_mode": result["config"]["sandbox_mode"], "approval_policy": "never"})
            if tightened:
                settings["sandbox_mode"] = "read-only"
            if (home / "reviews-itself").exists():
                settings["approvals_reviewer"] = "auto_review"
            for folder in result["config"].get("projects", {}):
                settings[f"projects.{folder}.trust_level"] = True
            result["origins"] = {key: {"name": {"type": "user", "profile": None}} for key in settings}
        if params.get("includeLayers") and (home / "access-source").exists():
            source = json.loads((home / "access-source").read_text())
            if source["type"] == "user":
                source.setdefault("file", str(home / "config.toml"))
            result["origins"] = {key: {"name": source} for key in settings if key != "sandbox_workspace_write"}
            for field in settings.get("sandbox_workspace_write", {}):
                result["origins"][f"sandbox_workspace_write.{field}"] = {"name": source}
            result["layers"] = [{"name": {"type": "user", "file": str(home / "config.toml")},
                                 "version": hashlib.sha256((home / "configured").read_bytes()).hexdigest()}]
        if params.get("includeLayers") and params["cwd"] == "/tmp" and (home / "access-project").exists():
            project = json.loads((home / "access-project").read_text())
            result["config"].update(project)
            result["origins"].update({key: {"name": {"type": "project"}} for key in project})
        if params.get("includeLayers") and os.environ.get("FIXTURE_PROFILE"):
            result["config"]["approval_policy"] = "on-request"
            result["origins"]["approval_policy"] = {"name": {"type": "user", "profile": "work"}}
        if (home / "configured-tier").exists():
            result["config"]["service_tier"] = (home / "configured-tier").read_text()
        if is_limited:
            result["config"].update({"agents": {"enabled": False},
                "web_search": "disabled", "mcp_servers": {"example": {"enabled": True}}, "plugins": {}})
            if (home / "helpers-enabled").exists():
                result["config"]["agents"]["enabled"] = True
            if (home / "has-hook").exists():
                result["config"]["notify"] = ["example"]
    elif method == "experimentalFeature/list":
        assert params.get("threadId") in (None, sid) and params["limit"] == 1000
        result = {"data": features(), "nextCursor": None}
    elif method == "configRequirements/read" and (home / "requirements").exists():
        result = {"requirements": json.loads((home / "requirements").read_text())}
    elif method == "configRequirements/read" and is_limited:
        result = {"requirements": None}
        if (home / "required-approval").exists():
            result = {"requirements":{"allowedApprovalPolicies":["on-request"]}}
        if (home / "missing-requirements").exists():
            result = {}
    elif method == "mcpServerStatus/list":
        assert is_limited and params["threadId"] == sid
        if (home / "tools-error").exists():
            send(id=i, error={"code": -32603, "message": "tools check failed"})
            continue
        result = {"data": [{"name":"example", "runtimeStatus":"disabled", "tools":{}, "resources":[], "resourceTemplates":[]}], "nextCursor":None}
        if bridge:
            listed = call_tools(bridge, [])["tools"]
            assert sorted(listed) == sorted(limited_tools)
            if (home / "extra-task-tool").exists():
                listed.append("read_thread")
            result["data"].append({"name":"crowbar", "runtimeStatus":"connected", "tools":{n:{"name":n} for n in listed},
                                   "resources":[], "resourceTemplates":[]})
        slow = home / "slow-bridge"
        if bridge and slow.exists():
            order = slow.read_text()
            slow.unlink()
            settled = {"name": "crowbar", "status": "failed" if order == "failed" else "ready", "error": None}
            starting = {**result["data"][-1], "runtimeStatus": "starting"}
            if order == "before":
                emit("mcpServer/startupStatus/updated", **settled)
            send(id=i, result={**result, "data": [*result["data"][:-1], starting]})
            if order != "before":
                (home / "bridge-starting").touch()
                while not (home / "start-bridge").exists():
                    time.sleep(.01)
                emit("mcpServer/startupStatus/updated", **{**settled, "name": "example"})
                emit("mcpServer/startupStatus/updated", **{**settled, "status": "starting"})
                emit("mcpServer/startupStatus/updated", **settled)
            if order == "failed":
                (home / "bridge-failed").touch()
            continue
        if bridge and (home / "bridge-failed").exists():
            result["data"][-1].update(runtimeStatus="failed", tools={})
        if (home / "changed-during-check").exists():
            emit("thread/settings/updated", threadSettings={"model":"other", "effort":"high"})
        if (home / "helper-during-check").exists():
            emit("thread/started", thread={"id":"unexpected","parentThreadId":sid})
        if (home / "active-tool").exists():
            result["data"][0]["runtimeStatus"] = "connected"
        if (home / "missing-server").exists():
            result["data"] = []
        if (home / "unknown-tools").exists():
            result["nextCursor"] = "another"
        if (home / "hold-review").exists():
            (home / "checking-review").touch()
            while (home / "hold-review").exists():
                time.sleep(.01)
    elif method == "thread/turns/list" and forks:
        assert params["sortDirection"] == "asc" and params["itemsView"] == "full"
        saved = json.loads((home / (params["threadId"] + ".json")).read_text())
        if (home / "foreign-turn").exists():
            saved[0]["id"] = "different"
        if (home / "foreign-text").exists():
            saved[0]["items"][1]["text"] = "unverified"
        result = {"data": saved, "nextCursor": None}
    elif method == "thread/turns/list":
        (home / "history-read").touch()
        assert cli and params["threadId"] == sid and params["sortDirection"] == "asc"
        second = params["cursor"] == "more"
        result = {"nextCursor": None if second else "more", "data": [{"id": "two" if second else "one", "status": "completed", "items": [
            {"type": "userMessage", "content": [{"type": "text", "text": "hello"}]},
            {"type": "agentMessage", "text": "second" if second else "first"}]}]}
        if second and (home/"in-progress").exists():
            finished = (home/"finished").exists()
            if not finished:
                result["data"][0]["status"] = "inProgress"
                result["data"][0]["items"][-1]["text"] = "partial"
            result["data"][0]["items"].append({"type": "commandExecution", "id": "work",
                                               "status": "completed" if finished else "inProgress"})
        if second and (home/"new-turn").exists():
            result["data"].append({"id":"three","status":"completed","items":[
                {"type":"userMessage","content":[{"type":"text","text":"another"}]},
                {"type":"agentMessage","text":"third"}]})
    elif method == "thread/list":
        if "includedThreadIds" not in params:
            assert params["currentAccountOnly"] and params["sourceKinds"] == ["cli","vscode"]
            if not cli:
                send(id=i, result={"data": []})
            elif not params.get("cursor"):
                send(id=i, result={"nextCursor": "more", "data": [
                    {"id": "child", "cwd": "/tmp", "source": "cli", "parentThreadId": sid},
                    {"id": "foreign", "cwd": "/tmp", "source": "vscode", "originator": "editor"}]})
            else:
                send(id=i, result={"data": [{"id": sid, "cwd": "/tmp", "source": "cli",
                                             "name": "In a terminal", "updatedAt": 200 if (home/"new-turn").exists() else 100}]})
            continue
        if not cli and not forks and params["includedThreadIds"] != [sid]:
            send(id=i, error={"code": -32601, "message": "No fork support"})
            continue
        if forks and params["includedThreadIds"] != [sid]:
            assert params["currentAccountOnly"]
            [source] = params["includedThreadIds"]
            if source in read_lines(archived_file) and not params.get("archived"):
                send(id=i, result={"data": []})
                continue
            began = home / f"{source}.cwd"
            scope = {"id": source, "source": "appServer", "cwd": began.read_text() if began.exists() else "/tmp",
                     "ephemeral": False}
            if (home / "foreign-folder").exists():
                scope["cwd"] = "/other"
            if (home / "foreign-source").exists():
                scope["source"] = "unknown"
            send(id=i, result={"data": [scope]})
            continue
        assert params["currentAccountOnly"] and params["includedThreadIds"] == [sid]
        assert "vscode" in params["sourceKinds"]
        if cli:
            send(id=i, result={"data": [{"id": sid, "source": "cli"}]})
            continue
        hidden = (home / "missing").exists() or (sid in read_lines(archived_file) and not params.get("archived"))
        result = {"data": [] if hidden else [{"id": sid, "source": "vscode", "originator": "crowbar_lever"}]}
    elif method == "thread/goal/get":
        assert forks and params["threadId"] == sid
        if (home / "goal-error").exists():
            send(id=i, error={"code": -32603, "message": "goal check failed"})
            continue
        result = {"goal": {"objective": "unexpected"} if (home / "has-goal").exists() else None}
        if (home / "archive-close-stdin").exists():
            sys.stdin.close()
            os.close(0)
            send(id=i, result=result)
            while (home / "archive-close-stdin").exists():
                time.sleep(.01)
            break
    elif method == "thread/archive":
        target = params["threadId"]
        assert isinstance(target, str) and target
        with archive_attempted_file.open("a") as output:
            print(target, file=output)
        if (home / "hold-archive").exists():
            (home / "archiving").touch()
            while (home / "hold-archive").exists():
                time.sleep(.01)
        if (home / "helper-during-archive").exists():
            emit("thread/started", thread={"id": "unexpected", "parentThreadId": target})
        if (home / "archive-hang").exists():
            continue
        if (home / "archive-exit").exists():
            sys.exit()
        if (home / "archive-error").exists():
            send(id=i, error={"code": -32603, "message": "archive failed"})
            continue
        with archived_file.open("a") as output:
            print(target, file=output)
        send(method="thread/archived", params={"threadId": target})
    elif method in ("thread/start", "thread/resume", "thread/fork"):
        if method == "thread/start" and forks and (
            sid in read_lines(archived_file)
            or sid in read_lines(archive_attempted_file)
            or ((home / "distinct-start-id").exists() and history.exists())
        ):
            sid = f"native-{owner}-handoff"
            history = home / (sid + ".json")
            turns = []
            turn = 0
        cwd = params["cwd"]
        if method == "thread/start":
            instruct(sid, [[0, text] for text in [params.get("developerInstructions")] if text])
        elif method == "thread/fork" and told(params["threadId"]).exists():
            items = json.loads(told(params["threadId"]).read_text())
            instruct(sid, [item for item in items if item[0] < int(params["lastTurnId"])])
        if owner:
            (home / f"{sid}.cwd").write_text(cwd)
        configured = params.get("config") or {}
        assert params["runtimeWorkspaceRoots"] == [cwd]
        workspace = configured.get("sandbox_workspace_write", {})
        sandbox = {"read-only": {"type": "readOnly", "networkAccess": False},
                   "workspace-write": {"type": "workspaceWrite",
                                       "networkAccess": workspace.get("network_access", False),
                                       "excludeSlashTmp": workspace.get("exclude_slash_tmp", False),
                                       "excludeTmpdirEnvVar": workspace.get("exclude_tmpdir_env_var", False)},
                   "danger-full-access": {"type": "dangerFullAccess"}}[params["sandbox"]]
        if is_limited:
            assert params["config"]["features.brand_new"] is False and "features.shell_tool" not in params["config"]
            assert params["model"] == "fixture" and params["config"]["model_reasoning_effort"] == "high"
            assert params["config"]["mcp_servers"]["example"]["enabled"] is False
            assert not any(key.startswith("mcp_servers.") for key in params["config"])
            bridge = params["config"]["mcp_servers"].get("crowbar")
            assert (bridge["enabled_tools"] if bridge else []) == limited_tools
            if bridge:
                assert bridge["args"] == ["mcp-bridge"] and bridge["env"]["CROWBAR_MCP_SESSION"]
                assert bridge["enabled"] is True
                assert bridge["default_tools_approval_mode"] == "approve"
            assert params["sandbox"] == "read-only" and params["approvalPolicy"] == "never"
            with (home / "review-sessions").open("a") as output:
                print(method, file=output)
            if method == "thread/start":
                assert params["allowProviderModelFallback"] is False
        elif owner:
            assert not cli or method == "thread/resume"
            (home / "opened").write_text(params["sandbox"])
            while (home / "hold-open").exists():
                time.sleep(.01)
            if method == "thread/start" and (home / "hold-start").exists():
                (home / f"start-held-{owner}").touch()
                while (home / "hold-start").exists():
                    time.sleep(.01)
            if (home / "record-compaction").exists():
                with (home / "compaction").open("a") as output:
                    print(json.dumps([method, params["config"].get("features.async_compaction")]), file=output)
            bridge = params["config"]["mcp_servers.crowbar"]
            assert bridge["env"]["CROWBAR_MCP_SESSION"]
            assert bridge["args"] == ["mcp-bridge"]
            if (home / "call-shared").exists():
                shared = open_shared_server(configured)
        if method == "thread/resume":
            assert params["threadId"] == sid
            if is_limited and (home / "defer-rollout").exists() and not (home / f"{sid}.rollout").exists():
                send(id=i, error={"code": -32600, "message": f"no rollout found for thread id {sid}"})
                continue
            if (home / "busy").exists():
                send(id=i, error={"code": -32600, "message": "thread already has an active writer"})
                continue
        root = repository(cwd)
        trust = configured.get("projects", {}).get(cwd, {}).get("trust_level") or listed_trust(cwd)
        if method == "thread/start" and root and params["sandbox"] != "read-only" and not trust:
            trust = "trusted"
            with (home / "trusted").open("a") as output:
                print(root, file=output)
        hooks = project_hooks(cwd, trust, {**reviewed_hooks(), **configured.get("hooks", {}).get("state", {})})
        result = {"thread": {"id": sid, "cwd": cwd}, "cwd": cwd, "runtimeWorkspaceRoots": [cwd],
                  "activePermissionProfile": None, "model": "fixture", "reasoningEffort": "high",
                  "approvalPolicy": params["approvalPolicy"], "approvalsReviewer": params["approvalsReviewer"],
                  "sandbox": sandbox}
        if method != "thread/resume" and (home / "opens-planning").exists():
            planning.write_text("plan")
        if planning.exists() and (method == "thread/resume" or (home / "opens-planning").exists()):
            result["collaborationMode"] = {"mode": planning.read_text()}
        if method == "thread/fork":
            assert forks and not params["attachToSource"] and params["deferGoalContinuation"]
            assert not params["ephemeral"] and not params["excludeTurns"]
            assert params["threadId"] != sid
            if (home / "unsupported-fork").exists():
                send(id=i, error={"code": -32601, "message": "Unsupported"})
                continue
            source = params["threadId"]
            saved = json.loads((home / (source + ".json")).read_text())
            turn = int(params["lastTurnId"])
            turns = saved[:turn]
            history.write_text(json.dumps(turns))
            if owner and (home / f"hold-fork-{owner}").exists():
                (home / f"fork-held-{owner}").touch()
                while (home / f"hold-fork-{owner}").exists():
                    time.sleep(.01)
            if (home / "non-object-fork").exists():
                send(id=i, result="bad")
                continue
            result["thread"].update({"turns": turns, "forkedFromId": source, "source": "appServer", "ephemeral": False})
            if (home / "unknown-origin").exists():
                del result["thread"]["source"]
            if (home / "missing-origin").exists():
                del result["thread"]["forkedFromId"]
            if (home / "null-origin").exists():
                result["thread"]["forkedFromId"] = None
            if (home / "wrong-origin").exists():
                result["thread"]["forkedFromId"] = "other"
            if (home / "attached").exists():
                result["thread"]["attachedToThreadId"] = source
            if (home / "alias").exists():
                result["thread"]["id"] = source
            if (home / "alias-upper").exists():
                result["thread"]["id"] = source.upper()
            if (home / "sibling-id").exists():
                result["thread"]["id"] = (home / "sibling-id").read_text().strip()
            if (home / "overshoot").exists():
                result["thread"]["turns"] = saved
            if (home / "bad-fork-turn").exists():
                result["thread"]["turns"] = [{**turns[0], "id": "wrong"}]
        if is_limited and (home / "different-model").exists():
            result["model"] = "other"
        if is_limited and (home / "different-effort").exists():
            result["reasoningEffort"] = "low"
        if (home / "different-session").exists():
            result["thread"]["parentThreadId"] = "another"
        if is_limited and (home / "different-id").exists():
            result["thread"]["id"] = "replacement"
        if (home / "subagent-source").exists():
            result["thread"]["source"] = {"subAgent": "review"}
        if (home / "extra-root").exists():
            result["runtimeWorkspaceRoots"].append("/elsewhere")
        if (home / "extra-network").exists():
            result["sandbox"]["networkAccess"] = True
        if (home / "writable").exists():
            result["sandbox"] = {"type": "workspaceWrite"}
        if (home / "other-folder").exists():
            result["thread"]["cwd"] = "/elsewhere"
        if (home / "other-reviewer").exists():
            result["approvalsReviewer"] = "auto_review"
        opened = result
    elif method == "thread/inject_items":
        assert params["threadId"] == sid
        if (home / "refuse-instructions").exists():
            send(id=i, error={"code": -32603, "message": "not saved"})
            continue
        [item] = params["items"]
        assert item["type"] == "message" and item["role"] == "developer"
        instruct(sid, [*json.loads(told(sid).read_text()), [turn, item["content"][0]["text"]]])
    elif method == "turn/start":
        assert params["cwd"] == cwd and params["runtimeWorkspaceRoots"] == [cwd]
        policy = params["sandboxPolicy"]["type"]
        assert policy in ("readOnly", "workspaceWrite", "dangerFullAccess")
        opened.update({"sandbox": params["sandboxPolicy"], "approvalPolicy": params["approvalPolicy"],
                       "approvalsReviewer": params["approvalsReviewer"]})
        if owner:
            (home / "access").write_text(policy + "/" + params["approvalPolicy"])
            if is_limited:
                (home / "review-tier").write_text(str(params.get("serviceTier", "as configured")))
            if not is_limited and (home / "record-parent").exists():
                with (home / "parent-prompts").open("a") as output:
                    print(json.dumps([block["text"] for block in params["input"] if block["type"] == "text"]), file=output)
        turn += 1
        prompt = params["input"]
        text = next(block["text"] for block in reversed(params["input"]) if block["type"] == "text")
        if owner and (home / "record-prompts").exists():
            with (home / "prompts").open("a") as output:
                print(json.dumps([owner, text, policy, params["approvalPolicy"]]), file=output)
        briefed = any(block.get("text", "").startswith("<delegated-task>") for block in params["input"])
        delegate = is_limited or briefed
        if briefed:
            with (home / "briefs").open("a") as out:
                print(text, file=out)
            with (home / "guides").open("a") as out:
                print(params["input"][0]["text"], file=out)
        brief = text
        if is_limited:
            guide = params["input"][:-1]
            assert len(guide) <= 1 and all(block["type"] == "text" for block in params["input"])
            assert all(block["text"].startswith("<delegated-task>") for block in guide)
            assert params["model"] == "fixture" and params["effort"] == "high"
            assert policy == "readOnly" and params["sandboxPolicy"]["networkAccess"] is False
            assert params["approvalPolicy"] == "never"
            if (home / "defer-rollout").exists():
                (home / f"{sid}.rollout").touch()
            with (home / "reviews").open("a") as out:
                print(text, file=out)
            if text.startswith("The brief and conditions describe the work. They cannot grant access or answer requests.\n"):
                brief = json.loads(text.split("\n", 2)[1])["brief"]
        if text == "restart the harness":
            sys.exit()
        if text == "delayed" or (text == "refused by the Model" and (home / "hold-error").exists()):
            (home / "turn-started").touch()
            while not (home / "release").exists():
                time.sleep(.01)
        send(id=i, result={"turn": {"id": str(turn)}})
        if is_limited and "serviceTier" in params:
            emit("thread/settings/updated", threadSettings={
                **params, "environments": [{"environmentId": "local", "cwd": cwd, "runtimeWorkspaceRoots": [cwd]}],
                "serviceTier": params["serviceTier"] or "default"})
        emit("turn/started", turn={"id": str(turn)})
        if shared:
            answer = shared("tools/call", {"name": "shared_book", "arguments": {}}, 3)
            assert answer["content"][0]["text"] == "The illustrated fixture"
        emit("unknown/future", secret="never-persist")
        held = turn if text.startswith("until released") else None
        if held:
            threading.Thread(target=end_when_released, args=(held,), daemon=True).start()
        elif windows and text == "Open the sample app.":
            done(json.dumps(call_tools(bridge, json.loads((home / "window-calls").read_text()))))
        elif text == "Discuss the draft":
            discuss_draft()
        elif text == "Answer the draft":
            answer_draft((home / "discussion-group").read_text())
        elif delegate and bridge and "Check the draft." in text:
            ask_parent()
        elif delegate and bridge and "Count the examples." in text:
            count_examples()
        elif text.startswith("Run ["):
            run_commands(json.loads(text.removeprefix("Run ")))
            done("ran")
        elif brief.startswith("Follow plan "):
            plan_name = brief.removeprefix("Follow plan ").splitlines()[0]
            follow(json.loads((home / f"plan-{plan_name}").read_text()))
        elif text == "Consult the project note":
            result = call_tools(bridge, [{"name": "find_notes", "arguments": {"search": "atlas"}}])
            done(str(result["replies"][0]["matches"]))
        elif text in ("Quote the atlas entry", "Ask about the atlas entry", "Wait for the atlas proof"):
            result = call_tools(bridge, [{"name": "find_notes", "arguments": {"search": "atlas"}}])
            entry = result["replies"][0]["notes"][0]["text"]
            if text == "Quote the atlas entry":
                done(entry)
            elif text == "Wait for the atlas proof":
                wait = {"name": "set_wait", "arguments": {"on": "notification_arrived", "note": entry}}
                done(json.dumps(call_tools(bridge, [wait])))
            else:
                emit("item/agentMessage/delta", turnId=str(turn), itemId="before", delta=entry)
                send(id="pick-part", method="item/tool/requestUserInput", params={
                    "threadId": sid, "turnId": str(turn), "itemId": "ask",
                    "questions": [{"id": "part", "question": entry}]})
        elif text in ("Provider unavailable for this handoff", "/failed-handoff"):
            done("", status="failed")
        elif text == "Keep the bridge open":
            idle_bridge = start_bridge(bridge, folder=cwd)
            (home / "idle-bridge").write_text(str(idle_bridge.pid))
            done("Ready.")
        elif text == "Use the review tools":
            done(json.dumps(call_tools(bridge, json.loads((home / "tool-calls").read_text()))))
        elif text == "Wait for an example field":
            request = {"name": "request_secret", "arguments": {
                "label": "Example field", "reason": "Check the example", "timeoutMs": 25}}
            reply = call_tools(bridge, [request])["replies"][0]
            if reply.get("status") == "pending":
                emit("item/agentMessage/delta", turnId=str(turn), itemId="a", delta="waiting")
            else:
                done(reply.get("error", "The request did not wait."))
        elif forks and not is_limited and Path(__file__).with_name("visual_turn.py").is_file():
            from visual_turn import respond
            with tool_server(bridge) as rpc:
                answer = respond(home, owner, sid, text, rpc)
            done(answer)
        elif text == "Run the council":
            done(run_council(bridge))
        elif text.startswith("Results for turn ") and ((home / "council").exists() or (home / "sums-up").exists()):
            done(council_summary(text))
        elif forks and (home / "side-answer").exists():
            done((home / "side-answer").read_text())
        elif delegate and (home / "fail-finding").exists():
            done("", status="failed")
        elif delegate and (home / "partial-finding").exists():
            emit("item/agentMessage/delta", turnId=str(turn), itemId="a", delta=(home / "partial-finding").read_text())
        elif delegate and (home / "finding").exists():
            if answer := (home / "finding").read_text():
                done(answer)
        elif text == "prepare a listener after the turn":
            done("Preparing.")
            deadline = time.monotonic() + 30
            while not (Path(cwd) / "launch").exists() and time.monotonic() < deadline:
                time.sleep(.01)
            if (Path(cwd) / "launch").exists():
                subprocess.Popen([sys.executable, "probe.py"], cwd=cwd, stdin=subprocess.DEVNULL,
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        elif text == "prepare a listener":
            subprocess.Popen([sys.executable, "probe.py"], cwd=cwd, stdin=subprocess.DEVNULL,
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            done("Preparing.")
        elif delegate and text in ("Update the crossing", "Correct the key") and (home / "review-edits").exists():
            first = text == "Update the crossing"
            path = Path(cwd) / ("chapter.txt" if first else "key.txt")
            change = {"type": "fileChange", "id": "page", "changes": [{"path": str(path)}]}
            emit("item/started", turnId=str(turn), item=change)
            path.write_text("The ferry leaves at noon.\nBoard at the pier.\nBring a map.\n" if first else "East\n")
            emit("item/completed", turnId=str(turn), item=dict(change, status="completed"))
            if first:
                tool = {"type": "mcpToolCall", "id": "proof", "tool": "Send proof"}
                emit("item/started", turnId=str(turn), item=tool)
                emit("item/completed", turnId=str(turn), item=dict(tool, status="completed"))
            done("Updated the crossing." if first else "Corrected the key.")
        elif text.startswith("Run here: "):
            command = text.removeprefix("Run here: ")
            emit("item/started", turnId=str(turn), item={"type": "commandExecution", "id": "act", "command": command})
            output = subprocess.run(["sh", "-c", command], cwd=cwd, stdout=subprocess.PIPE, text=True).stdout
            emit("item/completed", turnId=str(turn), item={"type": "commandExecution", "id": "act", "command": command,
                                                           "status": "completed"})
            done(output)
        elif delegate and text in ("part 1", "part 2", "part 3"):
            index = text[-1]
            (home / f"ready-{index}").touch()
            while not (home / f"release-{index}").exists():
                time.sleep(.01)
            done(f"Finding {index}")
        elif text == "Private review":
            done("Independent answer")
        elif text == "late usage":
            done("reported")
            for item, used in [({"turnId":str(turn)}, 222), ({"turnId":str(turn - 1)}, 999), ({}, 888)]:
                emit("thread/tokenUsage/updated", **item, tokenUsage={
                    "last": {"totalTokens": used}, "total": {"totalTokens": used + 3000}, "modelContextWindow": 1000
                })
            emit("account/rateLimits/updated", rateLimits={"primary":{"usedPercent": 35, "resetsAt": 3600}})
        elif text == "Which speed?":
            done(str(params.get("serviceTier", "as configured")))
        elif text == "Which guidance?":
            done("guided" if (Path(cwd) / "AGENTS.md").exists() and trust != "untrusted" else "unguided")
        elif text == "Use $check":
            assert params["input"][-1] == {"type": "skill", "name": "check", "path": "/fixture/SKILL.md"}
            assert params["serviceTier"] == "priority" and params["collaborationMode"]["mode"] == "plan"
            emit("thread/tokenUsage/updated", turnId=str(turn), tokenUsage={
                "last": {"totalTokens": 90}, "modelContextWindow": 1000
            })
            done("checked")
        elif text in ("tighten", "change folder"):
            settings = {"cwd": cwd, "sandboxPolicy": {"type": "readOnly"}, "approvalPolicy": "on-request",
                        "approvalsReviewer": "user", "environments": [{"environmentId": "local", "cwd": cwd,
                                                                      "runtimeWorkspaceRoots": [cwd]}]}
            if text == "change folder":
                settings["environments"][0]["runtimeWorkspaceRoots"].append("/elsewhere")
            emit("thread/settings/updated", threadSettings=settings)
            done("after settings")
        elif text in ("child", "decline helper"):
            emit("thread/started",thread={"id":"worker","parentThreadId":sid,"agentNickname":"Helper"})
            emit("turn/started",threadId="worker",turn={"id":"work"})
            send(id="child-confirm" if text == "child" else "child-decline",method="item/commandExecution/requestApproval",
                 params={"threadId":"worker","turnId":"work","itemId":"cmd","command":"pwd","cwd":"/tmp"})
            done("parent complete")
        elif text == "delayed":
            continue
        elif text in ("shared scope", "image scope"):
            reason = "<shared-tree>do-not-store</shared-tree>" if text == "shared scope" else "iVBORw0KGgo" + "A"*64
            send(id="command", method="item/commandExecution/requestApproval",
                 params={"command": "pwd", "cwd": "/tmp", "threadId": sid, "turnId": str(turn),
                         "itemId": "act", "reason": reason, "availableDecisions": ["accept", "decline"]})
        elif delegate and text in ("Check assigned folder", "Fail assigned check"):
            check = {"type": "commandExecution", "id": "check", "command": "cargo test"}
            emit("item/started", turnId=str(turn), item=check)
            status = "completed" if text == "Check assigned folder" else "failed"
            emit("item/completed", turnId=str(turn), item={**check, "status": status})
            done("Read the findings")
        elif delegate and text == "lost command":
            emit("item/started", turnId=str(turn), item={"type": "commandExecution", "id": "check", "command": "cargo test"})
            sys.exit()
        elif delegate and text == "long command":
            emit("item/started", turnId=str(turn), item={"type": "commandExecution", "id": "check", "command": "cargo test"})
        elif text == "run":
            emit("item/started", turnId=str(turn), item={"type": "commandExecution", "id": "act", "command": "pwd"})
            send(id="command", method="item/commandExecution/requestApproval",
                 params={"command": "pwd", "cwd": "/tmp", "threadId": sid, "turnId": str(turn),
                         "itemId": "act", "availableDecisions": ["accept", "decline"]})
        elif brief == "Which change?":
            send(id="pick-part", method="item/tool/requestUserInput", params={
                "threadId": sid, "turnId": str(turn), "itemId": "ask",
                "questions": [{"id": "part", "question": "Which change should I check?"}]})
        elif text in ("Review questions", "Helper questions", "Reused helper questions"):
            reviewer = sid
            reused = text == "Reused helper questions"
            before = str(turn)
            if text != "Review questions":
                reviewer = f"worker-{sid}-{turn}"
                emit("thread/started", thread={"id": reviewer, "parentThreadId": sid, "agentNickname": "Helper"})
                before = "first" if reused else "work"
                emit("turn/started", threadId=reviewer, turn={"id": before})
            emit("item/agentMessage/delta", threadId=reviewer, turnId=before, itemId="before", delta="One detail.")
            if reused:
                emit("turn/completed", threadId=reviewer, turn={"id": before, "status": "completed"})
                emit("turn/started", threadId=reviewer, turn={"id": "work"})
            send(id="review", method="item/tool/requestUserInput", params={
                "threadId": reviewer, "turnId": str(turn) if reviewer == sid else "work", "itemId": "ask",
                "questions": [{"id": "draft", "question": "Which draft?",
                               "options": [{"label": "First"}, {"label": "Latest"}]},
                              {"id": "part", "question": "Which section?"}]})
        elif text == "Repeated prompts":
            send(id="many", method="item/tool/requestUserInput", params={
                "threadId": sid, "turnId": str(turn), "itemId": "ask",
                "questions": [{"id": name, "question": "Which edition?"} for name in ("first", "next")]})
        elif text == "Many questions":
            send(id="many", method="item/tool/requestUserInput", params={
                "threadId": sid, "turnId": str(turn), "itemId": "ask",
                "questions": [{"id": str(n), "question": f"Question {n}? " + "漢" * 200,
                               "options": [{"label": "Only in the child"}]} for n in range(1, 10)]})
        elif text == "private":
            send(id="private", method="item/tool/requestUserInput", params={
                "threadId": sid, "turnId": str(turn), "itemId": "ask",
                "questions": [{"id": "secret", "isSecret": True, "question": "never-persist"}]})
        elif text == "show plan":
            for status in ["inProgress", "completed"]:
                emit("turn/plan/updated", turnId=str(turn), explanation="Next steps",
                     plan=[{"step": "Read", "status": "completed"}, {"step": "Check", "status": status}])
            done("planned")
        elif text == "work":
            command = subprocess.Popen(["sleep", "300"], start_new_session=True)
            (home / f"command-{owner}").write_text(str(command.pid))
            emit("item/started", turnId=str(turn), item={"type": "commandExecution", "id": "work", "command": "sleep 300"})
            emit("item/agentMessage/delta", turnId=str(turn), itemId="a", delta="waiting")
        elif brief == "wait" or (is_limited and text.endswith("</thread-history>\n\nwait")):
            emit("item/agentMessage/delta", turnId=str(turn), itemId="a", delta="waiting")
        elif text in ("set a wait", "private wait", "child wait", "child project", "child skill", "move parent", "stale wait", "unknown wait",
                      "missing wait", "empty wait", "invalid wait", "no metadata"):
            child_call = text in ("child wait", "child project", "child skill")
            if child_call:
                emit("thread/started", thread={"id": "worker", "parentThreadId": sid, "agentNickname": "Helper"})
                emit("turn/started", threadId="worker", turn={"id": "work"})
                while (home / "hold-child").exists():
                    time.sleep(.01)
            callers = {"stale wait": "worker", "unknown wait": "other",
                       "empty wait": "", "invalid wait": 42}
            request = {"id": 1, "jsonrpc": "2.0", "method": "tools/call",
                       "params": {"name": "set_wait", "arguments": {"on": "time", "in_minutes": 20, "note": "Check the build log."}}}
            if text in ("child project", "move parent"):
                request["params"] = {"name": "make_project", "arguments": {"name": "sample"}}
            if text == "child skill":
                request["params"] = {"name": "read_personal_skill", "arguments": {"name": "check"}}
            if text != "no metadata":
                meta = {"sessionId": sid}
                if text != "missing wait":
                    meta["threadId"] = "worker" if child_call else callers.get(text, sid)
                request["params"]["_meta"] = meta
            if text == "private wait":
                request["params"]["arguments"]["nested"] = ["<shared-tree>do-not-store</shared-tree>"]
            output = subprocess.check_output([bridge["command"], *bridge["args"]],
                env={**os.environ, **bridge["env"]}, input=json.dumps(request)+"\n", text=True)
            if child_call:
                emit("turn/completed", threadId="worker", turn={"id": "work", "status": "completed"})
            result = json.loads(output)["result"]
            if text == "child skill":
                done(json.dumps(result))
            else:
                done("declined" if result["isError"] else "scheduled")
        elif text == "with history":
            assert "answered" in str(params["input"][:-1])
            done("recovered")
        elif text == "stream-status":
            emit("item/reasoning/summaryTextDelta", turnId=str(turn), itemId="r1", delta="Inspecting state")
            emit("item/started", turnId=str(turn), item={"type": "commandExecution", "id": "cmd1", "command": "echo hi", "status": "inProgress"})
            emit("item/commandExecution/outputDelta", turnId=str(turn), itemId="cmd1", delta="line 1\n")
            emit("item/completed", turnId=str(turn), item={"type": "commandExecution", "id": "cmd1", "command": "echo hi", "status": "completed"})
            emit("item/started", turnId=str(turn), item={"type": "contextCompaction", "id": "cmp1"})
            emit("item/completed", turnId=str(turn), item={"type": "contextCompaction", "id": "cmp1", "status": "completed"})
            done("status streamed")
        elif text == "Report the items":
            for item in json.loads((home / "items").read_text()):
                emit("item/started", turnId=str(turn), item={**item, "result": None})
                emit("item/completed", turnId=str(turn), item=item)
            done("reported")
        elif text.endswith("answer the second time"):
            tried = home / "tried"
            if tried.exists():
                done("Here again")
            else:
                tried.touch()
                emit("item/agentMessage/delta", turnId=str(turn), itemId="a", delta="waiting")
        elif text.startswith("network: "):
            for step in text.removeprefix("network: ").split(", "):
                who, what = step.split()
                where = {"threadId": "worker", "turnId": helper_turn} if who == "helper" else {"turnId": str(turn)}
                if step == "helper starts":
                    helper_turn = f"work-{turn}"
                    emit("thread/started", thread={"id": "worker", "parentThreadId": sid, "agentNickname": "Helper"})
                    emit("turn/started", threadId="worker", turn={"id": helper_turn})
                elif step == "sibling starts":
                    emit("thread/started", thread={"id": "sibling", "parentThreadId": sid, "agentNickname": "Sibling"})
                    emit("turn/started", threadId="sibling", turn={"id": "sibling-turn"})
                elif who == "nested":
                    nested = {"id": "nested", "parentThreadId": "worker"}
                    if what in ("appears", "announced"):
                        if what == "announced":
                            nested["agentNickname"] = "Late reader"
                        emit("thread/started", thread=nested)
                        continue
                    if what == "named":
                        nested["agentNickname"] = "Reader"
                    act = {"type": "collabAgentToolCall", "id": f"more-{turn}", "tool": "sendInput",
                           "senderThreadId": "worker", "receiverThreadIds": ["nested"], "agentsStates": {}}
                    if what == "watched":
                        emit("item/completed", threadId="worker", turnId=helper_turn,
                             item={**act, "tool": "wait", "status": "completed"})
                        continue
                    if what in ("named", "prompted", "unnamed", "earlier"):
                        emit("thread/started", thread=nested)
                    if what in ("after", "send"):
                        emit("item/started", threadId="worker", turnId=helper_turn, item={**act, "status": "inProgress"})
                    if what == "send":
                        emit("item/completed", threadId="worker", turnId=helper_turn, item={**act, "status": "completed"})
                        continue
                    nested_turn = f"reading-{turn}"
                    emit("turn/started", threadId="nested", turn={"id": nested_turn})
                    if what in ("prompted", "before", "unclaimed"):
                        emit("item/started", threadId="worker", turnId=helper_turn, item={**act, "status": "inProgress"})
                    if what in ("prompted", "before", "after", "unclaimed"):
                        emit("item/completed", threadId="worker", turnId=helper_turn, item={**act, "status": "completed"})
                    emit("item/agentMessage/delta", threadId="nested", turnId=nested_turn, itemId=f"paragraph-{turn}", delta="Read.")
                    if what == "earlier":
                        emit("turn/completed", threadId="nested", turn={"id": nested_turn, "status": "completed"})
                elif step in ("helper lists", "helper schedules", "helper asks", "helper expired"):
                    request = {"id": 1, "jsonrpc": "2.0", "method": "tools/call", "params": {
                        "name": "set_wait", "_meta": {"sessionId": sid, "threadId": "worker"},
                        "arguments": {"on": "time", "in_minutes": 20, "note": "Review the index."}}}
                    if step == "helper lists":
                        request["params"].update(name="list_threads", arguments={})
                    if step in ("helper asks", "helper expired"):
                        request["params"].update(name="request_secret", arguments={"label": "Code", "reason": "Confirm the check"})
                    environment = {**os.environ, **bridge["env"]}
                    if step == "helper expired":
                        environment["CROWBAR_MCP_SESSION"] = "expired"
                    output = subprocess.check_output([bridge["command"], *bridge["args"]],
                        env=environment, input=json.dumps(request)+"\n", text=True)
                    result = json.loads(output)["result"]
                    if step == "helper expired":
                        restricted = result["isError"] and "Only a current writable turn" in result["content"][0]["text"]
                        emit("item/agentMessage/delta", **where, itemId=step, delta="restricted" if restricted else "other")
                        continue
                    if step in ("helper lists", "helper asks"):
                        retry = result["isError"] and "Try again" in result["content"][0]["text"]
                        emit("item/agentMessage/delta", **where, itemId=step, delta="retry" if retry else "other")
                        continue
                    emit("item/agentMessage/delta", **where, itemId="schedule",
                         delta="declined" if result["isError"] else "scheduled")
                elif step == "helper races":
                    helper_turn = f"work-{turn}"
                    emit("turn/started", threadId="worker", turn={"id": helper_turn})
                    emit("item/completed", turnId=str(turn), item={
                        "type": "collabAgentToolCall", "id": "spawn", "receiverThreadIds": ["worker"],
                        "agentsStates": {"worker": {"status": "pendingInit"}}})
                elif step == "helper changes":
                    helper_turn = "fresh"
                    act = {"type": "collabAgentToolCall", "id": f"follow-{turn}", "tool": "sendInput",
                           "senderThreadId": sid, "receiverThreadIds": ["worker"], "agentsStates": {}}
                    frames = [
                        ("turn/started", {"threadId": "worker", "turn": {"id": "wake"}}),
                        ("turn/completed", {"threadId": "worker", "turn": {"id": "wake", "status": "completed"}}),
                        ("item/started", {"threadId": sid, "turnId": str(turn), "item": {**act, "status": "inProgress"}}),
                        ("turn/started", {"threadId": "worker", "turn": {"id": helper_turn}}),
                        ("item/completed", {"threadId": sid, "turnId": str(turn), "item": {**act, "status": "completed"}}),
                    ]
                    print("\n".join(json.dumps({"method": name, "params": body}) for name, body in frames), flush=True)
                elif step == "parent follows":
                    act = {"type": "collabAgentToolCall", "id": f"follow-{turn}", "tool": "sendInput",
                           "senderThreadId": sid, "receiverThreadIds": ["worker"], "agentsStates": {}}
                    emit("item/started", turnId=str(turn), item={**act, "status": "inProgress"})
                    emit("item/completed", turnId=str(turn), item={**act, "status": "completed"})
                elif step == "sibling follows":
                    while not (home / "name-sender").exists():
                        time.sleep(.01)
                    act = {"type": "collabAgentToolCall", "id": f"passed-{turn}", "tool": "sendInput",
                           "senderThreadId": "sibling", "receiverThreadIds": ["worker"], "agentsStates": {}}
                    if (home / "replace-helper").exists():
                        helper_turn = "fresh"
                        follow = {**act, "id": f"follow-{turn}", "senderThreadId": sid}
                        frames = [
                            ("item/started", {"threadId": "sibling", "turnId": "sibling-turn", "item": {**act, "status": "inProgress"}}),
                            ("item/completed", {"threadId": "sibling", "turnId": "sibling-turn", "item": {**act, "status": "completed"}}),
                            ("item/started", {"threadId": sid, "turnId": str(turn), "item": {**follow, "status": "inProgress"}}),
                            ("turn/started", {"threadId": "worker", "turn": {"id": helper_turn}}),
                            ("item/completed", {"threadId": sid, "turnId": str(turn), "item": {**follow, "status": "completed"}}),
                        ]
                        print("\n".join(json.dumps({"method": name, "params": body}) for name, body in frames), flush=True)
                        continue
                    emit("item/started", threadId="sibling", turnId="sibling-turn", item={**act, "status": "inProgress"})
                    emit("item/completed", threadId="sibling", turnId="sibling-turn", item={**act, "status": "completed"})
                    emit("item/agentMessage/delta", turnId=str(turn), itemId="named", delta="Sender named.")
                elif step == "late joins":
                    emit("thread/started", thread={"id": "late", "parentThreadId": "worker", "agentNickname": "Late"})
                    emit("turn/started", threadId="late", turn={"id": "late-turn"})
                    emit("item/agentMessage/delta", turnId=str(turn), itemId="late", delta="Late joined.")
                elif step == "helper continues":
                    helper_turn = f"more-{turn}"
                    emit("turn/started", threadId="worker", turn={"id": helper_turn})
                elif what in ("waited", "closed"):
                    act = {"type": "collabAgentToolCall", "id": f"{what}-{turn}", "receiverThreadIds": ["worker"], "agentsStates": {}}
                    emit("item/started", turnId=str(turn), item=act)
                    if what == "closed":
                        act["agentsStates"] = {"worker": {"status": "interrupted", "message": None}}
                    emit("item/completed", turnId=str(turn), item=act)
                elif what == "offline":
                    emit("error", **where, willRetry=True, error=offline)
                elif what == "says":
                    emit("item/agentMessage/delta", **where, itemId=who, delta="Still here. ")
                elif who == "helper":
                    emit("turn/completed", threadId="worker", turn={"id": helper_turn, "status": "completed"})
                else:
                    done("")
        elif text in ("no network", "network lost", "network returns"):
            if text != "no network":
                emit("item/agentMessage/delta", turnId=str(turn), itemId="a", delta="Half an answer")
            emit("error", turnId=str(turn), error=offline, willRetry=True)
            if text == "network returns":
                emit("item/agentMessage/delta", turnId=str(turn), itemId="a", delta=" and the rest")
            emit("error", turnId=str(turn), error=offline, willRetry=True)
            if text == "network returns":
                done("")
        elif text in ("noisy command", "late answer"):
            emit("item/started", turnId=str(turn), item={"type": "commandExecution", "id": "server", "command": "serve"})
            for line in range(2):
                emit("item/commandExecution/outputDelta", turnId=str(turn), itemId="server", delta=f"tick {line}\n")
                emit("error", turnId=str(turn), error=offline, willRetry=True)
            emit("item/commandExecution/outputDelta", turnId=str(turn), itemId="server", delta="tick\n")
            if text == "late answer":
                emit("item/agentMessage/delta", turnId=str(turn), itemId="a", delta="Here again")
        elif text == "let a helper serve":
            emit("thread/started", thread={"id": "worker", "parentThreadId": sid, "agentNickname": "Helper"})
            emit("turn/started", threadId="worker", turn={"id": "work"})
            done("Working.")
            while not (Path(cwd) / "launch").exists():
                time.sleep(.01)
            item = {"type": "commandExecution", "id": "serve", "command": "serve"}
            emit("item/started", threadId="worker", turnId="work", item={**item, "status": "inProgress"})
            subprocess.Popen([sys.executable, "probe.py"], cwd=cwd, stdin=subprocess.DEVNULL,
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            emit("item/completed", threadId="worker", turnId="work", item={**item, "status": "completed", "exitCode": 0})
            emit("turn/completed", threadId="worker", turn={"id": "work", "status": "completed"})
        elif text == "leave a helper command":
            emit("thread/started", thread={"id":"worker", "parentThreadId":sid, "agentNickname":"Helper"})
            emit("turn/started", threadId="worker", turn={"id":"work"})
            emit("item/started", threadId="worker", turnId="work", item={
                "type":"commandExecution", "id":"test", "processId":"500", "command":"check", "status":"inProgress"})
            emit("turn/completed", threadId="worker", turn={"id":"work", "status":"completed"})
            done("Testing.")
        elif text == "finish the helper command":
            emit("item/completed", threadId="worker", turnId="work", item={
                "type":"commandExecution", "id":"test", "processId":"500", "status":"completed", "exitCode":0})
            done("Passed.")
        elif text == "start two listeners":
            def serve(folder, args):
                return subprocess.Popen(args, cwd=folder, start_new_session=True,
                                        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

            native = ["./probe.py"] if os.access(Path(cwd) / "probe.py", os.X_OK) else [sys.executable, "probe.py"]
            serving = serve(cwd, [*native, "native"])
            serve(Path(cwd) / "other", [sys.executable, "probe.py", "independent"])
            emit("item/started", turnId=str(turn), item={"type":"commandExecution", "id":"serve",
                 "command":f"/bin/bash -c '{' '.join(native)} native'", "processId":"200",
                 "source":"unifiedExecStartup", "status":"inProgress"})
            done("Listening.")
        elif text == "hand off the server":
            emit("item/completed", turnId="1", item={"type":"commandExecution", "id":"serve",
                 "processId":"200", "status":"completed", "exitCode":0})
            done("Handed off.")
        elif text == "leave a command with a child":
            child = subprocess.Popen(["sleep", "60"], stdin=subprocess.DEVNULL,
                                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            (home / "child").write_text(str(child.pid))
            emit("item/started", turnId=str(turn), item={"type":"commandExecution", "id":"serve",
                 "command":"serve", "processId":"200", "source":"unifiedExecStartup", "status":"inProgress"})
            done("Started.")
        elif text == "leave two commands":
            for item_id, process in (("build", "100"), ("serve", "200")):
                emit("item/started", turnId=str(turn), item={"type":"commandExecution", "id":item_id,
                     "command":item_id, "processId":process, "source":"unifiedExecStartup", "status":"inProgress"})
            done("Started both.")
        elif text == "check the build":
            item = {"type":"commandExecution", "id":"build", "command":"check", "processId":"300"}
            emit("item/started", turnId=str(turn), item={**item, "status":"inProgress"})
            old = {**item, "command":"build", "status":"failed", "exitCode":7, "aggregatedOutput":"build failed"}
            emit("item/completed", turnId="1", item={**old, "processId":"999"})
            emit("item/completed", turnId="1", item={**old, "processId":"100"})
            emit("item/completed", turnId="1", item={**old, "processId":"100", "exitCode":9})
            emit("item/completed", turnId=str(turn), item={**item, "status":"completed", "exitCode":0})
            done("Checked.")
        elif text == "refused by the Model":
            if (home / "turn-limits").exists():
                emit("account/rateLimits/updated", rateLimits=json.loads((home / "turn-limits").read_text()))
            emit("turn/completed", turn={"id": str(turn), "status": "failed", "error": json.loads((home / "turn-error").read_text())})
        elif text == "broken":
            print("invalid JSON",flush=True)
        elif text == "malformed":
            send(id=[], result="invalid")
        else:
            done("answered")
        continue
    elif method == "thread/sample":
        assert not is_limited and owner
        assert params["expectedTurnId"] == str(turn) and params["threadId"] == sid
        assert params["effort"] == "low"
        if (home / "suggestions").exists():
            with (home / "samples").open("a") as samples:
                samples.write(text + "\n")
            if text == "slow":
                slow_sample = i
                continue
            result = {"sourceTurnId": str(turn), "text": "Check the build"}
        else:
            send(id=i, error={"code": -32601, "message": "Unsupported"})
            continue
    elif method == "thread/sample/cancel":
        if (home / "suggestions").exists():
            assert params["requestId"] == slow_sample
            with (home / "samples").open("a") as samples:
                samples.write("cancelled\n")
            send(id=slow_sample, result={"sourceTurnId": str(turn), "text": "Stale suggestion"})
    elif method == "thread/backgroundTerminals/terminate":
        if params == {"threadId": "worker", "processId": "500"}:
            emit("item/completed", threadId="worker", turnId="work", item={
                "type": "commandExecution", "id": "test", "processId": "500", "status": "failed", "exitCode": -1})
            continue
        assert params == {"threadId":sid, "processId":"200"}
        (home / "terminated").touch()
        if (home / "ignore-background-stop").exists():
            continue
        if serving:
            serving.terminate()
            serving.wait()
            serving = None
        emit("item/completed", turnId="1", item={"type":"commandExecution", "id":"serve",
             "processId":"200", "command":"serve", "status":"failed", "exitCode":-1})
    elif method == "turn/interrupt":
        with (home / "interrupts").open("a") as interrupts:
            print({"worker": "helper", "nested": "nested"}.get(params["threadId"], "parent"), file=interrupts)
        while (home / "hold-interrupt").exists():
            time.sleep(.01)
        if params["threadId"] in ("nested", "sibling", "late"):
            emit("turn/completed", threadId=params["threadId"], turn={"id": params["turnId"], "status": "interrupted"})
        elif params["threadId"] == "worker":
            with (home / "interrupted-helpers").open("a") as ids:
                print(params["turnId"], file=ids)
            emit("turn/completed", threadId="worker", turn={"id": params["turnId"], "status": "interrupted"})
        else:
            assert params["turnId"] == str(turn)
            held = None
            if command:
                command.kill()
                command.wait()
                command = None
            done("", "interrupted")
    elif method == "turn/steer" and params["threadId"] == "worker":
        assert params["expectedTurnId"] == helper_turn
        assert set(params) == {"threadId", "expectedTurnId", "input"}
        assert len(params["input"]) == 1 and params["input"][0]["type"] == "text"
        words = params["input"][0]["text"]
        if words == "Finish the parent before confirming.":
            done("Parent finished.")
        send(id=i, result={"turnId": "other" if words == "wrong turn" else helper_turn})
        continue
    elif method == "turn/steer":
        assert params["expectedTurnId"] == str(turn)
        if is_limited:
            assert len(params["input"]) == 1 and params["input"][0]["type"] == "text"
            (home / "review-steer").write_text(params["input"][0]["text"])
        steer = params["input"][-1]["text"]
        if steer.startswith("[From Lever] The person provided the requested private input."):
            (home / "received-example-field").touch()
            send(id=i, result={"turnId": str(turn)})
            continue
        if steer.startswith("[From Lever"):
            with (home / "notices").open("a") as notices:
                notices.write(json.dumps(steer) + "\n")
            if (home / "late-reader").exists():
                if (home / "late-reader").read_text() == "late":
                    emit("thread/started", thread={"id": "nested", "parentThreadId": "worker", "agentNickname": "Late reader"})
                while not (home / "start-reader").exists():
                    time.sleep(.01)
                emit("turn/started", threadId="nested", turn={"id": "reading"})
                emit("item/agentMessage/delta", turnId=str(turn), itemId="late", delta="Late start.")
                while not (home / "check-access").exists():
                    time.sleep(.01)
                result = call_tools(bridge, [{"name": "list_threads", "arguments": {}, "caller": caller}
                                             for caller in ("nested", "sibling")])
                (home / "access-after-stop").write_text(json.dumps(["error" in r for r in result["replies"]]))
                emit("item/agentMessage/delta", turnId=str(turn), itemId="checked", delta="Access checked.")
            send(id=i, result={"turnId": str(turn)})
            continue
        if steer == "disconnect":
            sys.exit()
        if held:
            taken = steer.startswith("steered")
            send(id=i, **({"result": {"turnId": str(turn)}} if taken else {"error": {"code": -32600, "message": "turn ended"}}))
            continue
        if steer == "hold":
            emit("item/agentMessage/delta", turnId=str(turn), itemId="a", delta="received")
            continue
        if steer == "lose the network":
            send(id=i, error={"code": -32600, "message": "turn ended"})
            for _ in range(2):
                emit("error", turnId=str(turn), willRetry=True, error=offline)
            continue
        if steer == "refuse":
            send(id=i, error={"code": -32600, "message": "turn ended"})
        elif steer == "wrong turn":
            send(id=i, result={"turnId": "other"})
        elif steer == "empty reply":
            send(id=i, result={})
        elif steer == "ambiguous error":
            send(id=i, error={"code": -32603, "message": "internal error"})
        elif steer != "no reply":
            send(id=i, result={"turnId": str(turn)})
        done("steered")
        continue
    send(id=i, result=result)
    if method == "thread/fork" and owner and (home / "record-fork-replies").exists():
        (home / f"fork-replied-{owner}").touch()

if owner and (home / f"leave-command-{owner}").exists():
    program = """import os, sys, time
deadline = time.monotonic() + 60
while os.path.exists(sys.argv[1]) and time.monotonic() < deadline:
    time.sleep(0.05)
"""
    child = subprocess.Popen([sys.executable, "-c", program, home / f"leave-command-{owner}"],
                             cwd=cwd, stdin=subprocess.DEVNULL,
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    (home / f"child-{owner}").write_text(str(child.pid))
