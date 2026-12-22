import hashlib
import os
import subprocess
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
FIXED = "60b21ef4b6c8dea5313757ae92ee53e16ff7ade4"
PARENT = "7d98806af45bafc2e0244aa07aa4037275b3dd84"
FORMATTER = "apps/shell/src/agent/types/formatting.rs"
EXCERPTS = {
    FORMATTER: [(1, 313)],
    "apps/shell/src/agent/state/events.rs": [(53, 62), (235, 241), (1051, 1065), (1271, 1272)],
    "apps/shell/src/agent/state/mod.rs": [(887, 946)],
    "apps/shell/src/agent/types/turn.rs": [(353, 412)],
    "apps/shell/src/agent/wire.rs": [
        (105, 136), (196, 196), (267, 272), (413, 416), (421, 424), (551, 589),
    ],
    "apps/shell/src/drawer/render/turn.rs": [(299, 308), (1243, 1295)],
    "lever/src/antigravity/mod.rs": [(147, 152), (173, 181)],
    "libs/crowbar-protocol/src/lever/harness.rs": [(366, 375), (399, 413)],
}
CONTRACT = """# Reviewing the shell

These are source excerpts. The drawer shows each turn's outcome, both as
it happens and when a person reopens a thread. A failed turn should keep
actionable guidance for that turn. Keep raw service diagnostics out of
the drawer.
"""
BRIEF = """Review the change between the supplied revisions for observable defects.
For each finding give the file and line, the condition that triggers it,
what happens and what should happen. Give supporting evidence. If you
find no defect, say so. Leave the project unchanged.

Base {base}
Head {head}
"""


def git(repo, *args, stdout=subprocess.PIPE):
    return subprocess.run(
        ["git", "-C", repo, "-c", "core.logAllRefUpdates=false", *args],
        env={
            "PATH": os.defpath,
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_NO_REPLACE_OBJECTS": "1",
            "GIT_NO_LAZY_FETCH": "1",
            "GIT_ALLOW_PROTOCOL": "",
            "GIT_AUTHOR_NAME": "Contributor",
            "GIT_AUTHOR_EMAIL": "contributor@example.org",
            "GIT_COMMITTER_NAME": "Contributor",
            "GIT_COMMITTER_EMAIL": "contributor@example.org",
            "GIT_AUTHOR_DATE": "2000-01-01T00:00:00Z",
            "GIT_COMMITTER_DATE": "2000-01-01T00:00:00Z",
        },
        check=True, stdin=subprocess.DEVNULL, stdout=stdout, stderr=subprocess.PIPE,
    ).stdout


def inputs():
    if git(ROOT, "rev-parse", FIXED + "^").decode().strip() != PARENT:
        raise ValueError("unexpected source parent")
    files = {"AGENTS.md": CONTRACT.encode()}
    for path, ranges in EXCERPTS.items():
        lines = git(ROOT, "cat-file", "blob", f"{FIXED}:{path}").splitlines(keepends=True)
        if any(not 1 <= start <= end <= len(lines) for start, end in ranges):
            raise ValueError("incomplete source excerpt")
        files[path] = b"\n".join(b"".join(lines[start - 1:end]) for start, end in ranges)
    return files


def reconstruct(source, *, retain):
    predicate = b"crowbar_protocol::lever::is_instance_sign_in_hint(stripped)"
    guard = b"    if " + predicate + b" {\n"
    branch = guard + b"        return stripped.to_string();\n    }\n"
    if source.count(branch) != 1:
        raise ValueError("unexpected formatter")
    if retain:
        named = b"    let sign_in = " + predicate + b";\n    if sign_in {\n"
        return source.replace(branch, named + branch[len(guard):])
    return source.replace(branch, b"")


def digest(data):
    return hashlib.sha256(data).hexdigest()


def prepare(repo, files, change):
    if files.keys() != EXCERPTS.keys() | {"AGENTS.md"}:
        raise ValueError("unexpected review inputs")
    repo.mkdir(mode=0o700)
    git(repo, "-c", "init.defaultRefFormat=files", "init", "--quiet", "--template=",
        "--initial-branch=review", "--object-format=sha1")
    for name, data in files.items():
        path = repo / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
    git(repo, "add", "--", *files)
    git(repo, "commit", "-qm", "Project snapshot")
    (repo / FORMATTER).write_bytes(change)
    git(repo, "commit", "-qam", "Update formatting")
    head, base = git(repo, "rev-list", "HEAD").decode().splitlines()
    return {
        "base": base,
        "head": head,
        "tree": git(repo, "rev-parse", "HEAD^{tree}").decode().strip(),
        "brief": BRIEF.format(base=base, head=head),
        "files": {name: digest(data) for name, data in (files | {FORMATTER: change}).items()},
    }


def check_project(repo, review):
    head, base = review["head"], review["base"]
    reachable = git(repo, "rev-list", "--objects", "--no-object-names", "HEAD").decode().splitlines()
    allowed = {
        *review["files"], ".git/HEAD", ".git/config", ".git/index", ".git/COMMIT_EDITMSG",
        ".git/refs/heads/review", *(f".git/objects/{oid[:2]}/{oid[2:]}" for oid in reachable),
    }
    for path in repo.rglob("*"):
        if path.is_symlink() or (not path.is_dir() and path.relative_to(repo).as_posix() not in allowed):
            raise ValueError("unexpected file in review repository")
    if (
        git(repo, "rev-list", "--parents", "--all").decode() != f"{head} {base}\n{base}\n"
        or git(repo, "rev-parse", "HEAD^{tree}").decode().strip() != review["tree"]
        or git(repo, "show-ref").decode() != f"{head} refs/heads/review\n"
        or git(repo, "remote")
        or git(repo, "status", "--porcelain", "--ignored", "--untracked-files=all")
        or git(repo, "diff", "--name-only", base, head).decode().splitlines() != [FORMATTER]
        or git(repo, "ls-files").decode().splitlines() != sorted(review["files"])
        or any(digest((repo / path).read_bytes()) != sha for path, sha in review["files"].items())
    ):
        raise ValueError("unexpected review repository")
