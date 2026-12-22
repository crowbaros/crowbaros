# Issue tracker: GitHub

Issues and specs for this repo live as GitHub issues. Use the `gh` CLI for all operations.

## Conventions

- **Create an issue**: `gh issue create --title "..." --body "..."`. Use a heredoc for multi-line bodies.
- **Read an issue**: `gh issue view <number> --json number,title,body,labels,comments`.
- **List issues**: `gh issue list --state open --json number,title,body,labels,comments --jq '[.[] | {number, title, body, labels: [.labels[].name], comments: [.comments[].body]}]'` with appropriate `--label` and `--state` filters.
- **Make an issue a sub-issue of a parent**: `gh issue create --parent <parent> ...`, or `gh issue edit <parent> --add-sub-issue <child>` afterwards (`gh` 2.94+). Older `gh`: `gh api --method POST repos/<owner>/<repo>/issues/<parent>/sub_issues -F sub_issue_id=<child-db-id>` (database id, as in **Blocking** below). Without sub-issues, put `Part of #<parent>` at the top of the child body.
- **Blocking**: GitHub's **native issue dependencies**, the canonical, UI-visible representation. Add an edge with `gh issue create --blocked-by <n>,<n> ...` or `gh issue edit <child> --add-blocked-by <blocker>` (`gh` 2.94+). Older `gh`: `gh api --method POST repos/<owner>/<repo>/issues/<child>/dependencies/blocked_by -F issue_id=<blocker-db-id>`, where `<blocker-db-id>` is the blocker's numeric **database id** (`gh api repos/<owner>/<repo>/issues/<n> --jq .id`, _not_ the `#number` or `node_id`). Where dependencies aren't available, fall back to a `Blocked by: #<n>, #<n>` line at the top of the child body. A ticket is unblocked when every blocker is closed.
- **Comment on an issue**: `gh issue comment <number> --body "..."`
- **Apply / remove labels**: `gh issue edit <number> --add-label "..."` / `--remove-label "..."`
- **Close**: post the explanation with `gh issue comment <number> --body "..."`, then `gh issue close <number>`. On an already-closed issue, `gh issue close --comment` drops the comment and still exits 0.

Infer the repo from `git remote -v`; `gh` does this automatically when run inside a clone.

File issues only into `crowbaros/crowbaros`. In a fork, `gh` can default to the upstream parent, so before the first `gh issue create` of a session, check the target with `gh repo view --json nameWithOwner`.

## Project workflow

The **Working on CrowbarOS** project is the source of truth for workflow.
Use its Status field as follows:

- `Backlog` holds open work that is not scheduled, including blocked,
  deferred and tracker issues.
- `Ready` is the short list of unassigned, unblocked and fully specified work.
- `In progress` means a person or agent owns the implementation.
- `In review` means an open pull request is linked to the card.
- `Done` means the outcome is complete and the issue is closed.

Move the card to `In progress` when claiming it, to `In review` when opening a
pull request, and to `Done` when merging and closing the issue. A stopped or
abandoned effort returns to `Backlog` and releases its assignee. Use native
issue dependencies for blockers.

Labels describe durable subject or scope information. Keep type, area,
tracker, deferred and Wayfinder labels. Do not use workflow labels such as
`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`,
`human-review`, `wontfix`, `duplicate` or `invalid`. Use the project status,
an issue comment and GitHub's close reason for those decisions.

## Claiming an issue

Run `python3 .github/workflows/issue_check.py <number> <login>` from the
repository root with the GitHub login of the person you work for. The
[check](../../.github/workflows/issue_check.py) reads the issue and open
pull request titles and descriptions in `crowbaros/crowbaros`. It writes
nothing. A free issue is open, has no other assignee and is named by no
open pull request. Pass `--frontier` for a map ticket to check both
native blockers and the fallback line.

Exit 0 means available, 1 gives the reason work cannot start and 2 means
the check could not finish. A check is a snapshot. Claim an available
issue with `gh issue edit <number> --repo crowbaros/crowbaros --add-assignee <login>`
and move its project card to `In progress`. Check again before starting if
assignments changed.

## Pull requests as a request surface

**PRs as a request surface: no.** _(Set to `yes` if this repo treats external PRs as feature requests.)_

When set to `yes`, PRs run through the same labels and states as issues, using the `gh pr` equivalents:

- **Read a PR**: `gh pr view <number>`, then `gh pr view <number> --comments` (off a TTY, `--comments` prints only the comments, not the body), and `gh pr diff <number>` for the diff.
- **List external PRs for review**: `gh api --paginate 'repos/{owner}/{repo}/pulls?state=open' --jq '.[] | select(.author_association | IN("OWNER","MEMBER","COLLABORATOR") | not) | {number, title, author: .user.login, author_association, labels: [.labels[].name]}'`.
- **Comment / label / close**: `gh pr comment`, `gh pr edit --add-label`/`--remove-label`, `gh pr close`.

GitHub shares one number space across issues and PRs, so a bare `#42` may be either: resolve with `gh pr view 42` and fall back to `gh issue view 42`.

## When a skill says "publish to the issue tracker"

Create a GitHub issue.

## When a skill says "fetch the relevant ticket"

Read it as in **Read an issue** above.

## Wayfinding operations

Used by `/wayfinder`. The **map** is a single issue with **child** issues as tickets.

- **Map**: a single issue labelled `wayfinder:map`, holding the Notes / Decisions-so-far / Fog body. `gh issue create --label wayfinder:map`.
- **Child ticket**: an issue linked to the map as a GitHub sub-issue (see **Make an issue a sub-issue of a parent**). Where sub-issues aren't enabled, add the child to a task list in the map body and put `Part of #<map>` at the top of the child body. Labels: `wayfinder:<type>` (`research`/`prototype`/`grilling`/`task`). Once claimed, the ticket is assigned to the driving dev.
- **Blocking**: see **Blocking** under Conventions.
- For the frontier, visit open children in map order and use the
  [claim check](#claiming-an-issue) with `--frontier`. Take the first
  available ticket. Claiming it is the session's first write.
- **Resolve**: `gh issue comment <n> --body "<answer>"`, then `gh issue close <n>`, then append a context pointer (gist + link) to the map's Decisions-so-far.
