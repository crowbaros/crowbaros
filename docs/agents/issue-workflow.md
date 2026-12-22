# Issue workflow

CrowbarOS uses the GitHub Project **Working on CrowbarOS** as the workflow
record. The project card's **Status** field answers where work stands. Labels
describe the issue itself.

## Statuses

| Status | Use it when |
| --- | --- |
| `Backlog` | The work remains open but is not the next thing to claim. Blocked work stays here with native `Blocked by` links. Trackers and deferred work stay here. |
| `Ready` | The issue is unassigned, unblocked, fully specified and part of the short list that can be claimed next. |
| `In progress` | A person or agent currently owns the implementation. |
| `In review` | An open pull request contains the implementation or its review is the current work. Link the pull request to the project card. |
| `Done` | The outcome is complete. Close the issue and use GitHub's close reason. |

A claim moves an issue to `In progress` and assigns the person doing the work.
Opening a pull request moves it to `In review`. Merging the pull request moves
it to `Done` and closes the issue. A stopped or abandoned effort returns to
`Backlog` and releases the assignee.

## Labels

Use labels for durable subject and scope information only.

- Keep type labels such as `bug`, `enhancement`, `documentation`,
  `accessibility` and `question`.
- Keep stable planning labels such as `tracker`, `deferred`, area labels and
  Wayfinder labels.
- Use assignees for ownership, linked pull requests for review, and native
  issue dependencies for blockers.
- Use an issue comment for a question or missing detail that needs context.
  Keep the issue in `Backlog` until it is answerable.

The following workflow labels are retired and must not be added to new or
existing issues: `needs-triage`, `needs-info`, `ready-for-agent`,
`ready-for-human`, `human-review`, `wontfix`, `duplicate` and `invalid`.
Use the project status and GitHub's close reason for those decisions.

## Claiming an issue

Run the ownership check before claiming an issue. A claim is complete only
when the issue has the correct assignee and its project card is `In progress`.
Do not claim a tracker, a blocked issue or work that is already in progress.

```sh
python3 .github/workflows/issue_check.py <number> <login>
gh issue edit <number> --repo crowbaros/crowbaros --add-assignee <login>
gh project item-edit 1 --owner crowbaros \
  --url https://github.com/crowbaros/crowbaros/issues/<number> \
  --field Status --value "In progress"
```

The check is a snapshot. Run it again before starting if another claim may
have changed the issue.

## Trackers and order

Every open issue is a sub-issue of the tracker for its area, so **Overview**
shows one row for each area. File a new issue under its tracker, set its
**Area** and put it where it belongs in the order. Keep the order table in the
tracker's description in step when you add, move or remove an issue.

## Keeping blockers current

GitHub's **Blocked by** links are the record. The project's **Blocked by**
column is a text copy of the open ones, and nothing updates it for you. Whoever
changes a blocker updates the column in the same step.

- After adding or removing a link, update the column for the blocked issue.
- After an issue closes, including when a merged pull request closes it,
  update every issue it was blocking.

This updates every open issue that `<number>` blocks. A blocker that has closed
drops out, and the column is cleared when none are left. It follows existing links,
so after removing a link, edit the column of the issue that was blocked.

```sh
number=<number>
repo=crowbaros/crowbaros
for issue in $(gh issue view "$number" --repo "$repo" --json blocking \
  --jq '.blocking.nodes[] | select(.state == "OPEN") | .number'); do
  left=$(gh issue view "$issue" --repo "$repo" --json blockedBy \
    --jq '[.blockedBy.nodes[] | select(.state == "OPEN") | "#\(.number)"] | join(", ")')
  if [ -n "$left" ]; then set -- --value "$left"; else set -- --clear; fi
  gh project item-edit 1 --owner crowbaros \
    --url "https://github.com/$repo/issues/$issue" --field "Blocked by" "$@"
done
```

An issue with no blockers left stays in `Backlog` until it belongs on the short
list. Move it to `Ready` when it is unassigned, fully specified and next in its
tracker's order.

## Finding work

Use the project views instead of an issue search for workflow questions.

- **In progress** and **In review** show current work.
- **Ready** shows the short list of unassigned work.
- **Work order** shows prioritized remaining deliveries.
- **Overview** shows top-level open work.

The search `category:planned OR category:started` is a roadmap query. It
includes backlog and future work, so it is not an active-work report.
