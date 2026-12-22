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

## Finding work

Use the project views instead of an issue search for workflow questions.

- **In progress** and **In review** show current work.
- **Ready** shows the short list of unassigned work.
- **Work order** shows prioritized remaining deliveries.
- **Overview** shows top-level open work.

The search `category:planned OR category:started` is a roadmap query. It
includes backlog and future work, so it is not an active-work report.
