#!/usr/bin/env python3
"""Claude Code boot check: Base's image, booted under UEFI, installing real
Claude Code and driving Lever against `stub_model.py`.

Run: lab/void/claude_check.py [--no-build]
Builds Base's image with `--lab-account` (unless `--no-build`), boots a fresh
copy under UEFI, installs real Claude Code via `crowbar-install claude-code`,
starts `stub_model.py` speaking `/v1/messages`, and drives `crowbar-lever` over
its person socket through probe, model/5-mode discovery, plain turn, Bash
permission turn (checking `/proc/<pid>/cmdline`, `/proc/<pid>/environ`,
`--mcp-config` permissions, and cgroup isolation live while waiting), and an
auto-allowed normalized `crowbar_desktop_context` MCP turn, verifying
`~/.claude/settings.json` stays untouched and zero secrets reach the stub.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shlex
import stat
import sys
import time

LAB = Path(__file__).resolve().parent
if str(LAB) not in sys.path:
    sys.path.insert(0, str(LAB))

import evidence  # noqa: E402
import guest  # noqa: E402

void_base = guest.void_base

MIN_CLAUDE_CODE_VERSION = (2, 1, 285)
EXPECTED_MODES = ["ask-first", "accept-edits", "auto", "plan", "full-access"]
PERSON_UID = void_base.PERSON_UID
LEVER_PERSON_SOCKET = f"/run/user/{PERSON_UID}/crowbar-lever/person"
SETTINGS_SENTINEL = '{"theme":"dark","crowbarCheckSentinel":"keep-untouched"}\n'

GUEST_DRIVER = r"""
import json, os, socket, stat, struct, sys, time

sock_path, tmp_dir = sys.argv[1], sys.argv[2]
log_events = []

def send_frame(s, obj):
    raw = json.dumps(obj).encode("utf-8")
    s.sendall(struct.pack(">I", len(raw)) + raw)

def read_frame(f):
    hdr = f.read(4)
    if len(hdr) < 4:
        raise EOFError("peer closed before frame header")
    (length,) = struct.unpack(">I", hdr)
    body = f.read(length)
    if len(body) < length:
        raise EOFError("peer closed mid-frame")
    msg = json.loads(body.decode("utf-8"))
    log_events.append(body.decode("utf-8"))
    return msg

def request_reply(s, f, payload):
    send_frame(s, payload)
    while True:
        msg = read_frame(f)
        if "reply" in msg:
            return msg

def inspect_live_claude(tid):
    cg_procs = f"/sys/fs/cgroup/crowbar-lever/threads/{tid}/cgroup.procs"
    pids = []
    if os.path.exists(cg_procs):
        with open(cg_procs, "r", encoding="utf-8", errors="replace") as fh:
            pids = [line.strip() for line in fh if line.strip().isdigit()]
    for pid in pids:
        try:
            with open(f"/proc/{pid}/cmdline", "rb") as fh:
                cmd = fh.read()
            if b"--mcp-config" not in cmd:
                continue
            with open(f"/proc/{pid}/environ", "rb") as fh:
                env = fh.read()
            with open(f"/proc/{pid}/cgroup", "r", encoding="utf-8", errors="replace") as fh:
                cgroup = fh.read()
            args = [part.decode("utf-8", errors="replace") for part in cmd.split(b"\x00") if part]
            mcp_path = None
            for i, arg in enumerate(args):
                if arg == "--mcp-config" and i + 1 < len(args):
                    mcp_path = args[i + 1]
                    break
            mcp_mode = os.stat(mcp_path).st_mode if mcp_path and os.path.exists(mcp_path) else 0
            parent_mode = os.stat(os.path.dirname(mcp_path)).st_mode if mcp_path and os.path.exists(os.path.dirname(mcp_path)) else 0
            return {
                "pid": int(pid),
                "cmdline": cmd.decode("utf-8", errors="replace").replace("\x00", " "),
                "cmdline_has_auth": b"CROWBAR_MCP_AUTH" in cmd,
                "environ_has_auth": b"CROWBAR_MCP_AUTH" in env,
                "mcp_path": mcp_path,
                "mcp_mode": mcp_mode & 0o777,
                "parent_mode": parent_mode & 0o777,
                "cgroup": cgroup.strip(),
                "cgroup_ok": f"/crowbar-lever/threads/{tid}" in cgroup,
            }
        except OSError:
            continue
    return {"pid": None, "cgroup_procs": pids}

def wait_turn_done(f, tid, on_request=None):
    answer_parts = []
    requests = []
    acts = []
    replies = []
    while True:
        msg = read_frame(f)
        if "reply" in msg:
            replies.append(msg)
            continue
        ev = msg.get("event")
        if msg.get("thread") not in (None, tid):
            continue
        if ev == "text":
            delta = msg.get("text")
            if isinstance(delta, str):
                answer_parts.append(delta)
        elif ev == "message":
            txt = msg.get("text")
            if isinstance(txt, str) and not answer_parts:
                pass
        elif ev == "act":
            acts.append({
                "kind": msg.get("kind"),
                "title": msg.get("title"),
                "state": msg.get("state"),
                "detail": msg.get("detail"),
            })
        elif ev == "request":
            requests.append(msg)
            if msg.get("state") == "waiting" and on_request is not None:
                on_request(msg)
        elif ev in ("done", "failed", "stopped", "interrupted"):
            return {
                "terminal": ev,
                "answer": "".join(answer_parts),
                "requests": requests,
                "acts": acts,
                "replies": replies,
                "error_message": msg.get("message"),
            }

s = socket.socket(socket.AF_UNIX)
s.settimeout(90.0)
s.connect(sock_path)
f = s.makefile("rb")
send_frame(s, {"version": 1})
hello = read_frame(f)
if hello != {"version": 1}:
    raise RuntimeError(f"bad handshake: {hello!r}")

instances = {}
deadline = time.monotonic() + 30.0
claude_inst = None
while time.monotonic() < deadline:
    instances = request_reply(s, f, {"op": "instances"})
    for item in instances.get("instances", []):
        if item.get("id") == "claude-code" and item.get("state") in ("signed-in", "unsupported-version"):
            claude_inst = item
            break
    if claude_inst is not None:
        break
    time.sleep(0.25)

models_reply = request_reply(s, f, {"op": "models", "instance": "claude-code", "refresh": True})

sent_hello = request_reply(s, f, {
    "op": "send",
    "thread": None,
    "instance": "claude-code",
    "mode": "ask-first",
    "text": "say hello",
    "cwd": os.path.expanduser("~"),
})
if sent_hello.get("reply") != "sent":
    raise RuntimeError(f"hello send failed: {sent_hello!r}")
tid = sent_hello["thread"]
hello_turn = wait_turn_done(f, tid)

proc_check = {}
bash_ans_reply = {}
bash_ans_sent = False
sent_bash = request_reply(s, f, {
    "op": "send",
    "thread": tid,
    "text": "please run-whoami",
})
if sent_bash.get("reply") != "sent":
    raise RuntimeError(f"bash send failed: {sent_bash!r}")

def handle_bash_req(req):
    global proc_check, bash_ans_sent
    if req.get("kind") == "command" and not bash_ans_sent:
        proc_check = inspect_live_claude(tid)
        send_frame(s, {
            "op": "answer",
            "thread": tid,
            "request": req["request"],
            "answer": "once",
        })
        bash_ans_sent = True

bash_turn = wait_turn_done(f, tid, on_request=handle_bash_req)
bash_ans_reply = next((r for r in bash_turn.get("replies", []) if "reply" in r), {})

sent_mcp = request_reply(s, f, {
    "op": "send",
    "thread": tid,
    "text": "please check-desktop",
})
if sent_mcp.get("reply") != "sent":
    raise RuntimeError(f"mcp send failed: {sent_mcp!r}")
mcp_turn = wait_turn_done(f, tid)

report = {
    "instance": claude_inst,
    "models": models_reply.get("models", []),
    "modes": models_reply.get("modes", []),
    "thread_id": tid,
    "hello_turn": hello_turn,
    "bash_turn": bash_turn,
    "bash_answer_reply": bash_ans_reply,
    "proc_check": proc_check,
    "mcp_turn": mcp_turn,
    "wire_text": "\n".join(log_events),
}
with open(os.path.join(tmp_dir, "report.json"), "w", encoding="utf-8") as out:
    json.dump(report, out, indent=2)
print("DRIVER_DONE")
"""


def parse_semver(raw):
    """Extracts `(major, minor, patch)` from a version string, or `None`."""
    if not raw:
        return None
    match = re.search(r"(\d+)\.(\d+)\.(\d+)", str(raw))
    if not match:
        return None
    return tuple(int(match.group(i)) for i in (1, 2, 3))


def version_at_least(raw, minimum=MIN_CLAUDE_CODE_VERSION):
    """Returns whether `raw` carries a semantic version >= `minimum`."""
    parsed = parse_semver(raw)
    return parsed is not None and parsed >= minimum


def claude_stub_script():
    """Returns the `stub_model.py` script rules for the headless Claude boot check."""
    return {
        "models": ["claude-sonnet-4-6", "claude-opus-5-5"],
        "rules": [
            {
                "match": "run-whoami",
                "tool_call": {
                    "name": "Bash",
                    "arguments": {
                        "command": "id -un > /tmp/crowbar-whoami && id -u >> /tmp/crowbar-whoami && cat /tmp/crowbar-whoami && rm -f /tmp/crowbar-whoami",
                        "description": "Check current user",
                    },
                },
                "after_tool": "Ran as ({model}): {tool_output}",
            },
            {
                "match": "check-desktop",
                "tool_call": {
                    "name": "mcp__crowbar__desktop_context",
                    "arguments": {},
                },
                "after_tool": "Desktop: {tool_output}",
            },
            {
                "match": "hello",
                "reply": "Hello from {model}!",
            },
        ],
        "default_reply": "Stub ({model}): {prompt}",
    }


def inspect_proc_security(cmdline_bytes, environ_bytes, mcp_mode, parent_mode=None, forbidden_secret=None):
    """Checks `/proc/<pid>/cmdline`, `/proc/<pid>/environ`, and `--mcp-config` permissions."""
    args = [part.decode("utf-8", errors="replace") for part in cmdline_bytes.split(b"\x00") if part]
    mcp_path = None
    for idx, arg in enumerate(args):
        if arg == "--mcp-config" and idx + 1 < len(args):
            mcp_path = args[idx + 1]
            break
    if not mcp_path:
        return False, "missing --mcp-config argument", None
    if b"CROWBAR_MCP_AUTH" in cmdline_bytes:
        return False, "CROWBAR_MCP_AUTH appeared on claude argv", mcp_path
    if b"CROWBAR_MCP_AUTH" in environ_bytes:
        return False, "CROWBAR_MCP_AUTH appeared in claude environ", mcp_path
    if forbidden_secret:
        needle = forbidden_secret.encode("utf-8") if isinstance(forbidden_secret, str) else forbidden_secret
        if needle in cmdline_bytes or needle in environ_bytes:
            return False, "forbidden secret appeared in claude process metadata", mcp_path
    if stat.S_IMODE(mcp_mode) != 0o600:
        return False, f"expected 0600 mcp-config, saw {oct(stat.S_IMODE(mcp_mode))}", mcp_path
    if parent_mode is not None and stat.S_IMODE(parent_mode) != 0o700:
        return False, f"expected 0700 mcp-config dir, saw {oct(stat.S_IMODE(parent_mode))}", mcp_path
    return True, f"mcp_config={mcp_path} mode=0600 auth_scrubbed=true", mcp_path


def verify_turns_report(report):
    """Validates every requirement on the end-to-end Claude guest run report."""
    checks = []

    cli_ver = report.get("claude_cli_version")
    checks.append((
        "crowbar-install installed real Claude Code >= 2.1.285",
        version_at_least(cli_ver),
        f"version={cli_ver!r}",
    ))

    inst = report.get("instance") or {}
    inst_ok = inst.get("state") == "signed-in" and version_at_least(inst.get("version"))
    checks.append((
        "instances probe reports signed-in and supported version",
        inst_ok,
        f"state={inst.get('state')!r} version={inst.get('version')!r}",
    ))

    models = report.get("models") or []
    mode_ids = [m.get("id") for m in report.get("modes") or []]
    checks.append((
        "models discovery returns models and all five canonical modes",
        bool(models) and mode_ids == EXPECTED_MODES,
        f"models={len(models)} modes={mode_ids}",
    ))

    hello_turn = report.get("hello_turn") or {}
    hello_ok = hello_turn.get("terminal") == "done" and "Hello from" in (hello_turn.get("answer") or "")
    checks.append((
        "plain Claude turn streams reply and finishes done",
        hello_ok,
        f"terminal={hello_turn.get('terminal')!r} answer={hello_turn.get('answer')!r}",
    ))

    bash_turn = report.get("bash_turn") or {}
    bash_reqs = bash_turn.get("requests") or []
    bash_cmd_req = next((r for r in bash_reqs if r.get("kind") == "command"), None)
    bash_ans = bash_turn.get("answer") or ""
    bash_ok = (
        bash_turn.get("terminal") == "done"
        and bash_cmd_req is not None
        and "crowbar" in bash_ans
        and str(PERSON_UID) in bash_ans
    )
    checks.append((
        "ask-first prompts for Bash and answer once lets it run as crowbar",
        bash_ok,
        f"req_kind={bash_cmd_req.get('kind') if bash_cmd_req else None!r} answer={bash_ans!r}",
    ))

    proc = report.get("proc_check") or {}
    proc_ok = (
        proc.get("pid") is not None
        and not proc.get("cmdline_has_auth", True)
        and not proc.get("environ_has_auth", True)
        and bool(proc.get("mcp_path"))
        and proc.get("mcp_mode") == 0o600
        and proc.get("parent_mode") == 0o700
        and bool(proc.get("cgroup_ok"))
    )
    checks.append((
        "live claude /proc keeps CROWBAR_MCP_AUTH off argv/env and uses 0600 --mcp-config in thread cgroup",
        proc_ok,
        f"pid={proc.get('pid')} mode={oct(proc.get('mcp_mode', 0))} cgroup_ok={proc.get('cgroup_ok')}",
    ))

    mcp_turn = report.get("mcp_turn") or {}
    mcp_acts = mcp_turn.get("acts") or []
    mcp_titles = [a.get("title") for a in mcp_acts]
    wire_text = report.get("wire_text") or ""
    mcp_ans = mcp_turn.get("answer") or ""
    mcp_ok = (
        mcp_turn.get("terminal") == "done"
        and len(mcp_turn.get("requests") or []) == 0
        and "crowbar_desktop_context" in mcp_titles
        and "Desktop:" in mcp_ans
        and "mcp__crowbar__" not in wire_text
    )
    checks.append((
        "CrowbarOS MCP tool auto-allows without prompt and normalizes to crowbar_*",
        mcp_ok,
        f"requests={len(mcp_turn.get('requests') or [])} acts={mcp_titles}",
    ))

    checks.append((
        "person ~/.claude/settings.json stays untouched",
        bool(report.get("settings_unchanged")),
        f"before={report.get('settings_sha_before')} after={report.get('settings_sha_after')}",
    ))

    checks.append((
        "stub Model saw zero forbidden strings and recorded /v1/messages traffic",
        report.get("stub_entries", 0) > 0 and report.get("stub_forbidden_hits", -1) == 0,
        f"entries={report.get('stub_entries')} forbidden_hits={report.get('stub_forbidden_hits')}",
    ))

    return checks


def run_guest_check(vm, log):
    """Installs real Claude Code in the guest and exercises Lever against stub_model.py."""
    person = void_base.LAB_ACCOUNT["name"]
    home = f"/home/{person}"
    tmp = "/tmp/crowbar-claude-check"

    def sh_person(cmd, timeout=300, check=True):
        return vm.ssh(
            f"su -s /bin/sh {shlex.quote(person)} -c {shlex.quote(cmd)}",
            user="root",
            timeout=timeout,
            check=check,
        )

    def wait_lever_person(deadline_s=30):
        probe_req = json.dumps({"op": "status"})
        probe_cmd = guest.ask_framed(LEVER_PERSON_SOCKET, probe_req, timeout=3, strict=True)
        deadline = time.monotonic() + deadline_s
        while time.monotonic() < deadline:
            res = sh_person(probe_cmd, timeout=10, check=False)
            if res.returncode == 0 and '"reply"' in res.stdout:
                return
            time.sleep(0.2)
        raise RuntimeError(f"Timed out waiting for Lever person socket at {LEVER_PERSON_SOCKET}")

    try:
        # 1. Install real Claude Code via crowbar-install.
        log.log("Installing real Claude Code inside the guest via crowbar-install...")
        install_res = sh_person(
            "PATH=/home/crowbar/.local/bin:/usr/local/bin:/usr/bin:/bin /usr/local/bin/crowbar-install claude-code",
            timeout=300,
        )
        ver_res = sh_person(f"{shlex.quote(home)}/.local/bin/claude --version", timeout=30)
        cli_ver = ver_res.stdout.strip()
        log.log(f"Installed claude-code: {cli_ver} (rc={install_res.returncode})")

        # 2. Seed person ~/.claude/settings.json sentinel.
        vm.ssh(f"rm -rf {tmp} && mkdir -p {tmp} && chown {person}:{person} {tmp}")
        sh_person(f"mkdir -p {shlex.quote(home)}/.claude && chmod 700 {shlex.quote(home)}/.claude")
        settings_path = f"{home}/.claude/settings.json"
        vm.ssh(
            f"cat > {shlex.quote(settings_path)} <<'EOF'\n{SETTINGS_SENTINEL}EOF\n"
            f"chown {person}:{person} {shlex.quote(settings_path)} && chmod 0600 {shlex.quote(settings_path)}"
        )
        sha_before = hashlib.sha256(
            vm.ssh(f"cat {shlex.quote(settings_path)}").stdout.encode("utf-8")
        ).hexdigest()

        # 3. Start stub_model.py inside the guest.
        script_json = json.dumps(claude_stub_script(), indent=2)
        vm.ssh(
            f"cat > {tmp}/script.json <<'EOF'\n{script_json}\nEOF\n"
            f"cat > {tmp}/driver.py <<'EOF'\n{GUEST_DRIVER}\nEOF\n"
            f"chown -R {person}:{person} {tmp}"
        )
        sh_person(
            f"setsid -f python3 /usr/local/lib/crowbar-lab/stub-model.py "
            f"--script {tmp}/script.json --port-file {tmp}/port --log {tmp}/stub.jsonl "
            f"--forbid CROWBAR_MCP_AUTH >{tmp}/stub.out 2>&1 </dev/null"
        )
        port_deadline = time.monotonic() + 15.0
        port = ""
        while time.monotonic() < port_deadline:
            port = vm.ssh(f"cat {tmp}/port", check=False).stdout.strip()
            if port.isdigit():
                break
            time.sleep(0.2)
        if not port.isdigit():
            raise RuntimeError("stub_model.py failed to write port file")
        log.log(f"Started stub_model.py on 127.0.0.1:{port}")

        # 4. Point crowbar-lever at the stub-backed Claude Code instance and restart it.
        lever_cfg = json.dumps({
            "version": 1,
            "instances": [
                {
                    "id": "claude-code",
                    "kind": "claude-code",
                    "name": "Claude Code",
                    "accent": "#d97757",
                    "enabled": True,
                    "program": f"{home}/.local/bin/claude",
                    "args": [],
                    "env": {
                        "ANTHROPIC_BASE_URL": f"http://127.0.0.1:{port}",
                        "ANTHROPIC_API_KEY": "stub-key",
                    },
                }
            ],
        }, indent=2)
        vm.ssh(
            f"install -d -o {person} -g {person} -m 700 {shlex.quote(home)}/.config/crowbaros && "
            f"cat > {shlex.quote(home)}/.config/crowbaros/lever.json <<'EOF'\n{lever_cfg}\nEOF\n"
            f"chown {person}:{person} {shlex.quote(home)}/.config/crowbaros/lever.json && "
            f"chmod 0600 {shlex.quote(home)}/.config/crowbaros/lever.json"
        )
        vm.ssh("sv restart /var/service/crowbar-lever >/dev/null")
        wait_lever_person()
        log.log("Lever restarted with claude-code enabled")

        # 5. Drive the full conversation + permission + MCP sequence as crowbar.
        driver_res = sh_person(
            f"python3 {tmp}/driver.py {shlex.quote(LEVER_PERSON_SOCKET)} {tmp}",
            timeout=180,
        )
        if "DRIVER_DONE" not in driver_res.stdout:
            raise RuntimeError(f"Guest driver did not finish: {driver_res.stdout}\n{driver_res.stderr}")

        report = json.loads(vm.ssh(f"cat {tmp}/report.json").stdout)
        sha_after = hashlib.sha256(
            vm.ssh(f"cat {shlex.quote(settings_path)}").stdout.encode("utf-8")
        ).hexdigest()
        stub_raw = vm.ssh(f"cat {tmp}/stub.jsonl", check=False).stdout
        stub_lines = [json.loads(line) for line in stub_raw.splitlines() if line.strip()]

        report["claude_cli_version"] = cli_ver
        report["settings_sha_before"] = sha_before
        report["settings_sha_after"] = sha_after
        report["settings_unchanged"] = sha_before == sha_after
        report["stub_entries"] = len(stub_lines)
        report["stub_forbidden_hits"] = sum(entry.get("forbidden_hit_count", 0) for entry in stub_lines)

        for name, passed, detail in verify_turns_report(report):
            log.check(name, passed, detail)
    finally:
        for artifact, remote in [
            ("lever.log", f"{home}/.local/state/crowbaros/lever/lever.log"),
            ("stub.jsonl", f"{tmp}/stub.jsonl"),
            ("stub.out", f"{tmp}/stub.out"),
            ("report.json", f"{tmp}/report.json"),
        ]:
            try:
                content = vm.ssh(f"cat {remote}", check=False, timeout=10).stdout
                if content:
                    (vm.work / artifact).write_text(content, encoding="utf-8")
            except Exception:
                pass
        cleanup_cmd = (
            "pkill -f '[s]tub-model.py' 2>/dev/null || true; "
            "sv stop /var/service/crowbar-lever >/dev/null 2>&1 || true; "
            "pkill -x claude 2>/dev/null || true; "
            f"rm -rf {shlex.quote(home)}/.config/crowbaros/lever.json "
            f"{shlex.quote(home)}/.local/state/crowbaros/lever {tmp}; "
            "sv start /var/service/crowbar-lever >/dev/null 2>&1 || true"
        )
        try:
            vm.ssh(cleanup_cmd, check=False, timeout=20)
        except Exception:
            pass


def main(argv=None):
    parser = argparse.ArgumentParser(
        description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    guest.add_arguments(parser)
    args = parser.parse_args(argv)

    void_base.preflight(vm=True, build=True)
    vm = guest.Guest.create(guest.ROOT / ".lab/void-claude-checks", "crowbaros-claude-check")
    log = evidence.EvidenceLog(vm.work / "claude.log")
    log.log("# CrowbarOS Claude Code boot check on Base")
    log.log(f"CrowbarOS commit {vm.revision[:7]}{', dirty' if vm.dirty else ''}")
    log.log(f"Evidence and guest disk: {vm.work}")
    try:
        build_log = vm.work / "build.log"
        if args.build:
            log.log(f"Building Base image (--lab-account); output goes to {build_log}")
        else:
            log.log(guest.NOT_EVIDENCE)
        guest.build_base(build_log, build=args.build)
        vm.start()
        vm.wait_ssh()
        run_guest_check(vm, log)
    except BaseException as error:
        error_text = repr(error)
        if all(row["passed"] for row in log.results):
            log.record("claude check completed", False, error_text)
        log.log(f"FAIL: {error_text}")
        if not isinstance(error, Exception):
            raise
    finally:
        if vm.running():
            vm.stop()
        results_name = "results.json" if args.build else "results-not-evidence.json"
        log.write_json(vm.work / results_name)
        failed = len(log.failed())
        if not args.build:
            log.log(guest.NOT_EVIDENCE)
        if not failed and not vm.discard_disk():
            log.log("The guest did not stop, so its disk is kept.")
        log.log(log.summary(not_evidence=not args.build))
        log.log(f"{'Evidence' if args.build else 'Not evidence'}: {vm.work}")
        log.close()
    return int(failed != 0)


if __name__ == "__main__":
    raise SystemExit(main())
