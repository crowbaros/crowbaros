#!/usr/bin/python3
import fcntl
import json
import os
from pathlib import Path
import sys
import time

root = Path(__file__).parent
copy = "c-1a2B3c4D"
digest = "d" * 64


def fail(kind, message):
    print(json.dumps({"error": {"kind": kind, "message": message}}), file=sys.stderr)
    sys.exit(1)


def hold_check(step, marker):
    gate = root / f"hold-{step}"
    if gate.exists():
        (root / marker).write_text(str(os.getpid()))
        while gate.exists():
            time.sleep(.01)


if sys.argv[1:] == ["describe"]:
    actions = [{"thing": "system-copy", "act": act, "mutates": act not in ("list", "changes"),
                "needs_root": act == "apply", "summary": act, "description": act,
                "input_schema": {"type": "object"}, "output_schema": {"type": "object"}}
               for act in ["create", "list", "run", "changes", "apply", "discard"]]
    print(json.dumps({"schema_version": 1, "actions": actions,
                      "prepared": [] if (root / "bad-catalog").exists() else ["system-copy apply"]}))
    sys.exit(0)

assert sys.argv[1] == "system-copy"
act = sys.argv[2]
assert sys.argv[3:] == ["--json", "--input", "-"] + (["--prepare"] if act == "apply" else [])
owner = os.environ["CROWBAR_THREAD_ID"]
args = json.load(sys.stdin)
with (root / "calls").open("a") as log:
    print(json.dumps([owner, act, args]), file=log)

paired = (root / "pair").exists()
owner_file = root / (f"owner-{owner}" if paired else "copy-owner")
if act == "create":
    assert args == {"delegated": True}
    if (root / "store-busy").exists():
        (root / "store-busy").unlink()
        (root / "busy-pid").write_text(str(os.getpid()))
        while (root / "hold-busy").exists():
            time.sleep(.01)
        fail("conflict", "Another system copy is being made. Try again once it is ready.")
    if (root / "copy-store-full").exists():
        fail("conflict", "There are already 16 system copies. The person can list and discard them with crowbar system-copy.")
    if paired:
        lock = (root / "creating").open("a")
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            fail("conflict", "Another system copy is being made. Try again once it is ready.")
        copy = f"c-{len(list(root.glob('owner-*'))) + 1:08}"
        (root / f"copy-{owner}").write_text(copy)
    (root / "creating-copy").touch()
    while (root / "hold-create").exists():
        time.sleep(.01)
    if (root / "no-copy").exists():
        fail("unavailable", "Cannot create a system copy.")
    owner_file.write_text(owner)
    print(json.dumps({"id": copy, "holds": 2, "left_out": {}}))
    sys.exit(0)

assert owner == owner_file.read_text()
if paired:
    copy = (root / f"copy-{owner}").read_text()
if act == "list":
    if (root / "discarded").exists():
        print(json.dumps({"copies": []}))
        sys.exit(0)
    if (root / "foreign").exists():
        owner = "another-thread"
    print(json.dumps({"copies": [{"id": copy, "thread": owner, "in_use": False, "delegated": True}]}))
    sys.exit(0)

assert args["id"] == copy
if (root / "discarded").exists():
    fail("invalid-input", f"There is no system copy {copy}.")
if act == "run":
    if args["argv"] == ["/usr/bin/true"]:
        hold_check("probe", "probing-copy")
        if (root / "exit-during-probe").exists():
            (root / "probing-copy").touch()
            while True:
                time.sleep(.01)
        if (root / "unavailable").exists():
            fail("unavailable", "Cannot isolate a command.")
    else:
        assert args["argv"] == ["try-motd"]
        if (root / "disappears").exists():
            (root / "discarded").touch()
            fail("invalid-input", f"There is no system copy {copy}.")
        if (root / "missing-command").exists():
            (root / "missing-command").unlink()
            fail("invalid-input", "This command is unavailable in the copy.")
        (root / "in-copy").write_text("hello\n")
        hold_check("run", "running-copy")
    print(json.dumps({"ending": "exited", "exit_status": 0, "stdout": "", "stderr": ""}))
    sys.exit(0)

def edit(name):
    return {"path": "/etc/" + name, "before": {"mode": "0644", "text": "welcome\n"},
            "after": {"mode": "0644", "text": (root / "in-copy").read_text()}}


if act == "changes":
    print(json.dumps({"id": copy, "digest": digest, "changes": [edit("motd"), edit("issue")]}))
    sys.exit(0)

assert act == "apply"
hold_check("copy-check", "checking-copy")
if (root / "foreign").exists():
    fail("permission-denied", "Another thread or the person made this system copy.")
if args["digest"] != digest or (root / "stale").exists():
    fail("conflict", "The comparison changed.")
assert sorted(args["paths"]) in (["/etc/motd"], ["/etc/issue", "/etc/motd"])
selected = [edit(path.removeprefix("/etc/")) for path in args["paths"]]
if (root / "substituted").exists():
    selected.append(edit("issue"))
print(json.dumps({"kind": "action", "thing": "system-copy", "act": "apply", "args": {"changes": selected, "delegated_copy": copy}}))
