import json
import os
import subprocess
import sys
from pathlib import Path

if "--version" in sys.argv:
    print("codex-cli 0.177.1")
    sys.exit()

assert sys.argv[-2:] == ["app-server", "--stdio"]
home = Path(os.environ["CODEX_HOME"])
owner = os.environ.get("CROWBAR_THREAD_ID")
cli = (home / "session_index.jsonl").exists()
sid = "native-cli" if cli else f"native-{owner}"
turn = 0
ready = False


def send(**frame):
    print(json.dumps(frame), flush=True)


def emit(method, **params):
    send(method=method, params={"threadId": sid, **params})


def done(text, status="completed"):
    if text:
        emit("item/agentMessage/delta", turnId=str(turn), itemId="a", delta=text)
        for _ in range(2):
            emit("item/completed", turnId=str(turn), item={"type": "agentMessage", "id": "a", "text": text})
    emit("turn/completed", turn={"id": str(turn), "status": status})


for line in sys.stdin:
    frame = json.loads(line)
    method = frame.get("method")
    params = frame.get("params", {})
    if method == "initialized":
        ready = True
        continue
    if method is None:
        response = frame["result"]
        if "answers" in response:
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
    if method == "account/read":
        result = {"requiresOpenaiAuth": (home / "signed-out").exists(), "account": None}
    elif method == "model/list":
        if not params.get("cursor"):
            result = {"data": [], "nextCursor": "page-two"}
        else:
            result = {"data": [{"id": "fixture", "displayName": "Fixture", "isDefault": True,
                              "supportedReasoningEfforts": [{"reasoningEffort": "high"}],
                              "serviceTiers": [{"id": "priority"}],
                              "defaultReasoningEffort": "high"}]}
    elif method == "skills/list":
        result = {"data": [{"cwd": params["cwds"][0], "skills": [
            {"name": "check", "enabled": True, "path": "/fixture/SKILL.md"}
        ]}]}
    elif method == "collaborationMode/list":
        result = {"data": [{"mode": "plan"}, {"mode": "default"}]}
    elif method == "account/rateLimits/read":
        result = {"rateLimits": {"primary": {"usedPercent": 25, "resetsAt": 3600}}}
    elif method == "thread/settings/update":
        assert params["threadId"] == sid
        assert "sandboxPolicy" not in params and "approvalPolicy" not in params
        assert params.get("serviceTier") == "priority" or params["collaborationMode"]["mode"] == "plan"
    elif method == "thread/compact/start":
        assert params["threadId"] == sid
        turn += 1
        send(id=i, result={})
        emit("turn/started", turn={"id": str(turn)})
        done("")
        continue
    elif method == "config/read":
        full = (home / "full").exists()
        result = {"config": {"sandbox_mode": "danger-full-access" if full else "read-only",
                             "approval_policy": "never" if full else "on-request"}}
    elif method == "thread/turns/list":
        assert cli and params["threadId"] == sid and params["sortDirection"] == "asc"
        second = params["cursor"] == "more"
        result = {"nextCursor": None if second else "more", "data": [{"status": "completed", "items": [
            {"type": "userMessage", "content": [{"type": "text", "text": "hello"}]},
            {"type": "agentMessage", "text": "second" if second else "first"}]}]}
    elif method == "thread/list":
        if "includedThreadIds" not in params:
            assert params["currentAccountOnly"] and params["sourceKinds"] == ["cli"]
            if not cli:
                send(id=i, result={"data": []})
            elif not params.get("cursor"):
                send(id=i, result={"nextCursor": "more", "data": [
                    {"id": "child", "cwd": "/tmp", "source": "cli", "parentThreadId": sid},
                    {"id": "foreign", "cwd": "/tmp", "source": "vscode"}]})
            else:
                send(id=i, result={"data": [{"id": sid, "cwd": "/tmp", "source": "cli",
                                             "name": "In a terminal", "updatedAt": 100}]})
            continue
        assert params["currentAccountOnly"] and params["includedThreadIds"] == [sid]
        assert "vscode" in params["sourceKinds"]
        if cli:
            send(id=i, result={"data": [{"id": sid, "source": "cli"}]})
            continue
        result = {"data": [] if (home / "missing").exists() else [{"id": sid, "source": "vscode", "originator": "crowbar_lever"}]}
    elif method in ("thread/start", "thread/resume"):
        sandbox = {"read-only": {"type": "readOnly", "networkAccess": False},
                   "danger-full-access": {"type": "dangerFullAccess"}}[params["sandbox"]]
        if owner:
            assert not cli or method == "thread/resume"
            (home / "opened").write_text(params["sandbox"])
            bridge = params["config"]["mcp_servers.crowbar"]
            assert bridge["env"]["CROWBAR_MCP_SESSION"]
            assert bridge["args"] == ["mcp-bridge"]
        if method == "thread/resume":
            assert params["threadId"] == sid
            if (home / "busy").exists():
                send(id=i, error={"code": -32600, "message": "thread already has an active writer"})
                continue
        result = {"thread": {"id": sid}, "model": "fixture", "reasoningEffort": "high",
                  "approvalPolicy": params["approvalPolicy"], "approvalsReviewer": "user",
                  "sandbox": sandbox}
    elif method == "turn/start":
        policy = params["sandboxPolicy"]["type"]
        assert policy in ("readOnly", "dangerFullAccess")
        if owner:
            (home / "access").write_text(policy + "/" + params["approvalPolicy"])
        turn += 1
        text = next(block["text"] for block in reversed(params["input"]) if block["type"] == "text")
        if text == "restart the harness":
            sys.exit()
        send(id=i, result={"turn": {"id": str(turn)}})
        emit("turn/started", turn={"id": str(turn)})
        emit("unknown/future", secret="never-persist")
        if text == "Use $check":
            assert params["input"][-1] == {"type": "skill", "name": "check", "path": "/fixture/SKILL.md"}
            assert params["serviceTier"] == "priority" and params["collaborationMode"]["mode"] == "plan"
            emit("thread/tokenUsage/updated", turnId=str(turn), tokenUsage={
                "last": {"totalTokens": 90}, "modelContextWindow": 1000
            })
            done("checked")
        elif text == "run":
            emit("item/started", turnId=str(turn), item={"type": "commandExecution", "id": "act", "command": "pwd"})
            send(id="command", method="item/commandExecution/requestApproval",
                 params={"command": "pwd", "cwd": "/tmp", "threadId": sid, "turnId": str(turn),
                         "itemId": "act", "availableDecisions": ["accept", "decline"]})
        elif text == "private":
            send(id="private", method="item/tool/requestUserInput", params={
                "threadId": sid, "turnId": str(turn), "itemId": "ask",
                "questions": [{"id": "secret", "isSecret": True, "question": "never-persist"}]})
        elif text == "wait":
            emit("item/agentMessage/delta", turnId=str(turn), itemId="a", delta="waiting")
        elif text == "set a wait":
            request = {"id": 1, "jsonrpc": "2.0", "method": "tools/call",
                       "params": {"name": "set_wait", "arguments": {"on": "time", "in_minutes": 20}}}
            output = subprocess.check_output([bridge["command"], *bridge["args"]],
                env={**os.environ, **bridge["env"]}, input=json.dumps(request)+"\n", text=True)
            done("declined" if json.loads(output)["result"]["isError"] else "scheduled")
        elif text == "with history":
            assert "answered" in str(params["input"][:-1])
            done("recovered")
        elif text == "broken":
            print("invalid JSON",flush=True)
        elif text == "malformed":
            send(id=[], result="invalid")
        else:
            done("answered")
        continue
    elif method == "turn/interrupt":
        assert params["turnId"] == str(turn)
        done("", "interrupted")
    elif method == "turn/steer":
        assert params["expectedTurnId"] == str(turn)
        send(id=i, result={"turnId": str(turn)})
        done("steered")
        continue
    send(id=i, result=result)
