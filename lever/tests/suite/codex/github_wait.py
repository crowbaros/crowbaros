import json
import re


def explain(snapshot):
    try:
        pr, _ = json.JSONDecoder().raw_decode(snapshot[snapshot.index("{"):])
    except ValueError:
        return snapshot
    if pr["state"] != "OPEN":
        change = "was " + pr["state"].lower()
    elif pr["mergeable"] == "CONFLICTING":
        change = "has a merge conflict"
    elif pr["reviews"]:
        change = "has a new review from " + pr["reviews"][-1]["author"]["login"]
    elif pr["comments"]:
        change = "has a new comment from " + pr["comments"][-1]["author"]["login"]
    else:
        checks = []
        for check in pr["statusCheckRollup"]:
            result = check.get("conclusion") or check.get("state") or check["status"]
            outcome = {"SUCCESS": "passed", "FAILURE": "failed", "IN_PROGRESS": "is pending"}[result]
            checks.append(f"{check['name']} {outcome}")
        change = f"at {pr['headRefOid']} — " + " and ".join(checks)
    return f"Pull request #42 {change}."


def step(style, request, said, tools):
    body = json.dumps(request)

    def shell(name, command):
        command = 'export PATH="$PWD/bin:$PATH"\n' + command
        if style == "codex":
            return {"id": name, "name": "exec_command", "arguments": {"cmd": command, "login": False}}, None
        if style == "antigravity":
            return {"name": "run_command", "arguments": {"CommandLine": command, "toolSummary": "Pull request watch",
                                                         "WaitMsBeforeAsync": 10000}}, None
        return {"id": name, "name": "Bash" if style == "claude" else "shell", "arguments": {"command": command}}, None

    url = "https://github.com/example/book/pull/42"
    read = f"gh pr view {url} --json headRefOid,state,mergeable,statusCheckRollup,reviews,comments"
    if "[A wait you set came:" in body:
        if said and "Fresh snapshot" in said[-1]:
            return None, explain(said[-1])
        return shell("reread", f"echo 'Fresh snapshot'\n{read} | cat")
    if "Watch pull request #42." not in body:
        return None, "ready"
    if not said:
        if "gh pr view" in body:
            return None, "The request already contained the recipe."
        return shell("guide", "cat github.md")
    if len(said) == 1:
        recipe = said[0].partition("```sh\n")[2].partition("```")[0]
        if not recipe:
            return None, "Missing shell recipe"
        return shell("watcher", recipe.replace("https://github.com/OWNER/REPO/pull/123", url))
    pid = re.search(r"pid=(\d+)", said[1])
    if not pid or "draft-a" not in said[1] or "PENDING" not in said[1]:
        return None, said[1]
    key = {"claude": "mcp__crowbar__set_wait", "opencode": "crowbar_set_wait"}.get(style, "set_wait")
    if style == "claude" and key not in tools and len(said) == 2:
        return {"id": "load", "name": "ToolSearch", "arguments": {"query": f"select:{key}"}}, None
    if len(said) == 2 or (len(said) == 3 and key in said[-1]):
        return {"id": "watch", "name": key, "arguments": {"on": "process_exited", "pid": int(pid[1]),
                "note": f"Read {url} again and report what changed since checks were pending on draft-a."}}, None
    return None, said[-1]
