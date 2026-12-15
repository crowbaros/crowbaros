"""Read CrowbarOS issue ownership and open pull requests without claiming work."""
import argparse
import json
import re
import subprocess
import sys

REPO = "crowbaros/crowbaros"


def read(path, *, pages=False):
    command = ["gh", "api", "--method", "GET", "--hostname", "github.com"]
    if pages:
        command.extend(["--paginate", "--slurp"])
    command.append(f"repos/{REPO}/{path}")
    return json.loads(subprocess.check_output(command))


def items(path):
    pages = read(path, pages=True)
    if not pages or not all(isinstance(page, list) for page in pages):
        raise ValueError("missing GitHub page")
    for page in pages:
        yield from page


def blocker(number, body):
    for dependency in items(f"issues/{number}/dependencies/blocked_by?per_page=100"):
        if dependency["state"] != "closed":
            return f"blocked by #{dependency['number']}"
    for line in body.splitlines():
        if match := re.fullmatch(r"\s*Blocked by:\s*(.*)", line, re.IGNORECASE):
            ids = match[1].split(",")
            if not all(re.fullmatch(r"\s*#[0-9]+\s*", token) for token in ids):
                return "check the Blocked by line"
            for token in ids:
                other = int(token.strip()[1:])
                if read(f"issues/{other}")["state"] != "closed":
                    return f"blocked by #{other}"
    return None


def reason(number, login, frontier):
    issue = read(f"issues/{number}")
    if "pull_request" in issue:
        return "a pull request"
    if issue["state"] != "open":
        return "closed"
    if any(person["login"].casefold() != login.casefold() for person in issue["assignees"]):
        return "another person is assigned"
    if frontier and (blocked := blocker(number, issue["body"] or "")):
        return blocked
    reference = re.compile(
        rf"(?<![\w/])(?:#|GH-|{REPO}#|https?://github\.com/{REPO}/issues/){number}(?![0-9])", re.IGNORECASE
    )
    for pr in items("pulls?state=open&per_page=100"):
        if reference.search(pr["title"]) or reference.search(pr["body"] or ""):
            return f"named in open pull request #{pr['number']}"
    return None


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("number", type=int)
    parser.add_argument("login", help="the GitHub login of the person doing the work")
    parser.add_argument("--frontier", action="store_true", help="also require every blocker to be closed")
    args = parser.parse_args(argv)
    if args.number < 1:
        parser.error("choose a positive issue number")
    try:
        why = reason(args.number, args.login, args.frontier)
    except (OSError, subprocess.CalledProcessError, KeyError, TypeError, ValueError) as error:
        print(f"Could not verify #{args.number} ({error})", file=sys.stderr)
        return 2
    print(f"#{args.number} — {why or 'available'}")
    return int(why is not None)


if __name__ == "__main__":
    sys.exit(main())
