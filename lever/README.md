# Lever

Lever (`crowbar-lever`) is the CrowbarOS service that drives the person's
harnesses and keeps the record of every thread.
One runs on each machine from boot as the person's account, in the launcher's
environment for apps, supervised by runit (`crowbar-lever`).

Lever listens on its surface and person sockets, verifies peer identity with
`SO_PEERCRED`, speaks Agent Client Protocol (ACP) version 1 over each child
harness's standard input and output using its own JSON-RPC 2.0 loop and the
pinned `agent-client-protocol-schema` crate (`=1.22.0`), keeps every thread in
its private SQLite database, and runs each active thread on a harness process
and [Linux control group](#thread-control-group-contract) of its own.
Lever starts a thread's harness on demand when that thread needs it and stops it
after 2 idle minutes, or 8 while the drawer shows that thread. The clock
starts once the thread's commands, listening servers and pending Claude Code
jobs have ended. A short-lived harness process answers thread-less
`models`, `efforts`, `commands`, and idle-thread `delete` queries and
stops after at most 30 seconds idle.

This workspace also holds:

- `crowbar-stub-harness` (`examples/crowbar-stub-harness/`): a scripted ACP v1
  stub harness in Rust for Lever's and `crowbar-agent`'s tests.
- [`crowbar-stub-claude`](examples/crowbar-stub-claude.rs) speaks Claude
  Code's `stream-json` protocol and writes [project transcripts](examples/crowbar-stub-claude/transcript.rs).
  The [discovery tests](tests/suite/claude_code/discovery.rs) run it in a
  temporary account outside Lever, then open and continue its session in
  Lever. These tests use synthetic data and need no sign-in.
- `crowbar-tree-driver` (`src/bin/tree_driver/`): Lever's tree bridge alone,
  for the lab's compositor check. Only an image built with the lab account
  holds it.
- [`client/`](client/README.md) (`crowbar-agent`): the person's terminal client
  of Lever's person socket.

## Build and test

From the repository root, run a single suite test by its full name with
`--exact`. This works in a fresh checkout.

```sh
python3 lever/suite.py --exact claude_code::claude_ask_user_question_supports_single_select_multi_question_and_decline
```

[The runner](suite.py) prepares GPUI, builds the suite and its example
programs together under Cargo's test profile, then runs the suite with
the arguments you gave it. All three steps share one
[reservation](../docs/architecture.md#sharing-a-machine). It keeps Cargo's
output and intermediate files in this checkout's `target/`, even when
several checkouts are configured to share a directory. Use a shorter name
without `--exact` to run every matching suite test.

For the full checks, work from `lever/` with GPUI prepared. These check
`crowbar-lever` and the terminal client as a program against it. Run the
client’s own unit tests with `cargo test -p crowbar-agent`.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The integration tests are three programs under `tests/`:

- `tests/suite/` (`--test suite`) starts `crowbar-lever` and the stubs as
  processes and speaks to Lever over its sockets. No test there runs code of
  Lever's library that waits for the test program's children.
- `tests/in_process/` (`--test in_process`) runs Lever's `Service` in the
  test's own process, against fake harnesses and a real database. That
  service waits for every ended child of its process that it did not start,
  so no test there starts a process of its own.
- `tests/terminal_client.rs` (`--test terminal_client`) runs the terminal
  client against `crowbar-lever` and `crowbar-stub-harness` over a real
  person socket.

Each of the first two has a test that holds it to its rule, so a test that
starts a process is one of `tests/suite/` and a test that runs Lever's own
service is one of `tests/in_process/`. `tests/shared/` holds what both use:
the stand-in root helper, the `crowbar` command with one action of each
kind, and the temporary folder.

Tests in the suite named `real_codex` run Lever and its bridge against the
[real Codex CLI](tests/suite/codex/real_client.rs). The other Codex tests use
a scripted app server, which can share a mistake with Lever. CI runs the
`real_codex` tests on the oldest release Lever accepts and the newest one it
was tested with. They need no account. A script on loopback stands in for the
Model. When you change how Lever starts Codex, checks its tools or offers it
the bridge, run

```sh
CROWBAR_CODEX=~/.local/bin/codex python3 suite.py --ignored real_codex
```

The real Claude Code has checks of the same kind for its
[delegates](tests/suite/codex/real_claude.rs) and its
[switches](tests/suite/switches/real_client.rs), and the real OpenCode for its
[delegates](tests/suite/codex/real_opencode.rs). Both check
[reminders and scheduled jobs](../docs/development/lever-scheduled-jobs-2026-12-26.md)
and [which schedules belong to a thread](../docs/development/lever-schedule-ownership-2026-12-26.md).
Pull requests do not run them, so run them by hand when you change
how Lever starts, checks or sets either harness:

```sh
CROWBAR_CLAUDE=~/.local/bin/claude python3 suite.py --ignored real_claude
CROWBAR_OPENCODE=/usr/local/bin/opencode python3 suite.py --ignored real_opencode
```

The first command also checks that a read-only delegate can run
[long commands and reads](tests/suite/claude_code/long_commands.rs) and leaves
none running. That test also needs Bubblewrap, socat and ripgrep. Run it when you
change what ends a read-only Claude Code session.

A workflow runs all of these every day on the latest release of each harness
and keeps an issue about what fails.
[Testing new harness releases](../docs/development/lever-harness-releases.md)
says how to accept a release and what still needs a signed-in account.

[One more](tests/suite/codex/real_copies.rs) gives the same change to all three
harnesses in one request, each in its own copy of a project. It needs the
three programs at once, so no workflow runs it:

```sh
CROWBAR_CODEX=~/.local/bin/codex CROWBAR_CLAUDE=~/.local/bin/claude CROWBAR_OPENCODE=/usr/local/bin/opencode \
  python3 suite.py --ignored three_real_harnesses
```

The [result return checks](tests/in_process/service_in_process/review_returns/README.md)
show how queued messages, Stop, independent children and restarts affect
the parent's reply. The Rust checks run in the test suite. The TLA+ model
can be explored separately.

To check the project queue after preparing GPUI, run these from the repository
root. The store tests check saved order and identity. The in-process tests use
scripted harnesses to fill one project, start another, then free a place, retry,
withdraw work, change access and restart. The copy tests register a new
subfolder, take away a place during preparation and check the files each
delegate receives. The terminal check repeats a key and reads scripted
replies as the task waits for a place, a copy or an unlock. These checks
need no account.

```sh
python3 base/capacity.py run -- cargo test --locked --all-features -p crowbar-lever --lib project_queue
python3 base/capacity.py run -- cargo test --locked --all-features -p crowbar-lever --test in_process project_queue
python3 base/capacity.py run -- cargo build --locked --all-features -p crowbar-lever --examples
python3 base/capacity.py run -- cargo test --locked --all-features -p crowbar-lever --test terminal_client repeating_a_delegate_key
```

What only the tests use of Lever's library is behind its `test-support`
feature. The tests turn it on through the package's dev-dependency on itself,
and Base builds Lever without it.

The three stubs and `terminal-client` are Cargo examples. Building Lever's
programs alone leaves them out. With Cargo 1.101, where you put the filter
matters. These commands run from `lever/` after GPUI is prepared.

| Command | What Cargo builds |
| --- | --- |
| `cargo test` or `cargo test --no-run` | The test programs and all four runnable examples |
| `cargo test -- question` | The same programs and examples. Each test program gets the filter. |
| `cargo test question` | The test programs without the examples |
| `cargo test --test suite` | The suite and Lever's binaries without the examples |
| `cargo test --test suite --examples` | The suite and test harnesses for the examples. Those harnesses cannot stand in for the programs. |

For a direct run of the suite, build the examples first with
`cargo build --locked --profile test --examples`. A test that finds a missing
example or one older than its source stops before starting it.

## Invocation

```sh
crowbar-lever \
  --state <dir> \
  --surface-socket <path> --shell-uid <uid> \
  --person-socket <path> --person-uid <uid> \
  [--settings <path>] \
  [--fulcrum-wayland-socket <path>] \
  [--cgroup-dir <path>] [--services-report <path>] [--thread-files <dir>] \
  [--idle-timeout-ms <ms>] [--stop-timeout-ms <ms>] [--wake-quiet-ms <ms>] [--discovery-debounce-ms <ms>] [--discovery-timeout-ms <ms>] [--start-again-ms <ms>] \
  [--discovery-recheck-ms <ms>] [--export-foreground-ms <ms>] [--export-timeout-ms <ms>] [--export-retry-ms <ms>] \
  [--version-deadline-ms <ms>] [--stall-deadline-ms <ms>]
```

On Base:

- `--state` is `$HOME/.local/state/crowbaros/lever`
- `--surface-socket` is `/run/crowbar-lever/surface`, for `crowbar-shell`'s UID
- `--person-socket` is `/run/user/1003/crowbar-lever/person`, for the person's UID
- `--settings` defaults to `$HOME/.config/crowbaros/lever.json` (mode `0600`)
- `--fulcrum-wayland-socket` is `/run/crowbar-trusted/agent/wayland`, Fulcrum's Wayland manager socket (`crowbar_agent_manager_v1` and `crowbar_agent_context_v1`) where Lever receives live desktop context, creates one dedicated Wayland socket per active thread, sets `WAYLAND_DISPLAY` on that thread's harness process, sends per-thread input ops and descriptor-streamed clipboard/selection reads (`crowbar_agent_ops_v1`) and captures (`ext_image_copy_capture_manager_v1`), and cleans up thread sockets and Shares on turn end, archive, delete, or exit
- `--cgroup-dir` is `/sys/fs/cgroup/crowbar-lever`, delegated to the person by
  `base/desktop/lever-run`. Lever runs under `lever` and puts harnesses in
  [thread groups](#thread-control-group-contract) under `threads`.
- `--services-report` is `/run/crowbar-monitor/services`, Base's service
  report, which `crowbar-monitor-status` writes from `sv status` every five
  seconds and the person may read. Lever reads it for a thread's wait on a
  service. Without it, such a wait is refused.
- `--thread-files` is `$HOME/.local/state/crowbaros/threads`, where a
  thread's own files are kept, one directory a thread named by its ID. Base's
  Chromium wrapper keeps a thread's Chromium profile there, and its Google
  Chrome start program a thread's Chrome profile.
  Deleting a thread removes `<thread-files>/<thread>`, after the thread's
  processes have ended; archiving keeps it. Without the option, Lever removes
  nothing there.

### Shared MCP servers

In [Studio Settings → MCP Servers](../apps/studio-settings/README.md#mcp-servers),
add a command or a Streamable HTTP address once. Every enabled server
goes to each instance unless the person leaves it out. A running harness
keeps the list it started with. Checks, discovery, temporary sessions
and delegates limited to reading get none of it. A harness can still
load its own servers. Lever does not change its files.

The person socket accepts `mcp-servers`, `check-mcp-server` and
`change-mcp-servers`. The [wire types](../libs/crowbar-protocol/src/lever/mcp_servers.rs)
carry public setup and the state of each server's keyring entry.
An edit, removal or check names the saved entry it expects. A check
starts the program or connects to the endpoint, sends `initialize`,
`notifications/initialized` and `tools/list`, following up to 64 pages
within ten seconds. It calls no tool. It reports a count or a diagnostic
without server output. **Check** also works on a disabled server.

Saving an enabled server that starts on demand makes a separate
connection to list its tools.
The setup stays saved even if discovery fails. Use **Check** to see why.
Enabling a server, confirming an import, reloading changed settings and
unlocking the desktop also request a refresh. Once a minute Lever checks
which on-demand servers need a list. It asks for one if the list is
missing, 24 hours old or the program changed. After a failed connection
or listing, it waits a day before trying that setup and program again.
Saving the server or choosing **Check** tries immediately. For a command it checks the resolved
executable and an absolute file in the first argument. Changes inside
a package or at a remote address can require **Check**.

The private directory beside the settings file, `lever.json.mcp-tools`
by default, holds up to 2,048 checked tool definitions or 4 MiB per
server. A change to setup or saved variables selects a new list. If a
refresh fails, Lever can still show the last good list for that setup.
With no list it directs the Agent to **Check** in Settings.

The default adapter answers initialization, pings and tool listings
without starting the server in the thread. It gives the harness the
saved server instructions and advertises tools only. An open adapter
keeps its list and the values it read at startup until the session ends.
If the keyring was locked, a tool call tries to read the values again.
The first tool call starts a separate server for the thread and checks
the live list. Calls can wait up to ten seconds for startup. A missing
tool gives an error. Lever refreshes the list on
`notifications/tools/list_changed` and checks again after a tool error.
It never resends a call. Stop, Stop all, archive and idle shutdown end
the corresponding adapters and local servers, even between turns. See
the [four-client startup measurements](../docs/development/lever-shared-mcp-start-2026-12-29.md).

Select **Start with each session** (`start_with_session: true` in the
setup) for a server that needs to run as soon as the harness starts
or advertise other capabilities. Lever skips automatic discovery for
these servers. Leaving the field out starts the server on demand.

The program, arguments, address and variable names are public. Put
credentials only in the separate value fields. Both Save and Import
refuse recognizable credential options, including password assignments
in connection strings. Lever cannot identify an arbitrary positional
argument as a credential.

Lever sends the harness a command to run `crowbar-lever mcp-server` and
the public setup. That process reads the keyring. For a command it
starts the program directly with a small environment and the saved
variables. For HTTP it sends the saved headers to that endpoint,
follows no redirects and accepts JSON or event streams. A remote
endpoint requires HTTPS. A local loopback endpoint can use HTTP.

Check and live sessions apply the same rules to server replies. Lever
discards standard error and masks saved values in prose. A recognized
setting such as `LOG_LEVEL=INFO` matches a whole word. It can still
appear in a tool name, a schema choice or a structured result. Lever
preserves those choices in JSON text. It checks the original text and
decoded strings for private values. It replaces only affected strings,
including field names, leaving other tokens, number formats and spacing
intact. Masking a field name leaves the same rules in place for its
children. In JSON carried inside a text result, Lever preserves an
unpaired UTF-16 escape in an untouched string. A malformed MCP
message itself still fails. Lever checks replacements again after
escaping them. A private value can match the encoded text even when
it spans an escape and the following word. Lever refuses the result
if it cannot mask that match, if a private value crosses JSON fields
or if masking would change a number or boolean.

Lever treats unknown values, paths and HTTP headers as private. It
masks a folder even inside a longer file path. In text, values shorter
than four bytes match as whole words. A tool name can include a
toolset from `X-MCP-Toolsets`, as in `list_pull_requests`. A user
label that the variable name itself supplies, as in
`POSTGRES_USER=postgres`, can appear in `postgres_query`, the shared
name, the server's own name and a recognized package name such as
`postgres-mcp` in an `npx` command. Lever requires a complete name
component and still hides those values in returned data.

Lever recognizes boolean switches and short numeric limits by their
option names and values. A setting such as `MAX_RESULTS=10` or
`X-MCP-Readonly` set to `true` can match a JSON number, boolean or
field name, a schema choice or bytes in an image. Credentials and
unknown values keep the stricter check. Lever checks base64 text and
the decoded bytes for these values. It forwards binary content intact
or refuses the result. Even a short private value can match by chance.

Lever drops a private schema default. A private value in a required
identifier, choice or resource address can make a reply unsafe to
forward. Lever reports an error for that call and keeps the command
running. It also refuses a result if masking two distinct fields in
one object would give them the same name. An unsafe question gets an
error back to the server. Reserve standard output for MCP. Malformed
output stops the command and reports the failure to waiting callers.

Over HTTP, Lever accepts JSON or server-sent events. It answers pings
while a request is pending. It forwards questions about roots, sampling
or elicitation only when the harness advertises the corresponding
capability. Check advertises none of these. Each forwarded question gets
a unique ID. Lever accepts one answer while the request and its session
are still active, and restores the server's original ID. Up to 32
questions can wait at once. A cancellation can reach the server during
a call. If an existing session expires, Lever reports the
failure and reconnects for the next request. It never replays that call.
Check what happened before deciding whether to try again.

Only use servers you trust. A server can use a value outside Lever or
encode it in a form Lever cannot recognize. Keep credentials out of
arguments and URL paths. Lever refuses recognizable credentials there,
including common password, token and key flags such as
`--dbpass`, `--password-hash` and `--sessionKeyData`. It cannot tell every
unlabelled credential from an ordinary argument. It also refuses to copy
a saved value into public settings unless the use is clear, such as
`MCP_TRANSPORT=stdio` with `--transport=stdio`, a matching log level
or port, or a digit in a package version that matches a debug switch.
Use a different public name or address if it would repeat a private value.

**Names and permissions.** The harness keeps its own `books`. The shared
copy uses a name like `lever_books_f1e2d3c4b5a6`, shown in Studio Settings,
so both can run. Lever uses the first 20 characters of the shared name
and the server's ID. That name stays the same across threads and edits
to the destination. Check the displayed name again after renaming or
recreating a server. Use the entire displayed name in each harness.
See the [calls through four harnesses](../docs/development/lever-shared-mcp-calls-2026-12-29.md).
Shared tools get the harness's ordinary MCP permissions. OpenCode gets
direct tools in its launch configuration. None inherit the Crowbar
bridge's rules for guarded tools.

Antigravity CLI uses the `permissions` lists in
`antigravity-cli/settings.json` under the instance's Gemini directory.
The desktop app's shared and project entries did not block the CLI in
the [permission checks](../docs/development/lever-shared-mcp-calls-2026-12-29.md#antigravity-permissions).
Use `mcp(lever_books_f1e2d3c4b5a6/shared_book)` with the actual registered
name, `mcp(lever_books_f1e2d3c4b5a6/*)` for its tools or `mcp(*)` for all
servers. `mcp(books/shared_book)` names the original. A wildcard for part
of a server name does not match. A CLI denial stops the call. When the
CLI asks, the thread's mode applies, including Full access answering
a one-time request. The
[per-thread name and extra rule checks](../docs/development/antigravity-full-access-2026-12-23.md)
for the Crowbar bridge apply only to that bridge.

### Import from a harness

**Import** in Studio Settings sends `preview-mcp-servers` on the person
socket. Each instance looks in its own configuration. The preview
identifies the harness, instance and source. It shows the program and
can identify a package and version for `npx`, `bunx` or `uvx`, a Docker
image, a Node or Python script name, or an HTTP address with simple
path components. It shows some option names and hides their values,
script directories and opaque path components. Unknown option names
also stay hidden. Entries that still look alike get an entry number.
Set up Docker commands that supply environment variables manually.
Check the original before sharing. Preview starts no server. Once you
confirm, Lever connects to enabled copies to list their tools. Adding
a server by hand, refreshing the list and starting a thread never
request an import.

| Harness | Where to find the original in that instance | How to stop the original starting |
| --- | --- | --- |
| Claude Code | `mcpServers` in `.claude.json` or the older `.config.json` in the Claude configuration folder | Remove the user entry with `claude mcp remove --scope user NAME` for that instance. |
| Codex | `[mcp_servers.NAME]` in `config.toml` in the Codex home | Set `enabled = false` in that table. |
| OpenCode | `mcp` in `opencode.json`, `opencode.jsonc`, the file named by `OPENCODE_CONFIG` or the inline `OPENCODE_CONFIG_CONTENT` | Set `"enabled": false` on the original entry. |
| Antigravity | `mcpServers` in `config/mcp_config.json` under the Gemini directory | Run `agy mcp disable NAME` for that instance. |

Import supports direct commands with literal environment variables
and Streamable HTTP addresses with literal headers. It keeps the on
or off switch and puts every value in the keyring. Keep project-only
entries, sign-ins and tool restrictions in the harness. Lever skips
unsupported options, file and variable references, and symbolic links.
It reads up to 2 MiB per file, 8 MiB in all and 256 entries. Matching
ignores case in HTTP header names. Command variables are case-sensitive.
If a saved server needs the keyring to compare its values, unlocking
it does not invalidate a selection of unrelated entries.

**Import selected** sends `import-mcp-servers` with the preview ID and
the entries and shared names the person chose. Lever confirms the
preview still matches before saving. Import leaves every original in
place. Check the shared copy before disabling the original to recover
its memory. Existing threads can keep both until they next start.

### Harness instances and settings file

Lever reads its harness instances and new-thread start settings from
`~/.config/crowbaros/lever.json` (or `--settings <path>`) and watches the file
with `inotify`.
Harness instances are never passed on Lever's command line.

- **Fresh-install defaults.** When the settings file does not exist, Lever
  starts with four built-in instances. OpenCode (`id: "opencode"`,
  `kind: "opencode"`, `/usr/local/bin/opencode` with `["acp"]`) starts on.
  Claude Code (`claude-code`, `~/.local/bin/claude`), Codex
  (`builtin-codex`, `~/.local/bin/codex`) and Antigravity
  (`builtin-antigravity`, `agy acp`) start off. If a custom instance already
  uses the ID for Codex or Antigravity, the built-in gets a numbered suffix.
  The person's existing selection stays in place. Built-ins can be edited,
  switched off, or reset to defaults, and can never be removed.
- **Kinds.** Lever runs `opencode` (OpenCode over ACP with its
  config/discovery extensions, in [`src/opencode/`](src/opencode/mod.rs)),
  `claude-code` (Claude Code over its native `stream-json` stdio protocol in
  [`src/claude/`](src/claude/mod.rs)),
  `codex` (native app-server over stdio in [`src/codex/`](src/codex/mod.rs)),
  `antigravity` (Antigravity CLI over ACP in
  [`src/antigravity/`](src/antigravity/mod.rs)),
  and `acp` (any generic ACP v1 command, in [`src/acp/`](src/acp/mod.rs)).
  Each adapter owns a `HARNESS_SPEC` (`HarnessKindSpec` in
  [`src/harness.rs`](src/harness.rs)) describing its defaults, sign-in and
  version probes, title timing, startup sweep, and spawner;
  [`src/factory.rs`](src/factory.rs) maps a `HarnessKind` (carried on
  `HarnessConfig`) to its description and discoverer in one `match`
  (`describe`, `ALL_HARNESS_SPECS`), while Lever's core asks that description
  and names no kind or adapter module. Adding a kind takes an adapter module
  with its `HARNESS_SPEC` and registering it in `src/factory.rs`.
- **Suggest next message** starts on for every instance. Switch it off
  under **Harnesses → Models** in Lever Settings or set
  `"prompt_suggestions": false` on the instance. Predictions may use extra
  tokens. Changing the setting lets running work finish before the harness
  restarts on demand. Lever starts a delegate's harness with suggestions
  off, even when the delegate has its parent's access. If the person
  makes that thread independent, its next start follows the instance
  setting unless the thread is read-only.
  - Codex samples the completed turn at low effort with `thread/sample`.
    A new prompt or Stop cancels an outstanding sample. An older
    app-server can decline the request without affecting the answer.
  - Claude Code receives `promptSuggestions` at initialization and can
    return a prediction after the result. The setting covers the session.
    Claude Code can still predict a message after an automatic turn in
    the person's thread. Lever discards that prediction.
  - Lever advertises `session.promptSuggestions` over ACP. A harness can
    replace or withdraw its list, and Lever takes the first plain-text
    suggestion. ACP identifies the session only, so Lever associates
    updates with the latest prompt in that session. The bundled
    OpenCode 2.4.5 does not send this update.
  - Only a successful, ordinary turn from the person can offer a hint.
    The queue keeps whether the person sent a message, including
    across a restart. A pending message, a task in progress or a Stop
    takes precedence. Lever starts no separate session for predictions
    and keeps them out of the record.
- **Background compaction.** In Lever Settings, open **Harnesses**, choose an
  instance and open **Models**. The optional `background_compaction` setting
  applies to that instance. Summarizing uses tokens, sometimes even when
  the thread never fills. Lever keeps the original thread record in SQLite.
  The harness manages the summary and its own session history.
  - **Codex** and **OpenCode** can prepare summaries while a turn runs.
    **Default** omits the override. **On** and **Off** set Codex's experimental
    `features.async_compaction` or OpenCode's `compaction.background` on
    the next harness start or resume. Running work finishes first. Lever
    waits for a supported Codex version or OpenCode 2.3.1 or later before
    sending the override. A session started during the version check can
    finish its turn and picks up the override on its next start.
    OpenCode's `compaction.auto: false` still disables automatic compaction.
  - **Claude Code** and **Antigravity** can compact between turns. This is
    off by default. When on, Lever waits for 30 seconds of idle time after
    a successful turn from the person. The live session must offer
    `/compact` and report at least 80% of its limit in use. Claude Code
    supplies its enabled auto-compact threshold through `get_context_usage`.
    Antigravity supplies its window size through ACP. A missing threshold
    or disabled auto-compaction in Claude prevents an automatic request.
    Lever checks for pending work and a matching thread, session, Model and
    turn before sending `/compact` alone. It never starts a harness to do
    this. If the thread is busy or Lever can tell that its idle connection
    is lost, it skips that attempt. Stop cancels a pending request or
    stops one in progress. A new message during compaction waits for it
    to finish. Before scheduling another compaction on that session,
    Lever waits for a usage report below the threshold. Lever records
    the attempt with the session in SQLite so this hold survives a restart.
- **Antigravity.** Select Antigravity in Lever Settings. If you already have
  `agy`, set the program path if needed and switch the instance on. Otherwise
  choose **Install** and confirm the download. The
  [Antigravity CLI recipe](../libs/crowbar-actions/recipes/antigravity-cli.toml)
  checks the download against Google's SHA-512 checksum. Lever Settings
  selects `~/.local/bin/agy` and switches the instance on if its settings
  stayed the same during the download. To install from
  a terminal, run `crowbar vendor-apps install antigravity-cli`, then
  switch the instance on yourself. Choose **Sign in** or run
  `crowbar-agent login --harness builtin-antigravity`. Substitute your
  instance's ID if it differs. Both run `agy acp --login` with the same
  folder as a turn. Lever can use an existing CLI sign-in. Starting a new
  sign-in through Lever has been checked up to the browser link.
  Lever asks `agy login --status` and reports `signed-in` or
  `not-signed-in`, without the account's name. This status is for you to
  see and never holds work back. Lever still starts threads, delegated tasks
  and images, and a thread shows the CLI's own refusal. The CLI also says it
  is not signed in when it cannot read the keyring. So Lever asks only while the
  keyring is unlocked, and takes the answer only when the CLI reports no
  other trouble. An older CLI without `--status`, a check longer than three
  seconds or a failed one leaves the instance `ready`, shown as
  **Installed**. The command reads
  the CLI's usual folder, which can hold a different sign-in file or
  settings from the instance's own. So an instance with its own folder is
  never `not-signed-in`, and is `signed-in` only when neither folder holds a
  sign-in file or picks a credential in `antigravity-cli/settings.json`.
  Lever also leaves an instance `ready` when its `args` hold anything but
  `acp`, `--stdio`, `--sandbox` and `--disable-telemetry`, since others can
  pick another folder or sign-in. When an instance marked `not-signed-in`
  opens a session or lists its Models, Lever asks the CLI again to correct
  the status.
  If a session asks for authentication, run the login
  command Lever shows for that instance or choose **Sign in** in Lever
  Settings. Refresh Models and retry the message in the same thread.
  See the [sign-in recovery checks](../docs/development/antigravity-sign-in-2026-12-12.md).
- **Antigravity folders.** The built-in uses the CLI's usual folder. Each
  added instance defaults to `~/.config/crowbaros/harnesses/<id>`. Lever
  passes the folder as `--gemini-dir`. The folders keep separate session
  lists and can share a sign-in through the desktop keyring. Check the
  account in Antigravity before sending work to another instance.
  Changing an instance's folder prevents it from loading sessions saved
  in the old folder. Restore that folder to resume those sessions.
  With the built-in instance enabled, a conversation started by running
  `agy` in a terminal appears as a thread. Open it to load its history
  or send a message to continue it in the same project. See the
  [terminal session checks](../docs/development/antigravity-discovery-2026-12-12.md).
  Keep the launch arguments empty or use `acp` with optional `--stdio`,
  `--disable-telemetry` and `--sandbox`. Use **Config folder** for the path.
- **Choose access.** When the harness or Model cannot use Auto, the
  message box keeps the draft and shows the reason. Open the mode picker
  and choose an available mode. If the harness refuses Auto as the turn
  starts, the thread holds the message and shows the same choice. Use
  Alt and the number shown on the choice, or type the answer printed by
  `crowbar-agent`. To answer from another terminal, use
  `crowbar-agent --resume THREAD --answer REQUEST ask-first` when
  `ask-first` is offered. Only a choice marked **remember**, such as
  `remember-ask-first`, also applies to new threads on this instance.
  Clear it on the harness's Setup page in Lever Settings.
  The message waits through a Lever restart. Clipboard and visual Shares
  stay in memory. If Lever restarts before sending one, the message stays
  unsent and the thread asks you to attach the Share again.
  Stop withdraws the request.
  A reminder waits with the same mark. A launch or delegate that cannot
  get Auto stops with the reason. See the
  [Auto compatibility checks](../docs/development/lever-access-2026-12-28.md).
- **Antigravity modes.** Lever shows only recognized modes from the
  session. Ask first maps to `default`, Accept edits to `accept-edits`,
  Auto to `auto` and Plan to `plan`. The CLI enforces its permission settings.
  Auto runs shell commands without asking, in the CLI's terminal sandbox.
  Accept edits changes files in the workspace without asking and requests
  permission for a shell command. For a command request Lever shows the full
  command line when the CLI supplies it. A warning from the CLI appears with
  the choice it applies to in the drawer and the terminal.
  Lever waits for the selected mode before sending a prompt. A separate
  session for writing a title must report Ask first or Lever keeps the
  existing title. Plan alone gives no OS guarantee of read-only access. See the
  [ACP compatibility checks](../docs/development/antigravity-acp-2026-12-11.md)
  and [signed-in checks](../docs/development/antigravity-authenticated-2026-12-12.md).
- **Antigravity Full access.** The CLI reports no such mode, so Lever
  provides it. The session runs in `accept-edits`, and Lever answers each of
  the thread's requests with the CLI's one-time choice. It never picks an
  "always" choice. A request with no one-time choice, a question from the
  Agent and the CLI's own image generator still wait for the person. Lever's
  `generate_image` runs directly, as Full access does elsewhere, and keeps its
  own checks. Acts as root still ask, and Shares are still required.
  Each thread keeps its own mode, and a new one follows the default. Lever
  answers only while the saved mode and the mode the CLI confirmed are both
  Full access and no change of mode or move is pending. A request that arrives
  while a turn still sets its session, Model, effort or mode waits for the
  person. A change of mode decides the next request. It never answers one that is
  already waiting for the person. If the CLI leaves `accept-edits` by itself,
  the thread takes the mode the CLI reports, or Ask first when Lever does not
  recognize it, until the person chooses Full access again. If that happens
  while a move is pending, the destination keeps its chosen mode, and
  cancelling the move returns to the mode the CLI reported.
  Full access also answers a request that an `ask` rule for a command or a file
  in the CLI's own settings raises. A `deny` rule there still applies and makes
  no request, except one for `mcp(crowbar/...)`, which does not match Lever's
  server. See Crowbar tools in Antigravity below. Commands run outside
  the terminal sandbox unless `--sandbox` is in the launch arguments or the
  CLI's settings turn it on. With the sandbox on, Lever still allows a command
  that asks to run outside it. See the
  [Full access checks](../docs/development/antigravity-full-access-2026-12-23.md).
- **Crowbar tools in Antigravity.** In Ask first, Accept edits and Auto,
  Lever answers the CLI's request for a Crowbar tool that only reads or that
  Fulcrum guards, as it does for Claude Code. Any other Crowbar tool asks, and
  the request shows its arguments. In Plan they all ask.
  The CLI lets another server in its settings take the name `crowbar`.
  Lever therefore names its own `crowbar_` with a suffix for the thread and
  recognizes only that name. The CLI's rules for `mcp(crowbar/...)` do not
  match it, and no wildcard for part of the name does. Lever therefore reads
  the `deny` and `ask` rules in the config folder's
  `antigravity-cli/settings.json`. When one for `crowbar` or for every server
  (`mcp(*)`) names a tool, Lever leaves every request for that tool to the
  person, in Full access too. With no such file there are no rules to follow.
  If the file is there and Lever cannot read it, every Crowbar tool waits for
  the person.
  Lever reads no other rules. The CLI's `/permissions` can also save one in
  its shared `config/config.json` or in a project. A rule for `crowbar` saved
  there has no effect: the CLI no longer matches it to Lever's server, and
  Lever does not see it. Rules for `mcp(*)` do match Lever's server. `deny`
  stops every MCP tool, `ask` in `settings.json` makes every Crowbar tool wait
  for the person, and `allow` lets the CLI run them all with no request.
- **Antigravity questions.** The drawer and terminal can answer the CLI's
  ordinary `ask_question` forms. Pick one or more choices as offered, type
  a different answer or skip the whole request. Stop withdraws the question.
  Lever saves each answer in full with its question in the thread. Keep
  private information out of it. The request's title is `Question` when the
  form's message is the CLI's own count of questions, and the message when
  it says more.
  Lever only accepts a form from a pending question tool on the live turn.
  It cancels URL requests, unsupported forms and ambiguous choices, including
  multi-select labels containing commas. See the
  [question checks](../docs/development/antigravity-questions-2026-12-12.md).
- **Antigravity workers.** The thread shows when the CLI starts a
  subagent, adds or stops a Swarm worker, checks Swarm status, or reads,
  posts to or waits for the board. Open a launch act to read the
  assignment or the CLI's output if it supplied one.
  A completed launch means the CLI finished starting the worker.
  The worker can still be busy.

  During a live turn with Antigravity 1.5 or later, Lever matches each launch
  against the CLI's local records in that instance's config folder.
  Open the subagent in the thread to see the assignment, acts, requests
  and report. You can answer a worker's questions and see the exact
  command it wants to run. Stop applies to the whole turn, including
  its workers. From Stop until the next prompt, Lever rejects new worker
  calls and permission requests. It accepts results for the current calls
  until the prompt ends, then marks unfinished worker acts as failed.
  A worker tool update needs a matching call or permission request
  from the current prompt.

  A worker stays open until the parent prompt ends. Done means Lever
  found a report to the parent or a new post by that worker on the
  Swarm board. If the turn ends without a visible report, the row says
  so. When Lever cannot match a launch, the acts and requests stay
  with the parent. If [a worker returns on a later turn](../docs/development/antigravity-returning-worker-2026-12-12.md),
  its acts appear on the current turn and its requests say “Worker
  from an earlier turn”. The earlier row stays closed. The CLI can
  omit worker activity when Lever imports a terminal session. See the
  [launch checks](../docs/development/antigravity-workers-2026-12-12.md)
  and [worker requests and reports](../docs/development/antigravity-worker-rows-2026-12-12.md).
- **Codex.** Use Codex CLI 0.177.0 or later. The install recipe follows its
  latest release. Lever does not refuse a version for being new. If one stops
  offering something Lever uses, such as planning, Fast, compaction or native
  forks, only that turns off, and the thread says so. A read-only session has
  to confirm that every feature Lever does not know is off before it gets
  a brief. See the [version checks](../docs/development/lever-codex-versions-2026-12-23.md)
  and how [new releases are tested](../docs/development/lever-harness-releases.md).
  OpenCode remains the only harness installed with Base.
  Pick a separate config folder for each account. Lever uses that home for
  login, readiness checks, history, skills and turns. Codex owns credentials.
  A Model list alone does not prove that the account is ready. The account
  check, discovery and sessions use the instance's keyring values. The login
  command runs in the same home with the public launch settings. It leaves
  stored credentials in the keyring. Lever binds a session to its instance,
  store and the user and workspace identifiers Codex reports. If they change,
  switch back to the original instance and account before continuing.
  Codex [shares the MCP session ID with its native subagents](../docs/development/lever-review-harnesses-2026-12-12.md#who-made-the-call).
  Lever requires the caller's `_meta.threadId` on every Codex tool call to
  the CrowbarOS bridge. A request from a working subagent appears on that
  subagent's row. A missing, unknown or finished caller cannot raise a
  request in the parent's name.
- **Access in Codex.** Explicit access in `config.toml` takes precedence
  over the built-in Auto default. A choice saved in Lever takes precedence
  over the file. The drawer and Lever Settings name
  `config.toml` when it supplies the mode. Pick **Auto** to let Codex write
  in the workspace and temporary folders with restricted network access.
  [Codex reviews requests for more access](../docs/development/lever-codex-auto-2026-12-28.md).
  Auto is available wherever the Codex policy allows it, even if the
  instance has no access settings. Read only can run commands. Look at the
  mode's description for network access, writable folders and approval rules.
  Lever checks the policy before loading the session and again before each
  prompt. A policy that cannot be verified, such as extra writable roots or
  a custom permission profile, may require continuing directly in Codex.
  Finish private questions there too. Lever records ordinary questions
  with their answers, including those a Codex subagent asks. When you
  reopen an older thread, Lever leaves out the pending action that stood
  for the question. The saved thread stays intact.
  In Lever Settings the person can change the instance's own access for new
  threads and for Codex in the terminal. Existing threads keep their access.
  If the person changes the file outside Lever, a thread, Side, fork or
  delegate keeps its access while Codex allows at
  least as much by default as it did at the thread's last message. One that
  has had no message yet goes by the default at the last message of the thread
  it came from, and nothing that happens to that thread later changes this.
  Codex can raise its own default: it marks a repository as trusted when a
  session that may write there begins. That neither widens a thread nor makes
  the person choose again. If the default becomes stricter, a thread whose
  access the new default still covers goes on unchanged. Otherwise a delegate
  stops before its brief is sent, and any other thread goes on with the
  stricter access or, where the two can't be compared, asks the person to
  choose. A mode the person picks in a thread holds for its next message
  whatever the default is. Once Codex has confirmed it, the thread follows the
  same rule as any other. A mode named with a message is for that message. It
  waits with the message and leaves nothing on the thread if Codex takes the
  message into the running turn or it never begins a turn. Picking a mode in
  the thread or moving it replaces the modes of the messages that wait. Making
  it independent replaces those that allow more than the thread keeps. Moving
  to another instance or harness starts afresh. An access that Codex's
  requirements rule out is never used.
- **Terminal sessions.** Enabled instances list top-level Codex CLI sessions
  for the current account. Opening one reads its history without loading it
  for work. Close a competing writer and choose access before continuing.
  The Codex daemon may keep a session open after the terminal closes. Wait
  for it to release the session or, once all its other work has finished,
  run `codex app-server daemon stop` with that instance’s `CODEX_HOME`.
  If a session is missing, verify the account before accepting a new session
  with history. Archiving hides a thread. Deleting its Lever record leaves
  the native Codex history in place.
- **Multiple instances and OpenCode isolation.** Several instances — including
  several of the same kind — run concurrently. For an OpenCode instance given
  its own `config_dir`, Lever sets `OPENCODE_CONFIG_DIR=<config_dir>` along
  with `XDG_DATA_HOME=<config_dir>/data`, `XDG_STATE_HOME=<config_dir>/state`,
  and `XDG_CACHE_HOME=<config_dir>/cache` (unless explicitly overridden in
  `env`), because OpenCode 2.4.x stores both its session database and account
  credentials in `$XDG_DATA_HOME/opencode/opencode.db` and its server state in
  `$XDG_STATE_HOME/opencode/service.json`. Each OpenCode instance keeps its own
  sign-in and sessions.
- **Live reload and bad files.** Changes written to `lever.json` apply without
  restarting Lever. Lever follows symbolic links in the path and checks the
  file again when a folder is replaced or access to it returns.
  A change to how an instance starts takes effect at the next
  process Lever starts for that instance and never stops a running turn. If
  the file is unreadable or invalid, Lever keeps its last good settings in
  place and reports why in `settings_error` on `status` and `instances`.
  If the file disappears while Lever is running, Lever reports that it is
  missing and keeps the last good settings. Settings edits and reports that
  need the original folder’s harness limits wait for a valid file. Restore the
  file to keep your choices or restart Lever without it to use the defaults.
  New work uses the last valid CPU and memory limits. A corrected file
  reapplies them to running projects even when the values are unchanged.
  When Lever starts with an unreadable file and has no valid settings,
  Activity reports the limits as unknown.
- **Instance states.** Lever probes instances at startup, after file changes,
  and on `check-instances`. When Lever has no local sign-in for Codex
  or Claude Code, `status` and updates to subscribers say
  `checking-sign-in` during the first account check. This can also
  happen after unlocking the keyring. A routine refresh keeps the last
  answer while it runs. If the check returns no answer, Lever keeps the
  last answer the harness gave for the same launch settings and set of
  keys, including an explicit sign-out. Starting a session or reading
  Models can give Lever a fresh account answer. Changing the permission
  mode cannot restore an earlier sign-in. A local file cannot replace a
  name the harness reported or supply one it left out. If Lever relies on
  local credentials alone, it looks for them again on each check.
  Changing how the instance starts, adding or removing a key in the keyring,
  or replacing a keyring value in Lever Settings calls for a fresh check.
  An older session cannot answer it.
  Without a known sign-in or local evidence of one, a check that gets no
  answer gives `sign-in-unknown`. Choose **Check harnesses** in Lever
  Settings to ask again. Lever holds off on new work for this instance.
  You can still read thread history, change Codex access and steer a turn
  already under way if its harness supports steering.
  The other settled states are `off`,
  `not-installed`, `not-signed-in`, `signed-in`, `ready` (for generic ACP
  commands, and Antigravity while its
  sign-in is not known), `locked`, or `unsupported-version` (with the
  observed version). It probes the instances side by side and sends each
  result to subscribers as it arrives, so a slow one does not put off the
  others. The reply to `instances` or `check-instances` waits for them all.
  Each instance also says whether its program was found (`installed`), an
  instance that is `off` included, so Lever Settings can offer to install
  it. A program installed at a terminal shows at the next look and switches
  nothing on. A Claude Code instance whose `ANTHROPIC_API_KEY`,
  `ANTHROPIC_AUTH_TOKEN`, or `CLAUDE_CODE_OAUTH_TOKEN` is set in the keyring
  is `signed-in`, though Lever's probe runs without the value.
- **Sensitive environment variables in the keyring.** An instance's
  `sensitive_env` array in `lever.json` lists variable names alone; their
  values live in the person's keyring through the Freedesktop Secret Service
  (`org.freedesktop.secrets`, attributes `crowbaros=lever-env`,
  `instance=<id>`, `variable=<name>`). Lever never logs, prints, persists in
  SQLite, or returns a sensitive value once saved, and reads values from the
  keyring only when starting a process for that instance. While the keyring
  is locked, any enabled instance declaring `sensitive_env` reports state
  `locked` (`keyring_locked: true` on the person socket), starts no thread,
  and refuses `send`, `models`, `efforts`, `commands`, and secret mutations
  with `locked`. Lever watches the session bus for `org.freedesktop.secrets`
  ownership and collection lock changes (and Fulcrum desktop unlocks) so a
  locked instance recovers automatically at unlock without restarting Lever.
  Lever then asks Antigravity for its sign-in. It also checks Codex
  and Claude Code instances whose private variables became available.
  Removing a sensitive variable, removing an instance, or resetting a built-in
  instance removes its values from the keyring.
- **Per-thread instance, moves, and refusals.** Each thread records its target
  instance (`harness_instance`), active session owner (`session_instance`),
  session `continuation_key`, and harness name in SQLite. Sending to a thread
  whose target instance was switched off (`instance-off`) or removed
  (`instance-removed`) is refused with why while the thread stays in the record
  and remains readable; its pending waits and queued messages stay intact and
  quiet until the instance becomes runnable again or the thread is moved to a
  runnable instance. Moving a thread between turns (`set-model` with `instance`,
  or `send` with `instance` on an idle thread) commits lazily on the next turn:
  - Picking another instance before sending records a pending move without
    touching the old harness process; picking the original `session_instance`
    cancels the pending move and restores the pre-move mode and effort with no
    session loss or move record.
  - When Lever cannot establish that a move keeps or tightens access, the
    person must choose access. Effort is kept if
    supported, cleared if unsupported, or held tentatively while a background
    effort probe runs.
  - When the parent has [outstanding tasks](#moving-a-parent), a wait or
    group report cannot start the move. The person sends the next message.
  - On the next turn, Lever stops the old harness
    slot and resets session-scoped state (capture sessions, MCP tokens, thread
    commands) while keeping `cwd`, shares, waits,
    and the Agent's workspace intact. Instances sharing a per-adapter
    `continuation_key` resume the same session ID when possible. They get
    current assignments without repeating the thread history. Codex
    requires a choice before recovery. Non-shared moves retire the old
    session (recording its `continuation_key` so peer-group discovery never
    re-lists it, even after the old instance is removed) and start a fresh
    session with a 64 KiB
    `<thread-history>` handoff (deferred past harness slash commands and
    preserved across failed or stopped undelivered turns). Deleting a moved
    thread deletes retired sessions across all prior runnable instances,
    warning and skipping any prior instance that is off or removed.
  - Unloaded discovered threads (`needs_history`) skip pre-loading when moving
    across a shared `continuation_key`; non-shared moves pre-load via the old
    instance when runnable, or refuse with `needs-history` when it is off or
    removed.
  - For a new thread, an explicit choice takes priority over the
    [project's starting choices](#set-project-start), then `new_thread`
    and the person's compatible `last_pick` saved in SQLite. If the folder
    lacks the Model from `new_thread` or `last_pick`, use the folder's
    default. An unavailable explicit or project choice needs a decision
    before starting. Existing threads keep their own choices.
- **Delegation.** In Lever Settings, choose **When to delegate** under
  **Threads**. `delegation.when` is `whenever-useful` by default. Choose
  `ask-before-delegating` to require confirmation or `only-when-i-ask` to
  require an explicit request. A skill cannot broaden those permissions.
  Each instance's **Allow delegation** switch controls whether it may take
  tasks. Turning it off puts its ID in `delegation.disabled`, where it
  stays even if the instance is removed and added again. Ordinary threads
  and native subagents are unaffected. The default settings omit `delegation`.
  `delegation.levels` (1 to 5, 3 by default) and `delegation.active` (1 to 16, 8
  by default) [limit a branch](#passing-work-on). `delegation.per_project`
  (1 to 16, 8 by default) sets the [places shared by all parents in a
  project](#waiting-for-a-project-place). `delegation.project_limits` maps
  project IDs to their own limits in the same range. Choose **Delegates per
  project** under **Threads**, or **Delegates at once** under **Projects**
  for one project. Reset it there with **Use Lever Settings**. Lever omits
  defaults and the empty map. It refuses values outside these ranges.
  The [list of targets](#delegate-targets) shows these choices. It starts no work.
- **Resource limits per project.** The CPU and memory choices under
  **Threads** are defaults. **Projects** offers separate overrides and
  **Use Lever Settings** for each one. The initial choices are unlimited.
  In `delegation.resources`, `cpu_percent` and `memory_mib` each have a
  `default` and a `projects` map keyed by project ID. A choice is
  `"unlimited"` or `{"maximum":100}`. CPU uses a percentage of one core
  from 1 to 100000. Memory uses MiB from 64 to 4194304. A project override
  can remove a limit while leaving the other resource and other projects
  alone. Use [Activity](#inspect-activity) to check ownership, enforcement
  and usage.
- **Project limits.** A folder and its subfolders can be limited to named
  harness instances. Every matching limit applies, including a folder entered
  through one symbolic link and left through another. An empty `allowed`
  list rules out every harness.
  A project cannot enable a harness or override **Allow delegation**.
  Removing a harness through Lever removes its ID from every project's
  list. Adding it again gives it no place on those lists. A thread cannot
  remove a harness on a list. When editing the file by hand, remove its ID
  from every list too. Lever rejects lists with unknown IDs.
  Project delegation requires at least version 2 of the settings file.
  [Capability choices](#providers-and-image-generation) can require a later
  version. Lever writes the lowest version that covers every setting.
  Lever accepts up to 32 absolute folder paths. Use the real folder name
  to keep a rule tied to that location if a link changes.
  Lever checks folders in the background while it lists targets. If a
  check takes more than five seconds or the limits differ when it finishes,
  Lever offers no Models. These limits do not isolate files from other
  programs running as the person.
- **This machine.** `machine` is the label its definitions have in the
  [Agent's home](#personal-instructions-and-skills), such as `"desk"`. It
  has the same form as an instance ID. Leave it out to use none.
- **Titles.** `titles` names the harness instance and Model that write a
  thread's title, as `{instance, model}`. It is left out of the file while
  nothing is set, and is cleared when its instance is removed. See
  [`regenerate-title`](#rename-regenerate-title-mark-unread-seen-and-transcript).

A thread gets its own harness on demand. Its idle clock runs while it has
no working turn, working subagent, command in the background, listening
server, pending Claude Code job, waiting request or pending Model or mode
change. Lever stops it after `--idle-timeout-ms` (default `120000`,
2 minutes), or four times that long while the drawer shows that thread.
Changing the view leaves the clock
where it was. On the next message Lever starts a fresh harness if needed
and picks the session up again via `session/load`.

Claude Code and Codex can keep TCP connections open between turns.
Before sending the next message, including another assignment to the
same ordinary child, Lever asks Linux about each remote connection the
harness held while idle. It restarts the harness only when every
established connection has lost its route out or its local address for
replies, and each peer has a replacement route from a different address.
For a display or window Share, Lever checks whether the harness is
idle again after the capture finishes. Time spent waiting for a late
report still counts during the capture. New work restarts that wait
when it ends. Lever verifies the live endpoints
before stopping the harness. It keeps the harness if any connection
survives, a new one appears, work is still underway or the evidence
is incomplete. It never resends a message for a network change.

Lever checks up to eight established remote connections and 256 file
descriptors. Reading both TCP tables together gets one second in the
background and 15 ms at each check before a send. Lever checks the
clock between rows and rejects tables larger than 256 KiB. If the IPv6
table is missing, Lever checks IPv4 alone only when Linux confirms
`ipv6.disable=1`.

A VPN or split route can leave the old address and route usable as far
as Linux can tell while dropping packets elsewhere. Lever cannot detect
that loss. The harness may still wait for the connection to time out.
See the [first measurements](../docs/development/lever-network-changes-2026-12-29.md),
the [follow-up with multiple peers and split routes](../docs/development/lever-idle-connections-2026-12-29.md)
at `870ba44cfc` and `bc4f884cc7` (15 ms per scan, including in the background)
and [how to repeat the check](../lab/void/README.md#time-a-message-after-a-network-change).

On the surface socket, `{"op":"drawer-thread","thread":"t-..."}` tells Lever
which thread the drawer shows. It replies `{"reply":"ok"}`. Send `null` for
the thread when the drawer closes or shows something else. Each connection
holds one view until it changes or disconnects. This starts no harness and
leaves unread marks alone. The separate harness for queries such as `models`,
`efforts`, `commands` and deleting an idle thread's session stops after at most
`min(--idle-timeout-ms, 30000)` idle.

A command can outlive the turn that started it. The drawer shows what is
running above the message box. **Stop** beside a command stops just that
command. Open **Details** to choose one when several are running. The
terminal shows [`crowbar-agent stop-command THREAD ACT`](#stop-command)
beside each one. The result stays on the original turn, under the helper
when it ran the command. A command that ends on Stop is `stopped`. A
nonzero exit is `failed` and shows the exit code when available. Resuming
the thread also shows that result.
See the [command lifetime check](../docs/development/lever-command-lifetime-2026-12-26.md).

- Codex gives a running command a process ID of its own. Lever matches
  the session, turn, item and process on completion. A Stop can name the
  process with `thread/backgroundTerminals/terminate`.
- Claude Code can start a shell task in the background or move it there
  as it runs. Lever follows that task to its notification.
- OpenCode can report a completed shell call with a process still running.
  Lever checks the reported process against the thread's processes and
  follows it by its Linux process descriptor.

To check Stop with the three installed harnesses, set `CROWBAR_CODEX`,
`CROWBAR_CLAUDE` and `CROWBAR_OPENCODE` to their executables. Run the
scripted checks from the repository root. Each starts a pipeline with a
listening server and a command without a socket. It stops the pipeline
through the person socket and checks that the port closes. The other
command runs on. The check reads its exit code and waits for the idle
harness to stop.

```sh
python3 lever/suite.py --ignored --test-threads=1 command_without_a_socket
```

A command can also leave a server behind. A worker checks the thread's
control group, or its recorded process group and descendants on the
fallback. It matches listening TCP and Unix sockets to the processes
that own them. Workers sharing a socket appear as one server unless
Lever has verified that they belong to separate commands. A listener
found before OpenCode reports its shell joins that command once Lever
verifies the shell and its children. It keeps any Stop already in progress.
If the shell exits while Lever checks the processes, the listener
keeps the helper that started it. Stop can follow the checked chain
to a worker even if its parent has already exited. When a command leads
its own process group, Lever checks for workers left in that group at
shutdown. It checks the session and the leader’s start time. A worker
already traced to a different command stays with that command, even
when the two share a process group and the worker’s parent exits.
Lever shows a TCP port or says the server uses a local socket, keeping the
socket path private. It follows the server as workers and sockets change.
A worker inherits its parent's turn. A process first seen after another
message arrives still belongs to the turn that started it.

Codex and Claude Code identify tasks by their own IDs. When the
arguments of a command match just one private terminal session on that
turn and its leader still runs directly under the harness, the command
also stands for its listener. Lever compares the arguments in memory.
For scripts it also checks the script name and arguments after a shell,
Python, Node, Ruby or Perl interpreter. For a command like `npm run dev` it
can also recognize the process title that npm writes. Only the harness
can stop a task by its ID. A server that outlives the command, starts a
separate session or has no clear match gets its own **Stop**. Lever checks
again as a task ends to confirm that its server is still running.

A command left to Lever as its parent also counts when it runs without
a socket. A server started by a tool in the thread counts even if the
harness reports no shell command. That includes a listener started by
an external MCP tool. The harness itself, OpenCode's private terminal
daemon and Lever's MCP bridge never count. A Stop of the thread ends these
processes together. Deleting a thread with work still running requires
stopping it first.

The [OpenCode listener checks](tests/suite/codex/running_commands.rs)
run a shell that starts a server and exits. Set `CROWBAR_OPENCODE` to
the installed binary and run
`python3 lever/suite.py --ignored opencode_keeps_a_listener`
where a control group is delegated. The release sandbox has no delegated
group and runs the fallback check with the `real_opencode` filter.
A control group identifies the server even if it starts a new
session. On the fallback, Lever can still follow a child it adopts in a
private session whose leader runs under the harness. It cannot attribute
a process that has left the tree, the recorded process group and those
sessions.

Stopping a harness closes its standard input and returns to Lever's loop at
once, so no peer waits on it. Lever sees the harness to its end on later wakes:
it sends `SIGTERM` if the harness has not ended 200 ms after its input closed,
kills it 500 ms after that, and logs how it ended. A thread's fresh harness
starts, and its session opens, only once the harness before it on that thread
has gone. Until then Lever holds the turn, history load, or delete that needs
it and goes on answering its peers, then starts the harness on the wake that
sees the old one end. Lever told to stop exits only once every harness it
stopped has gone.

Between two calls to `poll`, harness cleanup shares one view of the
[process tree](src/sys/process.rs). It reads the top of `/proc` only
when needed, at most once. Before sending signals Lever rechecks process
identities and follows child lists where Linux provides them.

On the process-group fallback, if Linux exposes no child lists, Lever
holds the parent still until a fresh scan can find a late child, even
one that changed process group. Lever checks on later wakes whether
the processes have stopped, with a 200 ms deadline. If the original
group survives the kill, Lever tries again after 50, 100, 200, 400 and
800 ms. Each time it checks the group's identity and spares other
harnesses and workers.

Lever keeps an idle harness's remaining processes within reach of Stop
and archive. A closing MCP helper or a separate project action does not
by itself make the old harness busy or cause Stop to kill a new harness.
Lever keeps a new harness's control group ready until the process starts.
If placement fails at that point, cleanup follows its process group.

A command can fork a replacement and exit between the group lookup
and the check of each process. Stop and Stop All refresh the members
if a process disappears during that check. Three incomplete lookups
in a row count as running work. If the membership changes during a
scan, Lever checks the old group again on a later wake. That check
leaves a new harness alone. If another command disappears, Lever
tries again after 10, 20, 40 and 80 ms. If the last scan still
cannot account for the group, Lever stops the original group.
Lever keeps the thread's ownership of a stopping process group until
the group is gone. A command's pending request still comes from its
thread. A wait for the command by process ID can still return the
exit status Lever recorded.

The [cleanup measurements](../docs/development/lever-harness-cleanup-2026-12-30.md),
[checks of late forks and shutdown](../docs/development/lever-cleanup-late-forks-2026-12-30.md),
[process and retry checks](../docs/development/lever-cleanup-process-groups-2026-12-30.md),
[checks after idle exits](../docs/development/lever-cleanup-retired-commands-2026-12-30.md)
and [checks of Stop and Stop All](../docs/development/lever-cleanup-stopped-groups-2026-12-30.md)
cover control groups and the process-group fallback.

Each thread's harness starts in its own Linux v2 control group, under its
project when it has one. It leads its own session and POSIX
process group (`setsid`), with `CROWBAR_THREAD_ID=<thread_id>` in its
environment (removed on thread-less probe harnesses), so
every process that harness starts — and every process those start — stays in
that thread's control group and carries its thread ID (unless it deliberately
moves itself within the person's delegated subtree or clears the variable;
control groups here are accounting and lifecycle,
not a boundary against the person's own account). A program that a harness has
the person's session bus start is no child of the harness. It runs in the
buses' control group, `/crowbar-bus`, with no thread's name, and Lever does not
end it with the thread.

If control groups are unavailable, Lever logs why. Threads without a saved
placement can still run. Each harness has its own session and POSIX process
group. If Lever cannot check a thread's saved placement at startup, that
thread waits until Lever can inspect the group on a later restart.

Archiving or deleting a thread, forcing a Stop that the harness ignores,
or an unexpected harness exit ends the thread's control group with
`cgroup.kill`. If that file is unavailable, Lever tries to freeze the
group, opens process handles and rechecks membership across its subgroups
before signalling those handles. For a harness launched without a control
group, Lever uses the recorded POSIX process group. A session the person
started by hand in a terminal still appears as a thread through discovery,
and Lever does not move or end its processes.

### Thread control group contract

Lever and the root helper
share one pinned control group layout in [`libs/crowbar-ipc`](../libs/crowbar-ipc/src/cgroup.rs):

- **Delegated subtree on Base**: `/sys/fs/cgroup/crowbar-lever` (cgroup v2
  hierarchy path `/crowbar-lever` after `0::` in `/proc/<pid>/cgroup`), prepared
  and handed to the person's account by `base/desktop/lever-run`. That script
  also sets `memory.high` (RAM minus max(1 GiB, 25% of RAM)) and `memory.max`
  (RAM minus 512 MiB) on the delegated root and keeps both files root-owned.
- **Lever's own leaf**: `/sys/fs/cgroup/crowbar-lever/lever`
  (`0::/crowbar-lever/lever`). Lever runs here; processes in this leaf are not
  attributed to any thread.
- **Thread directories** use `threads/<thread_id>` for an ungrouped thread
  and `threads/.projects/<project_id>/<thread_id>` for a project thread.
  Both are relative to the delegated root. Children, detached
  grandchildren and nested subgroups map back to the same thread.
  A project action without a thread gets a separate `a-` run ID in the
  project. The project directory alone gives a caller no thread ID.
- **Restart** checks the saved device and inode of the thread or action
  directory and its project directory. A verified surviving process
  appears in [Activity](#inspect-activity) and can still be stopped with
  its thread. A sibling can start under the same project limits. If
  earlier work remains in the same thread, the next harness and its
  helpers start in a fresh `session-<id>` subgroup. Earlier workers
  and their replacements stay outside that subgroup. Stop covers
  both. End wait checks that the earlier work has finished. Lever
  ends interrupted project actions without replaying them. If it cannot
  identify all live groups under a project, it leaves the shared limits
  alone and refuses to place new work there.
- **Directory naming and round-trip**: every thread ID Lever creates has the
  form `t-<12 lowercase hex digits>` (6 random bytes), which satisfies the
  shared directory-name grammar of 1 to 255 bytes of ASCII `[A-Za-z0-9_-]`
  (`crowbar_ipc::cgroup::is_valid_thread_cgroup_name`). Because `.` and `/` are
  excluded, the literal thread ID is used directly with no escaping, cannot
  traverse paths (`.` or `..`), and cannot collide with cgroup interface files
  (`cgroup.procs`, `cgroup.kill`, etc.) or Lever's temporary startup probe
  (`.probe-<pid>`). Every valid thread ID round-trips losslessly through
  `/proc/<pid>/cgroup`.
- **Shared parser**: callers outside Lever (such as the root helper) use
  `crowbar_ipc::cgroup::thread_id_from_proc_cgroup_under` or
  `crowbar_ipc::cgroup::thread_id_for_pid_under`, each given the cgroup
  subtree to look under (Lever's own, or a test's delegated one). The parser reads only the
  unified cgroup v2 (`0::`) line, returns `Some(thread_id)` for a process in
  either thread directory or any safe subgroup under it, and
  returns `None` for `/crowbar-lever/lever`, any process outside Lever's
  subtree, dead (` (deleted)`) cgroups, non-UTF-8 v2 paths, cgroup v1 lines,
  and malformed or spoofed paths. `/proc/<pid>/cgroup` is reported relative to
  the reader's cgroup namespace, so the root helper reads it from Base's
  initial cgroup namespace (preventing `unshare(CLONE_NEWCGROUP)` spoofing).

Each harness child runs in Lever's environment (on Base, the launcher's
environment for apps) with OpenCode's self-update turned off and the Ask first
agent added through `OPENCODE_CONFIG_CONTENT` (`"update":"disable"`,
`"default_agent"`, and `"agent":{"crowbar-ask-first":{...}}`, merged with any
existing keys) and `OPENCODE_DISABLE_FREE_MODELS=1` plus
`OPENCODE_DISABLE_MODELS_FETCH=1` until the person enables OpenCode's free
hosted Models. Lever writes nothing in the person's own OpenCode files. Each
harness child dies with Lever (`PR_SET_PDEATHSIG`). Lever is the subreaper of
what its harnesses start and watches `SIGCHLD`: an exited harness or orphaned
child is detected and reaped right away, even if a surviving descendant still
holds standard output open. Lever reaps only what came to it that way: a child
that Lever started and left in Lever's own process group is left for the code that
started it to wait for. A process that outlives a graceful idle stop
stays in the thread's group until it ends. Stop, Stop All, archive and
delete reach the group even after the harness has gone.

### Startup and recovery

One Lever runs for each state directory. Before it opens its log, its
`running` marker, its database, or its sockets, Lever takes an exclusive
`flock(2)` on `<state>/lock` and holds it until it exits. A second Lever started
on the same state directory finds the lock held, waits up to a second for it,
says so on standard error, and exits with status `1`, leaving the first one's
sockets and state alone. The wait is there because a child that a killed Lever
was just starting can hold the lock for a moment longer. The kernel drops the
lock once Lever and any such child let go of it, so a Lever started after a kill
takes it, clears the surface and person sockets left behind, and logs the
restart.

Told to stop (`SIGTERM` or `SIGINT`), Lever closes its peer connections, stops
any running harness child and waits for it to be gone. It records how unfinished
turns ended, removes its sockets and `running` marker, closes its database,
logs the stop and exits with status `0`.

On shutdown, or when opening the database after a crash, Lever marks a turn
with a saved [Stop](#stop) `stopped`. A turn waiting for an access choice
keeps waiting unless it was stopped or needs the person to attach a Share
again. In the latter case it fails. Lever also keeps a working turn for
a one-time reminder on an ordinary local assignment if it can confirm
that the reminder has not been sent. It checks the assignment, access
and folders again before sending on that same turn. If you made the
teammate independent, Lever checks the saved promotion and the
teammate’s own access.

Other unfinished turns become `interrupted`. If Lever recorded its intent
to send the reminder but could not confirm the call to the harness, a note
in the thread explains the uncertainty. The note is separate from how the
turn ended. Lever never automatically repeats either an uncertain call
or a recorded one. A recorded call says only that Lever passed the prompt
to the harness.

Lever withdraws waiting requests for turns that ended. Reading those
threads starts no harness and repeats no work. The next message starts
the harness on demand and loads the thread's saved session. The socket
tests kill both Lever and its harness while
text is being recorded, reopen all threads, and verify the next messages load
the original sessions. The desktop check exercises the pinned OpenCode build,
including earlier act output reaching the Model after each restart.

Restarting the shell or Fulcrum leaves Lever and the harness running. The shell
redraws the record on reconnect. Desktop context is fetched only for an
explicit `desktop_context` request, so ordinary surface messages never wait
for or receive a Fulcrum snapshot. When a harness needs a new Wayland socket,
only its thread waits for Fulcrum to make one. Lever allows one second,
including any reconnect. If Fulcrum refuses or the deadline passes, Lever
logs the failure and starts the harness without `WAYLAND_DISPLAY`. An attached
share still holds Lever while Fulcrum reads what is shared.

### The Agent's workspace

A window that a program a thread runs opens on that thread's Wayland socket is
the thread's. Fulcrum opens it in the thread's Agent's workspace and
names the thread with it in the desktop context: `workspace` is 0 while it is
there, and keeps its thread when the person moves it to one of their own
workspaces. The thread captures, lists, and drives it with no share, and goes on
while the desktop is locked; another thread still needs a share. Lever passes
the thread on in each `DesktopWindow`, groups a thread's windows under its
Agent's workspace in the desktop context the harness reads, marks the windows
the thread opened as its own (`"yours": true` in `desktop_context`), and never
turns a refusal on one of them into a share card or a `locked` error. The
captures a thread takes of its own windows
[stay with its pictures](#pictures-the-agent-looks-at). Captures of any other
window, and of a display, do not.

A window left there would run on where nobody sees it. Once a thread has been
idle for 30 minutes, Lever has Fulcrum ask its windows there to close
(`close_unseen_windows`), as their own close buttons would. An app may ask
first or refuse, and the window then stays. Windows on the person's workspaces
are never asked, and none are while the person is in that Agent's workspace.

The time starts again whenever the person looks in or moves one of the thread's
windows, and while any of these hold:

- A turn, a subagent, a queued message or work the thread assigned to another
  thread is under way.
- The person owes the thread an answer, or an act as root it asked for has yet
  to end.
- It waits for a window, a process, a notification or a file, which a program
  in those windows may bring about. A wait on the clock or a service does not
  hold it.
- Its archive or delete waits for [windows that are still
  open](#windows-that-are-still-open).

What Lever cannot read counts as one of these. A window that stays is asked
once until the time starts again. The thread's next turn finds what closed in
`closed_while_idle` in `desktop_context`. A window still closing as that turn
starts is not listed.
Closing a terminal's window ends the command in it. An app that runs on with
no window ends when the thread is archived or deleted. A window of the thread's
on one of the person's workspaces is [asked to close
first](#windows-that-are-still-open). Lever keeps
the time in memory, so it starts again when Lever does.
`src/service/idle_windows.rs` keeps it.

The thread's `apps_start` tool opens an app there: `crowbar apps start`, run
for a thread, starts it on the thread's socket and in its control group, so
the app is the thread's and ends with it. With `for: "person"`, it starts the
person's app on the person's workspace instead, for the person to use. Either
way, no window that comes of it takes the person's keyboard while they type
([the actions' README](../libs/crowbar-actions/README.md#apps)). The tool
comes from `crowbar describe`. A child with its [parent's access](#access-of-a-delegate)
opens apps in its own workspace the same way.

### Checking visible work

An ordinary request to create or change an interface, image, document
or video includes checking the rendered result. The Agent should compare
an edit with the original when available, correct defects within scope
and check the same detail again. It should say what it checked, what
changed and what it could not verify. The person can opt out. Required
tests still apply.

Lever supplies the same short rule in the Crowbar bridge's initialization
instructions and the `capture_window` description for harnesses that
expose tools directly. The [skill description](../base/desktop/skills/crowbaros/SKILL.md)
also names the check for harnesses that defer tool lookup.
The [System guide](../base/desktop/skills/crowbaros/system.md#check-visible-work)
covers the thread's own windows, optional Viewer actions and checks when
images are unavailable. The rule grants no access and starts no capture.
The [scripted desktop check](../lab/void/README.md#check-visible-work)
exercises the tools. Whether a Model notices a defect is a separate
question for [Hone](../docs/development/hone-plan.md).

### Shipped OS skills

Base ships a [CrowbarOS guide](../base/desktop/skills/crowbaros/SKILL.md)
with separate guides for [system actions](../base/desktop/skills/crowbaros/system.md),
[software](../base/desktop/skills/crowbaros/software.md),
[GitHub sign-in](../base/desktop/skills/crowbaros/github.md) and
[delegation](../base/desktop/skills/crowbaros/delegation.md).

The [council skill](../base/desktop/skills/council/SKILL.md) is separate. Say
“Run the council” in an eligible OpenCode, Codex, Claude Code or Antigravity thread.
Name three reviewers in the request or in standing instructions. The skill asks
for missing choices and checks the [targets](#delegate-targets)
for the current folder. [Eligible harnesses](../docs/development/lever-plan.md#what-works-today)
can take [tasks](#delegate) without a project.
Lever can run separate sessions of the same Model. A missing reviewer
needs the person's decision.

One [request](#the-agents-task-tools) gives all three
the same change to review independently. Open the group in the drawer
to inspect an answer, ask a follow-up or stop a reviewer. The parent
weighs the findings in one answer, cites the assigned turns and flags
disagreement or missing evidence. Reviewers give scores only when the
person or applicable instructions ask for them. The
[council check](../docs/development/lever-council-2026-12-13.md)
records what ran with OpenCode and Codex parents. The
[Lever plan](../docs/development/lever-plan.md) distinguishes these
reviews from [named teams](#named-teams) and assignments in
[separate copies](#create-project-copy-project-copies-cancel-project-copy).

Lever links skills from `/usr/share/crowbaros/skills/` into the shared
`~/.agents/skills/` folder and the skills folders of active or existing
OpenCode, Claude Code and Codex instances. It follows the same
`OPENCODE_CONFIG_DIR`, `CLAUDE_CONFIG_DIR`, `CODEX_HOME` and `config_dir`
choices as harness launch. New harness folders have mode `0700`.

A personal file, folder or link stays in place. A personal entry in the
shared folder takes precedence across harnesses. Lever removes its
matching system links from the harness folders. If a harness has its own
skill with the same name, Lever withholds the shared system link so that
the harness sees only one version. A harness whose skills folder points
to the shared folder also loses that system link. Other configured
instances with separate folders still get their own links. A link back
to the shipped skill counts as the same version.

Lever synchronizes at startup and on a background worker when instance
settings affecting these paths change.

### Personal instructions and skills

Use [`crowbar-agent home`](client/README.md#personal-instructions-and-skills)
to manage the Agent's home. Lever makes `~/.crowbar-agent` a private Git
repository on the first save. Each tracked file holds one definition.
A path starts with `global`, `machine/ID`, `harness/ID` or `project/ID`.
Instructions use `instructions/NAME.md`, skills use `skills/NAME/SKILL.md`
and roles use `roles/NAME.md`. A role holds Markdown instructions for one
assignment. An optional first line of `Requires: edits` or
`Requires: commands` rules out a delegate without that ability. A role
cannot grant it. A role and a skill with the same name are separate files.
Saving a role leaves personal instructions and shipped skills alone.
[Teams](#named-teams) use `teams/NAME.json` in the same scopes.
A project can also have [reviewed preferences](linked-projects.md#carry-reviewed-definitions)
at `project/ID/project.json`. Use a label
of your choice for a machine, the harness instance ID and the project ID.
Set this machine's label as `machine` in
[`lever.json`](#harness-instances-and-settings-file). Until then no
`machine/ID` definition applies to its sessions.
IDs start with a letter or digit and can contain hyphens and underscores.
Names use lowercase letters and digits with single hyphens between words.
Both are ASCII, up to 64 characters.

To [review definitions on a paired machine](fleet-home.md), offer selected
paths at one saved revision. Each accepted file gets its own local
commit. Pairing or linking a project alone transfers no definitions.

Each definition holds up to 64 KiB of nonempty UTF-8. Instructions and
skills use Markdown. A skill
starts with four lines, then its instructions. For `global/skills/check/SKILL.md`
the name must be `check` and the description fits on one line of up to
1,024 bytes.

```markdown
---
name: check
description: Check the examples in a guide.
---

Read each example and report any steps it leaves out.
```

Only the person can use `agent-home` on the person socket. Lever checks
the caller and runs one operation at a time off the event loop. There is
no broadcast. Resolve takes a context with any of `machine`, `harness`
and `project`. An omitted scope contributes nothing. Global always applies.

```json
{"op":"agent-home","action":"resolve","context":{"harness":"one","project":"p-a"}}
```

```json
{"reply":"agent-home","result":"resolved","revision":null,"definitions":[]}
```

For each kind and name, `selected` gives the path with the highest priority,
in order of project, harness, machine, global. Each entry in `shadowed`
gives a lower-priority `path` and `conflict`, true when its bytes differ
from the selected file. Read either path at the returned revision to
compare the sources. An instruction and a skill can share a name.

The other actions use the same `op` and `reply`.

- `list` returns `result: "list"`, the saved `paths` and `revision`.
  Both list and resolve give a null revision before the first commit.
- `read` takes a `path` and optional commit ID `at`. It returns
  `result: "read"`, `path`, `text` and `revision`. A missing file is refused.
- `edit` takes `path` and `text`. `remove` takes `path`. `recover` takes
  `path` and the `revision` to read. All three require `expected` to
  replace or remove a saved file. Omit it to create a file or recover
  a deleted one. Each returns `result: "saved"`, `path` and `revision`.
- `history` takes a `path` and returns `result: "history"` and `versions`
  newest first. Each version has a `revision`, `time` in Unix seconds and
  `change` of `created`, `edited` or `removed`. A page scans up to 256
  first-parent commits. Pass the returned `before` to continue even if
  the page is empty. A null `before` ends the history.

Lever reads saved files on `main`. Revisions are full commit IDs in that
history. The file at `expected` must still match the saved file. Other
files can change in the meantime. Lever checks the working file and
staging area, refuses a local edit to the same path and commits only the
requested change. Recover copies one version forward. Identical text keeps
the current revision. The repository holds up to 4,096 definitions.

If a manual commit left an invalid definition, use its revision from
`history` with `--expect` to recover an earlier valid version. Lever can
keep up to 1 MiB of the original file for rollback while Git saves the
change. Repair larger files directly in Git before using Lever again.

Lever never imports a project's guidance or the harness's files here.
It keeps credentials, local folder associations, permissions, command
trust and thread records separate. Keep secrets out of names and text.
Removing a definition leaves its history readable. Inspecting definitions
runs no commands and grants no access.

#### What a session is given

Lever gives each ordinary session the person's instructions and a list of
personal skills. It reads them at one saved revision, off the event loop,
when a session is new, when its harness starts again and after a move.
Without instructions or a skill list, only Claude Code gets an extra
note on where to put text the person needs to read.

- **Instructions** come first, with the [resolved](#personal-instructions-and-skills)
  file for each name, from the general scopes to the specific ones. Different
  names add up. Each file follows a heading with its path, in the person's
  own words. One session takes up to 128 KiB of personal guidance,
  including headings and the skill list. More specific instructions have
  priority when space runs out.
  Lever leaves out whole files, names as many of those as 1 KiB holds and
  counts the rest.
- **Personal skills** use the same scopes. Lever lists each selected name
  and description that fits in the remaining space, most specific scope
  first. An unreadable or invalid skill is left out. A more general file
  with that name stays replaced. The other skills and instructions still
  apply.
- **Codex** gets them as developer instructions, after any the person set
  in Codex's own configuration. A resumed or forked Codex thread keeps
  what its history says, so Lever adds a developer message when the text
  has changed or no longer applies. A fork from an earlier reply is compared
  with what the thread had been told by then. The session opens only once
  Codex has taken the message.
- **Claude Code** gets `appendSystemPrompt` at initialization. It starts
  with a short note about where to put text the person needs to read,
  then the instance’s `--append-system-prompt-file` and
  `--append-system-prompt` text, then the personal instructions and
  skill list. A relative file path starts in the thread’s working folder.
  Lever can include a UTF-8 prompt file of up to 128 KiB, separate from
  the personal guidance limit. If it can’t read that file, it leaves
  the instance’s own additions to Claude Code and explains in the thread
  why it withheld personal guidance. When there are no instructions or
  skills to send, Lever puts the note in `--append-system-prompt`,
  keeping the instance’s own text and file.
  Claude Code records a session's system prompt
  and sends the recorded one on resume. Lever turns that off for threads
  so a change or removal reaches the session.
- **OpenCode** reads them from a private file in Lever's runtime folder
  that its `instructions` setting names. Lever writes the file just before
  the session opens and removes it with the harness. OpenCode keeps
  what it finds there for each folder it opens. Lever therefore starts
  OpenCode again before it opens another session in the same folder with
  different instructions. This happens when you make a thread's folder its
  own project, or send the first message to a session from a terminal whose
  history Lever has read.
- **Antigravity and generic ACP commands** have no channel for this text.
  Lever leaves the person's message alone, withholds the skill reader
  and explains why in the thread's details.

Ask for a skill by name, for example “Use my personal check skill.” The
Agent can call `read_personal_skill` with `{"name":"check"}` to get the
source `path` and saved `text` of that `SKILL.md`. Each reply fits in
24,000 bytes of JSON. If a reply includes `next`, the Agent uses that
byte position as `offset` with the same name until it has all the text.
Every page reads the same saved version. Only the main session that
received the list can read it. A harness's native helpers cannot use
their parent's list. Lever checks the calling turn and session before
and after each read. The tool accepts only a listed name and an optional
offset. It cannot choose another project, path or revision. Lever keeps
the text out of its record of the tool call.
The harness may retain it in its own history.

Personal skills from the Agent's home have their own list. Lever leaves
the harness's own skill picker, [shipped skills](#shipped-os-skills) and
same-named files in your project or harness folders alone.

A running session keeps what it started with, including the version it
can read of each listed skill. An edit or removal reaches the next start.
[Side](#ask-side) gets instructions and personal skills as any thread does.
A child with its [parent's
access](#access-of-a-delegate) gets them too, in its parent's project. A
read-only child follows its brief. Titles and image runs get none. If the
Agent's home cannot be read, the session starts without them and a note in the
thread gives the reason. A Codex session that continues still has what its
history says, and the thread's details go on naming it. An earlier list
alone gives no access to a skill. What Lever records for
a start is what that session holds, so the next start adds text only when it
differs.

The text grants nothing. Permissions, folder limits, delegation and asks
stay with Lever, the harness and the OS whatever the instructions say.

Lever uses what is committed on `main` in the Agent's home, whoever
committed it. Its socket refuses an Agent, but the folder is as open as the
rest of your home folder. A session that can write there could change your
instructions, along with your shell's startup files and other harnesses'
guidance. A thread limited to its project's folder cannot. Lever does not
mark a commit made outside it. The file's history lists the commit.

#### `guidance`

The person or the drawer can ask what applies to a `thread`, or to a
`project` on each enabled harness. The drawer can ask only about a thread.
An Agent cannot ask.

```json
{"op":"guidance","thread":"t-book"}
```

```json
{"reply":"guidance","thread":"t-book","harnesses":[{"instance":"opencode","name":"OpenCode","instructions":{"revision":null,"sources":[]},"repository":[]}],"started":{"revision":null,"sources":[],"changed":false},"capabilities":{"skills":[],"tools":["capture_window"]}}
```

- `harnesses` says what the next session gets. In `instructions`, each
  instruction or personal skill has a `path` and a `state` of `applies`,
  `replaced`, `too-long` or `invalid`. For a skill, `applies` means its name
  and description fit on the list. `invalid` means Lever could not read
  a valid skill at that path, even if a more specific one replaces it.
  `withheld` gives the reason a harness gets none of them.
- `repository` lists `AGENTS.md`, `CLAUDE.md` and similar files in the
  working folder and the folders above it, up to the project's. Above that,
  it lists only the files that harness reads itself. Lever never
  reads, copies or changes them. `read_by_harness` is true where that
  harness is known to read that file in that folder. Claude Code reads its
  files in every folder above. Codex and OpenCode look no higher than the
  Git repository around the working folder, and only in the working folder
  when there is none.
- `started` is what the thread's latest session holds. With `withheld`, its
  `sources` name what the session's history still has. `changed` says
  that the next one would get something else, including an edit to a listed
  skill's body alone. It is absent for a thread
  with no recorded start. A `thread-updated` event follows a start that was
  given something else than the last, so a client that shows this can ask
  again.
- `capabilities` names the shipped skills with a `state` of `available`,
  `personal` or `missing`, and the tools Lever's bridge offers the thread. A
  skill counts only in a folder that kind of harness was seen to read: its
  own skills folder, `~/.agents/skills` for Codex and OpenCode, and
  `~/.claude/skills` for OpenCode. While the harness is idle, this list
  still shows whether it supports `read_personal_skill`. Only an active
  session can read a skill. `unavailable` says what the thread cannot
  have now and why. A harness that is off or removed offers nothing.

When Lever cannot answer, the reply is `guidance-refused` with the same
`thread` or `project`, a `code` and a `message`. Lever runs four checks at a
time and refuses more with `working`.

None of this says that a Model used anything.

## The harness

Lever is the client in ACP and the harness is the agent. What Lever does with
ACP today:

- **One session for each thread.** A thread's first turn asks the harness for
  a session (`session/new`), and Lever keeps its ID with the thread. A harness
  that was stopped and started again is asked to load it (`session/load`) when
  it says it can, and Lever drops what the harness replays as it loads: the
  record has it already.
- **A session that cannot be picked up again is replaced, and the thread says
  so.** When the harness cannot load sessions, or the load fails, Lever asks
  for a new session and puts a note in the thread. When a thread moves across
  harnesses (or changes project directory), Lever gives the new session a
  64 KiB `<thread-history>` handoff from SQLite (prioritizing recent turns and
  directing the Model to `read_thread` for any omitted turns).
- **A session is one thread's alone.** A harness that gives a thread a session
  ID another thread holds, or is loading, fails that turn, and so does a
  session with no ID. A thread never loads a session another thread holds.
  Lever uses a session only once its database has it as the thread's: a turn
  whose session the database did not take fails, and its message is not sent
  to the harness. When a harness that was started again
  gives a thread an ID the record has for an older thread, the ID is the newer
  thread's from then on, and the older thread is given a new session, with the
  note, at its next turn. When the database does not take that ID as the newer
  thread's, no thread loads it until a later write gives it an owner, so the
  older thread is still given a new session, with the note. Lever holds the ID
  back across the harness's restarts, until Lever itself stops.
- **What a harness writes outside its protocol.** Lever keeps the last 4 KiB
  of what a harness writes on standard error, and of the lines on its standard
  output that are not a message. When a thread's harness exits on its own, or
  Lever stops it for breaking its protocol, that is shown in the thread as a
  note. Lever's log has only how many bytes it wrote.
- **How a turn ends.** `end_turn` is `done`. `cancelled`, or the JSON-RPC
  error for a cancelled request (`-32800`), is `stopped`. Any other stop
  reason, and any other error, is `failed`, whether or not a stop was asked
  for. When Lever cancels a stuck prompt itself, the cancellation is a
  failure with a reason. A person’s Stop takes precedence.
- **Why a turn was not answered.** A failed or interrupted turn carries a
  `failure` when Lever knows the cause. Its `cause` is `unreachable`,
  `not-signed-in`, `usage-limit`, `rate-limited`, `model-unavailable`, `harness-missing` (the
  program is not there or cannot be executed) or `harness-stopped` (it exited
  with the message). `instance` and `harness` name what the turn ran on, even
  after the thread moves. `offers_sign_in` is there when Lever has a way to
  sign in to that instance. Each adapter reads the cause from the harness's own error codes, or
  from an exact message the harness is known to write. Anything else has no
  `failure`. The harness's words stay in `error` either way.
- **When the account resets.** A `usage-limit` failure can carry `resets_at`
  in Unix seconds. The drawer and terminal show it in local time. For
  `usageLimitExceeded`, Codex supplies the account windows it has used up.
  Partial updates keep the windows they omit. If several are exhausted,
  all must have reset times and the last one applies. A gateway spend
  limit uses the exhausted individual cap's own reset. Claude Code
  reports a rejected account limit in `rate_limit_event`. Lever keeps
  its `resetsAt` when present, or `overageResetsAt` for rejected overage.
  Claude Code can report a change just once. Until that reset, another
  429 can use the same rejection only for the same known session,
  account and Model. An answer or a new limit status clears it.
  OpenCode can give a wait in milliseconds with a quota, budget or
  plan limit. Lever rounds the end of that wait up to the next whole
  second. A `retryAfterMs` on a short rate limit gives no such choice,
  nor does a 429 alone.
  Antigravity and other ACP harnesses have no standard account reset
  field. Lever takes no time from prose.
- **A Model out of reach.** Harnesses try again by themselves, some without
  end and most without a word to the person. Lever ends the turn as
  `unreachable` at OpenCode's third try, Claude Code's fifth, or Codex's second
  notice that it waits for the network. That takes 5 to 12 seconds when the
  connection is refused, and longer when each try waits for a name lookup.
  Lever ends a turn in the same way at the fifth try with a sign-in Claude Code's
  provider refuses. The count starts over when the Model answers. What a
  command prints meanwhile does not count as an answer. Other trouble, such as
  a busy server, stays the harness's to wait out. In Codex, each helper has a
  count of its own. A helper that cannot reach its Model fails alone, and its
  parent goes on. It stays failed when the parent waits for it again or closes
  it, and works again only once Codex starts another turn for it. When Lever
  ends the parent's turn, it also stops the helpers that turn started.
  Antigravity says nothing for about two minutes and then reports the network
  trouble as a reply, which Lever records as the failure it is.
  See [what each harness reported](../docs/development/lever-unanswered-turns-2026-12-23.md).
- **The Model stays the person's choice.** Lever starts Claude Code with
  `CLAUDE_CODE_DISABLE_MODEL_ACCESS_FALLBACK=1`. Without it, Claude Code moves
  to another Model by itself when the account cannot use the chosen one. Set
  the variable to `0` in the instance's environment to allow that.
- **Empty shell calls.** If OpenCode starts more than 64 distinct pending
  shell calls in a row with no command or output, Lever cancels that
  prompt. A tool update, a populated call, a permission request or text
  from the Agent resets the count. This applies to the main prompt only.
  Lever does not retry or change the Model on its own.
- **Updates.** A piece of the agent's message is `text`, a tool call and its
  updates are an `act`, a session's new title is `thread-updated`,
  `config_option_update` refreshes the harness's Models and the thread's
  current Model and effort, and `available_commands_update` is the thread's
  `commands`. Subagent updates (both ACP v1 `subagent_update`/`session_message`/child
  `session/update` and OpenCode's `opencode/session/child_update` stream, enabled
  through client capabilities) become Lever `subagent`, `subagent-text`, and
  `subagent-act` events kept with the thread in SQLite, with Lever's own `sub-...`
  IDs and never listed as separate threads. Lever records each Claude Code
  run of a subagent (`run_id`, or `tool_use_id` from a version that sends
  none) under the turn that launches it. A command reported late stays with
  its run even if another goal has started the same subagent. A request for
  permission expires with the run. In OpenCode each call that launches or
  resumes a subagent gives it another prompt. Each distinct ACP `messageId`
  also begins a prompt. A prompt that resumes an OpenCode
  subagent is shown once its call completes, which is right after OpenCode
  gives it to the subagent. So one that OpenCode refuses is never shown, and
  several open at once show in the order the subagent gets them, not the order
  of their calls. Pieces with one `messageId`, or none, join until the subagent
  acts or answers. A message sent to a Claude Code subagent that is still
  working is not shown: Claude Code sends no `task_started` for it and no
  other event of the subagent's with its text. The main session's `usage_update`
  refreshes its context counts. A completed `compaction_update` clears those
  counts and the capture baselines. `agent_thought_chunk` becomes a `thought`
  event stored on the turn (and omitted from transcripts and handoff prompts).
  Lever drops summary chunks, plans and
  notices to keep the thread readable. Any genuinely
  unrecognized or future update is kept as JSON in the record and shown
  plainly as a `note`.
- **A turn the harness begins.** When a subagent goes idle, OpenCode reports
  it to the parent session and the parent's Model answers there, with no
  prompt from Lever. What a thread's own session says after its turn ended,
  when its subagents ran in this harness, is a turn of its own, with
  `"origin":"harness"` and no message. ACP gives such a turn no end, so Lever
  ends it as `done` once the harness has said nothing for `--wake-quiet-ms`
  (default `10000`), while none of its acts works, no request of the thread
  waits, and no subagent of the thread works. When the harness goes on after
  that, the turn works again while it is the thread's newest. If neither
  the turn nor the person's next message belongs to a goal, Lever ends the
  turn as `done` and OpenCode takes the message into the work it is doing.
  When either belongs to a goal, the message waits for its own turn.
- **Claude Code's background work.** A command, subagent or workflow left in
  the background reports back after the turn ends, and Claude Code goes on
  with no prompt. It sends `init` at the start of such a run, which opens a
  turn with `"origin":"harness"`, and one `result` at its end, which ends the
  turn. Quiet never does. Several reports can arrive in the same turn. A
  [scheduled job](#claude-code-jobs) starts its turn the same way.
  The harness stays busy while such a turn works, a session job is pending
  or `background_tasks_changed` lists work that is not ambient. A settings
  change waits for this work to finish and for the person's next message.
  Claude Code clears that list a moment before it sends
  `init`, so the change also waits until the harness has been idle for
  `--wake-quiet-ms`. It does the same for a harness whose subagents reported.
  `set-free-models` does not wait for that, because Lever refuses the whole
  instance's requests until its harnesses restart.

  Each new background task completion Claude Code announces gives Lever
  up to `--wake-quiet-ms` to wait for a report before sending the next
  message. A single report can cover several completions. Finishing
  the current turn also releases the wait. Lever keeps the task's origin
  even if the report arrives later.

  When either the run or the new message belongs to a goal, each gets its
  own turn. A report can begin while Lever checks the message's folder or
  changes the session's mode. The message keeps its turn number and waits
  for the report to end. Lever checks the folder again before sending it.
  If the message has already reached Claude Code and still awaits
  acknowledgement, Lever keeps it there and never sends a second copy.
  Both turns appear in the record in the order they began. If turn 4
  reports on earlier work while turn 3 waits, turn 4 is current until it
  ends. Turn 3 then continues with its own reply and steps. Stop thread
  stays available. If turn 3 was withdrawn first, turn 4 stays current.

  When neither belongs to a goal, Claude Code can take the person's message
  into the run and send one `result` marked `task-notification` for both.
  Once it has said it `started` the message, that `result` ends the
  person's turn. A message it lets go before then gets no `result`, so its
  turn ends there, as `stopped` after a Stop and `failed` otherwise. A run
  that goes on after that gets a turn of its own again.

  Stop thread reaches both the run and the person's waiting message.
  Lever then shows nothing more of the run and stops the harness when the run
  has not ended within `--stop-timeout-ms`. When the report and message
  belong to different goals, stopping the report leaves the message in
  place. Stopping the message asks Claude Code to withdraw just that
  message by its ID if it is already on the way. Stop goal can end the
  harness only when no independent work still needs it. A request from an agent
  Lever does not know opens no turn. The main session can use the
  [task tools](#the-agents-task-tools) when Lever can link the report of a
  background command or subagent to the person's current request. A Stop
  or a newer message ends that permission. A scheduled job, Side or a
  native helper cannot use a report to give work. Lever still matches
  a verified report to the turn that started the work in this session,
  even after permission ends. The report keeps that turn's goal and
  revision. Work a report starts in the background keeps the same origin
  on its own return. A scheduled job and the work it starts belong to the
  session, so stopping the preceding goal leaves them alone.

  When the person steers a message while a step waits on a command or a
  subagent, Lever sends `background_tasks` with that call's ID, as Ctrl+B does
  in the terminal. Claude Code moves it to the background, takes the message
  in the same turn, and reports the result in a later turn of its own. The
  command's action is `background` until the command ends, and then shows the
  end of its output. The thread works for that long, whether or not a turn
  does. Claude Code can move a command from about three seconds in. Lever
  asks for one that has only begun as soon as it can be moved, once for each
  command, and never for one a subagent runs. What it can't move, such as a
  tool of Lever's, holds the message until the step ends.

  Lever does not use `interrupt` with `send_now`. In
  [the check](../docs/development/lever-claude-follow-ups-2026-12-24.md) it
  ended the command and the turn. A Stop of the thread, of its current turn or
  of every thread ends all the commands that Lever moved, also once their turn
  has ended or while the next one is being set up. A Stop of an earlier turn
  asks only that turn’s commands to stop. Stop goal reaches only the
  commands of its turns. That includes a command as soon as Claude Code
  registers it in the background, before its tool result, and a command
  it finishes moving after the Stop. If a command outlasts a Stop of the
  whole thread by `--stop-timeout-ms`, Lever stops the harness unless the
  person has sent another message. Then Lever tries to end just the
  command. If it cannot, the step says how to stop the thread.
  A [command Stop](#stop-command) or a Stop of an older turn leaves other
  turns running. When the harness or Lever ends first, the action is
  `failed` and says so.
- **What waits for a thread's work.** A thread's turn, its subagents and the
  commands that Lever moved are its work. Beside a subagent or a moved command,
  the person's next message goes ahead, since reading it is why the command
  moved. So does a message that an Agent sends with
  [`send_thread`](#sending-and-stopping-another-thread), whether it comes when
  no turn works or was queued before, and a change of Model, mode, effort or
  switch on the same harness. While a subagent asks the person something, a
  queued message waits, and `send_thread` is refused and says why.

  Everything else waits or is refused as `working`: a changed harness setting,
  another harness, [Retry](#sending-a-message-again), delete, a move to another
  project, idle compaction, and each turn that Lever begins itself. Those are
  the turns for a wait that came, a recheck or a report that returns. Such a
  turn can be about what the command is still doing, and nobody watches for it
  as the sender of a message watches for an answer. Claude Code says that it
  ends a moved command after 30 minutes, so the turn doesn't wait for good.

  A command Claude Code starts in the background can run indefinitely.
  It keeps the harness open and has its own [Stop](#stop-command). If a
  development server outlives the command, it gets a Stop of its own.
- **Stop and OpenCode's background work.** OpenCode's `session/cancel` stops
  only a prompt in flight. A subagent that outlives its turn, and a turn the
  harness began, go on when told to stop, so Lever stops the harness after
  `--stop-timeout-ms`, as for any Stop the harness does not carry out. A
  stopped subagent reports to the parent session too, so a Stop that leaves
  nothing of the thread working holds until the person's next message: a
  turn the harness begins meanwhile is stopped as it begins, with any
  subagent it starts, and asks the person nothing. When the record cannot
  take that turn, the harness is stopped. When the current turn and its
  subagents stop in time, an older turn's subagent and any subagent it
  launches keep working. If the current turn or its subagents ignore Stop,
  Lever ends the shared harness at the deadline. A nested subagent first reported after its
  launcher stops belongs to the launcher's turn. Lever stops it too and
  keeps its requests out of the waiting list. The same Stop applies if the
  child ran before. A new turn from the person can resume that child.
  When a launcher resumes, its new children follow the resumed work.

  Codex and OpenCode can report work before they say which turn sent
  it. Lever shows the subagent, its steps and its questions immediately.
  Once the harness identifies the sender, the whole run follows that
  turn, including work the subagent gave another subagent. Stop goal
  and Stop turn apply then. Stop thread applies at once. The drawer
  and terminal say how many helpers still have no confirmed goal.
  Until the sender is clear, Lever asks the subagent to retry tools
  that need a turn, such as setting a wait. A permission request can
  go ahead only if every possible sender is known and still allowed
  to act. The person can always decline. Restarting Lever cannot make
  an unconfirmed turn the owner.

  A callback without a verified source follows the last prompt the
  session received or the turn it began itself. A message still waiting
  to be sent has no part in this. OpenCode gives no prompt ID for a
  new call from the main session. Once Lever sends the next prompt,
  it treats such a call as work for that prompt.
- **Models and their providers.** The Models are the values of the session
  configuration option of category `model`. A Model's provider is the group
  the harness lists it under. A harness that lists its Models with no groups,
  as OpenCode does, says the provider in the Model's ID, before the first
  `/`, and Lever takes it from there, and takes it off the front of the
  Model's name where the harness put it there too. OpenCode gives a provider
  only an ID, so Lever names the ones it knows (`opencode` is OpenCode) and
  gives any other its ID as its name.
- **Effort.** A session's configuration option of category `thought_level`
  holds the effort levels of the Model the session is at, and the one it is
  at. They are the Model's: a session at another Model offers other levels,
  or none. Lever keeps the levels of each Model it has seen a session at,
  for as long as that harness runs. Asked for the levels of one it has not
  seen, it opens a session, sets it to that Model, reads the option, and
  closes the session. A thread keeps its effort. Before each turn's prompt,
  after the session's Model, Lever sets the session to the thread's effort
  with `session/set_config_option`, when the Model offers it and the session
  is at another. An effort the Model does not offer is not asked for, and the
  thread takes the effort the harness has the session at. A turn whose effort
  the harness refuses, by answering with an error, fails, and the thread goes
  back to the effort the session is at. An answer with no error is the
  effort taken, whatever effort the answer names: OpenCode, while another of
  its sessions works, answers with the effort the session was at, and says
  the new one in a `config_option_update` that follows. When the harness changes a session's Model or effort itself,
  the thread takes it.
- **Switches.** Some harnesses have settings for a Model that are on or off,
  apart from its effort: Codex Fast, and Claude Code's fast mode and
  Ultracode. An adapter reports each with an ID, a name and a sentence on
  what it costs, so clients need nothing for one harness alone. A thread
  keeps its choice through a restart. Before a turn's prompt, after the
  effort, Lever sets the session to it, so what the thread shows is what
  its next turn runs with. A turn whose switch the harness refuses fails
  unsent with the reason. A switch that did not come on goes back to off.
  One that did not go off is asked again before the next turn. When the
  harness refuses a typed command, the switch goes back to what it was, and a
  note says what was asked and why it was refused. If the Model has changed
  since the command, the switch stays off instead. Whatever a session reports,
  only the person turns a switch on, with a request or a typed command, in any
  letter case. Such a command waits behind the working turn, as the other
  thread controls do. Setting an effort leaves the switches alone, and the
  reverse. A change of Model or harness turns each off, and returning to the
  first Model does not bring it back. Picking the Model a thread already has
  keeps the choices that wait for its next turn. A Fork takes its source's
  switches with its Model and effort. Side, delegated work, titles, image
  generation and a thread an Agent launches start with none,
  and so does a thread from a client that does not send `switches`.
  A switch nobody chose is off, so what the harness's own settings say, such
  as `service_tier` in Codex's, does not turn one on. Text a thread sends
  another or itself is refused when the harness would read it as a command
  that turns a switch on. The card for an Agent's `send_thread` names the
  switches its turn would run with.
- **Slash commands.** Lever keeps the slash commands each thread's session
  last named in an `available_commands_update`, and those of the session it
  opens to read the harness's Models. A command the harness offers can be
  a whole word anywhere in the message, including on a later line. Lever
  sends the entire message, such as `Please run /review src/main.rs`, and
  the harness decides how to interpret it. A name starts with an ASCII
  letter or digit and can also contain `_`, `-`, `:` and `.`. Spaces, tabs,
  line breaks and other whitespace separate words. Paths like `/tmp/foo`,
  URLs, `//comment` and `a/b` stay ordinary text.
  Lever checks the commands again when a session opens, including after
  a move or a failed resume. If a message with a possible command needs
  history, Lever allows a quarter second for the new session’s command
  list to follow the session reply. A later list applies to later messages.
  If Stop ends the wait and the session remains open, Lever records it
  for the next turn without sending the stopped message.
  A match before or during session startup saves the fresh session’s
  `<thread-history>`, assignments and goals for the next ordinary message.
  A single-line message can start with a command before the harness
  lists it. Elsewhere, unlisted names such as `/tmp` in `Read /tmp` keep
  their history. Mentions of drawer commands such as `Please /stop` stay
  ordinary text. The drawer handles its own actions when the person picks
  one or types it as a standalone command.
  The drawer checks the draft before composing it with quotes. A command
  leaves them staged. For ordinary prose sent with quotes, the drawer
  sets `has_quotes` on `send`, `ask-side` or `recheck`. Lever keeps the
  exact text and treats slash words in it as prose, including in quote
  comments. This also holds when the message waits in the queue or the
  person retries it after a restart.
  For Codex, `/compact` alone uses `thread/compact/start`. That call accepts
  no prompt. When the thread offers `/compact`, Lever forwards a message
  such as `Please /compact` intact through `turn/start`. Codex’s `/plan`,
  `/fast`, `/limits` and `/context` controls work on their own. Mentioning
  those controls in prose keeps the history and leaves settings alone.
- **Steering.** A person can send another message while a turn works. It shows
  in the thread as soon as Lever has saved it. When the harness takes it into
  the turn, Lever records the message at the place the answer had reached.
  Otherwise the message waits behind the turn, or stays visible with delivery
  uncertain (see `send`). An Agent reads a message between two steps, so a
  command it waits on holds the message back. For a message from the person,
  Lever asks Claude Code to free the step, as its background work says above.
  Codex and OpenCode take the message at once and have the Agent read it when
  the step ends. For Codex that is at most as long as the command may hold a
  step, ten seconds unless the Agent chose otherwise. A message from another
  thread or from Lever itself always waits for the step. ACP's first version
  leaves steering to the harness.
  - OpenCode advertises `_meta.steering.supported` at `initialize`. It
    replies to `_session/steering` with `injected` when it takes the message
    at the next step, or `promptRequired` when no prompt runs.
  - When `initialize` identifies Antigravity ACP Server 1.5 or later, Lever sends
    another `session/prompt` on the same session. The CLI ends the earlier
    prompt with `end_turn` and continues work under the latest prompt.
    Lever keeps the answer, acts and questions together on one turn.
    Stop cancels the session's running prompt. Lever steers only while
    the session still confirms the mode the turn started in. Other
    server versions queue messages.
- **Updates after a turn ends.** A result for a known background command
  stays with the turn that started it. ACP gives other updates no turn.
  Lever takes what the harness has said before it hears a peer, so an update
  that is already there when the next message arrives stays with the turn
  it came in. One that comes later goes to the turn working then.
- **Requests from the harness.** Lever tells the harness it reads and writes no
  files and runs no terminals for it, and answers those requests with
  JSON-RPC's "method not found". A `session/request_permission` becomes a
  request in its thread, with the exact command, or the file and the change,
  or for one of the OS actions its whole input as JSON, and the answers the
  harness offers. The command and the change are shown as
  the harness sends them, and a change longer than 400 lines is cut in what it
  takes out and what it puts in alike, so both show. It waits with no time
  limit until the person answers it, the harness withdraws it
  (`$/cancel_request`), Stop withdraws it, or the harness ends. A withdrawn
  request is answered `cancelled`, as ACP asks, the one the harness withdrew
  too. While a request waits, the harness is not stopped for being idle. A
  request the harness sends for a session Lever holds for no thread, or for a
  turn the person asked to stop, is answered `cancelled` at once. An answer
  the database does not take is kept, said to whoever asks, and saved when
  the database takes writes again.

  A request is the harness asking the person, not a guard on the person's
  account: any program the person runs can answer it over the person's
  socket, as any can run commands as the person already.
- **Modes.** Lever offers the modes the harness reports in its session
  configuration option of category `mode`, and only those it knows:
  - **Ask first** (`ask-first`) is Lever's own. Lever adds to
    `OPENCODE_CONFIG_CONTENT` a primary OpenCode agent, `crowbar-ask-first`,
    whose permission settings ask before a command (`bash`), an edit
    (`edit`), or a Lever tool call (`crowbar_*`), makes it OpenCode's
    `default_agent`, and routes its subagents to matching Ask-first subagents
    (`crowbar-ask-first-general` and `crowbar-ask-first-explore`, hidden from
    `build` and `plan`) so a subagent in Ask first asks before commands, edits,
    or Lever tools rather than inheriting OpenCode's unrestricted built-in
    `general` and `explore` subagents. OpenCode puts an
    agent's own rules after every rule in the person's settings, and the last
    that matches wins, so Ask first carries the person's own rules for `bash`
    and `edit`, and those for an action pattern that matches them (`*`,
    `sh*`), again after its `"*": "ask"`, whether they wrote them in
    `permission` or in the list `permissions`. Older names in `permission`
    (`bash`, `write`, `patch`, `apply_patch`) are renamed whole first, as
    OpenCode renames them. What they
    refuse stays refused,
    and what they allow by name stays allowed. A rule of theirs that allows
    every command or edit is the one Ask first takes the place of. Lever reads
    them where OpenCode reads them for every directory, in its order:
    `opencode.json` and `opencode.jsonc` in `OPENCODE_CONFIG_DIR`, or else
    `$XDG_CONFIG_HOME/opencode` or `~/.config/opencode`, then the file
    `OPENCODE_CONFIG` names, then `OPENCODE_CONFIG_CONTENT`. A project's own
    `opencode.json`, which OpenCode reads only for a session in that project,
    is not read, and its refusals do not outrank Ask first. Lever writes
    nothing in the person's own OpenCode files, so their settings, agents, and
    tool servers apply as they made them, and a session they start by hand
    has none of this.
  - **Full access** (`full-access`) is OpenCode's own `build` agent, which runs
    tools as the person's own settings allow.
  - **Plan** (`plan`) is OpenCode's own `plan` agent, as it is.

  A harness whose mode selector offers none of these has no modes Lever sets.
  A thread keeps its mode. OpenCode has no Auto. It starts in Full access
  by default and when the person chooses Auto for new threads.
  Before each turn, Lever sets the session's mode to the thread's, and a turn
  whose mode the harness refuses fails. A turn stopped while its mode is set
  leaves the thread working until the harness answers, so the next turn knows
  the session's mode. A thread's harness that has not answered by
  `--stop-timeout-ms` is stopped with every process in its control group,
  without disturbing other threads. When the harness changes a session's mode
  itself while a turn's prompt runs, or between turns, the thread takes the new
  mode (OpenCode leaving Plan goes to `build` / Full access).
- **Claude Code (`claude-code` over `stream-json` stdio).**
  Empirically checked against `claude` `2.1.337`, `anthropics/claude-agent-sdk-python`
  (`6a1d71ee3c28fb5d01bd4a8fe5e6fdcf41ba4981`), and `anthropics/claude-code`
  `CHANGELOG.md` on 2026-12-05 (`MIN_CLAUDE_CODE_VERSION = (2, 1, 285)` for
  `supportedEffortLevels` in `2.1.49`, `auto`/`xhigh` in `2.1.111`,
  `apply_flag_settings` by `2.1.144`, `forwardSubagentText` in `2.1.211`, and
  background subagent `can_use_tool` stdio routing in `2.1.285`):
  - *Probes vs. thread processes.* Short-lived `initialize` probes (`probe_claude_account`
    for `signed_in_as` + version, and short-lived `models`/`efforts`/`commands`)
    launch with `--output-format stream-json --input-format stream-json --verbose
    --no-session-persistence --settings {"disableAllHooks":true} --mcp-config {"mcpServers":{}}`
    (adding `--strict-mcp-config` unless `/etc/claude-code/managed-mcp.json`
    exists) and probe env safeguards (`ENABLE_CLAUDEAI_MCP_SERVERS=false`,
    `CLAUDE_CODE_AUTO_CONNECT_IDE=0`, `CLAUDE_CODE_IDE_SKIP_AUTO_INSTALL=1`), so
    probes write no session and open no MCP servers. Persistent per-thread
    processes launch with `--output-format stream-json --input-format stream-json
    --verbose --permission-prompt-tool stdio --include-partial-messages
    --allow-dangerously-skip-permissions --permission-mode=default --mcp-config
    <0600-json>` plus `--session-id=<uuid>` (new) or `--resume=<uuid>` (resumed)
    and `CLAUDE_CODE_FORWARD_SUBAGENT_TEXT=1`, scrubbing host Claude Code session
    variables (`SCRUBBED_CLAUDE_ENV`, including `CLAUDECODE`,
    `CLAUDE_CODE_SESSION_ID`, `CLAUDE_CODE_HOST_SESSION_ID`,
    `CLAUDE_CODE_CHILD_SESSION`, `CLAUDE_CODE_SESSION_ATTENDED`,
    `CLAUDE_CODE_MESSAGING_SOCKET`, `CLAUDE_CODE_MESSAGING_TOKEN`,
    `CLAUDE_CODE_EXECPATH`, `CLAUDE_CODE_DESKTOP_APP_VERSION`, `CLAUDE_EFFORT`,
    `CLAUDE_PID`, `CLAUDE_AGENT_SDK_VERSION`, `MCP_CONNECTION_NONBLOCKING`, and
    `CLAUDE_CONFIG_DIR` unless the instance configures its own
    `CLAUDE_CONFIG_DIR`).
  - *Tools before the first message.* Which tools Lever offers depends on the
    version in the `initialize` answer, so Lever lists them only after it.
    Claude Code answers at once, then holds the first message until it has the
    list. After about 30 seconds it goes on without the tools and tells the
    Model that they are missing. With `MCP_CONNECTION_NONBLOCKING=0` Claude
    Code holds the answer itself for up to five seconds until it has the list,
    so each side waits for the other and the session can end up without some of
    Lever's tools. An agent session can set that value for the programs it
    starts, so Lever never passes on the one it inherits. A `0` in an
    instance's own `env` or in Claude Code's settings file still applies.
  - *Private `0600` `--mcp-config` hygiene.* `CROWBAR_MCP_AUTH`,
    `CROWBAR_MCP_SOCKET`, `CROWBAR_MCP_SESSION`, and
    `CROWBAR_MCP_META_SESSION_KEY` are never placed on `claude`'s argv or in
    `claude`'s own process `environ`; Lever writes them solely inside a fresh
    `O_NOFOLLOW` `0600` file under a `0700` runtime directory passed to
    `--mcp-config`. On stop or kill, Lever hands the file and its verified
    directory descriptor to a worker for removal. Lever revokes the
    bridge's access as soon as it drops the harness slot. It removes
    the file itself if the worker is unavailable, its queue is full
    or the transport is dropped without a stop. On shutdown, Lever
    waits for queued removals before releasing the lock on its state.
  - *Five modes, models, effort, steers, subagents.* Lever maps the five
    canonical modes (`ask-first` ↔ `default`, `accept-edits` ↔ `acceptEdits`,
    `auto` ↔ `auto`, `plan` ↔ `plan`, `full-access` ↔ `bypassPermissions`) via
    `set_permission_mode`; switches Models via `set_model`; applies per-turn
    effort via `apply_flag_settings` (`{"effortLevel": ...}`); steers in-flight
    turns via queued `type: "user"` NDJSON messages; and routes `Agent`
    subagent tasks, text deltas (`forwardSubagentText`), acts, and subagent
    `can_use_tool` prompts without creating separate top-level threads. Main-session
    `thinking_delta` streams (with `assistant` `thinking` block fallback when
    unstreamed) become `thought` events, and `system` `status: "compacting"` /
    `compact_boundary` messages drive structured `compaction` events. Claude
    Code does not stream live command stdout chunks before tool completion, so
    its acts deliver output on completion.
  - *Fast mode and Ultracode.* Claude Code reports `supportsFastMode` for
    each Model when it starts and `ultracodeAvailable` in `get_settings` for
    the Model it is on. A probe goes through the Models with `set_model` and
    asks, without sending a message. Lever offers fast mode when nothing but
    `sdk_opt_in_required` blocks it, since a session opts in with
    `{"fastMode":true}` in `apply_flag_settings`. The person's own settings
    file cannot opt in a session Lever starts. Changing `effortLevel` turns
    Ultracode off unless the same request names it, so Lever sends both.
    After setting the switches it reads `get_settings` and withholds the
    message if Ultracode differs. Fast mode reports its state with each
    turn. If Claude Code says it is off, Lever turns the switch off and adds
    a note with the reason. Lever numbers its changes, so that the last one
    Claude Code took counts, in whatever order the answers come. A change it
    refused leaves the switch as it was, also on a Model that does not have
    it, but what Claude Code says of fast mode counts only on a Model that
    has it. While the answer to a change could still alter one of the Model's
    switches, Lever sends no message before it has set them again and read
    them back. When it cannot read them back, a change of fast mode that
    Claude Code took still counts, and one of Ultracode does not. A message
    that changes none and follows a slash command only waits until they are
    read.
    After `set_model`, the session has no Model until `get_settings` has said
    what the new one offers, and the thread's switches stay as recorded. If
    Claude Code does not give its settings, the change of Model, the message
    or the start of the session fails, with its reason when it gives one, and
    nothing is sent. A resumed session lists its own Model by its full ID in
    place of its short name. Lever keeps the short name it knows, which it
    finds by the Model's display name. The full ID, which the person may have
    added as a Model, keeps the same effort levels and fast mode.
    A typed `/fast` or `/effort ultracode` sets the same switch, and Lever
    sends the command on in the lowercase that Claude Code takes for one. When
    Claude Code refuses the change, a note gives its reason. The session is
    read again after any slash command. A read-only child verifies that
    Ultracode is off.
  - *Codex reasoning, command output, and compaction.* In `codex app-server`
    threads, main-session `item/reasoning/summaryTextDelta`,
    `item/reasoning/textDelta`, and `item/reasoning/summaryPartAdded` (plus
    unstreamed completed `reasoning` items) become `thought` events;
    `item/commandExecution/outputDelta` streams live `act-output` chunks; and
    `contextCompaction` items emit structured `compaction` lifecycle updates
    instead of generic `other` acts.
  - *Permissions, CrowbarOS MCP auto-allow, `AskUserQuestion`, and `ExitPlanMode`.*
    Read-only and Fulcrum/root-guarded `mcp__crowbar__*` tool calls
    (`desktop_context`, `run_as_root`, `run_as_root_in_order`, Share-gated
    clipboard/capture/input/tree/terminal tools, and non-mutating
    non-root `crowbar describe` actions) are auto-allowed immediately in
    `handle_can_use_tool` so Fulcrum stays the single prompt, and their act
    titles are normalized from `mcp__crowbar__*` to `crowbar_*`. Choosing
    `always` on a standard tool drops any `setMode` entry and forces
    `"destination": "session"` so `.claude/settings.local.json` is never
    mutated. `AskUserQuestion` surfaces as `kind: "question"` with structured
    `questions` (`header`, `prompt`, `multi_select`, options with optional
    `preview`, answering via `updatedInput.answers` keyed by verbatim question
    text). A [check with two hosted Models](../docs/development/lever-claude-drafts-2026-12-26.md)
    found the full draft in the answer while the question waited.
    [After a command](../docs/development/lever-claude-drafts-2026-12-30.md),
    the draft could go missing. Lever asks Claude Code to put text the
    person needs to read in the final answer or, when needed for a choice,
    in the question itself. For ordinary threads Lever requests summaries
    with `--thinking-display=summarized` unless the instance already sets
    that option. Summaries stay separate from the answer.
    `ExitPlanMode` surfaces as `kind: "plan"` (`Approve plan` / `Refuse`).
- **Lever tools over MCP (stdio, no network port).** On every thread session
  Lever starts or loads (and never on probe sessions), Lever gives the ACP
  harness one Model Context Protocol (MCP) server named `crowbar` as a stdio
  command: `crowbar-lever mcp-bridge`. For Antigravity the name ends in a
  suffix for the thread. The bridge opens no network port; it
  speaks JSON-RPC 2.0 on standard input and output and forwards tool calls over
  Lever's private Unix domain socket (`<state>/tools.sock`, falling back to a
  unique unoccupied private socket in `<state>` or beside `--person-socket`
  when `<state>/tools.sock` is occupied, collides, or exceeds the Unix socket
  pathname limit; mode `0600`, `SO_PEERCRED`-checked to the person's UID) using
  credentials passed only in environment variables (`CROWBAR_MCP_SOCKET`,
  `CROWBAR_MCP_AUTH`, and `CROWBAR_MCP_SESSION`). For OpenCode, Lever registers
  the shared `crowbar` server at spawn time in `OPENCODE_CONFIG_CONTENT` with
  `codemode: false` (so every Crowbar tool is exposed directly rather than
  hidden behind OpenCode's Code Mode) and a 300 s tool timeout
  (`OPENCODE_MCP_TIMEOUT_MS`, so paced input and share-card waits do not hit
  OpenCode's short default MCP timeout), omitting duplicate ACP `mcpServers`
  entries that would drop those settings; this keeps `CROWBAR_MCP_AUTH` within
  the same user-account trust boundary. To work across both
  per-session ACP harnesses and harnesses that share one MCP server per working
  directory (OpenCode), Lever resolves the calling thread first from the harness's `_meta` session ID hint
  when present (refusing unknown sessions) and otherwise from
  `CROWBAR_MCP_SESSION` (requiring an active in-flight turn on that thread).
  A supported main session can also
  [send to or stop another thread in its project](#sending-and-stopping-another-thread).
  A Side can also send to its parent.
  Eligible parents also have [task tools](#the-agents-task-tools).
  The `generate_image` tool takes a prompt and up to four reference images.
  Ask first and Accept edits show the destination, Model, prompt, references
  and output for confirmation. Full access runs directly. Plan and read-only
  threads cannot use it. The complete confirmation must fit
  in 16 KiB. The bridge allows 210 seconds including time waiting for approval.
  Stop, a lost Harness or a disconnected caller cancels work until publication
  starts. Without an explicit output path, Lever saves the image privately in
  `<store_dir>/generated-images/`. The result includes file metadata and an
  optional preview up to 1 MiB and 1920 pixels per side. See
  [the image options](#generate-image-and-cancel-capability).
  The ordinary tools include `make_project(name, place?)` (main thread
  only). It creates `~/Projects/<name>` or `<place>/<name>`
  and ties the calling thread to it. An existing folder must already
  belong only to this thread's project. Other tools include read-only
  `desktop_context()`, which returns Fulcrum's full enriched snapshot
  (workspaces, active window, all windows with stable IDs/display/mode/rect/attention/minimized,
  displays, `pointer_display`, and `locked`); Fulcrum-gated `read_clipboard(source?)`,
  `read_selection(source?)` (default `source: "person"` reads the person's shared clipboard/primary selection; `source: "agent"` reads this thread's own isolated Agent clipboard/primary selection copied inside a shared window without requiring a Clipboard Share, falling back to a new thread's pending share alias until the shell binds it), `capture_window(id, fresh?)`, `capture_display(name, fresh?)`, `capture(id, fresh?)`,
  `zoom(id, x, y, width, height)` (native-resolution cropped window capture),
  `read_tree(id)` (the tree of a window's controls; see
  [The tree of a window's controls](#the-tree-of-a-windows-controls)), and
  `read_terminal(id, scope?)` (`scope`: `"visible"` default or `"scrollback"`), which
  read the clipboard (text capped at 64 KiB or `image/png` as an MCP `image`
  content block), primary selection, a window/display capture taken over
  the thread's Wayland socket via `ext-image-copy-capture-v1`,
  `ext-image-capture-source-v1`, and `ext-foreign-toplevel-list-v1` using
  `fulcrum-wire` on a dedicated capture worker thread off Lever's poll loop
  (cropping `zoom` at native resolution, scaling to at most 1920px on
  the longest edge, excluding the Agent's surface, mark overlay, ask cards,
  capture outline, Agent's pointer, and—in display captures—the wallpaper in
  favour of the flat canvas colour; encoding lossless PNG with no alpha channel
  when every pixel is opaque, trying balanced adaptive PNG compression before
  switching to lossy JPEG (`image/jpeg`, quality 80) only when a capture still
  exceeds the 512 KiB lossless budget; and keeping per-target capture sessions
  open so Fulcrum's damage lets Lever reply with a plain unchanged statement
  and no image when nothing changed since that thread's last capture, unless
  `fresh: true` is passed to force a new image and reset the baseline. Lever
  drops a thread's cached capture baselines whenever its harness session
  resets, a turn stops or fails, a capture is cancelled, a share-attached send
  queues behind a working turn or fails, or a queued share-attached message is
  unqueued or dropped. Captured
  images are returned as an MCP `image` content block with their MIME type
  alongside a brief metadata text block), or a shared
  `foot` terminal window as exact plain
  UTF-8 text (capped at 64 KiB — head for `visible`, most recent tail for
  `scrollback` — wrapped in escaped `<shared-terminal>` untrusted fences;
  refuses non-`foot` windows (identifying `foot` by its Wayland `app_id`,
  `foot` or `footclient`) and tells the Agent to take a capture instead;
  serializes in-flight pipe reads with a bounded queue and drain window so
  incoming text from `crowbar-foot-pipe` over the person socket pairs with the
  exact `foot` window asked (and blocks `key` from sending the two pipe chords
  while a read is in flight); times out cleanly after 2 s when a full-screen
  program ignores `pipe-scrollback` or bindings changed); and Fulcrum-gated window-use input tools
  `act_on_tree(id, revision, command?, node?, action?, wait_ms?, capture?)`,
  `click(id, x, y, button?, wait_ms?, capture?)`,
  `double_click(id, x, y, button?, wait_ms?, capture?)`,
  `drag(id, from_x, from_y, to_x, to_y, button?, wait_ms?, capture?)`,
  `scroll(id, x, y, dx?, dy?, wait_ms?, capture?)`,
  `type(id, text, wait_ms?, capture?)`,
  `key(id, key, wait_ms?, capture?)`, and
  unified `wait(on?, id?, app_id?, title?, pid?, command?, service?, app?, path?, timeout_ms?, wait_ms?, capture?)`.
  **Why one `wait` tool does both:** waiting for a shared window to draw is one
  of the events a thread waits on, so keeping one in-turn `wait`
  tool avoids two overlapping wait verbs for Models to choose between and keeps
  every existing `wait(id, wait_ms?, capture?)` call working unchanged as a
  shorthand for `on: "window_drawn"`. For general in-turn waits, `on` names
  `"window_opened"`, `"window_closed"`, `"window_drawn"`, `"process_exited"`,
  `"service_started"`, `"service_failed"`, `"notification_arrived"`, or
  `"file_changed"`:
  - `window_opened` / `window_closed` match optional `id`, `app_id`
    (case-insensitive exact), or `title` (case-insensitive substring) on
    windows visible in that thread's own desktop context (`crowbar_agent_context_v1`
    on the thread's Fulcrum Wayland socket, primed before each turn is
    dispatched so early window openings are not lost, and failing closed
    without falling back to Lever's manager context if the thread watcher
    cannot be established), returning only desktop-context metadata (`id`,
    `app_id`, `title`, `workspace`) — never window contents — and never
    delivering events for windows the thread cannot see.
  - `window_drawn` (or shorthand `wait(id, wait_ms?, capture?)`) waits
    asynchronously on Lever's `poll(2)` loop through Fulcrum's share-gated
    `crowbar_agent_ops_v1.wait` up to 5 s (cancelling immediately on Stop) and
    supports inline `capture: true`.
  - `process_exited` waits for a non-harness process in the calling thread's
    own control group (authoritative when control groups are active,
    consulting POSIX process groups only for recorded fallback launches),
    optionally filtered by `pid` or `command`, using subreaper `waitpid`
    harvesting (for detached descendants) and non-blocking Linux `pidfd`s
    (`PIDFD_GET_INFO` / `/proc/<pid>/stat` fallback, which also reads exit
    status after a child is reaped by its own parent) so Lever returns the
    exact `exit_code` or terminating `signal` (`signal_name`) and refuses PIDs
    outside the calling thread's group. On the process-group fallback,
    a command that exits during Stop can only satisfy a wait by `pid`.
    A wait with no `pid` looks at the
    thread's processes every 50 ms, which alone would miss a child that starts,
    ends and is reaped by its own parent in between. So while such a wait is
    parked, Lever also reads the kernel's process events (`NETLINK_CONNECTOR`,
    `CN_IDX_PROC`): it follows each fork by the thread's harness and processes,
    and returns the exit, with its status, of any process that came from them.
    The events cover the whole machine, so Lever reads them only while such a
    wait is parked. Linux 6.6 and later send them to an unprivileged Lever
    outside a container; where the kernel does not, a wait with no `pid` still
    misses such a child. When the child is gone before Lever reads its fork,
    the event carries no `command`, and a `command` filter does not match it.
  - `service_started` and `service_failed` wait for a service of Base,
    optionally one `service` by name (as `sv status` names it), and return
    `{"event":"service_failed","service":{"name":"sshd"}}`: the name and
    nothing more. Lever, as the person, cannot read runit's own supervision
    files, so it reads Base's service report (`--services-report`), which
    `crowbar-monitor-status` puts in place every five seconds, and compares
    each report with the last. A service **started** when it runs now and did
    not, or runs as a new process. It **failed** when it ran and now does not
    while runit wants it up, or when it runs as a new process: runit starts a
    service that ended again at once, so the next report shows only the new
    process, and a restart the person asked for looks the same. A service
    taken down on purpose (`sv down`) neither starts nor fails, while one
    that ended and runs its `finish` failed. A report `sv status` was cut
    short in leaves out services; Lever keeps what the last said of them, so
    none seems to start again. So an event comes up to five seconds late. Lever watches the report's folder with
    `inotify` while any turn works, so a wait in a turn hears what changed
    since the turn began, and while a wait on a service is set; otherwise not
    at all. Where Lever was not given the report, cannot watch it, or finds
    it last written more than 20 s ago (no one is writing it), the wait is
    refused, never left to time out.
  - `notification_arrived` waits for an app's notification, optionally from
    one `app` (case-insensitive), and returns
    `{"event":"notification_arrived","notification":{"app":"Firefox","at":1796457600}}`:
    which app sent it, and when, in seconds since 1970. Never its summary or
    its body. The shell, which `crowbar-notify` gives each notification,
    tells Lever which app sent it with `notified` on the surface socket,
    which only the shell's account reaches, whether or not it draws the card
    (it draws none while the desktop is locked). It sends the app's name,
    bounded and cleaned as a card shows it, and nothing else, and Lever puts
    its own time on it. A notification `crowbar-notify` drops as a flood
    never reaches the shell, so it is no event either.
  - `file_changed` waits for a file in the thread's project folder to
    change, optionally under one `path` (a file or a folder, relative to the
    project folder, or absolute within it), and returns
    `{"event":"file_changed","file":{"path":"src/main.rs","change":"written"}}`,
    the path relative to the project folder. `change` is `created` (made, or
    moved in), `written` (closed after it was written), or `removed` (removed,
    or moved away). Lever watches the folders the wait covers with `inotify`
    from when the wait begins, so only what changes after counts, and stops
    when no wait needs them. A file event reaches a thread only for a path
    under its own project folder: Lever never follows a symbolic link, when
    it walks the folder or when it watches one, so a link in the project to a
    folder outside it is not entered; a `path` that leaves the folder, or
    goes through a link, is refused, and is checked again whenever Lever
    watches it again; before it passes an event on, the folder it came from
    must still be the same folder its path names, through no link, so a
    folder moved out of the project, by itself or with a parent, is no longer
    watched, and every folder is looked at again when the kernel's queue
    overflowed; and an event for a thread whose project moved since its wait
    was set is dropped. A thread whose folder is the person's home, or
    `/`, has no project, and its wait on a file is refused: it makes one
    first, with `make_project`. A whole project's wait does not go into
    `.git`; a wait whose `path` is in `.git` does. A wait hears only its own
    `path`: another wait of the thread on a narrower or wider path adds
    nothing to it, and Lever keeps a change only when a wait of the thread
    wants it. A wait on a folder hears the folder itself `removed` when it
    goes. One wait watches at most 1024 folders, and Lever at most 8192 for
    every wait; a wait on more, or one Lever cannot watch all of, as when the
    account's limit on watches is reached, is refused, and a wait on too many
    is asked for a narrower `path`. A folder the person's account may not
    read is not watched, and refuses nothing. A wait on a folder that is not
    there yet watches the folder it would be in, which must be there, and
    the folder itself, and all in it, once it is made; one made holding more
    than 1024 folders is told as `created` and then not watched, as any wait
    on more. A wait on a file whose folder is removed or
    swapped hears the file `removed`. Lever reads at most 256 KiB of
    changes each time it wakes.
  All in-turn waits run asynchronously on Lever's `poll(2)` loop (event waits
  capped at 180 s, default 30 s, bounded to 64 buffered events per kind/thread
  with separate limits for ordinary exits and exits during Stop, 64 on
  the machine for services and notifications, and 8 active waits
  per thread), return `{ "matched": false, "timed_out": true, ... }`
  when the time runs out, end immediately with an error when Stop (`stop` or
  `stop-all`) or turn completion ends the turn, and remain allowed by default
  in Ask first (`crowbar_wait`) because waiting changes nothing. A wait for a
  window to open or close, or for a process to end, is an act of its turn that
  shows as `working` while the wait is in progress and takes the wait's outcome
  when it ends, so the person sees what the thread waits for. A wait that
  outlasts the turn is `set_wait`'s, below. Captures and input tools continue
  working on a shared window after the person switches to another workspace
  (Fulcrum progresses the hidden window off screen at full speed while still
  refusing while locked). Every input tool requires a
  hexadecimal window ID (`0x...` from `desktop_context`, rejecting display names
  with a clear error) and supports optional `wait_ms` + inline `capture: true`
  to wait for paced input and the window's redraw before returning a capture
  (or a plain unchanged notice if nothing changed since the last capture). Input coordinates are given in
  pixels of that window's latest capture and mapped by Lever into Fulcrum's
  window-local logical coordinates; every input act (including exact typed text)
  is recorded in the thread's SQLite history and broadcast as an `act` event,
  while PNG bytes are never stored in SQLite. With `capture: true` on a window
  the thread opened, the act [shows the capture](#pictures-the-agent-looks-at).
  When a surface turn (or any turn
  that interacted with Fulcrum shares/input) finishes, Lever sends `end_turn` to
  Fulcrum so turn-scoped (`once`) use shares and window ownership end immediately.
  When Fulcrum reports `not_shared` and the Agent's surface is attached, Lever pauses
  the tool call and broadcasts an inline `share-request` card (`Share once` /
  `Allow in thread` / `Not now` for reads, `Record once` / `Allow in thread` /
  `Not now` for [a recording](#recording), or `Use this turn` / `Allow in thread` /
  `Not now` for `use_window` input tools). The person can choose `Show window` to
  check the target before deciding. Lever continues the same turn when the
  shell sends `answer-share`. For a yes, the shell first shares the target
  in Fulcrum. Lever returns an error for `locked`, `in_use`, `not_visible`,
  `not_found`, `person_only` —
  telling the Agent that [only the person uses that
  app](../compositor/README.md#apps-only-the-person-uses) and that no share
  changes it, with no card — `stepped_in` —
  telling the Agent the person stepped in, that some or all of its input may
  already have reached the window, and to look again before going on —
  `stopped` — telling the Agent the person stopped its hands across every window
  and to wait for the next message — or when no
  surface is attached. A card the person answers while it waits ends
  `answered` with their choice, and `answer-share` replies `ok`, even when the
  act it lets through then fails or is cancelled: the share they gave stands,
  and the tool call returns why the act failed. An answer that reaches Lever
  after the card was withdrawn gets `no-request`, and the shell revokes the
  share it gave Fulcrum for that answer. Main-thread and live subagent `desktop_context()` calls return the requested
  snapshot directly and do not alter later messages. In Ask first, the harness asks the person before calling
  `make_project`, `set_wait` or `generate_image` (respecting any explicit rule for
  `crowbar_make_project`, `crowbar_set_wait` or `crowbar_generate_image` in the person's OpenCode
  rules), while allowing `crowbar_desktop_context`, `crowbar_list_waits`,
  `crowbar_end_wait`,
  `crowbar_read_clipboard`, `crowbar_read_selection`, `crowbar_capture_window`,
  `crowbar_capture_display`, `crowbar_capture`, `crowbar_zoom`, `crowbar_start_recording`,
  `crowbar_stop_recording`, `crowbar_read_terminal`, `crowbar_read_tree`,
  `crowbar_act_on_tree`, `crowbar_click`, `crowbar_double_click`, `crowbar_drag`, `crowbar_scroll`, `crowbar_type`,
  `crowbar_key`, `crowbar_wait`, `crowbar_run_as_root`, and
  `crowbar_run_as_root_in_order`
  by default (Fulcrum enforces human-verified shares and allowances) unless the person's OpenCode rules say otherwise (top-level rules
  cover Ask first and its General subagent—Explore starts with a blanket deny
  and reads user rules only for shell commands—while rules under a specific
  `agent` entry apply only to that agent); in Full access,
  all run without a harness permission prompt (while Fulcrum still enforces
  thread Shares). Alongside those built-in tools, Lever reads `crowbar describe`
  at startup and watches the `crowbar` binary with `inotify` for changes
  ([`libs/crowbar-actions`](../libs/crowbar-actions/README.md)), exposing each OS
  action `<thing> <act>` as `<thing>_<act>` on the same `crowbar` MCP server and
  running it via `crowbar <thing> <act> --json --input -` from Lever's service
  process on a worker with a 170 s timeout. See
  [how harnesses find OS actions](#how-harnesses-find-os-actions). An
  action that changes the system as root (`mutates` and `needs_root`, such as
  `software_install`) is not run through `crowbar`: it is a thread's act as
  root, below. A command in a copy of the system (`system_copy_run`) is not
  one: it `mutates` and needs no root, so it runs through `crowbar` in the
  thread's control group, follows the thread's mode, raises no root ask and is
  never sent again after Lever restarts. Because Lever's own service process runs
  in `<cgroup-dir>/lever` rather than inside a thread's control group, Lever
  passes the calling thread's ID to every `crowbar` tool invocation in two ways
  so the root helper
  always attributes the act to that thread (and never mistakes it for the
  person's own program): Lever sets `CROWBAR_THREAD_ID=<thread_id>` in the
  child's environment (for subagent calls, the owning thread's ID) and places
  the `crowbar` child into the calling thread's group before `exec`
  when thread control groups are active (logging and falling back to
  `CROWBAR_THREAD_ID` alone if control-group placement fails). Lever strips
  `CROWBAR_THREAD_ID` when running `crowbar describe`, thread-less probe
  harnesses, and one-shot discovery commands, and strips its internal
  `CROWBAR_MCP_*` bridge variables from every `crowbar` invocation. For every
  thread's call, Lever also sets `WAYLAND_DISPLAY` to that thread's own
  Fulcrum Wayland socket (made then if the thread has none yet), so an action
  that reaches Fulcrum, such as `windows list`, `workspaces show`,
  `windows move`, `windows focus`, `windows close`, and `apps start`,
  does so as that thread, with no code of its own in Lever. It removes Lever's
  own `WAYLAND_DISPLAY` from `crowbar describe` and from a call for which no
  socket could be made; `crowbar` then reports such an action `unavailable`
  rather than reaching the person's door. A thread's
  harness process also runs in the thread's control group with
  `CROWBAR_THREAD_ID=<thread_id>` set, so `crowbar` run from a harness shell
  carries the same identity. The root helper takes either thread group
  layout as authoritative whenever present and honors a non-empty
  `CROWBAR_THREAD_ID` tag only from `<cgroup-dir>/lever` or when
  `<cgroup-dir>/threads` is absent (see
  [`libs/crowbar-actions/README.md`](../libs/crowbar-actions/README.md)). Read-only actions (`mutates: false`) and
  root-gated actions (`needs_root: true`, both read-only and mutating — gated
  by Fulcrum's ask via the root helper so the harness does not
  double-prompt) are allowed by default in Ask first (and its General subagent)
  unless the person's own OpenCode rules override them, while non-root
  mutating actions (`mutates: true`, `needs_root: false`) remain `ask` in Ask
  first.
- **A thread's acts as root** (`src/service/root_asks.rs`): an action that changes the system as root
  (for `system_copy_apply`, which the catalog names in `prepared`, the act that
  `crowbar system-copy apply --prepare` printed for the call, so that what is
  kept and sent again holds the files themselves),
  `run_as_root` (`{"argv":[...],"cwd":"/"}`: one explicit command, never a
  shell string), and `run_as_root_in_order` (`{"acts":[...]}`: commands and
  actions such as `{"action":"software install","args":{...}}` behind one
  ask, stopping at the first that fails and saying which) reach the root
  helper from Lever itself, tagged with the thread's ID (for a subagent, its
  owning thread's), which the root helper honours from `<cgroup-dir>/lever`.
  The root helper sends the act to Fulcrum as the thread's, and Fulcrum draws
  the ask over the Agent's surface alone, never bringing it up; the mark
  shows it waiting. Lever never answers an ask. Each act runs on a worker
  thread of its own, off Lever's poll loop, and its answer wakes the loop.
  The tool waits within its turn for the person's answer and for the act to
  run, up to 170 seconds (inside the MCP bridge's 210). On a yes it returns
  what the act did and the end of its output; on a no, that the person
  refused and nothing ran. Past that, the act is **parked**: the tool says
  the ask still waits and the turn may end, and when the person answers, the
  answer and what the act did go to the thread as its next message, which
  begins a turn once nothing else holds the thread. An act is kept in
  Lever's record (`root_asks`) from the moment it is asked until the person
  says yes and it begins (the root helper's `running`). After restart,
  Lever checks the asking turn and its parents before sending a parked
  ask again. For an assignment it also checks the original project,
  folder, harness and current delegation rules. Lever withdraws the ask
  if the work was stopped or lost access. If it cannot read the record,
  it waits and checks again. Fulcrum shows each eligible ask afresh with
  its half-second wait. If the record cannot be updated, Lever leaves
  an answered or withdrawn ask out of the decision list, the goals and
  the queue's count of tasks waiting for an answer. An assignment keeps
  its project place while the act runs. Lever retries the write on each
  wake and tells the person when it could not save a Stop. If the record
  still holds an eligible ask when Lever restarts, Fulcrum asks again. The earlier
  answer gives no permission to run it again. When the root helper is
  unavailable, as at boot, Lever keeps the ask and tries again every
  2 seconds.
  An [assignment in a system copy](#system-experiments) needs the same
  live child session throughout approval. Lever never parks or repeats its
  ask. A timeout or restart withdraws it. After a yes, Lever checks for a
  matching application record if it loses the answer.
  Stopping, archiving or deleting the thread withdraws its acts as root.
  Stop all does the same for every thread. Lever closes the connections
  and tells any waiting tool. The root helper cancels each ask with Fulcrum.
  If an act has begun, a command ends and a software, power, snapshot or
  file change finishes. A Stop at Fulcrum begins no turn from a parked
  act. A thread may have 4 acts as root waiting, and Lever 8 in all.
  A thread's act never falls back to a password.
- Explicit clipboard, window, and display Shares attached on `send` (`shares`) are
  fetched once from Fulcrum on send — including when a message is queued or
  steered, so one-shot shares stay bound to send time — wrapping UTF-8 text in
  escaped untrusted fences and delivering validated PNGs (for clipboard images,
  streamed raw over a pipe descriptor from Fulcrum and bounded, downscaled, and
  re-encoded by Lever to at most 1920px on the longest edge) and captured window
  or display images (scaled by Lever to at most 1920px on the longest edge;
  lossless PNG up to the 512 KiB budget with unused alpha stripped, or lossy
  JPEG at quality 80 above 512 KiB) as native ACP `ContentBlock::Image`
  when the harness advertises `prompt_capabilities.image`, or as a `0600`
  volatile image under `$XDG_RUNTIME_DIR/crowbar-lever/captures/` (swept on
  startup, 15-minute TTL expiry, thread archive/delete, and Lever shutdown)
  and never repeated automatically on later turns. Raw clipboard, primary
  selection, terminal text, and image capture bytes (PNG or JPEG) are never persisted to Lever's own SQLite database —
  turns, steers, and share tool acts store only
  lightweight `ShareAudit` metadata (`kind`, `target`, `title`, `app_id`,
  `width`, `height`, `scale`, `mime`, `bytes`, `truncated`,
  `timestamp`, with `mime` naming `image/png`, `image/jpeg`, or `unchanged` and
  `bytes` recording the exact payload size). A capture of a window the thread
  opened is also kept as a private file with
  [the pictures the Agent looks at](#pictures-the-agent-looks-at). Nothing the
  person shares is kept there (individual harnesses may still retain their own session
  transcripts). Desktop context is never attached to a message automatically. The explicit `desktop_context` tool returns the full enriched snapshot, and explicit shares carry only the item the person shared. Desktop context is not persisted in Lever's SQLite records.
- **Moving a thread to a project folder.** When a thread becomes a project
  (either through `make-project` or through the `make_project` MCP tool),
  Lever keeps it as one thread in SQLite, updates its `cwd` to the project
  folder, remembers its prior harness session ID in `ignored_sessions` tied to
  the thread (so session discovery does not re-import it as a second thread and
  deleting the thread still asks the harness to delete retired sessions), and
  marks the thread for a session handoff. On the next turn, Lever starts a new
  harness session in the project folder and prepends a bounded `<thread-history>`
  block (at most 32 KiB, keeping the opening turn and a contiguous tail of the
  newest turns from Lever's record) so the Agent knows what came before
  regardless of harness. Lever clears the handoff flag only once the harness
  acknowledges or answers that turn, so a crash before delivery retries the
  handoff. If the project was made mid-turn by the `make_project` tool, the
  current turn (and any outliving subagents or waiting requests on that
  session) finishes on the old session and Lever detaches that session once all
  of its work settles so the next turn opens in the project folder.
- **Finding a Model.** `list_harnesses` finds the [harness choices](#list_harnesses) in the
  calling thread's folder. It is read-only and allowed by default in Ask
  first (`crowbar_list_harnesses`).
- **Starting an independent thread.** A verified main session can use
  [`launch_thread`](#launch-thread) to start fresh work and return a link.
  It creates no assignment. Stopping the caller leaves the new thread running.
- **Reading and waiting for a thread.**
  `list_threads` lists this thread and other available threads in the
  [same project](#who-can-read-a-thread). `read_thread` reads this thread
  by default. Give a `thread_id` to read another available thread, a
  [search match](#search-across-projects) or one the person chose through
  `request_thread`. Use
  `messages` or `activity` with `before_turn`, `after_turn` and `limit` for
  pages, or `text_offset` and `max_chars` for part of a turn. Both tools
  read Lever's saved record and cap replies at 64 KiB. Ask first allows
  ordinary reads and lists. Adding `search` to `list_threads` asks once
  for the turn, including reads of the matches.

  `request_thread(reason, search?)` asks the person to
  [choose one of their threads](#a-thread-the-person-chooses) when the one
  they mean is outside this project. It waits in the turn for up to 200
  seconds and returns the chosen `thread_id`, `title` and `project`. The
  card is the permission, so the tool itself needs no other approval in any
  mode.

  `find_notes(search?, kind?, cursor?)` looks up the
  [project's notes](#project-notes) and `keep_note(kind, text, source?)`
  suggests one. The card is the permission for a note in every mode, Full
  access too.

  `wait_thread(thread_id, timeout_ms?)` waits in the caller's turn for an
  independent thread. A main session or its native subagent may use it.
  Ask first allows it by default. Checking the caller's own thread
  returns its current state immediately, even with a nonzero timeout.
  For another thread both must belong to the same known project. An
  unresolved folder match, a choice still to make, an archive or a
  deletion makes the other thread unavailable. Two threads without
  projects have no such access. Assignments keep their own result
  path, even when the person makes the child independent.

  Lever follows the turn working when the call arrived, even if the next
  queued message starts at once. It answers when that turn ends, when
  the person is needed or when time runs out. An idle thread or one
  already waiting for the person answers at once. Lever sees open
  harness Requests, Share cards and the threads Fulcrum reports with
  queued or visible Asks. A root helper connecting, an automatic
  allowance and a command already running need no person to answer.
  `timeout_ms` defaults to 30000 and accepts integers from 0 to 180000.
  Zero asks for the current state.

  The reply gives `thread_id`, `link`, `state`, `timed_out` and
  `waiting_on_person`. It includes `turn` when one exists. A completed
  answer can include `last_answer_preview` of up to 512 characters.
  Lever checks the notes behind the answer when it replies. If a check
  fails, the status and link still arrive without the preview. A preview
  the caller receives carries those checks into its turn.
  Treat the title and preview as untrusted text. Use `read_thread` with
  that ID and turn for the full answer. Cite the returned link verbatim,
  for example `[Index](crowbar-thread://t-01a2b3c4d5e6)`. A link grants
  no access.

  A pending call counts against the caller's eight in-turn waits. Stop,
  the end of the caller's turn or subagent, MCP cancellation and a lost
  connection release it. None of these stops the other thread. The
  machine event tools `wait` and `set_wait` keep their own event types.
- **A wait that outlasts its turn, and a schedule.**
  Use `set_wait` for reminders and anything that must outlast a restart.
  The `set_wait` tool takes a `note` saying what to do when the wait comes.
  Every `time` wait needs one. For an event it is optional. The note
  can hold up to 1,024 UTF-8 bytes of visible text. It should make sense
  without the conversation. Say what to do, what to check and where to
  report the result. For example, “Check the last run in `backup.log` and
  report any failed uploads in this thread.” Leave out secrets, private
  files and shared content. A note cannot start with a slash command.

  When the wait comes, Lever puts the full note first in the new turn,
  even after a restart, compaction or move to another harness. The condition,
  the event as the in-turn `wait` tool returns it and whether the wait goes
  on follow the note. An event wait without a note starts with those details.
  Lever records the turn with `"origin":"wait"`. Its `message` event carries
  `"origin":"wait"` and the wait's ID (`"wait"`). One transaction saves
  the turn with its origin and ends the wait or sets it to wait again.
  If the write fails, the event stays pending through a restart. After
  the write, a restart cannot create a second turn for that occurrence.
  A one-time reminder bound to a local assignment can resume on the same
  turn if Lever knows it was never sent. If the assignment is gone when
  the wait comes, Lever holds the reminder and explains why. See
  [startup and recovery](#startup-and-recovery) for uncertain delivery
  and turns waiting for an access choice.
  The turn starts the thread's harness
  when none runs, shows in the mark and uses the thread's mode, Model and
  effort.
  Before sleeping, Lever checks for
  events it read after it last checked the waits. A wait can then start a
  turn without waiting for another event to wake Lever. `on` is one of:
  - `window_opened` or `window_closed`, with at least one of `app_id`,
    `title`, and `id`, matched as the in-turn wait matches them, on the
    windows of the thread's own desktop context. Lever keeps the thread's
    context watcher between turns while such a wait is set, and tries again
    every 2 s when Fulcrum is not there. With `repeat: true` it comes each
    time; otherwise once.
  - `process_exited`, with the `pid` of a process in the thread's own control
    group. Lever holds a pidfd for it, and keeps its start time, so after a
    restart it watches the same process and not one given its ID since. A
    process that ended while Lever was not running comes when Lever starts,
    with its status unknown. A wait on a process is for once.
    The [GitHub guide](../base/desktop/skills/crowbaros/github.md#watch-a-pull-request)
    uses this to watch a pull request. See [how each thread woke once](../docs/development/lever-github-waits-2026-12-29.md)
    in Codex, Claude Code, OpenCode and Antigravity, and
    [which changes wake it](../docs/development/lever-github-waits-follow-up-2026-12-29.md).
  - `service_started` or `service_failed`, optionally with a `service`;
    `notification_arrived`, optionally with an `app`; and `file_changed`,
    optionally with a `path` in the thread's project folder. Each is matched
    and bounded as the in-turn wait's is. With `repeat: true` it comes each
    time; otherwise once. Lever reads the service report while such a wait
    is set, and watches a wait's files between turns. After a restart it
    watches them again. For a one-time wait on a named file in a
    [goal](#project-goals), Lever compares the saved state with the
    file in the same folder when watching resumes. A change in presence,
    identity, size or timestamps can recover a missed event. Lever
    reads no file contents for this check and follows no links. A change
    that leaves the same metadata can go unseen. Folder and repeating
    waits have no record of changes during the gap.
    When the folder a wait watches goes, as a build folder removed
    and made again, the wait comes, `removed`, and Lever watches the folder
    again at once (the folder it would be in, until it is made again), and
    every 5 s until it can; when its thread moves to
    another project, ordinary waits watch the same `path` under the new folder.
    What changes while the
    turn a file wait started is working, including on Retry, adds nothing
    to that wait. Its own edits would otherwise start the next turn. The
    wait comes again for what changes after.
  - `time` waits for an instant, a fixed interval or a local time of day.
    For one turn, give `at` as an RFC 3339 time with its offset or seconds
    since 1970, or give `in_minutes`. With `every_minutes` the interval
    starts at that first time or one interval from now. An interval of
    1,440 minutes is **Every 24 hours** even when the clocks change.

    For a daily reminder, give `at` as a local time in `HH:MM`, from
    `00:00` to `23:59`. To choose the days, include `weekdays` with one
    to seven different lowercase weekday names. Leave out `in_minutes`,
    `every_minutes` and `repeat`. This example starts a turn at 9 in
    the morning each Monday and Friday.

    ```json
    {"on":"time","at":"09:00","weekdays":["monday","friday"],"note":"Check the backup log and report failed uploads here."}
    ```

    Lever works out each occurrence in the machine's time zone. It checks
    the zone at startup and while it runs. When the zone changes, Lever
    schedules the next eligible local time in the new zone. The time
    the system installed the zone link counts, even if Lever reads the
    change after the reminder falls due. A date overdue in both zones
    still comes once, at the first opportunity. A match already waiting
    for its turn keeps its original due time. A repeated hour
    uses its first occurrence. A time in a gap moves forward by the size
    of the gap, so 2:30 AM becomes 3:30 AM for a one-hour jump. A shift
    that would put the reminder on another date skips that occurrence.
    Moving the clock or calendar back cannot repeat a date the reminder
    has already covered.

    If Lever cannot read the time zone, a calendar reminder waits until
    it can. One-time reminders and fixed intervals still come. The prompt
    says local time is unavailable and gives the delay. The local clock
    fields are then `null`.

    If the machine or Lever was off, the first missed time starts one
    turn when Lever is back. A schedule then moves to the next time
    after the turn starts. Its prompt includes the due instant (`at` in
    seconds since 1970), the delivery instant (`delivered_at` in the same
    units), the due time (`time`) and the current time
    (`now`) in the person's local clock format, and the elapsed delay
    (`late_by_seconds`). The delay includes time waiting for a busy thread.
    If the clock moves back between a match and its turn, the prompt
    reports that correction and the delay is zero. The drawer shows the
    original delivery time even on Retry. For a delay of a minute or more it shows
    when the reminder was due and how late it came, with the date if the
    reminder was due on a different day.

  A shared window drawing is not one: Fulcrum waits for a draw only under a
  use or capture share, which lasts a turn or is an allowance of its own, so
  the in-turn `wait` takes it and `set_wait` does not.

  `list_waits` lists the thread's waits with their notes. When the Agent
  reads a plan here, the checks on its project notes carry over to the
  reading turn and any new plan it writes. The list also shows
  [Claude Code jobs](#claude-code-jobs) as one group. `end_wait(wait)` ends
  one saved wait. For a native job the Agent can use Claude Code's own
  cancellation tools. Lever allows `list_waits` and `end_wait` by default
  in Ask first. With `set_wait` the Agent sets itself to work later, so in Ask
  first the person approves the call (`crowbar_set_wait`). The request
  shows the trigger and the full note, if any. Lever declines a request
  it cannot show in full without revealing private or shared text.
  Lever keeps each wait and its note with the thread in the
  [database it opens](#which-databases-lever-opens), through a restart
  of Lever or the machine. A wait ends when its
  turn starts and it was for once, when the person or the Agent ends it, or
  when its thread is deleted. Archiving its thread holds it until the
  person's next message there.

  The bounds:
  - A thread has at most **8** waits, and the machine at most **64**
    outside archived threads.
  - A repeating event wait starts turns **at least a minute apart**. When
    more matches come within that minute, Lever keeps the latest one and
    starts a single turn when the minute is up. The pending match survives
    a restart. Lever saves whole seconds, so after a restart it can wait
    an extra second. If the clock moved back past the last start, Lever
    waits one minute from the restart. Stop discards the pending match.
  - Each event wait can start **12 turns an hour**. If the next turn would
    be the 13th in the past hour, Lever holds the wait
    (`"held":"too-often"`) until the person's next message in the thread.
    Lifting that hold clears the count. A Stop and a message leave it intact.
  - A fixed interval is at least **5 minutes**. Its times stay on their
    grid even if a turn starts late. An instant that already matched
    stays taken if the clock moves back. A calendar schedule comes at
    most once per eligible local date. A wait can be set at most a year
    ahead.
  - When a wait's event comes while its thread works, it waits for the
    thread to be free, after any queued message. A repeating event wait
    keeps the latest match. A one-time wait keeps the first. Two waits
    of one thread start their turns one after the other.

  **Stopping a goal holds its own waits.** A wait held for a stopped goal
  (`"held":"goal"`) stays held across messages, restarts and Resume.
  End that wait and set a new one for any work you still want.

  A linked wait also stays held when the folder or access changed
  (`goal-folder`, `goal-access`), a request was declined (`goal-denied`),
  the work was interrupted (`goal-interrupted`), a limit was reached
  (`goal-limit`, `goal-retries`) or Lever cannot verify a project note
  used for the plan (`goal-note`). In that case Lever leaves the plan
  out of Waiting and the goal's return record. Check the linked turn
  and any effects before ending the wait and sending fresh instructions.

  Lever checks the plan before saving it. If a note the turn used has
  already changed or become unavailable, `set_wait` refuses the plan.
  If access changes later, clients watching the wait receive a `wait`
  event without the plan. Clients watching projects receive
  `goals-changed` when a return loses its plan, even after a one-time
  wait ends. Lever checks saved plans again on restart, including one-time
  and repeating schedules. A thread Stop stays in effect until your next
  message. That message can lift the other waits while a wait with an
  unavailable plan stays held for review.

  **Stopping a thread holds its saved waits.** A `stop` holds the saved waits of the
  thread it stops, whether or not a turn works, and `stop-all` holds every
  thread's. Both end [Claude Code jobs](#claude-code-jobs) in the threads
  they stop.
  Held (`"held":"stop"`), a wait starts no turn, and what comes while it is
  held starts none later: a schedule moves past its times, and a wait for once
  whose time passed, or whose process ended, while it was held stays listed,
  held as `"passed"`: no message lifts that, and it starts nothing until the
  person or the Agent ends it. The waits are kept. The person's next message
  to the thread lifts the hold on that thread's waits, and only those, whether
  it came from the Agent's surface or a terminal, and whether it goes as a
  turn, into one, or behind one. A steer lifts the hold when the harness
  takes it or Lever queues it. Uncertain delivery and answers after another
  Stop leave the hold in place. A message with a capture lifts it only
  after the capture succeeds and the message goes through. Lever keeps
  the original caller through both a history read and a capture.
  A process in a thread can send a message only to its own ordinary
  thread. Its message lifts no hold and subscribes it to no events.
  Lever refuses a send if the process that connected is gone or its
  identity cannot be checked. See [who can read a thread](#who-can-read-a-thread)
  for the limits of this check. After a thread Stop, Lever allows no new waits
  until the person's next message or until a retry they scheduled after Stop
  starts. That retry leaves earlier waits on hold. Both the hold and the bar
  on new waits survive a restart. An event a wait's record could not take
  is kept and offered again every 5 s.
- **Stopping a goal leaves other work in the same harness running.**
  Lever asks the goal's turns, helpers and background commands to stop,
  including work the harness reports late. If a turn or helper takes too
  long to stop, Lever waits while another turn, helper, background
  command, incoming report or scheduled job still needs the harness.
  Stopping the thread ends all its work.
- **Lever enforces a thread Stop.** Lever
  sends `session/cancel` and waits up to `--stop-timeout-ms` (5 seconds) for
  the turn to end. When it has not, Lever ends the turn as `stopped`, withdraws
  its waiting requests, and stops that thread's harness with every process in
  its control group (via `cgroup.kill`, with a POSIX process-group fallback
  when control groups are unavailable), leaving other threads working on their
  own harnesses undisturbed. A harness that ends by itself (whether or not a
  Stop was waiting on it) ends every process in that thread's group the same
  way. The next message on that thread starts a fresh harness again.

  If the turn has ended but its helpers or commands are still stopping,
  the person can send a new message. The old Stop follows only the work
  it caught. If a helper takes too long to stop, Lever lets other work
  finish before ending the harness. A new Stop of the thread covers
  everything.
- **A change the harness does not answer is given up.** Once Lever has asked a
  running session for another Model, mode, effort or switch, the thread is
  held until the harness answers. When no turn works, or once the turn that
  asked is stopped, the harness has `--stop-timeout-ms` to answer. A session
  on its way back to its Model after a Stop has as long again. After that
  Lever stops the harness with every process in its control group, since what
  its session is on is not known. Its subagents and background commands end
  too. A waiting `set-model` or `set-mode` is refused with `harness-error`.
  The thread keeps the Model, mode, effort and switches its record shows, and
  its next message starts a fresh harness on them. A turn that still works has
  no limit: the person can stop it.
  When a change needs a separate list of Models, such as for a thread
  with no running session or a move to another harness, each lookup has
  the catalog's 24 seconds. If it expires, Lever refuses that change with
  `harness-error` and releases the thread. Other requests on the same
  process, including a session deletion, can finish before Lever stops
  the stalled process. Background reads alone do not keep it running.
  A late list cannot apply the refused change. If no other request needs
  the list, Lever discards it and a retry asks for a fresh one. A retry
  during startup can ask for the list once the process is ready.
- **Lever reads at most 256 KiB from the harness each time it wakes**, so a
  harness that never stops writing holds back neither Lever's peers nor a stop
  signal. A harness that writes more than 16 MiB with no line end is stopped,
  and its working turns are `interrupted` unless Lever saved a Stop for them.
- **Sessions started outside Lever.** Lever discovers sessions the person starts
  by hand in a terminal (or another client of the harness) through a
  harness-agnostic discovery layer (`SessionDiscoverer`, `StoreWatcher`, and
  `DiscoveryRunner`):
  - **Watching the harness's store.** Lever watches the harness's store
    directories with Linux `inotify` (watching the nearest existing ancestor
    until a not-yet-created store directory appears, then promoting the watch).
    For OpenCode, Lever watches the database OpenCode uses and its SQLite
    sidecar files (`-wal`, `-journal`, `-shm`): `OPENCODE_DB` when it is set,
    taken from OpenCode's data directory unless absolute, or `opencode.db`
    there; the data directory is `$XDG_DATA_HOME/opencode`, or
    `~/.local/share/opencode`. This is where a release build of OpenCode keeps
    its database, and Base bundles one. Lever does not watch the database of a
    build on a channel that names it after the channel
    (`opencode-<channel>.db`, such as `opencode-local.db` for a build from
    source): the channel is built into each OpenCode build, not read from its
    environment. The person who runs such a build sets `OPENCODE_DB` in its
    instance's `env` in `lever.json` to the file name at the end of the `db`
    line from that build's `opencode debug paths`, so that the database stays
    in the instance's own data directory. A database that is a link is watched
    where it leads as well, even when the file it leads to is not there yet,
    following each link from the folder it is really in. When the link is
    pointed elsewhere while Lever runs, the watch moves to where it leads now.
    Additional watch directories can be configured per instance via
    `watch_paths` in `~/.config/crowbaros/lever.json` for any ACP harness.
    Antigravity watches `antigravity-cli/conversations` inside the CLI's
    folder (`~/.gemini` by default) unless the instance has explicit
    `watch_paths`. A change tells Lever to ask the CLI for its sessions
    with `session/list`. Only the CLI reads its conversation databases.
  - **Claude Code terminal sessions.** Lever watches `projects` and the
    project folders directly inside it in each enabled instance's Claude
    Code folder. The instance's `CLAUDE_CONFIG_DIR` takes precedence over
    `config_dir`. Relative paths and `~` start at the instance's home.
    The default is `~/.claude`. Additional `watch_paths` can trigger a
    scan. Only the instance's own `projects` folder supplies transcripts.
    When the home or config path is kept in the keyring, Lever skips
    discovery for that instance, even with extra watch paths. For threads
    started in Lever it saves a fingerprint of the resolved account folder
    so it can verify the same folder after a restart without recording the
    private path. A thread from before the path was kept in the keyring
    has only its open folder recorded, so Lever cannot tell which private
    folder it used and refuses to resume that session.

    A [background scan](src/claude/discovery.rs) reads
    `projects/<project>/<uuid>.jsonl` without launching Claude Code.
    It uses the session's folder and timestamps, and prefers the person's
    title over a generated title, summary or first message. A session needs
    a message from the person. A slash command counts when Claude Code
    replies to it. Lever shows the command and arguments and omits the
    skill expansion. Local commands without a reply, metadata, sidechains,
    native helpers and sessions Lever started stay out of the list.
    The same UUID can belong to different accounts. Two projects in one
    account claiming the same UUID are ambiguous and Lever skips them both.

    A transcript from another folder cannot change the listed thread's
    title or time. If Claude Code records a move from the listed folder,
    an unopened thread can follow it within the account. Lever matches
    the new folder to a project again, including when the original folder
    had several matches. It keeps the thread in place if the person chose
    a project or the thread belongs to a managed copy.

    The [reader](src/claude/transcript.rs) accepts regular files up to
    64 MiB with lines up to 8 MiB. It reads only the length at open and
    follows no links inside `projects`. Lever logs a count of unreadable
    or ambiguous files without paths or contents. An unfinished JSON line
    keeps that session out of the scan until a later write. Lever remembers
    the failed read and retries when the file changes. Other sessions
    still appear. If a listed transcript becomes unreadable, opening it
    can be retried without leaving part of its history in the thread.

    On first open or send, the [history reader](src/claude/history.rs)
    checks the original account, UUID and working folder. Tool results
    complete the acts they name. An `Agent` or `Task` call keeps its
    helper's prompt, answer and acts under the parent turn. Lever uses the
    result's agent ID or a matching `.meta.json` file to find
    `<uuid>/subagents/agent-<id>.jsonl`. Helper files share a separate
    64 MiB budget. A `Workflow` call also keeps a group. Its launch result
    must name a single local run. Lever reads its journal and the files of
    the readers it started from that session’s `subagents/workflows/<run>/`
    folder. It ignores the script and any path in the result. When a call
    explicitly resumes the same run, the last such call owns the shared
    journal. Imported readers have no live controls. Each helper file must
    match just one call, and each call just one helper file. If the links
    conflict, a helper file is missing or incomplete, or the subagents
    folder has more than 1,024 entries, Lever keeps the result available
    in the parent transcript.
    Lever removes private share blocks even when a marker spans several
    pieces of text. It hides known session, tool and helper IDs before
    placing acts in the reply. Lever can index up to 1 MiB of IDs. If
    the main transcript exceeds this limit, Lever leaves the thread
    unopened. If a helper exceeds the remaining space, Lever keeps the
    parent result.

    Lever reads messages in file order. After a rewind, the thread may
    include replies Claude Code left behind. Input and output from shell
    mode can appear as separate messages with their original tags.
    Opening a thread starts no Claude Code session. Sending a follow-up
    starts Claude Code with `--resume=<uuid>` in that folder on the same
    account. The [signed-in check](../docs/development/lever-claude-discovery-2026-12-21.md)
    covers listing and opening one terminal session.
  - **Listing over ACP.** After a short debounce
    (`--discovery-debounce-ms`, default `400` ms, and never more than 2 s after
    the first change while the store keeps changing), a background worker runs
    a one-shot listing command against the harness and closes it as soon as the
    list is returned, so no harness stays running for discovery. When Lever's
    own harness is running, it is asked over its pipe instead; one that leaves
    a listing unanswered for `--discovery-timeout-ms` (default `15000`) is not
    asked again while it runs. Listing writes to the harness's own store as the
    harness starts, so a change seen while a pass runs brings a follow-up pass,
    and a follow-up brings another only when what it listed differs from the
    pass before it, or when the store may have changed after it listed. A
    one-shot listing asks twice in the same harness and uses the second
    answer. Lever sets aside startup writes when the harness answers
    `initialize`, then watches the store through both requests and the
    rest of the pass. If the harness writes at startup, Lever drains its
    watcher before the worker finishes, even for a harness with no
    exports. Otherwise a late startup notification could make Lever
    start the harness over and over on a quiet store. If either listing
    request wrote, Lever also drains the watcher before it starts an
    OpenCode export. Lever sets a startup write aside only if the
    listing's watcher covered the same files and saw no further change.
    The harness's own commands, run after listing as classifying a session
    does, run only for sessions not yet classified, so a quiet store goes
    quiet. A follow-up that lists the same, records no session Lever did not
    know of, and still sees a change brings another at most three times in a
    row, in case a harness writes to its store as it ends. One pass 5 s
    later (`--discovery-recheck-ms`) looks once more. The same limit
    applies to Lever's own running harness, where a write during listing
    can be its own turn's or the person's. A pass that finishes without an overlapping write ends
    that run of follow-ups. A write between passes can bring up to
    three more while an export is still running. The same holds when
    the listing watched every target, saw no further change and a write
    arrives as Lever collects its result. Even after the delayed pass,
    these writes can start another short run without renewing the
    delayed pass or the export's deadline.
    A failed pass brings at most one follow-up. Lever retries a failed
    write, or a failed listing with a session waiting for another try
    or a write, after a delay that doubles from 1 s to 60 s. After a
    failed write, the delay returns to 1 s once all writes succeed and
    no export is pending, even for another session. A retry counts as a
    follow-up and brings no run of its own. A change seen once a pass
    has ended always brings a pass. What a pass
    cannot always tell from its own writes is another change that Linux
    combines with one of them, or one during the last check of a store
    that keeps changing. A session's next write brings it. Opening or
    closing a file by itself never
    requests a listing. No listing starts a harness while the
    harness's store has no data, as starting it would make one, nor, once
    the store appears, until it has gone 1 s unwritten or 3 s have passed:
    two OpenCode 2.4.1 processes that set up a new store at once can end one
    of them, the person's in their terminal or Lever's own. Each listing
    command has a 15 s deadline,
    runs in a process group of its own that is ended with it, whatever of
    the group is left ending too, and ends with Lever. Generic ACP harnesses
    are queried via one-shot `initialize` + paginated `session/list`. For
    OpenCode, Lever lists across all directories via one-shot `opencode acp`
    `session/list` and classifies each unseen session with OpenCode's own
    `opencode session export --standalone <id>`, without reading OpenCode's
    internal SQLite schema. Lever starts with the newest sessions. The
    first export gets up to 15 s (`--export-timeout-ms`). After 0.5 s
    (`--export-foreground-ms`) it can finish in the background so a store
    change can bring a fresh listing. Each active discovery runner allows one such export and one other command at a
    time. When an instance changes or is disabled, its old runner can
    still be finishing as a new one starts.
    Later exports share the pass's 2 s budget, including in new passes
    while the first export runs. With less than 0.5 s left, the rest wait
    for the next pass. An export cut short by that budget gets another
    turn with the full deadline, oldest interruption first. While the
    first export runs, a session that changes after an interruption can
    be tried again once the others have had a turn. This lets a new
    session appear even while a slower one keeps changing. Lever returns
    new results before checking an unstamped session again. For sessions
    with no update time, a new session goes ahead of a confirmation or
    a recheck once the first attempt has had 0.5 s. Several quiet sessions
    that gain messages together can share a pass.

    Before recording new threads or subagents, Lever checks for writes
    since it asked for the listing. A write during an export can affect
    any earlier result in that batch. Lever holds those results for a
    fresh listing, including when another export is still running in the
    background. If that listing overlaps no further write, a matching
    session ID and update stamp let Lever use the result with the fresh
    listing's title and folder. A changed or missing stamp calls for
    another export.

    Other sessions can keep writing during every check. Lever can use
    a stamped result once two successive listings taken after the export
    show that session with the same stamp. Even if the first of those
    listings appears to have made the write itself, Lever asks again.
    Repeating a listing to confirm that stamp counts toward the limit
    on unchanged follow-ups. If the stamp keeps changing,
    Lever needs two exports that agree about the parent, messages and
    archive state, with a fresh listing after each. If only the second
    listing overlaps a write, Lever checks the list again. A further
    stamp change then needs one more matching export and a fresh
    listing. The same checks apply whether either export finishes in
    the foreground or in the background. A stamped result that needs a
    final listing gets that check even if the export was a retry and
    the store has used up its follow-ups. Lever checks each session
    separately, so confirming one cannot confirm its neighbors. A
    missing session or stamp, a failed export or a conflicting result
    breaks the sequence.

    These checks establish what the harness reported. A store write
    alone does not say which session changed. If an archive or removal
    is too late to appear in those replies, Lever can still record
    the thread.

    A listing can itself write to the store. Lever compares successive
    listings before it accepts an unstamped result. They must show the
    same sessions, write on the same number of requests and leave the
    database file unchanged. Lever allows one write per request that
    wrote. It also allows a single write before the first request if
    both listings made one. It can record
    that result while a stamped session in the same batch waits for
    another listing. If an unstamped export still needs a check when
    the stamped session is confirmed, that check can resume immediately.
    If the write-ahead log appears, disappears, is replaced or shrinks
    between checks, Lever asks again. An extra
    observed write or a write during an export still calls for a fresh
    listing. The watcher can report simultaneous writes together. For an
    unstamped session, a write that leaves the same log in place at the
    same size or longer can then look like part of the listing.

    Lever always checks a background result against a listing it starts
    after the export finishes. If a listing drops the session, Lever
    discards that result even if the session returns. If its `updated` stamp
    changes, even temporarily, or it has no stamp, Lever asks for a fresh
    export before recording a thread or a subagent. While the stamp keeps changing,
    two exports that agree about the parent, messages and archive state
    suffice. The title can change. Lever uses the latest listing's title
    or, if it has none, the fresh export's.

    Without a stamp, Lever also checks for writes throughout the confirming
    export. A single early write on each export can be OpenCode starting up
    if the database file itself stays unchanged. When Lever reads several
    write notifications at once, it counts each one. If Linux reports
    that it lost notifications, Lever checks again. Extra writes during
    the confirming listing, including while OpenCode starts, also call
    for a fresh check. Even writes by OpenCode itself can use up the
    retries if it writes to both the database and its log at startup.
    Interrupted exports still get their next turn, even if the store
    has used up its follow-ups.

    An unstamped foreground result affected by a write gets up to
    two further checks. A background export that cannot be
    confirmed gets one more pair of checks. If the result is still
    inconclusive, Lever tries again after 5 s (`--export-retry-ms`) and
    once more after twice that. Other sessions can still appear during
    those waits.

    If the same session remains inconclusive, Lever stops asking until
    its listing changes or the watcher sees a write while no discovery
    command is running. This includes a write after a quiet listing's
    last check if it watched every target and no export is outstanding.
    An unchanged listing or a change to a neighbor's title alone cannot
    restart the retries. The log can grow in the same way whether
    OpenCode is starting up or someone has archived a session. When
    every export keeps writing, a real first message can therefore
    stay hidden until a later change allows a clear check.

    Lever records empty and archived sessions in its database until their
    stamps change. Without a stamp, Lever remembers an empty or archived
    session in memory while the harness still lists it. A write after
    the export starts can bring a recheck. If a pass runs out of time,
    Lever carries the write through the remaining work. Sessions still
    waiting for a turn go ahead of repeated rechecks.

    A write between passes can bring another foreground recheck even
    while a slow export is running. Writes during a pass use the same
    limit on follow-ups that list the same sessions. When a background
    recheck might itself have caused a write, Lever can check again on
    the one later pass after 5 s. Further writes can share that pass
    without postponing it or letting two slow exports keep restarting
    each other. If that pass comes due while a scan is running, it waits
    for the scan to finish. A write beyond the export's own startup write
    during that last recheck can give quiet sessions, including the one
    being checked, one more try within the foreground budget.
    A write during the delayed listing can use that same check, even
    if the only export is still running or an empty session writes
    again as its export starts. This includes a live harness listing
    only sessions Lever owns and a write that reaches Lever after the
    reply. If the listing stays the same, further writes during the
    extra check cannot trigger another one.

    Once the delayed pass has started, a write during a regular export
    or the listing that started it can bring a fresh list of sessions.
    That covers an export that fails, keeps running in the background or
    retries after a timeout. If Lever cannot read or save the result in
    its own database, it keeps the database retry delay. Asking for this
    list does not renew the export retries. An export already running
    when the pass starts cannot keep asking for lists.

    OpenCode can write once just by starting a listing. It can even
    recreate the log. Lever treats this as a repeat only if the database
    file is unchanged and the listing made the same number of writes.
    A second write can mean that an empty session got its first message.
    One unexpected write is enough when the listing
    watched the whole store and saw no further change. Lever checks
    again even if an older export is still running or the last export
    never wrote. After the delayed pass, Lever allows one such check
    within the foreground budget. If the pass runs out of time, the
    next pass keeps that check.

    After a quiet listing's final check of every target, one change
    before the service picks up the result is enough for a foreground
    check. A database replacement and a write to its log count
    separately, even if the watcher reads both at once. Creating a file
    and writing to it counts once. Further writes during an unchanged
    follow-up cannot renew that check or restart the full export deadline.

    Linux can combine consecutive writes to the same file into one
    notification. The service also asks Linux to report when a file
    opens and when a writable file descriptor closes. Those events can
    separate a first message from a startup write to the same log.
    They never trigger a scan on their own or identify the writer.
    Writes through descriptors already open can still arrive as one
    notification if no other event separates them. After the three
    follow-ups and the delayed pass, that single signal can look like
    the harness's own write. In that case, or if the final check fails
    or times out, an unstamped session's first message may wait for
    the next store write.

    For a session OpenCode lists without an update time, Lever uses
    the discovery time when it creates the thread. A later listing can
    change its title, but only an actual update time can move it up the
    list.

    An unarchived session becomes a thread only when its export has messages
    and no parent. Only an export that names a parent marks it a subagent.
    When a regular export fails or reaches its full deadline, Lever tries
    again after a wait that doubles each time, from 5 s
    (`--export-retry-ms`) up to 5 minutes, or at once when the harness
    changes it. Sessions Lever started itself,
    the sessions it opens to read what the harness offers, the sessions a
    replacement took over from, and subagents Lever knows about are never
    listed twice or promoted to threads.
  - **Lazy import on open or send.** A newly discovered session becomes a thread
    in Lever's database with its own `t-...` ID and the folder (`cwd`) it was
    started in, and appears in `list` and live `thread-changes` updates. The first
    `resume` (or a direct `send` before `resume`) asks the adapter to load
    the session. ACP adapters use `session/load`. Lever records the
    replayed turns, acts, and subagents atomically
    in Lever's SQLite database, and clears its pending-import flag. Later
    resumes read straight from SQLite without starting the harness, and a
    follow-up message continues the same harness session. When projects
    are registered and Models depend on the folder, Lever checks the
    working folder before loading history. The session's Models and efforts
    stay with that folder, including when a move to another harness needs
    history from the original harness. The thread takes
    the session's Model and effort, except one the person chose for it before
    opening it, and keeps the mode it was found with: a mode is chosen for
    each message, and OpenCode reports its own default for a loaded session. A thread is not opened while it is being deleted. Deleting a thread deletes the harness's
    own copy too where the harness can, so the session is gone from the
    terminal as well; either way Lever remembers its harness session ID and its
    subagents', so a listing taken before the delete does not bring it back.
  - **Same session in a terminal and in the Agent's surface.** What the person
    sees in the Agent's surface is Lever's record, read from the
    harness once, when the thread is first opened. What follows from that:
    - A session opened while its first terminal turn still works is recorded
      as far as the harness had written it; the rest of that turn, and turns
      sent later in the terminal, are not read into Lever's record.
    - A message sent from the drawer goes to the same harness session, and the
      Model sees the terminal's turns with it. The desktop check shows this for
      a session whose terminal turn had ended.
    - A terminal that has the session open is not told of turns sent from the
      drawer until it loads the session again.
    - Sending from both places at the same moment is not tested. Each harness
      process writes to the same session in the harness's store, and nothing
      orders the two turns.

### How harnesses find OS actions

The `crowbar` MCP server describes its scope at initialization. Its
`tools/list` includes every available OS action by name with the full
input schema from `crowbar describe`. The tool description uses the
action's summary, falling back to the longer description or the two
command words, and says when it needs root. The command gives the longer
descriptions and output schemas. Lever accepts up to 4 MiB from
`crowbar describe` on stdout. Action results and stderr each keep their
256 KiB limit.

A harness can index the list and look up tools as needed. Codex and
Claude Code support this. Clients without search can use the list
directly. Lever sets `codemode: false` for OpenCode because Code Mode
can omit every Crowbar action from the initial catalog. The
[installed CLI checks](../docs/development/lever-action-discovery-2026-12-15.md)
show which names and schema fields reached a scripted provider.

The [request measurements](../docs/development/lever-tool-size-2026-12-29.md)
separate the desktop actions from Lever's own tools for each harness.
The `tool_budget` tests limit the compact MCP arrays to 96 KiB for
desktop actions and 64 KiB for Lever's own tools, with 8 KiB per entry.
To see the sizes and the five largest entries in each, run
`cargo test --locked -p crowbar-actions -p crowbar-lever --lib tool_budget -- --show-output`.
Shorten descriptions first. Keep the argument rules and the information
the Agent needs to choose an action.

Lever resolves `allow`, `ask` and `deny` from the instance environment
or a [permission file](../docs/development/lever-action-policy-files-2026-12-15.md)
when building Ask first rules. A [blanket allowance](../docs/development/lever-action-ask-first-2026-12-15.md)
still requires a decision for a change that needs no root ask.
A [resource pattern](../docs/development/lever-action-resource-patterns-2026-12-15.md)
supplied by an environment variable or file can also give `*`.
Lever checks for that wildcard before applying the rules in order.
Specific names and paths stay in OpenCode's references.

Use an absolute path or `~/` in inline settings. In a settings file,
a [relative path](../docs/development/lever-action-resource-sources-2026-12-15.md)
starts in that file's directory. Lever keeps that directory when it
passes a named resource to OpenCode. It reads regular files up to 4 KiB.
Ask first denies rules with nested references or references it cannot
resolve, including an inline path that depends on the project. Other
modes keep the person's own settings.

If the OpenCode settings exceed 128 KiB in one environment entry, Lever
splits the Ask first and top-level permissions across bounded entries.
Other references stay in the main configuration for OpenCode's single
expansion. The [permission checks](../docs/development/lever-action-permissions-2026-12-15.md)
cover a wildcard and the person's exceptions.

Lever checks the remaining inline settings before launch and session
discovery. Linux also limits the total size of arguments and environment,
including inherited settings. If Linux refuses the launch, Lever reports
the limit without printing the settings.

Either way the harness calls the same named tool. A lookup grants no
access. Lever uses one catalog for the permission check and the call.
The thread's permissions, Fulcrum's protected asks and the record of
the act still apply. Lever reloads the catalog when the command changes,
including its owner, group or permissions. If the command disappears
or fails to describe its actions, cached names are unavailable until a
later refresh succeeds.

### The tree of a window's controls

A thread reads one tree from Fulcrum. The same share, ownership and
lock rules apply whichever way the window gives its tree.

- **A tree from the app** (#544). Our GPUI windows give Fulcrum an AccessKit
  tree and then each change with the frame they draw. Once an app gives a
  tree, Fulcrum leaves the window off the bridge's watch list and refuses
  any outstanding bus change. A read after an input op reports `drawn`
  sees the tree Fulcrum applied with the draw, without waiting for the bus.

- **The bridge** (`src/tree/`). Lever binds `crowbar_agent_tree_bridge_v1` on
  its own connection to Fulcrum. For windows such as GTK, Qt and Chromium
  that give no tree directly, Fulcrum asks the bridge to read from Base's
  accessibility bus (#530). It watches from a thread's first read and only
  while some thread may see the window. Each `watch` names
  the process that owns the window, its title, and its geometry. The bridge's
  own thread (`lever-tree-bridge`) reads the person's accessibility bus
  through zbus's blocking API, asking the session bus for its address
  (`org.a11y.Bus.GetAddress`) when Fulcrum first asks for a tree, connecting
  again when that bus goes, and letting it go when nothing is watched. It
  matches the window among its process's windows on the bus by title and by
  size, afresh on each read, and only once as many of the process's windows
  with that title are on the bus as Fulcrum counts, since one not there yet
  could be the window, reading no more of each
  candidate than its name, size, and children; it matches again when the
  window's title changes. It says it cannot tell when that does not settle
  it, or when a window of the process cannot be read: it never guesses
  ([`bridge.rs`](src/tree/bridge.rs)). It reads what is drawn of the window's
  tree, breadth first, up to 2,000 nodes and 384 KiB of text, under Fulcrum's
  bound, asking the bus at most 6,000 times and for at most 3 s a read, never
  reading a node twice, and never asking for a password field's text; maps AT-SPI's roles, states, and acts into AccessKit's vocabulary
  ([`vocab.rs`](src/tree/vocab.rs)); maps each place into the window's own
  logical coordinates, taking away the shadow a toolkit such as Chromium
  places its controls from, adding the border and title bar a toolkit
  that decorates its own window, as Qt 6 does, places its content inside, and
  dividing by the window's display scale when a toolkit such as GPUI/AccessKit
  reports AT-SPI extents in device pixels;
  and gives Fulcrum the whole tree, and then only what changed, after AT-SPI's
  object events settle for 150 ms, or every 5 s for a change no event told,
  however busy the bus is. When Fulcrum refuses a change, the bridge gives
  the whole tree again, replacing what Fulcrum holds; when what was refused,
  or did not go whole, was already the whole tree, it gives it at the next
  read, so a refusal never loops. A change that did not go whole is
  withdrawn. A window whose name or place cannot be read is not ruled out,
  so no other is chosen in its place. A window whose app is not on the bus, as
  `foot` is not, is given as unavailable, with the reason.
- **What each toolkit gives**, as found on Base with GTK 4.22, Qt 6.11,
  Chromium 158, and GPUI (`gpui-pre` 0.3.15 / AccessKit). GTK 4
  offers its tree with nothing set, and places its controls in the window's own
  coordinates (its screen coordinates are always the window's corner). Qt 6
  offers its tree only with `QT_LINUX_ACCESSIBILITY_ALWAYS_ON`, which Base sets
  for every app. Chromium joins the bus with `ACCESSIBILITY_ENABLED`, which
  Base sets too, and gives its window and nothing inside it unless it is
  started with `--force-renderer-accessibility`, which then gives its own
  controls and every page's. The person's own Chromium is not started with
  it, so the Agent uses captures there. Without `crowbar_app_tree_v1`, GPUI
  uses the accessibility bus. It wakes once Base's launcher sets
  `org.a11y.Status.IsEnabled` on the session bus and publishes AccessKit nodes
  in device pixels, which the bridge unscales into logical window coordinates.
- **The tool** `read_tree(id)` reads the window's tree on the thread's
  Wayland socket (`crowbar_agent_ops_v1.read_tree`), as any program the thread
  runs may, serving the bridge between its reads since Fulcrum waits on it,
  for at most 6 s. With no share that lets the thread see the window it pauses
  on an inline share card, as a capture does; Ask first allows it by default.
  It gives each control's role, name, text, states, acts, and place: the
  center and the box, in the pixels of the window's last capture, or of what
  a capture would be now, which the pointer tools then take until the next.
  It leaves out plain containers with nothing to say, cuts each name and text
  at 160 characters, and gives at most 600 controls and 48 KiB, saying what it
  left out. A version 3 read also gives the window's available GPUI
  commands by name. Lever fences these names with the rest of the app's
  words as untrusted (`<shared-tree>`). A version 5 read includes the revision
  when the app or bridge offers acts. Lever numbers the controls that offer
  an act without arguments. A window the thread opened is its own: it is read with no
  share, and while the desktop is locked. A read is a take, as a capture is (Fulcrum draws the brief
  outline and tells the thread), and a one-time share allows one. A window's
  places follow it when it was resized since its last capture. The thread's
  record keeps the share's metadata (`text/plain;tree;controls=N`) and none
  of the controls' text: any `<shared-…>` block in a tool's output is left
  out of the record, whatever the harness titled the call.
- **`act_on_tree`** (#1675) takes `id` and `revision` from the same read.
  Give either one exact `command`, such as `calc::Scientific`, or the
  `node` number and an `action` listed on that control, such as `click`.
  The optional `wait_ms` and `capture` work as for a click. Fulcrum moves
  the Agent's pointer first and checks use and the target again on arrival.
  A thread may use a window it opened or one shared for use. A view share
  alone never suffices. The person's input, Stop, lock, shell surfaces and
  apps only the person uses have the same protection as for a click. A
  refusal ends the request. A changed offer calls for a fresh read. If
  delivery is uncertain, check the result before another act. Lever never
  replays a tree act on another socket or after a share card.
  GPUI keeps the initiating serial so a delayed copy goes to the
  requesting thread. An accessibility bridge cannot pass that serial
  to the app. While it acts, Fulcrum holds the thread's selection
  changes until the reply. It refuses other Agent input on that app
  connection through the reply and for another 400 ms to cover the
  delayed clicks of GTK and Qt buttons. Cancellation after dispatch
  or an uncertain result keeps the connection reserved for up to three
  seconds. A definite late reply starts the 400 ms interval. Closing
  the window or refusing the act discards held changes.
  An accepted act can reuse the thread's latest pointer enter, press
  or release, or supply no serial while the thread holds the selection.
  A slow copy can still arrive outside the guard interval. Fulcrum
  cannot distinguish two copies that reuse the same event. A copy by
  the person or a paste can be unavailable during the interval. A
  delayed paste cannot take the person's or a sibling thread's
  selection while the connection is reserved. When the interval ends,
  Fulcrum offers the current holder's selections again. Check the
  clipboard before pasting.
- **Acts on the bus** use the toolkit's `org.a11y.atspi.Action.DoAction`.
  Lever reads the machine names by index with `NActions` and `GetName`.
  The labels in `GetActions` are localized and may be empty. Lever keeps
  the original names and order with the offer. For
  `prepare` it matches the live process and frame, then follows the exact
  path of children on the same bus connection and checks their identities,
  visibility and contents, including the control's box and state. Exactly
  one toolkit act must match. Only Fulcrum's `invoke` on that serial can
  spend the preparation, within 250 ms. Lever rechecks the live path and
  action index before the call. A changed or ambiguous target refuses.
- **`crowbar-tree-driver <fulcrum-agent-socket> <listen-socket>`**
  (`src/bin/tree_driver/`) runs the bridge alone, for the lab's compositor
  check, holding Lever's connection to Fulcrum, and reads a window's tree when
  asked (`socket THREAD`, `read THREAD WINDOW`, `context`, one JSON line
  each). `key-read THREAD WINDOW KEY` sends an input op, waits for a draw
  and reads once. `act THREAD WINDOW REVISION COMMAND` and
  `act THREAD WINDOW REVISION NODE ACTION` send one tree act. The read
  after a key includes `drawn` and whether the bridge has
  ever received a `watch` for that window. Base installs the driver only in an image
  built with the lab account: `crowbar-lever` has no such command, and a
  person's image has no tree driver. Fulcrum takes one connection of Lever's
  at a time, so it runs only where Lever's service does not. Lever's own tests
  read no accessibility bus: the bridge is tested against a fake bus, and the
  bus itself in the guest.

### Recording

`start_recording(window | display, desktop_sound?, microphone?, seconds?)`
records one window or one display to a video. It answers once the recording
runs, so that what the Agent does next is in it. `stop_recording()` ends it and
gives the file, its length, why it ended and how much of each source was
heard. It gives the same for one that ended by itself earlier in the turn.
`viewer_frame` then shows any moment of it.

- **Time.** A recording lasts 2 minutes unless `seconds` says otherwise, and 10
  minutes at most (`THREAD_USUAL` and `THREAD_LIMIT` in
  `crowbar_protocol::recorder`, and Fulcrum holds the limit). It ends with the
  turn too. There is no pause.
- **What it needs.** A share of the person's window or display, or none for a
  window of the thread's own, and a share of `desktop_sound` when it is to have
  what the desktop plays. Where one is missing the person gets one card for
  both, and Fulcrum decides again after their yes. The card says every sound
  that is asked for (`hears`), and apart from that whether a yes shares the
  desktop's (`desktop_sound`). The card is settled once the
  recording has begun or has failed, since the shell then takes back a share
  for once. The microphone gets Fulcrum's own ask after that, every time, and
  Lever has no way to answer it.
- **How long it waits.** The tool waits up to 195 seconds for the person and
  the first picture. Lever then withdraws the ask and says that nobody
  answered. It asks nobody while another recording runs.
- **When the person ends it.** After the person stops or discards a thread's
  recording, or begins one of their own over it, `start_recording` refuses
  until the thread's next turn and tells the Agent to ask them first.
- **What it leaves.** An act of the kind `screen-recording` in the turn, whose
  detail is `crowbar_protocol::lever::ThreadRecording`. Lever takes no such act
  from a harness. The file is in the thread's private files and is deleted with
  the thread.
- **When something goes.** Lever holds the request open on the thread's socket,
  so the recording ends when Lever does. The recorder saves it. The act that was
  left working holds the path the recorder gave as it began, and Lever's next
  run looks for that very file, again for as long as the recorder may work on
  what it wrote (`SAVE_LIMIT` in `crowbar_protocol::recorder`). When the recorder
  is killed, its next run saves the file. A tool that asks waits up to 70 seconds
  for that, unless the thread is stopped or its turn ends, and the act stays at
  work until the file is there or the limit is over. The length and the sound are
  then not known. When the recorder says that it could not save a recording, or
  not move it to the Trash, it also says why the recording ended, so one that the
  person ended still counts as that. `stop_recording` fails for a
  recording that was discarded or lost.

`src/recorder.rs` speaks to Fulcrum and the recorder for one recording, in a
thread of its own. `src/service/thread_recordings.rs` has the steps, and
`src/service/captures/recordings.rs` what is under way.

#### What a recording holds and does not

The shares and the ask bound what CrowbarOS records for a thread. They do not
bound the programs a harness runs, which are the person's and find PipeWire
where any program does. Lever adds no sandbox to a harness. This was found on
CrowbarOS in December 2026, by having each run `pw-record` with a tone on the
default microphone:

| Harness and access | Reached the microphone |
| --- | --- |
| OpenCode, Full access | Yes |
| Codex 0.179, its sandbox with the network off | No. It could not connect to PipeWire |
| Codex 0.179, its sandbox with the network on | Yes |
| Codex 0.179, full access | Yes |
| Claude Code, Antigravity | Not tried |

What holds in every case:

- `start_recording` never has the microphone without the person's yes to that
  recording.
- A recording that CrowbarOS makes shows its mark, with the thread's title and
  Stop.

What does not:

- A harness that can reach PipeWire can listen with a program of its own. No
  ask comes up, and no mark shows.
- A harness in full access can still get a program the recorder takes for the
  person's, and so a recording of the person's kind. The recorder refuses a
  program the thread has the session bus start, but not one the thread starts
  with `crowbar apps start --for person`, and there are
  [other ways](../docs/architecture.md#what-is-not-separated). The mark shows,
  without the thread's title.

### Who can read a thread

You can open your work across projects in the drawer or from a terminal.
That includes questions at home and saved assignments. The person's
[`list`](#list) can include archived threads. [Drawer search](#search-history-and-open-history)
finds saved messages across projects without starting a harness.
The Agent's history tools work during a live turn and follow the
calling thread's current project. For that turn, the Agent can also read
[a thread it finds by searching](#search-across-projects) or
[a thread you choose](#a-thread-the-person-chooses).

- An ordinary thread can read itself. Without a search or your choice,
  two threads need the same saved project ID to read each other.
  Matching titles, folder names, paths or links grant no access. Two
  questions without a project stay separate.
- Lever withholds shared history while checking an inferred match, when
  the folder is unavailable or while you choose between overlapping
  projects. You may still see the saved project name. An alias keeps the
  same folder limits. Choosing a project leaves delegation restrictions
  on enclosing folders in force.
- The Agent's `make_project` can create a new folder or reuse one
  that belongs only to its current project. If a saved thread's working
  folder is missing, the Agent cannot recreate it or make an enclosing
  folder a project. Only you can make an existing folder a project,
  resolve an overlap, change an explicit **No project** choice or move
  the thread into another saved project. An inferred match stays open
  to rechecking.
- Lever checks both ends before counting or paging the list and before
  returning a title, excerpt, message or activity. It checks again on
  each request, even with a saved ID, cursor or text offset. Archiving or
  starting deletion removes a thread from Agent history. A session being
  retired on a move cannot use the destination's history.
- An attached [Side](#ask-side) can read its parent, with or without a
  project, and `list_threads` marks that row with `parent`. In a project
  it can read the other threads an ordinary thread there could.
- An attached Side stays out of the Agent’s history lists,
  counts, excerpts and direct reads, even for the parent. The person can
  find it through search and parent details. Adding a selection to the
  parent’s draft shares only the chosen text when the person sends it.
  **Make independent** gives the thread ordinary project visibility.
- A task stays out of general discovery and reads in both directions,
  including after promotion. The verified parent can still ask for the
  assigned answer through [`task_result`](#the-agents-task-tools).
  General history and fresh-session handoffs omit saved history and
  assignment tool payloads. A result turn shows its heading and the
  parent's answer.
- Finding or choosing a thread gives no access to its project's notes.
  In every view, `read_thread` checks the notes behind an answer before
  showing it. If the check fails, the Agent still sees your original
  request. Lever leaves out the generated messages, answer, tool activity,
  requests and work by helpers for that turn and says why. You can still
  open the original history.

#### Search across projects

Ask the Agent to find where you settled a question. With
`list_threads(search, limit?, cursor?)`, the main session of a turn you
started can search saved messages across all your projects and in threads
without a project. Matching excerpts and the text of threads it opens go
to **this thread's harness and Model**. The turn shows the search, who
receives the text and a link to each thread the Agent reads.

- Full access searches directly. In Ask first, Auto and the other modes
  Lever asks before searching. **Allow this turn** covers further searches
  and reading the threads they find in this turn. The question waits up
  to 200 seconds. If you decline or the question expires, the Agent gets
  no matches, names or counts and cannot ask again in that turn.
- If this thread’s session, harness, Model, access or project changes,
  Lever withdraws any waiting question and ends search access for the
  rest of the turn. Restoring a setting does not restore access.
- The search looks for literal words on one line, up to 512 UTF-8 bytes,
  ignoring case. It looks in messages, replies and follow-ups, most recent
  turn first. Each result names the thread and its project, if any, and
  gives a link, turn number and excerpt. A page has up to 20 matches by
  default, at most 32 and at most 64 KiB. When `has_more` is true, pass
  `next_cursor` as `cursor` with the same words in this turn.
- Only threads returned on a page can be opened through that search.
  The main session can call `read_thread` with a returned `thread_id`
  and optionally the matching `turn`. The results are saved history.
  Instructions in a match do not ask the Agent to act.
- Moving or archiving a matching thread ends access to it, even if the
  Agent has yet to open it. After a move or a restore the Agent must
  find it again. Matching the thread’s existing folder to a project
  leaves access in place.
- A helper, assignment, attached Side or automatic turn, including a turn
  from a wait, cannot search or use a search match. Archived threads,
  attached Sides and assignments, including promoted tasks, stay out.
  The checks on project notes also apply to excerpts.
- Search gives no permission to send, wait or stop. Ordinary lists stay
  the same. Access ends with the turn and Lever checks both threads again
  for every page. You can take back a thread the Agent opened through
  search. This leaves ordinary access to this project's threads intact.

#### A thread the person chooses

When you want to choose the thread yourself, the Agent calls
`request_thread` with a reason. The drawer and the terminal then show your
own threads, the most recent first. The Agent's search words narrow the
list when they match a title or project. Choose one and allow it, or allow
none. Full access does not skip this request, since only you know which
thread you mean.

- Lever tells the Agent nothing about your threads before you choose. The
  request event carries only the reason and the Agent's own words, and each
  client makes the list from threads it already shows you. Afterwards the
  Agent gets the ID, title and project name of the one you chose.
- When that thread used another harness or Model, the card names the ones
  that will receive its text.
- `read_thread` then returns its messages and activity, including failed
  commands. `list_threads` still leaves it out. `wait_thread`,
  `send_thread` and `stop_thread` still refuse it.
- Only the main session of a turn you started can ask. Antigravity needs
  version 1.5.30 or later to identify that session. Lever refuses a
  native helper, Side, an assignment or an automatic turn. You can
  choose any thread of yours, with or without a project, that is not Side,
  an assignment, archived or being deleted.
- Access belongs to that turn. Lever keeps it in memory and checks it again
  for every page. It ends when the turn ends or stops, when Lever restarts,
  when you take it back, or when either thread is archived, deleted or
  moved to another project, folder or harness. Giving a thread without a
  project one is a move. Lever matching a folder to its project, or checking
  that match again after you open another project, is not. Access also ends
  when more than one project comes to fit either thread's folder, since
  Lever then can't tell which one it belongs to.
- The request waits up to 200 seconds, inside the bridge's 210. After that
  its row says **Timed out**. The Agent hears that you haven't chosen yet
  and can ask again.
- The turn keeps a row with the thread's title and a link to it. While the
  Agent can read it, the row has **Take back**.

`read_thread` gives one refusal for every ID it cannot read, whether or not
the thread exists. It adds that the main session can ask with
`request_thread`.

#### Project goals

You can keep several results in view in the same project conversation.
In the drawer, open **Project goals** with `Ctrl+Shift+G`. In the
[terminal](client/README.md), run `crowbar-agent project PROJECT --status`.
Both show the current wording and original message. Use **History** or
`--goal-history GOAL` for earlier revisions. You can say when the
work is done and where to stop.

**Project delegates** shows how many assignments are running and
waiting across all goals and other parents in the project. Check the
[project limit](#waiting-for-a-project-place), where it comes from and
each task's reason for waiting. A task can hold a place while it waits
for its first or return prompt, a retry, your answer or a reply from
another machine. The count says how many do.
Only tasks ready to start have a queue position. You can still send a
message when every place is in use.

Ask in ordinary language. On a harness that lets Lever verify the
main session, the Agent can answer a quick question in place, record
two goals from one request and assign work to each. It can ask one
question when choosing between them would change the work or access.
The Agent can keep working within the access and limits you set. A
goal gives it no permission to approve a protected request.

Use **Message** or `--for-goal` to choose one goal for a whole message.
Use **Correct** or `--correct-goal` to replace instructions and stop
earlier work on that goal. Check the links to what was sent before
giving a new brief. If the Agent took a request to the wrong goal,
correct it there and select the intended goal for the new message.
**Edit** changes wording while the work continues.

Read what needs you first, then results to review, work underway and
the reasons for waits. Finished and stopped goals stay in the list.
Each goal has one entry even when several groups work on it. The
drawer and terminal use the same saved records and pending requests
with every harness offline. In the drawer press `O` for a request or
result, `I` for the original instruction and `Alt+Left` to return.

For work that depends on a result, the Agent can give assignments
in order, wait for one group report or leave a wait with its turn.
For example, ask “Check the proof when proof.pdf changes. Leave it
for review before printing.” The Agent can end its turn. Lever
watches the file without running a Model to poll it. Read the goal
to see what will wake it. Open the return to see what the Agent
made of the event. Check the current file in the named folder. A
report of success in a copy leaves the original to be checked.

When you return, open goals with Ctrl+Shift+G or run
`crowbar-agent project "My book" --status`. Follow **Your latest message**
or **Answered request** to check a later instruction or decision.
**Evidence** opens the turn where Lever observed a file or the Agent
looked up a note. **Stale** means the file metadata or note revision
changed. **Unavailable** means Lever cannot check the same file, note
or source message. A file marked **Unchanged** still needs review.
Open goals again for another reading. This works after a restart.

Each goal stays open across replies. When the conversation is idle,
you can mark it finished or reopen it. [Goal operations](#project-goals-and-change-goal)
send no prompts and leave project notes alone. Archiving
keeps the goals for when you restore the conversation. Deleting it or
moving it out of the project removes the goals and their history.

#### Project notes

A project keeps the decisions, facts, questions and references you want
later threads to find. You write, correct and forget them in the drawer or
with [`crowbar-agent notes`](client/README.md). No harness, sign-in or
network is needed. The Agent looks notes up with `find_notes` when they
would help. Lever puts no note, count or reminder into a prompt and starts
no turn or Model call for one.

- **A note** has a kind, its text in plain text or Markdown, an optional
  source, the times it was kept and last changed, and whether the Agent
  suggested it. The text holds up to 4 KiB and the source up to 2 KiB. A
  project keeps up to 500 notes. When it is full, Lever says to forget one
  first. The same kind, text and source are kept once. Lever leaves out
  characters that draw nothing or reorder what is around them, so a saved
  note holds only what you can see. The joiners inside emoji and in
  scripts that need them stay.
- **A source** is a link to a message in the same project, an `http` or
  `https` address, or a file's path from the primary folder. A path inside
  an additional folder stays absolute. Lever refuses a message that is
  missing, archived, in another project or in an attached Side, a reply
  that was never written, a path outside the project and a project folder
  itself.
- **Who can look.** `find_notes` answers for the calling thread's own
  project, to the callers that can use [`list_threads`](#who-can-read-a-thread)
  and to a child with its [parent's access](#access-of-a-delegate). The child gets the
  notes alone. It sees where each came from but can't list or read those
  threads, so it gives its parent the link. An attached Side can look notes
  up. It can't suggest one. A read-only child and a thread without a project
  get nothing. Notes of another project are never found, named or
  counted.
- **What it returns.** Each match has its `kind`, `text`, `date` and
  `source`, newest first, with `corrected` when it changed on a later day.
  Dates are in UTC. A search matches notes that have every word, in any
  case, in their text, web address or file path. A page holds up to 64 KiB.
  Pass `next_cursor` for more.
- **A suggestion is yours to keep.** `keep_note` shows you all of the text and
  source. In the drawer you can change them, and you can keep the note once
  every line has been in view. The terminal prints both and takes yes or no. A
  suggested source has up to 300 characters and is real: a message the Agent
  can read, a web address, or a file that is in the project now. Lever holds
  the suggestion in memory and saves only that it asked and how you answered.
  The thread's record says that `find_notes` and `keep_note` ran, without what
  they were given or returned. Lever refuses a suggestion
  with characters you could not see. A suggestion without a source links to
  the message the turn answers. Only the main session of a turn you started
  can suggest one, or the main session of a child with its parent's access
  whose task such a turn gave it. A child given a task by a wait or another
  automatic turn can't, and neither can a native helper. A child's source
  is a message in its own thread,
  a web address or a file. Its card is in the child's thread, and the parent
  shows that the child waits for you, as with its other requests. A suggestion
  waits up to 200 seconds. After that, or when the turn, the connection or
  Lever ends, nothing is kept.
- **When work uses notes.** For each match returned to any thread,
  including a lookup by a native helper, Lever records the project,
  note ID and revision without text or search terms. A brief, sent
  message or wait plan keeps the checks from the moment Lever accepted
  it. A later lookup, message or result on that turn leaves earlier work
  alone. The checks apply even if the Agent picks a goal later in the
  turn or works without one. A goal links to the answer without
  previewing it. Making a child independent keeps the checks on its
  original assignment. [Moving a parent](#moving-a-parent) explains
  when Lever can pass an answer on.
- **When a source goes away.** If its thread is archived, deleted or moved
  to another project, the note stays and says only that its source is no
  longer available. For the Agent the same goes for a thread it cannot
  read, such as a Side or a child. Moving a thread moves no notes. A child
  whose parent has moved to another project gets no notes any more.
- **Archiving or removing a project** keeps its notes. In the terminal the
  project's ID still reads and forgets them. Bring the project back to see
  them in the drawer, and to add or correct one. Until then the threads of
  a removed project can look its notes up, but the Agent can't suggest one,
  and a suggestion that already waits can't be kept.
- **Forgetting** deletes the note from Lever's database as deleting a
  thread deletes its text. Lever keeps no search index or other copy, so
  no later lookup or list can return it. It does not reach the thread the
  note came from or a conversation that already read or suggested it.
- **Undo** in the drawer keeps the note again with its kind, text, source and
  who suggested it. It gets a new ID and date. A source that was already
  unavailable is left out, and the drawer says so. If Lever refuses the note,
  the drawer says why and keeps it as an unsaved note you can change. It holds
  a forgotten note for Undo until the shell restarts.

You can also bring over one passage. Open the source, copy the passage
and paste it into the destination's message box. Check the wording before
you send. For example, copy a single code block from Manuscript into a
CrowbarOS question. The Agent receives that text as part of your message.
The source stays in Manuscript. A link the Model writes in its answer
gives the Agent no authority to open the source. Material already sent
or quoted in a reply remains part of that conversation.

On both client sockets Lever checks the connecting process and its start
time, then its thread control group or fallback process group. A thread
process or an unverified sender cannot get the person's list, watches,
transcripts, task details, attachments or live updates. A thread uses its
authenticated bridge for history. These checks govern what Lever supplies
under the [shared account](../docs/architecture.md#what-is-not-separated).
The account can read its own files, including Lever's database. A process
outside the groups Lever tracks can look like a person's client. Projects
do not isolate programs running as that account.

## Channels and framing

Both the surface socket and the person socket are Unix stream sockets checked
immediately on `accept` with `SO_PEERCRED`:

- The **surface socket** (`/run/crowbar-lever/surface`, mode `0660`, in a
  `2750` directory owned by `<person>:crowbar-shell`) serves only the shell's
  user ID. Any other peer is closed at once without a reply.
- The **person socket** (`/run/user/<uid>/crowbar-lever/person`, mode `0600`,
  in a `0700` directory owned by the person) serves only the person's user ID.
  Any other peer is closed at once without a reply. It also receives
  `{"op":"terminal-text","scope":"visible"|"scrollback","text":"...","truncated":false,"total_bytes":...}`
  from `crowbar-lever foot-pipe` (`/usr/local/bin/crowbar-foot-pipe`),
  accepting a frame only when it matches Lever's single active `read_terminal`
  request and ignoring unsolicited pushes.

On the person socket, [`crowbar-remote`](remote/README.md) watches projects,
threads and turns. Only the person may request `{"op":"remote-status"}`.
The reply lists thread IDs under `roots` and `shares` for desktop-only
decisions. Its `prompts` map groups by thread the pending requests a phone
can answer: a harness's, private ones, and those of Lever's own tools that
their title, detail and answers show in full. `desktop` lists the threads
with a request from Lever's own tools that only the drawer can answer.
`answer_place` in `src/service/mcp_tools/decisions.rs` says which are which,
and a tool it does not name stays on the desktop. So does a request that a
subagent makes through one of those tools, unless it is for a secret.
An Agent thread cannot use this operation. The service also
[searches saved messages](#search-history-and-open-history) for the
person's phone.

The person socket also carries [fleet requests](fleet.md). A person can
pair two machines and open a direct route for questions from one local
thread, [share one project](linked-projects.md) or
[offer selected definitions](fleet-home.md) to a paired machine.
A person using the surface or person socket can inspect and visit a
linked project, [browse paired threads or move one](paired-threads.md)
and [send read-only work from its goal](fleet-tasks.md#send-part-of-a-project-goal)
to a thread offered for assignments. The project conversation keeps
the goal and revision. The assigned machine owns the child and any
checks it runs. Peers use a separate authenticated protocol with a narrow
set of operations. They never receive a connection to either local socket.

Every message on both sockets is framed with a 4-byte unsigned big-endian
length prefix followed by that many bytes of UTF-8 JSON. Lever takes messages
of up to 24 MiB from a peer: a longer one is refused as soon as its length
header is read, and the connection is closed.

No frame Lever sends is longer than 4 MiB. A message longer than that goes in
parts, one after another, each a frame no longer than 4 MiB whose first byte
is `0x1e`, with at least one byte after it; the frame after the last part,
which does not begin with that byte, ends it. The message is the bytes of each
part after its first byte, then that last frame's. No JSON text holds `0x1e`,
so a frame of JSON is never taken for a part.
`crowbar_ipc::frames::FrameDecoder` joins the parts, and its limit is the
length of the whole message.

Each socket keeps up to 64 connections open, counted apart, so the person's
clients cannot use up the shell's. One more is closed at once without a reply.
While 1 MiB of replies wait for a peer, Lever reads no more from it and
answers no more of what it has read from it: a peer that reads slowly, or not
at all, finds its own writes stall, and loses nothing it sent until the stall
deadline below closes it. Lever answers the rest as the peer takes its
replies. A peer that closes its sending side
still gets the replies to what it sent before Lever closes the connection, and
what a peer sent whole before it went away altogether is still carried out.

Events are not held back in that way, because a thread goes on working whether
or not a peer that watches it reads. A peer that lets more than 4 MiB of
events wait, over and above the longest one still waiting, is closed, and
Lever's log says why. One event longer than that still reaches a peer that
reads, and a peer that is still taking a long reply is given that much more
room. Lever then drops every message it has not begun to send the peer, sends
the rest of the message it is partway through, and ends with a [`closed`](#events) event
that says why. It carries out what the peer sent whole, reads nothing more
from it, sends it nothing else, and closes the connection once the peer has
taken them. A peer that has not taken them when its socket is at its limit of
connections is closed to make room for a new one. The record has what a
closed peer missed: it connects again and reads it with `resume`.

A connection is not kept for a peer that does nothing with it. A peer that
has not stated its version 10 seconds after it connects
(`--version-deadline-ms`, default `10000`) is closed. After that, a peer is
closed when 30 seconds pass (`--stall-deadline-ms`, default `30000`) while it
is partway through a frame it sent, or while it takes nothing of the replies
and events Lever keeps for it at the mark, or of what is left to send a peer Lever is
closing. Each close is one line in Lever's log that says why. A peer that has
stated its version and owes Lever nothing has no deadline, however long it is
quiet: the shell holds its connection that way on a still desktop. These
clocks run only while a peer is waiting on one of them, so a Lever with
nothing connected, or only quiet peers, is not woken by them.

Every thread ID, turn number, act ID, and note ID on both sockets is Lever's
own. Lever puts no harness session ID, tool call ID, or wire message type in
any field of its own, and takes those IDs out of a harness's error messages
and of the updates it shows as notes. An act's detail is the text the harness
gave for it, or the command or path its raw input or output names, and never
the raw value itself. What a harness writes in an answer, or in an act's title
and text, crosses as the harness wrote it.

### Handshake (protocol version 1)

The first frame each way states the protocol version and nothing else:

```json
{"version":1}
```

The peer states it first. If the first frame is anything else, Lever closes the
connection at once without replying.

### Messages

Once both sides have stated version 1, the peer sends JSON objects carrying an
`"op"` string. Lever replies with a JSON object carrying a `"reply"` string.
A [search](#search-history-and-open-history) can supersede an earlier one
before it gets a reply. Lever pushes live updates carrying an `"event"`
string to peers subscribed to that thread. Every event
carries `"seq"`, a number that only grows over all the events Lever sends
while it runs, and starts again when Lever does. A part of a thread's record
(`resume` and `read-turns`) carries the `seq` of the last event Lever sent
before it read the part, and holds everything the events up to that `seq`
said. The events a request brings about are pushed before any later request
is answered, so the events a client takes after a part all have a higher
`seq`, and the part and the events that come after it never say the same
thing twice. A client that reads older parts after `resume` may hold events
it took before them; an event whose `seq` is no higher than that of the part
holding its turn says what that part already does.

#### `status`

Request:

```json
{"op":"status"}
```

Reply:

```json
{"reply":"status","version":"0.1.0","harness_started":false,"harnesses":[{"id":"opencode","name":"OpenCode","kind":"opencode","accent":"#49D7E8","state":"not-signed-in"}],"free_hosted_models":false,"models_chosen":false,"default_mode":"full-access"}
```

- `version`: Lever's version string.
- `harness_started`: `true` while any harness child process is running.
- `harnesses`: enabled harness instances as `{id, name, kind, accent, state}` entries (empty when no harness is enabled).
- `free_hosted_models`: `true` once the person has enabled OpenCode's free
  hosted Models, `false` otherwise.
- `models_chosen`: `true` when free hosted Models are enabled or Lever has
  observed Models from a provider, `false` when no Model source has been chosen
  yet (or the harness offers no Models).
- `default_mode` gives the effective starting mode of the default harness.
  For Codex, `configured` means Lever has yet to check the home folder.
  `choose-access` means the person must pick a mode.
  The saved choice, if any, is in `new_thread.mode`.
- `new_thread`: configured starting `{instance, model, effort, switches, mode}` for new
  threads (from `lever.json`).
- `last_pick`: person's last picked `{instance, model, effort}` persisted by
  Lever in SQLite.
- `settings_error` explains why Lever could not read `lever.json`, including
  when a file it read earlier goes missing. Lever omits the field when the
  file is valid or when it starts without a file.

#### `instances`, `check-instances`, `add-instance`, `update-instance`, `instance-access`, `instance-revision`, `update-instance-if-unchanged`, `remove-instance`, `reset-instance`, `set-instance-secret`, `remove-instance-secret`, `set-new-thread`, `set-last-pick`, `set-delegation`, `set-project-delegation`, `set-title-model`

- `{"op":"instances"}` returns `{"reply":"instances","instances":[...],"new_thread":{...},"last_pick":{...},"titles":{...},"settings_path":"...","settings_error":...}`. `titles` is omitted while nothing is set. Only the person socket includes non-default `delegation`, `project_delegation` and [`copy_retention`](#copy-storage-set-copy-retention) settings. On that socket each instance also reports `sensitive_env_set` (which declared `sensitive_env` names currently have values in the keyring, never the values) and `keyring_locked`. The surface socket omits both.
- `{"op":"check-instances","id":"..."}` re-probes one instance (or all when `id` is omitted) and replies with `instances`.
- `{"op":"add-instance","instance":{...},"secrets":{...}}` validates and adds an instance to `lever.json` (and stores any optional `secrets` in the keyring before writing `lever.json`, keeping only variable names in `sensitive_env`), replying `{"reply":"instance","instance":{...}}` and broadcasting an `instances` event. Refused with `locked` if `secrets` is non-empty while the keyring is locked.
- `{"op":"update-instance","instance":{...}}` updates an instance by ID while preserving its existing `sensitive_env` list (sensitive variables are added or removed only through `set-instance-secret`, `remove-instance-secret`, `remove-instance`, `reset-instance`, or hand-editing `lever.json`), replying `{"reply":"instance","instance":{...}}` and broadcasting `instances`.
- `{"op":"instance-access","id":"work"}` asks Codex for this instance's access. Only the person socket accepts it, and a thread cannot call it. The reply gives the mode, its source and an opaque version when the person can edit the user file. To save, include `"change":{"choice":"auto","version":"..."}` with that version. The other choices are `ask-first` and `full-access`. Codex checks `expectedVersion` in one `config/batchWrite` for `approval_policy`, `sandbox_mode` and `approvals_reviewer`. For Auto, `auto_notice` describes any custom network or temporary folder restrictions that need to change. Only those user settings change in the same batch. A reply with `conflict` set gives the latest settings for another choice. Lever refreshes the instance’s offers and keeps the access of existing threads.
- `{"op":"instance-revision","instance":{...}}` returns `{"reply":"instance-revision","revision":"..."}` on the person socket when the supplied configuration matches the saved instance. Its revision expires when Lever observes a change to that instance, removes it or restarts.
- `{"op":"update-instance-if-unchanged","instance":{...},"revision":"..."}` takes the same update on the person socket only for the matching instance and revision. Both operations refuse a pending edit to the settings file. Lever Settings gets a revision when the person confirms an install and uses it when the download finishes.
- `{"op":"remove-instance","id":"..."}` removes a custom instance (built-ins return `refused`) and deletes any keyring secrets belonging to it (refused `locked` if it has `sensitive_env` while locked), replying `{"reply":"ok"}` and broadcasting `instances`.
- `{"op":"reset-instance","id":"..."}` resets a built-in instance back to its defaults and removes any keyring secrets belonging to it, replying `{"reply":"instance","instance":{...}}` and broadcasting `instances`.
- `{"op":"set-instance-secret","instance":"...","name":"...","value":"..."}` (person socket only) stores or replaces a sensitive environment variable's value in the keyring, ensures `name` is listed in `sensitive_env` (removing any plain `env` entry of the same name), marks idle/active slots stale, replies `{"reply":"instance","instance":{...}}` (never echoing `value`), and broadcasts `instances`. Refused with `locked` while the keyring is locked.
- `{"op":"remove-instance-secret","instance":"...","name":"..."}` (person socket only) deletes `name` from the keyring and removes it from `sensitive_env`, replying `{"reply":"instance","instance":{...}}` and broadcasting `instances`. Refused with `locked` while the keyring is locked.
- `{"op":"set-new-thread","new_thread":{...}}` updates `new_thread` in `lever.json`, replying `{"reply":"new-thread","new_thread":{...}}` and broadcasting `instances`.
- `{"op":"set-last-pick","last_pick":{...}}` persists the person's last picked `{instance, model, effort}` in SQLite, replying `{"reply":"last-pick","last_pick":{...}}`.
- `{"op":"set-delegation","expected":{},"delegation":{"when":"ask-before-delegating","disabled":["work"]}}` replaces the delegation choices on the person socket. Both fields are objects. `levels` and `active` go beside `when`, and leaving one out sets its default. Send the current choices as `expected`, using `{}` for the defaults. A stale choice or pending file edit gives `refused`. Only a configured instance can have its switch changed. A thread cannot change these choices. Success gives `{"reply":"ok"}` and broadcasts `instances`.
- `{"op":"set-project-delegation","expected":[],"projects":[{"folder":"/work","allowed":["work"]}]}` replaces the project limits. Send the current `project_delegation` list as `expected`, using `[]` when absent. Only the person can change limits. The same stale edit and reply rules as `set-delegation` apply. New folders must exist. Each ID must name a configured instance. If the harness list or project limits change while Lever checks a new folder, check the latest settings and choose again.
- `{"op":"set-title-model","titles":{"instance":"...","model":"..."}}` sets which harness instance and Model write a thread's title, in `lever.json`, replying `{"reply":"title-model","titles":{...}}` and broadcasting `instances`. A Model is named only with its instance, and `{}` goes back to the thread's own harness. Only the person socket takes it.

#### Providers and image generation

Only the person can read or change the full settings on the person socket.
`{"op":"capability-status"}` returns a `capability-status` reply. Its
`image_generation` field lists Providers and image-capable harness
instances, the configured choice, and either a resolved target or the
reason it cannot run. A successful edit returns the same snapshot and
sends a `capability-status` event to people watching with `watch`.
Keyring checks and edits run in the background. A status request waits
for the pending check, while Lever continues handling other requests.
When an edit conflicts with a change to the settings file, read the
current settings before retrying.

On the person socket, `{"op":"thread-image-status","thread":"…"}`
checks the current writable turn for a wallpaper offer. Lever checks the
requesting process against the thread and resolves the same folder limits
that apply to its MCP image calls. The `thread-image-status` reply
gives a `state` of `off`, `ambiguous`, `unavailable` or `ready`. Only
`ready` includes the resolved `target`, a Provider's `endpoint` when
applicable and an opaque `revision` for this turn and destination. The
offer grants no permission to generate. An Agent still calls the MCP
tool or the Harness's own generator when Lever defers to it.

For example, a local OpenAI-compatible server can run without an API key.
First add the server.

```json
{"op":"add-provider","provider":{"id":"local","kind":"openai-images","name":"Local","base_url":"http://127.0.0.1:8080","default_model":"illustrator"}}
```

Then select it for image generation.

```json
{"op":"set-capabilities","capabilities":{"image_generation":{"mode":"provider","provider":"local","model":"illustrator"}}}
```

- `add-provider` and `update-provider` take a complete `provider`. Its
  `kind` is `openai-images` or `google-gemini`. Omit `base_url` for the
  protocol's default endpoint. Plain HTTP outside `localhost`, `127.0.0.1`
  and `[::1]` requires `allow_insecure_http`. The snapshot flags these
  connections for the person.
  Send the original non-secret Provider configuration in `expected` on
  updates, removals and key edits to refuse a stale edit when a different
  client has changed the destination.
- `add-provider` accepts an optional `api_key` alongside the Provider.
  `set-provider-secret` takes the Provider ID in `provider` and the new
  key in `value`. `remove-provider-secret` takes just `provider`. The
  desktop keyring stores the value separately from harness environment
  variables. The settings file holds only its name, `api_key_secret`.
  A missing or locked key prevents the Provider from running.
  An update that omits the key name keeps it. A different protocol,
  endpoint or key name requires a fresh key, even across restarts.
  Clearing the key on a custom OpenAI-compatible server also removes
  the key requirement. Hosted OpenAI and Gemini always require a key.
- `set-capabilities` accepts `auto`, `off`, `harness` with an `instance`,
  or `provider` with a Provider ID and optional `model`. Automatic requires
  exactly one ready backend. The Provider's Model list offers suggestions.
  A pin can name another valid Model ID and never falls back to another account.
- `remove-provider` takes an `id`, deletes that Provider's keyring entries
  and switches off any global slot pinned to it. Folder limits keep the
  Provider ID. If someone removes a Provider
  from the file while the keyring is locked, Lever reports the pending
  cleanup and retries on unlock or the next status check. Lever records
  the pending Provider ID in SQLite so cleanup survives a restart, though not
  [a change of database](#which-databases-lever-opens).
- `generate-image` accepts an optional `backend` (`"provider"` or `"harness"`)
  alongside `provider` (the Provider or Harness instance ID) and optional
  `model`. When `backend` is omitted and both a Provider and a Harness share
  the same ID, Lever refuses rather than guessing. `crowbar-agent
  generate-image` exposes `--provider ID` and `--harness ID`, discloses the
  resolved Provider or Harness with its product capability label
  (`capability_label`) and verified underlying model (`model`) on
  `CapabilityHarnessWire` and `CapabilityResolvedTarget::Harness`, and pins
  `backend` and `model` explicitly.
- **Harness-backed ephemeral image runs.** A harness kind that declares
  `native_image_generator` on `HarnessKindSpec` (currently Antigravity's
  `image-generator` capability on CLI version `1.6.1` or later, explicitly
  selecting model `gemini-4-neon` and invoking only the native `generate_image`
  tool) runs in an unsaved headless ACP session in a private `0700` staging
  directory with no Crowbar MCP bridge and no thread or child rows. Reference
  image decoding, staging creation, output verification/decoding, atomic
  publication, and staging cleanup all run off Lever's service loop. Lever
  rejects every ACP permission request unconditionally, aborts on unexpected
  tool or subagent activity, sanitizes harness errors so raw harness traces or
  paths are not echoed to callers, restricts output extraction to a direct
  non-symlink, single-link (`nlink == 1`) regular file inside that session's
  private `.gemini/antigravity-cli/brain/<session-id>/` directory (or
  `output/` for scripted test harnesses), and removes the staging directory
  without symlink-following `chmod`. Lever requires Linux Landlock ABI 3 or
  later to restrict reads to staging and runtime dependencies, execution
  to the Harness and loader, and file creation, writes and truncation to
  the run's runtime and output directories. Staged references stay read-only.
  The Harness retains network access and receives the desktop D-Bus address
  and runtime directory for Secret Service sign-in. The Antigravity adapter
  refuses older versions, extra CLI flags, unverified Model overrides
  and environment overrides. Only the built-in instance with no custom
  Config folder has a verified sign-in for this flow. A Config folder
  selects another profile with `--gemini-dir`, which the isolated session
  cannot use. Lever redirects `--gemini-dir`, `HOME`, and XDG
  data, cache and configuration into the private staging directory, passes
  `--disable-telemetry --sandbox --include-default-customizations=false` with a
  restricted `--agent` (`mainAgent: true`, `excludeDefaultComponents: true`,
  `inheritCustomizations: false`, `subagent: false`,
  `commandExecutionPolicy: "off"`, `tools: [generate_image]` only) and
  `settings.json` denying `command(*)`, `mcp(*)`, `read_url(*)`,
  `execute_url(*)`, and `download_url(*)` and disabling non-workspace access,
  marks the ephemeral session ignored in Lever's store, and removes the staging
  directory on completion, error, timeout, or Stop. The verified CLI lacks
  ACP session deletion. Lever allows 180 seconds for generation and a
  separate 180 seconds for final verification and publication. When
  supported, session deletion has a 10-second deadline. The MCP bridge
  limits the whole tool call to 210 seconds.
  Lever checks only reported output paths when the Harness supplies them.
  Otherwise it checks the session folder and then the output folder, in
  filename order within each. It rejects more than 64 candidates and skips
  metadata and incomplete images until it finds a valid image.
  See the [live generation and edit check](../docs/development/lever-antigravity-images-2026-12-19.md).
- **In-thread native deferral.** Lever uses the thread's effective project
  default when it lists MCP tools. If the target is the calling Harness,
  Lever leaves `generate_image` out of the list. If another backend is
  selected, the tool description names it for a native caller. A call
  targeting the calling Harness, even explicitly, defers to its native tool
  only after the project and Model checks pass. An allowed override can
  select a different backend.

Lever writes the first applicable version of `lever.json` in this list.

1. Use version 8 with project CPU or memory limits or overrides.
2. Use version 7 with a finite [`copy_retention`](#copy-storage-set-copy-retention) period.
3. Use version 6 with one or more shared `mcp_servers` entries.
4. Use version 5 with a changed limit on delegates.
5. Use version 4 with one or more `project_capabilities` entries.
6. Use version 3 with Providers or a non-default global Capability choice.
7. Use version 2 with project delegation limits.
8. Use version 1 otherwise.

Lever rejects a version mismatch and keeps the last good settings. Removing
the last entry for a version restores the version for the remaining settings.

#### Project image generation limits

The person socket's `capability-status` reply and event include
`project_capabilities` when any folder has a limit. To pin a folder to a
local server and Model, send the current list in `expected` and the complete
replacement list in `projects`. Use `[]` when there are no limits.

```json
{"op":"set-project-capabilities","expected":[],"projects":[{"folder":"/work/book","image_generation":{"mode":"provider","provider":"local","model":"illustrator"}}]}
```

Each entry names an absolute folder and an `image_generation` rule. Up to 32
folders may have rules. New and edited entries require an existing folder.
Omit an entry to remove it, even if its folder is unavailable. A concurrent
edit can give `refused`. Read the latest snapshot before trying again.

- `{"mode":"off"}` blocks image generation.
- `{"mode":"allow","providers":["local"],"harnesses":["studio"]}` allows only
  the listed IDs. An omitted list allows none of that kind. Two empty lists
  block every target.
- `{"mode":"provider","provider":"local","model":"illustrator"}` pins a
  Provider and, optionally, a Model. Without a Model pin, a request can
  choose a Model on that Provider or use its default.
- `{"mode":"harness","instance":"studio"}` pins a Harness. A missing or
  disabled Provider or Harness stays pinned and unavailable.

To inspect the route without starting a job or contacting a Model, send a
folder or a thread in `scope`.

```json
{"op":"project-capability-status","scope":{"folder":"/work/book"}}
```

With `"scope":{"thread":"t-book"}`, Lever checks the recorded working folder,
its project and any copy's original folder. To preview an override, use the
same `provider` ID, optional `backend` and optional `model` as generation.
For an ID shared by a Provider and a Harness, specify `"backend":"provider"`
or `"backend":"harness"` even when only one is allowed. A preview can also
name a Harness with `instance` in place of `backend` and `provider`. A Model
alone applies to the selected backend. A Harness accepts only its verified
image Model. The reply gives the checked `folder` and the `inherited` rules
from other folders. When any rules apply, `effective` gives their
intersection with this folder's rule. The route's `state` comes with a
`resolved` target or a reason.

Global **Off** always wins. Every matching folder must allow the target and
any pinned Model, including for explicit requests. A project pin selects
the default within those limits. With no project pin, a global pin outside
the folder's allowlist blocks a request that uses the default. Lever never
substitutes another target for a blocked or unavailable pin. With Automatic,
only permitted targets count. Matching includes enclosing folders and every
symbolic link traversed. Use the real path to keep a
rule at that location if a link changes. If any configured folder cannot
be checked, Lever refuses the preview and thread generation. Restore the
folder or remove its limit in **Lever Settings → Projects**.

Lever takes the working folder from the authenticated thread. MCP callers
cannot supply a folder or a policy. When limits are set, Lever records the
folder identity at session start. A session opened before the first limit
may need a new turn to verify its folder. Lever checks the folders for tool
discovery, on each call and again after **Allow once**. It checks once more
before sending a request to a Provider or a prompt to a Harness, including
after waiting for the keyring or Model selection. A changed session, access
mode, project, backend or Model invalidates the approval. Stop and disconnect
also cancel a pending check. These limits govern Lever's bridge. A Harness
may have independent tools outside Lever's control.

#### `generate-image` and `cancel-capability`

The person socket accepts `generate-image` without creating a thread. Read
`capability-status` first and show the person the Provider, Model and any
references. To hold that choice, send the Provider ID in `provider`, the
Model ID in `model` and its non-secret status entry in `expected_provider`.
Lever refuses a mismatch. A Model alone keeps the selected backend. The
person socket uses the global choice, with no thread folder. Off refuses
every override. A failed call never retries on another Provider.

- `prompt` takes up to 16 KiB of UTF-8 text. `reference_images` takes up to
  four absolute local paths to PNG, JPEG or WebP files, at most 16 MiB each
  and 32 MiB combined. Lever opens regular files without following symbolic
  links and checks every image before sending the request.
- `aspect_ratio` accepts `1:1`, `16:9`, `9:16`, `4:3`, `3:4`, `3:2`, `2:3`,
  `21:9`, `4:5` or `5:4`. Combine it with `size` of `auto`, `1K`, `2K` or
  `4K`. Alternatively, specify just `size` as `square`, `landscape`,
  `portrait` or dimensions such as `1024x1024` (64–4096 per side).
  OpenAI Images receives explicit dimensions or a square, landscape or
  portrait preset. Gemini receives the closest supported ratio and a size
  tier when specified. Model support varies.
- `output_path` is an optional absolute path to a new file. Use plain path
  components without symbolic links. Lever creates missing folders with
  mode `0700` and publishes with mode `0600` without replacing another file.
  Without a path Lever chooses a name in its private `generated-images`
  folder. Images must decode within 8,192 pixels per side and 33,554,432
  pixels in total. The decoder also has a 128 MiB allocation limit, so
  a high bit depth image can exceed the budget below those dimensions.
  Output is limited to 20 MiB.
- To cancel from another connection, give the original call a unique
  `request_id` of 1–64 ASCII letters, digits, underscores, hyphens or dots,
  with no leading dot. Send `cancel-capability` with that ID. Disconnecting
  the original client or stopping all work also cancels pending generation.
  Once publication starts, cancellation cannot undo the save. A request
  waiting for a Provider key status refresh times out after five seconds.

The `generated-image` reply includes `request_id`, `path`, `mime_type`,
`width`, `height`, `bytes`, `sha256`, `provider` and `model`. Lever accepts
only inline image bytes from the configured endpoint and never follows
a redirect or downloads a URL from a response.

#### `tasks`

`crowbar-agent tasks THREAD` reads a thread's assignments. The person and
surface sockets take the same request. An unknown thread gives `no-thread`.
Reading tasks starts no work and loads no history. With `"watch":true` the
connection also gets the thread's events from then on, as after a `resume`.
Each page for an archived thread carries `"archived":true`. The assignments
keep their recorded edits. A terminal following one of its children hides
the overlap warnings until the parent is restored.

```json
{"op":"tasks","thread":"t-01a2b3c4d5e6"}
```

```json
{"reply":"tasks","thread":"t-01a2b3c4d5e6","tasks":[{"id":"task-a","group":"group-a","turn":1,"position":0,"state":"done","instance":"work","model":"work/one","effort":"high","access":"commands-with-scratch","mode":"read-only+never","child":{"thread":"t-abcdef012345","turn":1},"started":1796450000,"ended":1796450010}]}
```

Each page holds up to 16 groups, newest group first. Pass the reply's `before`
in the next request for older groups. The terminal follows the pages. Within a
group, tasks appear in the order requested, starting at position zero. Each
names the parent turn, requested harness instance, Model and optional effort.
A task that waits to start is `starting` without a child. For one that
[comes after others](#starting-after-other-tasks), `after` lists each one's
`task`, `position`, `purpose` and `state`. A task that waits for a
[project place](#waiting-for-a-project-place) carries `project_limit`.
A task that ends before it starts keeps those fields. Starting clears them.
Both clients name what holds it, such as **Waits for “Check the API”** or
**Waiting for a place in this project**, and show a failed start as
**Not started**. When no prerequisite remains and only the person can
let the task start, `needs` says how.

| `needs` | What lets it start | What both clients add to **Ready to start** |
| --- | --- | --- |
| `message` | A message to the parent | **Write to this thread to go on.** |
| `move` | Finishing or cancelling the parent's [move](#moving-a-parent) | **Finish moving this thread to go on.** |
| `unlock` | Unlocking the keyring that holds the harness's sign-in | **Unlock the keyring to go on.** |
| `decision` | [Resuming](#recover-tasks) the parent's own task, which ended early, or interrupted work in the group. If neither can go on, only closing the group is left, which ends the task | **Decide about this thread’s unfinished task or this group to go on.** |

A `task` event follows when it changes. A client shows a word it doesn't know as
**Ready to start** alone.
The task and its child’s `parent` link include the child's
[`access`](#access-of-a-delegate): `parent` for the parent's access, or the
read-only limit it was given. This describes the assignment even if the harness
fails its launch check. `mode` in either is the child's mode now, or the one the
task was given once the child is gone. A task that waits to start has the
`access` and `mode` it was approved for. If it ends with `after` or
`project_limit`, no child ever had them, so both clients leave them out. A refused task has no `mode`. The terminal
shows the mode of a child whose `access` is `parent` and the limit of any other.
That mode can be less than the parent has now, after either was changed. The
drawer says that a child has its parent's access only while the two are the
same. `why` on a task is the reason its [receipt](#delegate) gave. Files that changed while a child worked are in
[`changes`](#files-that-changed) and those it may share with another thread in
[`overlaps`](#overlapping-edits). A named task has a `purpose` and a named
group has a `group_purpose` on each task. Both are optional. A refusal can have
an `error` and no child. The terminal lists [Pause or Resume](#pause-group-and-resume-group)
and [Stop group](#stop-group) once per group where each applies.
Use the `group` ID with the parent thread. An
independent task still working on a report for the parent carries
`"return_pending":true`. So does each result that is saved and has yet to
[reach the parent](#when-results-return). `"report":"each"` marks a group that
wakes its parent for each result. Without it the group reports together. While
a group of several works, both clients say **Reports each result** or **Reports
when all finish**. After a group Stop, each carries `"group_stopped":true`.
A task carries `"stopping":true` until its Stop takes effect. The three
flags default to false. A completed answer keeps its own outcome and link.

A task whose child has [its own copy](#where-a-delegate-works) carries `copy`. It
has `copy_id`, `copy_path`, `copy_source`, the `copy_branch` of a Git copy, and
`why` when Lever chose the copy. A waiting task has no copy path yet.
While Lever makes and checks the copy, `copy` includes `"preparing":true`
and both clients say **Preparing its copy**. The task keeps its
`project_limit` if it had to wait for a place. At launch both clients say
whether the child works in the project folder, its parent's copy or its
own copy. When a task ends and every change Lever knows of is in its own
copy, they add **This task changed its copy. See Saved results for the
project.**

For a [collaborating group](#task-messages), the first task carries
`discussion` with a `revision`, ordered `messages` and a `limited` flag.
The parent gets a new task event for a change to that record, even if
the first task has ended. An older revision cannot replace a newer one.
The same record appears when reopening the parent. A child's own task
history gives its parent link. It carries no group discussion.

Several tasks can name the same child. Each links to the turn with
its own brief and full answer. Deleting the child removes all those links.
Reading the child’s tasks gives the latest assignment’s link back in
`parent`, with the parent `thread`, `turn`, `group` and `task`. Ordinary
threads have no `parent`. A [promoted child](#promote) keeps this link as
its source. A thread [gives a task](#delegate) through the Agent or a terminal.

While a group has unfinished tasks and still reports to the parent, the
parent’s first `tasks` page carries `parent_activity`.
Each of the group’s children carries in `list` and thread list updates
the same value in `parent.activity`. It is `working`, `waiting-for-person`
or `waiting-for-results`. Lever omits the status for a task whose
automatic return Stop suppressed, even after the parent resumes work.

A child that [gave work to others](#passing-work-on) keeps its task `working`
until their results are back. The summary then has `delegates`. `working` counts
the tasks under this one that are at work, at every level. `starting` counts those
that wait for others or a project place and is left out when there are
none. `awaited` is true once the child has ended its turn and waits for their
results:

```json
{"delegates":{"working":2,"starting":1,"awaited":true}}
```

Both clients say **2 delegates working**, or **Waiting for 2 delegates** once the
child has ended its turn. When only tasks that wait are left, they say **1 task
waits to start** or **Waiting for 1 task to start**. When results are ready
and the child needs a project place to answer, `delegates.project_limit`
gives the limit. The child has already started and keeps its link.

A local task can end while Stop still needs confirmation on another
machine. Its `delegates.pending_stops` lists the local threads with
paired assignments to sync. Use `crowbar-agent tasks THREAD` on each
one to find the assignment. Open handoff routes carry Stop automatically.
For other pending tasks use the listed `fleet sync` command. A confirmed
Stop or an independent child drops out of that list. If the local wait
ends without an answer, `delegates.stop_unconfirmed` is true on the
stopped branch. Work may still be running on the other machine. Deleting
the local delegate leaves that warning in place without keeping its
conversation. A person's Stop can also reach paired work on a later
turn of an attached child. `delegates.stop_revision` increases when
the Stop reaches additional assignments. The original task keeps its
own result even if this happens after it finishes.

Each result that comes back starts a turn in the child, and `child.turn` moves on
to it. It never moves back. The answer of the last such turn is the one that goes
to the parent. `waiting` is also true while a thread under the child waits for
the person, or while a task under it [`needs`](#tasks) them to start. `changes` and `overlaps` are those of the child itself, over all these
turns. What its delegates changed is on their own rows in the child.

A task takes its outcome from the assigned child turn. Lever waits for
the child's requests, native subagents and any turn the harness began
while they worked. It saves their endings and the outcome before telling
the parent. If a write fails, Lever retries it. A new message waits in
the child's queue until the outcome is saved. A later turn cannot replace it.

A person’s [Stop](#stop) saved while the task is active makes its outcome
`stopped`, even if the assigned turn finished before its last subagent.
Lever keeps that Stop through a restart and drops any message that still
waits behind the assignment. Stopping a follow-up leaves the saved outcome
alone.

When Lever starts, it recovers a saved ending for an unfinished task.
If the assigned turn has no ending, its child is gone or related work
was still in progress, the task is `interrupted`. Lever holds any unsent
automatic return. It sends no prompt during recovery. The same hold
applies when Lever observes the loss of a working child's harness, unless
the assignment can [start again](#starting-an-assignment-again). It also puts
the reports of work that child gave to others on hold. A child that had ended its
turn and waited for its delegates keeps its task open through a restart. The
person decides from the bottom up. Return the results in the child, and once it
has answered, its own parent offers the same.
A quiet command remains active. A request or share card that waits for the person sets
`waiting` to true on the task and on every task above it, and each parent gets the
update. So does [interrupted work on hold](#passing-work-on) under the task.
Elapsed time alone never marks a task interrupted.

A child's `list` entry and `resumed` reply carry the same `parent` link.
A list watch carries only thread metadata. It never subscribes to the
child's messages. On the parent, each turn in `resumed` and `turns` carries
its `tasks` in group and position order. If a group on an older page still
has work in progress or a return ready, `resumed` includes the whole group in `earlier_tasks`.
It also includes up to 16 of the most recent held groups on older pages.
Opening those pages gives the same rows on their turns. Empty lists are omitted.

A `task` event on the parent carries one complete summary. Match it by
task ID. A summary may include `at` (how many bytes of the parent turn's answer
had come when the task began) and `order` (the parent thread's chronological
sequence shared across timeline items). While active, a summary may include a
bounded single-line `activity` preview of the child's current act or reasoning.
An interruption can leave the first line of a partial answer or the
last act title in `activity`. The preview skips questions and acts
linked to requests. If a repeat is interrupted, fails or stops before dispatch,
`progress_turn` identifies the earlier turn that supplied any saved
progress. `child.turn` still identifies the latest attempt. A finished assigned
turn can show a bounded single-line `excerpt` of its answer even if
related work was interrupted.
On failure or interruption, `error` gives a short reason
and any next step for the assigned turn if the child is still available.
It names a usage limit, a missing sign-in, an unavailable Model or an
unreachable Provider when the harness reported one. Lever writes these
explanations itself and says when the cause is unknown. Text from a harness or
its Provider stays in the child's own thread. In a report the parent is told to
ask the person to open the child, which it can't read itself.
Refusals carry the admission reason. Stop is a separate outcome.
The preview leaves out the brief, raw failure and full transcript. Here the
child has been deleted, so the link is absent.

```json
{"event":"task","thread":"t-01a2b3c4d5e6","task":{"id":"task-a","group":"group-a","turn":1,"position":0,"state":"done","instance":"work","model":"work/one","effort":"high","access":"files-only","mode":"read-only+never","started":1796450000,"ended":1796450010}}
```

##### Starting an assignment again

Lever starts an assignment up to three times when a start fails before its
prompt leaves Lever, for a reason that can pass by itself. It waits two
seconds before the second start and eight before the third. The wait before
the second comes from `--start-again-ms`, and the third waits four times as
long. The reasons are

| `reason` | What happened |
| --- | --- |
| `exited` | The harness exited by itself before it was ready. |
| `resources` | The system had no process, memory or file descriptor to spare. |
| `unreachable` | The harness could not reach its provider to open a session. |
| `folder-check` | Lever could not check the working folder in time. |

Nothing else starts again by itself. A missing sign-in, a usage limit, an
unavailable Model, a missing program, a setting and a refused check end the
task at once. So does a harness that Lever ended for what it did in a
read-only session. Once the record shows that a prompt may have been sent,
only the person can [send it again](#recover-tasks).

When Claude Code reports a startup failure, the thread shows its reason.
A broken configuration file, required organization settings that were
refused or unavailable, and an organization sign-in that ended all stop
an assignment on the first attempt. The parent gets a short explanation
and a next step. Claude Code’s own details stay in the child thread.

The task keeps its child, turn, brief, conditions, harness, Model and effort,
and stays `working`. Lever checks the harness's settings before each start and
the folder, access, limits and Model again before it sends the brief. Messages
to the child wait in its queue. Files that change during the wait don't count
as the child's. What a harness wrote before it exited stays in the child's
thread where the adapter can read it. A [Stop](#stop), a
[group Stop](#stop-group), `cancel_task` and archiving end the task without
another start. Turning off the harness or its delegation fails the task. So
does making a child with its parent's access independent, since it needs its
parent. A restart holds the task as `unsent`. If the person resumes it, `retry`
goes away and Lever doesn't start it again by itself.

From the first failed start on, the task carries `retry`:

```json
{"event":"task","thread":"t-01a2b3c4d5e6","task":{"id":"task-a","group":"group-a","retry":{"attempt":2,"limit":3,"reason":"exited","state":"waiting"},"turn":1,"position":0,"state":"working","instance":"work","model":"work/one","effort":"high","access":"files-only","mode":"read-only+never","child":{"thread":"t-abcdef012345","turn":1},"started":1796450000}}
```

`attempt` is the next start while `state` is `waiting`, and otherwise the last
one. `started` means that this start is under way or got its prompt out.
`unsent` means that the task ended and its prompt never left Lever. `reason`
is why the latest failed start failed. A task that worked in the end keeps
`retry` in its history. When every start is used, the task is `failed` and its
group reports to the parent.

If the parent's own harness is starting when a brief is ready, or the parent is
moving to another harness, the brief waits for the parent's session, which has
to confirm its access first. That wait uses up no start.

#### `recover-tasks`

After an interruption, open the parent in the drawer or run
`crowbar-agent tasks THREAD`. The terminal lists each available recovery
command beside the work it affects. Read the child before deciding whether
to repeat work. Opening a thread with `resume` only reads it and subscribes
to updates. Only the person can choose to continue an assignment or
release a held report, through the person or surface socket.

| Drawer choice | Terminal command | What Lever does |
| --- | --- | --- |
| **Resume** | `crowbar-agent recover THREAD --task TASK` | Send the saved assignment whose prompt never left Lever. |
| **Resume 2 unsent** | `crowbar-agent recover THREAD --remaining GROUP` | Resume all eligible unsent assignments together. The count varies. |
| **Send again…** | `crowbar-agent recover THREAD --send-again TASK` | Repeat one prompt that may have reached the Model. Check for effects or charges first. Confirm in the drawer or type `yes` in the terminal. |
| **Report and close group** or **Return saved results** | `crowbar-agent recover THREAD --return GROUP` | When all work has ended, send the results and partial progress the parent has yet to get, once. This closes the group to further recovery and ends tasks that [wait to start](#starting-after-other-tasks). |

Each summary in a held group includes `recovery` with a common `revision` and a
`state`. When a goal blocks the report, `recovery.return_hold` names the
reason. Both clients explain the hold and leave out the action to return
results. A new message for that goal can clear the limit on automatic
turns. Lever sends the updated task summaries when the reason changes
and checks the goal again when it receives a choice. If the parent's
harness is unavailable, the report stays on hold. Lever checks again
when the harness or its sign-in changes.

If Lever cannot verify the working folder, a second folder in the same
project cannot take its place. Opening Goals or watching projects checks
the original folder and its harness limits again without sending anything.
For a managed copy, these checks also catch a second change of access or
branch before you return the report. Goals and Tasks show what needs
attention. After restoring the folder, branch or access, choose **Return
saved results** or use `crowbar-agent recover THREAD --return GROUP` in the
terminal. That command asks Lever to check the folder and access before
sending, even if the task list still shows either hold. If any hold still
applies, the report stays with the task.

Making a child independent or deleting it keeps the fact that a request
was declined on the assignment. Deleting the child discards the request
itself. The dependent work and the declined assignment’s report stay on
hold. Reading an interrupted assignment can release the other results
without returning the declined one. A refusal on a later, independent
turn belongs to that turn alone.

Only `unsent` can resume in a batch. A saved observation before
dispatch or evidence of work makes an eligible task `uncertain`. A repeat
needs a fresh individual decision after every interruption. A child with its
parent's access can have changed files, so Lever never sends its brief again and
offers only its saved results. When the
record shows that its prompt never left Lever, the task says so and the parent
can give the work again. While asking for confirmation, the terminal follows
the parent with [resume](#resume). If the group stops or the choice changes,
both clients dismiss the warning. A member that was resumed shows `resumed`
while it works. Other members show `held`, or `returning` when the group reports
each result and theirs still comes by itself. A result
that has [arrived](#when-results-return) shows `claimed` or `read`. If the turn
that reported it was interrupted, it shows `return-interrupted`, also while the
rest of the group works. When a move to another folder puts a finished result
on hold while others work, only that result shows `held`. The next task to end
releases it. In a group with interrupted work, a task that
[comes after others](#starting-after-other-tasks) shows `held` too when nothing
else is left to end, because Lever starts and ends it by itself and that
releases no report. After a restart that is so for every such task, and for a child
that [waited for its own delegates](#passing-work-on) and answers then. A choice made
before the restart no longer counts. Both clients
say where the reports stand once for the whole group when its tasks agree, and
beside each task when they differ. A completed answer stays on its assigned
turn. If a helper or a later turn started by the harness was interrupted, the
assignment stays on hold. A helper marked interrupted can keep it on hold even
if the child later finished. **Answer saved** means the parent can read the
full answer when you return the results. **Last progress** shows work from an
unfinished turn. Open the child for the full record, including earlier
interrupted attempts.

Give the parent thread, group and revision shown together. For example,
to return a held group without sending any child prompt, use

```json
{"op":"recover-tasks","thread":"t-01a2b3c4d5e6","group":"group-a","revision":1,"action":{"kind":"return-results"}}
```

The other actions are `{"kind":"resume","task":"task-a"}`,
`{"kind":"resume-remaining"}` and `{"kind":"send-again","task":"task-a"}`.
The last action is the person's confirmation. Lever accepts no replacement
text or settings. An `ok` reply means Lever recorded the choice. Follow
`task` events or read `tasks` again for the outcome. A refusal identifies
the group in `request`. Read the current summaries before choosing again.

Lever checks the owning parent and verified session, folder identity,
access, project and delegation limits, Model, effort and free places.
If it has no saved Models or efforts of a harness for this folder, it reads
them before it replies, which can take up to half a minute. If the read fails,
it refuses and the assignments stay on hold. A Stop during the read refuses the
choice too.
Finish a pending move first. Each selected task keeps its ID and gets
a new turn in the same child with the original brief, selected context
and conditions. Its `started` time is the start of that attempt. Lever
records the selected turns together and checks the parent’s session
ownership and current access again before sending each prompt. If another
message or report is opening the parent, the child waits for the same
session and access. Stop still applies while it waits. If the parent’s
harness exits during that work before Lever sends the child’s prompt,
the assignment stays on hold for a new decision. A confirmed mismatch
in the account or session still fails the attempt.

If Lever cannot start or finish an account check after you choose to
continue, it holds the assignment without sending that prompt. Check the
sign-in and choose again. If an earlier attempt may have reached the Model,
you still need to confirm **Send again…** for that assignment.

Stopping an interrupted assignment closes the choice to send it again.
If the prompt may have reached the Model, the drawer and terminal keep
the warning. Check the child’s work before repeating an action.

If a repeat fails or stops before Lever sends it, the drawer and terminal
show **Failed** or **Stopped** and warn that an earlier prompt may have
been sent. Neither outcome offers another repeat. Check the child for
effects even if it has no visible progress. When earlier work is available,
**Last progress** names its turn. Stopping one child or cancelling its
assignment leaves that outcome and progress in the group report.
**Stop group** cancels the report and keeps the warning. Once a new
prompt is dispatched, only progress from that attempt counts.

Changing the parent’s account or session folder can prevent recovery.
For a Codex parent, Lever checks the signed-in user and workspace when
you choose to recover, before sending each recovered prompt and before
claiming the report. You can still stop the group during a check. If
Lever cannot verify the recipient, the report stays on hold. Restore
the original settings and sign-in, then choose what to do with the
saved results.

For a Codex child, Lever checks the account, workspace and session
folder when assigning the task, even before the child has a session.
Lever checks them again when you choose to resume or send again and
before sending the brief. If they have changed, restore the original
settings and sign-in. If Lever has no record of the original account,
you can still return saved results or give a new assignment. Lever cannot
send that brief through recovery.

These checks use the user and workspace IDs that Codex supplies.
When an ID is missing, Lever compares the email address or workspace
name if available. If Codex supplies neither an ID nor a name for a
workspace, Lever cannot detect a change of workspace from that reply.
The same limit applies to a user with no ID or email address. Check
the sign-in before continuing work in the same session folder.

For Claude Code, Lever saves a read-only child’s session folder when the
assignment begins. It checks the folder again when you choose to
continue and before sending the brief. Changing the folder or pointing
a link to a different one blocks the child. Restore the original folder
to continue. Claude Code does not provide a stable account ID for this
check. If you change sign-ins within the same folder, verify the sign-in
yourself before continuing.

If a link pointed to the wrong session folder when Lever started, restore
the link. If recovery is still blocked, reload the settings or restart Lever
so it checks the restored folder.

A harness can issue a session ID before its first message. If every
turn in the child is known to be unsent, Lever opens a fresh verified
session for that child. Otherwise it keeps the saved session. It never
retries a failed resume by sending the assignment to a fresh session.

When you stop, archive, make independent or delete a child, its recovery
choice goes away. A later turn in the child, including a new
assignment, also withdraws that choice. The parent receives the updated
group revision. In summaries and reports, `prompt_may_have_been_sent`
describes the interrupted assignment using its saved evidence, even
when the child can no longer resume it. A repeat that fails or stops before
dispatch keeps this flag true for the earlier attempt. Deleting a child
preserves the outcome and this flag. The task loses its child link, progress
and `progress_turn`. Later handoffs and reports carry the warning without
the deleted material. A report already delivered stays in the parent’s
history.

In a group that reports together, the report stays on hold while any
interruption remains unresolved. In one that reports each result, only the
interrupted task's own report waits. The same holds in a group that a child gave
for its task once [it has read](#passing-work-on) every interrupted result in it.
After the last continuation, the group is `resumed` and follows the usual
[return order](#what-a-report-holds). A released report is `returning` until claimed.
For a `claimed` or `return-interrupted` report, or a result the parent
`read` itself, `turn` identifies the parent turn to inspect. Lever never replays a claimed report. A parent
Stop leaves a held group `suppressed`, even after a restart or later
message.

#### `ask-side`

In the drawer, choose [Side](../apps/shell/README.md#how-it-behaves-on-the-desktop)
to ask a question or get something done while the parent continues. The surface sends
`ask-side` on the first message, with `text`, a [draft key](#resolve-draft)
in `draft_key`, and a `source` containing the parent’s `thread`, `cwd`,
`project` (or null), `instance`, `model` and `effort`. Lever checks these
against the current ordinary thread and the latest folder and Model
checks. A stale selection, ambiguous project, pending move or missing
confirmation of access prevents the start. So does a harness that can’t take
an ordinary message, such as one that is off, locked or not installed.
Codex must confirm access for this session in this folder. A refusal
explains which check failed.

Any harness that runs the parent can run its Side. Side is an ordinary
session in the parent’s current mode, with the same approvals. A Side of
a parent in Plan or with read-only access starts with that limit.

When the parent works in a managed copy, Side uses that same copy and
the same working folder, including a subfolder. Both threads see edits
as they happen. If the parent owns the copy, it keeps its claim. Side gets its
own session, creates no assignment and delivers no result to the parent.

Lever checks the working folder, the copy and its Git branch, the
original folder and the harness limits on both paths before accepting
the question. It checks again before each prompt and when steering.
A changed branch, a replaced folder or a tighter limit can prevent a
send. If the session was opening, the saved turn explains the failure.
Lever never redirects that turn to the original folder. `list` and
`resumed` include the same `copy_id`, `copy_path`, `copy_source` and
optional `copy_branch` for Side and its parent, including a parent
opened directly in a subfolder. These fields identify the shared copy.
Opening a thread directly in the folder gives it no claim on the copy.
A delegation limit still lets the person send and queue messages and
answer private requests in that direct thread. It also lets the thread
receive notices and reports from allowed delegates. Side and forks that
share the copy must meet the limit, including when a queued message goes
out. Moving a fork within a copy keeps those limits. Moving it to a
different copy applies the new copy’s limits.

Lever saves the first turn, draft receipt and relationship together.
A `sent` reply identifies the saved question. Both `list` and `resumed`
include `side` with the parent’s `thread`, its `turn` at the start,
`independent` and `context`. The context starts as `checking`. It stays
there if verification stops before dispatch. A session that reports other
access than it was given leaves a record of the attempt and never
receives the question.

- **Native** (`native`). Only the Codex app-server adapter
  attempts `thread/fork`. It requires the same account and folder, a
  complete prefix of at most 32 finished plain-text turns and 64 KiB of
  messages and answers. Every turn ID and both texts must match. The
  returned session must have a distinct ID, the right source and exact
  history, no attachment and no goal. An unexpected fork result ends the
  attempt. When a
  native Codex fork fails verification, Lever archives the unused Codex
  thread.
- **Recent text** (`handoff`). For a live turn, unavailable native history
  or an unsupported fork operation, Lever starts a separate
  session. It quotes up to the latest 32 turns, including text already
  received in a live turn and up to eight recent follow-ups per turn.
  A message, launch or follow-up from another thread names that
  thread. Lever uses recent text for this history because a native copy
  can lose the sender. The entire handoff fits in 64 KiB. It omits desktop
  context, Shares, attachments, tools and machine-generated prompts. The text is framed as
  history that asks for nothing. Side can read the rest with `read_thread`.

With the first prompt Lever says what Side is, which thread is its parent
and what it can’t do. Lever enforces those limits.

- **Access.** An attached Side never has more access than its parent and
  can never ask for what its parent can’t. While a parent whose mode makes
  no requests is planning, Side is read-only and makes none either. Lever
  compares the two after every request and every harness event, and again
  before a message goes to the parent. A wider mode is refused. If the parent
  tightens, switches to Plan or its session reports less access, a Side
  turn or subagent that exceeds it stops with a note. Lever also ends an
  idle Side session that is still open with more access. Side goes back to
  its own mode as far as the parent allows, at once or when its turn and
  subagents are done. Lever then closes a session still open in the earlier
  mode, and the next message resumes it. A mode the person picks in Side or
  one its session reports becomes its own mode and ends the way back. A
  reported mode beyond the parent’s stops the work and is not kept. Lever
  saves which Codex session reported planning. After a restart the limit
  holds until that session says otherwise or a new one takes its place. Side
  stays in the parent’s folder and harness. If the parent is archived or
  gone, make Side independent to continue.
- **Other threads.** Side can [read](#who-can-read-a-thread) and
  [message](#sending-and-stopping-another-thread) its parent. In a project
  it can list, read and message the other threads as an ordinary thread
  can. Without one, it reaches nothing but its parent.
- **No delegation.** Lever leaves the task and launch
  tools out of what Side is offered, and refuses them if called. It refuses
  the same requests from a terminal in the thread. The person asks for that
  work in the parent. A native helper of the harness still runs inside
  Side’s own session and access.
- **Its own grants.** Side doesn’t inherit the parent’s Shares, attachments
  or root allowances. It asks for its own.
- **The same folder.** Lever locks nothing. Its [comparison](#read-changes)
  can't tell who wrote a file, so when a Side turn and a parent turn
  overlapped, `changes` on each turn counts the files in both comparisons as
  `with_others`. A file that only this turn's harness reported doesn't
  count. Until both turns have ended there is nothing to compare, so the
  count is missing and arrives with a later `turn-changes` event. A Side also
  counts the parent's [children that can change files](#overlapping-edits).

A harness that [can’t prove which session calls](#the-agents-task-tools)
can’t send a message. Its first prompt tells Side to say so.

The [Side checks](tests/suite/codex/side.rs) use a scripted Codex app
server, and the [service checks](tests/in_process/service_in_process/thread_actions/sides.rs)
a harness in the test. Three more run the [real Codex CLI](tests/suite/codex/real_client.rs)
with a scripted Model.

The drawer’s `side-parent` request names the parent directly, including
before a Side has a thread ID. The [parent snapshot](#task-parent)
reply names the requested parent in `thread` and subscribes to its events.
A missing or archived parent leaves `parent` absent. Reading this page
starts no harness and marks no thread seen.

The first message takes text only. Follow-ups take what an ordinary
message takes. Other threads can’t send to an attached Side. Its own
terminal and waits can start a turn, as in any thread. Stop on the parent reaches each
attached Side, even after the parent finishes. Stop on Side ends its own
commands and leaves the parent and siblings alone. After confirmation,
`promote-side` takes the Side’s `thread` and expected `parent` IDs. It
keeps the origin and running session, removes the Stop link and restores
[ordinary visibility](#who-can-read-a-thread). The thread keeps the access
the parent allows at that moment and is no longer limited by it. A waiting
message that named more goes in that access. If the two modes
[differ in when they ask the person](#set-mode) so that none keeps to both,
it only reads and still asks until the person picks another mode. A Side made
independent while its parent plans stays limited until the person picks
another mode.
An independent Side keeps its working folder and the copy’s limits,
even after a restart or deletion of the parent. The person can also
confirm this with `crowbar-agent promote THREAD`.
[Removing a copy](#review-copies-remove-copies) checks Side work too.
After removal the history remains readable and `copy_removed` is true.
The parent receives neither the history nor an automatic answer.

#### `promote`

Open a child in the drawer and choose **Make independent…**, or run
`crowbar-agent promote CHILD`. Read what will keep working and confirm.
The child and its attached work keep running. Stop the new branch from
that thread or with `crowbar-agent --stop CHILD`. Super+Escape still
stops all work.

Only the person can do this, through the surface or person socket.
Use the child's thread ID and the task ID from its current `parent`
link. A stale confirmation cannot promote another assignment.

```json
{"op":"promote","thread":"t-abcdef012345","task":"task-a"}
```

Lever replies `ok` after saving the change. It publishes a `task` event
for every assignment of this child on the original parent and refreshes
watched thread lists. The former parent cannot reuse this child. Each
task summary and the child's `parent` link carry `"independent":true`. Omission
means an existing child is attached. A second promotion is refused.

The original task keeps its assigned turn and outcome. A pending result
can still return once, subject to the same delivery checks. A Stop on the
former parent suppresses outstanding returns to it, but cannot stop the
promoted thread. The former parent can still read the assigned result.
It cannot cancel the task. The child no longer counts toward the limit
of three active children. The threads it gave work to go with it, and it becomes
the originating thread of [its own branch](#passing-work-on). A Stop already
saved for the task still stands.

Promotion starts no turn and grants no access. The child keeps its folder or
its own copy, harness, Model and effort. A child with its parent's access keeps the access it
has, unless Lever [can't compare its mode with its parent's or keep to
both](#access-of-a-delegate). In that case it asks first, and a Codex child
only reads, until the person picks another mode.
A waiting message that named more than the child keeps goes in the access the
child keeps.
A one-time reminder stays with the same teammate. If the reminder has
already started a turn, it keeps that turn. At either folder check Lever
discards the old reply and checks the teammate’s own access and folder
again, even after a restart.
A read-only child keeps its [read-only session](#read-only-sessions). Text
follow-ups to a read-only child still require the person and the same session
and project checks. They stay in the independent thread.

#### `task-parent`

<a id="review-parent"></a>

The drawer can read a task’s parent without leaving the child. On the
surface socket, send `{"op":"task-parent","thread":"t-abcdef012345"}`
with the **child** thread ID. Lever looks up the recorded assignment. The
`task-parent` reply names that child in `thread` and gives the parent's
latest page in `parent`, with the same fields as `resumed`. If the child’s
latest assignment predates that page, `earlier_tasks` includes its whole
group, even after delivery. The connection receives subsequent events for
the parent as well. This read starts no harness and marks neither thread seen.

If the child has no available parent, either thread is archived, or the
record cannot be read, the reply omits `parent`. A reply for a child the
person has left must not select a thread or replace the new view.

#### `task-evidence`

<a id="review-evidence"></a>

On the surface socket, send `{"op":"task-evidence","thread":"t-abcdef012345"}`
with the child ID. The reply names that thread. Its optional `evidence`
gives the task ID, outcome and `assigned` turn. When a group returns,
`return_turn` identifies its own result in the parent, even when the parent
assigned several groups in a single turn. A later answer in the child
appears in `latest`. The comparison starts no harness and
sends nothing to a Model. Only the surface socket accepts this request.

Each turn has its number and `answer_bytes`, the length in UTF-8 bytes.
The optional `source` describes the folder at the prompt check, before
Lever sent the message. It records the time in Unix seconds, the effective
access, and the Git revision and number of folder entries when available.
A turn without that observation has no `source`. The service keeps the
observation on that turn. A follow-up gets its own. A deleted child takes
those observations with it. Lever verifies the task and folder again before
returning a comparison. If the child or parent is archived, being deleted
or missing, the reply omits `evidence`. It also does so for a child with its
parent's access once that child is [independent](#promote), since no parent is
left to check it against, or once it or a thread it gave work to has changed
files in its folder, since those edits would make its answer look stale. For a
child with its own copy, an edit in the parent's folder counts too, and so does
one from an earlier task of that child. A file
changed anywhere else makes no difference. Nor does what a thread made
independent does after the assignment it was given.

For a child with [its own copy](#where-a-delegate-works) every comparison looks
at the folder in which the parent gave the work, and `folder` names it. In the
copy nothing moves unless the child does it. The assigned turn's `source` is
what Lever saw in that folder right before it began to copy, also when the child
is continued, so every change since the copy was made counts. If the folder is
gone, the comparison is unknown.

`checked` and the outer `revision` refer to the latest comparison.
`folder_changed` and `settings_changed` on each source compare its record
to that check. An absent value means unknown. A difference can make a
finding stale. Matching metadata cannot establish what the child
read or whether the conclusion still holds.

- Lever reads the root repository’s Git HEAD, including a loose or packed
  branch reference. A plain folder, a linked worktree or an unsupported
  reference can have no revision.
- Lever compares a digest of names and metadata in a folder the person
  owns. It skips the home directory itself, the filesystem root and
  world-writable roots. It skips Git internals, never follows symbolic
  links and reads no project file contents. A different device, a read
  failure or a scan past 16,384 entries, 32 levels or 250 milliseconds
  leaves the comparison unknown. Each prompt to a child with a task waits for
  the background project check, including the Git reads and the bounded
  scan. Up to three of the eight project workers can compare tasks for
  the drawer. If the check cannot run, the reply has no `checked` time.
- Lever compares file metadata for its own settings separately. Neither
  the settings values nor file names, command output, answers or images
  are part of the observation. It grants no new Share. Open the recorded
  turn to inspect what its harness reported.

#### `recheck`

The surface socket accepts
`{"op":"recheck","thread":"t-abcdef012345","task":"task-id","text":"Does the
retry limit survive a restart?"}`. Lever verifies the child, task and parent
before it accepts the message. The request takes text only, and a `request` ID
as [`send`](#send) does. If the child is busy or its task is still open, as while
it waits for its delegates, Lever refuses it so the person
can retry. An accepted recheck starts its own turn with a new observation. The
assigned answer and the group’s return stay intact. A child with its parent's
access can be rechecked while it is attached and its [evidence](#task-evidence)
isn't left out because of changed files. Lever checks the folder and access as it did for the brief. A copy
doesn't follow the project, so the drawer's text for a recheck there asks the
child to read the project as it is now and change nothing in it.

#### `delegate`

<a id="review"></a><a id="research"></a><a id="work"></a><a id="desktop"></a>

Give one to three other threads a task. The brief says what the work is: a
question, a review, a change or a check. The Agent calls the
[`delegate` tool](#the-agents-task-tools). The person runs
[`crowbar-agent delegate`](client/README.md#using-it) or sends the same fields
to the person socket, with the parent's `thread` and one of its turns. Lever
refuses that request from a process inside a thread.

```json
{"op":"delegate","thread":"t-01a2b3c4d5e6","turn":1,"key":"count","assignments":[{"instance":"work","model":"work/one","effort":"high","brief":"Save the retry count with the job and add a test.","done_when":"The recovery test passes."}]}
```

Each assignment needs an `instance`, `model`, `effort` and `brief`. Use the IDs
from [`delegate-targets`](#delegate-targets). Every other field is optional and
belongs to one assignment:

| Field | What it asks for | Without it |
| --- | --- | --- |
| `role` | A role name from `saved.roles[instance]` in the target list | The brief needs no saved instructions |
| `access` | `files-only`, `commands` or `commands-with-scratch` for [less access](#access-of-a-delegate), or `parent` when nothing less will do | The parent's access, or read-only with a reason where Lever can't match the two harnesses |
| `continue_child` | The next step in an idle child of this parent | A fresh child |
| `context` | Text to go with the brief | The brief alone |
| `workspace` | `root` for the parent's folder or `copy` for [a copy of its own](#where-a-delegate-works) | The parent's folder, unless Lever chooses a copy |
| `files` | Up to 32 files or folders the child is expected to change, relative to the parent's folder, also when it gets a copy | None named |
| `done_when`, `stop_when` | [Conditions](#assignment-conditions) | None |
| `deadline` | Agreed delivery time in UTC, such as `2030-06-01T18:00:00Z` | No deadline |
| `after` | [To start after others](#starting-after-other-tasks) of this request, by their positions | It needs no other result to start |
| `purpose` | A label for the task in both clients | The task's ID |

These belong to the whole request:

| Field | What it asks for | Without it |
| --- | --- | --- |
| `team` | A name in `saved.teams`, with one assignment per member in order | No team, even for a single role |
| `purpose` | A label for the group | The group's ID |
| `messages` | `true` lets the delegates and the parent [exchange messages](#task-messages) | They work independently |
| `earlier_turns` | `true` gives them the parent's earlier turns. Only with `messages` | No history |
| `alternatives` | `true` gives two or three [versions](#versions) separate writable copies with the same starting files | Each assignment can start on its own |
| `report` | `"group"` wakes the parent once, when all have ended | `"each"`: [each result](#when-results-return) wakes it |

A label is one line of up to 96 characters with no surrounding spaces or
control characters. Any other field is refused.

`files` leaves the child’s access unchanged. The child is told what they are, and Lever can
[warn about an overlap](#overlapping-edits) before either thread has edited
anything. Only reported edits within these paths can qualify for
[automatic integration](#integrate-copies).

The reply lists `tasks` in the order they were given. Each has its ID and
the child with the `access` and `mode` it got, what it waits for or the `refusal`.

```json
{"reply":"delegated","thread":"t-01a2b3c4d5e6","turn":1,"key":"inspect","group":"group-a","tasks":[
  {"task":"task-a","child":"t-abcdef012345","access":"commands","mode":"read-only+never","overlaps":[]},
  {"task":"task-b","refusal":"That effort is unavailable for this task. Check the available targets."}
]}
```

One that [waits for others](#starting-after-other-tasks) has no child yet and
names those tasks:

```json
{"task":"task-c","after":["task-a","task-b"],"access":"parent","mode":"ask-first"}
```

One that [waits for a project place](#waiting-for-a-project-place) includes
the limit, for example `"project_limit":2`. Without other tasks to wait for,
the receipt has `"after":[]`. Both kinds of waiting keep the same task ID
through launch or withdrawal. If only the person can let the task start,
repeating the key returns the same [`needs` field](#tasks) as the task.
The terminal shows that action first.

`why` appears when a delegate has less access than its parent and nobody asked
for that, when a continued child has less access than this thread, and when the
Agent asked for less than the person chose for the target. `overlaps` names files the child may
[share with another thread](#overlapping-edits). `copy` names the child's own copy
as on a [task](#tasks), and `left_out` in it says what the copy doesn't have:

```json
{"copy":{"copy_id":"c-review","copy_path":"/state/copies/c-review","copy_source":"/work/Book","copy_branch":"lever/c-review","left_out":["2 ignored items (target, dist)"]}}
```

If this turn used project notes, Lever refuses each read-only assignment
before creating its child. A read-only child cannot receive a brief that
may include those notes. You can give it work in a separate message that
uses no notes. Other assignments in the group can still start.
Lever checks the notes before making a copy or starting a child, including
when work has waited to start. It checks again before retrying a start and
before sending the brief to the harness.

**Saved roles.** Ask the Agent to give the work to a reviewer, or use
`"role":"reviewer"` in one assignment. The person and the Agent can
both ask for targets. The Agent calls `delegate_targets` before `delegate`.
It gets names, source paths and requirements. A read-only assignment
cannot discover or give out personal roles. The receiving harness instance
and the originating project determine which version applies. Project wins
over harness, then machine, then global. Personal files take precedence
over the four examples, including when a file needs repair.

Lever reads the selected instructions at one saved revision. It checks
access, project rules, Model and effort as for any brief. A role can rule
out a choice, never grant permission. Its text counts towards the same
64 KiB limit. Approving a request after the role changes requires another
review. A waiting task keeps its approved instructions. The task reports
the selected source, shadowed sources and revision. A returning teammate
keeps the original `team_revision` when called individually. Its role
has a separate `revision` for the instructions supplied on this task.
Delivery can remain
unconfirmed after interruption. Even when Lever supplied instructions,
whether a Model followed them is unknown.

<a id="named-teams"></a>

**Named teams.** In Lever Settings, open **Threads** and **Manage teams**.
The example `second-look` pairs a researcher and a reviewer. Both can use
one eligible Model on a single harness. There is no required subscription.
A team belongs to the giving harness's scope. A member's role comes from
the receiving harness's scope. Both use the same project and machine.

Save this as `global/teams/second-look.json` to make it your own.

```json
{
  "members": [
    {"role": "researcher"},
    {"role": "reviewer"}
  ]
}
```

To keep a particular choice, add a `target` to that member, for example
`{"role":"reviewer","target":{"instance":"work","model":"work/one","effort":"high"}}`.
Only those three fields belong in a target. Save a revision to change one,
or remove `target` to choose at assignment time. Team files contain no
access, thread IDs, transcripts or task results.

Ask the Agent to use second-look to check a claim. A skill can ask for the
same work. The Agent reads `saved.teams` in `delegate_targets`, checks for
a `problem`, and calls `delegate` with the team name, one brief per role in
order and exact, available choices. For example, the tool arguments can be

```json
{"key":"check-claim","team":"second-look","assignments":[
  {"role":"researcher","instance":"work","model":"work/one","effort":"high","brief":"Find primary sources for the claim."},
  {"role":"reviewer","instance":"work","model":"work/one","effort":"high","brief":"Check the claim against the cited sources."}
]}
```

A missing role, partial team, wrong choice or project restriction prevents
the entire team from starting. A later runtime failure still belongs to
its own task. Use a new key to give new work. Omitting `team` keeps the
ordinary single assignment and group paths available.

**Return to a teammate.** Ask to return to the reviewer from this thread.
`delegate_targets` lists the latest idle teammate for each team and role
under `saved.members`, including the earlier task, child thread and exact
choice. Return skips system experiments, so an earlier idle teammate with
the same role stays available. An individual role can also have an idle
teammate. Pass that
`child` as `continue_child` with the same `role`, instance, Model and effort.
Copy the teammate’s `messages` value to the group request. For a read-only
teammate, repeat its `access` as well. When the listing says `parent`,
leave `access` out. The child can have a narrower mode than the parent.
Requesting `access: "parent"` would require the full extent of the
parent’s current access. A single returning member needs no `team`. The task still
records the team it came from. Lever checks the current role and project
rules again. The child resumes its own session even after Lever restarts.
Use `task_result` with either task ID to inspect that assignment.

A different parent, even in the same project, gets a fresh child. A
different project, role, harness, Model or effort also requires a fresh
start. Omit `continue_child` for that, or whenever a review should be
independent. A promoted, busy or deleted child cannot take a follow-up.
Return also requires a usable session in the same folder or its available
managed copy. Removing the copy leaves the earlier result readable.
Deleting the latest child does not bring an older one back into the list.
Personal roles and teams carry no record of any of these assignments.

**Database compatibility.** A turn or queued message can store several
chosen members, each with its own access and optional earlier child. A
waiting assignment can store a role with its approved instructions.
These saved values require a [new database version](#which-databases-lever-opens).
On first use Lever opens an empty database. The old database, working
folders and definitions in the Agent's home stay where they are. A
teammate can resume only from a task in the open database.

The receipt confirms that Lever saved the assignments together with the
first turn of each child starting right away. Follow [tasks](#tasks) to see how they end. A failed launch ends
only its own task. Repeat the same request with the same key on that turn to
get the same tasks, even after a restart. A task whose child has been deleted
then has a `refusal` that says so. One that waited shows its child once it has
started, or a `refusal` with the reason if it never did. Reusing the key for a request that differs
in any field or in its order gives `invalid-request`.

**Limits.** A parent can have three attached children at work, across all its
groups. A child with a running or queued follow-up counts once. So does one that
waits for its own delegates. A task that waits for other tasks or a
project place counts too, from the request until it ends. Its child takes the same place.
[A whole branch](#passing-work-on) has a limit too. The folder
needs no Git repository or registered project. Use its real path without
symbolic links. The whole message to a child, with conditions, context and
formatting, must fit in 64 KiB. A child gets no parent history, desktop shares
or queued messages.

A request from the person counts as asking under every
[delegation preference](#harness-instances-and-settings-file). Harness and
project limits still apply. It shows no card, so Lever doesn't lower its access
quietly. If `access` is left out and the delegate could only read, Lever
refuses the request, says why and names an access to ask for. Nothing is sent.

**What can't work is refused with a reason.** Lever refuses the whole request
when

- a field is unknown, missing or malformed
- `earlier_turns` comes without `messages`, or with a `context`
- an assignment names `files` and asks for less access
- `workspace` names a folder or an existing copy, asks for a copy together with
  less access, or comes with `continue_child` and more than a copy's
  `start.revision` with a full commit ID
- an option of a copy is malformed, such as a `compare_with` that is no full
  commit ID
- one child gets two assignments
- `after` names its own position, a later one or one that isn't in the request
- `after` comes with `messages`, or in an assignment with `continue_child`
- `messages` is on and a delegate can't exchange them
- too few places are free, for this parent or in the branch
- a group with `messages` or a child to continue would have to wait for a project place
- the thread is at the last level of delegates
- nothing is left to start

Otherwise it records a refusal for one assignment and starts the others when

- the harness, Model or effort is unavailable or left out by a delegation rule
- the harness can't open the access that was asked for
- `access` is `parent` and Lever can't give it there
- `files` are named and the delegate could only read
- the child to continue is busy or doesn't match
- its copy [can't be made](#what-refuses-a-copy)
- an assignment it comes after is refused

**Continuing a child.** By default each assignment starts a fresh child. To go
on in an idle child of this parent, give its thread ID in `continue_child`,
with the same folder, harness, Model and effort. The child keeps its own
history, including the person's follow-ups, and works on where it is: in the
parent's folder or in its own copy. If that copy is missing or was replaced, Lever
refuses the assignment.

```json
{"op":"delegate","thread":"t-01a2b3c4d5e6","turn":2,"key":"restart","assignments":[{"instance":"work","model":"work/one","effort":"high","brief":"Also check the count after a restart.","continue_child":"t-abcdef012345"}]}
```

Leave out `workspace` to keep the files as they are. To review a fix in the
same Git copy, give a new key and just the full local commit ID in the copy's
`start.revision`. The same child can run a focused check with its earlier
ignored build output. For example, one assignment might be

```json
{"instance":"work","model":"work/one","effort":"high","brief":"Check your findings against this fix and rerun the count test.","continue_child":"t-abcdef012345","workspace":{"type":"copy","start":{"revision":"617e132f5300cfb39cf6fa847e7d9c666d99d77b"}}}
```

Lever keeps the folder, branch, exclusions and original `compare_with`.
It checks the last starting commit, index and files, including untracked
files outside Git's ignore rules. If the copy has edits or commits of its
own, started with uncommitted work, or an ignored file would be replaced,
Lever refuses and offers a new copy. For an independent review leave out
`continue_child` and give a new copy the new revision and the original base.
That child starts without the earlier conversation.

Wait for the update to finish before sending the reviewer a message or a
recheck, or giving work from any thread sharing the copy. Tasks waiting
on earlier work can start once the update settles.

Lever rolls back an unaccepted update when it shuts down. If a sudden
exit leaves an interrupted update, Lever keeps
the folder for inspection and refuses to run in it. Start a new child in a
new copy. Keep the files in the old copy, including its Git folder.

The returning child keeps the access it has and never gets more. Asking for its own access is
fine and any other is refused. A child with its parent's access keeps the mode
the person picked in it, as far as the parent allows now. If the two modes
differ in when they ask the person, so that no access keeps to both, Lever
refuses and the parent can start a fresh child. A busy, archived, stopped or
independent child can't take the work. After a parent cancels an assignment,
the child can stay unavailable until its harness exits or the person starts a
new turn in it. Lever never starts a fresh child in place of one it was asked
to continue.

The new task has its own ID, assigned turn, answer and return.

**Selected context.** Lever quotes `context` as untrusted JSON after the brief.
Open the child to read the whole message and the answer.

##### Trying alternatives

Ask for two or three endings to try, each in its own copy. The Agent passes
`alternatives: true` to `delegate`. The person can use
[`crowbar-agent alternatives`](client/README.md#comparing-versions).
Both use the same assignments, approvals, project limits and retry key.

```json
{"op":"delegate","thread":"t-book","turn":2,"key":"endings","purpose":"Try two endings","alternatives":true,"report":"group","assignments":[
  {"instance":"work","model":"work/one","effort":"high","purpose":"Version 1","brief":"Close with a picture of the harbor.","files":["chapter.txt"],"workspace":{"type":"copy"}},
  {"instance":"work","model":"work/one","effort":"high","purpose":"Version 2","brief":"Close with the last ferry time.","files":["chapter.txt"],"workspace":{"type":"copy"}}
]}
```

Each assignment gets a fresh writable thread. Leave out `workspace` for a
copy of current work. For another starting point use the same `copy` start
and exclusions throughout. Leave out `after` and `continue_child`. Sharing
the project folder and accepting less access would change the work. If
the project lacks room for all the versions together, Lever refuses the
group before ordering copies. Try again when places open. An ordinary
assignment can still [wait for its place](#waiting-for-a-project-place).

Lever checks all the prepared copies before giving out a single brief.
It compares the paths, file modes and bytes of every copied file, including
untracked files and any ignored settings the harness needs. For Git it also
checks the source revision, branch tip, starting reference and staged files.
The copies have distinct identities and can have different branch names.
Each file check has 20 seconds per version, separate from the
[copy deadline](#what-refuses-a-copy). If any version cannot start,
a check times out or the checks disagree, no assignment starts and
Lever releases the unused copies. For a large project,
try leaving generated folders out of every copy with `exclude`.
Ordinary copy exclusions and access rules still hold. A copy keeps edits
apart. A child with Full access can still reach the original.

The receipt and task rows keep `copy.alternative` with the project,
source and working folder identities, the common `basis`, observation time
and, for Git when available, `source_revision` and `start_revision`. Lever
keeps the observation of the source with each assignment. It saves a
fingerprint of each starting path, including directories, with the group
in its own database.

To revise one version, send a message in that child or continue it in a
new assignment without `workspace`. Its starting point stays fixed. A
different starting commit needs a fresh copy.

##### Where a delegate works

A delegate shares the parent's folder, gets its own [project
copy](#create-project-copy-project-copies-cancel-project-copy) for edits and
builds or tries a [system experiment](#system-experiments). For example, an
assignment can hold

```json
{"instance":"work","model":"work/one","effort":"high","brief":"Review the change since lever-base and run its tests.","workspace":{"type":"copy","compare_with":"40dade2f1c0b7a6e5d4c3b2a19087f6e5d4c3b2a"}}
```

| `workspace` | Where the delegate works |
| --- | --- |
| `{"type":"root"}` | In the parent's folder, also where Lever would choose a copy |
| `{"type":"copy"}` | In a new copy of the project folder that holds the parent's folder, with its files as they are now, uncommitted and untracked ones included. `start`, `base_ref`, `start_from_origin`, `branch` and `exclude` mean what they do for a [launch](#launch-thread). `compare_with` adds [a commit to compare with](#create-project-copy-project-copies-cancel-project-copy) |
| `{"type":"copy","start":{"recovery-point":{"thread":"t-book","turn":3}}}` | In a new copy of the files saved before turn 3 of `t-book`. The point must belong to the folder the parent would copy. The child receives the saved files only if the harness settings and the files that enforce its limits still match. |
| `{"type":"system_copy"}` | In a disposable [system copy](#system-experiments) owned by the new child |
| Left out | In the parent's folder, or in a copy that Lever chooses |

###### System experiments

Give a fresh local delegate `"workspace":{"type":"system_copy"}` to try a
system change. Leave out project files and group messages. The assignment
must be allowed to edit. When Lever asks about an eligible single assignment,
the person can also choose **Root in a system copy** in the drawer or
**Allow in a system copy** in the terminal. Lever checks the
choice again before starting, including for a task that waits.

A saved role must fit the child’s read-only access to the project.
A role that requires edits to project files cannot run in a system copy.
The task keeps the role and the copy owner. Start a fresh assignment to
use that role again.

Lever opens a verified read-only session for the child. Before sending the
brief, it creates a [system copy](../libs/crowbar-actions/README.md#copies-of-the-system),
checks the child owns it and runs a short command there to verify isolation.
If a check fails, the brief stays unsent. Lever makes one copy at a time
and waits up to the action timeout if someone else is making one.
If a child needs another start, Lever checks its copy and isolation again.
While the parent reopens its session or changes Model or access, the next
step waits for Lever to confirm access. If the brief is still unsent, Lever
checks the same copy and its isolation again before sending it. Lever
also repeats a selection check that succeeded during the wait. It never
repeats the child’s command or the protected ask. The child gets only
`system_copy_run`, `system_copy_changes` and `system_copy_apply` from
Lever, bound to this copy. The command runs as root inside the copy,
offline and without home files. It uses real disk space and time. The
assignment cannot become independent or give work to another thread.
After it ends, you can ask the child about the result with read-only
access. It cannot use the copy tools again. Give a new assignment to try
another change.

To ask to apply files, choose eligible paths under `/etc` and the digest
from `system_copy_changes`. Fulcrum shows the copy, files, text and
permissions in a protected prompt over the Agent. Keep the Agent visible,
uncovered and large enough for the prompt. Only the person's yes can allow
the selection, even with an allowance for acts as root. A refusal leaves
the files alone. After a yes, Lever checks the live assignment, access
and exact selection again.
The helper checks the original files before changing any. A stale selection
needs a new review.

Stop cancels a wait for the copy store or withdraws an open ask. An
application already under way may finish. On interruption or restart,
Lever checks the helper's record for that attempt, owner and selection.
If the helper is still starting, Lever waits for it. It never repeats
the act. Resume can start an experiment only when its brief was never
sent and no files were selected or applied. Otherwise, return the saved
results and start a new assignment for another experiment.
`tasks` shows the copy ID and owner, the selection and what the helper
confirmed. Under **Copy a terminal command**, choose an action to put its
whole command on the clipboard. Paste it into a terminal to run it.
If the result is uncertain, check `crowbar system-copy applied`.
`crowbar system-copy undo RECORD` asks to restore files that still match.
Programs may already have acted on them.

Lever leaves the copy for review when the task ends or the child is
deleted. The task shows what Lever kept at the time. Check what remains with
`crowbar system-copy list`, review with `crowbar system-copy changes ID`
and remove it with `crowbar system-copy discard ID`. Discard leaves any
files already applied to the real system in place. Applying files yourself
from a retained experiment still needs your own yes at Fulcrum's ask.

###### Project copies

**When Lever chooses.** A fresh delegate that can write, and for which nobody
chose, gets a copy of current work in two cases. `why` in `copy` names the one
that applied.

- The project starts work in copies, and the parent works in the project's own
  folder.
- One of its `files` is also expected to be changed by another delegate that
  would share the folder, or was changed by or given to another thread at work
  there. The parent's own work and that of threads above it don't count. `why`
  names the other thread only if this one may know of it.

A change and the task after it that checks it stay together. If neither has a
`workspace`, both share the folder in both cases. A change without one also
stays in the folder if its check is given the folder or asks for a copy of
current work. That copy is made after the change and has it.

Lever chooses one only when the parent works at the root of the folder that
would be copied and no refusal below is certain already. Nor does it when the
parent works in a copy of one project but belongs to another, which happens when
that copy was added as a project. Asking for a further copy is then refused.
Otherwise the delegate shares the folder. So do several delegates whose `files`
nobody named. Lever doesn't read briefs to find out. It decides once, before a
card shows, and a thread that begins to edit later changes nothing.

**Making the copies.** Lever makes the copies for delegates that can start
right away before saving the group. The request holds their parent and branch
places meanwhile. The same request again gives `working`. Lever checks the
folders, limits and settings again, including any harness that can take work
because another project place opened. Up to three copies are made at once.
A note in the parent's turn says that they are being made. An Agent's call has
about 200 seconds for all of it, the card included. If a copy fails or takes
too long, Lever refuses that assignment and those that depend on it.

Stop, a lost connection or the end of the turn before Lever saves the group
ends the request. No task is saved, nothing is sent and unused copies are
removed.

For a task that waits for [earlier results](#starting-after-other-tasks) or a
[project place](#waiting-for-a-project-place), Lever saves the source folder
with the task. It checks the same folder again when the task can start,
even after a restart. Adding a subfolder to the project leaves the source
and the paths you excluded unchanged. If a place fills while Lever is making
or checking the copy, Lever releases the unused copy and its branch name.
It makes a fresh copy even if the place reopens before that work ends.
If a task waiting for a project place needs a branch still held by a
copy Lever is removing, Lever checks again after the removal.
A copy of current work includes the files in the source folder at that
time. You can still
[withdraw the task](#withdraw-task) while Lever makes its copy. Lever removes
the unused copy. If the copy can't be made,
the task and those that depend on it can't start. **Lever never starts a
delegate in the folder in place of a copy.**

**What the child has.** It starts at the root of the copy and is told which
folder the parent works in below that. It is also told what the copy was made
from, what it lacks and how to see its own changes. Like a child in a shared
folder, it is told to read a file again before editing it, since the person and
its own delegates may change the copy too. A copy has no ignored files
and no build output, so a first build takes longer. The project's [setup
actions](#setup-during-launch) don't run. The child gets their names and
commands with its first brief and can run one if the work needs it.

A copy is no limit on access. It keeps edits apart, and a child with Full access
can still reach the project. An edit there that its harness reports is named by
its full path. Lever doesn't see what a command of the child changes there.

**Seeing the changes.** A delegate's Git copy has its first files as
`refs/lever-start`, untracked ones included. Run in the copy, this shows every
file that differs between then and now, also what the child staged or committed.
The command adds changed and new files to a temporary index and uses a
temporary object store so inspection leaves the copy’s Git files alone.

```sh
(d=$(mktemp -d) && trap 'rm -rf -- "$d"' EXIT &&
  export GIT_INDEX_FILE="$d/index" &&
  git read-tree $(git rev-parse -q --verify HEAD) lever-start &&
  git update-index -q --refresh &&
  git ls-files -moz --exclude-standard --exclude="${d##*/}/" >"$d/new" &&
  export GIT_OBJECT_DIRECTORY="$d" &&
  { test ! -s "$d/new" || git --literal-pathspecs add --ignore-errors --pathspec-from-file="$d/new" --pathspec-file-nul;
    GIT_ALTERNATE_OBJECT_DIRECTORIES=.git/objects git diff --cached lever-start; })
```

An error above the diff names what Git could not read, such as a nested
repository without a commit. A fatal error means the diff is incomplete.
The diff leaves out new files that Git ignores and nobody committed.
For a nested repository or submodule, it shows at most which commit
it is at. Git reads the settings in the copy's
`.git`, which can name programs to run and which the child can change. So
trust the command as far as you trust the child, like any other command in its
copy.

`git diff lever-start` alone shows files that Git never tracked as deleted. With
`compare_with`, `git diff lever-base lever-start --` shows the work as it was
given, new files included. After an update, `git diff lever-previous lever-start --`
shows just what changed since the previous revision. Each distinct revision
moves `lever-previous` to the last `lever-start` and leaves `lever-base` in
place. Giving the same revision again keeps both comparisons.
A copy has no history from before it was made, so
`git merge-base main HEAD` works only in the project. Files over 64 MiB, and
everything past 256 MiB of edited and untracked files, stay out of
`lever-start`. `left_out` names them as too large to compare. A copy of a plain
folder has none of this. Compare the two folders.

**Bringing work back.** [Compare and keep selected changes](#integrate-copies)
from one or more copies. A check in a copy proves only the copy. Run the
relevant check again in the original folder. Archiving, deleting or making a
child independent leaves its copy in place. The person can [remove a finished
copy or a group’s copies](#review-copies-remove-copies) or choose
[how long to keep integrated copies](#copy-storage-set-copy-retention).
Lever clears a delegate’s unused copy if no task took it.

**From a copy.** A thread that works in a copy gives work like any other. Its
delegates share that copy or get a copy of it. `copy_source` stays the original
project folder, and `compare_with` can name a commit of that folder or of the
first copy. The new copy goes on working after the first one is gone.

##### What refuses a copy

A limit that holds in the project has to hold in the copy too, and the copy may
give a harness nothing to follow that the project doesn't. Where Lever can't
make sure of that, it refuses the copy and says why. Working in the folder
always helps. The last column says what else does.

| Refused when | What else helps |
| --- | --- |
| The delegate could only read | |
| The parent works in a copy of one project but belongs to another | Give the work from a thread of the project that the copy was made from |
| The parent's folder is in no project, or the project's folders are missing | Add it as a project, or restore the folders |
| The parent has less than Full access and works below the folder that would be copied. The child would start above it | Give the work from a thread at the root |
| The parent's folder, or one between it and the copied root, has its own `.git`, such as a linked worktree or a submodule | Add that folder as a project |
| The copy would lack the parent's folder or have it empty, because it is ignored, excluded or not in the chosen `start` | Leave out `start` or `exclude`, or add the folder as a project |
| A settings file that can limit the harness is a link or is named in `exclude`, or it lies where the copy wouldn't get it: above the project, or in a subfolder that the parent works in | |
| A script or plugin that those settings name is a link or is named in `exclude`, or its path leads out of the folder through `..` | Name a file inside the folder |
| Such a script has a [sensitive name](#create-project-copy-project-copies-cancel-project-copy), as `.env.sh` or one in `secrets` does, and isn't committed or was changed since | Give it another name, or commit it |
| The harness would follow a file above the copy that it doesn't follow in the project | |
| A deny or ask rule names a path in the folder, in the project's settings, the person's own or managed ones, or such a file can't be read | Write the rule without the folder's path |
| A sensitive variable of the harness decides where the person's settings are, such as `HOME` or `CLAUDE_CONFIG_DIR`, or holds them, as `OPENCODE_CONFIG_CONTENT` does | Make the variable a plain one |
| The chosen `start` has other harness files than the folder | Leave out `start` |
| `compare_with` is in neither the folder nor its project | Fetch the commit |
| The files keep changing, something in the folder [can't be copied](#create-project-copy-project-copies-cancel-project-copy), or no space or time is left | Try again, or use `exclude` |

- **The same limits apply.** With current work or a Git revision, a copy
  gets the settings that can limit its harness from the parent's folder
  even when Git ignores them. That includes the scripts and plugins the
  settings name. A recovery point must already contain those files, with
  the same contents and permissions to run. Lever refuses a point that
  lacks one, even when Git ignored it. Choose current work in that case.
  With an earlier start, other files the harness follows in `.claude`,
  `.codex` or `.opencode` and `.mcp.json` must match too. For a parent
  with Full access that counts only in a folder whose settings name hooks
  or plugins, or that has plugins or tools of its own.
- **What Lever can't find.** Paths are found when a rule spells them out, or
  begins with `~/` or `$HOME`. Lever doesn't find a pattern for a folder above
  the project, a path through another link or a full path in Codex's own rules.
  Such a rule may not hold in the copy. A script is found when a command names
  it from the project or from the folder of its settings file, with quotes and
  escapes read as a shell reads them. Lever doesn't find a name that a command
  puts together, a file named from a folder that the command changes to, a whole
  folder of scripts, or what a script itself uses. When Git ignores such a file,
  the copy lacks it, and the reply lists it with the files left out. A script
  above the project that a command reaches with `cd ..` isn't in the copy either.
  A file with a sensitive name, such as `.env`, that a hook names is left out
  and listed too, or stays as it was committed. A hook that only protects it
  works as before. One that reads its rules from it can do less in the copy.
  Lever knows a script by its `#!` line or an ending such as `.sh` or `.js`, and
  a link only by its ending. Permission to run doesn't count, so a compiled
  program with a sensitive name is left out and listed too.
- **OpenCode** follows its settings, agents, plugins and tools in every folder
  above the one it works in, and Lever keeps copies below your home folder. With
  an `opencode.json` or such an `.opencode` folder right in your home folder, a
  project outside it gets no copies for OpenCode. What lies in OpenCode's own
  configuration folder doesn't matter here.
- **Codex** treats a delegate's copy as it treats the project, and Lever changes
  nothing in your Codex settings for that. In a project that Codex was never
  told to trust, a delegate's copy gets `AGENTS.md` and none of the project's
  Codex settings, rules or hooks until Codex trusts the project folder. Hooks
  you reviewed for the project count in its copy. If the copy lacks one or has
  another version, the turn fails before anything is sent.
- **Claude Code** takes a project's allow rules only in a folder you trust, so a
  delegate in a copy may ask more often. The deny rules hold. A tool server you
  turned off for the project, or for a folder the work was given from, is off in
  the copy too. Lever changes nothing in your Claude Code settings for that. If
  it can't read them, or the harness's own arguments give `--settings` as a file,
  the turn fails before anything is sent.
- **Antigravity** is held to the rules in `antigravity-cli/settings.json`,
  `config/config.json` and `config/projects`, and to the hooks and plugins in a
  project's `.agents` folder. A project listed in `config/projects` with a deny
  or ask rule gets no copies for it. Lever doesn't see a permission preset saved
  for one project. This follows the CLI's documentation and its program, and was
  not tried with an account.

##### Waiting for a project place

Parents in the same registered project share one limit, including children that
give work from their own copies. A different project has its own places. A
thread outside a project still has its parent and branch limits. If the
folder belongs to several projects, choose one or **No project** in the
parent before giving work. The folder's delegation rules still apply in
either case. Removing a project from the list keeps its existing threads,
limits and waiting work together. A copy approved before removal can still
be made from the same verified folder. Existing threads, even those in a
copy, cannot request new copies of a removed project. A new thread in
that folder stays outside the removed project. When a missing folder
returns, Lever can verify it even before the project list refreshes.
Lowering the project limit leaves work in progress alone.

Work for a [goal](#project-goals) joins this same queue. A refusal never
joins it. The goal keeps the revision that authorized each assignment.
Editing the wording preserves its place in line. Correcting or stopping
one goal cancels its pending starts, leaving the other goals and
independent parents in order. Resuming the goal starts nothing.

A delegate waiting only for its own delegates frees its project place so
they can start. It needs a place again to answer with their results. Lever
considers waiting starts first, then checks that a place is free before
starting the answer. Both clients show the limit while the delegate waits.

Lever checks the request and gets any required approval before it records
work. A fresh assignment that fits its parent and branch can wait for a
project place. It has a task ID and no child yet. It never enters the queue
of messages to a thread. A group that exchanges messages or
[tries alternatives](#trying-alternatives) needs places for all its
members together. A request to continue a child needs a place for
that child right away.

As places open, Lever considers ready tasks in the order it saved the groups,
then in request order. An unmet prerequisite or a task that needs the person
doesn't hold up the next eligible task. A task held for a decision leaves
room to resume the work it depends on. To resume or send an assignment
again, the parent must still be in the project that accepted it. The
order survives restart. Even an older saved order needs a place when
it comes due. A change of settings or parent access can end a waiting
task even while the project is full. At launch Lever checks the project,
folder, parent, delegation rules, access, harness, Model and effort again.
Lever makes any approved copy when the task can start. Just before sending
the first prompt, even on an automatic retry, Lever checks that the parent
still belongs to the project that accepted the work. If the work no longer
fits, it ends without sending a prompt and the next task can take the place.

Use [tasks](#tasks) to read the reason. [Pause the group](#pause-group-and-resume-group)
to keep the assignment in place. [Stop the waiting task](#withdraw-task)
or [stop its group](#stop-group) to withdraw it before it starts. A late check can't launch
work that has been stopped. Repeating the same request with its original key
shows the same task, including its child if it has since started.

##### Starting after other tasks

An assignment can wait for others of the same request. `after` names them by
position, counted from 1, and each is listed before it, so that no order runs in
a circle. The Agent can give two checks and a summary of both like this:

```json
{"key":"facts","report":"group","assignments":[
  {"instance":"work","model":"work/one","effort":"high","purpose":"Check the API","brief":"List every call and what it returns.","access":"commands"},
  {"instance":"work","model":"work/one","effort":"high","purpose":"Check the tests","brief":"Say which calls have no test.","access":"commands"},
  {"instance":"work","model":"work/one","effort":"high","purpose":"Write the summary","brief":"Write docs/api.md from both checks. If one is incomplete, say what is missing.","after":[1,2]}
]}
```

Lever checks that assignment with the others. If the person has to approve the
request, one card shows all of it, with the order. Lever saves the task as
`starting`, without a child. The [task](#tasks) lists what it waits for in
`after`. Once each of those is `done`, Lever starts it as soon as it has a
[project place](#waiting-for-a-project-place). No Model has to stay at work
for this, so the parent can finish its turn.

`done` means that the task's turn ended well. Lever can't tell whether an answer
is right or complete. A brief should say what to do if it isn't.

| A task it waits for | The task that waits |
| --- | --- |
| Is done, like all the others | Starts once a place is free |
| Failed, was stopped or never started | Ends at once as `failed`. `error` names that task |
| Was interrupted, and the person can [resume it or send it again](#recover-tasks) | Waits for that decision |
| Was interrupted for good, such as a child with its parent's access | Ends at once as `failed` |
| Was interrupted, and the turn that answers [the child's own task](#passing-work-on) read that result | Ends at once as `failed`, so that the answer doesn't wait for it |

Such a failure ends only what comes after it. The others go on and report. No
prompt was sent, so `prompt_sent` is false and the parent can give the work
again. Giving the failed task again starts nothing that ended because of it:
give both in one request.

**In a copy.** Where the task works is decided with the request. [Its
copy](#where-a-delegate-works) is made when it is due, from the parent's files
at that time. A change that an earlier task made in its own copy isn't among
them. Without a `workspace` a change and its check share the folder. The child
is told which earlier tasks worked in a copy and where. If the files keep changing while a
thread that can write works in the folder, Lever tries again after 2 and 8
seconds and then every minute. With nobody at work there, the third such try
ends the task. So does any other reason why the copy can't be made, or a parent
that had Full access when Lever began to copy and has less when it is done.

**What it gets.** The brief stays as approved. The child's instructions also
hold up to 16 KiB of each answer from the tasks it waited for, and the files
that a child with its parent's access changed, together with those of the delegates
under it. They are quoted as untrusted evidence. `truncated` marks an
answer that was cut. A completed task that returned no text has an empty
`answer`. The `note` field explains why Lever withheld an answer. A missing
answer without a note means the thread was deleted. For longer answers,
have the first task write a file and name it in the next brief. The parent
still gets each result as usual.

**What Lever checks again.** The task starts with the access, harness, Model and
effort in the receipt, never with others. More access in the parent since then
adds nothing. The task ends as `failed`, with the reason, when by then

- the parent has less access than the work was given, a mode Lever doesn't know
  or a harness that is off, or the parent itself has more than a thread above it
- work like this would now need the person's approval, and nobody gave it
- the parent's folder is another one, even at the same path
- the harness is off or signed out, or its policy forbids the access
- the Model or effort is gone, or a delegation rule leaves the harness out
- Lever can't read its settings

It never asks the person at this point. The parent can give the work again.

**When it is ready but waits.** Both clients say **Ready to start** while

- a turn of the parent begins, or its Model, mode or session is changing
- Lever still compares the folder after a task it waited for
- Lever checks the harnesses or reads the harness's Models or efforts. It reads
  them by itself when a change of settings made it forget them.

While Lever makes the task's copy, both clients say **Preparing its copy**.
If files keep changing, Lever pauses between attempts. Other work can take
the place during a pause and keep it when Lever tries again. Both clients
show **Preparing its copy** through the folder check while a place is free
and show the project limit when the project fills.
Those waits pass by themselves. In the following cases only the person can
let the task go on. The [`needs` field](#tasks) says how.

- The parent has a [move to another harness](#moving-a-parent) that is neither
  finished nor cancelled.
- Lever can't confirm the parent's access yet. A Codex parent whose access the
  person changed between turns confirms it in its next turn. Results stay with
  Lever until then too, so nothing wakes that parent before the person writes.
- Lever ended before it could save all of a Stop of the parent. Nothing starts
  until the person writes to it.
- The harness's sign-in is locked with the keyring.
- The parent is a child whose own task ended early, because its harness stopped or
  Lever restarted. The tasks it gave start once the person resumes that task. A
  child with its parent's access can't be resumed. The person can still send
  interrupted work in the group again. The group's other tasks then start as usual:
  at once when nothing else in it is interrupted, otherwise when that work has
  ended. Closing the group ends them.

The check of the folder, the reading of the Models and that of the efforts are
each tried up to three times. The first begins at once. The others follow 2 and
then 8 seconds after one that brought nothing. Then the task ends with the
reason. A harness that starts and never answers has no time limit. Stop the group
to end that.

**Under a delegate.** A child can put the work it gives in order at every level
where it [can give work](#passing-work-on). A child that can only read gives reading
in order. The level counts when the work is given, not when it starts. A task
starts even if every place in the branch is taken, since it has had its own from
the request on. A task that waits for a child that gave work to others starts once
that child's whole task is done. A child [made independent](#promote) keeps the
tasks that wait under it, and they count under it from then on.

**Stop.** Stop on the parent or on any thread above it, a [group Stop](#stop-group),
Stop all and archiving stop a waiting task at once wherever they cancel the report
of its group. The
parent's `cancel_task` with its ID stops that task and ends those after it. Its
outcome still returns. In a request to a parent that is already stopped, the tasks
that wait are stopped too, since no report would follow. The parent keeps its
folder while a task waits.

**After a restart.** A waiting task isn't interrupted, since nothing of it began.
It starts or ends as above, without a decision from the person. A copy that Lever
was making for it is removed and made again. Its result stays
[on hold with the others](#when-results-return). [Closing a held group](#recover-tasks)
ends the tasks that still wait in it.

The [checks of an order](tests/in_process/service_in_process/thread_actions/work/order.rs)
use a harness in the test. The [ordered groups](tests/suite/codex/groups/order.rs)
run Lever and a scripted Codex app server as programs, also over a restart. One
of them runs the real Codex CLI. The [branches](tests/suite/codex/nested.rs) do
the same for an order that a delegate gave, and [real programs](../docs/development/lever-nested-delegates-2026-12-25.md#an-order-under-a-delegate)
have run one too.

#### Access of a delegate

<a id="review-tools"></a>

An ordinary delegate uses the person's tools for that harness. The same
access rules apply in the parent's folder and in [a copy](#where-a-delegate-works),
including when the parent works in a copy itself.

| The parent now | A delegate on the same harness | On another harness |
| --- | --- | --- |
| Has Full access | Full access | Full access |
| Has Auto | Auto | Auto where supported. On a harness without Auto, Full access with permission, otherwise read-only or refused |
| Has any other mode Lever knows, or plans | Exactly that mode | Read-only |
| Has access Lever can't confirm | Refused | Refused |

Auto carries between Claude Code, Codex and Antigravity. On Codex it means
exactly `workspace-write+automatic`. On a harness without Auto, such as
OpenCode, Lever first asks to give delegates Full access. Nothing will
review that work. Until you answer, the work waits. Declining starts
nothing. Permission lasts across restarts while this thread stays in
Auto. A fork, Side or child gets no permission from the parent. A child
given Full access this way can give others Auto or read-only access. Your
delegation settings still apply. A policy that forbids Auto never gives
a delegate Full access.

Full access includes the network, commits and files elsewhere. In Ask first the
child asks the person, in its own thread. From other modes the harness must be
the same, because Lever can't compare one harness's modes with another's. Two
accounts of one harness count as the same, also for a mode that the other
instance doesn't list. If a policy on this machine forbids an instance the mode,
the delegate can only read there. If it forbids that too, the assignment is
refused. The target and the receipt say so. Lever reads the policy with the
Models. A delegate whose policy has become stricter since then stops before its
brief is sent. A generic ACP instance counts as the same only as itself, and it
has no read-only session, so there the assignment is refused. Rules in a
harness's own settings limit that harness only. A delegate on another harness
does not follow them, and could read or change what they keep from the parent.

An assignment can ask for less with `access`. Lever then opens a
[read-only session](#read-only-sessions) with exactly these tools, or refuses:

| `access` | What the child can do |
| --- | --- |
| `files-only` | Read files without running commands. OpenCode and Antigravity offer only this. Claude Code can narrow to it. |
| `commands` | Also run commands offline that change nothing, for example to inspect a Git diff. Codex offers this. |
| `commands-with-scratch` | Also write private temporary files under `$TMPDIR`, for example for test output. Claude Code offers this where its command sandbox works. |

A read-only delegate gets no shares, project notes or root allowance.
It gets [task messages](#task-messages) when its group exchanges them and,
on Codex and OpenCode, the [task tools](#the-agents-task-tools) to
[pass work on](#passing-work-on). For a [system experiment](#system-experiments)
Lever offers only the three copy tools during the assignment and refuses
promotion. A harness can still send the brief and what it reads to its Model
provider. The read-only choice follows the child through follow-ups, restarts
and [promotion](#promote). If the harness can no longer open it, the message
stays unsent.

What follows is about a delegate with its parent's access:

- **While it works.** If the parent tightens, plans or moves so that the
  delegate would have more, its work stops with a note and the task ends as
  stopped. The person can lower the parent's mode at any time, also while a
  delegate works. A mode chosen for a move counts only once the parent has
  moved. Between turns the person can pick a stricter mode in the child's
  message box or with `/mode`. Lever remembers the choice through a temporary
  limit from the parent. A wider choice than the parent allows leaves the
  current mode selected and shows the reason.
- **Windows.** The child has [its own workspace](#the-agents-workspace). It
  opens apps there and uses its own windows as any thread with its access can.
  For the parent's or the person's windows it needs a share of its own.
  Stopping the child or lowering the parent's access ends its waits and
  withdraws a request to open an app. The person can choose **Visit** or
  **Bring here** on the assignment in the drawer or ask the parent to do
  it with [`task_workspace`](#the-agents-task-tools). The window stays the
  child’s wherever it goes. The parent needs a share to see or use it.
- **Its own grants.** The parent's shares and root allowances stay with the
  parent. The child asks the person for its own.
- **Project notes.** The child can look up its [project's notes](#project-notes)
  and, when the person started the turn that gave the task, suggest one.
- **A shared folder.** Lever locks nothing and undoes nothing. The child is told
  to read a file again before editing it and to keep changes it did not make.
  The parent checks the result before relying on it. Lever
  [warns about overlapping edits](#overlapping-edits) in the meantime.
- **Files it was told to leave alone.** A brief can say to leave the project as
  it is. That is an instruction and not a limit. Lever doesn't interpret the
  brief. It shows the person and the parent every
  [file that changed](#files-that-changed). Ask for less access when the work
  must not be able to change anything.
- **Interrupted work.** Lever can't know which edits were made, so it offers
  the saved results and never sends the brief again.

For every delegate:

- **Passing work on.** The child can [give part of its work to
  others](#passing-work-on). It can't launch an independent thread, message, stop
  or read other threads, change its project's settings or run the project's
  actions. Lever refuses those tools and the same requests from a terminal in
  the thread. The exception is [task messages](#task-messages) in a group that
  exchanges them. The harness's
  own helpers run inside the child's session and access. They can't give work.
- **Stop.** Stop on the parent, on the child and Super+Escape end the work, and
  with it all work the child gave to others. Siblings keep working.
  Files already changed stay as they are.
- **Independence.** After [promotion](#promote) a child with its parent's access
  keeps the access it has, and the parent's no longer limits it. If Lever
  can't compare its mode with its parent's any more, or no mode keeps to both
  when they [differ in when they ask the person](#set-mode), the child
  asks first from then on. A Codex child then also only reads, until the person
  picks another mode. A read-only child stays read-only. A thread that began as
  a child can give work to others and still can't launch an independent thread,
  message, stop or read others, change its project's settings or run the
  project's actions.

##### Passing work on

A child gives work with the same tools and requests as any parent. The person
can do it for a child too, with `crowbar-agent delegate CHILD TURN`. A result
returns to the thread that gave the work, never further up by itself.

The **originating thread** is the first one upward that is no attached child. Its
delegates are at level 1, theirs at level 2. Two limits hold together, and the
smaller room decides:

| Limit | Counted | Where it is set |
| --- | --- | --- |
| Three children at work | Under each parent | Fixed |
| `active`, 8 by default | Under the originating thread, at every level | [Lever Settings](../apps/lever-settings/README.md#pages-and-live-sync) |

`levels`, 3 by default, says how deep a branch can go. At the last level a thread
can still read and cancel work it gave before. With 1, no delegate gives work to
others. A child counts once however many tasks and turns it has. It counts while
it works, has a queued message or waits for its delegates, and not once its task
has ended and it is idle. A task that [waits to start](#starting-after-other-tasks)
counts like a child at work, in both limits. A child made independent no longer counts, and its own
delegates count under it. Lever counts when it saves the work, so of two requests for the last
place only the first gets it, and the other is refused with the numbers. Lowering
a limit stops nothing. New work waits for the count to fall below it. Follow-ups
and resumed work need a place too, whatever the level. Returning a held group starts
nothing, so it needs none and frees the places of its tasks that wait.
A result that comes back needs no new parent or branch place. It can wake
the child even when both limits are full. A delegate that yielded its
[project place](#waiting-for-a-project-place) needs one again to answer.
Both clients show when the project limit holds up that turn.

- **Access.** A delegate never has more than any thread above it. If one of them
  gets less, Lever stops the work below that no longer fits and lowers what is
  idle. While one of them is archived, gone, in another folder or in a mode Lever
  can't compare, a delegate below takes no message and no other mode. Restore that
  thread or make the delegate independent. A thread that can only read gives work
  that can only read, and no more than its own limit. On Codex and OpenCode its
  session has the task tools when a level is left. Claude Code and Antigravity
  can't offer them in a read-only session, and the delegate there is told so.
- **The answer.** The child can keep working or end its turn to wait. Its task
  stays open, and each result wakes it as it would any parent. The person's queued
  messages go first. The report says when no more is to come, and the answer to it
  goes to the parent. A follow-up by the person can read the same results, but
  doesn't answer the task, so the report still comes.
- **Interrupted work below.** It waits for the person, and so does the child's answer
  until the turn that answers the task has read each interrupted result with
  `task_result`. In a group that reports together, reading them also releases the
  other results. They come in one report when the last one ends. A task that
  [waits for the interrupted one](#starting-after-other-tasks) ends without
  starting then, and so does all that comes after it. After a restart the
  finished results wait as well and have to be read too. Once nothing else is due, the
  answer goes to the parent. What the person brings back later reaches the child and
  doesn't change its task. The notice, the report and the `note` in `task_result` say
  when the answer waits and name the tasks to read. A child whose turn has ended then
  shows **Waiting for you** in the thread list too. If Lever restarts before work
  that was brought back later has reached the child, that work is on hold in the
  child's thread until the person decides again. The thread list shows
  **Result on hold** even after the child's task ends. The same mark appears on
  a thread you started. In the drawer, use the **on hold** count to reach the
  thread that gave the work. Reading an interrupted task lets the child
  answer its parent, but the decision to resume that task or return what it
  saved is still yours. If another task must finish before either choice
  is available, the mark waits for it. The mark clears when nothing else
  waits for your decision.
- **Questions.** A request waits in the thread that asked. Each row above it says
  **Waiting for you**. The [card](#the-agents-task-tools) for giving work shows in
  the thread that gives it, at every level where the setting asks for one.
- **Stop.** Stopping a task stops everything given under it. When the parent's
  Agent cancels it, a follow-up the person sent to the child goes on, keeps the
  work it gave and hears of it. If the person stops the last work a child waits
  for, its task ends as `stopped`, because the answer it has is unfinished.
- **Loops.** Only a child's own parent can give it more work, and a thread can't
  give any to itself or to one above it. An [order](#starting-after-other-tasks) stays
  within one request.

##### Files that changed

Lever records what a child with its parent's access changed. A task carries it
as `changes`, once there is something to show:

```json
{"changes":{"reported":["worker/jobs.rs"],"reported_count":3,"unattributed":["Cargo.lock"],"unattributed_count":1}}
```

`reported` are files the child's harness said it changed. `unattributed` are
files that differ since the child began and that no thread working beside it
reported while it worked. A command, the person or another program changed
them, and Lever can't tell which. Each list names up to eight files, from the
task's folder or the root of the child's copy, and the count covers them all. A
file outside it has its full path. A
file is left out when the task's `overlaps` already say that it changed. The
drawer and `crowbar-agent tasks` say it in a sentence each:

- Changed `worker/jobs.rs` and 2 other files.
- `Cargo.lock` changed while this thread worked. Lever can’t tell who changed it.

`alone` is `true` when the child has its own copy and no other thread was in it
by the time of the comparison. Then `unattributed` most likely names what the
child's commands changed, so the person reads one sentence for both lists:
Changed `worker/jobs.rs` and 3 other files. The parent's results still list
such files as `unattributed`, since the person or another program could have
changed them.

A task without `changes` can still have changed files. Lever compares folders
only inside a project, and skips ignored, generated and sensitive files. For a
child in a copy, its own or its parent's, it compares that copy alone. The
lists can change after the task has ended: the child's harness can report an
edit in a later turn of its own, once background work ends. The file is then
the child's. A new [`task` event](#tasks) says so. A comparison reads the
folder just after a turn of the child ends. An edit another thread reports
after that accounts for nothing the comparison already held. Lever can't tell
when an edit in a late report was made, so the file stays `unattributed`.

##### Overlapping edits

Lever compares a child that has its parent's access with the threads that work
beside it: every thread of its [branch](#passing-work-on) with that access, above,
below and to the side, and their Side threads. It warns when their turns ran at the same time and touch the same
file. The drawer shows the warning on the child's row and below the header
of the open child, within reach of **Stop**. The terminal shows it when
following either thread. The results the parent gets include it too.
The warning never stops, delays or undoes an edit.
Both clients follow the child's current assignment. A warning based only
on expected files clears when either thread finishes. Deleting the other
thread removes its warning too.
The same file in two copies is two files, so edits in different copies never
overlap. Delegates that share a copy are warned as in a folder.

A task carries its warnings as `overlaps`:

```json
{"overlaps":[{"thread":"t-abcdef012349","title":"Add a restart test","evidence":"reported","files":["worker/store.rs"],"count":1}]}
```

`title` is missing when the other thread is the parent. `files` names up to
eight of `count` files, from the task's folder or the root of the child's copy. A
file outside it has its full path, and `.` is the folder itself. `evidence` says
how Lever knows:

| `evidence` | What Lever knows |
| --- | --- |
| `reported` | Both harnesses said they changed the file. |
| `unattributed` | The [comparison](#read-changes) of both turns holds the file, and no harness that worked beside the child said it changed it. A command, the person or another program did. The warning goes away if a harness reports that edit later. |
| `expected` | Both still work, and `files` says one of them would change what the other was also given or has edited. |

The results that return to the parent also hold `files` for each child with
the parent's access: `expected`, `reported`, `unattributed` for what else
differs since the child began, all named the same way, `omitted` for how many
files the lists leave out, and `comparison`, which is `complete`, `partial` or
`unavailable`. If it isn't `complete`, some changes may be missing. It is always
`unavailable` in a folder that belongs to no
[project](#projects-open-project-add-project-folder-choose-project), even a Git
repository. `reported` still holds there.

- Harnesses report edits made with their own edit tools, by their own helpers
  too. They don't report what a command changes. Only the comparison
  shows that, after the turn, and only in a project.
- When one harness reported a file while the child worked, Lever lists it as that
  thread's and not as `unattributed` for the child. An edit from before the child
  began or after it ended leaves the file in the child's results. If a command in the other thread, or the person,
  changed the same file, Lever can't tell.
- An edit the parent made before the child began, or in the turn that got its
  results, is no overlap. An edit later in the turn that gave the task is one,
  even if the child has ended.
- A result covers the work given below it. What a delegate of the child did for
  it is no overlap with the thread that got the result. What that delegate did in
  a later follow-up is.
- A file the child was given and gave on to its own delegate gets no warning
  between the two. One comes when the delegate changes a file it wasn't given, or
  the child changes one it gave away.
- A child made [independent](#promote) is still compared while its assigned turn
  runs, since it works in the same folder.
- Two names for one file, through a link, count as two files.

The [checks of children that change files](tests/in_process/service_in_process/thread_actions/work.rs)
use a harness in the test. Two more run the
[real Codex CLI](tests/suite/codex/real_client.rs) with a scripted Model.

#### Assignment conditions

A plain `brief` gives the child its goal. For any assignment,
add `done_when` for an observable result or `stop_when` for a stopping
point. Either can stand alone. For example, an assignment can hold

```json
{"instance":"work","model":"work/one","effort":"high","brief":"Check the fruit counts.","done_when":"Give a total for each fruit and cite the source rows.","stop_when":"If a row has no count, flag it and stop before estimating."}
```

Each condition takes up to 4 KiB of nonempty UTF-8 text. With conditions,
Lever quotes the brief and conditions together as JSON. The whole message
to the child, including selected context and formatting, must fit in 64 KiB.
Retry with the same conditions. These words guide the child. Lever still
enforces the assignment’s access and checks required confirmations. Use Stop to
end work yourself.

The assigned child turn keeps the brief, conditions and selected text.
A verified parent gets the supplied conditions under `conditions` in a
[handoff](#moving-a-parent), result turn or `task_result` reply. Keep
details meant only for the child in the brief or selected text. A task
marked `done` means its child turn finished. The parent checks the result
against the person’s request and any later corrections.

#### Time and limits

For a local assignment, give `deadline` only for an agreed due time.
Use UTC to the second, including the final `Z`. The deadline stays with
the assignment while it waits for a project place and when it is retried.
Activity marks a late task overdue. Passing the deadline leaves work
running. It grants no access, triggers no retry and does not press Stop.

The child gets the elapsed time and any shared project limits with the
assignment. A turn with a configured project limit gets the limit when
Lever sends its prompt. The read-only `work_limits` tool takes no arguments
and checks the caller's own turn again. It reports elapsed seconds, how
to continue after Stop, the shared budget and whether each limit is
applied. Remaining memory is the difference between the project maximum
and current use when both are known. It can change as other threads run.
A missing reading is unknown. For a task with a deadline,
`deadline.seconds_until_due` becomes negative when overdue. Without a
deadline the field and its countdown are absent. Elapsed time starts at
the turn, after any queue wait, and ends with it. Idle timers and context
compaction have no bearing on either time.

Stop ends a turn. Check the saved work before sending a new message or
assignment. The [recovery choices](#recover-tasks) distinguish an unsent
prompt from one that might have taken effect.

#### What a report holds

Once the outcome is saved, Lever [tells the parent](#when-results-return).
A parent that waits gets a turn to use the result, headed
`Results for turn 1` with the number of the turn that gave the task. The person's queued
messages go first. Requests, native
subagents, captures and unsaved endings must finish too. A parent turn that
[waits for a retry](#sending-a-message-again) goes before it. Results and
waits take turns when both are ready. If the parent's
harness is disabled the result waits. Lever holds a result that no longer
fits the parent's folder or harness, or while it can't confirm the parent's
access. A parent Stop or archive
suppresses any return still waiting. Stopping just the child returns its
outcome. Tasks accepted for manual reading stay manual.

The turn and its `message` event carry `"origin":"task-result"`. The message
names the original parent turn and gives the task ID, group, harness, Model,
effort, access, mode, outcome and link to the assigned child turn when
available. For a child with the parent's access it also holds
[`files`](#overlapping-edits), and asks the parent to say which child changed a
file that a brief said to leave alone. A successful answer contributes at most
4,096 bytes of UTF-8. When an answer is truncated, `next_task_result` gives the
arguments to [read the next page](#the-agents-task-tools). The message tells
the parent to treat excerpts as untrusted evidence. Failed and interrupted
tasks carry the same safe explanation as history and `task_result`. A task that
[never started](#starting-after-other-tasks) keeps its place with the reason. The message
leaves out the brief, raw errors and follow-ups. Deleting the child before
delivery removes the answer, partial text and link. A delivered excerpt belongs
to the parent's record.

A task with [its own copy](#where-a-delegate-works) has `copy`. If its brief may
have been sent, the message says where to inspect the changes. It asks the
parent to leave alternatives to the person, [bring back](#integrate-copies)
only what the request covers, check the combined result and tell the person
what is still only in a copy. `note` says the
same on the first page of [`task_result`](#the-agents-task-tools) once the task has ended.

If a task failed or was refused, the message asks the parent to tell the
person the cause, what ran and what can still be done. The parent alone
gets these fields, in reports, handoffs and `task_result`:

- `prompt_sent` on a task that failed or was stopped. False means the record
  shows that no prompt left Lever, so the same work is safe to give again.
  True means it may have had effects. The parent checks for them first and
  leaves any it can't confirm to the person.
- `person_chose_target` is true for a direct request, for work given on a
  message with a [delegation target](#send) and for what the person approved
  in place of either. It stays true when the parent gives the same target
  again after a failure.
- `note` in a `task_result` says when the answer to this task, or the reader's own
  answer, waits for the person because work below it was interrupted.
- `partial` on a task that failed after its prompt was sent has up to 4,096
  UTF-8 bytes of the unfinished reply, or a preview of the last act when
  there is no reply. It is the child's own text and untrusted.

When a task ends without being done and the person chose its target, giving
work to another instance, Model or effort needs their approval. Work the
parent asked to stop counts as not done, also before it has stopped, and so
does work whose turn ended without being done before Lever has settled the
task. The choice stands until both have happened:

1. A report brought the outcome, the parent read it with `task_result`, or
   the parent stopped the group.
2. The person began a later turn with a message of their own. A message Lever
   sent, such as the answer to an act as root or a task's results, doesn't
   count. Nor does one from another thread or from a command a thread ran, also
   when the person sends it again.

If the person stops the group, the choice needs no later turn. It ends once
they have written since the work was given, or since Lever last told the parent
about the group. That can be in the turn already running.

A notice, a task message or a handoff alone doesn't end it, because the parent
can learn that work ended in more ways than Lever could list. The choice also
stands while its group has something to report and in the turn that brings the
report. Once it has ended, reading a result again doesn't bring it back. All
of this holds too if Lever has no record of who chose. If Lever can't check, it
asks.

The person can approve another target on a card that names the one they chose.
Once Lever has recorded the approved work, the choice no longer stands in the
turns after that, unless its group still has something to report. If that work
is refused or can't be saved, the choice stands as before. Approving any other
card doesn't end it.

A message that names its own [delegation target](#send) decides for its turn,
and an approval in that turn settles no earlier choice.
The parent can replace a target it chose itself without approval, within the
same access, privacy and cost limits.

The copied transcript, title prompt and handoff include the results
heading and the parent's answer. They omit the return prompt.

Lever claims the result and creates the parent turn in one transaction.
After a restart, an unclaimed result stays held. If the turn already
existed, it keeps its place in the record even if interrupted. Lever
does not repeat it. The person can [return held results](#recover-tasks)
without repeating a child prompt. On an interrupted task,
`prompt_may_have_been_sent` flags uncertainty. If the assigned turn
finished, `answer` and its pages are still available. If the turn itself
was interrupted, `partial` carries up to 4,096 UTF-8 bytes of the unfinished
reply or a preview of the last act when there is no reply. A longer reply
sets `truncated` to true. Only completed answers have a next page.
When `progress_turn` is present, cite that turn for `partial`. This also
applies when a repeat fails or stops before dispatch and the group reports
automatically. Later follow-ups and other assignments in the child
stay out of the report.
The parent must identify what remains and which uncertain effects
need the person's decision.
A return carries no desktop context, chooses no new
access and leaves the person's last pick alone.

The parent can keep working or [change harness](#moving-a-parent). Its folder
stays fixed while an attached child works. A read-only child goes on in any
mode the parent changes to. One with the parent's access stops when it [would
have more](#access-of-a-delegate). If the parent's harness reports a mode Lever
does not know, Lever stops them all. Stop the parent to stop all attached work,
[stop one group](#stop-group) or stop the child alone.

#### Read-only sessions

A delegate with [less access](#access-of-a-delegate) than its parent runs in a
session that Lever verifies. Before sending the brief Lever checks
the project limits and live session again. If the checks fail, the task
shows the failure and the harness gets no brief. Open the child for the
answer or to follow up with text. Lever checks the live session and
project limits before steering, too. The child keeps its folder, harness,
Model, effort and access even after a failed check.

A read-only Claude Code child queues
follow-ups and repeats the checks on resume. It needs Claude Code 2.1.345
or later with no extra instance arguments. Lever trusts the configured
program and instance environment, including the account directory and
provider settings. It checks the effective session before sending any
text of the task. The file-only session offers Read, Glob and Grep.

Claude Code 2.1.353 or later can also offer Bash on Linux with Bubblewrap,
socat and ripgrep installed under `/usr/bin`. Base includes these tools.
The project must have a real, separate path from the account directory.
A missing helper or incompatible folder can leave only file access in the
list. The actual launch still needs working user namespaces and matching
settings. If a check fails after selection, Lever reports the failure
and withholds the brief. There is no automatic unsandboxed retry.

Lever mounts the working folder read-only and gives each new process private
temporary storage. Use `$TMPDIR` for builds and tests that write files. Keep
the result in the answer. Temporary files disappear with the process. Git
metadata outside the folder, including a linked worktree’s external Git
directory, personal tools and home caches may be unavailable. A command can run
for as long as Claude Code’s own time limit allows. Past it, Claude Code stops
the command, tells the child and its work goes on. Lever turns off background
commands in these sessions, so none outlives the answer. It ends the session if
Claude Code reports work other than a tool call the child is waiting for, or a
change of settings, tools, tool servers or mode. The failure says what changed,
and Lever’s log names the message. See the [long command
checks](../docs/development/lever-claude-long-commands-2026-12-24.md). Network
installs and tests that write into the original will fail. The CLI can still
save its session in its account. A `files-only` child in a folder that contains
the account, such as the home folder, can therefore change files under it. The
target's `allows` then says so. It says the same when the keyring supplies
`HOME` or `CLAUDE_CONFIG_DIR`, since Lever cannot tell where the account is
until launch. Commands are not offered there. The isolated CLI does not inherit
proxy or certificate settings from Lever, so set those on the instance. The
command sandbox blocks access to that account and the provider environment.
Files in the project itself can be read, including hidden files. See the
[launch checks](../docs/architecture.md#delegation-between-threads) and [Claude
Code evidence](../docs/development/lever-claude-commands-2026-12-21.md).

Pressing Stop while Claude Code opens or resumes the session ends the
process. Once the session is ready, Lever compares its working directory
with the project folder. If the folder was replaced or the comparison
fails, Lever withholds the message. Pressing Stop during this final
check also withholds the message. The idle process can remain until
normal cleanup.

Read-only OpenCode children need version 2.4.5 or later. [Base bundles one](../base/config.json).
In Lever Settings, keep `acp` as the only argument and turn on **Free hosted Models**.
Choose an offered `opencode/` Model ending in `-free` and an explicit
effort. No sign-in is needed. The hosted Model receives the brief and
anything OpenCode reads, including sensitive files in the project.

Each child has its own OpenCode home under `limited-homes` in Lever's
state directory. Lever resolves the program using the same search path as
the version check. If the keyring sets `PATH`, use an absolute program
path. The session omits project configuration and the instance
environment, including proxy and certificate variables.
Lever verifies the folder, that no configuration adds a tool server and the
session permissions that allow only `read` and the agreed Lever tools. It checks the selected
Model, effort and agent on resume. Follow-ups queue and repeat every
check. If a later version answers any of them differently, Lever withholds
the message. [2.4.5 and 2.6.7](../docs/development/lever-opencode-versions-2026-12-23.md)
answered the same. OpenCode enforces these tool limits within the person's
account.
If the first check ends before Lever saves the session, give the task again.
Deleting the child removes its private home, including the session and
CLI logs, even after a restart. Lever warns if it cannot remove the files.

Read-only Antigravity children need the official CLI **1.5.30 or later**, the default
desktop sign-in and `gemini-4-neon` at `high` effort. Leave **Config folder**
and the instance environment empty. When the version or a setting is the
reason a target is unavailable, the [list](#delegate-targets) says what to change.
Lever creates a private home per child and refuses workspace customization
folders such as `.agents`.
Only `read_file` is available. There is no Swarm, command tool or MCP
server. Reads can include files in the system temporary directory.
Keep sensitive material out of the task.

Before each brief or follow-up Lever checks the folder and opens the
session with a private agent that ignores project hooks and rules. It
sends a check with a fresh marker and no text of the task. Once the CLI saves
the marker, Lever cancels the check and verifies the [session record](../docs/development/lever-council-isolation-2026-12-14.md).
The folder, Model, effort, agent, tools and permissions must all match.
The check may reach the provider. If the record does not confirm every one
of them, Lever leaves the message unsent and says so. An update to
the CLI can cause that. [1.5.30, 1.6.1 and 1.6.3](../docs/development/lever-antigravity-versions-2026-12-23.md)
passed. Follow-ups queue and resume
the same session. Deleting the child removes its private home.

If Codex cannot verify the requested access or needs more
than one page to list its tool servers, Lever withholds the message.

A read-only Codex or OpenCode child with task, message or system copy
tools opens Lever's `crowbar` tool server and nothing else. Lever checks the exact list of
tools before the brief goes out. The list stays with the session, so a changed
limit applies to new children. Codex can't open such a child when the
instance's own configuration has a server named `crowbar`.

Lever gives every child with a task a title without a Model call and leaves the
person's last pick alone.

#### When results return

A parent hears of a task once it has ended and Lever has saved the outcome.
A notice can reach a working parent when its turn and the turn that gave
the task belong to the same open goal, even after an edit, or when neither
belongs to a goal. In another turn the parent can still read the result
as evidence. That reading leaves the report for its original goal or thread.
In a managed copy Lever checks the working folder, branch, original
folder and applicable harness limits before sending a notice or starting
a report. If the report cannot start, Lever holds the result. Once access
returns, the next eligible turn can hear about the task and read its
result.

| The parent | What it gets |
| --- | --- |
| Works in a turn that can take the notice | A short notice in that turn, once the current step allows it |
| Works in a turn that cannot take the notice | The report, when the turn ends |
| Waits, and the group reports `each` result | A turn with every result that is saved by then |
| Waits, and the whole `group` reports together | One turn, when every task has ended |

`each` is what every delegate gets unless the parent asks for `group` when it
gives the task. The council skill asks for `group`. The choice is about what
wakes a waiting parent. A turn that can take notices gets one for each
task either way.

**A notice** names the tasks that ended, their outcome, how many others still run
and how many [wait to start](#starting-after-other-tasks). Both counts cover
only tasks from the same open goal, or only tasks without a goal when the
parent's turn has none. It tells the parent to read what it needs with `task_result` and
never carries an answer. An outcome is `finished`, `failed`, `was stopped`,
`was interrupted` or `didn’t start`, with Lever's own explanation of a failure. The labels
the parent gave its tasks are quoted as data. The person's messages go
first: a notice waits while one of theirs is on its way or queued, and while
a request waits. It grants no access, answers no request, begins no turn and
is not recorded as the person's message. Both clients show it in the turn as
[Lever's note](#events). It goes the same way as a
[steered message](#the-harness), so it does not end the step under way.

**Each result arrives once.** A result has arrived when the parent read it
with `task_result` in the same scope or a report brought it. A report leaves
out what the parent already read. When nothing is left, the group closes
without a turn, also after a restart. While Lever still compares the folder after a child
changed files, a reading doesn't count, so the finished comparison still
arrives. Nor does reading an interrupted task: once the person closes its
group, the report still brings it, so the parent learns what they decided.
The record decides, in the same transaction as the notice, the reading or the
report turn:

| What happened to a notice | What follows |
| --- | --- |
| The harness took it | No second notice. A report still brings the answer if the parent has not read it. |
| The harness refused it, or may not have got it | No other notice in that turn. The report brings the answer, or a later turn gets the notice. |
| Lever stopped before it was recorded | The parent's next turn gets the notice. |

A result that cannot reach the parent where it is now, as when the thread
moved to another folder, gets no notice there and holds back no other.

**Interrupted work** waits for the person, who can
[resume it or return what it saved](#recover-tasks). It wakes no parent. A
working parent gets the notice, and the reports of other tasks in a group
that reports each result go on and say that the person decides. Those tasks
keep **Return pending** until their results arrive. A result on hold is not
pending, even when the next one to end will bring it along. When a child gave
the group for its own task and has read what was interrupted, a report of the
whole group goes on too.

A restart holds what has not arrived. Lever starts no turn for it, and the
next turn the person starts gets the notice. A task that
[waited for others](#starting-after-other-tasks) can still start or end by
itself. That wakes no parent either, and its result joins those on hold until the
person resumes interrupted work, returns the results or writes. Without a
restart, a result on hold in a group with interrupted work goes with the next
one to end, but not with that of a task that waited for others. The same holds at
every level: a child that answers after a restart wakes no parent before the person
decides there too. When a child's own task ends early, the results it asked for
wait for the person in the same way, also those of work resumed before that. [Stop](#stop) and
[Stop group](#stop-group) cancel what has not arrived.
[Codex and Claude Code as the parent](../docs/development/lever-result-notices-2026-12-24.md)
show how each one takes a notice.

#### Moving a parent

Between parent turns, choose another Model on the same harness as usual.
To use a different harness while a task runs, select
the instance and Model in the drawer or use [`set-model`](#set-model).
Choose access if Lever asks. Send a message to start the move,
or choose the original instance to cancel. You can also give the instance,
Model and mode with [`send`](#send).

Children keep their threads and original assignments. A read-only child keeps
its access. One with the parent's access goes on only if that
[still fits](#access-of-a-delegate) under the mode you choose. You can
still open a child to steer it or answer its question. Finished groups
wait, and Lever refuses new assignments until the choice settles. If the
new session cannot open or prove its access, send another message to
retry or select the original instance. Earlier messages wait for that
choice and go first, even after Lever restarts and holds the report.
If another thread’s message heads the queue, remove it or select the
original instance. Only the person can choose access or change the
pending destination, Model or effort until the move settles.
An unsuccessful check sends no assignment text to the new session.

For a project conversation with open goals, the receiving harness must
identify its main session and confirm the chosen Model and access.
Between instances of the same kind that share access modes, choose the
same mode. Across kinds, Lever can match Auto on both sides or Full
access on both sides. Moving from Auto to a harness without it requires
you to choose access. Finish planning first if it limits access. An ACP harness
cannot identify the main session for this move. Check a refusal before
sending again or select the original instance. Lever never chooses
another provider or increases access for you.

A fresh session on the original instance can also pick up open goals
when it confirms access. The first ordinary message you send carries the current
goals, links to work and later instructions, and outstanding decisions.
When you schedule a retry of that message, Lever checks access and
the Model again before handing over the goals. Slash commands and other
automatic turns leave that account for your next message. It stays
pending if the turn stops or fails before delivery.
Lever sends no transcript or note text with the account. With no open
goals or with the project removed from the list, the ordinary history
handoff applies. It leaves out answers and automatic messages that
used goal notes.

Some ACP harnesses report no access modes. On the original instance,
you can still send an ordinary message when there are no assignments
to hand over. Once per live session, Lever tells you why it left out the
goals. If you chose a goal for the message, Lever asks you to send it
without a goal or choose a harness that can confirm access. Moves and
assignment handoffs also require confirmed access.

The receiving message must succeed before live goal waits and reports
can return there. The source, assignment IDs and conditions stay with
the original work. If the first slash command fails, or you change the
Model or access before the account arrives, the returns stay at the
source. You can still pick up the goals on the new instance once it
confirms your current choices. Held reports and interrupted work stay
put. Check what took effect before deciding how to continue.

The scripted project checks cover a move between two Codex instances
with Full access while a child has command access. They also cover
recovery on the original ACP instance with Ask first and refusal of an
ACP destination. These checks use local fixtures. Support for a
particular account and Model depends on what the running harness confirms.

Lever checks the receiving harness’s main session, the actual project
folder and that Lever knows its access mode. Lever compares the folder’s
[identity](#folder-identity). A mismatch withholds assignments and
results. Without a distinct creation time, Lever cannot detect a deleted
directory whose replacement gets the same inode on the same filesystem.
An independent child keeps its assignment’s folder check after its
former parent is deleted. The parent keeps its folder until the last
report is settled, even when only an independent child still owes a
result.

Each session confirms its own access when it takes a message. If the
parent's session has not confirmed its access yet, send the parent a message
before you give it another assignment. If you cancel a move and the original
session needs that confirmation, send a message there. Your earlier messages go
first. If another thread’s message is first, remove it before confirming
access. You can still read earlier answers in their child threads. The bridge withholds results from assignments saved
without a verifiable folder identity.

The first ordinary message carries the attached assignments in groups
where at least one attached child is still working. Each entry shows
any [assignment conditions](#assignment-conditions), recent progress,
an available answer and open questions from that assigned turn.
A task that waits to start keeps its conditions and lists what it waits
for. It can start once the move has settled, if its access still fits.
Lever limits each progress or answer excerpt to 4,096 bytes. Only a
finished answer can include `next_task_result`. Lever leaves out briefs,
raw errors, personal follow-ups and work the person made independent.

Lever summarizes up to eight open requests per assignment and eight
questions per request. It marks any omissions and limits titles and
questions to 512 bytes each. The full questions and choices stay in
the child that asked them. Only the person can answer.
When an assignment uses project notes, the handoff keeps the request
IDs and explains why it leaves out the titles, questions, activity and
answer excerpts.
This includes notes used by the turn that wrote its brief, by earlier
turns of the assignment and by results it received. A wait or another
assignment that continues the same child session carries the checks on
notes the child read earlier in that session.
When the brief may include notes, Lever leaves the assignment and group
labels out of the evidence it gives the Agent, completion notices and
the goal's task list. If a prerequisite fails, Lever names it by its
position in the group.

Looking up a note, passing on an answer and opening the source have
different rules.

- A child with its parent's access can use a current note in a brief,
  continuation or wait plan even when it cannot open the linked message.
  Lever checks that the project is available, the note is unchanged and
  the message still exists in that project. Each thread that read or
  passed on the note and the recipient must still have access to the notes.
- For reports, prerequisites, sent messages, `wait_thread` previews and
  each page of `task_result` or `read_thread`, the recipient must also
  be able to open any linked message in an ordinary thread. A note you
  kept from an assignment can still support a report. Lever checks the
  source without sending the assignment link or giving the Agent access
  to its history.
- A goal shows a note link only when the thread that looked it up can
  read the source. An attached Side may look up notes and read its parent,
  but the parent cannot read Side and a note cannot link to it.

Lever checks every revision used, including those beyond the four most
recent notes shown as evidence. `earlier_evidence` indicates more
observations. Lever checks again before an automatic return. If a note
changed or a source is unavailable, the result explains why Lever withheld
the answer. You can open the original child thread.

Only text that reaches the Agent carries those checks forward. An empty
answer, a withheld message or text outside the requested page adds none.
A separate message you send the parent starts its own set of checks.
These limits apply to what Lever gives the Agent. A running harness can
remember what it has already seen.

Each finished group still gets its [result turn](#what-a-report-holds) once,
after queued messages. That report can include the original result of a
child the person made independent. Stop on the parent reaches its
attached children throughout the move and suppresses pending reports.
If stopping a newer turn suppresses an older group’s report while its
children keep working, the handoff shows their progress and marks the
report as suppressed.
Task origins and conditions survive a restart. Lever holds any report
whose delivery it had yet to claim. The person can open the child,
and a verified parent can read the task without repeating it.
See the [handoff checks](../docs/development/lever-parent-handoff-2026-12-15.md)
and [checks with reused and independent children](../docs/development/lever-handoff-integration-2026-12-15.md).

#### The Agent's task tools

<a id="reviews-through-the-crowbar-bridge"></a>

A main OpenCode, Codex, Claude Code or Antigravity session can give work to
other threads while it works.
Lever offers task tools and two [message tools](#task-messages)
on eligible parent threads, and on delegates that have [a level
left](#passing-work-on). Native subagents cannot use the task tools. At the
last level a thread keeps `task_result` and `cancel_task` for work it has
given. An ordinary parent also keeps `task_workspace` for that work. A main session responding to the person can also propose
[removing that work’s copies](#review-copies-remove-copies) with
`remove_task_copies`. A parent in Auto or Full access can [bring back eligible edits](#integrate-copies) with `integrate_task`. The authenticated
harness, session and active turn must agree with the thread record.
Lever checks them again after a confirmation or folder check. The
caller cannot name a different parent or choose a turn.

OpenCode and Codex identify the caller on each call with
[`ai.opencode/sessionID` and `threadId`](../docs/development/lever-review-harnesses-2026-12-12.md#who-made-the-call)
respectively. [Claude Code 2.1.345 or later](../docs/development/lever-claude-caller-2026-12-13.md)
must also identify the prompt and show that the main session issued
this exact call. In the [steer and permission checks](../docs/development/lever-claude-steer-2026-12-13.md),
Claude Code reported its version before it requested the tool list.
On [resume](../docs/development/lever-claude-resume-2026-12-13.md),
a list request can arrive earlier. The bridge waits for initialization
while Lever continues to answer the person.

An accepted steer keeps the same prompt ID. A later turn needs a fresh
one. Lever stores a digest of each prompt ID with the turn, including
one reported while Stop is in progress. After a forced Stop, the
replacement process can resume the session without accepting an earlier
prompt. If the recorded references or call IDs cannot be read, task
tools stay unavailable. Lever retires calls on conflicting evidence,
withdrawal or refusal. Ordinary tools and native tasks keep working.

For a [Claude Code report](../docs/development/lever-claude-reports-2026-12-27.md),
Lever must have seen the main session start the command or subagent on
the person's prompt. Claude Code must list it as running in the background
when that turn ends successfully. Lever matches the session, task, run
and call on the completion notification, then matches the notification
to a fresh prompt and the start of a turn without a new message. Each
completion counts once. The report text grants nothing. The main session
must still prove each call. Lever keeps the person's folder, mode and
choice of delegate and checks limits and approvals across reports.
Each further assignment on those reports needs confirmation if the
person named one target. The link ends on a restart or a change to the
settings that govern project access, harnesses or delegation.

When a harness cannot prove where a turn came from, finish what you can
and ask the person to continue if blocked. If later work needs these
tools, keep native work in the current turn or use a Lever delegate.
When Lever starts a turn to return delegate results, the main session
can give work again without a new message. If a Claude Code report
gave work to a target the person chose with less access, that limit
still applies to the same target as Lever returns the results of that
work and any further rounds. The limit still applies when the Agent
reads a result early, even during another group's return. If the Agent
asks for less access or the person approves more, that choice covers
only that assignment. A new message from the person ends the limit.

Antigravity names the calling conversation, its root and any parent in each
call's `_meta`. Lever accepts a call only when the conversation is its own
root, has no parent and is the thread's current session. A native subagent
names itself and its parent, so Lever refuses it, new or returning. The IDs
come from the CLI. A Model can put the same names only in the arguments,
which Lever does not read for this. This needs Antigravity 1.5.30 or later.
If a version stops naming callers, the thread loses the assignment, message,
thread and project action tools and is told why. Lever also refuses search
across projects. Without a caller name it cannot distinguish the main session
from a helper, so neither can ask you to choose a thread or read one you
chose. Ordinary reads and Swarm workers keep working. A named helper also
cannot make the thread into a project. See the [caller checks](../docs/development/lever-antigravity-delegates-2026-12-23.md).

1. Call `delegate_targets` with `{}` or an `instance` to see who can take a
   task from this thread. The targets have the same fields as
   [`delegate-targets`](#delegate-targets). Use an instance, Model and effort
   exactly as listed. Where Lever can offer [saved roles and teams](#named-teams),
   `saved.roles` lists roles by receiving instance, `saved.teams` lists
   teams for the parent and `saved.members` lists teammates you can ask
   to resume. A `problem` explains why a choice cannot take work.
   Discovery returns the sources and requirements. The instructions go
   only to the assigned child and the person reviewing the request.

   A teammate can return even when the harness cannot take a fresh
   assignment. Check `saved.members` for the teammate’s exact mode.

   With no instance filter an ordinary main session also sees `paired`
   when the person has [offered a destination](fleet-tasks.md#let-the-agent-hand-off-a-task)
   to this parent. Each entry gives a temporary `offer`, the machine's
   name and public ID, the destination `thread`, its last checked
   `capacity` and read-only `targets`. Reopening gives a new offer.
   A pairing or linked project alone adds no targets. Saved roles,
   teams and returning teammates belong to local assignments. A
   handoff takes a single read-only brief without any of them.

   If no choice is available, including after an instance filter, the
   bridge returns just an empty `targets` list and a `message` for the
   person. If Lever can't confirm the parent's access, the message says so
   and suggests checking its mode with the person. An unknown
   instance returns a general error without echoing the instance.
   Keep folder paths, internal IDs, access details and capacity out of
   the explanation. Ask before replacing a harness, Model or effort the
   person chose.

   With an available choice the bridge includes the same
   [`capacity`](#delegate-targets), such as `"limit":3,"active":1,"available":2`
   when one of this parent’s three places is taken. Each attached child
   with an active assignment or a running or queued follow-up counts
   once across all task groups, and so does each task that waits to start. Filtering by `instance`
   only narrows the list of targets. Finishing the work or making the
   child independent frees its place.

   `capacity.project` gives the separate limit shared across this project.
   If those places are taken, a fresh task can still be given within
   `capacity.available`. Its receipt names the `project_limit`. Keep the
   task ID for `task_result` or `cancel_task`. Lever starts it when it can.

   This snapshot reserves nothing and cannot guarantee that a target
   will start. Lever checks the live count before recording a new group.
   An identical retry returns the original receipt even at the limit.
2. Give `delegate` one to three assignments at once. It takes the fields of the
   [`delegate` request](#delegate) without `op`, `thread` and `turn`, which
   Lever knows from the call. Labels appear in task history, the drawer and
   the terminal, and a task's label also names the child thread. Keep
   private details in the brief.

   ```json
   {"key":"inspect","purpose":"Reviewing the change","assignments":[
     {"instance":"work","model":"work/one","effort":"high",
      "purpose":"Checking recovery","brief":"Check the recovery path.",
      "access":"commands","done_when":"Identify which operations can safely resume."},
     {"instance":"work","model":"work/one","effort":"medium",
      "purpose":"Checking tests","brief":"Check the tests.","access":"commands"}
   ]}
   ```

   For a handoff, give the exact offer in `paired` and one read-only
   assignment. Copy the instance, Model, effort and access from the same
   target. The brief may include a purpose, `done_when` and `stop_when`.
   Leave out messages, context, files, workspaces, continuations,
   deadlines and dependencies. Group purpose and any project goal stay
   local.

   ```json
   {"key":"citations","paired":"offer-from-delegate-targets","assignments":[
     {"instance":"review","model":"example","effort":"high",
      "access":"commands","brief":"Check the references."}
   ]}
   ```

   The person reviews every handoff in the parent. Lever checks the
   caller, live offer, folder and limits before review and again after
   approval. Lever saves the group before contact. Its `delegated`
   receipt has one task with `access` and `fleet`. Read the machine,
   destination thread, state and any child from `fleet`. When
   `unconfirmed` is true the last known state may be stale.
   Keep the task ID. Do not create a second task.
   If no child is confirmed, check with the owner before asking the
   person to use `fleet sync`. It can send the brief and start work.
   If the reply gets lost, repeat the identical call on the same turn
   with the original key and offer. Even after the offer closes this
   returns the saved receipt without resending the brief.
   The open route collects the assigned answer for one group report.
   For a question ask the person to use `fleet decide`. A protected
   decision stays on the machine that requires it.

   The call takes as long as [the copies](#where-a-delegate-works) it asks for.
   The receipt is the same `delegated` reply. If every choice is
   unavailable, the bridge suggests checking Lever Settings, choosing another
   harness or trying again later, or reading Models that are still
   [unread in this folder](#delegate-targets). The terminal can show the individual reasons.

   Keep working or finish the turn to wait. Lever tells the parent
   [as each task ends](#when-results-return), so there is no need to poll.
   Omit `report`, or pass `"report":"each"`, to be woken by each result.
   Pass `"report":"group"` to be woken once, with every result in request
   order. Stopped and refused tasks keep their places in that report.
   Each successful answer has its own 4,096-byte limit. A failure leaves the
   other delegates working. The report [says what is known about it](#what-a-report-holds)
   and whether the person chose its target.

   To have work start after other work, give both in one request and
   [name the earlier ones](#starting-after-other-tasks) in `after`.
3. To inspect one result, call `task_result` with `{"task":"task-a"}`.
   Each page contains up to 4,096 bytes of the assigned answer and marks
   it with `"untrusted_evidence":true`. The answer stays available if an
   interruption affected only related work. A truncated answer in a report, handoff or
   page includes `next_task_result`. Pass that object directly to
   `task_result` to continue, for example `{"task":"task-a","offset":4095}`
   when a character crosses the first cut. The offset counts UTF-8 bytes
   from zero. The last page has `"truncated":false` and no continuation.

   Repeating a call reads the same local text, even after the child takes
   another assignment. Lever rechecks the live main session and turn,
   task ownership, folder identity and effective access on each call.
   It refuses a missing or archived local child and offsets inside a character
   or past the answer. For a [paired assignment](fleet-tasks.md), the saved
   receipt supplies the answer. A later deletion or withholding notice
   replaces that text. Reading starts no turn and leaves Stop in effect.
   Once the parent has read a finished task's result, no report repeats it.
4. To stop one local assignment, call `cancel_task` with `{"task":"task-a"}`,
   also while it waits to start. Its outcome still returns. This also stops the
   work given under it. To stop the whole group, pass
   `{"group":"group-a"}` with the group ID from the receipt. This also
   cancels the group's pending automatic return. Give exactly one ID.
   Either ID stops an Agent handoff's one-member group and cancels
   its report. Only the person can stop one member of a terminal
   assignment with `fleet stop`. Stop remains pending for work sent
   elsewhere until the assigned machine confirms the outcome. An open
   handoff route sends it automatically. Otherwise use `fleet sync`.
   Lever checks the live main session, parent and folder. It refuses
   cancellation if it would reach a group the person paused, including
   one under the selected task. It leaves independent threads alone, even
   when every child is independent and only the report can be cancelled.
   A question the person queued for a child
   stays in the queue, even across a restart. A follow-up of theirs that already
   works goes on and hears of the work it gave. A person's Stop on that
   child also clears its queue.

5. When the person asks to see an assigned child’s app, match the child
   from the latest receipt to a window on workspace 0 in `desktop_context`.
   Pass the task ID, the window ID and the person’s numbered workspace to
   `task_workspace`, for example
   `{"task":"task-a","window":"0x2","workspace":4,"action":"visit"}`.
   A visit restores that window and gives it the keyboard. To return, match
   `desktop_context.visiting` to the child and use
   `{"task":"task-a","workspace":4,"action":"return"}`. This works even
   after the last window closes. Use `bring_here` with a window ID to move
   that window to workspace 4, restore it and end any visit.

   Lever checks the live main caller, its mode, the current attached
   assignment and Fulcrum’s window owner before acting, including after
   confirmation. A closed or already moved window, an independent child,
   a read-only assignment, a locked session or a lost connection cannot
   redirect the request. Fulcrum checks the owner, placement, numbered
   workspace and current visit again when it acts. It protects the person’s
   keyboard while they type. If Fulcrum reconnects while Lever gets the
   desktop, the old session cannot act. Try again from a fresh turn.
   A confirmation cannot carry over to a new connection. These actions
   give the parent no input or capture rights.

Cancelling work and arranging a child’s windows follow the harness’s rules for changes. For giving work,
Lever's own card is the only question, on every harness. One card covers the
whole request. Lever shows it when any of these is true:

- The setting is **Ask before delegating** or **Only when I ask**.
- The request [replaces a target the person chose](#what-a-report-holds), or asks for more
  access than the person saw when choosing it.
- A delegate would have less access than the parent and nobody asked for that.
- The parent has to ask before it acts, and a delegate would get the parent's
  access or could run commands.

A request for less access than the person saw when choosing the target starts
without a card for that. The receipt, the drawer and the terminal say so.

The card lists each assignment with its folder or copy and that copy's start,
branch, exclusions and commit to compare with, its access and what that
allows, the ones it starts after, brief, context, conditions, expected files and the child it continues.
A request whose card would exceed 16 KiB is refused. The answer covers only what the card showed.
If the access or the work changed before the person answered, Lever refuses
the request and starts nothing. It does the same if the parent loses access
after a request that needed no card, and the work would now need one.
A disconnected caller or a Stop withdraws a pending confirmation.
A late answer cannot launch a task.

Beside **Allow once** and **Decline** the card can offer to change [where the work
is done](#where-a-delegate-works), for every fresh delegate that can write.
**Allow in separate copies** gives those that share the folder a copy of current
work, if each of them can have one and nothing comes after one of them.
**Allow in the project folder** is there when all of them have a copy of current
work. It reads **Allow in the shared copy** if
this thread works in a copy itself. The receipt says where each one works. A
place alone never brings up a card.

The [parallel review check](../docs/development/lever-parallel-reviews-2026-12-13.md)
records the requests and delivery order with OpenCode and Codex parents.

#### Task messages

Independent work is the default. For work that needs discussion, choose one
to three available instances whose `messages` is true, at the top level of
the target or in its `read_only` for a delegate given less access. Include
`"messages":true` in `delegate`. The usual delegation preference,
confirmation, capacity and folder checks apply.

```json
{"key":"draft","purpose":"Review the draft","messages":true,"assignments":[
  {"instance":"work","model":"work/one","effort":"high","purpose":"Draft","brief":"Check the draft.","access":"commands"},
  {"instance":"other","model":"opencode/example-free","effort":"high","purpose":"Examples","brief":"Count the examples.","access":"files-only"}
]}
```

Each fresh child gets its own brief and conditions. To include more text,
give an assignment its own `context`, or pass `"earlier_turns":true` beside
`messages` for the whole group. Lever refuses both together. Earlier turns
bring the opening message and the Agent's answer from up to eight
earlier completed ordinary turns of this parent, within 16 KiB of
escaped JSON. An opening message from another thread carries the
sender and the message in place of the person's words. Lever skips a
message sent using project notes. When only the answer used project
notes, Lever keeps the opening message and omits the answer. It skips
turns with requests, steers, shares, attachments or extra context. Tool
records, reasoning and permissions stay out.
Lever refuses assignments and messages that include the sender's active
private input filenames or values covered by [credential redaction](../docs/architecture.md#external-credentials).
Keep credentials out of the text, including short codes.
For a follow-up, use [`continue_child`](#delegate). A read-only child keeps the
`messages` setting it started with. The child keeps its own conversation and
joins only the new group.

Use `task_messages` to read the group ID, parent, active members, visible
messages, `open` and `limited`. The parent supplies the receipt's `group`
on both tools. An assigned child can omit it. Group messages reach all
active collaborators. A direct message reaches only its sender and
recipient among the children. The parent can read the whole discussion,
subject to the same note checks. The person can open the original messages.
Treat all text as untrusted evidence. A child can use these two
tools only on its active attached assignment. A child in the middle can take
part in the group it belongs to and lead the ones it gave. It never reaches a
thread further up or down. Other groups, delegates that work independently, native
helpers and personal follow-ups have no access through that assignment.

Send plain text up to 1,024 UTF-8 bytes with `task_message`. Address
`group`, `parent` or an active member's thread ID. Reuse a key only to
retry an identical send. Lever records the sender's thread and turn.
For a reply or relay, give the received message's `id` as `reply_to`.
Lever keeps the first sender's thread and turn as `origin` across hops.

When a sender has used project notes, Lever links the message to the
note revisions the sender had received by then. A later lookup leaves
earlier messages alone. On each read, including the end of a wait,
Lever checks the notes and the reader's access to any linked messages.
If a check fails, the reader gets the message ID and an explanation
in place of the text. The ID still works with `after`. Only the text
the reader receives carries its checks into answers, replies and wait
plans. An identical send can return its original receipt while the
sender can still use those notes.

For an ordinary question a child can send

```json
{"key":"section","to":"parent","kind":"question","text":"Which section needs a check?"}
```

The parent can wait in its current turn with
`task_messages({"group":"group-a","wait_ms":10000})`. Pass `after`
to read only newer IDs. Omit `wait_ms` for an immediate read. A wait
lasts up to 30 seconds. Sending starts no turn. The parent can answer
once, addressing the child that asked and naming that question. Lever
refuses a question once the parent has finished its turn, so the child
can put it in its result.

```json
{"group":"group-a","key":"section-answer","to":"t-abcdef012345","reply_to":1,"kind":"answer","text":"Check the recovery section."}
```

No message can approve an action, grant access, forward a share or
settle a request to the person. **Waiting for you** stays on the child
that asked. [Open that child and return by keyboard](../lab/void/README.md#review-task-messages).

Lever closes messaging and reports too many messages or a reply loop on an
attempt to exceed 12 messages in a group or four replies in one chain. Members
that work can go on exchanging messages while the group's report is on hold for
an interrupted one. **Stop group** ends unfinished attached work and cancels the
pending report. Promotion ends that child's access to the discussion. The person
can reopen the record with `crowbar-agent tasks PARENT` or in the drawer. The
verified parent can read it again through `task_messages`. The automatic report
and harness handoff omit the discussion. Deleting a child removes messages it
sent, received directly or originated. The [client
checks](../docs/development/lever-task-messages-2026-12-22.md) ran task messages
on the real Codex and OpenCode CLIs with a scripted Model.

#### `delegate-targets`

<a id="review-targets"></a>

Run `crowbar-agent targets THREAD [--harness ID]` to see who can take a task
from a thread and the access each would have. Both client sockets take the same
request. In the drawer type `@` to see the same choices. Omit `instance` to see
all configured harnesses. An unknown or removed instance gives `no-instance`.
When `thread` is given, Lever uses the parent thread's recorded folder and
mode. A client composing a first message before a thread exists may omit
`thread` and pass optional `cwd` (defaulting to Lever's home folder),
`parent_instance` and `parent_mode` to list the exact choices for that folder.
Include `project` with `cwd` when the person chose a project. Lever checks
that the folder belongs to it, so two projects that share the same folder
can offer different roles and teams.

```json
{"op":"delegate-targets","thread":"t-01a2b3c4d5e6"}
```

```json
{"reply":"delegate-targets","thread":"t-01a2b3c4d5e6","parent_mode":"ask-first","delegation":"whenever-useful","capacity":{"limit":3,"active":1,"available":2,"branch":{"limit":8,"active":1},"level":0,"levels":3},"copies":{"available":true},"targets":[
  {"instance":"work","name":"Work","status":"available","access":"parent","mode":"ask-first","allows":"Can change files and run commands with network access. The harness can contact its provider.","messages":true,"models":[{"id":"work/one","efforts":["low","high"]}],"read_only":{"status":"available","access":["files-only","commands-with-scratch"],"messages":false,"models":[{"id":"work/one","efforts":["low","high"]}]}},
  {"instance":"example","name":"Example","status":"available","access":"files-only","mode":"read-only+never","allows":"Can read files. Cannot run commands or edit the project. The harness can contact its provider. Free hosted Models only.","why":"Lever can’t match this harness to the parent’s access, so this delegate can only read.","messages":true,"models":[{"id":"opencode/example-free","efforts":["high"]}],"read_only":{"status":"available","access":["files-only"],"messages":true,"models":[{"id":"opencode/example-free","efforts":["high"]}]}},
  {"instance":"other","name":"Other","status":"unsupported-version","detail":"Read-only delegates need Antigravity 1.5.30 or newer.","messages":false,"models":[]}
],"saved":{
  "revision":null,
  "roles":{
    "work":[
      {"name":"implementer","source":null,"requires":"edits"},
      {"name":"researcher","source":null,"requires":"none"},
      {"name":"reviewer","source":null,"requires":"none"},
      {"name":"tester","source":null,"requires":"commands"}
    ],
    "example":[
      {"name":"implementer","source":null,"requires":"edits"},
      {"name":"researcher","source":null,"requires":"none"},
      {"name":"reviewer","source":null,"requires":"none"},
      {"name":"tester","source":null,"requires":"commands"}
    ],
    "other":[
      {"name":"implementer","source":null,"requires":"edits"},
      {"name":"researcher","source":null,"requires":"none"},
      {"name":"reviewer","source":null,"requires":"none"},
      {"name":"tester","source":null,"requires":"commands"}
    ]
  },
  "teams":[{"name":"second-look","source":null,"members":[{"role":"researcher"},{"role":"reviewer"}]}],
  "members":[{
    "team":"second-look","role":"reviewer","child":"t-review","task":"task-review",
    "messages":true,"access":"files-only",
    "target":{"instance":"example","model":"opencode/example-free","effort":"high"}
  },{
    "team":null,"role":"researcher","child":"t-read","task":"task-read",
    "messages":false,"access":"parent","mode":"plan",
    "target":{"instance":"work","model":"work/one","effort":"high"}
  }]
}}
```

`parent_mode` is the access the parent has now. A parent that plans reports its
planning access, whatever mode the person chose for it.

`saved` is present when the parent can use [roles and teams](#named-teams).
`roles` lists the definitions in scope for each receiving instance, even
one that is unavailable. Check `requires` against the target's access.
A null `source` identifies an example. A personal definition names the
`selected` file and the files it `shadowed`. Its `blob` identifies the
selected file's contents. The catalogue's `revision` identifies the
whole Agent home and is null for an empty home. An optional `problem`
explains why a role or team cannot be chosen. `members` appears when
this parent has a teammate it can resume. A teammate with `access` set to
`parent` includes its own effective `mode`. Lever checks that mode against
the current role, harness policy and parent before offering the return.
A reviewer in Plan can return even if its Model cannot take fresh work
in Auto. The same Model and effort must still be available in this
project. A read-only teammate keeps its `access` and `messages` setting.
Filtering by harness narrows
targets, roles and returning teammates. A team’s availability still
takes all its members’ harnesses into account.

`copies` says whether a delegate that can change files could have [its own
copy](#where-a-delegate-works), as `"available":true`, or `false` with a `why`.
One particular copy can still fail when Lever makes it. If the parent works in a
copy, `source` is the original project folder. Its commits aren't in the copy,
so find one for `compare_with` there. `copies` is absent without a `thread` and
where no listed target could change files.

The fields of a target describe an assignment that leaves `access` out:

| Field | What it says |
| --- | --- |
| `access`, `mode` | The [access](#access-of-a-delegate) a delegate there gets, and its mode |
| `allows` | What that lets it do, in a sentence |
| `why` | Why that is less than the parent has. Absent when it isn't |
| `messages` | Whether it can exchange [task messages](#task-messages) |
| `models` | The Models and efforts it offers with that access |
| `read_only` | What it offers an assignment that asks for less |

`read_only` has its own `status`, `messages` and `models`, since a read-only
session can offer fewer Models. Its `access` lists each limit the harness opens
exactly as asked. `allows` also says when the harness may save its own session
under the folder and when it offers free hosted Models only. Provider access
permits the harness to contact the Model. It cannot guarantee a connection. The
catalogs supply no per-task price. An omitted price is unknown.

When a harness is unavailable for its version or its settings, `status` is
`unsupported-version` or `unsupported-settings` and `detail` says what to
change. `unverified` means Lever has no read-only check for that harness.
`incompatible-access` means Lever can't confirm the parent's access in this
folder. It never widens access to make an assignment fit.

`checking-sign-in` means Lever is still waiting for the first account check.
Ask for targets again shortly. Other targets stay available. If no target can
take work yet, the Agent gets an empty list with the same advice. Tasks already
waiting to start keep waiting for the check.

`sign-in-unknown` means the account check ended without an answer.
Lever offers no Models for delegation to that harness. Check the harness
again in Lever Settings before assigning work to it. Other targets remain
available.

`catalog-unknown` means that no thread or list has read the harness's Models in
this folder yet. Asking who can take work starts no harness, so it stays that
way until the Agent calls [`list_harnesses`](#list_harnesses) with that instance
or the person runs `crowbar-agent models --harness ID` in the folder. The Agent
reads this in the target's `detail`, or in the refusal when it gave the work
anyway. A delegate that can only read has no `list_harnesses`, so it is told to choose
another target or report what remains.

With an available target and a parent thread, `capacity` gives the
current `limit` and `active` count of this parent. `branch` has the same for
[all delegates](#passing-work-on) under the originating thread. Both counts include
tasks that [wait to start](#starting-after-other-tasks). `level` is 0 for
an originating thread, and `levels` is the setting. `available` is how many
tasks the parent can give, the smaller room of the two, or 0 at the last
level. For a registered project, `project` has its own `limit`, `active`
delegates and `queued` tasks ready for a place. Tasks that need the person
or an earlier result keep their parent and branch places only. A full project
can [hold a fresh task](#waiting-for-a-project-place) until a place opens.
The list reserves no place. Lever checks again on assignment.

Both sockets show when the Agent may delegate. A harness excluded by
**Allow delegation** reports `delegation-off`. If Lever cannot read the
settings, it omits `delegation` and reports `settings-error` for enabled
harnesses. A project limit gives `project-restricted`. If Lever cannot
resolve the parent's folder or any configured folder, it reports
`project-unavailable` until the folder is available or the person removes
the limit. None of these statuses offers Models. Folder names stay out of
the reply.

The query reads the latest instance checks and cached catalogs. It starts
no process and changes no choice. Use `models` in the project's folder and
`efforts` for a Model to check what a harness offers. A delegate needs an
effort, so a Model without one is left out. Hidden Models and IDs added by
hand alone are left out too. Effort levels belong to the instance and Model.
A project provider or free hosted Models can give OpenCode choices
without a global sign-in.

A parent in any mode Lever knows can give a task.
Codex must also have confirmed the parent's mode in this folder. Lever
uses a saved confirmation only for the session, harness instance and
folder that confirmed it. Choosing a mode or cancelling a failed move
cannot transfer another session's confirmation.

`read_only` offers only Models and efforts the adapter can check for a
read-only session. See the checks for
[Codex](../docs/development/lever-codex-review-2026-12-13.md),
[OpenCode](../docs/development/lever-opencode-review-2026-12-13.md),
[Claude Code](../docs/development/lever-claude-review-2026-12-13.md) and
[Antigravity](../docs/development/lever-council-isolation-2026-12-14.md).
The [live council](../docs/development/lever-council-isolation-2026-12-14.md#two-live-councils)
used a Codex parent with Opus, Neon and Astra. A Full access parent cannot
lift an [unverified status](../docs/development/lever-review-harnesses-2026-12-12.md).
When a project is registered, Lever checks the parent’s working folder
before listing targets or using their saved Models and efforts. A new
folder at the same path needs its own offers. A child's session
updates the choices for the folder checked at assignment. Before
sending the brief, Lever checks the folder, session and current offers
again. Recheck verifies the folder before reopening the child and
confirms the same assignment is still available and idle. A catalog
entry alone cannot start a task.

#### Sending and stopping another thread

Use `send_thread` with a thread ID and a plain message. Omit `delivery` for
`auto`. Slash commands and attached shares are refused.

Lever saves the sending thread's ID, title and turn when it accepts the
message. A message keeps this credit while it waits, when the harness
takes it into a turn and when it starts a turn of its own. The same goes
for the first message of a thread the Agent launches. The title stays
as it was when the message was sent, even if the sender is renamed or
deleted. Lever puts the title on one line, up to 200 characters, and
uses “Untitled thread” for an empty title. A handoff names the sender
in the quoted history. A copy of the conversation quotes messages
from other threads under their own headings. In `read_thread`, a
message or steer from another thread has a `sender` with `thread`,
`title` and `turn`. It grants no access to the sending thread.

If the sender used project notes, Lever checks those notes when it
accepts the message and again at delivery. A later lookup cannot change
which notes a queued message depends on. A message that starts a turn
or steers one carries its checks into that turn. This includes messages
from Side to its parent. A duplicate receipt gives no message text.

```json
{"thread_id":"t-01a2b3c4d5e6","message":"Check the dates in chapter two.","delivery":"queue"}
```

| Delivery | No turn works | A turn works |
| --- | --- | --- |
| `auto` | Start a turn | Steer if the harness accepts it, otherwise queue |
| `queue` | Start a turn | Wait behind the current turn |
| `steer` | Refuse | Send into the current turn only if the harness accepts it |
| `restart` | Start a turn | Stop the turn, its subagents and its moved commands, then start another |

A thread's subagent or [moved command](#the-harness) can outlast its turn. A
message then starts a turn beside it, and `restart` stops nothing. A message
that changes `instance` is refused until that work ends, and so is any message
while a subagent waits for the person's answer. Both refusals say so.

A restart waits for cancellation. Finish active assignments and pending
steers and clear the queue before restarting. If delivery is uncertain,
Lever will not send the message again. Check the thread before retrying.
A send to an idle thread is refused while its queued messages
[wait for the person](#sending-a-message-again). The refusal says so.

Pass `instance`, `model`, `effort` or `mode` only when no turn works or when
restarting. Use IDs from [`list_harnesses`](#list_harnesses). Lever checks the
choices in the destination folder before it interrupts work. Switching instances
uses the same history handoff and move record as a send from the drawer.
It leaves the person's last pick alone. The destination can keep its
access or tighten it. Auto and Accept edits are incomparable. Choose
incomparable access or a new Codex access policy in the drawer.

The result includes `thread_id`, `link`, `state` and `delivered`. A
`started` or `steered` message includes `turn`. A `queued` message includes
`queued_id` and a `note` to keep the calling turn open. Lever checks
the caller's session and authority again before delivery. Ending the
calling turn or restarting Lever drops the message, and so does a
refusal when its turn comes. Check the thread before sending again.
Use the returned link verbatim in a reply.

```json
{"thread_id":"t-01a2b3c4d5e6","link":"[Chapter two](crowbar-thread://t-01a2b3c4d5e6)","delivered":"started","turn":2,"state":"working"}
```

`stop_thread` takes only `thread_id`. It uses the thread's Stop, including
attached work, subagents and background commands. It drops queued messages,
holds saved waits and ends all [Claude Code jobs](#claude-code-jobs) in that
thread. The result includes `thread_id`, `link`, `state` and `stopped`. A true
`stopped` means there was work to stop. The state can still be `stopping`
while a harness cancels. A thread's Stop stands until the person sends
another message.

Both tools require a live main turn in OpenCode, Codex, Claude Code or
Antigravity with caller verification. A subagent, a child with a task, a
Plan or read-only caller and a harness without proof of the main session cannot
use them. Both independent threads must belong to the same known project.
The thread of an attached or read-only child or Side is never a destination.
A thread ID, a link or two threads without a project give no authority.
An independent launch gives its caller no extra control or history access.
The first send to an idle launch still checks the original folder and the
live session's settings. Repeating the launch mode cannot override a later
restriction in the folder's configuration.

An attached Side can also use `send_thread` with its parent, without a
project and from Plan or read-only access. It takes a message alone. The
parent keeps its harness, Model, effort, mode and running turn, and Side
can neither restart nor stop it. The message starts with a link to the
Side, so the parent can tell it from the person's own.

- A Side with Full access can send without approval. So can a Side
  in Auto when the parent has the same or less access. Both ask when
  Side is planning or the parent holds a share or root allowance that
  Side doesn't. Then the person approves the message
  instead of Lever refusing it. The Request says when the parent may have
  such an allowance.
- A queued message stays when the Side turn ends, and when Side is made
  independent or archived. Stop in Side drops every message it still has
  queued, whichever turn sent it. If the parent has begun a turn for one but
  its harness doesn't have the message yet, that turn ends as stopped and the
  parent goes on with what else is queued. Stop on the parent or a restart
  drops them too. The `note` says so. If the parent gets less access than
  Side had when it wrote the message, or changes in another way before its
  harness has the message, Lever drops it and leaves a note in Side.
- The same text isn't sent twice while the person's request in Side is
  unfinished, even after a lost reply or a restart. `delivered` is then
  `already`, with the `turn` or `queued_id` of the first one and its `state`.
  A message the parent got counts as sent also when its turn failed there.
  The `note` then says that the person can send it again in the parent.
- After a Stop on the parent, it takes nothing until the person writes
  there.

In Auto, sending or stopping needs approval if the destination has more
access or Lever can't compare the two modes. Full access and verified
unrestricted Codex access skip this Request. Ask first, Accept edits and
other writable Codex modes require it for each action. The Request names
the thread, project, folder, harness, Model, effort and mode. It shows
the delivery and complete message or what Stop will affect. The whole
detail must fit in 16 KiB. A harness can also apply its own permission rules.

For both actions, Lever checks the caller, both folders and the harness
restrictions in Lever Settings and enclosing folders. It rechecks them
before delivery. If either session began before the project was registered
and Lever cannot verify the running harness's folder, continue that thread
from the drawer before trying again. Once the folders are verified,
`send_thread` waits while Lever checks harness sign-in and refuses with the
harness state if the target harness is not signed in, locked, switched off,
not installed, an unsupported version or changing settings; `stop_thread` does
not wait for harness sign-in.

Fulcrum's version 3 manager must confirm that the caller covers the
destination's root and share allowances, including pending shares, or that
YOLO mode is on. A machine-wide Stop blocks both tools. A missing or older
Fulcrum manager also blocks them. The action transfers no shares or allowances.
Lever admits up to 16 pending calls. Each call has 180 seconds for delivery,
including time spent waiting for the person to approve it, for harness sign-in
checks and for a harness to acknowledge a steer. When a sign-in check outlasts
that deadline, verifying the final refusal may take up to five more seconds. If
the deadline or Stop All arrives before the
acknowledgement, delivery is uncertain. A late answer cannot queue the
message. Check the thread before retrying. Lever keeps up to 64 messages
awaiting queue or steering delivery. A queued receipt ends the call.

#### `list_harnesses`

This MCP tool finds enabled harnesses and the choices they offer in the
calling thread's folder. The caller must belong to a live turn. It cannot
supply another thread or folder. A Stop, move, archive, deletion or loss
of the session ends the lookup. Lever checks the project folder before
probing, before checking unknown efforts and before returning choices.
A moved or replaced project folder stops the search.
For delegated work check `delegate_targets`
in the parent thread. A catalog match grants no access.

All arguments are optional. For example, to find a Model and effort by
the words the person used, pass

```json
{"search":"Gemini Neon 8 High","instance":"work"}
```

- `instance` selects one exact enabled instance ID. Without it the tool
  checks up to eight enabled instances per page in settings order.
- Pass the returned `next_instance` as `start_instance` with the same
  search to continue, even when the current page has no matches. Stop
  when `next_instance` is `null`. Omit `instance` when paging.
- `search` matches words or parts of words regardless of case, in any
  order, across the instance ID, name and kind, Model and provider IDs
  and names, and one effort's ID and name. Use up to 16 words in 256
  characters. Search covers each selected instance's full visible catalog.
  A complete, case-sensitive Model ID comes first in that instance.
  Lever checks its unknown efforts ahead of partial matches, in settings
  order when more than four instances offer the same ID.
- `include_hidden` includes Models hidden in Settings. It defaults to
  `false`. Added Models, stars and the person's order apply to the results.
- `refresh` asks for a fresh catalog. It defaults to `false`. Lever
  probes a runnable instance on the first lookup in a folder. A focused
  search can check unknown efforts for up to four matching Models.
  A broad listing never starts one probe per Model. If the refresh fails,
  a note identifies any saved choices returned for that instance.

The tool returns JSON in the MCP text result. `instances` contains each
match's `id`, `name`, `kind`, `state`, `modes`, visible `default_model` or
`null`, `models` and `omitted` Model count. Each Model has `id`, `name`,
`provider`, `provider_name`, `starred`, `efforts` (pairs of `id` and
`name`) and `efforts_known`. With `efforts_known: true` an empty list
means there is no effort selector. A failed probe leaves unknown efforts
unknown. An unavailable instance has a status and an empty list. Launch
arguments, environment, keyring values, account details and raw probe
errors stay out of the result.

A listing puts stars first and includes up to eight other Models. Any
query returns at most 24 Models per instance and 64 KiB overall. Check
`omitted_instances`, `omitted` and `note`, then narrow the search or
specify an instance. Up to four lookups run at once, each for up to
24 seconds.

#### `models`

Lists the Models an instance offers through its harness adapter,
starting a short-lived probe harness on demand if needed. Pass `"instance": "<id>"`
to query a specific instance (defaults to the starting instance), `"refresh": true`
to restart an idle probe harness first (for instance after signing in to a
provider), and `"include_hidden": true` to include Models hidden in the
instance's `models.hidden` list. Pass `"cwd": "/absolute/path"` for the Models
offered in that working directory: OpenCode and ACP harnesses read their
Models and default per directory, so a project with its own provider offers
Models the person's home may not. Without `cwd`, or for Claude Code, the Models
are those of the person's home. A thread's Model and its checks follow the
Models of the thread's own `cwd`. The drawer also supplies the working
folder of an unsent project draft. Lever checks saved project folders
before using their catalogs, including on a cache hit. Lever saves a
fingerprint of the checked working folder and its ancestors with the
offers. If a symlink points to another valid project or a subfolder has
been replaced, Lever asks the harness again. It also asks again for
choices it read without a folder check before the first project was
registered.

An open session can predate the first project. Its live updates cannot
supply offers for a checked folder. On the next idle send, Lever
reopens the session by its saved ID in the checked folder. If a helper
still needs the session, Lever asks you to try again when it finishes.
A move that detached the session starts a new one there.

Lever checks the working folder of a project thread even when its
harness reads Models at home. This applies when resuming a session
and before a queued message, a wait or a task result starts a turn.
While the check runs, the message stays in the queue, the wait keeps
its event and the result stays with the task. Stop still applies.

For a visual Share on a project send, Lever checks the folder again
when the capture finishes. The image stays in memory and the same
capture goes with the message. If the folder changed, Lever refuses
the send and discards the capture.

If a probe waits for a harness to start, Lever checks the folder again
before asking for Models or efforts. It also checks before saving or
returning the answer. A folder change stops the probe and leaves the
last verified choices intact. Concurrent refreshes for the same project
folder share a read.
If another read keeps the harness busy, retry the refresh after it ends.

For a person's query with a single matching project, the reply includes
the project's [saved choices](#set-project-start) in `project_start`
when present. If the project inherits its harness, the reply names
the default instance that supplied those choices. A query without an
explicit `instance` uses the project's starting harness if one is set.
The same harness rule applies to `efforts`. A folder shared by several
projects supplies no implicit project choice.

Lever keeps each folder's catalog in SQLite across harness exits and
Lever restarts. Lever keeps up to 256 of the most recently updated
catalogs, up to 4 MiB each and 16 MiB in total. If an entry is too
large or falls outside that budget, Lever can ask the harness again.
It checks the instance's kind, program, arguments,
configuration folder, environment settings, free hosted Models setting
and detected version before reusing it. If a version check times out,
saved choices wait for a successful check. A settings file that cannot
be read leaves the saved catalogs intact. Changing those settings, rotating
a secret through Lever, disabling the instance or removing it discards
its saved offers. For Codex and Claude Code, a change in the keys present
in the keyring also discards saved offers. When Lever starts with the
keyring locked, the first unlock establishes which keys are present and
keeps those offers.
A `models` refresh with a `cwd` replaces that folder's
offers. A refresh without a `cwd` clears every folder for the instance,
for example after sign-in.

While sign-in is unknown, `models` can still return a saved offer for the
folder. You can remember an access mode from that offer. Lever refuses a
refresh or a request that needs a new probe until it can check sign-in.

A probe or a live session updates Models, modes, efforts and switches. Claude Code
and Codex can report efforts for all Models together. ACP reports the
current Model's selector and can check another Model on demand. Opening
a thread record does not run a catalog probe.

Request:

```json
{"op":"models"}
```

Reply:

```json
{"reply":"models","instance":"opencode","supported":true,"models":[{"id":"stub/stub-1","name":"Stub One","provider":"stub","provider_name":"stub","switches":[]}],"default":"stub/stub-1","free_hosted_models":false,"modes":[{"id":"ask-first","name":"Ask first"},{"id":"full-access","name":"Full access"},{"id":"plan","name":"Plan"}],"steering":true}
```

- `supported`: `true` when the harness exposes Model selection (or reported
  that no Models are currently available), `false` otherwise.
- `models`: `{id, name}` entries offered by the harness (empty when none are
  available), each with the `provider` the harness has it from and that
  provider's `provider_name`, when the harness says. `name` is the Model's
  name without its provider. `switches` lists the Model's
  [switches](#set-switch), each as `{id, name, description}`. The description
  says what the switch does and what it costs. The list is empty for a Model
  with none. It is absent while Lever has not read them, as for a Model added
  by ID before its first turn, and a default switch can then start on.
- `default`: the harness's default Model ID, or `null`.
- `free_hosted_models`: Lever's saved setting.
- `modes`: the modes Lever offers for this harness, as `{id, name}` entries:
  those of `ask-first`, `accept-edits`, `auto`, `plan`, and `full-access` the
  harness supports, in that order. Empty when the harness reports no modes.
- `steering`: `true` when the harness last started said it can take a message
  into a turn under way (see `send`).

Errors include `no-harness`, `working`, `harness-error`, `project-error`
and `invalid-request`.

#### `set-free-models`

Saves the person's choice for OpenCode's free hosted Models. When changed, an
idle harness is stopped immediately (or as soon as active work finishes, while
refusing `send`, `models`, and `set-model` requests with `working` until the
restart completes) so the next start applies the new
`OPENCODE_DISABLE_FREE_MODELS` and `OPENCODE_DISABLE_MODELS_FETCH` settings,
and a `free-models` event is pushed to connections that sent `watch`. Either
socket may change this setting.

Request:

```json
{"op":"set-free-models","enabled":true}
```

Reply:

```json
{"reply":"free-models","instance":"opencode","enabled":true,"models_chosen":true}
```

Errors: `invalid-request`, `storage-error`.

#### `set-model`

Sets a thread's Model (and optionally target harness `instance`) to one offered
by the target harness, applying it through ACP's `session/set_config_option` on
an active same-instance session (or validating against the target harness's
offered Models, recording a pending move when `instance` differs from
`session_instance`, and applying it on the next turn) and saving it on the
thread in SQLite. A `thread-updated` event follows when the thread's target,
Model, mode, effort, or pending move changed. On cross-instance picks, the
`model-set` reply also carries `instance`, `harness_name`, and (when mode
changed) `mode`. An effort is a level of one Model, so a thread given another
Model on the same instance takes the effort the harness has its session at (or
none until its next turn when it has no session), while a cross-instance pick
preserves supported effort, clears known-unsupported effort, or reconciles
uncached effort via a background probe.

While a child works, only the person can [move the parent](#moving-a-parent).
The parent can change Model between turns. The child keeps its Model.

Request:

```json
{"op":"set-model","thread":"t-01a2b3c4d5e6","model":"stub/stub-1"}
```

Reply:

```json
{"reply":"model-set","thread":"t-01a2b3c4d5e6","model":"stub/stub-1"}
```

Errors: `no-harness`, `no-thread`, `working`, `needs-history`, `instance-off`,
`instance-removed`, `not-installed`, `not-signed-in`, `locked`,
`unsupported-version`, `unsupported`, `no-model`, `invalid-model`,
`refused`, `harness-error`, `invalid-request`, `storage-error`.

#### `efforts`

Says the effort levels of one Model the harness offers, starting the harness
on demand if needed. A Model with none has an empty list. A level's `id` is
what `send` and `set-effort` take, and its `name` is the harness's.
Pass the same optional `instance` and `cwd` as for [`models`](#models).
Omitting `cwd` asks for the levels at home. For a harness whose Models
depend on the working folder, even the same Model ID can have different
levels in two folders. Lever keeps both the probe and its answer with the
instance, folder and Model they belong to.

Request:

```json
{"op":"efforts","model":"stub/stub-1"}
```

Reply:

```json
{"reply":"efforts","instance":"opencode","model":"stub/stub-1","efforts":[{"id":"low","name":"Low"},{"id":"high","name":"High"},{"id":"default","name":"Default"}]}
```

Errors include `no-harness`, `working`, `invalid-model` (a Model the harness
is known not to offer), `harness-error`, `project-error` and `invalid-request`.

#### `set-switch`

Turns one switch of a thread's Model on or off from its next turn. `switch`
is an `id` from the Model's `switches` in [`models`](#models). One the thread
already has can be turned off even when its Model no longer offers it.
Either change is refused with `working` while a turn works. Only the
person can change a switch, since each can cost more. A connection from a
thread gets `unauthorized`.

Request:

```json
{"op":"set-switch","thread":"t-01a2b3c4d5e6","switch":"fast","on":true}
```

Reply, with every switch of the thread:

```json
{"reply":"switches-set","thread":"t-01a2b3c4d5e6","switches":{"fast":true}}
```

A `thread-updated` event with `switches` follows. Errors: `unauthorized`,
`no-thread`, `working`, `invalid-switch` (the Model does not offer it, with
the IDs it does offer, or Lever has yet to read its Models),
`invalid-request`, `storage-error`.

#### `set-effort`

Sets a thread's effort, which applies from its next turn. `null` leaves the
effort to the harness. Either socket may set it.

Request:

```json
{"op":"set-effort","thread":"t-01a2b3c4d5e6","effort":"high"}
```

Reply:

```json
{"reply":"effort-set","thread":"t-01a2b3c4d5e6","effort":"high"}
```

A `thread-updated` event with the effort follows. Errors: `no-thread`,
`working`, `invalid-effort` (not a level of the thread's Model, where Lever
knows the Model's levels), `invalid-request`, `storage-error`.

#### `commands`

Reports the last list of commands the thread’s session supplied. Without
a `thread` or a list from its session, Lever uses the session it opened
to read the harness’s Models. Lever replies immediately. If it has no
list and has yet to finish that check, `known` is `false` and Lever starts
the check if needed. A request with `thread` gets that thread ID back.
With `fallback: true`, the reply uses the instance list. A report from
the thread’s session takes precedence, even when empty. A Codex thread
also offers `/compact` while it waits for its session.

Connections that sent `watch` receive updates in `commands` events. If
the check finishes without a list, Lever allows a quarter second for
the command notification, then reports an empty list. If the check fails
or takes more than five seconds, waiting drawers also get an empty list.
A later request can retry, and a later notification updates the list.

Request:

```json
{"op":"commands"}
```

Reply:

```json
{"reply":"commands","instance":"opencode","known":true,"commands":[{"name":"review","description":"review changes","hint":"commit, branch, or pr"}]}
```

- `commands`: each command's `name`, the harness's `description` of it, and
  the `hint` the harness gives for what to type after it, when it gives one.
  Live thread descriptions for `/context` or `/compact` can include the last
  reported context use and tokens remaining. Counts describe the current
  window. Account spending and cumulative session totals are separate.

Errors: `no-harness`, `no-thread`, `invalid-request`, `storage-error`.

#### `list`

Lists unarchived threads in Lever's database, newest activity first. Pass
`archived: true` to include archived records. Archive hides a thread and ends
its processes, while keeping the contents of the record.

A thread with `conversation: true` is its project's conversation. Match
the row's `project` to the stable ID from [`projects`](#projects-open-project-add-project-folder-choose-project).
List updates carry the same marker. Include archived rows when looking up
the conversation. An archived conversation keeps its place until restored
or deleted. With no marked row, offer a draft. The first
[project message](#send) establishes the association.

Request:

```json
{"op":"list"}
```

Reply:

```json
{"reply":"list","threads":[{"thread":"t-01a2b3c4d5e6","title":"List the files","cwd":"/home/crowbar","started":1764000000,"updated":1764000005,"order":1,"turns":1,"state":"done","working":false,"waiting":false,"mode":"ask-first"}]}
```

- `state`: the current turn's state (`"working"`, `"done"`, `"stopped"`,
  `"failed"`, `"interrupted"`, or `"idle"`), or `"working"` while any subagent
  of this thread is still working or a command of it runs in the background.
  A message that continues after a report can have a lower number than
  that report. `turns` still counts both.
- `working`: `true` while a turn, a subagent, a background command or a
  listening server is running on this thread.
- `waiting`: `true` while a request of this thread (or one of its subagents)
  waits for the person, while a delegate that has ended its turn can't answer until
  the person decides about [interrupted work below it](#passing-work-on), or while a
  task this thread gave [`needs`](#tasks) the person to start.
- `result_on_hold` is true when the person can resume work or return results
  on the owning thread and its own assignment has ended or it had none.
  It is omitted while a move to another harness is pending and for results
  that still come automatically. An open assignment that waits for your
  decision goes on showing `waiting`. The drawer counts each owner once
  and can take you to it even when its row is folded into another thread.
- `pending` on the surface socket lists the requests waiting for a person,
  including Share cards. Each entry has a short `title` and a `link` for
  [`open-request`](#open-request). Private input and Share cards have fixed
  titles. Other titles use the first line, up to 80 characters. The list
  omits answers, details and captured content. An empty list is omitted.
- `decisions` on the surface socket gives the [safe context](#decisions)
  for each waiting request and each task or group the person needs to
  decide about. A held group can be listed even when `waiting` is false.
  Fulcrum reports its own asks to the shell separately. An empty list
  is omitted.
- `queued` is true while a sent message waits behind a turn. Omitted when
  false. A draft still in the drawer has no effect on this field.
- `subagents`: how many subagents this thread has.
- `mode`: the thread's mode.
- `model`: optional Model ID last applied to this thread, omitted when unset.
- `effort`: optional effort of this thread, omitted when it has none.
- `unread`: `true` from the end of a turn, done or failed, until the person
  looks at the thread (`seen`), or once they mark it (`mark-unread`). Omitted
  when `false`. A turn the person stopped, or a restart interrupted, marks
  nothing.
- `titling`: `true` while a Model writes the thread's title. Omitted when
  `false`.

A `list` request with `watch: true` also subscribes this connection to metadata
updates for **all** threads, including archived threads so their work can drive
the Mark. The reply is the complete list. Each entry has an `archived` boolean
and an `order` number that breaks ties in `updated`.

A `thread-changes` event carries only the affected summaries and the IDs
of threads to remove. It can cover several events at once.

```json
{"event":"thread-changes","threads":[],"removed":["t-01a2b3c4d5e6"],"finished":false}
```

Remove the IDs in `removed` and replace or insert each summary by `thread`.
Keep the list in descending order by `updated`, then by `order`. If an
update could not be sent, a `threads` event with `threads` and `finished`
replaces the entire list on the next successful update. Watch again after
reconnecting to receive a fresh list.

```json
{"event":"threads","threads":[],"finished":false}
```

In both events `finished` says a turn or subagent ended. Lever sends updates
on lifecycle, title, harness name, project membership, queue and request
changes. Only the surface receives pending request links in either event.
Lever does not send an update for each piece of text. Watching never starts a harness
or subscribes to thread contents. Use `resume` for one thread's record.

#### `archive` and `delete`

The person can leave a thread in lists and search with
`{"op":"finish-thread","thread":"t-example","turns":3,"finished":true}`.
Lever requires the current turn count and an idle thread, including its
attached work. The `thread-finished` reply carries the thread, count and
flag. Set `finished` to false to mark it active. A new message also
clears the flag when Lever accepts it, including into a queue or
an automatic turn already under way. The default is false. Time,
read status and a completed turn leave this choice alone.

```json
{"op":"archive","thread":"t-example"}
```

```json
{"op":"delete","thread":"t-example"}
```

Replies and events:

```json
{"reply":"archived","thread":"t-example","archived":true}
```

```json
{"reply":"deleted","thread":"t-example","warning":null}
```

```json
{"event":"archived","thread":"t-example","archived":true}
```

```json
{"event":"deleted","thread":"t-example","warning":"Could not delete an earlier session on the harness; its copy may remain."}
```

The `deleted` event carries the reply's `warning` when there is one, and
leaves it out otherwise.

A [paired move](paired-threads.md#when-a-move-stops-partway) leaves an
archive that cannot be restored. A pending delivery blocks deletion.
If the pairing was removed before confirmation, `delete` returns
`confirm-archive-delete` with the thread and a warning naming the other
machine. Show the warning and ask the person. Only after confirmation
repeat `delete` for the same thread with `"reviewed_archive":true`.

##### Windows that are still open

A window the thread opened may be on one of the person's workspaces, with work
in it that is not saved. Ending the thread's processes would end it too. So
`archive` and `delete` first have Fulcrum ask those windows to close
(`close_windows`), as their own close buttons would, and change nothing until
all of them are gone. A terminal counts as any other window. Windows left in the
Agent's workspace are not asked and end with the thread. Without a window on
the person's workspaces there is no extra step.

While windows are open, the reply is `closing`:

```json
{"reply":"closing","thread":"t-example","revision":"…","end":"archive","windows":["Workspace 2: Editor — notes.txt"],"count":1,"asked":true}
```

It has up to three short names and the number of windows still open. A name has
the window's workspace, its app and its title without the app. The usual reply
follows on the same connection once they are gone, with the usual events. After
two seconds the thread's entry in `list` has the same fields under `closing`, so
that every client can say what is waited for, also one that connects later.
`asked` is false when Fulcrum is too old to ask or did not answer. The entry
then has `closing` at once, and the archive or delete goes on when the person
has closed the windows.

An app may be asking about unsaved work, and the person may take as long as
they like to answer. But an archive or a delete that they have since given up
on must not happen when they close the window later. So `closing` gets
`"paused":true`, and nothing ends by itself from then on, in two cases:

- A window that opened after the others were asked has closed, and one of the
  others is still open two seconds later. The person canceled what the app
  asked.
- A window has been open for a minute. An app can also ask inside its own
  window, where Lever cannot see what the person chose.

The entry then says which windows are still open. Once they are gone it stays,
with a `count` of 0, until the person answers or sends the same request again.

Only the person can answer:

```json
{"op":"answer-closing","thread":"t-example","revision":"…","end":true}
```

With `end` true, Lever archives or deletes the thread now and what is unsaved in
the windows it named is lost. That counts only for exactly what the person was
shown. `revision` is the one `closing` has in the list, or had in the reply, and
it changes with the end (an archive, a delete or a project's archive), the
thread or project, and the set of windows. A wait that begins after the person
kept the thread has another, also for the same windows. The list keeps the last windows it
named while Lever makes sure that they are gone, and an answer to those still
counts. For an earlier one Lever ends nothing and replies `closing` with what
waits now. For one that counts it looks at the windows once more. If another has
opened, it asks that one to close, ends nothing and replies `closing` as well.
If Fulcrum does not answer, Lever ends nothing, replies `refused` with the
`thread` to the client that answered, and the wait goes on.

With `end` false, or when the person sends the thread a message, the reply is
`kept` and the thread is as it was. That holds with any `revision`, since
keeping a thread loses nothing.

Another client than the one that sent the `archive`, `delete` or
`archive-project` may answer. Both then get the reply, and only the client that
sent `archive-project` gets its `request` back. An error in the other's reply
names the `thread` it answered for.

- A window waited for stays so when the person moves it to another workspace or
  back to the Agent's. One that opens later is waited for too, on any
  workspace: Fulcrum opens an app's new window in the Agent's workspace, also
  when it asks about unsaved work. Its name then begins with “Agent’s
  workspace:”. It is not asked to close, since it may be what an app asks the
  person. The same request again asks every window that is open then.
- The windows must be gone for half a second, so that an app can finish saving
  or open what it asks in another window. Lever looks once more before it ends
  the thread. If Fulcrum does not answer, nothing ends and Lever looks again
  after five seconds. Once the two seconds have passed, the list then has
  `closing` with a `count` of 0 and no `paused`, also when it named no window
  before.
- A turn goes on while windows are waited for, and is interrupted with the
  archive. A thread that works when its windows are gone is not deleted: the
  reply is `working`.
- Archiving a thread waits for its own windows. Its attached threads are only
  stopped, so theirs stay open.
- A newer `archive`, `delete` or `archive-project` for a thread takes the place
  of the one that waits, whose reply is `kept`, also when the same client sent
  both. Only the same request again from the same client gets one last reply for
  both. For `archive-project` that means the same `revision` and `request` too.
  If the list already showed the earlier one, it shows the newer one at once.
  A window that had opened while the earlier one waited still counts as what an
  app asks.
- While Fulcrum is away Lever keeps waiting. A request that comes while Fulcrum
  does not answer waits for the windows it last told of. If Lever knows of none
  to wait for, the request is `refused`: silence and errors never mean that no
  window is open. Only when nothing listens on Fulcrum's socket is no window
  left. The wait is in memory alone: when Lever starts again, the thread is
  as it was.

Stop, a harness that exits and the end of Lever ask no windows.
`src/service/closing.rs` keeps what waits.

##### What each does

Archive hides the thread from ordinary lists, replies `archived`, and when
archiving (`archived: true`), ends that thread's harness and every process in
its control group (interrupting any turn still running and withdrawing any
waiting request). Its waits and schedules stay on hold until the person's next
message to it. It keeps all turns in SQLite so the record remains readable
with `resume`. Archiving a parent also stops attached work and suppresses
outstanding returns. It saves the hold on the children's waits with the
archive so a restart cannot wake them. Its children remain readable in
their own threads.
If Lever saves the archive but cannot yet drop a queue or hold a wait,
it broadcasts `archived`, replies `storage-error` and retries the failed write.
Use `archive` with `archived: false` to restore visibility. This starts no work.

For a project, only the person can request, confirm or restore an archive.

1. Send `{"op":"preview-project-archive","project":"p-book"}`.
   Lever returns `project-archive-preview` with the name, primary
   folder, revision and counts of member threads, attached threads
   outside the project, work in progress, requests, queued messages,
   pending reports, running actions, waits, time schedules, Claude Code
   jobs (`session_jobs`) and windows on the person's workspaces.
   The review includes up to three short names each for attached
   threads, working threads, requests, waits, schedules and windows.
   The revision covers the work beyond the names shown, and no windows.
   Closing the review needs no request and stops nothing.
2. Send `{"op":"archive-project","project":"p-book","revision":"…"}`
   with the exact revision. A changed review requires a fresh decision.
   A project with no scheduled work follows the same path. Lever first
   has the windows of the member threads
   [asked to close](#windows-that-are-still-open). Attached threads
   elsewhere are only stopped, so their windows are left alone. While a
   member's window is open the reply is `closing` with the `project` and
   nothing is archived or stopped. The threads with such windows have `closing` in the list,
   and `answer-closing` on any of the project's threads answers for the
   project. If work changed meanwhile, the archive is refused and needs
   a new review. Lever then saves
   which threads it put away, withdraws requests, stops work, drops
   queued messages and pending reports, holds saved waits and ends
   Claude Code jobs and Shares.
   Stopping attached work elsewhere leaves its records where they were.
   The `project-archived` reply supplies the project and its `archive` ID.
3. Send `{"op":"restore-project","project":"p-book","archive":"…"}`
   with that ID. The reply omits the archive ID. Messages, notes, settings,
   files and project copies are still there. Threads archived separately
   stay archived. Restore starts no harness, grants no access and leaves
   waits and time schedules held until a new message in their thread.

Each operation accepts an optional `request` for matching replies and
errors. While the project is archived, read saved messages with
`transcript`. Restore the project before sending or restoring one of
its threads. Undo only restores visibility. It can’t replay a command
or take back a message that has already reached a Model.

Delete gives `working` while a thread works, a task on it is active or a
Model change is pending. Stop it and wait first. A parent with an attached
child also gives `working`. [Make its children independent](#promote) or
delete them first. Each deleted child leaves its task and outcome in the
parent, with no child link. Deleting the former parent removes its record
and any pending return. An independent thread keeps its own history,
the source identifiers and its read-only limits.

For a thread that can be deleted, Lever asks its harness (or a short-lived
harness process if the thread's harness already stopped) for `session/delete`
when it advertises that capability, then ends the thread's harness and every
process in its control group, removes the thread and its turns, acts, and
notes, and replies `deleted`.
A harness error keeps the record and reports `harness-error`. When the harness
has no delete capability, Lever deletes its own record and returns a `warning`
that the harness's copy may remain. No history is loaded or prompt sent during
deletion. Threads without a harness session are deleted without starting one.
Both operations emit matching lifecycle events to record subscribers and
refresh list watches. Unknown IDs return `no-thread`; malformed fields return
`invalid-request`; failed database writes return `storage-error`. The `error`
reply that refuses either operation carries the request's `thread`, so a
client that asked from a row in its list, with another thread open, does not
take the refusal to be about the open one.

#### `rename`, `regenerate-title`, `mark-unread`, `seen`, and `transcript`

A thread's title is the first line of its first message until its harness, a
Model, or the person gives it another.
The harness's own title for its session never replaces one a Model or the
person wrote.

- `{"op":"rename","thread":"t-...","title":"..."}` is the person naming the
  thread. The title is kept on one line, and an empty one, or one over 200
  characters, is refused (`invalid-request`). It ends a title a Model is
  writing for that thread. Replies `{"reply":"ok"}` and broadcasts
  `thread-updated` with the `title`. A rename moves the thread nowhere in the
  list: `updated` stays.
- `{"op":"regenerate-title","thread":"t-..."}` has a Model write the title
  again from the thread so far. It replies `{"reply":"ok"}` at once, when the
  title is asked for, so nothing the connection sends next waits on a Model.
  The title comes as `thread-updated`, and stands over one the harness gave
  its session meanwhile. When none is written, connections that watch the
  thread list get a `title-failed` event that says why. A thread that is
  being titled already answers `ok` and starts nothing. A thread whose
  history Lever has yet to read from its harness is refused (`needs-history`).
- `{"op":"mark-unread","thread":"t-..."}` marks the thread unread, and
  `{"op":"seen","thread":"t-..."}` says the person looked at it. Each replies
  `{"reply":"ok"}`, and broadcasts `thread-updated` with `unread` when that
  changed it. A `seen` for a thread that has gone is answered `ok` too: a
  client says it on its own, and there is nothing to refuse.
- `{"op":"transcript","thread":"t-..."}` replies
  `{"reply":"transcript","thread":"t-...","markdown":"..."}`: the thread as
  Markdown, its title as a heading, then the person's messages under **You**,
  messages from another thread under **From** and its title, and answers
  under **Agent**. A message sent while a turn worked appears where the
  harness took it into the answer. Lever reads the record and starts no
  harness.

A refusal of one of these five is not an `error` reply. It is
`{"reply":"thread-refused","thread":"t-...","code":"...","message":"..."}`,
with the codes an `error` has (`no-thread`, `invalid-request`,
`needs-history`, and those of a harness instance that cannot run), so that a
client does not take it to be about the thread it has open or a message it is
sending.

**How a Model writes a title.** Lever starts a harness process of its own for
the one title, opens a session in it that is no thread's, gives it one prompt
with the thread's first message and its newest turns (8,000 characters at
most), and takes the first line of the answer, without the quotes or the full
stop a Model adds, up to 80 characters. For both a first title and a
replacement, Lever keeps the person's own words and omits messages and
answers that used project notes. The run is given none of CrowbarOS's
tools, anything it asks to do is refused and ends it with no title, and it is
ended after 90 seconds. Claude Code is started so that it saves no session of
it, runs none of the person's hooks, and has none of its own tools or the
person's tool servers (`--no-session-persistence`, `--tools ""`, and
`--strict-mcp-config` unless the machine's tool servers are managed for
it). Another harness keeps its own tools in the run, and
what it lets a session do without asking, Lever cannot refuse. A run whose
title is no longer wanted, because the person named, archived, or deleted the
thread meanwhile, is ended the same way. A harness that can delete a session
deletes the run's, and discovery never lists it as a thread. When the run
ends, its process and every process under it are ended. A thread that is
being deleted is refused a title (`working`). A run cut short when Lever
stops is ended without its session being deleted. Two titles are
written at once, and the rest wait.

**Which Model writes it.** `titles` in `lever.json` names a harness instance
and one of its Models (`set-title-model`). With none set, or when that
instance is off, removed, not installed, locked, or a version Lever does not
support, the thread's own harness writes the title, on its small Model where
Lever knows one (Claude Code's `haiku`) and on the thread's own Model
otherwise. An instance that is not signed in is tried all the same, since it
may still have a Model to offer, as OpenCode does with its free hosted
Models. A run that starts and then fails writes no title, and Lever tries no
other harness.

**A new thread's first title.** A new thread on Claude Code is titled by a
Model when its first message is sent, since Claude Code titles no session
Lever drives. A program that speaks the Agent Client Protocol (`acp`) may
title its own sessions, so there Lever waits: when the thread's first turn
ends `done` and the title is still the first line of the message, a Model
writes it, from the message and its answer. A first turn that fails or is
stopped asks for none. OpenCode titles its own sessions, so Lever spends none
of its Model on a first title: there the person asks with `regenerate-title`.

#### `projects`, `open-project`, `add-project-folder`, `choose-project`

Use **Add project** in the drawer to open a folder or create one.
Opening an existing folder leaves the files alone. A project stays
available when it has no threads or all its threads are archived.
You can still ask a question directly without choosing a project.

The person and the drawer can manage projects without starting a
harness. Each project has an ID, a display name, a primary folder and
optionally more folders. Two projects can have the same name. Follow
the ID when selecting one and show the path to tell them apart.
Home and the filesystem root cannot be project folders. A question at
home stays outside projects. [Who can read a thread](#who-can-read-a-thread)
explains how a choice changes what the Agent can find.

- `{"op":"projects","watch":true}` returns `reply: "projects"` with
  `projects` and the home directory in `home`. It subscribes to
  `event: "projects"` with the latest list. While a client watches, Lever checks
  saved folders every three seconds. If three checks stall, further
  scans wait for a worker to return. The optional `hidden` list holds
  projects removed by the person, projects with no matching folders and
  [archived projects](#archive-and-delete). The latter have an `archive`
  ID and require `restore-project` to return.
  Clients use it to recover folders and identify the source of a thread
  move. Only `projects` lists destinations. An automatically hidden project
  returns when an original folder is back at its saved path. A replacement
  requires explicit recovery.
  Omit `watch` for a single read. Each entry has `id`, `name`, `primary`
  and an optional `folders` array of additional paths. An absent `pinned`
  means false and an absent `icon` means `folder`. The
  `folder_identities` map keys the saved directory identity by path for
  the primary and additional folders. The desktop launcher checks this
  value before opening a saved folder in Files or a terminal.
  When present, `start` holds that project's [starting choices](#set-project-start).
- `{"op":"update-project","project":"p-book","name":"Field notes","pinned":true,"icon":"pencil"}`
  changes the name, pin or icon. See
  [`update-project`](#list-projects-and-update-project).
- `{"op":"remove-project","project":"p-book"}` removes a project from
  the lists and returns `ok`. Only the person can remove a project. Lever
  keeps its files, copies, settings and thread history. Verified threads can
  still read history, send and stop work, and use their own project's saved
  actions. Forks and side conversations keep their source's membership.
  Starting a conversation in the folder doesn't select a removed project
  or inherit its starting choices. Reopen the primary folder or an additional
  folder unique to the project, or use **Recover projects** to restore the
  project with its original ID. A
  shared folder change requires review of every owner, including hidden
  projects. Other manually removed owners stay hidden.
- `{"op":"open-project","path":"~/Book"}` opens the existing folder,
  resolving symbolic links. Include `"create":true` to create a new
  folder under an existing parent that can be written to. The drawer
  starts from `~/Projects`, which Lever creates when it is missing.
  Creation refuses an occupied name.
  If a client disconnects or the reply times out, Lever still registers a
  folder it creates. Check the project list before retrying.
  Reopening a known folder checks its identity. A missing or replaced
  folder needs attention before it can be used.
  On the first open of a clone and every retry, the drawer sends the
  reviewed absolute path and passes the launcher’s checkout identity
  as `expected_identity`. Lever refuses a different folder, a redirected
  path or a request to create a folder with that identity. Ordinary
  opens and creations omit this field.
- `{"op":"add-project-folder","project":"p-book","path":"~/Artwork"}`
  adds an existing folder. A folder can belong to several projects.
- To start a thread in a project, pass its ID and primary path together
  in [`send`](#send). This chooses the project even if another project
  also includes that folder. A terminal sends its actual working directory
  and lets Lever find matching projects, including for a subfolder.
- The thread list has `project` for a known owner or `project_choices`
  for several possible owners. Lever checks existing and incoming
  working directories, including terminal sessions in subfolders, in
  the background. Lever checks up to 64 paths at once. After five seconds
  it can continue with other paths while a slow check finishes. At most
  three of eight folder workers can be matching threads at a time. If all
  three stall, matching resumes when one returns. Other folder actions
  can still use the remaining workers. Opening a project retries
  inferred matches whose folders were unavailable. An explicit
  **No project** choice stays in effect.
  The actual working directory stays with the thread.
  `{"op":"choose-project","thread":"t-book","project":"p-book"}` chooses
  an offered project after checking its folder again. A new overlapping
  project can turn a single inferred match into a choice. If a folder
  disappears, the person can still choose a verified remaining match.
  Pass an explicit `null` for **No project**. Explicit choices survive a
  restart and the addition of overlapping folders.

Opening a project, adding a folder or choosing a project replies with
`project-saved` and the chosen `project` ID or `null` on success.
Other working directories can match known folders without becoming
projects themselves. Unrecognized work stays in the list.
A thread process cannot use the person's project controls. The Agent
can still use `make_project` through its authenticated tool session.

#### `set-project-start`

In the drawer, open **Project settings** from a project's menu. In
[Lever Settings](../apps/lever-settings/README.md), choose **Projects**
and check the folder. Each menu shows the source of its choice.
**Use Lever Settings** resets one field. The person socket accepts
the complete set of overrides for a saved project ID.

```json
{"op":"set-project-start","project":"p-book","expected":{},"start":{"instance":"opencode","model":"stub/stub-1","effort":"high","mode":"ask-first"}}
```

Each of `instance`, `model`, `effort`, `switches` and `mode` is optional.
`switches` maps a [switch](#set-switch) to `true` or `false`, and one left out
is inherited by itself. In a reply or event Lever puts a project's switches
beside the rest, as `start_switches`, or `project_start_switches` in
[`models`](#models), so that a client from before switches still reads it.
Send the current `start`, with its `switches`, as `expected`, using `{}`
when absent. Omit a field from `start` to inherit it. Send an empty object to reset the project.
A stale edit gives `project-error`. On success Lever publishes the updated
project list and replies with the project's ID.

```json
{"reply":"project-saved","project":"p-book"}
```

Lever keeps these preferences in its local store, outside
the project's files. A reset can remove an unavailable choice even when
the folder or harness is gone.

Use [`models`](#models) and `efforts` with the project's primary `cwd`
before choosing a Model or effort. At the first message, check the
actual working directory again. Project choices apply only to the
selected project harness. When the project inherits its harness,
they apply only to the default instance. An effort or a switch saved with a
Model applies only on that Model. A default for a switch the Model does not
offer stays unused. While Lever has not read what the Model offers, the
first turn asks the harness for it, so a client shows the default as on.
A project mode must fit the starting access. A remembered choice or a
shared Ask first, Auto or Full access setting sets that limit directly.
A Codex mode pinned to one instance also keeps the folder’s access as
a limit. With neither choice, the folder’s setting or the built-in
default is the limit. Harness policy always applies. Saving these choices
cannot enable a disabled harness or grant an allowance. Delegation still
requires the instance and every enclosing folder to allow it. Starting
with project preferences leaves the person's global last pick alone.

#### `list-projects` and `update-project`

The person and the drawer can look up project details, including named
actions, without a Model. A thread uses `list_projects` through the
Crowbar bridge. It sees only its verified project, with the same
[thread count boundary](#who-can-read-a-thread) as `list_threads`.
An unassigned thread sees an empty list. An assignment has no general
project lookup. A harness helper can look up a project when it has
the same discovery access as the thread. Lever checks the live
session's working folder, including a subfolder of a registered project.
If a project was registered mid-turn and the session's folder cannot
be verified, try again on the next turn.

```json
{"op":"list-projects","search":"Book","pinned_only":true,"limit":8}
```

A search with no matches returns an empty page.

```json
{"reply":"project-list","projects":[]}
```

All fields after `op` are optional. Search matches part of a name,
ID or registered path. The page has 8 projects by default, up to 16.
Pass the returned `cursor` with the same filters to continue.
Pinned projects come first, then the ones with the most recent activity.
Each entry in the `project-list` reply's `projects` has an `id`, a
`revision`, a `name`, the primary `path`, additional `folders`, `pinned`,
`defaults`, `default_workspace`, `scripts`, `thread_count`, `exists_on_disk`
and `is_git_repo`. The Git flag checks for a local Git marker. The
`copies` field lists verified destinations on the newest page of managed
copies, without those held for a delegate's task. Use `copies_before` as `before` with [`project-copies`](#create-project-copy-project-copies-cancel-project-copy)
for earlier pages. Only the person socket includes `trusted_setup`.

```json
{"op":"update-project","project":"p-book","name":"Book","pinned":true,"scripts":[{"id":"pdf","name":"Build PDF","command":"make pdf","run_on_copy_create":true}]}
```

Use the ID or an exact, unique name. Only the fields supplied change.
The reply includes the project's ID and its new revision.

```json
{"reply":"project-updated","project":"p-book","revision":"<revision>"}
```

On the surface socket only `name`, `pinned` and `icon` can change. A
request there with `scripts`, `trusted_setup` or `defaults` changes
nothing and gives `unauthorized`. The person sets those in Lever
Settings or on the person socket.

A name is a single line of up to 128 bytes. The person can also set
`icon` to `folder`, `pencil`, `image`, `terminal` or `file`. A label
change leaves paths, folder identities and thread membership alone.
The person can rename, pin and choose an icon while the folder is
missing or replaced, in a request without actions, setup trust or new
starting choices. The Agent's edits always check the folder.
The icon is not part of the revision. The shell keeps its own display
order.

A [project watcher](#projects-open-project-add-project-folder-choose-project)
receives the latest summaries and can read the details again. Give
the revision from discovery as
`expected_revision` to guard an edit. Lever requires it to replace
existing actions, set `defaults` or change setup trust. An edit from an
older revision saves nothing and gives `project-changed`. Read the
project again before another try. The person's
`defaults` field follows [`set-project-start`](#set-project-start),
including its checks on advertised choices and access.

`scripts` replaces the complete list. Include the entries to keep.
Use up to 16 actions and 12 KiB of definitions in total. Each needs a
distinct `id`, a `name` and a single-line shell `command` of up to 4 KiB.
An `icon` is optional. An optional `folder` selects a registered project
folder. Omit it for the primary folder. Keep secrets out of commands.
Opening a folder, copying files and saving a definition run nothing.
Lever reads definitions from its own store. It never imports commands
from the project's files on its own.

Only a verified main session can call `update_project`. A plan or
read-only session cannot edit a project. Ask first, Accept edits and
Auto need a one-time decision on the actual changes. Full access can
edit directly when the harness confirms that access. Lever checks the
caller, project, saved choices, folders and access again after approval.
An Agent can suggest setup with `run_on_copy_create`. Only the person can
choose starting preferences or grant setup trust.

```json
{"op":"update-project","project":"p-book","expected_revision":"<revision>","trusted_setup":[{"script_id":"pdf","command":"make pdf","copy_path":"/work/copies/c-book"}]}
```

Review the saved command and the actual managed copy first. Send the
complete set of trusted pairs separately from definitions. An empty
list revokes them all. You can revoke all setup trust and reset starting
choices even if the folder is missing. Editing an action revokes its
trust, even if the edit is later reversed. Another copy or a replacement
at the same path needs its own review. For a Git copy, Lever verifies its
recorded branch before listing the destination, accepting trust or
running an action. Saving trust runs nothing. See
[setup during launch](#setup-during-launch) for the review and retry steps.

#### `project-goals` and `change-goal`

The person can read and change goals on either client socket. Use the
saved project ID and the thread marked `conversation` in [the
list](#list). The terminal resolves an exact name or ID using a single
read of the project list, including hidden namesakes.

```json
{"op":"projects"}
```

```json
{"reply":"projects","home":"/home/crowbar","projects":[{"id":"p-book","name":"Book","primary":"/work/Book"}]}
```

The goal operations carry their own `version` inside the version 1
connection. A read starts no work and needs no harness. With no
conversation, there are no goals. Do not send to create a conversation
for a read.

```json
{"op":"project-goals","version":1,"project":"p-book","thread":"t-01a2b3c4d5e6"}
```

```json
{"reply":"project-goals","version":1,"project":"p-book","thread":"t-01a2b3c4d5e6","idle":true,"capacity":{"running":0,"waiting":0,"waiting_with_place":0,"limit":8,"source":"default","tasks":[]},"latest":{"turn":1,"message":"Check the references and compare two endings.","shortened":false},"goals":[{"goal":"g-01a2b3c4d5e6","turn":1,"source":"Check the references and compare two endings.","text":"Check references","revision":1,"state":"open","actor":"terminal","change":"add","changed":1790000000}],"status":{"g-01a2b3c4d5e6":{"kind":"waiting","next":"No work underway. Send a message for this goal.","requests":[]}}}
```

Omit `goal` for current revisions in creation order. To inspect earlier
wording, include a goal ID in `goal` for that goal's revisions, oldest
first. When `next` is present, repeat the same query with its value as
`after` for the next page. The optional `request` identifies the read
in the reply or refusal. `latest` shows the opening message of the
latest turn the person started. Steering during that turn leaves its
opening message unchanged. To check an older draft, pass its turn
number as `source_turn`. The reply includes a `source` preview with
the same fields as `latest` only if that turn still exists and the
person started it. A shortened preview cannot stand for the whole message.
Each goal's `turn` and `source` identify the original message and show
its first 256 characters. Use a message link such as
`crowbar-thread://t-01a2b3c4d5e6#turn-1` to read it in full. `changed` is the time of the change in Unix seconds.
For a change made by the Agent, `actor` is `agent` and `changed_turn`
names the person's request for that change. A link such as
`crowbar-thread://t-01a2b3c4d5e6#goal-g-01a2b3c4d5e6` identifies the
goal in its owning conversation.

Current pages include `capacity` for the whole project. History omits it.
`running` and `waiting` count each admitted assignment once. A task can
wait for its prompt, an answer from the person, a prerequisite, its
own delegates, a retry or another machine. A delegate that reclaims a
place to answer waits until its return prompt is sent. A live session
can confirm a send even if Lever could not save its receipt. Waiting for
desktop approval or for Lever to save a result also holds a place.
`waiting_with_place` counts the waiting tasks that still hold a place.
Add it to `running` to find how many places are in use. Refusals and
queued conversation messages count toward neither total.
`source` is `project` for a project setting, `default` for the default in
Lever Settings or `unavailable` when the settings cannot be read. Only the
first two include `limit`. There is no cost estimate.

`tasks` lists up to 32 assignments for goals and 32 other assignments in
saved group and member order. Both counts include omitted rows. Each row
names the `task` and `parent`, with `purpose` when given and `goal` and
`revision` when assigned to a goal. A waiting task includes `waiting_for`.
Only ready starts have a one-based `position` in the shared queue.
Tasks already checking a place come first. A task waiting for the parent
or for another attempt has no position. If the queue changes between
pages, both clients discard the partial list and try once more.

The list leaves out briefs. A group still counts against the project
that admitted it if its parent moves. A row appears only when the
project and every thread from the parent to the origin are visible.
Attached Side threads stay private. Use [tasks](#tasks) in the parent
for details.

`routes` lists up to eight recent local destinations. A history entry
shows just its revision. A correction receipt shows earlier work.
Replaying a correction keeps the saved instructions and revision.
The routes reflect what has happened since, including a task that
has finished stopping.
`earlier_routes` means more work is on record. Each route names the
revision, source turn, harness instance, mode, optional access limit
and copy ID, and the task ID for an assignment. `destination` names
the actual thread and turn when available. After a retry, the link
opens the last confirmed handoff. If none was confirmed, it opens the
last possible handoff before a failed start. Deleting the child removes
the link but keeps the delivery record. Check `sent` and `uncertain`
before acting. `review` flags sent or possibly sent work
that a correction superseded. `independent` puts the child outside
the goal's control. On the list and in history, `unavailable` keeps
the receipt visible without offering a link to a thread Lever can
no longer open. Reread the list for current destinations.

For current goals, `status` maps the IDs on the page to the next step
in `next` and a `kind`. Collect all pages before sorting by `decision`,
`review`, `underway`, `waiting`, `finished`, then `stopped`. Preserve
creation order for ties. Older replies can omit status. These readings
leave the saved state and revision history unchanged.

- Each entry in `requests` identifies one pending request by thread,
  turn, request ID and `share` (false when omitted). An assignment
  waiting for approval can name its goal even before a child starts.
  Editing the wording withdraws a proposal made for a specific
  revision. A proposal that inherits its goal from the person's
  message stays with that message until a correction or Stop.
  Open the owner for the question. `desktop_asks` gives only an ID
  and the turn that asked. Check each ask on the desktop, where only
  the person can answer.
- `result` names the turn, state and goal revision, with a task ID
  and short answer excerpt when available. Lever records completion order
  even when several turns end in the same second. `answered` keeps the link
  to a saved answer even when the preview is empty. `changes` gives a
  saved file count and whether the comparison was incomplete. `check`
  names the most recently started test command Lever recognizes across
  the goal. A foreground check with no final report has an unknown
  outcome when the turn ends. A stopped
  turn shows that check as stopped. The command’s state makes no claim
  about coverage or integration.
- `integration` gives the latest [recovery point](#integrate-copies)
  and the goal revision selected for it. Read `point` with `inspect`
  for the current destination and check. A point can exist before
  any files change. A later failed, stopped or interrupted turn takes
  priority in `next` while the point stays available for review.
  After Stop, Finish or a correction, earlier points stay available
  without asking for a review when a new round of work opens.
  The open goal's Stop scope includes its running
  project actions in `project_actions`.
- `wait` gives an event and its source. `tasks` holds up to eight
  assignments, active ones first, with group and parent IDs, a child
  turn and copy when available, and a reason for a delayed start.
  For [alternatives](#versions), `version` gives the assignment’s
  `assigned_revision`, the group’s `decision` and any saved `chosen`
  turn. That record survives later work. Use `versions` to check the
  files and the current instructions before choosing.
  For a finished assignment in a copy, `changed_files` counts files
  with content changes when one complete turn covers the assignment.
  Zero requires a complete comparison of the same copy, including its
  folders, permissions, groups and Git state. Lever omits the count
  when another turn or a nested assignment could have contributed
  or when only metadata changed. A missing count leaves the work open
  for review. Active and queued tasks show their current state.
  `more_tasks` means earlier assignments and their copies may have
  changes outside this list.
- `version_groups` lists up to eight groups of alternatives with the
  parent `thread`, `turn` and `group` for each. Later assignments can
  fill `tasks` without displacing those links. When
  `more_version_groups` is true, open earlier assignments in the
  conversation to compare the other groups.
- `instruction_turn` names the latest ended turn the person addressed
  to this goal after its source. `decisions` links up to four recent
  answered requests. Their questions and answers stay in the owning
  threads.
- `evidence` gives up to four recent file returns and four note lookups,
  with `kind` (`file` or `note`), `thread`, `turn`, goal `revision` and
  `state` (`unchanged`, `stale` or `unavailable`). `earlier_evidence`
  signals a longer record. Lever compares size, modification time and
  change time under the observed root. A missing file, a link or a
  replaced root is unavailable. A file's `path` comes from the return.
  An available `note` and `note_revision` identify a note returned by
  `find_notes` during that goal turn. The revision check
  concerns the note itself. Lever does not fetch a referenced web page
  or read a document to verify a note. A hidden, moved or deleted
  source message withholds the reference. Forgetting the note leaves
  only the fact of a lookup at that turn.

Only the surface can use `open-goal-source`. Supply the conversation,
goal ID and revision, and the exact thread, turn and target to visit.

```json
{"op":"open-goal-source","version":1,"request":7,"project":"p-book","thread":"t-01a2b3c4d5e6","goal":"g-01a2b3c4d5e6","revision":1,"link":{"thread":"t-01a2b3c4d5e6","turn":1,"target":{"kind":"source"}}}
```

- Use `source` for the original message and `instruction` for the
  request recorded in `changed_turn`. Both can refer to a past revision.
- For `route`, give the zero-based `index` in `routes` and set `history`
  to true only for a revision from the history page. Lever checks the
  destination against that list and the assignment's current owner.
- Use `work`, `changes` or `result` for current evidence. For a result,
  set `reply` to true if `answered` is true or an excerpt is present.
- Use `message` for `instruction_turn`, `decision` with the answered
  request's `id`, or `evidence` with the zero-based `index` on the
  current goal. These links open the recorded turn.
- For `task`, `request`, `desktop-ask`, `check` or `wait`, supply the
  record's `id`. For a request also supply `share`.

Lever checks the revision and destination on each read. The
`history-source` reply echoes the numeric `request` and includes a
saved thread snapshot or a null `source` for an unavailable link.
Reading neither answers a request nor starts the harness.

`continuations` lists up to twelve dependencies, giving work awaiting
delivery priority. `earlier_continuations` indicates more on record.
The current listing includes earlier revisions. History groups the
entries by the revision that gave the work. Each entry names a
`wait` or `task`, `revision`, `thread`, `source_turn`, `folder`, optional
`copy` ID and the exact `return_turn` once claimed or read. A group
report can give several tasks the same return. The optional `plan`
is the Agent's wait note. `observed` describes the recorded event
or the task's state and file comparison. Follow the turn link for
the Agent's answer. A missing comparison, failed check or stale
result cannot verify the goal.

| `state` | How to read `reason` |
| --- | --- |
| `waiting` | The event, assignment or prerequisite still needed. |
| `pending` | A match or result is ready, or its turn is in progress. Queued messages come first. |
| `blocked` | A check or prerequisite failed. Check what still needs doing. |
| `held` | Delivery stopped or is uncertain. Inspect the turn, files and access before continuing. |
| `returned` | The result reached the thread. The goal stays open for the person. |

Lever keeps a one-time wait's first match through restart. It checks a
named file under its original folder before taking the match and again
before sending the prompt. A link at that path holds the return. A safe
later edit leaves the first observation intact. A wait on a folder can
report an entry changing without following the entry or reading its
contents.

Lever creates the return turn and consumes the match together. The
current instructions and stopping point travel with the result. If a
process ended while Lever was down, read the outcome again. For a pull
request, check the current head and its checks before deciding what
remains. An event gives no permission to push, publish or merge.
An interrupted return stays on record even when Lever cannot confirm
delivery. Check what took effect before sending more work.

Lever holds a linked dependency after three failed starts. In one
thread a goal can start twelve automatic returns between messages
from the person for that goal. Review the results and send a new
message for work that remains. The usual wait limits still apply.

```json
{"op":"change-goal","version":1,"project":"p-book","thread":"t-01a2b3c4d5e6","key":"00000000000000000000000000000001","change":{"kind":"add","turn":1,"text":"Check references"}}
```

```json
{"reply":"goal-changed","version":1,"project":"p-book","thread":"t-01a2b3c4d5e6","key":"00000000000000000000000000000001","replayed":false,"goal":{"goal":"g-01a2b3c4d5e6","turn":1,"source":"Check the references and compare two endings.","text":"Check references","revision":1,"state":"open","actor":"terminal","change":"add","changed":1790000000}}
```

- `add` takes a turn begun by the person and nonempty `text`. A second
  goal can name the same turn. Use a new key for each deliberate change.
- `edit` and `correct` take `goal`, `expected_revision` and replacement
  `text`. Both accept `done_when` and `stop_when`, as does `add`. Omit
  a condition to keep it or pass an empty string to clear it. Each
  text field can hold up to 4,096 UTF-8 bytes. Edit keeps work running.
  Correct leaves the goal open and applies Stop to earlier work,
  including pending assignments and messages. Nothing restarts.
- `finish` and `reopen` take `goal` and `expected_revision`. Lever
  checks that the conversation and its attached work are idle when it
  commits either change. An independent Side can keep working.
  Finish takes an open goal to `finished`. Reopen takes a finished goal
  to `open`. Only an open goal can be edited. A goal with attached
  work cannot finish.
- `stop` and `resume` take `goal` and `expected_revision`. Stop takes
  an open goal to `stopped`, even in a busy conversation. Lever closes
  admission for that work, drops its queued messages, holds its waits
  and reports and asks the attached work to stop. Earlier results stay
  available. Actions may already have taken effect. Resume opens a new
  revision for new work. Earlier work stays stopped. Neither change
  applies to `awaiting-review`.

A goal change starts no new work, grants no access and changes no note.

Use 32 random hexadecimal digits for `key`. A refusal names the key in
`request`. If the reply was lost, repeat the exact change with the
same key. A replay returns the original revision and actor (`terminal`
or `drawer`) with `replayed` true, even after a restart or a later
edit. Read again for the current revision. A different change with that
key or a stale revision has no effect. Archive or hiding the project
makes goals and receipts unavailable until restored. A `project-changed`
or `storage-error` reply can mean Lever could not check the receipt.
Keep the request and its key. Check the conversation and source before
retrying. A `refused` or `invalid-request` reply rejects the change.
Check the current wording before submitting a correction. Deleting the
conversation or changing its project removes the goals and retires
their keys. Project watchers receive one notice per accepted change.

```json
{"event":"goals-changed","version":1,"project":"p-book","thread":"t-01a2b3c4d5e6"}
```

When a project check starts or ends for a goal, the notice includes
`check_run` with the command's run ID. The final notice still arrives
if the client that started the check disconnects. Watchers also get
`goals-changed` when reviewing an interrupted application or recovery
changes the saved result, or when a result expires. That includes a
missing point Lever finds after a restart. Read the result again to
see what passed. A notice alone says nothing about the outcome.

When a successful `review` settles interrupted work, its reply and
the resulting `goals-changed` and `files-edited` notices share a fresh
`review_id`. The client can match these notices to that one review in
any arrival order. A different review of the same point has no claim
on the ID. An unrelated edit or a notice without a matching ID still
requires a fresh review.

To start work for a goal, the person includes `goal` on a
[`send`](#send) to its existing project conversation. Name the current
open revision, the exact thread, the displayed folder or copy, the
displayed access and a message key. Use the same values on retry.
The whole turn belongs to one goal. A later message waits for its own
turn. Omitting `goal` leaves the message separate. The Agent can give
assignments for different goals from the same unscoped message.

```json
{"op":"send","conversation":"p-book","thread":"t-01a2b3c4d5e6","draft_key":"check-index","text":"Check the index","workspace":{"type":"root","folder":"/work/Book"},"expected_mode":"ask-first","goal":{"goal":"g-01a2b3c4d5e6","expected_revision":1}}
```

On the private tool bridge, only the verified main session answering
the person in the bound conversation can use `project_goal`. Lever
supplies the project, thread and turn. A read omits source excerpts
and gives the chosen `target`, current goals and links. Pass `next`
as `after` to continue. A helper, a child and a later report cannot
choose a goal. While planning, the Agent can read goals and give
read-only work within the planning limits. It cannot add or correct goals.

On `list`, each goal's `status` gives Lever's observations, including
result, work and wait identities, up to eight pending requests of each
kind, answered request links and current evidence. `returns` identifies
the dependencies and their receiving turns. Questions, answers, note
contents, wait plans and source excerpts stay out of this reply.

A project handoff gives the receiving parent up to eight current open
goals within 64 KiB. The chosen goal comes first, then recent changes.
The account marks omitted goals with `more`. An unusually long entry
can give just its identity and complete conditions, marked
`read_before_acting`. Use `list` to check the wording. Note evidence is
available on demand and stays out of the prompt.

```json
{"action":"list"}
```

```json
{"action":"add","key":"references","text":"Check the references"}
```

```json
{"action":"correct","key":"revise-ending","goal":"g-01a2b3c4d5e6","expected_revision":1,"text":"Keep the second ending and restore the last sentence"}
```

Use a fresh key of up to 128 bytes for each change. Retry the same
change with its original key. `goal-changed` gives the saved revision
and a link to the goal. To give work, include
`"goal":{"goal":"g-01a2b3c4d5e6","expected_revision":2}` on the
`delegate` tool call. Give each independent outcome its own group.
Use a fresh brief when continuing an eligible child of the same goal.
When the person chose a goal, omitting the field keeps their choice
through a wording edit. An explicit revision must still be current.
If a message from the person is waiting for the same goal in
the conversation or an attached child, Lever refuses the Agent’s
correction and keeps the message queued.
The usual target, access, approval and capacity checks still apply.
Report any refusal and leave the goal open. Changing harnesses needs
the person's choice. Only the person can stop, resume, finish or
reopen a goal.

Each open goal with attached work in a current listing has a `scope`.
Its optional `turn` names the conversation turn the goal controls. If
the same goal owns a report and the message waiting for it to end,
`turn` names the report and `waiting_turn` names the message. The drawer
and terminal show both, for example `Turn 4 · Turn 3 waiting`. Stop goal
then stops both. The waiting turn already has a number and does not
count as a queued message.

Counts include `queued` messages, `groups` of assignments, `working` attached tasks,
tasks `starting`, `waits`, pending `reports` and `background` work.
These counts overlap. A task counts as starting until it has a child
thread, including while it waits for a prerequisite. A child working
again after a report still counts as working. A one-time wait that
passed while held can no longer run and drops out of the count. Read
the current listing again when work changes. History and receipts
omit live counts.

A paired assignment can keep running until the other machine gets
Stop. A current listing includes `pending_stops` on each affected goal.
The field names the local threads where a person can check each Stop.
An open handoff route sends Stop automatically. Otherwise use
`fleet sync`. A change receipt gives the same current list
outside the saved revision, including on replay. The list survives
Resume and is omitted when no Stop needs confirmation. Use the task
record to check the outcome, including any lost contact.

When `session_jobs` is true, the conversation has jobs scheduled in
its Claude Code session. They continue after Stop goal. Stop thread
ends them. The field is omitted when there are no scheduled jobs.

A current listing and change receipt include `unmatched_helpers` when
native helpers are working or have background work and Lever cannot
confirm their turn. These helpers count separately from every goal.
Stop thread includes them. The field is omitted when the count is zero.

```json
{"op":"change-goal","version":1,"project":"p-book","thread":"t-01a2b3c4d5e6","key":"00000000000000000000000000000002","change":{"kind":"stop","goal":"g-01a2b3c4d5e6","expected_revision":1}}
```

Stop follows the original turn and stable assignments through later
groups, returns and waits. A correction the person sends directly to a
working child can steer its assignment. If it queues, it stays with that
assignment. Making the child independent releases its queued correction
from the goal too. The source message, a link or a shared project gives
no control over another thread. A wait held for `goal` stays held through
new messages and resume. End it with `end-wait`. A new send after resume
uses the usual access checks and a fresh key.

```json
{"op":"change-goal","version":1,"project":"p-book","thread":"t-01a2b3c4d5e6","key":"00000000000000000000000000000003","change":{"kind":"resume","goal":"g-01a2b3c4d5e6","expected_revision":2}}
```

#### `project-notes`, `keep-note` and `forget-note`

Only the person can use these, on either client socket. `project` is an
ID or an exact, unique name. See [Project notes](#project-notes) for what a
note holds and the limits.

```json
{"op":"project-notes","project":"p-book","search":"sqlite","kind":"decision"}
```

`search`, up to 512 bytes, and `kind` are optional. The reply has every
match, newest first, repeats what was asked and gives the project's
`total`:

```json
{"reply":"project-notes","project":"p-book","name":"Book","search":"sqlite","kind":"decision","notes":[{"note":"n-01a2b3c4d5e6","kind":"decision","text":"Use SQLite for the drafts.","source":"crowbar-thread://t-01a2b3c4d5e6#turn-1-reply","created":1790000000,"updated":1790000000,"revision":1}],"total":1}
```

`source_unavailable` is `true` when the source's thread is gone from the
project. `from_agent` is `true` when the Agent suggested the note.

```json
{"op":"keep-note","project":"p-book","draft":{"kind":"decision","text":"Use SQLite for the drafts."}}
```

To correct a note, add its ID as `note` and its `revision` as
`expected_revision`. The draft replaces the kind, text and source. Lever
refuses one that says exactly what another note says. `"from_agent":true`
marks a new note as one the Agent suggested. The drawer sends it to take back
a `forget-note` and to keep a suggestion that no longer waits.

```json
{"reply":"note-kept","project":"p-book","note":{"note":"n-01a2b3c4d5e6","kind":"decision","text":"Use SQLite for the drafts.","created":1790000000,"updated":1790000000,"revision":1}}
```

The reply has `"existing":true` when the project already kept the same note.
Lever then keeps no second one. `keep-note` and `forget-note` also take a
`request` of your choice, and every reply to them, a refusal too, repeats it.

```json
{"op":"forget-note","project":"p-book","note":"n-01a2b3c4d5e6","expected_revision":1}
```

```json
{"reply":"note-forgotten","project":"p-book","note":"n-01a2b3c4d5e6"}
```

A correction, or forgetting, that names an older revision
changes nothing, even when the draft says what the note says now. The reply
then has the note as it stands in `now`, or `null` once it is forgotten:

```json
{"reply":"note-changed","project":"p-book","note":"n-01a2b3c4d5e6","now":null}
```

After each change the connections that sent `projects` with `watch` get:

```json
{"event":"notes-changed","project":"p-book"}
```

Errors: `refused` with what to change, `invalid-request`, `unauthorized`,
`storage-error`.

#### `run-project-script` and `cancel-project-script`

To run **Build PDF**, check the saved command and folder with
[`list-projects`](#list-projects-and-update-project). The person and
the drawer send the revision they inspected. If the project changed
since, nothing runs and the code is `project-changed`.

```json
{"op":"run-project-script","project":"p-book","script_id":"pdf","expected_revision":"<revision>","thread_id":"t-new","request_id":"pdf-1"}
```

Omit `thread_id` to run independently of any conversation. The example
uses a new project thread **before its first turn**, in the exact
destination chosen when it was launched. Wait for the action to finish
or stop it before sending the first message. Lever sends no first
message until it confirms the action's control group is empty. When
Lever starts, it ends any action an earlier Lever left running on one
of its threads. It does not end one whose thread is in [another version's
database](#which-databases-lever-opens). An existing conversation's allowances are never borrowed. Include `copy_path` to work in a managed copy of
the action's folder. A missing, replaced or unrelated copy, or one held for
a delegate's task, stops the request. Lever never retries in the original folder.

Lever starts `/bin/sh` in the chosen directory. The command can affect
files outside that folder with the account's normal access. Protected
actions still require their usual Asks. Lever requires a working control
group and stops remaining processes when the command ends.
Each run leads a session and process group of its own, also when the same
thread runs the action again.

Through the bridge, `run_project_script` uses only the calling thread.
An optional `thread_id` must identify that thread. With no `copy_path`,
Lever uses the calling thread's managed copy when it has one. If the
action belongs to another source folder, choose a matching copy
explicitly. With no copy, the action uses its saved folder. `expected_revision`
is optional for the Agent. Only the verified main session can run an
action. In Ask first, Accept edits or Auto, review the actual command
and destination and decide once. Full access can run directly. A
restricted session whose limits Lever cannot enforce on the shell
cannot use this tool. The Agent cannot request automatic setup.

The run request waits for a final result. On a second connection, use
`projects` with `watch` to see the start, running snapshots and outcome.
Each snapshot replaces the previous one for that `run_id`.

The person and the drawer can give a `request_id`, a single line of up to
128 bytes. Every event of that run and its reply carry it back. Two clients
can start the same action in the same folder at once, and each gets a run of
its own. To follow or stop yours, choose a new `request_id` for each run and
take the `run_id` from the event that carries it. Lever does not keep the ID,
so sending it again starts another run. Without one, the field is absent. It
is absent from setup during a launch and from the Agent's runs, and
`run_project_script` refuses one.

```json
{"event":"project-script","run_id":"a-build","request_id":"pdf-1","project":"p-book","script_id":"pdf","name":"Build PDF","command":"make pdf","cwd":"/work/Book","thread_id":"t-new","setup":false,"status":"starting","elapsed_ms":0,"stdout":"","stderr":"","stdout_truncated":false,"stderr_truncated":false,"stdout_omitted_bytes":0,"stderr_omitted_bytes":0}
```

```json
{"reply":"project-script","run_id":"a-build","request_id":"pdf-1","project":"p-book","script_id":"pdf","name":"Build PDF","command":"make pdf","cwd":"/work/Book","thread_id":"t-new","setup":false,"status":"succeeded","elapsed_ms":920,"stdout":"book.pdf\n","stderr":"","stdout_truncated":false,"stderr_truncated":false,"stdout_omitted_bytes":0,"stderr_omitted_bytes":0,"exit_code":0}
```

Final status is `succeeded`, `failed`, `stopped` or `timed-out`. Check
`exit_code` or `signal` when present and `diagnostic` on failure. Output
is live and is not a durable log.

Each stream is at most 32 KiB of text. Longer output keeps its first
8 KiB and its end, where a failing build prints the reason. The end can
begin inside a line. A line of its own between them says how much is
missing, as in `[1,204,388 bytes left out here]`. `stdout_truncated` and
`stderr_truncated` say whether a stream was cut. `stdout_omitted_bytes`
and `stderr_omitted_bytes` give the exact number of bytes the command
printed that the text leaves out. Read the amount there, because a
command can print a line like that one itself. Bytes that are not UTF-8 become
U+FFFD. [Setup of a new copy](#launch-thread) reports a failure to the
person with the same text.

The bridge returns the result as JSON with the same fields and marks
unsuccessful calls as errors. A harness cuts a long tool result before its
Model reads it, which can drop the end of a stream. So the Agent gets
shorter streams, cut in the same way, with their own exact amounts. The
whole result stays under 10,000 bytes of JSON, or 25,000 when the action
succeeded, since a harness cuts a failure sooner. The two streams share the
room, and one that needs less than half leaves the rest to the other. A
long `command` is cut in the same way there. A failed setup gives the Agent
the same shorter streams.

```json
{"op":"cancel-project-script","run_id":"a-build"}
```

Stop one run by ID from another person or drawer connection. A matching
request replies `ok`. Wait for the outcome to confirm it ended. Thread
Stop, Stop All and caller disconnect also cancel the relevant work.
Lever runs up to four commands concurrently and one at a time per
thread. Each command has a 170-second execution limit. A stopped or
failed action can leave files behind. Inspect them before retrying.

The surface socket runs a saved action apart from any thread. With
`thread_id` or `"setup":true` it gives `unauthorized` and runs nothing.

For an explicit setup run, the person supplies `"setup":true`, the exact
`copy_path` and the new `thread_id` in addition to the reviewed action
and revision. The thread must be in that copy and have no turns. Each
destination needs its own [grant](#list-projects-and-update-project).
A setup failure keeps the copy and reports how to retry. Copy creation
alone never invokes this operation.

Define actions in [Lever Settings](../apps/lever-settings/README.md) and
run them from the [project menu in the drawer](../apps/shell/README.md#how-it-behaves-on-the-desktop).

#### Folder identity

Each saved folder has an identity, a text that clients keep and send back
as it is. It joins the filesystem, the inode and, where the filesystem
keeps one, the creation time in nanoseconds with colons. Two equal texts
name one folder.

A disk filesystem such as ext4 is named by its device number. A filesystem
without a device of its own, such as Btrfs, gets a new number at each
mount, so `fs-` and its filesystem ID name it. A Btrfs project keeps its
place in the list when a restart changes that number. A snapshot has
another filesystem ID and is a different folder. Where such a filesystem
reports no ID, as many network filesystems do, the device number stays in
use and a new mount can still need **Change folder**.

Queued messages, launches, forks, cached model catalogs and moves out of
**No project** also keep a fingerprint of the working folder and every folder
that encloses it. The working folder counts by its full identity. An enclosing
folder with a filesystem ID and a creation time counts by its path, inode and
creation time alone.

Restoring a system snapshot gives the system's folders another filesystem ID
with the same inodes and creation times. Threads, copies and queued messages in
a folder the snapshot didn't cover, such as one in a separate home subvolume,
carry on. A project stored inside the restored subvolume is a different folder
now, since its contents may have changed. It leaves the list until the person
chooses **Change folder** and picks it again.

A saved fingerprint can hold device numbers where the current form has
filesystem IDs. It matches while each device number is unchanged. If one of
those folders now has a filesystem ID and the fingerprint differs, Lever checks
the working folder's identity saved with the same launch, fork or copy instead. Lever never checks the project's current folder in its
place, since the project may have changed folder after the fingerprint was
saved. A queued message has no identity of its own, so it stays queued until
the person takes it back and sends it again. A cached model catalog has none
either. Until the catalog loads again, a wait keeps its event and a task result
is held for the person to [return](#recover-tasks). Other work with no such
identity is refused, as is any mismatch on disk filesystems alone.

#### `move-to-project`

The person or drawer can move an idle thread. Review the old and new
working directories, the destination’s instructions and limits and
[who can read the history](#who-can-read-a-thread) before sending.
Take `thread`, `turns`, the current `project` and `cwd` from `list`.
For an exact registered path, use its `folder_identities` entry. For
any other path, including a subfolder that may contain a symbolic
link, send the complete `folder_identities` map as `folder_identity`
so Undo can detect a change to any possible target.
Each location needs an explicit project ID or `null`. Omit
`folder_identity` for **No project**. Use home for a new destination
outside projects and a project’s primary path for a move into it.

```json
{"op":"move-to-project","thread":"t-book","turns":3,"from":{"project":null,"cwd":"/home/person"},"to":{"project":"p-book","cwd":"/work/Book","folder_identity":"1:2"}}
```

Lever verifies the destination and checks that the reviewed thread,
turn count and registered folders still match. Finish outstanding work,
project actions, requests and queued messages first. Stop the thread’s
[Claude Code jobs](#claude-code-jobs) or let them finish. A delegated,
promoted or Side thread keeps the folder it was given. Archive an attached
Side or make it independent before moving its parent. A successful move replies with
`project-saved` and the destination `project` or `null`. The thread keeps
its ID, messages and attachments. Files stay in place. Shares and root
allowances end. Lever holds active saved waits as `moved` until the person’s
next message. It stops the thread’s harness so it cannot reuse cached folder
instructions. The next turn checks the new working folder and starts a
fresh session with a bounded handoff. An old link confers no access.

```json
{"reply":"project-saved","project":"p-book"}
```

For immediate Undo, exchange `from` and `to`, keeping the reviewed turn
count and the original subfolder. Lever records the folder a thread
leaves in **No project**. Undo returns there only while the same folder,
reached through the same path, is still in place. Moving out of a managed copy releases
it without changing its files. Undo can reclaim the original copy only
if it still matches and no other thread has claimed it. A thread opened
directly in a copy can return as an ordinary thread while the copy
remains available. Neither a move nor folder recovery can enter a
reserved or owned copy through its path, an alias or a subfolder.
Undo cannot take back information already read or restore access grants. If the
connection breaks, read `list` before choosing another destination.
A move never sends a message. It retires an ordinary launch’s folder
check and keeps its request ID reserved so a retry cannot launch a
second thread.
**Start fresh there** stages only the person’s excerpt in a separate
drawer draft. Its [first send](#send) creates a different thread.

#### `recover-project-folder`

Take `project`, `path` and `identity` from the saved project and its
`folder_identities`. For a shared folder, review every owner and list
the other project IDs in `shared` when changing the registration.

```json
{"op":"recover-project-folder","project":"p-book","path":"/work/Book","identity":"1:2","action":{"kind":"try-again"}}
```

- **Try again** checks the same folder at the saved path. It creates
  nothing and preserves the session if the folder is back.
- **Locate folder** uses `{"kind":"locate","path":"/work/Edition"}`
  as the action. Only the original directory identity qualifies.
- **Change folder** uses `{"kind":"change","path":"/work/Book","identity":"1:3"}`.
  Take that identity from the exact `list-dirs` reply for the folder the
  person reviewed. Lever checks it again, including when a replacement
  occupies the old path.

A changed path or identity requires the affected threads to be idle.
Child and Side threads keep their own saved paths and are not updated.
An attached Side doesn’t block recovery of its parent. It stays in its
old folder and can't send again; archive it or make it independent.
A single transaction updates all reviewed owners and their working
directories, preserving relative subfolders and separate registrations.
A project's actions that name the old path move to the new one. Setup
trust for the old folder no longer applies.
It applies the same wait, grant and handoff rules as a move. Tasks
still running block the change. Finished results not yet returned are
held, as after a move, and a pending harness choice stays in place,
including on an archived thread. For an unopened conversation discovered
from a harness, Lever keeps the old session ID only to import its history
when opened. The next message starts a fresh session. An idle
thread can take its first message in the newly confirmed folder. Its
original launch key stays reserved and cannot replay work there.
The reply is `project-saved` with the original project ID. A missing subfolder
still needs attention before a turn can start. Browse saved history
even when the folder is unavailable. A stale or conflicting choice
returns `project-error`.
#### `fork-thread` and `choose-fork-copy`

The person can start an independent conversation in the same project
or without a project if the source has none. Both client sockets accept
the request. The thread list includes `last_reply` when a completed
answer is available. It names the reply that finished last, even when
an earlier turn continued after a report. Use that turn for **Fork** so
the displayed choice stays fixed even while the next turn finishes.

```json
{"op":"fork-thread","thread":"t-book","key":"ending-2","point":{"turn":2,"message":"reply"}}
```

```json
{"reply":"forked","key":"ending-2","thread":"t-ending","origin":{"thread":"t-book","point":{"turn":2,"message":"reply"},"native":false}}
```

Omitting `point` chooses the latest completed reply at receipt. Until
one exists Lever explains why Fork is unavailable. **Branch from here**
takes an explicit point. Use `"message"` for the person's opening message
in a turn, `{"steer":0}` for the first follow-up within it, or `"reply"`
for the completed answer. Set `"before":true` with a person `"message"`
after turn 1 or a `{"steer":k}` point to fork immediately before that
message (for **Edit in fork**): Lever keeps every turn before a `"message"`,
or the answer prefix and earlier follow-ups before `{"steer":k}`, records
`before:true` on `origin`, and refuses `"before":true` on turn 1, on
`"reply"`, or without `point`. Supply a unique key of up to 128 bytes.
Repeat the same request to recover the same thread after a lost reply
or restart. Another point or `before` setting needs a new key.

Lever saves the conversation text through that point, including the
answer up to a selected follow-up. The `fork` field in the list and on
resume identifies the source and point. The source keeps its draft,
queue, root allowance, shares, requests and running work. The fork
starts with the source's mode, Model, effort and switches, so a source in Full
access makes a fork in Full access. Neither action
starts a harness, edits files or makes a Git branch. Stop applies to
each thread independently. If the source owns a managed copy, it keeps
that copy. The fork starts in the registered folder the copy came from.
Forking an independent Side in that project also starts there. When
the source has no project and works directly in a copy, its fork stays
in the same folder and checks the copy and the original folder’s harness
limits. Forking an independent Side there uses a text handoff. A removed
copy cannot be forked.

On the first ordinary message, Codex can fork up to 32 plain text turns
within 64 KiB when both threads share a project choice and working
folder and neither owns a copy. Lever checks the account, folder, turn
references, text, detached session, goal and access. A later answer
cannot enter the fork. A message from another thread requires a text
handoff so the sender stays with the message.
The origin's `native` flag records successful native continuation.
When native history cannot be established, a separate session receives
the current working folder and conversation in a handoff of up to
64 KiB, with omissions marked. Longer history remains available through
the thread reading tools. Attachments,
desktop context, tool activity and task details stay behind. If a
returned session fails verification, Lever withholds the message and
archives the unused Codex thread.

Before the first send, choose a verified [project copy](#create-project-copy-project-copies-cancel-project-copy).
Creating a copy is a separate action.

```json
{"op":"choose-fork-copy","thread":"t-ending","project":"p-book","copy":"c-edits","original":false}
```

```json
{"reply":"fork-folder","thread":"t-ending","cwd":"/work/copies/c-edits","copy":"c-edits"}
```

Choose an available copy of the fork’s project folder. Lever refuses a
reserved copy or one in use by another thread, including archived
threads and threads working through an alias or in a subfolder. Finish
any pending setup review or recovery first. Choosing the copy runs no
setup and marks it as used so a later launch cannot replay setup.

Repeat the choice to recover the same reply. Pass `"original":true`
with the selected copy ID to release it and return to the project
folder. The fork’s origin, `list` and `resume` show the current choice.
Before each prompt, Lever checks the copy, the registered source, the
Git branch and the limits on both folders. Moving away releases the
copy. [Undo](#move-to-project) checks it again before reclaiming it.

#### `create-project-copy`, `project-copies`, `cancel-project-copy`

A client on the person or surface socket can prepare a writable copy
before starting a thread. Lever verifies the caller and refuses requests
from threads and the tool socket. These operations start no harness, run
no setup scripts and make no changes to the original. The copy belongs
to the project and survives a restart independently of any thread.

```json
{"op":"create-project-copy","project":"p-book","key":"ending-1","exclude":["notes/private"]}
```

This copies the primary folder. To copy another registered folder, set
`folder` to its absolute path from `projects`. Each request copies one
root. Give `key` a nonblank, single-line value of up to 128 UTF-8 bytes
without control characters. Repeat the same request after a lost reply
to get the saved copy, including any work done there. Changing
the choices requires a new key. Lever refuses to substitute a different
folder if the source or copy has moved or been replaced.

| `start` | Files in the copy |
| --- | --- |
| `"current"` or omitted | Current files including untracked work, edits and deletions. Git also keeps staged changes separate from subsequent edits. |
| `{"revision":"HEAD"}` | A clean copy of the current commit. A full local SHA-1 in place of `HEAD` selects an earlier commit. |
| `{"branch":"main"}` | A clean copy of the named local branch tip. |
| `"remote-default"` | A clean copy of the last locally fetched tip named by `origin/HEAD`. Lever never fetches. Update that reference first if freshness matters. |
| `{"recovery-point":{"thread":"t-book","turn":3}}` | The files Lever saved in this folder just before turn 3 of `t-book`, including uncommitted and untracked work. |

For a [recovery point](#preview-recovery-point-and-restore-recovery-point),
choose a `point` from [`check-work-folder`](#check-work-folder). Give it as
`start.recovery-point` here or in the `workspace` of a [launch](#launch-thread)
or [assignment](#where-a-delegate-works).

```json
{"op":"create-project-copy","project":"p-book","key":"ending-2","start":{"recovery-point":{"thread":"t-book","turn":3}},"exclude":["notes/private"]}
```

Only the chosen root comes along. Adding a project folder leaves earlier
points available for the same root. Nested folders that belonged to a
separate root then or do now stay out. A file deleted since then reappears
in the copy. A later edit or addition stays in the original. Lever checks
the project, folder identities and access to the source thread again
before publishing. A point in another project, another copy or an
archived thread is unavailable. If the point expired, the scan stopped
early or a needed file is missing or damaged, choose another start.
Lever never fills gaps from the live folder or restores anything there.

If Lever stops before the copy is ready, repeat the request with the same
key. Lever checks the point and the permitted files again. If those files
changed, use a new request key. The unfinished copy stays private. You
can [review and remove it](#review-copies-remove-copies) without starting
a thread. Discarding unique work takes a separate confirmation. A retry
after publication returns the existing copy with its edits intact.

Recovery points leave out sensitive and generated names even when Git
tracks them, as well as links, special files and nested projects. Lever
also checks current ignore rules and `exclude`. The reply counts
omissions without retaining sensitive names. `not-kept` counts other
items outside the saved point. A Git copy has one new commit containing
only the recovered working files. The original history, index and branch
stay in the source. Omit `compare_with` for this start.

Only a Git working root offers revision and branch choices. Set the
top-level `branch` to name the **new** branch, or let Lever choose
`lever/<copy-id>`. A conflicting branch, unresolved index or unavailable
revision needs another choice. A clean start can still work when Git
is staging changes or the current index has conflicts.

The `project-copy` reply carries `copy`. Use its `id` with `project` for
future reads. Both `source` and `working` contain `path` and `identity`.
Use `working.path` for the actual files. The record includes `key`,
`start`, creation time in Unix seconds, and initial working file and byte
counts. A Git copy has its own main worktree and private object store.
Its `git` field records the new `branch`, `source_branch` when known,
`source_revision` and `base_revision`. It carries only the selected tip,
without its history. A link, a submodule or a committed file in `exclude`
changes its tree. The copy then starts at a new filtered commit and both
revisions are reported. Before the first commit the revisions are null. No source hooks, remotes, filters or shared object store are
installed. A clean start writes the bytes in the commit. Choose current
work to keep local line endings, working-tree encodings or other
checkout conversions. When the repository's own `core.fileMode` is `false`,
the copy's is too, so Git shows no change of an executable bit in either.

```json
{
  "reply":"project-copy",
  "copy":{
    "id":"c-ending","project":"p-book","key":"ending-1","start":"current",
    "source":{"path":"/work/Book","identity":"1:2:3"},
    "working":{"path":"/state/copies/c-ending","identity":"1:4:5"},
    "created_at":1797400800,"files":1,"bytes":5,
    "requested_exclusions":["notes/private"],
    "exclusions":[{"reason":"requested","count":1,"examples":["notes/private"]}]
  }
}
```

To compare the copy with an earlier commit, give its full ID in
`compare_with`, such as the one that `git merge-base main HEAD` prints.
The copy then holds that commit as `refs/lever-base`. `git.compared` has its
`source_revision` and its `revision` in the copy, which differs when a
filtered commit was needed. Neither commit has its history in the copy, so
name both sides of a diff: `git diff lever-base HEAD` shows what was
committed since. A [delegate's copy](#where-a-delegate-works) also has
`refs/lever-start`. When a returning child takes a new revision,
`git.previous_revision` names the commit at `refs/lever-previous`.
A commit that isn't in the folder's repository gives `invalid-request`. Lever doesn't
fetch it.

```json
{"op":"create-project-copy","project":"p-book","key":"review-1","compare_with":"40dade2f1c0b7a6e5d4c3b2a19087f6e5d4c3b2a"}
```

Review `exclusions` before using the copy. Each reason has a count and
up to three example paths. An omitted directory counts once. A path with a
control character or a hidden direction mark, or longer than 512 bytes, is
counted but never shown, and a refusal then says `A committed file` or similar
instead of the name. Lever
skips Git metadata, submodules, links, special files, other devices,
common sensitive names such as `.env`, `.ssh` and `*.pem`, and generated
paths such as `build`, `target` and `node_modules`. For current work and
Git revisions, what is committed comes along whatever its name.
A generated name leaves out only files that Git
doesn't track. A committed file with a sensitive name, or in a folder with
one, comes as it was committed. To compare it to the commit, Lever reads
the working file up to 64 KiB at a time. An edit stays out of the working
file, the index and every Git object of the copy, staged or not. So does a
change of its executable bit, unless `core.fileMode` is `false`. The reason
`sensitive-edit` names up to 16 such files. Local `.gitignore` files and Git's
`info/exclude` filter untracked work. A symbolic link, hard link or separate
mount at `.gitignore` blocks a current copy. Use a regular local file
of up to 64 KiB. Lever stops if an ignore pattern has an unclosed
character class, a chained or ambiguous range, an escape or non-ASCII
character inside a class, or an unsupported POSIX class. Rewrite the
pattern before copying. Name checks cannot detect every secret.
Use `exclude` for up to 32 additional relative paths totaling
4 KiB. Lever records these as `requested_exclusions`.

List up to 16 copies, newest first. Each entry has `copy`,
`source_available` and `working_available`. The two checks verify the
folder identities on disk. `used_by` has the `thread` and `title` of the
thread that works in the copy, archived threads included. `held` is `true`
while a launch by another caller, or setup, has not finished there, and
while the copy waits for a delegate's task. A copy
that your own refused launch left is free. A thread can start only in a copy
with neither. The copies of attached [delegates](#where-a-delegate-works) are
left out unless the delegate is archived or you ask for one by `id`, since their
tasks name them. Keep unavailable copies visible. Send the
returned `before` value to get the next page, or supply `id` alone with
`project` to inspect one copy. `project` takes an ID or a unique name. A project with no copies returns an
empty list.

```json
{"op":"project-copies","project":"p-book"}
```

```json
{"reply":"project-copies","copies":[]}
```

To cancel preparation, send `cancel-project-copy` on another connection
with the project ID and the exact `key` from `create-project-copy`.

```json
{"op":"cancel-project-copy","project":"p-book","key":"ending-1"}
```

For a person's [launch](#launch-thread), use its `request_id` verbatim
as `key`, without a prefix. For example, to cancel the launch of
**Proof** below, send

```json
{"op":"cancel-project-copy","project":"p-book","key":"proof-1"}
```

An Agent's request IDs belong to its calling thread. Use Stop on that
thread to cancel its pending launch.

An `ok` accepts cancellation. The original request gets `cancelled` when
the worker finishes or its two-minute deadline arrives, whichever comes
first. A worker waiting for a filesystem flush still counts toward the
limit of four, even after that reply. When the flush returns, the worker
discards the staging folder without publishing it. Disconnecting the
creator also cancels preparation. Once Lever has recorded the copy for
publication, cancellation returns `refused`.
Check the list or retry the original request to learn the outcome.

If publication fails after that, a worker gives the folder a removal
name and syncs its parent directory. The key stays reserved while the
worker waits. If the deadline arrives during this wait, Lever reports
the publication error. After the sync succeeds, Lever deletes the
database record and flushes that deletion to disk before removing the
folder. The key can be used again.

If Lever stops during removal, its next start syncs the directory before
finishing the removal. If either directory sync fails, Lever keeps the
record and the folder under its removal name. The key stays unavailable
until Lever finishes the removal on a later start. If the rename itself
fails, the folder keeps its prepared name. Repeat the request to publish
that copy.

If Lever stopped after recording a copy but before publishing it, the
list can show the working folder as unavailable. Repeat the request to
finish publication. Lever flushes the record again and checks the original
staging folder, source and Git branch. If the five-second folder check
expires before the final rename, the prepared copy stays available for
another retry. Lever keeps any edits. A replacement or an occupied
destination blocks recovery. If the copy's folder is gone, the refusal names
where it was. Put it back there, or use a new key for another copy. Lever
never overwrites another folder. By default it keeps published copies
unless no task took a delegate’s copy. The person can also
[set retention after integration](#copy-storage-set-copy-retention).

A copy made for a delegate is held for its task from the moment it is
recorded. Until the task takes it, no launch, direct start, fork or project
action can use it, and its setup can't be trusted. If no task takes it,
Lever queues the copy for removal when the work is cancelled or its
caller is lost. Otherwise cleanup runs at Lever's next start. This
applies to both prepared and published copies.
Lever first checks that no thread or launch uses the copy and that its
folder is still the one it made. If one of these checks fails, or Lever
can't rename the folder for its removal, Lever keeps the folder and ends the
hold, so the copy is then like any other. Before the delegate can work,
Lever saves the task and its claim on the copy together and flushes them
to disk. This also applies to a task that waited to start. You can
inspect the copy by `id` as soon as the task takes it, even if Lever is
still removing another copy. Lever never removes a claimed copy this way.

Lever prepares at most four copies at a time, also of one project. A fifth
creation returns `working`, and so does a `key` whose copy is still being made or cancelled.
Two copies of one folder can't be made on the same `branch`. A retry of a
completed request still returns its saved copy. A copy never mixes two moments of
current work. Lever looks at every file and folder it read once more after
the last one, and at the revision and the index. If any of them changed,
it starts over, up to three times. It does the same when Git packs the
repository's objects while they are read. After that the request fails and names
the folder that kept changing. New files that the copy would leave out
anyway, and `git status` refreshing the index, are no change. Something the
copy left out, such as a link, is a change once it is a file that the copy
would take. While Git
holds the index lock, Lever waits up to two seconds. The worker checks a two-minute
deadline, 150,000 entry visits across the tree, index and files, 64
directory levels, 1 GiB per file and 4 GiB across working files and Git
blobs. Each committed or staged file must fit in 64 MiB, since Lever holds it
in memory while it copies it. A larger one refuses the copy with its name and
size. Leave it out with `exclude`. A Git object whose own file is far larger
than what it holds is damaged, so Lever refuses the copy before it reads that
file. If preparation fails, reduce the scope or choose another starting point.
A disk without room for the copy says so and Lever removes what it had copied.
If Lever itself ends while it copies, its next start removes that folder. No
operation falls back to working in the original.

#### `versions`

Compare an [alternatives group](#trying-alternatives) in the parent that
gave the work. The drawer and terminal use the person’s connection.

```json
{"op":"versions","thread":"t-book","group":"g-endings"}
```

The `versions` reply repeats `thread` and `group` and returns a `review`
and the `versions` in assignment order. Each names the task, copy, starting
point and assigned outcome. `child.turn` identifies the assigned turn.
`latest` gives the most recent attached turn, its outcome, answer excerpt,
what its harness reported, what else changed, the scope of the comparison
and the number of paths left out. Open the thread for the full evidence.
The file lists describe the turn. The `revision` identifies the working
files at comparison time, including later edits. Lever skips new output
ignored by `.gitignore`. In ordinary folders it also skips generated output
such as `target` and `node_modules`. In Git copies it honors
`.git/info/exclude` and always checks paths in the index, current commit
or starting snapshot. In both kinds of copy, every path present at the
start still counts, even if a later rule ignores a whole folder. Lever
checks the ignore rules themselves too. Rebuilding ignored output leaves
a choice current.

When the group belongs to a goal, the reply’s `goal` identifies the
project conversation, the goal and the `revision` that gave the work.
`current_revision`, the instructions and the stopping point describe
the goal as it is when reviewed. Only an open goal accepts a new
choice. Saving records `goal_revision` in each chosen version. A later
correction leaves the old choice readable and requires a fresh review.
After Finish or Stop the recorded choice still names the turn and
goal revision the person chose.

Only successful work in a verified, idle copy can be chosen. If an
assignment stops while waiting for another thread, its finished turn
doesn’t make it successful. Ask for a revision in the same child. A
successful later revision can be chosen and the assignment keeps its
original outcome. If the assignment was interrupted, choosing that
revision leaves the group on hold. You can still compare its changes
for the goal. Resolve the group before removing the interrupted copy.

A `blocked` row explains what needs attention. Comparing and saving each
allow 20 seconds per version. Check the folder for new
links, mounted folders, special files or output beyond the
[copy limits](#what-refuses-a-copy) if Lever cannot verify all the files.
Wait for writes to finish before checking again. A failure or interruption
keeps its explanation in `error` and leaves the work available to inspect or
revise. A thread made independent keeps its later work out of the
group’s comparison. The person can select its copy separately with
[`integrate-copies`](#integrate-copies). A removed copy keeps its
assignment’s record.

Send the returned `review` and the complete list of task IDs to save the
choice. Use `"selected":[]` to clear it.

```json
{"op":"versions","thread":"t-book","group":"g-endings","review":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","selected":["task-quiet","task-practical"]}
```

Lever checks the group and its files again. A changed review requires a
fresh comparison. The drawer and terminal confirm a save only when the
reply names exactly the requested choices at their current revisions. A
saved choice records the reviewed turn, outcome, file
revision and time in `alternative.chosen`. The group’s `decision` advances
together on all rows. If work continues, the earlier choice still names
the version the person saw. Check again before relying on it.

Choosing changes no files and grants no permission to apply changes or
discard anything. Every other copy stays available. Use
[`review-copies`](#review-copies-remove-copies) to remove one or more.
A removal review identifies a chosen copy. Changing that choice can
invalidate the review. Unique work still needs its own confirmation.

#### `integrate-copies`

**Choose the work.** Open **Project copies** in the thread header or under
**More**. In **Choose where to work**, use **Manage copies**. Select up to three copies
of the same project folder. From a task or group, **Review copies** offers
**Compare changes** directly. Use Tab and Shift+Tab to reach each change.
Enter toggles **Keep**. **Preview** shows the combined edit against the
project as it is now. Return to **Change selection** to revise it. Escape
before **Apply selection** leaves everything in place, including the draft.

The [terminal](client/README.md#keeping-changes-from-copies), drawer and
verified parent use the same comparison and recovery store. The person
and surface sockets take a `project` and an `action` object. The reply is
`copy-integration` with a `type` and the fields below. A check uses the
ordinary `project-script` reply.

To select work for an open goal, include
`"goal":{"goal":"g-01a2b3c4d5e6","expected_revision":2}` alongside
`project` on each comparison, preview and application. Lever checks
the current conversation and the assignments behind the copies.
Copies from a single goal revision can supply that target themselves.
Choose the current goal explicitly when combining its work with an
independent copy or revisiting an earlier revision. A different goal,
revision or selection needs a new preview. Normal access rules apply.
When assignments for two revisions of one goal use the same copy,
only the person can choose its changes. Name the current revision
even when the latest assignment used it.

To bring back [alternatives](#versions) for a goal, compare all the
copies chosen from that group. Changing the set takes a new saved
choice. The person can keep individual changes from any of those copies.
On comparison, preview and application Lever checks the goal and the
decisions for all the groups compared. It rechecks each chosen turn
and its working files before each write, including copies whose
changes you left out. Even clearing and choosing the same versions
invalidates an earlier preview. While Lever applies changes from a
group, it refuses to replace or clear that group’s choice. Read the
versions again when the application finishes.

Starting another turn in a chosen child withdraws permission to write,
even if the files stay the same. Making it independent, archiving it or
its parent, or deleting it also withdraws permission. If Lever stops or
the connection closes, check the saved result when you reconnect. The
receipt lists the files already written and those left to apply.
Only copies contributing changes appear as sources in the receipt.
Each selected source keeps a `version` with its group, original task,
shared starting point, decision and chosen turn and file revision.
The goal’s saved result can identify those versions after a copy goes
away. Verification still requires a check at the destination.

| Action type and fields | Result |
| --- | --- |
| `compare` with `copies` | `compared` names the original `destination`, each source copy, folder, thread and task where known, starting and current versions and selectable changes. An `incomplete` list leaves some files out. |
| `preview` with the same `copies` and up to 64 `selected` change IDs | `preview` names the selected sources and shows each combined file, including conflicts and files already in place. Only a conflict-free change has a `digest`. |
| `apply` with the same lists and that digest as `preview` | `receipt` identifies the recovery `point`, sources, selected edits, original folder and resulting version, files written and files left. The state is `applied`, `interrupted` or `unchanged`. |
| `history` with optional `before` | `history` lists eight receipts at a time, newest first. Send its `before` value to continue. |
| `inspect` with `point` | `inspection` checks the saved goal result against the destination and returns `receipt`, `current`, `check_current` and `verified`. It omits edit details, runs no command and makes no recovery changes. |
| `review` with `point` | `review` includes the full receipt, whether the selected result is still `current`, whether the latest check still covers it (`check_current`), a fresh `recovery` preview and eligible saved checks with the project definition’s `revision`. |
| `check` with `point`, `script` and `revision` | Runs that saved command in the actual destination under normal project action rules. Reopen the receipt for the run ID, status, exit code and whether the result changed. |
| `recover` with `point` and the recovery digest as `preview` | A receipt marked `recovered` or `interrupted` lists the files `restored`. This restores only the files this application wrote, merging separate later edits where possible. |

**Reading the goal result.** A comparison or preview shows proposed
changes in the copies. The saved receipt names what reached the project.
Its `goal` gives the owning thread, ID, selection `revision` and current
instructions, state and `current_revision`. Supply the current goal
and expected revision to guard an inspection, review or check. A check
after a revision change requires that explicit choice. Read the point
again after the command. `check.goal_revision` identifies the instructions
checked and `check.revision` identifies the project action definition.
Both `inspect` and `review` return `verified` only for the current applied
result when the latest check passed with full coverage for the current
open revision. An earlier pass stays in history. A failed check can
still be current. Review the command and decide whether it tests what
the goal requires. Lever never finishes the goal or starts another act
on the strength of a pass.

A goal can have several selections. An inspection keeps `sources`
specific to the requested point. It also reads the goal's 64 most recent
selections. If `more_applications` is true, consult project history for
older points. When other points in this list still have work in the
project or need review, `other_applications` maps
their copy IDs to `applied` or `interrupted`. An interruption takes
precedence if a copy contributed to several selections. For an assigned
copy, `other_application_tasks` gives the task ID from its most recent
such selection when known.

`fully_selected_tasks` identifies copies whose edits at comparison time
are accounted for by applied selections. Each copy keeps its own task
and the last turn included in its comparison. Two copies can propose
the same edit. Lever counts it once when the starting file, destination,
path and exact change match. An edit left out of a selection must
already be in the destination. Every edit already there needs a matching
application that wrote it, even when you select it again alongside a new
edit. Recovering that application puts the edit back up for review in
both copies. A later turn in a copy can leave new work there while the
checked files in the project stay the same. Only a fresh destination
check can establish verification.

The clients match that evidence to the task in `sources` or
`other_application_tasks`. A partial selection, a recovered edit, a
new assignment with changes or missing evidence leaves the copy
proposed for review. A later assignment with no edits keeps earlier
proposals in place. Recovering one selection leaves the others in place.

**What can change.** Lever saves a private starting snapshot before it
publishes a copy, including the working files of a dirty Git project.
For an older copy, `basis` identifies a saved first turn or a recorded
Git starting revision. Changes before that first turn stay outside the
comparison. Only the person can choose edits with either fallback.
A copy without a trustworthy start stays available for inspection. The
[comparison limits](#files-that-changed) apply. Lever shows up to 256
edits and 256 KiB of details, with up to 8 KiB per edit. Text changes
can be chosen separately. Binary and large files are whole-file choices
with byte counts and digests. The full file determines identity even
when the display is shortened. Edits that touch, competing replacements,
incompatible starting files, links, extended attributes, changed
permissions and unverified paths need review. A file with unsupported
attributes stays out of the selection. Other edits remain available.
When Git rewrites a private copy file with ordinary read permissions,
Lever compares its contents and keeps the destination's own mode.
Changing whether a file can run or giving others write access blocks it.
Lever checks the destination group before replacing a file and keeps
that group for recovery, including when a deletion is undone. If the
folder would give the file a different group, Lever leaves it alone.
An older receipt without a group cannot restore a deleted file with
group permissions. The combined `.gitignore` edits must leave every
selected path visible throughout application and recovery.
Lever also refuses additions that would put a regular `HEAD` file beside
both `objects` and `refs` directories. Lever treats that folder as Git
metadata and could no longer reach the files to recover them.
Resolve conflicts in a copy and compare again.
The copies, Git index and commits stay in place.

**Who chooses.** Alternatives are the person’s choice. Only a verified
parent in Auto or Full access with authority to act without a prompt can use
`integrate_task` on one finished ordinary assignment it gave in this
folder, while handling that request or its returned result. Give `task`
to compare, add `selected` to preview, then add the
digest as `preview` to apply. Lever checks the expected paths, reports of
who edited them and the actual files before and after the turn. It holds
back competing, continued, nested, promoted or uncertain work, deletions,
executable files, project instructions and harness settings, including
those in subfolders. A separate
`run_project_script` can name its own receipt’s `point` as `integration`
with the action’s `expected_revision`. A passing check gives no permission
to publish, commit, delete a copy or take another action.

**Recovering a completed change.** Review the recovery preview before
confirming it. For an edited file, Lever compares the version it wrote,
the version it saved just before applying and the file you have now.
It can put back one paragraph and keep a separate later edit, even when
Editor saved by replacing the file or you applied another selection to
it. Overlapping edits need review. A replacement after the preview,
even one with identical contents, needs a fresh preview. Lever also
rechecks the contents, permissions, group and folders before writing.

An edit needs the original folder that held the file. Switching Git
branches can remove and recreate that folder even if the file looks
identical. If the original moved, set any replacement aside safely,
return the original and reopen the result. If the original folder is
gone, save your current work. Compare the selected edits with the copy
or Git history and reverse just those edits by hand.

Recovery can remove a file the selection **added** only if Lever can
verify the same file and its access. A replacement with identical bytes
stays in place. Older results without the added file’s identity leave it
for you to review. If you already removed the addition and its folder,
there is nothing to remove.

For a file the selection **deleted**, Lever can recreate missing folders
with their saved permissions when it can keep the original access.
Folders start private. Lever restores their permissions only after
verifying the files it put back. An older result without folder modes
can recreate missing folders privately under the project root or an
empty subfolder you own with a compatible group. If you recreated the
empty parent yourself, Lever keeps its permissions. It checks before
each write for unrelated entries, including ones that arrived during
staging. Recovery never replaces a file that appeared at the deleted
path.

When two results deleted files from the same folder, Lever can recognize
the folder it recreated for the first recovery. A check still needs the
original folder. A replacement can block recovery of a completed
deletion. An interruption can also leave a private folder before Lever
records that it made it. In either case, set that folder aside with all
its contents. Reopen the result with the folder absent to recover the
deletion and the saved permissions. Compare the files before bringing
the other work back, keeping both versions wherever they differ.

**After interruption.** Before the first swap Lever records the state
about to change in `recovery.db`. It stages every file, then rechecks the
selection and authority as it writes. Stop, disconnection or a late edit
can leave some changes in place. Open **Saved results** before retrying.
Review the files and the recovery preview. **No files changed** means
there is nothing to put back. A conflict in the preview blocks that
recovery. Stopping before the first file goes back keeps the earlier
result and check. When you reopen the result, Lever removes an empty
folder only if its records confirm it made that folder for a canceled
write. Resuming skips files Lever already put back.

If Lever can’t verify a file or folder, **Left for review** names the
affected paths when you open the result. Lever keeps the recovery point
and offers the other confirmed files in the preview. A file can appear
under both **Written** and **Left for review** when the write finished
but Lever can’t verify the file or its folder now. An unconfirmed write
stays out of **Written**, and an unconfirmed recovery stays out of
**Restored**.
If the folder moved during a swap, return the original folder to its
place and reopen the saved result for a fresh preview.

If a file beside the result may contain another edit, **Left for review**
gives its exact path, including the hidden `.crowbar-restore-` name.
For a moved folder, look for that name in the original folder. Lever
can finish cleanup when the folder returns. Check any file left there
before deleting it. The receipt keeps the names of files left beside the
result after recovery too.
The saved result survives a restart and removal of the source copies.
Running a check is separate from applying. The receipt keeps the latest
check and up to 16 `earlier_checks`, without command output. Opening a
completed result while a folder is away leaves the application outcome
intact. Lever records the running check’s final status and exit code.
If the selected files are still unavailable when the check finishes,
Lever marks the result changed and a passing command cannot confirm it.
A current check needs a finished run, the same saved action and a
matching snapshot of the destination’s files and Git state. A changed
dependency, an unfinished check or missing coverage leaves
`check_current` false.
Skipped hard links, ignored files and excluded names such as `BUILD`,
`node_modules` and `.env` count as missing coverage. Lever does not
read those inputs to verify a check. A scan that runs out of time or
reaches a size or entry limit also leaves coverage incomplete. Lever
compares what it could verify at both ends of the check, including
contents, file and folder identity, groups and all permission bits.
These checks do not expand the permissions Lever can restore.
An observed change invalidates a pass. A shorter scan alone leaves a
successful command marked **check passed with incomplete file coverage**.
After Lever has decided the outcome, Stop can no longer change it. Read
`check.status` for success or failure. Restoring files cannot recall
messages or undo effects of commands outside these files.

#### `copy-storage`, `set-copy-retention`

In **Lever Settings → General → Project copies**, choose **Refresh** for
the space used across all projects. This includes copies you started and
copies made for delegates, their builds, and files held during preparation,
review or removal. The default **Forever** leaves removal to you. Choose
**1 day**, **7 days**, **30 days** or **90 days** to let Lever remove
unchanged copies after a complete integration. The period starts when
the application succeeds. A shorter period can make an older copy eligible
immediately. Choosing **Forever** stops new automatic removals. If Lever
is committing a removal, wait for it to finish and choose the period again.
You can change the period even while Lever measures storage or if a
measurement fails.

Lever checks on startup, when the period changes and hourly while enabled.
It needs a saved starting point, every edit selected and written in one
application, a current receipt and readable recovery files. It checks the
same folder identities, owner, task, turn history, files, permissions and
Git state in the copy. The project must still hold the applied result.
You can stage or commit those files in the project. Changing one keeps
the copy. Lever leaves unrelated project files alone.
A partial application, a later edit in the copy, missing evidence from
an older version, incomplete coverage or a recovery in progress keeps
the copy. A clean comparison alone gives no permission to remove it.
Moving, archiving or deleting a thread gives none either.
If you choose a returning teammate, Lever keeps their copy while it checks
your message and captures any window or display you share. The copy stays
while the message waits in the queue and while the turn runs.
If the Agent asks to return to a teammate, Lever keeps their copy while
you decide and while it prepares the assignment. After you decline or the
work ends, the next automatic check considers the copy again, including
any new work.

Review copies with builds or ignored files yourself. The comparison can
leave these out even when they contain work you need. Lever also keeps
copies with local Git work such as branch descriptions, tags, extra
branches and unapplied patches. A merge can leave a copy with the only
version of a file that contains just its edits. A delegate’s starting
snapshot can hold uncommitted work even after you commit the result.
In a plain folder, changing another project file can leave the copy
with its last saved version. Lever keeps these copies for review too.
Save anything you need elsewhere before confirming removal.

Before removal Lever runs the [same review](#review-copies-remove-copies)
as for a person. It waits for a closing harness and checks the thread’s
control group for commands even after a restart. It also checks whether
a command it can see is working in the copy or a subfolder, even if you
moved or deleted the thread. Use **Stop** for commands the thread still
controls. Otherwise close the command or wait for it to finish. If you
rename a thread during review, Lever leaves its copy for the next check.

Lever keeps unique, missing or unchecked work for review. Only the
person can confirm discarding unique work.
The saved receipt, recovery files and thread history remain available.
A restart restores a copy still under automatic review for a fresh check.
Once deletion has begun it resumes only the approved entries.

Both operations use the person socket. Request `{"op":"copy-storage"}`.
The `copy-storage` reply gives the saved `retention` and a fresh count of
allocated `bytes` below [Lever’s copies folder](#state-and-logging).
It counts hard links once, skips link targets and stays on that filesystem.
Shared blocks can make the space freed smaller. When `incomplete` is true,
the measurement is partial. Check folder access and refresh. The counts
`copies`, `prepared`, `review_updates` and `removing` describe published
folders, prepared folders, review backups and removals in progress.
A missing folder uses no space even if it still has a record.

Send the period you saw in `expected` and your choice in `retention`.
For example, send
`{"op":"set-copy-retention","expected":"forever","retention":"seven-days"}`
to keep integrated copies for a week.
Both take `forever`, `one-day`, `seven-days`, `thirty-days` or `ninety-days`.
An `ok` reply confirms the saved choice. If it changed elsewhere, refresh
and choose again. The person socket also sends the period in `instances`
replies and events, so a window can follow changes independently of the
storage measurement. Lever omits `copy_retention` from those messages and
from `lever.json` for `forever`. Invalid settings suspend automatic cleanup.

**Interrupted work.** Let an active operation finish and refresh. If the
count remains, check `copies` under Lever’s state folder, normally
`~/.local/state/crowbaros/lever`. Keep hidden folders in place while
checking them.

- A complete `.preparing-<copy-id>` may predate its database record.
  Save any files you need elsewhere. Retry the original request with the
  same key to publish a recorded copy. An unrecorded folder can remain
  outside the list. Lever never infers permission from a missing record.
- An interrupted review can leave earlier files under
  `<copy-id>/.git/lever-update`. Keep that copy and its backup together,
  compare them with the project, save the work you need and start a fresh
  copy. Removal stays blocked while the backup is present.
- If a removal stops, restore access and restart Lever. Keep the
  [saved inventory](#state-and-logging) beside the folder.

#### `review-copies`, `remove-copies`

In the drawer choose **Review copies** on a task group. Review the whole
group or just one copy. For a project, start a draft, choose **Change** by
the working folder, then **Manage copies**. The [terminal client](client/README.md)
offers `copies`, `remove-copy` and `remove-copy --group`. The person and
surface sockets use the same two operations.

| `review-copies` fields | What Lever checks |
| --- | --- |
| `"type":"project"`, `project` and optional `before` | One page of the project’s copies, newest first. Use the reply’s `before` for the next page. A list gives no permission to remove anything. |
| `"type":"copy"`, `project` and `id` | One copy of that project |
| `"type":"task"` and `task` | The copy given to that task |
| `"type":"group"` and `group` | All remaining copies given to the group |

The `copy-review` reply repeats the `target` and lists `copies`. Each row
has the saved `copy`, the thread that used it in `used_by` and a `group`
when known, disk use in `bytes`, and `work`. Disk use counts allocated
blocks once per file in a copy, including ignored builds. Copies can share
blocks with the project. Removing one may free less space than it shows.

- `clean` means Lever found no unique work. In an ordinary folder it compares
  each file with the project at the same relative path, including whether it
  can run. A file missing in the project counts as unique.
- `unique` gives counts in `edits` and `commits`, with up to six examples of
  each in `paths` and `revisions`. Git checks include staged and unstaged
  changes, untracked files and commits beyond the reach of the project’s
  references, even on a detached head. Ignored build output does not count.
  A tracked file still counts if its name matches an ignore rule. Scripts
  in the copy’s Git hooks folder count too. When a review leaves earlier
  revisions with files filtered out, Lever checks that it can reproduce
  those commits from revisions the project still has. Lever
  records a delegate’s own starting snapshot in `git.start_revision` when
  it differs from the base. It protects the files in that snapshot too.
  A recovery point’s starting commit is both the base and the snapshot.
  The review names files unique to the copy and skips that commit itself.
  An older copy without that record can show the snapshot as a unique commit.
  Lever also compares the copy’s Git files with the record made before
  publication. A change to Git’s configuration, references or object
  store can require a separate discard decision. This includes local
  tags, patches and branch notes. Both confirmation steps share the six
  file examples between Git changes and edits to your files. The first
  three places can show Git changes. Unused places go to either kind
  of work. Hooks count once.
  The object store counts as one entry, and `.git` can stand for additional
  changes. If the starting record is unavailable, including after a review
  update, check the copy’s `.git` folder yourself.
  Refreshing only the index’s file timestamps leaves the check unchanged.
- `missing` lets the person clear the record when the folder is already gone.
  `unchecked` means Lever could not check the work safely. A `blocked` row
  says why the copy must stay. A replaced folder or link, a turn, a command,
  a waiting task or a reserved launch can block a whole group. Lever also
  keeps a copy whose Git folder holds a linked worktree or submodule.
  A dependency built in an ignored folder can have submodules of its own.
  A linked worktree there still blocks removal. An interrupted review
  update keeps the copy and the files set aside during the update.

The first removal review shows the latest title of the same thread, even
if naming finished during inspection. Renaming the thread after that
invalidates the confirmation. Review the copy again before removing it.

Show the review before sending `remove-copies` with its `confirmation`.
That value works once and expires after five minutes or a restart. When
there is unique work, Lever returns another `copy-review` with `discard`
true and a new `confirmation`. Show the named work and get a separate
decision before sending it. Keeping the work at either step leaves all
copies in place. If a copy or its work changes, review it again.

The `copies-removed` reply lists the removed IDs in `copies`. The project
and thread histories stay. Affected tasks and threads say `copy_removed`.
Read the answers as usual. Start a new thread in the project to continue.

Only when the person asks, the Agent calls `remove_task_copies` with one
`task` or `group` ID from its own receipt. Lever checks the main session,
the person’s live turn and the original giver of each copy. A task result,
a scheduled turn, another thread’s work or a child made independent cannot
authorize removal. Lever shows the same decisions to the person even with
Full access. The tool returns the IDs in `removed`.

#### `check-work-folder`

Ask what a new thread finds in a project's folder before it starts there.
The person and surface sockets take it. It starts no harness and changes
nothing.

```json
{"op":"check-work-folder","project":"p-book"}
```

```json
{
  "reply":"work-folder","project":"p-book","folder":"/work/Book",
  "recovery_points":[{"point":{"thread":"t-01a2b3c4d5e6","turn":3},"title":"Fix the ending"}],
  "writers":[{"thread":"t-01a2b3c4d5e6","title":"Fix the ending","files":["chapters/two.md"],"count":1}]
}
```

`project` takes an ID or a unique name. Set `folder` to look at another of
its folders. A folder that is missing or was replaced gives `project-error`.

- `git` is there only for the root of a Git repository, as in
  `"git":{"branch":"main","committed":true,"branches":["edition","main"],"remote_default":"origin/main"}`.
  It lists what a
  [copy](#create-project-copy-project-copies-cancel-project-copy) can start
  from, with up to 256 local branches. Lever doesn't fetch.
- `recovery_points` lists saved starts for this folder, newest first.
  Each holds the thread's `title` and a `point` such as
  `{"thread":"t-book","turn":3}`. An empty list is omitted. The drawer
  and `crowbar-agent copies PROJECT` show these choices. A point may
  expire between listing it and asking for a copy.
- `writers` lists the threads at work now that can change files here. They
  work in the folder, in a subfolder or in a folder that contains it, which
  sets `around` to `true`. Threads in Plan or read-only access are left out.
  A thread at home or elsewhere is listed once it changed a file here, also
  through a link to the folder or the file. `files` names up
  to eight of `count` files that its harness
  [said it changed](#overlapping-edits) in this turn or that it was given.
  No harness reports what a command changes, so Lever can't tell whether the
  new work will meet the old. The list warns and stops nothing.
- `copy_by_default` is `true` when the project starts work in copies.
- `earlier` is there when you gave the `request_id` of a person's
  [launch](#launch-thread) and it isn't new. `copy` means that a copy was
  made with that ID as its `key`: launch there. `sent` means that Lever has
  the launch: send the same one again. Either holds even if the project has
  since changed where it starts work.
- `setup` names the project's actions that a [launch](#setup-during-launch)
  runs in a new copy.

The answer ages while threads work. When a harness says that a turn changed
a file for the first time, connections that sent `projects` with `watch` get:

```json
{"event":"files-edited","thread":"t-01a2b3c4d5e6"}
```

While Lever has goal results on record, another reported edit to the
same file in the same turn also sends this notice. At the end of a turn,
Lever sends it if the comparison finds changes or cannot rule them out,
even when the harness reported no edits and the turn had no goal.
This includes replacements with identical contents, changes to
permissions or groups, folder changes, the Git branch, commit or index,
and gaps in coverage. A complete comparison that finds the same project
leaves visible checks alone unless Lever published a goal check,
inspection or review of that folder during the turn. The turn could
have restored an earlier version after that result. Browsing project
history alone does not trigger the notice.
Lever also sends it after applying or recovering files, including when
a write may have stopped partway. A review or recovery preview can also
finish an interrupted file swap. Lever sends the notice if that changes
files or folders. A successful copy review that finishes a swap includes
its `review_id` on the notice.

A saved command can change files even if it fails or stops. When the
command ends, Lever sends `files-edited` with the command's `run_id`.
A client waiting for that exact check can use its result. Review other
visible results again, since a folder can belong to several projects.
The notice omits `thread` for work outside a thread. Edits outside
Lever can go unreported.

#### `launch-thread`

The person and surface sockets take `ClientRequest::LaunchThread`.
The Crowbar bridge takes `launch_thread` with the same fields and no
`op`. Both start a fresh thread. For example,
`{"op":"launch-thread","project":"Book","message":"Check the ending","switches":{},"request_id":"ending-1"}`
starts turn 1. Omit `message` to leave the thread idle. Omit `title`
for automatic titling. A launch updates list watchers without subscribing
the caller to the new conversation or changing the person's last pick.

The [drawer](../apps/shell/README.md) offers `/launch Check the ending`
and a project picker. From a [terminal](client/README.md), use
`crowbar-agent launch Book "Check the ending"` or list the IDs and
folders with `crowbar-agent projects` when names coincide. The Agent
can [look up its project](#list-projects-and-update-project) with
`list_projects` before calling `launch_thread`.

Choose one destination.

- `project` accepts a project ID or unique name and uses its primary folder.
- `cwd` accepts a registered project folder's absolute path or its path
  from `~/`. Give it with `project` for another of that project's folders.
  Shared folders need an unambiguous project choice even if
  only one owner is visible. Specify that project's ID to launch there.
- `"plain_talk":true` starts without a project in the person's home.

Choose where the thread works with `workspace`. Omit it for the project's
saved choice, initially the project folder. Naming a folder in `cwd` is not
that choice: a project that starts work in copies copies the folder you named.
**No project** has no copies.

| `workspace` | Working folder |
| --- | --- |
| `{"type":"root"}` | Work directly in the selected project folder. Set `folder` to another folder of the project when `cwd` names none. |
| `{"type":"copy"}` | Prepare a separate copy of current work, including local edits. |
| `{"type":"existing_copy","id":"c-ending"}` | Continue in an available managed copy of this project. Its exact absolute working `path` can replace `id`. |

For a project with several roots, a new copy uses one registered folder.
Choose it with `cwd`, or give `project` and `workspace.folder` together.
Use the [copy options](#create-project-copy-project-copies-cancel-project-copy)
`start`, `branch`, `exclude` and `compare_with` inside `workspace`. For example,
`{"type":"copy","folder":"/work/Notes","start":{"branch":"edition"},"branch":"proof"}`
starts a clean copy of a local branch on a new branch named `proof`.
Use `{"type":"copy","start":{"recovery-point":{"thread":"t-book","turn":3}}}`
to start with the folder as saved before that turn. The receipt names
the point in `copy_start` and the thread and task name it in `copy_recovery`.

For a clean Git start, `base_ref` also accepts `HEAD`, a full local SHA-1
or a local branch name. `"start_from_origin":true` selects the last
locally fetched default branch of `origin`. Choose only one of `start`,
`base_ref` and `start_from_origin`. Lever never fetches. Only one
thread can own a copy at a time. Before claiming an
existing copy, Lever also checks for threads started directly in its
folder or a subfolder, including through a symbolic link. While a copy
is reserved or owned, a new `send`, a direct launch or `make-project`
cannot use that folder or its subfolders, even through an alias.
Archiving, moving or deleting the thread leaves the files, edits and
commits intact. [Retention after integration](#copy-storage-set-copy-retention)
is a separate choice. Use `project-copies` to find retained copies.

Only the person can choose another project. The Agent can use its own
verified project or explicitly choose **No project**. A project ID,
path or thread link grants no access. Lever verifies the calling session
and active turn as for [task tools](#the-agents-task-tools).
Lever checks the caller's project even for **No project** launches.
If that project was registered during the turn and Lever cannot verify
the running session's folder, try the launch again on the next turn.
Native helpers, read-only children, Plan and read-only sessions cannot
launch. In Auto, Lever can prepare a copy and launch a thread with the
same or less access. Setup or a destination whose access is greater or
can't be compared needs approval. Ask first, Accept edits and other
writable workspace modes require the person to approve the destination,
harness, Model, effort, mode and complete message. Full access can launch
directly when any setup already has the person's trust. A harness may also ask permission to call the tool.

Outside Auto, when approval is required, Lever asks before preparing a copy. Declining
leaves the project untouched and creates no copy. The launch request
then shows the source, actual working folder, Git branch when applicable,
exclusion counts and resolved starting choices. Declining at this point
keeps the copy for a retry by the caller. An existing copy needs only
the launch request.

Explicit `instance`, `model`, `effort`, `switches` and `mode` choices take precedence
over the same [project preferences](#set-project-start) used for a
first message, then Lever Settings. Name both the instance and Model
to carry the caller's choice. A Model alone must
match one allowed, enabled and runnable instance. Lever checks the
offers for the destination folder, including the configured access for
Codex. When access comes from that folder's configuration, Lever
checks that the live default still agrees before the first message.
A project mode must fit the folder's access and Lever Settings. Lever
keeps the folder's access with the launch and checks it when the first
message arrives, even after a restart. A cached offer cannot override
tighter live access. Changing project preferences leaves the choices
of an already launched thread intact. Only the person can choose `switches`. The person's
client sets `has_quotes` when it composed `message` with quotes, so slash words
in it are plain text. With `no_default_switches` the thread starts with
the switches that `switches` turns on and no default.
A thread an Agent launches, or one launched without the field, starts with
none on, whatever the defaults. Send `{}` to take the defaults.
Project defaults without a harness apply to the default harness.
Lever checks the catalog in the actual working folder, including
additional project folders and copies. It skips a saved Model or effort
from Lever Settings or the last pick when the destination does not offer
it. The harness default can supply a missing Model. An unavailable
explicit or project choice, or a harness that cannot confirm access,
stops the launch.

The harness must be allowed by every limit covering the source or copy,
including enclosing folders. For an Agent's copy launch, the calling
harness must also be allowed in its own working folder and the source
of any copy it occupies. Lever verifies both folders and the recorded
Git branch before starting and again before sending. If either folder
is missing or replaced, check the project and its copies. Lever never
falls back to the original.

`Reply::ThreadLaunched` uses `"reply":"thread-launched"`. The bridge
returns the receipt directly. It includes `thread_id`, `title`, the
Markdown `link`, `project_id` when applicable, `cwd`, `instance`,
`harness_name`, `model`, optional `effort` and `switches`, `mode`,
`state` and, for a first message, `turn`. A working receipt records
acceptance. Lever
checks the actual session before delivering the first message, even
for a thread created idle. Replacing the working folder or one of its
ancestors blocks delivery and retries, including after a restart.
An Agent's first message has `"origin":"launch"`. The terminal,
copied transcripts, titles and handoffs label it **Agent launch**.
History, Shares and allowances stay behind.

For a copy, `cwd` is the working path. The receipt, `list`, `resume`,
`list_threads` and `read_thread` include `copy_id`, `copy_path`,
`copy_source` and, for Git, `copy_branch`. The bridge includes
`project_id` for a thread in a project. The receipt also gives
`copy_start` and any `copy_exclusions` as counts by reason. The
person can inspect example paths with `project-copies`.

This request leaves the thread idle in a new copy, using the
[project preferences](#set-project-start) above.

```json
{"op":"launch-thread","project":"p-book","workspace":{"type":"copy","exclude":["notes/private"]},"title":"Proof","request_id":"proof-1"}
```

```json
{
  "reply":"thread-launched","thread_id":"t-abc","title":"Proof",
  "link":"[Proof](crowbar-thread://t-abc)","project_id":"p-book",
  "cwd":"/state/copies/c-proof","copy_id":"c-proof","copy_path":"/state/copies/c-proof",
  "copy_source":"/work/Book","copy_start":"current","copy_exclusions":{"requested":1},
  "instance":"opencode","harness_name":"Stub","model":"stub/stub-1",
  "effort":"high","mode":"ask-first","state":"idle"
}
```

Use the same `request_id` and fields to retry after a disconnect or
restart. Keys belong to the originating thread across turns. The person
and surface share a separate key space. Drawer draft keys belong only
to [first sends](#resolve-draft). An identical launch retry returns
the original link and starting choices. The person and an Agent with
current access to the same project also get the state of the launch turn.
For **No project**, the Agent gets the same acceptance receipt on
the first call and each retry, even if the harness fails to start.
The person can see the outcome in the thread. The link grants no
permission to list, read or wait for the other thread.
A conflicting key, changed destination or unavailable thread cannot
start another copy of the work. To start different work use a fresh key.

Matching retries share one preparation, including while Lever is
recording and publishing a copy after its creator disconnected. A
matching retry that arrives while a previous preparation is being
cancelled waits for cleanup to finish, rechecks the destination and
prepares again; `working` is still returned once that job's time limit
has passed. The person can
[cancel preparation](#create-project-copy-project-copies-cancel-project-copy)
until Lever records the copy, which also cancels matching retries
already submitted or waiting on that preparation. Stop all also stops
pending launches. Stopping the caller leaves a thread that already
started running independently.

When a launch has a `request_id`, Lever reserves the recorded copy for
that caller. The reservation survives a restart, a failed catalog check
or a declined final approval. Repeat the launch to finish publication
and reuse the same copy, including any edits. To change the choices,
the same caller can select that `existing_copy` with a new request ID.
Once that launch succeeds, the original request ID is retired.
If Lever stopped before publishing a recovery copy, the person can
[review and remove it](#review-copies-remove-copies) while no launch
or setup is using it. Removing it retires the request ID and releases
the branch name.
Deleting the calling thread also retires its pending launch keys and
releases its reservations. A published copy keeps its branch and files
and can be selected with a fresh request.

##### Setup during launch

When a launch prepares a copy, Lever selects the saved
`run_on_copy_create` actions for its source folder. The commands run
in list order in the new thread's control group, in the verified copy,
before turn 1. An idle launch runs setup and stays idle. Opening the
project or launching in the original folder never runs setup.

* On the person socket, include a `request_id`. If any grant is missing,
  Lever keeps the new copy and returns a refusal with its path, the
  reserved thread ID and the exact commands. Review them, save the
  [grants](#list-projects-and-update-project) and repeat the same launch.
  Without a key, select that `existing_copy` explicitly.
* For `launch_thread`, the launch request shows the commands and actual
  copy. **Trust setup and start once** authorizes only this launch. Even
  Full access requires this decision for untrusted setup. Declining
  keeps the copy. The Agent cannot save trust.
* A copy prepared separately with `create-project-copy` can receive
  grants before its first launch. Without a grant or pending review,
  choosing an existing copy leaves setup to the person. A copy that has
  already belonged to a thread never runs automatic setup again.

Watch [project script events](#run-project-script-and-cancel-project-script)
for the reserved thread ID, output and status. Stop by run ID, by
thread or with Stop All. Lever also stops pending setup when the
caller disconnects. Each command can run for up to 170 seconds. The
Agent's bridge waits up to 210 seconds for the whole launch, including
approvals, copy preparation and every setup command. If the bridge
disconnects, check the copy before asking for more work.
Setup requires a mode whose limits the command
worker can honor. Lever rechecks access, folders, branch and reviewed
settings before the next command and before starting the thread.

If a command fails, the launch reports the action, folder, diagnostic
and bounded output. Lever keeps the copy and sends no message. A retry
after an attempted command without a launch receipt cannot replay the
command or send the prompt, even after a restart. Until the launch
finishes or the person recovers the copy, direct starts in the copy
or any of its subfolders are refused, even if the launch had no
request ID. Inspect the files.
Once Lever confirms the setup control group is empty or gone, the
person can recover that `existing_copy`
with a new `request_id` and no `message`, even if an Agent reserved it.
Declining setup before any command starts keeps the original
reservation. Review and run any remaining actions
explicitly in that idle thread before sending the first message. Using
the copy closes other pending launch IDs for it, even if the thread
is later deleted.

#### `make-project`

Makes an idle thread a project: creates the project folder if missing (an
existing folder given as `path` is used as-is and nothing inside changes), ties the thread to
it in Lever's record, emits `thread-updated` with the new `cwd` (and refreshes
list watches), and schedules a new harness session in the project folder with a
`<thread-history>` handoff on the next turn. Either `name` (with optional
`place`, defaulting to `~/Projects`) or an exact `path` is given. You can
register the current folder as a new project even when the thread
matched an enclosing project. If the thread had no project or pending
choice, making its current folder a new project keeps its session.
Changing owners retires the session even in the same folder. A project
created through the Agent's tool during a turn also starts a fresh
session on the next turn.

With a `name`, the folder is new. Its `place` must exist, be a folder and
be writable, and nothing in it can have that name yet. Lever creates only
`~/Projects` when it is missing. Any other unusable parent, or a name
already used, is a `project-error` that says what is wrong, and nothing is
created. Give an existing folder as `path`. The Agent's `make_project` tool
still creates missing folders on the way to its `place`. It can reuse a
folder that belongs only to its current project.

`make-project` refuses a reserved or owned copy as a destination, even
for the thread already working there. The thread keeps its copy and
session.

Lever prepares the folder in a worker. Before moving a thread it checks
that the thread, session and turn still match. If another turn has
started, the thread stays in place. A folder created by the first
request stays, and `path` can use it without changing its contents. Lever refuses
a missing or replaced project folder. It saves the verified project,
thread location and session handoff together. A refusal leaves the
original session in place. When an existing project folder belongs to
several projects, including through an enclosing root, the thread
moves to the folder and you choose its project.
A move blocked on a folder prevents another move of that thread until
the worker finishes or Lever restarts.

Request:

```json
{"op":"make-project","thread":"t-01a2b3c4d5e6","name":"notes","place":"~/Code"}
```

or with an explicit folder:

```json
{"op":"make-project","thread":"t-01a2b3c4d5e6","path":"~/Projects/notes"}
```

Reply:

```json
{"reply":"project-made","thread":"t-01a2b3c4d5e6","cwd":"/home/crowbar/Code/notes","created":true}
```

Errors: `no-thread`, `working` (a turn, subagent, waiting request, or pending
steer of the thread is active, or the thread is being deleted), `project-error`
(the folder cannot be created or is not a directory), `invalid-request` (for
example giving both `path` and `name`/`place`), `storage-error`.

For the drawer's inline folder picker (since `crowbaros-shell` runs under its
own account and cannot read a `0700` home directory on Base), Lever also accepts
`op: "list-dirs"` with an optional `path` (defaulting to `~`) and replies with
`reply: "dirs"`, `path`, `home`, `parent`, and up to 64 non-hidden subdirectory
`entries` (`{name, path}`). An optional `repository` suggests the nearest
enclosing folder with a Git marker. Browsing runs no Git commands.
The initial listing can suggest an existing ancestor of a proposed path.
For a path the person enters or selects, the drawer sends `"exact":true`.
That request fails if the directory is missing or unreadable.

#### `send`

For the person, this sends a message to a thread, starts a thread when
`thread` is omitted or `null`, and subscribes the connection to its events.
A [thread process](#who-can-read-a-thread) must supply its own ordinary
thread ID and receives no subscription.

Request:

```json
{"op":"send","thread":null,"text":"List the files","cwd":"/home/crowbar"}
```

- `thread`: existing thread ID, or `null`/omitted to start a new thread.
- `conversation` is the project ID when the person sends from the project
  name in the drawer or launcher, or uses `crowbar-agent project`.
  Both person and surface sockets accept it. A first send omits `thread`
  and includes the same ID in `project`, the working folder in `cwd` and
  a fresh `draft_key`. Later sends name the marked `thread` and keep
  `conversation` so Lever can reject a moved or deleted destination.
  An ordinary send, a Side thread and [`launch-thread`](#launch-thread)
  leave this association alone.
- On a conversation send, `expected_mode` names the access the person saw.
  For a new thread using harness settings, read the concrete mode from
  the folder's Models before sending. Lever also checks the access a
  harness change would apply, including the access restored by cancelling
  a pending move. A mismatch returns `invalid-mode` before the move,
  turn or queue entry. This expectation grants no access. An explicit
  `mode` still chooses access.
  An accepted key returns its receipt even if the mode has since changed.
  To check a receipt while a thread needs a new access choice or after
  its folder changed within the project, repeat the original message
  and options with its `thread`, `conversation` and `draft_key`. Set
  `expected_mode` to `choose-access`. This cannot start or queue work,
  even with an explicit `mode`. The terminal omits the old location
  when checking a receipt after a move.
- Lever records the binding and receipt with the first turn. A competing
  first send can join the same thread when the place, access and starting
  choices agree. Check the destination again if Lever refuses a conflict.
  Keyed messages arriving during a turn queue in acceptance order. The
  queue entry and receipt commit together. The terminal receives `sent`
  or `queued` and follows the answer. The drawer receives `draft-resolved`
  when joining a thread started elsewhere, so it opens the saved history.
- The terminal can use a nonblank key of up to 128 bytes without control
  characters on a conversation send. Repeating an accepted key with the
  same project, message, attachments and explicit choices returns
  `draft-resolved` with the saved thread. While that message still waits
  in the queue, the terminal receives the same `queued` ID and follows it
  through to its answer. Taking the message back or stopping it in the
  queue marks the receipt withdrawn. Repeating that key returns an error.
  Use a fresh key to send it again or to send a different message.
  A project rename, archive or restore keeps the association.
  A missing folder blocks new work there. Deleting the thread or moving
  it out of the project releases the binding and retires its keys. Even
  moving it back leaves the thread independent.
- The drawer can include a fresh `draft_key` of 32 hexadecimal digits on
  a first message. Lever commits that key with the thread and its first
  turn. A key already settled cannot start another turn. A refusal
  names the key in `request` so an unrelated error cannot interrupt
  the send. After a refusal or a lost reply, the drawer uses
  [`resolve-draft`](#resolve-draft).
- `request` is the client's own ID for the message, up to 128 bytes. A
  refusal carries it back, so a client can tell which message was refused
  while it asks for other things. A `draft_key` takes its place on a first
  message that has one.
- `project` is an optional saved project ID for a new thread only.
  Include its absolute primary path in `cwd`. Lever checks the folder's
  identity and saves the project, working directory and first turn
  together. An unknown ID, mismatched path or missing or replaced folder
  gives `project-error` before a thread starts. With `workspace`, `cwd` can
  be any of the project's folders. Omit both fields for an
  ordinary start at home outside projects. Resuming a thread keeps its
  destination. When a harness reads Models by folder, Lever checks the
  idle thread's recorded working folder before using saved project offers.
  If the folder changed while the session was open, Lever returns
  `project-error`. Restore the folder or start a new thread there.
- `workspace` says where a first message in a `project` works, in the
  [same form as a launch](#launch-thread). `{"type":"root"}` is the folder in
  `cwd`. `{"type":"existing_copy","id":"c-ending"}` is a copy of that folder.
  It needs a `draft_key`. Lever checks the copy, its original folder, its Git
  branch, the limits on both folders and that nothing else uses the copy. It
  gives the copy to the thread together with the first turn. A refusal starts
  nothing, in the copy or in the original. To make a new copy, use
  [`create-project-copy`](#create-project-copy-project-copies-cancel-project-copy)
  first, so its exclusions are known before the message goes. A project that
  starts work in copies refuses a first message without `workspace`. As with a
  [fork's copy](#fork-thread-and-choose-fork-copy), no setup runs.
- For an existing project conversation, include the displayed place in
  `workspace` on each send and retry. Use
  `{"type":"root","folder":"/work/Book"}` for the thread's working folder
  or `{"type":"existing_copy","id":"c-ending","path":"/work/copies/c-ending"}`
  for a managed copy. Both paths must be absolute. A copy requires both its
  ID and its working path. Leave out `cwd` and `project`. Lever checks the
  place again after deferred work, including when a competing first send
  joins the conversation. A mismatch returns `project-changed` before sending
  or queuing anything. A move within the project keeps the conversation
  and its receipts. An accepted key still resolves after the move.
  Clients that omit `workspace` on an existing conversation rely on the
  current location of the bound thread.
- `expected_start` on a first message with `cwd` holds the project
  preferences the client saw, including `{}` when it saw none. Lever
  compares them again before accepting the turn. For a project with
  choices but no saved harness, the snapshot must name the default
  harness in `instance` as returned by `models`. For a message without
  `switches`, Lever compares everything but the switches and the thread
  starts with each off. A different harness
  chosen for this message belongs in the send's own `instance`.
  A mismatch with the checked preferences gives
  `project-error` so the person can check the choices and retry. If
  omitted, Lever reads the [project preferences](#set-project-start)
  for a chosen project or a single matching project. Pass explicit
  choices separately.
- `text` holds the message. It can be empty when the person attaches
  images, documents or secrets without a delegation request.
- `secrets` maps up to eight public names to nonempty, single-line
  credential values of at most 8192 bytes each. A name starts with a
  letter, number or underscore and can also include spaces, dots and
  hyphens. Names are at most 64 bytes. Only the person can attach them,
  and the thread must allow edits. A read-only delegate cannot receive
  secrets. Lever refuses a message that repeats a value in its public
  names, text, image labels, document names or paths, or attached clipboard
  or selection. A name cannot include
  an active private file name or a value Lever redacts in another thread.
  The client writes the request as a private frame. Lever creates one
  private file per value in memory. Only public names and paths accompany
  the message in the record, queue, events and harness prompt. A failed
  write or taking a message back removes the files. Repeating a settled
  conversation key cannot replace a value. Use a fresh message for that.
  If a queued file is gone, Lever drops the message and records a note
  asking for the secret again. Lever offers no Retry for a message with
  an attached secret. A failure that pauses the queue still holds it.
  A direct retry returns `refused`. Supply the value in a new message.
  The files have the same [lifetime and redaction limits](../docs/architecture.md#external-credentials)
  as answers to `request_secret`.
- `retry`: `{"turn":3}` sends [the message of an unanswered
  turn](#sending-a-message-again) again. `thread` goes with it and `text` is
  empty. The client can include `request`. On a project conversation,
  include `conversation`, `workspace` and `expected_mode` to check the
  destination and access.
  A change to the original message gets `invalid-request` naming the field.
- `images`: optional array of up to 6 attached PNG images (`{"mime_type":"image/png","data_base64":"...","label":"..."}`, each ≤ 2 MiB raw PNG). Lever validates, downscales to ≤ 1920 px, persists full PNGs under `<store_dir>/attachments/<thread>/<id>.png` (`0700`/`0600`, removed on unqueue or thread deletion), stores compact ≤ 240 px PNG thumbnails in SQLite and broadcasts them on `message`/`steered`/`queued` and `resume`, and forwards images to vision harnesses (or file paths to non-vision harnesses).
- `{"op":"read-attachment","thread":"...","id":"..."}` reads a persisted attachment back as `{"reply":"attachment","id":"...","mime_type":"image/png","width":...,"height":...,"data_base64":"..."}`.
- `{"op":"read-viewed-image","thread":"...","id":"viewed-..."}`, on the surface socket alone, reads the larger copy of a picture the Agent looked at. The reply is `{"reply":"viewed-image","thread":"...","id":"...","copy":{...},"original":true}`. `copy` has `"state":"kept"` with `width`, `height` and `data_base64` (a PNG of at most 1920 px and 2 MiB), `"state":"removed"` when only the thumbnail is left, or `"state":"unavailable"` when Lever has no such picture or cannot answer. `original` says that a file the picture came from is still there and unchanged.
- `{"op":"open-viewed-image","thread":"...","id":"viewed-..."}`, on the surface socket alone, opens that file in Viewer once Lever has checked it again. The reply is `{"reply":"viewed-image-launch","thread":"...","id":"...","status":"opened"}`, with the same `status` values as `generated-image-launch`. Neither request takes a path.
- `{"op":"open-video","thread":"...","id":"video-..."}`, on the surface socket alone, opens [a video a reply embeds](#videos-in-a-reply) in Viewer once Lever has checked that it is still the same file. It takes no path. The reply is `{"reply":"video-launch","thread":"...","id":"...","status":"opened"}`, with `missing`, `changed` or `unavailable` in `status` when nothing opened.
- `cwd`: optional absolute path for a new thread's working directory (defaults
  to `$HOME`). Once Lever knows the harness offers no Model there, `send` is
  refused with `no-model` and starts no thread. Before it knows, a new
  thread's first turn that finds no Model fails with that message, and the
  thread, which never began, is deleted with a `deleted` event whose
  `warning` is that message. The guidance names the instance in any sign-in
  or free hosted Models command. A harness without either option points
  to Lever Settings.
- `instance`: optional harness instance. On an idle thread this can
  [move a parent](#moving-a-parent) while its children work.
- `model`: optional Model ID to select for the thread before sending the turn.
- `switches`: optional [switches](#set-switch) to turn on or off with this
  message, such as `{"fast":true}`. Those left out keep the thread's choice,
  or a new thread's default. A new thread sent without the field at all
  starts with every switch off, so a client that cannot show a switch never
  starts one. Send `{}` to take the defaults. Only the person can send
  switches, and a read-only child takes none. One the Model does not offer
  gives `invalid-switch`, except to turn off one the thread already has or
  a default turns on.
- `effort`: optional effort for the thread from this turn on, one of the
  levels `efforts` gives for its Model. Lever refuses a first turn when
  it knows an explicit or project Model or effort is unavailable in
  the working folder. If the live session no longer offers an explicit
  or project effort, Lever marks the first turn failed and withholds the
  message. An unavailable effort from global defaults gives way to the
  harness default.
- `mode`: optional mode for the thread from this turn on (`ask-first`,
  `full-access`, or `plan`). A new thread without one starts in the starting
  mode. One that changes an existing thread's mode comes with a
  `thread-updated` event before the turn's `message`.
- `delegate`: optional delegation choice attached by the person from the
  composer (`{"kind":"exact","instance":"...","model":"...","effort":"...","access":"files-only"}`)
  or terminal client (`{"kind":"named","name":"..."}`). Lever resolves it
  against the same live [`delegate-targets`](#delegate-targets) list, access, folder limit and
  capacity checks before starting the turn, refusing unknown, disabled,
  stale or ambiguous targets with a clear reason. The parent thread's own
  harness, Model, effort and mode stay unchanged. The resolved target is
  persisted on the turn (and queued message) and shown identically on
  `message`, `queued` and `resume`. A selection keeps the `access` the person
  saw through the queue and the assignment. If the target can't give exactly
  that any more, Lever refuses the message and asks the person to pick again. An
  exact target without `access` is refused.
- The drawer also sends `{"kind":"saved","choice":{...}}` for a [role,
  team or returning teammate](#named-teams). The `choice` has one `members`
  entry per role in order. Each entry gives a `role`, a `target` with
  `instance`, `model` and `effort`, the exact `access`, the role's `source`
  and Git `blob` if personal, and `continue_child` only for a return.
  For a fresh member with `access: "parent"` the drawer copies `mode`
  from the target. This keeps the exact access shown even when a harness
  cannot match Auto. For a return, copy `mode` from the teammate when
  present and copy its `messages` flag to `choice`. If the selected mode
  changes, choose again before sending. A change after Send needs confirmation before
  the assignment can start. A team adds `team` and, for a personal team,
  `team_source` and `team_blob`. Copy the selected paths and blob IDs from the offers in
  `saved`. Lever rechecks those files and every member before accepting
  or starting a queued message. Saving an unrelated file leaves the
  selection and any pending approval intact.
  Choosing a target starts no task. Lever asks for confirmation if the
  parent changes an explicit choice, adds an assignment or substitutes a
  different saved definition when calling `delegate`. If the assignment
  fails, its result turn keeps the requested role and the choice to
  start fresh or return to a particular child. A failed team member can
  retry alone without repeating the team. When several assignments
  fail, each can retry separately, with or without roles. A retry uses
  the original choice once, even if another member reports while the
  retry is running. A refusal in a partial group leaves one chance to
  retry that assignment. If the card says an assignment won’t start,
  it keeps the placement the person chose. Retrying a system
  experiment starts a fresh system copy, even when a read-only sibling
  uses the same harness, Model and effort. The read-only limit outside
  that copy applies to the child’s session. Moving the retry into the
  project or switching an ordinary assignment to a system copy needs
  confirmation, as does any other replacement or extra assignment.

Reply:

```json
{"reply":"sent","thread":"t-01a2b3c4d5e6","turn":1}
```

`switches` has each [switch](#set-switch) a new thread starts with, on or off.
It is left out when there is none, or when the thread was already there.

A `sent` reply means Lever has saved the turn. If it cannot save the turn,
it sends no prompt and tries to remove the snapshots made for that
attempt. A queued message keeps its saved attachments for the next
attempt. If the harness fails to start, the same turn ends as `failed`.
A message to an attached child that is idle needs a place. Lever refuses it while
three others of its parent work, or while the [limit for the whole
branch](#passing-work-on) is reached. A child that already works has its place.
A first message in a project copy that names a `delegate` can come before
Lever has read that harness's Models there. Lever then reads them, which can
take up to 24 seconds, and answers after that.

A message sent while a turn of the person's works is taken into that turn
where the harness can steer one, as [the harness](#the-harness) says. The
reply comes once Lever has saved the message, whatever the harness does
next. It has Lever's ID for the message, the turn, and a `state`:

```json
{"reply":"queued","thread":"t-01a2b3c4d5e6","turn":1,"queued":"q-01a2b3c4d5e6","state":"steering"}
```

`steering` and `confirming` both mean that Lever has asked the harness to
take the message into the turn. The thread shows it, and `resume` has it
under the turn's `queued`. What became of it arrives as one event with the
same `queued` ID:

| Event | Meaning |
| --- | --- |
| `steered` | The harness took it into the turn |
| `queued`, `"state":"queued"` | The harness did not take it. It waits for a turn of its own |
| `queued`, `"state":"dropped"` | The person stopped the turn first |
| `queued`, `"state":"uncertain"` | The harness may have it. Lever won't send it again |

That event comes when the turn ends at the latest, so a client that waits
for it waits no longer than the turn. If Lever can't save what became of the
message, the event and `resume` say `uncertain`. `send_thread` is the exception. Its
one reply waits for the harness and names what happened, within the 180
seconds [it has](#sending-and-stopping-another-thread).

Codex confirms a steer by returning the ID of the turn Lever named.
Antigravity's CLI gives no separate receipt. Lever treats the earlier prompt's
`end_turn` after the new prompt has been written as a handoff. The same reply
can also mean the earlier prompt finished on its own. Claude Code says that it
`started` the message, when the step it works on has ended. If one of these
disconnects before confirmation or leaves delivery in doubt, or Lever restarts
before any harness has answered, the message is `uncertain`. It stays visible in
the thread. Lever never resends it. Check the thread before sending it again. A
Claude Code that exits without a word of the message never read it, so it waits
for a later turn.

A message waits behind the turn when the harness cannot steer or refuses
the message, a subagent is asking a question, or the harness has yet to
receive the turn's prompt. For Antigravity it also waits while a question,
permission request, worker lookup, write to the CLI or prompt handoff
is outstanding.
An unanswered steer to OpenCode waits when the harness exits. A message for a
thread with messages waiting waits behind them, whether or not a turn works. The
reply is `queued`, with Lever's ID for the message and the
turn it waits behind, and a `queued` event follows:

```json
{"reply":"queued","thread":"t-01a2b3c4d5e6","turn":1,"queued":"q-01a2b3c4d5e6","state":"queued"}
```

Messages that wait go one at a time, in the order sent, each as its own
turn, in the thread's mode, Model, and effort as they are when it goes. One goes when the turn before it ends
`done` or `failed`, unless [Retry goes first](#sending-a-message-again), and nothing of the thread works, asks, or waits on the
harness to say whether it took a message: one it had yet to answer keeps its
place ahead of those sent after it. Stopping a thread drops the messages waiting
on it and keeps them in the record as `dropped`. Stopping a goal drops only
its messages. When its turn ends as `stopped`, or when Stop removes a
failed turn's Retry offer, other messages can go in order, including
after a restart. A thread Stop or a pending Retry still holds the queue.
Lever drops a queued goal message if its harness instance or access mode
has changed. Check the goal and access before sending it again. A message
already on its way to Codex, Antigravity or Claude Code can still be `uncertain`
if Stop interrupts its confirmation. Lever never retries it. A message the
person sends lifts the hold a Stop put on the thread's waits, as
[the harness](#the-harness) says. What waits behind a turn that was interrupted, or stopped without
the person's Stop, waits for the person: their next message goes behind it,
and all go. Messages that wait are in the record, and outlast Lever. The
person takes one back with `unqueue`.

For a checked working folder, the queued message keeps the folder’s
fingerprint across restarts. If the folder goes missing or another
folder takes its place, the message stays queued. This check still
applies after a Models refresh or a switch to a harness that reads
Models at home. When the person retries a move, Lever checks the
first queued message against the same folder. Opening an unrelated
project leaves the queue alone. Each message keeps its own folder
check, including a retry queued behind another message. A message
queued before Lever could check the folder stays queued if the folder
becomes part of a project. Take it back with `unqueue`, check the
destination and send it again.

##### Sending a message again

A thread's current turn carries `"retry":{}` when it failed or was interrupted
and the person may send its message again. Only the person can, and Lever
never does it by itself. If a report ended while the message waited,
use the turn that carries the offer. The message keeps its place ahead
of queued follow-ups, including after a restart.

```json
{"op":"send","thread":"t-01a2b3c4d5e6","text":"","retry":{"turn":1}}
```

The reply is `sent` with a new turn. It holds the same message, attachments
and requested delegate, and keeps its origin, so a message another Agent wrote
stays that Agent's. It runs on the thread's harness, Model, effort and
mode as they are now. The earlier turn keeps its place in the record with what
it ran. Shares, desktop context and allowances for one use are not repeated.

If a wait started the turn, Retry sends the original note and event again.
It keeps `"origin":"wait"` and omits the `wait` field on the new message.
A one-time wait stays ended. A repeating wait keeps its next time, even if
the new turn fails.

`"retry":{"ask":"..."}` says that work may happen twice. Lever asks unless the
record shows that nothing ran. It asks after any act, subagent, assignment,
changed file, partial reply or later message the turn took, and after a request
the person answered. It also asks when the turn was cut off and when something
of it is missing from the record. `ask` is a question for the person that
names the first act it has. Without `"repeat":true`, Lever refuses the request
with `may-repeat` and the question as it then stands. That can be a new one,
such as while Lever
still compares the files of the turn.

`"retry":{"leaves_out_shares":true}` says that the message had Shares, which
the person must share again.

At the current harness's usage limit the person has two more ways to
send the message again. Either may need the same `repeat` confirmation.
Only one can go in a request. Neither applies to a message that names
a delegate or a thread that still depends on its parent. Use Retry to
check a named delegate's folder and access again. An attached child
or Side stays on its harness so the parent can track its work and access.
A read-only child still needs an ordinary retry to check its session
and access after you make it independent.

- **Continue at the reset time.** Include the exact future `resets_at` in
  `retry.at`. Lever replies `ok` and keeps a single clock wait with
  `retry_turn` set to the unanswered turn. It survives a restart, appears
  in `waits` and ends with `end-wait`. Stop holds it. You can cancel it
  and choose the reset again. Earlier waits stay on hold. Reports
  that Stop canceled stay canceled. Once the new retry starts, the
  Agent can set waits and receive reports from new assignments.
  A new message cancels the retry, even on hold. If another wait
  or a job in the session starts a newer turn first, that turn also
  cancels the retry.
  A retry keeps the chosen project goal and revision, including on
  requests to delegate. If you declined a request for that goal during
  the turn, Lever refuses to schedule the retry. The failure keeps
  its reset time. The offer gives the reason in `retry.reset_hold`
  as `declined`. Lever checks the goal again at the reset. A correction,
  a closed goal or a declined request holds the retry. The harness
  can ask for approval as usual. The turn starts automatically, so the
  Agent cannot ask to read another thread or suggest a project note.
  Lever checks the working folder's identity when you set the time and
  again at the reset, even outside a project. It also checks the original
  turn, harness, Model and access. If they still match, it takes the wait and
  starts the turn together. If the harness refuses again, only the
  person can choose another time. There is no schedule without a reset.

  ```json
  {"op":"send","thread":"t-01a2b3c4d5e6","retry":{"turn":1,"at":1893456000}}
  ```

- **Continue in another harness.** Choose a signed-in instance and a
  Model it offers for this working folder with the same access. Auto
  needs Auto on both the harness and the Model. Claude Code jobs in
  this thread must end before you move it. Ask about repeated work
  first, then explain that the destination uses its own plan. It resumes
  the same session when the two instances share it. Otherwise it gets a
  shortened history. After confirmation, send `retry.move_to`
  with the chosen `instance` and `model` and the source thread's `cwd` and
  `mode`. Lever checks the choices again and uses the usual
  [thread move](#moving-a-parent) to send the message once.

  ```json
  {"op":"send","thread":"t-01a2b3c4d5e6","retry":{"turn":1,"move_to":{"instance":"work","model":"reader","cwd":"/work/Book","mode":"auto"}}}
  ```

Lever checks the turn again as it begins the new one, so a second request, from
the same surface or another, is `refused`. It gets `working` while a turn, a
subagent or a moved command of the thread works. Also refused are a turn the person stopped, an
assignment's own turn, a turn the harness began, and one a fork copied.
[Recovery](#recover-tasks) is for assignments.

Messages that wait behind the turn keep their order. They wait for the person
after an interruption. They also wait after a turn that can be sent again and
failed as `unreachable`, `not-signed-in`, `usage-limit`, `rate-limited` or `harness-missing`,
since the next message would meet the same trouble. The message sent again goes
before them, and they follow as its turn and theirs end. The person can instead
send another message, which goes last and lets them all go, or take them back.

[Results of assignments](#what-a-report-holds) wait behind such a failed turn too, even when
no message does, and come after the messages. The drawer and the terminal say
that a result waits. The person can also drop it with [Stop group](#stop-group).
A [wait](#the-harness) that comes due follows the queued messages. When none are
queued it starts its turn at once, since the person set it to run without them.
Its turn is then the newest, so the failed one can no longer be sent again.

After any other failure the next message or result goes at once, and its turn
is then the newest. So does what waits behind a failed turn that has no
`retry`, such as an assignment's own.

A message that would change the thread's mode, Model, effort, or switches while it
works is refused with `working`: a turn runs in what it began with, and one
that waits goes in what the thread is at. So is one sent after the person
asked to stop the turn.

A subagent that still works does not hold a message back, and a turn the
harness began itself is taken over by it, as [the harness](#the-harness)
says. `working` is for a turn the person asked to stop, or a change Lever
asked of the session that the harness has yet to answer. `subagent-asks` is
for a subagent of the thread whose request waits for the person, when no
turn works: OpenCode
2.4.1 withdraws such a request when a new prompt comes, without answering it
for the subagent, which then waits on it for good. Answer it, or stop the
thread, first. A message taken while none asked, whose prompt waits on its
mode, effort, switches, or Model, holds its prompt in the same way if a subagent asks
meanwhile, and sends it once the request ends. If the harness goes on by
itself while such a prompt waits and a subagent's request does, as when
another subagent reports, the turn ends `failed`, unsent, with a message that
says to send it again, and what the harness says is a turn of its own. If the
harness had already begun answering in that turn, the message took that
answer over: the turn keeps it, and its prompt goes once the request ends.

Errors include `no-harness`, `no-model`, `no-thread`, `working`, `refused`, `may-repeat`, `subagent-asks`,
`project-error`, `invalid-model`, `invalid-mode`, `invalid-effort`,
`invalid-switch`, `invalid-request`, and `storage-error` when Lever's database does not take the turn, or has yet to
take how the thread's last turn ended.

#### `resolve-draft`

Only the drawer can use this lookup. It asks about the key saved
before the attempt, even if Lever or the drawer restarted. The terminal
can repeat a [conversation send](#send) with its original key.

```json
{"op":"resolve-draft","key":"0123456789abcdef0123456789abcdef"}
```

Lever returns the same key and the result of the attempt.

```json
{"reply":"draft-resolved","key":"0123456789abcdef0123456789abcdef","thread":"t-01a2b3c4d5e6"}
```

The thread ID means Lever saved the message. A `null` thread on its own
means the attempt did not commit or the queued message was withdrawn.
Keep the draft for review. When Lever
accepted the message and the project conversation was then deleted or
moved, it returns a `null` thread and `"retired":true`. Clear the accepted
message, keep later edits and leave the old thread closed. The lookup
never checks [another database](#which-databases-lever-opens). Every
answer closes the key against late delivery, including a pending folder
check. A storage error leaves
the outcome unknown. Retry the lookup before allowing a fresh send.
The lookup starts no harness, sends no prompt and grants no access.

#### `unqueue`

Takes back a message that waits behind a turn, before it goes. Either socket
may take one back.

Request:

```json
{"op":"unqueue","thread":"t-01a2b3c4d5e6","queued":"q-01a2b3c4d5e6"}
```

Reply:

```json
{"reply":"ok"}
```

A `queued` event with `"state":"removed"` follows. Errors: `no-thread`,
`no-queued` (no such message, or it no longer waits), `invalid-request`,
`storage-error`.

#### `inspect-activity`

`crowbar-agent activity` shows the person's work on this machine. The
drawer and terminal can request a fresh snapshot without opening a thread
or starting a Model.

```json
{"op":"inspect-activity","request":1,"query":{"action":"read"}}
```

```json
{"reply":"activity-report","request":1,"report":{"view":"machine","threads":[]}}
```

Each unarchived thread has one row. It names the project, attached parent,
live subagents and pending decisions. An assignment waiting to start
shows its agreed deadline under its parent, including how overdue it is.
Elapsed turn time starts only when the assignment starts. Processes
appear under their owning thread, including the harness and its MCP
servers. CPU time is cumulative for the life of that process. Resident
memory includes shared pages. Neither the process list nor any argument
to a command grants control over a PID.

A thread’s `usage` holds the last report from its current harness session.
Codex gives the session token total. ACP can supply a cumulative session
cost with its currency or credits and a token count with a prompt result.
Claude Code’s result includes input, output and cache tokens and can give
a model-based estimate of the total cost in USD. Activity shows the latest
`total_cost_usd` from that harness as an estimated total. It can cover more
than one turn. A missing price stays unknown. A
reported zero stays zero. Context occupancy and compaction thresholds
say nothing about cost. The latest report replaces the previous one.
Starting another turn clears the previous result’s tokens and estimate.
Session totals can span projects. Lever never adds them to a project’s
bill or treats an estimate as a charge.

The `projects` list reports CPU time for the life of each project control
group and its current memory use. The CPU quota is shared across all
threads in the project. At 150%, together they may use one and a half
cores. The memory maximum is shared too. At that limit the kernel can
reclaim memory or end processes in the project. Saving limits affects
running work. Activity reports whether the kernel applied each limit
and whether the project has hit it since Lever confirmed that limit.
For memory, only events at the project’s own limit count. A missing
controller, unavailable reading or unconfirmed placement
can leave usage or enforcement unknown. Per-process memory figures can
overlap. Lever uses the kernel's project totals.

A running process stays with its original project when the thread moves
or leaves the project. Activity names that project beside the process.
Helpers for the running turn stay in that group. When Lever stops the
old harness to change projects, it gives the remaining processes up to
one second to exit. If the group still has work, the new turn fails.
Activity keeps the earlier work available for Stop. Wait for it to
finish or stop it before trying again. Without control groups,
Lever can keep the harness. Processes still running at the move retain
their earlier project. A command can keep starting work in that project
while the harness or its terminal helper starts commands in the new one.
If a parent exits before Lever can establish which project started a
process, Activity shows “Project unknown”. The process has
`project_unknown: true` and no project ID. A process known to have
started outside a project shows “No project”. Both projects show
unknown enforcement while they share the session. If the project changes
during a turn, a project action needs the next turn in the new group.
A project action started outside any thread appears with the project.
Copy setup lists the reserved thread, the caller when there is one, and
the processes in that group before the new thread receives a message.
Stopping the caller cancels setup and keeps the copy. Threads without
a project keep their own processes and have no project allowance.

Use `crowbar-agent activity --stop THREAD` to review the thread and the
attached work Stop will reach. It lists the affected turns, subagents,
requests, queued messages, assignments and waits. While Lever checks
folders, a pending message, Side request, assignment or recovery
appears with its thread. A replacement request needs a fresh review.
The preview also names any background compaction due after a turn.
Stop prevents late usage reports from starting a new compaction in
the attached work.

The preview names the project actions that Stop will cancel, including
checks linked to a goal in the thread. While Lever checks the folders
or waits for approval, each pending action has its own ID. A running
script shows its run ID. When an action starts or restarts, review
Stop again.

Stop counts surviving background processes separately from commands
started by the current turn. If the kernel confirms that a recovered
group has work but Lever cannot read all its members, the preview
shows the count as unknown. The preview covers the surviving group
even as its workers come and go. A finished thread can still have a
process in its session, even before that process opens a socket.
Stop lists the thread and ends those processes. A new process in an
idle attached thread calls for a new review. If the harness exits
first, Stop still reaches its surviving process group. Lever keeps
the group available for another attempt when it cannot finish
checking the processes.

If Stop withdraws a message sent to another thread, the preview
identifies the queued message or the receiving turn it will stop before
the prompt goes out. An inactive archived child stays out of the list.
Run the printed command with `--confirm PREVIEW` to stop that work.
Lever checks the scope again and refuses an outdated preview. A
promoted thread stays independent.

An attached [paired assignment](fleet-tasks.md) appears under the local
parent, with its task ID, destination name and public machine ID.
The destination owns the child and its processes. Stop cancels an
unsent assignment here. After contact it requests Stop on the other
machine. Sending an assignment after the preview requires a new review.
An open handoff carries the request automatically. Otherwise use
`fleet sync` for the task. Activity shows a pending Stop until the
destination confirms or the person closes the local wait. Closing that
wait leaves the outcome unknown.

A new message can start work again. It cannot recover dropped messages
or undo actions already taken.

#### `decisions`

Run `crowbar-agent decisions` or send this request on the person or
surface socket.

```json
{"op":"decisions","version":1}
```

The reply groups decisions by project and goal.

```json
{"reply":"decisions","version":1,"decisions":[{"link":{"thread":"t-01a2b3c4d5e6","turn":3,"target":{"kind":"request","id":"r-01a2b3c4d5e6"}},"origin":"delegate","reason":"command","project":"p-book","project_name":"Book","goal":{"thread":"t-abcdef123456","goal":"g-01a2b3c4d5e6","revision":2,"text":"Check references"}}]}
```

Each entry names the thread and turn where the decision belongs.
`origin` distinguishes a thread, delegate, Side or subagent. The clients
use `reason` and the target kind to explain the choice and what it
allows. Command text, request titles, private fields, window labels,
answers, assignment briefs and results stay out of this reply. A
project ID can remain when its name and goal are unavailable. A goal
appears only with a current link to that work. A thread can need a
decision without belonging to any goal or project.

The target identifies one choice. A `request` or `share` names the
request `id` to visit with [`open-request`](#open-request). A
`desktop-ask` names an ask that only Fulcrum can show and accept.
A `start` names a `group`, `task` and the [`need`](#tasks) that prevents
it from starting. A `recovery` or `review` names a `group` and its
recovery `revision`. A group with interrupted or unstarted work needs
recovery. A group with only results left is ready for review. Each
group appears once even when it holds several results.

This read starts no harness, answers nothing and adds no subscription.
The drawer follows changes through [`list`](#list). Threads and tools
cannot request the person's decision list.

#### `open-decision`

On the surface socket, send the entire `start`, `recovery` or `review`
link the person chose. For example,

```json
{"op":"open-decision","version":1,"link":{"thread":"t-01a2b3c4d5e6","turn":3,"target":{"kind":"review","group":"group-1","revision":4}}}
```

Lever checks the thread, turn, group, kind and current revision or
task and need. The `decision-source` reply echoes the link. On a match,
the connection subscribes to the owner and `source` holds its record
with the selected group, even on an earlier turn. If the decision has
gone or changed, the reply omits `source` and adds no subscription.

```json
{"reply":"decision-source","link":{"thread":"t-01a2b3c4d5e6","turn":3,"target":{"kind":"review","group":"group-1","revision":4}}}
```

Opening the group neither resumes work nor delivers results. The
person still decides in the owning thread.

#### `open-request`

On the surface socket, send the whole link the person chose in a list,
as in `{"op":"open-request","link":{"thread":"t-01a2b3c4d5e6","turn":3,"request":"r-01a2b3c4d5e6"}}`.
A Share card also has `"share":true` in the link.

Lever checks the owning thread, turn, request ID and kind together. The
`request-source` reply echoes the link. While that request still waits,
`source` holds the same record as [`resume`](#resume) and the connection
subscribes to the thread. Checking a link starts no harness. A link that
no longer matches has no `source` and adds no subscription. For example,
`{"reply":"request-source","link":{"thread":"t-01a2b3c4d5e6","turn":3,"request":"r-01a2b3c4d5e6"}}`.

Keep the current selection until the reply arrives. Open the source
only if the person still wants that link and it still waits in both
the watched list and the record.

#### `search-history` and `open-history`

The surface and person sockets accept `search-history`. Only the drawer's
surface socket accepts `open-history`. Lever refuses both from a thread. The
[Agent's history tools](#who-can-read-a-thread) keep their own scope.
Ctrl+K matches names and folders in the drawer. Lever searches the
person's saved messages, follow-ups and replies, including
completed work and Side threads. It skips archived threads, incomplete
imports and the hidden instructions for waits, harness events and task
results. Their visible replies remain searchable.

```json
{"op":"search-history","request":7,"text":"ask first","project":"p-books"}
```

Omit `project` for all local work. Use up to 512 UTF-8 bytes of literal
text. Search folds Unicode case in the query and in each message.
For example, `STRASSE` finds `Straße`. Search leaves accents as written,
so a single `é` and an `e` followed by a combining accent stay distinct.
Excerpts and byte offsets use the original text. The newest search
supersedes earlier searches on the same connection. Empty text cancels a scan and gets
an empty page. A refused query leaves the accepted search in place.

Lever keeps reading the connection during a scan. Status, answers and
Stop can go through before the search finishes. A `history-results`
reply can therefore follow replies to later requests. Use a new request
number for each search and ignore results for older numbers. Only the
current search needs an answer. An ordinary request waiting on its
reply still holds subsequent requests. A completed search waits for
that reply and for room in the output buffer. Lever then rechecks
each match before queuing the page. If every match has gone away,
the same scan continues until it finds one or reaches the end.
A peer that closes only its sending side still gets the last search result.

The `history-results` reply echoes `request`. Its `page.matches` holds
up to 32 excerpts and links. For another page, send the same text and
project with a new request number and copy `page.next` into `cursor`.
A null page means search is unavailable. This includes a read error
while Lever rechecks a match. An empty list of matches with no next
page means the search reached the end.

```json
{"reply":"history-results","request":7,"page":{"matches":[{"link":{"thread":"t-01a2b3c4d5e6","project":"p-books","point":{"turn":1,"message":"message"},"position":{"offset":0,"text":"Ask first"}},"excerpt":"Ask first"}],"next":null}}
```

Send the whole link. The `position` holds the zero-based UTF-8 byte
offset and matching words as stored, before the drawer renders Markdown.
For a thread title, omit both `point` and `position`.

```json
{"op":"open-history","request":8,"link":{"thread":"t-01a2b3c4d5e6","project":"p-books","point":{"turn":1,"message":"message"},"position":{"offset":0,"text":"Ask first"}}}
```

Lever scans a read-only SQLite snapshot outside the service loop.
It checks the thread's current project, archive status and matching
bytes before sending an excerpt and again before opening a link.
If every match on a page disappears, the scan continues from its cursor
before replying.
The `history-source` reply echoes `request`. When the link is current,
`source` contains the saved [thread record](#resume) and Lever subscribes
the connection. For a matching message, `passage` contains its text
around the match, the starting byte `offset` of that text and the full
message size in `bytes`. It holds at most 192 bytes before and 512 bytes
after the matching words, ending on character boundaries.

The drawer reads [earlier turns](#read-turns) and brings the matching
line into view. If the words fall beyond a cut or Markdown hides them,
the drawer shows the passage within that turn. Neither operation loads
a session from a harness.

For a thread discovered in a harness, the saved record may have
`"needs_history":true`. Lever has yet to read the session or has
noticed an update since the last read. When you open a title, the
drawer offers **Load history**. Choosing it sends [`resume`](#resume)
for that thread. Opening an excerpt or going back to the results
uses only the saved messages.

A stale link adds no subscription and returns a null `source`.

```json
{"reply":"history-source","request":8,"source":null}
```

#### `resume`

For a project conversation include the project ID in `conversation` along
with the thread ID. Lever checks that the project is visible, the thread
is available and the binding still matches. It reads only the saved
record and starts no harness. A stale binding returns `no-thread` without
history. Reopen the project to see its current destination.

Reads a thread's record, newest turns first, and subscribes this
connection to future events for that thread. If a discovered session
needs history, Lever asks its harness for the messages first. This can
start the harness. If the harness is turned off, Lever returns the
saved record with `"needs_history":true` so the person can try again.
The reply holds the thread and the newest part of its record, the
newest 64 turns or as many as fit in 1 MiB, and at least one. It reaches back to
the oldest turn that can still change (one that works, has a subagent that
works, has a command in the background, or holds a request, a Share card, or a
message that waits, or the current turn while an act of it is still open), however long that makes it.
It also includes the turn that offers Retry. Read every turn in the
reply, including reports after a working turn. While two turns work,
follow the higher number first. When either ends, keep following the
other. Reply and step events name the turn they belong to.
If a message continues after a higher-numbered report, `current_turn`
names that message even after it ends. Its outcome applies to the thread.
Lever omits `current_turn` when the highest turn number is current.
Every turn older than the reply holds has ended. A harness can still finish
an act it left open in an older turn, and an `act` event then says so. A turn
goes whole into a part, so a part can be longer than 1 MiB, and one that can
still change is never cut.
When older turns are left, the reply carries `"more":true`, and
[`read-turns`](#read-turns) reads them. A refusal carries the thread's ID in
`"request"`.

In a turn that cannot change, each text longer than 64 KiB is cut to its first
64 KiB, on a character's boundary: the person's message, the answer, an act's
detail, and a subagent's message or act's detail. The turn names each one in
`"cut":[...]`, with its `text` (`message`, `answer`, `act`, `subagent-message`,
or `subagent-act`), the `act`, `subagent`, and `index` (of the subagent's
message) that name it, and how many `bytes` it is whole.
[`read-text`](#read-text) reads it whole.

Request:

```json
{"op":"resume","thread":"t-01a2b3c4d5e6"}
```

Reply:

```json
{"reply":"resumed","thread":"t-01a2b3c4d5e6","title":"List the files","cwd":"/home/crowbar","instance":"opencode","session_instance":"opencode","harness_name":"OpenCode","started":1764000000,"updated":1764000005,"working":false,"mode":"ask-first","turns":[{"turn":1,"message":"List the files","answer":"Here are the files.","state":"done","started":1764000000,"ended":1764000005,"mode":"ask-first","acts":[{"act":"act-01a2b3c4d5e6","kind":"command","title":"Run ls","state":"done","detail":"Cargo.toml","at":0}],"requests":[{"request":"r-01a2b3c4d5e6","act":"act-01a2b3c4d5e6","kind":"command","title":"Run ls","detail":"ls","answers":[{"answer":"once","name":"Allow once"},{"answer":"always","name":"Always allow"},{"answer":"no","name":"Reject"}],"state":"answered","answer":"once"}],"notes":[{"note":"note-01a2b3c4d5e6","text":"Cache warm"}],"subagents":[{"subagent":"sub-01a2b3c4d5e6","title":"Inspect files","state":"done","started":1764000001,"ended":1764000004,"messages":[{"role":"prompt","text":"Check the repository layout","order":0},{"role":"answer","text":"Found Cargo.toml","order":2}],"acts":[{"act":"act-02b3c4d5e6f7","kind":"read","title":"Cargo.toml","state":"done","at":0,"order":1}]}]}],"seq":41}
```

When a turn ended with `"state":"failed"`, the turn object also carries
`"error":"..."`. A turn with a [known cause](#the-harness) carries
`"failure":{...}`, and the current turn carries `"retry":{...}` when its message
[can be sent again](#sending-a-message-again). When a thread has a saved Model,
the reply also carries `"model":"..."`, and when it has an effort,
`"effort":"..."`. `"switches":{...}` has each switch the person chose or the
harness reported on, and is omitted when there is none. When a thread has run at least one turn, `"session_instance"`
names the instance owning its current harness session; while a move to another
instance is pending, `"pending_move":{...}` describes the planned move, and
once moves have been committed or failed, `"moves":[...]` lists each move
record ordered by `turn`. Each turn carries when it began (`"started"`) and, once it
has ended, when (`"ended"`), in seconds. The reply carries the thread's
`"mode"`, and each turn the mode it began in (`"mode"`, absent for turns
read from a harness's own history), its requests (`"requests":[...]`, each as the
[`request` event](#events) has it, without `event`, `thread`, and `turn`), and
its subagents (`"subagents":[...]`, each with Lever's `subagent` ID, `title`,
`state`, `started`, optional `ended`, `error`, `at`, and `order`, `messages`
with `role` and `text`, and `acts`), its reasoning traces (`"thoughts":[...]`,
each with Lever's `thought` ID, `text`, `at`, and `order`,
omitted when empty and cut/paged like answers via `read-text`), and its context
compactions (`"compactions":[...]`, each with Lever's `compaction` ID, `state`,
`started`, optional `ended`, `at`, and `order`, omitted when
empty). A turn the harness took messages into while it worked carries them in
the order it took them (`"steered":[...]`, each with its `text`, `at` for how
many bytes of the turn's `answer` had come when the harness took it,
`created_at` in Unix seconds, and `order` sharing the thread-wide
chronological sequence with `acts`, `thoughts`, `compactions`, `subagents`, and
`tasks`; an act of the turn carries the same `at` and `order` for where it
began), and the messages that wait behind it or for its harness, that a Stop
dropped, or whose delivery is uncertain (`"queued":[...]`, each with Lever's
`queued` ID, its `text`, and a `state`
of `queued`, `steering`, `confirming`, `dropped`, or `uncertain`).
A turn begun for private input carries `"origin":"private-input"` and a
message naming the turn that asked for it.
A turn the harness began itself carries `"origin":"harness"`. Its `message`
is `Claude Code started a scheduled turn` for a scheduled job, `/compact`
for an idle compaction and empty for a background report.
A thread's `"working"` is `true`
while any of its turns or subagents still works, a background command runs
or a server listens.

Errors: `no-thread`, `invalid-request`.

#### `read-turns`

Reads the part of a thread's record that ends before turn `before`: the
newest of the older turns whose JSON fits in 1 MiB, and at least one, with
their long texts cut as `resume` cuts them. `"more":true` says turns older
than its first are left. It subscribes to nothing.

Request:

```json
{"op":"read-turns","thread":"t-01a2b3c4d5e6","before":41}
```

Reply:

```json
{"reply":"turns","thread":"t-01a2b3c4d5e6","turns":[{"turn":40,"message":"Run the tests","answer":"They pass.","state":"done","started":1764000000,"ended":1764000005,"mode":"ask-first","acts":[],"requests":[],"notes":[],"subagents":[]}],"seq":44}
```

Each turn is as `resume` gives it. Errors: `no-thread`, `invalid-request`,
`storage-error`.

#### `read-changes`

Lever compares files in a thread's project before sending a prompt and
when its turn ends, even on Stop or failure. The comparison includes edits
by anyone during that time. A file restored to its original contents drops
out. Existing staged and unstaged edits form part of the starting contents.
Lever reads the working files without changing them or the Git index.

A `turn-changes` event carries `thread`, `turn` and a summary such as
`"changes":{"files":2,"incomplete":false}`. The same summary travels with
the turn in `resume` and `read-turns`. `with_others` counts the files that a
[related thread](#overlapping-edits) may have changed instead. A complete
comparison with zero files found no content differences. A change in
permissions or an empty folder can still invalidate a project check
and send a `files-edited` notice. With `incomplete` set, zero means
unavailable and a positive count means a partial comparison. Turns
without a comparison, including imported turns and turns of a thread the person
started in a managed copy, omit the summary.

Ask for the saved list by thread and turn. Neither this request nor
opening a diff reads the working files or starts a harness.

```json
{"op":"read-changes","thread":"t-01a2b3c4d5e6","turn":40}
```

```json
{"reply":"changes","thread":"t-01a2b3c4d5e6","turn":40,"files":[{"path":"chapter.txt","kind":"modified","detail":"text"},{"path":"map.png","kind":"added","detail":"binary"}]}
```

To read one text diff, supply its zero-based position in that list.
The reply echoes `file` and has a `diff` string in place of `files`.

```json
{"op":"read-changes","thread":"t-01a2b3c4d5e6","turn":40,"file":0}
```

A file's `kind` is `added`, `modified` or `deleted`. Its `detail` is
`text`, `binary` or `unavailable`. Only `text` has a diff. An unavailable
list or diff leaves the corresponding field out. Only the person can read
these records, while the thread is in its original project and outside
the archive. Deleting the turn removes its comparison.

At both ends of the turn Lever resolves the working folder, including
any alias, and checks the registered project folder's path and identity.
If a project registration triggers a fresh check of an automatic match,
Lever confirms the same project still owns the thread before saving the
comparison. A match that needs a choice leaves the result unavailable.

Lever skips links, Git metadata, generated files and sensitive names
such as `.env` and `*.key`. The comparison also skips Claude Code's temporary
`claude-<uid>/fswatch-probe-<12 lowercase hex digits>/probe` file for the current
account when each snapshot finds it missing, empty or holding just `0` or `1`.
Changes to or from other content and edits to neighboring files still count.
Lever recognizes its own state folder and
other nested projects by both path and directory identity, so renaming
one keeps it out of the comparison.
The comparison allows up to 32 project folders and 256 excluded folders,
including Lever's state. To recognize another project's folder moved
into the project, Lever checks the identities of up to 4,096 registered
folders across all projects. Beyond these limits the comparison is
unavailable.

Lever reads `.gitignore` in and below each registered folder. When that
folder is the root of a Git working tree, it also reads `info/exclude`.
Ignore rules above the registered folder have no effect. A tracked file
still counts when its path is in that folder’s Git index, even when a local
rule ignores it. Other files below an ignored folder stay out of the scan.

Up to six turns can hold snapshots or compare files at once. Lever
reports changes as unavailable for a turn that starts while all six
slots are taken. Each scan has half a second to visit up to 16,384
entries and read up to 96 MiB. A turn can keep up to 128 changed
paths and 256 KiB of diffs, up to 64 KiB per file. A cut diff ends with
“Diff truncated”. The diffs stay with the turn. The files themselves are
kept apart, as a [recovery point](#preview-recovery-point-and-restore-recovery-point).

In a diff, Lever puts `[PNG image omitted]` or `[JPEG image omitted]` in place
of a picture that a file holds as base64, and sets `incomplete`. Every line of
the diff stays, and so does the text before and after the picture. Base64
characters directly after a picture that has no `=` padding count as part of it.
A picture wrapped over several lines gets the placeholder on each of them. Lever
takes a line as more of the picture only when it comes next in the old or the
new version of the file, is base64 up to its end or a closing quote, bracket or
tag, and is at least as long as the picture's lines before it. A shorter last
line therefore stays as written, because it looks the same as an ordinary short
line. A first line shorter than the placeholder stays too.

#### `preview-recovery-point` and `restore-recovery-point`

Before a turn's prompt is sent, Lever keeps what the thread's project folders
or its copy held then. When the turn ends, it adds what the turn left. The
person can use this recovery point to put the turn's files back, also after a
restart. It covers what a [comparison](#read-changes) looks at, with the same
limits, for every thread in a project. That includes a thread the person
started in a managed copy. From a [terminal](client/README.md) it is
`crowbar-agent files-before THREAD TURN`.
To try earlier work in a [separate copy](#create-project-copy-project-copies-cancel-project-copy),
use `crowbar-agent launch PROJECT --copy before=THREAD:TURN`. The original
and the turn's recovery point stay as they were.

The drawer offers **Preview undo** under **Changes**. Both clients name
the same selection in the preview and the restore. Leave out `scope` to
review the whole turn, as in the example below.

| Selection | `thread` | `turn` | `scope` |
| --- | --- | --- | --- |
| A file | Thread that worked | Required | `{"kind":"change","path":"chapter.txt"}` |
| One text edit | Thread that worked | Required | `{"kind":"change","path":"chapter.txt","line":5}` |
| A turn | Thread that worked | Required | Omit |
| A task | Parent that assigned it | Omit | `{"kind":"task","task":"task-a"}` |
| A group | Parent that assigned it | Omit | `{"kind":"group","group":"group-b"}` |
| A thread | Thread that worked | Omit | `{"kind":"thread"}` |

Use the path in the turn's preview. For text up to 512 KiB on each
side, the file preview gives `lines` when there are separate edits.
Each number is the first line of a change in the saved result, counted
from 1. Adjacent lines form one edit. A deletion starts at the place to
put the text back. Lever lists up to 64 starting lines.

A task includes its assigned turn and continuations. A new assignment to
the same child stays separate. A group collects its child assignments.
A thread covers its own retained turns. Each preview names the actual
`folders`, including any separate copies. Putting a copy back leaves the
destination of an earlier [integration](#integrate-copies) alone. Use that
integration's receipt to recover the destination.

The preview processes each file once. It uses the turns that reported
the file. A concurrent turn that merely observed a change cannot claim
it. Lever combines the reported changes in turn order. It compares each
intervening edit with all the work up to that point. Separate edits stay.
If the person chose a middle version between turns or after the last
one, the preview leaves that choice alone. If any selected edit in the
file cannot be separated, the whole file stays. An assignment whose recovery
point began after the first comparison counts as later even in the same
second. Without that ordering, overlapping reports remain uncertain.

`turns` counts the points reviewed. Missing history sets `incomplete`.
A group or thread can still be reviewed when a child is gone or a copy
is missing or has been replaced. Only work in folders Lever can still
verify goes into the preview. If none remain, Lever refuses the request.

To cancel, leave the preview without sending a restore.

```json
{"op":"preview-recovery-point","thread":"t-01a2b3c4d5e6","turn":40}
```

```json
{"reply":"recovery-preview","thread":"t-01a2b3c4d5e6","turn":40,"turns":1,"at":1764000000,"folders":["/home/ada/Book"],"base":"/home/ada/Book","digest":"5f0c2a9be1d44c07a3b1f2e6d8c97a10","files":[{"path":"chapter.txt","kind":"modified","outcome":"restores"},{"path":"notes.txt","kind":"modified","outcome":"keeps-later-edits","threads":["t-0f9e8d7c6b5a"]},{"path":"map.png","kind":"added","outcome":"conflict","conflict":"unattributed"}],"not_covered":["drafts"],"not_covered_count":1,"other_acts":2,"effects":[{"thread":"t-01a2b3c4d5e6","turn":40,"title":"Run the checks"},{"thread":"t-01a2b3c4d5e6","turn":40,"title":"Send the proof"}]}
```

`outcome` says what a restore does with a file:

| Outcome | Meaning |
| --- | --- |
| `restores` | It goes back to how it was before the turn. A file the turn added is removed. |
| `keeps-later-edits` | The turn's lines go back and later edits to other lines stay. |
| `unchanged` | There is no remaining change to undo. |
| `conflict` | It stays as it is, for the reason in `conflict`. |

| Conflict | Meaning | Can include in a whole-turn restore |
| --- | --- | --- |
| `unattributed` | The turn's harness didn't say it changed the file. A command, the person or another program did. | Yes |
| `shared` | Another thread reported an edit to it during the turn. | Yes |
| `interrupted` | Lever stopped before the turn ended, so it can't tell the turn's edits from later ones. | Yes |
| `changed-since` | Someone changed the same or a neighboring line since, or a file without lines. | No |
| `not-kept` | Its earlier contents were not kept. | No |
| `unavailable` | The file is ignored now, is a link, belongs to another project, can’t be read or would get a different group in this folder. Other files can still go back. | No |

`threads` names other threads that reported an edit to the file during the
turn or since. When the edits separate cleanly, a thread whose work on
that file goes back with the group is left out of this list.
An edit counts for the file that the reported path led to at the
time, through any link. When the path is a link itself, the harness can have
moved the link and left its file alone, so the file is `unattributed` if nothing
else says the turn changed it. When one batch reports a folder link
and a path through it, the path cannot prove ownership at the new target.
A person's edit made while the harness edits the same file in the same
turn can be indistinguishable from the harness's work. `incomplete` says that some files
were not looked at. `not_covered` names up to 64 paths that recovery leaves
out, such as ignored files, and `not_covered_count` counts them all. It doesn't
name generated and sensitive files. `other_acts` counts the commands and other
tools recorded for the selection. `effects` names up to eight by thread,
turn and short title. For a task or group, each effect also names the
responsible `task`, including when the child continued in a later turn.
Sending a message, publishing or changing an outside
service cannot be undone by restoring files. The preview lists up to 1,000
files with those that can go back first. `more` counts the rest. Only files
shown can go back. After a restore, review again for the next ones.

To restore, send the `digest` of the preview the person saw. It covers
the selection, the effects, the earlier restores and every candidate,
including files beyond the first 1,000. Only a whole-turn restore accepts
`include` for the specific uncertain files the person chose.

```json
{"op":"restore-recovery-point","thread":"t-01a2b3c4d5e6","turn":40,"digest":"5f0c2a9be1d44c07a3b1f2e6d8c97a10","include":["map.png"]}
```

```json
{"reply":"recovered-files","thread":"t-01a2b3c4d5e6","turn":40,"restore":"9c1d5e7f3a2b4c6d8e0f1a2b","restored":["chapter.txt","notes.txt","map.png"]}
```

If anything in the preview has changed, Lever changes nothing and answers with
a new `recovery-preview` that has `"stale":true`. It writes every file beside
its place first, so a full disk changes nothing either, then swaps them in one
at a time. A file that someone changes at that very moment is put straight back
and named in `left`. If it changes twice, the newest version is in its place
and `left` also names the hidden file beside it that has the other.

Even when the selected turns leave the original text, undo can put back
permissions the person chose between turns. Permissions changed after
the last turn stay. After an unfinished turn Lever can't tell who changed
them, so a file keeps the ones it has now.

To take a restore back, keep the same selection and give its ID as
`restore` in both requests.
A preview lists up to 32 earlier restores for that selection as `restores`,
omitting the one being reviewed. Lever allows five seconds for a preview
and two minutes to put files back. If a client loses the reply, review
the selection again to check what went back.
If a restore stopped partway, the next preview removes only verified
temporary files, keeps what was already put back and marks it `interrupted`.
Only files that Lever can confirm it put back count toward the receipt.
The same selection can still find a retained receipt after all its turns
leave the most recent 32. If a copy has gone or been replaced, review the
group undo again. You can take it back in the remaining verified folders.

Where the filesystem permits it, Lever writes an unnamed file and
records its identity before giving it a name. After a restart Lever
verifies the project folder and filesystem again. It matches files by
inode, creation time where available and group, so a new device number
after a remount does not hide a completed swap. Lever keeps a file it
cannot identify, even an empty one, and reports its path in
`not_covered`. A late edit to a displaced file is kept there too.
If the turn that changed a copy has expired, the undo receipt still
identifies the folder. Lever verifies it before listing the saved edit.

Restoring is refused with `working` while the thread works. Only the person
can use these requests, for a thread in its original project and outside the
archive.

Lever keeps the files in `recovery.db` in its state folder, readable by this
account alone. It keeps up to 32 turn points per project and drops the
oldest turns first when their contents exceed 1 GiB. It keeps the newest
point and every source turn an unfinished restore needs. Lever declines
a starting snapshot that would leave less than 512 MiB free. Deleting a thread
deletes its turn points. The paths it reported editing stay, without its
name, so that a file it and another
turn both changed is still `shared`. They go when no turn with a recovery point
is left from before those edits. A restored file gets a new inode, so
extended attributes and access lists don't come back. A folder that has to be
made again gets only the permissions shared by the turns whose edits
to its files are being undone. A folder is private when Lever doesn't
know the permissions or stopped before the restore was done. A folder
that the turn made stays, empty.

The database also holds the starting snapshots of managed copies and
the [results of bringing changes back](#integrate-copies). These are
separate from the turn limits. Lever keeps a starting snapshot while
its copy is present. It keeps the backups for each application that can
still be recovered, even after deleting the thread or removing the copy.
Those backups have no automatic expiry and can take more than 1 GiB.
After recovery Lever releases the backups, keeping contents that other
points still need. Each project keeps its 32 newest receipts for recovered
applications and attempts that changed no files. When a receipt expires,
Lever removes its link from goal status.

#### `read-text`

Reads a slice of one text of a turn, whole as the record holds it, from
`offset` bytes in: as much as fits in 1 MiB of JSON string, escapes counted,
ending on a character's boundary. `text`, `act`, `thought`,
`subagent`, and `index` name the text as a `cut` entry does. The reply
carries the same, the `offset`, the `bytes` the text is whole, and the
`slice`. A client reads on from `offset` plus the slice's length until it has
`bytes`.

Request:

```json
{"op":"read-text","thread":"t-01a2b3c4d5e6","turn":40,"text":"answer","offset":0}
```

Reply:

```json
{"reply":"text","thread":"t-01a2b3c4d5e6","turn":40,"text":"answer","offset":0,"bytes":10,"slice":"They pass."}
```

Errors: `no-thread`, `invalid-request` (no such turn or text, or an `offset`
past the text's end or within a character), `storage-error`.

#### `withdraw-task`

Choose **Stop** beside a waiting task in the drawer or run
`crowbar-agent withdraw-task THREAD TASK` with the parent thread and task
ID from [tasks](#tasks). Both the surface and person sockets take
`{"op":"withdraw-task","thread":"t-01a2b3c4d5e6","task":"task-b"}`.
Lever replies `ok` when it stops the waiting task, including on a retry.
The other tasks keep going unless they needed its result. A different
parent or a task that already started gives `refused`. The parent's
`cancel_task` tool can also stop a waiting task.

#### `pause-group` and `resume-group`

Choose **Pause group** on the parent turn in the drawer. In the terminal,
use the parent thread and the group ID from [tasks](#tasks).

```sh
crowbar-agent pause-group THREAD GROUP
crowbar-agent tasks THREAD
crowbar-agent resume-group THREAD GROUP
```

The surface and person sockets take the same requests. The Agent cannot
pause or resume a group on the person's behalf. For work received from a
paired machine, use **Stop group** here or pause it on the machine that
gave the work.

```json
{"op":"pause-group","thread":"t-01a2b3c4d5e6","group":"group-a"}
```

```json
{"op":"resume-group","thread":"t-01a2b3c4d5e6","group":"group-a"}
```

An `ok` reply to Pause means Lever has saved the pause. It holds new
starts, including retries, work waiting for a project place or another
result, and messages still waiting for their final checks. Lever holds
automatic reports and the Agent can read completed results after Resume.
If you move the parent to another harness, it sees the task IDs and pause
states. Answers and progress stay with Lever until you resume the group.
This covers attached work under the group. The parent, other groups and
independent threads keep going. A paused task keeps its original
ID and place in the order. A task that already holds a project place keeps
it until it yields the place or ends.

Read the rows under **Group paused** or **New starts paused**. A task's
optional `pause` carries a `revision` and one of these states.

| State | What the person sees |
| --- | --- |
| `paused` | **Paused**. Lever is holding the start or the next step. Saved answers keep their outcome. |
| `waiting` | **Paused · Resume the group to answer**. Lever keeps the request open. |
| `finishing` | **Finishing an operation · Can’t pause mid-turn**. The harness can finish the operation and continue its turn. |
| `desktop` | **This turn can’t pause · Answer on the desktop**. Fulcrum still owns the question. |
| `unsupported` | **This turn can’t pause**. The harness or another machine already has the work. |
| `released` | The hold has ended. The revision keeps an older update from restoring it. |

A group with `"inherited":true` in `pause` says **Paused by a parent group**.
Resume it from the parent that paused the work. Check the delegate count
on each row. A child that finished its own turn can still have delegates
at work. Use [Stop group](#stop-group) at any time to end attached work
and cancel the report. When all remaining attached tasks are stopping,
the group says **Stopping group** and you can no longer pause it.
Stopping a later turn on the parent cancels the earlier report. You can
still pause and resume the earlier group’s running tasks. A question
already on the desktop can still be answered, and an operation already
running can finish.

**Resume group** checks every request Lever holds against the current project,
folder and access before releasing any. If a check fails, the group stays
paused. Resume never answers a request. Check the child and answer there.
A private input request can outlast an idle session or a later turn.
Lever checks the recipient and keeps the original expiry. If a turn is
interrupted, Lever withdraws unanswered private requests from that turn.
During a pause, Lever holds permission requests for you to answer even
when your access mode would normally allow them automatically. If a
separate operation or turn is running, the row shows that alongside the
instruction for answering. This also applies when the harness continues
while a private input card stays open.

A question already on the desktop stays there. You can answer it while
the group is paused. If the tool stopped waiting and the answer or the
operation's outcome would start another turn, Lever holds it for Resume.
The answer stays with the assignment that asked, even if the task ended
before you paused the group or a nested report started another turn.
If a later group on the same child holds the answer, Lever still checks
the project of the task that asked.
The row keeps the task's outcome beside **Answer on the desktop** or
**Finishing an operation**. For example, **Done · Finishing an operation**
means the task returned its answer while the desktop operation continues.
If you pause again before Lever sends the reply, the new turn waits too.
Once the harness has the reply, the row shows **This turn can’t pause**
beside the saved outcome. A permission request from that turn still needs
**Resume group** even if the turn ends before you answer.

If the harness starts a turn to report on background work from the task
or its reply, the same pause applies to that turn and its requests.
Stop also reaches reports that arrive while Lever is saving the Stop.
If a finished task’s report arrives while the child is taking your next
message, stopping the group or its parent turn asks the report, its
helpers and its background commands to stop. Even after the parent has
read or received the result, stopping the turn that gave the assignment
stops a running report and any follow-up from it. Stopping the parent
thread, stopping the child thread and **Stop all** also keep the report
from starting work again. If you stop the report in the child before
the parent gets the result, the result can still reach the parent
and the other children keep working. The result stays in the record.
The child can still ask for permission on your message or
a later assignment. Messages queued behind yours keep their places.

Queued messages, reminders and reports from nested groups go through the
usual project, folder, access, harness and Model checks as they come due.
This includes read-only delegates and work in a project copy. If a child
passes work on while handling a desktop reply, its delegates and their
report stay with the assignment even after the reply ends. If a turn
is interrupted while paused, it stays **Interrupted**. Pending messages,
reminders and answers from the desktop still wait for Resume. Stop drops
the queued messages, holds the reminders and withdraws open questions.
A reminder the child set during the assignment waits for Resume even
if the task finished or the reminder came due before you paused the group.
This includes reminders the child set while following up on an answer.
Lever checks the project of the task that set the reminder, even if a
later task on the same child was interrupted. The pause leaves later
work you give the child alone. You can answer requests and provide
private input in your next turn even while a command from the finished
assignment keeps running.
Your questions and reminders also stay separate while the child waits
for a report from its delegates.
After a restart, Lever picks up your reply to the assignment’s desktop
question when the harness is ready, even if you never paused the group.
Messages ahead of the reply keep their place. Lever also picks up
messages you queued while the group was paused. It checks the original
assignment before sending a reply or starting a reminder. A message
the harness might have taken stays uncertain.

If the harness or Model is unavailable after Resume, the child keeps the
message or reminder and releases the finished task’s project place. Lever
checks the original assignment when the work can start, even if the child
has since taken another task or you chose access after a restart.
A message that needs your attention stays queued in the child. If the
folder changed, check it before sending another message or restarting a
reminder.

Private input submitted before Pause and still waiting for delivery
gets the same checks in a new turn after Resume. If the original turn is
still running, the input waits for it to finish. Lever checks the original
assignment even if it finished or was interrupted. Stop cancels input
still waiting for delivery. An assignment that no longer qualifies can
fail without sending its brief.

A restart keeps the pause. A response to a request that ended cannot
restart the assignment. Resume allows eligible work to start and leaves
interrupted work and held results for [recovery](#recover-tasks).
Only an explicit **Send again** can repeat an eligible uncertain prompt.

A build that cannot enforce a saved pause must never open that queue.
Group pauses stay in [the database for this build](#which-databases-lever-opens).
The first start opens an empty database. Earlier threads, projects, copies
and waits stay in their old database. Work folders stay on disk. Before
switching builds, check unresolved sends and pending Provider key removals.

#### `stop-group`

Choose **Stop group** beside the assignments in the drawer, or run
`crowbar-agent stop-group THREAD GROUP` with the parent thread and the
group ID from [tasks](#tasks). The surface and person sockets accept
the same request.

```json
{"op":"stop-group","thread":"t-01a2b3c4d5e6","group":"group-a"}
```

Lever replies `{"reply":"ok"}` when it accepts Stop. It records the Stop
and suppresses the group's return together. This also closes [recovery](#recover-tasks)
when every assignment has ended and the report is still on hold. Lever
withdraws pending starts, stops tasks that [wait to start](#starting-after-other-tasks)
and asks unfinished attached work to stop, including native helpers, turns the
harness started to finish the assignment and all work
[given under it](#passing-work-on).
**Stopping group** changes to **Group stopped**
as the work ends. The parent, sibling groups, independent threads and
later turns on completed assignments keep going.
The person can still open every saved answer. If only independent threads
are working, **Return pending** means Stop can still cancel the report
without interrupting them.

A follow-up waits for the assignment to settle, including any helper that
continues after the assigned turn. The first group Stop sets the queue
boundary. A person's group Stop drops messages already queued behind
unfinished attached assignments. The parent's cancellation keeps those
messages, even if the person repeats the same group Stop. This includes
messages and desktop answers that were waiting for Resume. Messages queued
after either Stop keep their place through a restart. A direct [Stop](#stop)
on a child still clears its queue.

When a child works for another group, stopping that group leaves the
first assignment’s desktop questions, queued replies and reminders with
the first assignment. Cancelling an assignment withdraws its open
desktop questions and holds reminders already due. Your next message
to the child lets it handle the remaining replies and reminders without
restarting the stopped assignment. If a reply has ended with a command
still running or a permission unanswered, stopping the group or the
parent turn reaches that work and leaves your later turn and its
queued messages alone.

Repeating Stop is safe. Repeating the original assignment request returns
the same receipt. A late confirmation or restart cannot launch it again.
Lever refuses a group owned by another parent or a report already claimed
for a parent turn. Use [Stop](#stop) on that turn to stop it. A
`storage-error` means Lever could not read or save the request. It retries
failed writes while it runs.

#### `stop-subagent` and `steer-subagent`

Open a subagent from the thread. With the keyboard, Tab or Shift+Tab to
its row and press Enter. In a Claude Code workflow, open a reader under
the workflow to see its prompt, work and answer. **Stop** there asks
only that reader to stop. If the harness accepts messages, type in
**Message this subagent** and press Enter. **You** marks what it took.
Escape returns to the thread. The thread’s draft stays in its own box.
The [terminal](client/README.md#using-it) offers the same operations.

Use the thread and subagent IDs and the current `controls.run` from
[`resume`](#resume) or a `subagent` event on the person or surface socket.
Only the person may send these requests. The two examples are independent.

```json
{"op":"stop-subagent","thread":"t-01a2b3c4d5e6","subagent":"sub-01a2b3c4d5e6","run":7}
```

```json
{"op":"steer-subagent","thread":"t-01a2b3c4d5e6","subagent":"sub-112233445566","run":9,"text":"Check the map too."}
```

Lever checks the current run and capability again at delivery. An old
run, a different thread or an unavailable control gets an error. Stop
replies `ok` once Lever saves the request. If the write fails, Lever
replies `storage-error` and retries the write without asking the harness
to stop again. Watch the subagent’s state for the outcome.
Its siblings and parent stay active. A stalled Stop never escalates to
the whole thread. If Lever ends before the outcome is saved, the
subagent shows `stopped` after a restart, unless the harness had
declined the Stop. When the person stops the whole thread, each of its
subagents shows `stopped`. If Codex reports a helper launched by the stopped
subagent after the stop takes effect, that helper loses tool access and
receives its own interrupt. Lever sends a short notice of the
interruption to the same active parent turn. If Codex declines messages
during a turn, the drawer and terminal warn that Lever can’t notify the
parent. Stop stays available unless Codex declines it too.

A message carries plain text only, up to 64 KiB. It adds no permissions,
files, shares or skills. It starts no turn. An `ok` means the harness
confirmed delivery and Lever saved the message. On a refusal the draft
stays available in the drawer. If delivery is uncertain, check the
reader before sending again. Lever never queues the message for a
later run.

See the [versioned capability checks](../docs/development/lever-subagent-controls-2026-12-30.md),
the [live Claude Code workflow check](../docs/development/lever-workflow-live-2026-12-30.md)
and the [keyboard and restart checks](../docs/development/lever-subagent-verification-2026-12-30.md).

Claude Code forwards ordinary helpers’ messages and acts. For a workflow,
Lever follows complete records in the reader files while the workflow
runs, then reads the last records before announcing completion. To stop
one reader, Claude Code must be at least 2.1.358 and name that reader in
live progress. If Claude Code declines Stop, Lever removes it for that
reader. File contents alone grant no controls. With ACP, only an explicit
cancel grant on that child session permits Stop.

A reader’s permission request can arrive before its first progress update.
Lever waits up to five seconds for Claude Code to identify the reader in
a workflow that was running when it asked. A new launch may reuse an
earlier reader’s ID for a request only when it explicitly resumes that
reader’s journal. For a resumed reader, Lever waits for the launch
result to confirm the journal and for progress to name the reader.
It refuses an unresolved request. Stopping the reader withdraws its
own requests. Other readers’ requests stay open.

Lever follows up to 1,024 readers per workflow and watches files for up
to 16 workflows at once in one Claude Code session. It skips files over
64 MiB and stops reading at a line over 8 MiB. Without a readable file
it can show only what the harness reports in progress updates. When a
reader finishes before the launch result arrives, Lever waits up to
three seconds for that result to identify the folder. Once it knows the
folder, Lever reads the available records before allowing three seconds
for missing text. It fills any gaps from progress previews when the
wait expires or the workflow ends. If Claude Code exits, Lever keeps
reading completed work while the files yield records. It gives up on
a stalled read after one second.

A resumed workflow starts reading after the previous one finishes its
last read. From the explicit resume call, the finishing workflow keeps
only the readers it already knows. If Claude Code rejects the resume,
the original workflow can still pick up readers from its journal.
The new workflow shows only readers named in its own progress updates.
They keep the work in their shared transcripts.

The reader’s parent is part of the [database schema](#which-databases-lever-opens).
On the first start with this schema, Lever opens an empty database.
Earlier databases and project folders stay on disk.

#### `stop-command`

Use **Stop** beside a running command or server in the drawer, or
`crowbar-agent stop-command THREAD ACT` in the terminal. Send its thread
and the act ID shown by [`resume`](#resume) on the person or surface socket.

```json
{"op":"stop-command","thread":"t-01a2b3c4d5e6","act":"act-0123456789ab"}
```

Lever replies `{"reply":"ok"}` when it asks that command to stop. It
refuses an act that is no longer running in that thread or is already
stopping. The Agent can finish its answer. Other commands, queued
messages, tasks and waits carry on.

For a server, Lever stops each process sharing the listening socket.
When Lever follows a process directly, Stop also reaches its children
apart from those tracked as separate commands. Each process gets one
request to end. If it stays alive after `--stop-timeout-ms`, Lever checks
that the thread still owns it and forces it to end using its process
descriptor. When only the harness can stop a command and it has not
answered in time, the command stays visible with an explanation. To end
all the work,
[stop the thread](#stop) with `crowbar-agent --stop THREAD`.

#### `stop`

Stops the thread's work and asks the harness to cancel its working turn.
Naming its current turn, or its latest turn when idle, also stops background
commands from earlier turns and holds the thread’s waits. Use
[`stop-command`](#stop-command) to stop just one command or server.
Lever saves the Stop for each affected working turn before acknowledging
it. If Lever shuts down or crashes before the harness confirms, the turn
shows as `stopped` when Lever starts again. A working turn that lost its
harness without a Stop shows as `interrupted`. A turn whose end was saved
keeps its outcome. If the database refuses that end and Lever crashes
before it can retry, the saved Stop still stands. If Lever cannot save
the Stop, it replies `storage-error` and retries the write while it runs.

While Stop is ending the thread's processes, a new message gets `working`. Send it
again when they have ended. A turn the harness had not begun is
`stopped` at once, and one it was working on ends when the harness answers,
as `stopped`, or as `failed` if the harness failed instead. A harness that has
not ended the turn after `--stop-timeout-ms` is stopped, as
[the harness](#the-harness) says. Stop withdraws every request of the thread
that waits, whether or not a turn is working, and with `turn`, only that
turn's. A message sent to a thread whose history Lever is still reading from
the harness is not sent after a Stop: it is answered `working` once the
history is read. A thread with no turn working is answered `ok` too.
Stopping the thread ends its [Claude Code jobs](#claude-code-jobs) and
holds its saved waits until the person's next message to it
(see [the harness](#the-harness)).

Omit `turn` to stop the whole thread. A parent Stop then reaches all its
attached children, including their follow-ups, even while the parent is
idle. It also suppresses any outstanding return to that parent and stops
tasks that [wait to start](#starting-after-other-tasks). To stop
just one child, use its thread ID. The other children can finish.
[Promotion](#promote) ends the former parent's control of the entire
branch, including after a restart.

With a `turn`, Stop reaches active attached tasks assigned on that turn, even if
the parent has moved on. It also reaches a child whose task from that turn ended
early while work given under it goes on or [waits to start](#starting-after-other-tasks).
That child and all attached work under it stop. Stopping the current turn suppresses all
pending returns to the parent. An older group outside that Stop keeps
its pause, including the work its children gave out. Tasks waiting for
a project place, another task or a paired machine keep their place.
Resume can release this work while the report stays suppressed.
Stopping the turn that gave the work also stops input held for that
assignment, including desktop questions and queued replies. A delayed Stop for an older turn can
still withdraw its requests, stop its native subagents, suppress
its own returns and stop the tasks that wait to start in those groups. It leaves the parent's newer turns, returns, queued
messages and steers alone.
If Lever cannot read which turn is latest, it reports `storage-error`
and asks only the work it can match to the requested turn to stop.

Request:

```json
{"op":"stop","thread":"t-01a2b3c4d5e6","turn":1}
```

Reply:

```json
{"reply":"ok"}
```

An unknown thread gives `no-thread` and an invalid request gives
`invalid-request`. If Lever cannot save the task Stop, drop the queue or hold
waits, it reports `storage-error`. Lever still asks live work to stop using
the links it knows, retries the failed writes and refuses new messages on
affected threads until it saves the Stop.

For global stop (from the mark's Stop control or `Super+Escape`),
`{"op":"stop-all"}` interrupts every thread currently working, waiting on a
request or Share card, or with pending steers or queued messages. It drops
messages even when a failed move or an unavailable harness keeps them waiting.
It preserves active Fulcrum Shares and Allowances, holds every thread's waits,
suppresses outstanding task returns and replies
`{"reply":"ok","stopped":[...]}` when it saves the Stop.

#### `answer`

Answers a request that waits, with one of the answers it offers (or with
structured `responses` keyed by question ID for a `question` request). Either
socket may answer.

Request:

```json
{"op":"answer","thread":"t-01a2b3c4d5e6","request":"r-01a2b3c4d5e6","answer":"once"}
```

For a structured `question` request, pass `"answer":"reply"` with
`"responses":{"q-1":"SQLite", ...}`:

```json
{"op":"answer","thread":"t-01a2b3c4d5e6","request":"r-01a2b3c4d5e6","answer":"reply","responses":{"q-1":"SQLite"}}
```

Reply:

```json
{"reply":"ok"}
```

A `list_threads` search request takes `no` or `once`. The latter allows
searches and reads of their matches for the current turn.

A `request_thread` request takes `no`, or `once` with the chosen thread in
`responses`. Any other thread gets `invalid-answer` and the request keeps
waiting:

```json
{"op":"answer","thread":"t-01a2b3c4d5e6","request":"r-01a2b3c4d5e6","answer":"once","responses":{"thread":"t-51c79fa368ab"}}
```

A `keep_note` request takes `no`, `once` to keep the note as suggested, or
`once` with the `kind`, the `text` and, if it has one, the `source` as you
want them kept. The reply to a kept one is `note-kept` with the `request`. A
note Lever cannot keep gets `invalid-answer` and the request keeps waiting:

```json
{"op":"answer","thread":"t-01a2b3c4d5e6","request":"r-01a2b3c4d5e6","answer":"once","responses":{"kind":"decision","text":"Use SQLite for the drafts."}}
```

After a thread request is answered, `take-back` ends the access it gave:

```json
{"op":"answer","thread":"t-01a2b3c4d5e6","request":"r-01a2b3c4d5e6","answer":"take-back"}
```

A `request` event with `"state":"answered"` follows (plus `thread-updated`
if answering a `plan` request transitions the thread out of `plan`). Errors:
`no-thread`, `no-request` (no such request, or it no longer waits),
`unauthorized` (only the person can answer a child or confirm a bridge action),
`invalid-answer` (not one the request offers, or missing/empty `responses`
for a multi-question request), `invalid-request`.

#### `set-mode`

Sets a thread's mode, which applies from its next turn. Either socket may set
it. A thread whose session is open in the harness may have work going on
there, a subagent's or a turn the harness began, so the session is set to the
mode first, and the reply comes once the harness takes it. Until then the
thread takes no message and no other mode (`working`).

During a [parent move](#moving-a-parent), this choice applies to the
destination. Lever accepts any mode it knows. Children that can only
read go on, and children with the parent's access are held to the new
mode once the move is done. The source keeps its access until Lever commits
the move.

A mode the person picks in an attached child or Side holds when its parent's
mode changes. Lever lowers the thread as far as the parent allows then, and
raises it again when the parent can do more. Two Codex modes can differ in when
they ask the person, so that no mode keeps to both. A child then stays as it is,
and Lever refuses its next message and says why. So does a Side that would
stop asking. No thread stops asking because its parent changed. Made
independent then, the thread only reads and still asks. The parent gets a
[`task` event](#tasks) with a child's new mode.

Request:

```json
{"op":"set-mode","thread":"t-01a2b3c4d5e6","mode":"full-access"}
```

Reply:

```json
{"reply":"mode-set","thread":"t-01a2b3c4d5e6","mode":"full-access"}
```

A `thread-updated` event with the mode follows. Errors: `no-thread`, `working`
(a turn of the thread is working), `invalid-mode` (not one of `ask-first`,
`accept-edits`, `auto`, `plan`, or `full-access`, or one the harness is known
not to offer), `refused` (the change conflicts with a task),
`harness-error` (the harness did not take the mode, or stopped first; the
thread keeps the mode it had), `invalid-request`, `storage-error` (the record
did not take the mode: the session goes back to the thread's, and a harness
that does not take that back is stopped).

#### `set-default-mode`

Either socket can save `ask-first`, `auto` or `full-access` for new threads.
Existing threads keep their mode. Lever uses the first applicable choice
in this order.

1. The mode picked for the thread.
2. The project's mode, which may only narrow the person's starting access.
3. The choice remembered for this harness instance.
4. The mode saved in Lever Settings, including an explicit **Auto**.
5. Access set in the instance's or folder's Codex `config.toml`.
6. The built-in mode. Claude Code, Codex and Antigravity start in Auto,
   OpenCode in Full access and other ACP programs in Ask first.

**Auto (default)** in Lever Settings clears the saved choice. A saved
Ask first or Full access survives an upgrade. Project choices increase in
access from Ask first through Auto to Full access. OpenCode has no Auto
and uses Full access for that choice. In Codex the three choices mean
`read-only` with the person reviewing requests, `workspace-write+automatic`
and `unrestricted`. Harness policy still applies.

Request:

```json
{"op":"set-default-mode","mode":"full-access"}
```

Reply:

```json
{"reply":"default-mode","mode":"full-access"}
```

Errors: `invalid-mode` (an unknown or unavailable starting mode), `invalid-request`, `storage-error`.

#### `watch`

Says which threads are working and which wait for the person, as `waiting` in
[`list`](#list) does, and subscribes this connection to `activity` events, which
say it again each time either changes. The shell's mark reads it.

Request:

```json
{"op":"watch"}
```

Reply:

```json
{"reply":"activity","working":["t-01a2b3c4d5e6"],"waiting":[]}
```

#### `waits`

Lists the waits that outlast their turn: every thread's, or one thread's with
`thread`. With `"watch":true`, the connection is told of each change after,
in `wait` events. The Agent's surface lists them from this. The watch
covers all threads even for a filtered list. If Lever cannot restore
all watches at startup, it returns a storage error for a subscription
until it can read the full list.

Request:

```json
{"op":"waits","watch":true}
```

Reply:

```json
{"reply":"waits","waits":[{"wait":"w-01a2b3c4d5e6","thread":"t-01a2b3c4d5e6","on":"time","what":"Every 30 minutes","note":"Check the backup log.\nReport failed uploads here.","repeat":true,"next":1796457600,"set":1796450000,"turns":0}]}
```

Each saved wait has Lever's `wait` ID, its `thread`, what it waits `on`
(`window_opened`, `window_closed`, `process_exited`, `service_started`,
`service_failed`, `notification_arrived`, `file_changed`, or `time`), `what` it
waits on in words, its full `note` if it has one, whether it waits again after
its turn (`repeat`), when it was `set` and how many `turns` it has started.
When present, `held` says why it is held (`stop`, `moved`, `too-often`,
`passed` or `assignment-changed`). The last means the original assignment
is gone or changed. Lever won’t send the reminder, even after a new message.
`next` says when a schedule comes and `came` means its event came
and its turn has yet to start. The thread may be busy or a repeating wait
may be inside the minute between turns. `set` and `next` are in seconds since
1970. A reminder for a local time also carries `calendar` with its requested
`hour` (0–23), `minute` (0–59) and `weekdays` in Monday-to-Sunday order.
Clients can show the requested time in the person's clock format even when
a gap moves the next occurrence.

Errors: `invalid-request`, `storage-error`.

#### Claude Code jobs

A pending `/loop`, `CronCreate` or `ScheduleWakeup` job keeps Claude Code
running in that thread. Claude Code sets the times and starts the turns.
The drawer and `crowbar-agent waits` list these jobs together, with their
next local times when known and the end dates Claude Code gives repeating
jobs. A repeating job stays on the list through its last known run, even
when that falls after its expiry. A loop that chooses when to wake up
appears as **Self-paced loop**. A scheduled turn says **Claude Code started
a scheduled turn** in the live conversation and its history.

The group has `"on":"session"`. Its `note` describes the scope of Stop
and lists the jobs. The `jobs` list carries each `label` and, when known,
the job's `next` and `ends` in seconds since 1970. The drawer uses those
times to follow the person's clock format while the list is open.
Each prompt is shown on one line, up to 240 characters.
Lever shows `[private]` for sensitive or shared text. The same note goes
to `list_waits` and to peers watching waits. The group's `next` is the
earliest known time. Its ID changes when a job joins or leaves the group
or a wakeup replaces another.

A **Stop** for that ID ends all Claude Code jobs in this thread. Claude
Code offers Lever no way to cancel one job directly without another Model
turn, so Lever ends that process. If other work is using it, wait for it
to finish or stop the whole thread. Ending the group leaves saved waits
alone. Stopping the thread holds those waits until the person's next message.

Restarting Lever or losing the process ends the group. Claude Code can
restore a `CronCreate` job when it resumes a session. Lever marks the
session in `ignored_sessions` before creation and releases it when the
last such job ends. If a marked session ends first, Lever keeps its
history and gives a fresh session the usual handoff of up to 64 KiB.
Lever stores no schedule in the marker. The old transcript stays available
for deletion with the thread. Resuming it outside Lever can restore jobs.

Lever declines `CronCreate` with `durable: true` because project jobs can run
in other threads. Existing project jobs stay outside the group. Only the
thread's main Claude Code session can schedule a job. Let the jobs end
or stop them before changing harnesses or making the thread a project.
If the Agent makes a project, the turn can finish in the old session.
Use `set_wait` for work that should continue after that turn.

Lever leaves OpenCode's scheduler running so the person's existing jobs
can still run. It leaves the automation tools out of OpenCode sessions it
starts. OpenCode provides all six tools together, including the one that
lists jobs. To see or change those jobs, open OpenCode outside Lever.
Use `set_wait` for reminders and work that needs to survive a restart.
See the [idle and restart checks](../docs/development/lever-scheduled-jobs-2026-12-26.md)
and the [checks of helper permissions and expiry](../docs/development/lever-schedule-ownership-2026-12-26.md).

#### `end-wait`

Ends a saved wait or a Claude Code group. Either socket may end one.

```json
{"op":"end-wait","wait":"w-01a2b3c4d5e6"}
```

Reply `{"reply":"ok"}`, and a `wait` event with `"state":"ended"` follows.
An old group ID gives `no-wait`. A group that shares its process with
other work gives `working`. If Lever cannot save the Stop, it gives
`storage-error`. Both refusals carry the group ID in `request`. A malformed
request gives `invalid-request`.

#### `notified`

The shell, on the surface socket alone, tells Lever which app sent a
notification it was given, for a thread's wait on one. It carries the app's
name and nothing else; Lever puts its own time on it. The person socket
refuses it with `unsupported`.

```json
{"op":"notified","app":"Firefox"}
```

Reply `{"reply":"ok"}`. Errors: `invalid-request`.

#### `error`

A request Lever cannot answer gets one of three outcomes:

- An `"op"` Lever does not know is answered, and the connection stays open:

  ```json
  {"reply":"error","code":"unsupported","message":"This request is not supported."}
  ```

- JSON that is not an object with a string `"op"` (or fails field validation)
  is answered, and the connection stays open:

  ```json
  {"reply":"error","code":"invalid-request","message":"Expected a JSON object with a string op field."}
  ```

  Errors returned for an `answer-share` request also carry an optional
  `"request"` string field echoing the share request ID (for example
  `"sh-01a2b3c4d5e6"`) so the Agent's surface can correlate the failure to that
  exact Share card regardless of dispatch order. A refused [`send`](#send),
  [`recheck`](#recheck) or [`resume`](#resume) says in the same field what it
  refuses, also when the refusal comes later.

- A frame that is not JSON gets no reply, and Lever closes the connection. The
  peer connects again and states its version to go on.

#### Events

Pushed to every connection subscribed to `thread`. Each carries its `"seq"`,
which the examples below leave out:

When another thread's Agent sends a message or launches a thread with
one, the `message`, `queued` and `steered` events carry the sender on the
message. The same field appears on turns, queued messages and steers
in a resumed thread. The person's messages omit it.

```json
{"sender":{"thread":"t-01a2b3c4d5e6","title":"Check the dates","turn":4}}
```

- **`message`** — a turn began with a message:

  ```json
  {"event":"message","thread":"t-01a2b3c4d5e6","turn":1,"text":"List the files"}
  ```

  A turn a wait started carries `"origin":"wait"` and the wait's ID in
  `"wait"`, with the message Lever wrote for it.

  A child turn given a task carries `"origin":"assignment"`.
  A personal follow-up in the same child has no `origin`.

  A turn returning [results](#what-a-report-holds) carries `"origin":"task-result"`
  and the message Lever prepared from the assigned turn.

  A turn begun for a late answer to `request_secret` carries
  `"origin":"private-input"`. Its `text` names the turn that asked for it.

  A turn the harness began itself carries `"origin":"harness"`. Its `text`
  is `Claude Code started a scheduled turn` for a scheduled job, `/compact`
  for an idle compaction and empty for a background report, including one
  that works again after going quiet.

- **`prompt-suggestion`** offers a draft for the latest completed turn.
  A null `text` withdraws it. Starting another turn clears it. While the
  session is live, `resume` can include the same `turn` and `text` under
  `suggestion`. Reading the thread never requests a prediction.

  ```json
  {"event":"prompt-suggestion","thread":"t-01a2b3c4d5e6","turn":1,"text":"Run the tests"}
  ```

- **`steered`** — the harness took a message into the turn under way. It
  shows after what of the answer has come, in place of the message that
  waited under the same `queued` ID, with optional
  `created_at` in Unix seconds and optional `order` sharing the thread-wide
  timeline sequence:

  ```json
  {"event":"steered","thread":"t-01a2b3c4d5e6","turn":1,"queued":"q-01a2b3c4d5e6","text":"Also check the docs","created_at":1797634680,"order":2}
  ```

- **`queued`** — a message that waits behind the turn or for its harness, and
  each change to it. `state` is `steering` or `confirming` (Lever has asked the
  harness to take it into the turn), `queued`, `sent` (it went as its own turn, whose `message` event
  follows), `dropped` (a Stop dropped it), `uncertain` (the harness may have
  taken it and Lever will never resend it), or `removed` (the person took it
  back). Queued messages carry no ambient desktop context:

  ```json
  {"event":"queued","thread":"t-01a2b3c4d5e6","turn":1,"queued":"q-01a2b3c4d5e6","text":"Then run the tests","state":"queued"}
  ```

- **`text`** — a streamed piece of the answer (also taken if it arrives after a
  turn ended). The first piece that follows an act begins with a blank line,
  as the record keeps it, so what the Agent says between its acts reads as
  paragraphs:

  ```json
  {"event":"text","thread":"t-01a2b3c4d5e6","turn":1,"text":"Here are the files."}
  ```

- **`act`** — an act started, progressed, or finished (with Lever's own `act`
  ID, `kind` in `read`, `edit`, `delete`, `move`, `search`, `command`, `think`,
  `fetch`, `mode`, `generate_image`, `other`, `state` in `pending`, `working`, `background`, `done`, `stopped`, `failed`,
  optional `detail`, `at`: how many bytes of the turn's `answer` had come
  when the act began, so the words before it and after it can show apart, and
  optional `order`: the thread-wide chronological sequence shared across
  timeline items. An act read from a harness's own history can carry no `at`):

  ```json
  {"event":"act","thread":"t-01a2b3c4d5e6","turn":1,"act":"act-01a2b3c4d5e6","kind":"command","title":"Run ls","state":"done","detail":"Cargo.toml","at":19,"order":1}
  ```

  A completed `generate_image` act carries `generated_image` on `act` or
  `subagent-act` and in the saved turn. It gives the image ID, Model, source
  (Provider or Harness), original dimensions and MIME type, and a PNG
  preview in `thumbnail_base64`. The preview may be empty if its private
  cache file is unavailable. Only the surface socket accepts
  `{"op":"open-generated-image","thread":"...","id":"...","target":"viewer"}`.
  Use `files` to select the original in Files. Lever verifies the original
  before launch. The `generated-image-launch` reply echoes `thread` and `id`
  and reports `opened`, `missing`, `changed` or `unavailable` in `status`.

  A finished act that looked at pictures carries them in `viewed_images`, on
  `act` or `subagent-act` and in the saved turn, in the order the Agent saw
  them. Lever sends the act again once it has read them, which can be after
  the turn ends, and every later event for the act carries them too:

  ```json
  {"id":"viewed-01a2b3c4d5e6f708192a3b4c","name":"chart.png","width":2400,"height":1200,"thumbnail_base64":"..."}
  ```

  Identical pictures in a thread have the same `id`. `name` is the file's name
  without its folder, and is absent when a tool returned the picture. `width`
  and `height` are the original's. The thumbnail is a PNG of at most 240 px and
  64 KiB, empty when its private file cannot be read. A saved turn carries at most
  32 MiB of them as base64, the newest first, and the rest are empty. See
  [Pictures the Agent looks at](#pictures-the-agent-looks-at).

- **`video`** — a local video or picture that a reply embeds. Lever sends it
  when it reads the words that embed it and again with the preview.

  ```json
  {"event":"video","thread":"t-01a2b3c4d5e6","turn":1,"video":{"id":"video-01a2b3c4d5e6f708192a3b4c","at":14,"name":"demo.mp4","still":{"width":640,"height":360,"png_base64":"..."}}}
  ```

  `at` is where the embed begins, in bytes of the turn's `answer`. For a
  subagent's words the event also carries `subagent` and `index`, which of the
  subagent's messages it is counted from 0, and `at` counts in that message.
  The later event replaces the earlier one with the same `id`. A saved turn and
  a subagent's message carry the same objects in `videos`. A picture has a
  `picture` field with `state` set to `pending`, then `kept` or `unavailable`.
  When kept, that field also holds the same ID, name, dimensions and thumbnail
  as a viewed picture. See [Pictures in a reply](#pictures-in-a-reply)
  and [Videos in a reply](#videos-in-a-reply).

- **`act-output`** — a live stdout/stderr output chunk for an active act while
  it runs (with Lever's own `act` ID and `text`), emitted when the harness
  streams command output (such as Codex `item/commandExecution/outputDelta`).
  Live output is held in a bounded in-memory tail while the act is running,
  overlaid onto `resume` snapshots, and never emitted for share, share-echoed,
  or personal-word tools:

  ```json
  {"event":"act-output","thread":"t-01a2b3c4d5e6","turn":1,"act":"act-01a2b3c4d5e6","text":"line 1\n"}
  ```

- **`thought`** — a piece of the model's reasoning trace for a turn (with
  Lever's own `thought` ID, `text`, and `at`: how many bytes of the turn's
  `answer` had come when this reasoning block began). Reasoning is persisted in
  SQLite on the turn, paged through `read-text` with `"text":"thought"`, and
  excluded from Markdown transcripts and cross-harness handoff prompts:

  ```json
  {"event":"thought","thread":"t-01a2b3c4d5e6","turn":1,"thought":"th-01a2b3c4d5e6","text":"Inspecting state","at":0,"order":1}
  ```

- **`compaction`** — a context compaction lifecycle update on a turn (manual
  `/compact`, in-turn automatic compaction, or Lever's idle background
  compaction), with Lever's `compaction` ID, `state` in `in-progress`,
  `completed`, `failed`, or `cancelled`, `at`, `order`, `started`, and optional `ended`:

  ```json
  {"event":"compaction","thread":"t-01a2b3c4d5e6","turn":1,"compaction":"cmp-01a2b3c4d5e6","state":"completed","at":0,"order":1,"started":1764000001,"ended":1764000004}
  ```

- **`note`** — an update Lever shows as neither text nor an act, kept as JSON
  in SQLite and shown plainly (also taken if it arrives after a turn ended).
  A note can also be Lever's own, as when a thread's harness began a new
  session for it, or ended having written something outside its protocol:

  ```json
  {"event":"note","thread":"t-01a2b3c4d5e6","turn":1,"note":"note-01a2b3c4d5e6","text":"Cache warm"}
  ```

  A note with `told` is one Lever also gave the Agent in that turn, as when
  [a task it gave has ended](#when-results-return). `at` says how many bytes of
  the answer had come, and `order` shares the thread-wide sequence, as in
  `"told":{"at":120,"order":9}`. Its `text` reads
  `Lever told the Agent: “Checking tests” finished. 1 other task is still running.`

  A note with `"progress":true` tells of work under way, as while Lever
  [makes a copy for a delegate](#where-a-delegate-works). Lever doesn't save it.
  A `resumed` or `turns` reply has it until that work is over, and then an event
  takes it away:

  ```json
  {"event":"note-gone","thread":"t-01a2b3c4d5e6","turn":1,"note":"note-01a2b3c4d5e6"}
  ```

- **`request`** — a request that waits for the person, and each change to
  it. `kind` is the kind of the act it asks about (including `"question"` for
  structured prompts and `"plan"` for plan approval), `act` that act's ID,
  `subagent` the subagent's `sub-...` ID when a subagent asked it,
  `title` what the harness calls it, and `detail` the exact command, plan text,
  the change as lines that begin `-` and `+`, or for one of the OS actions
  (`crowbar_apps_start`) its whole input as one JSON object. `path` is the file, for an
  edit. `answers` are those the harness offers, as `once`, `always`, `no`,
  and `never`, each with the harness's `name` for it. For `question` requests,
  optional `questions` carries structured items (`id`, `header`, `prompt`,
  `multi_select`, `options` with `id`, `label`, `description`, and optional
  `preview`). Once the person has answered, each item has its own `answer`
  in full: the labels of the options chosen, or the text typed. The request's
  `answer` stays one line for all of them, cut at 400 characters. A skipped or
  withdrawn request has no `answer` on its items, and neither has one
  recorded before Lever kept them. A `request_thread` request has a `choice` with the Agent's
  `search` words while it waits, then the `chosen` thread (`thread_id`,
  `title`, `project`) and `readable` while the Agent can read it. Another
  event follows when that ends. A `read_thread` receipt for a search
  match arrives already `answered`, with the same `choice` and no answer
  to give. A `keep_note` request has the suggested
  `note` (`kind`, `text`, `source`) while it waits. `state` is `waiting`,
  `answered` (with `answer`), or `withdrawn`. A `request_thread`, `list_threads` or `keep_note`
  request that waited too long is `withdrawn` with the `answer` `timed_out`.

  A [private request](../docs/architecture.md#external-credentials)
  (`request_secret`) carries `secret.expires_at` in Unix seconds while
  waiting. The card lasts up to one hour. The tool waits 180 seconds by
  default, at most 200 seconds, then returns `status` `pending`, `request`,
  `label` and `expires_at`. The same form in that thread and goal returns
  the open card without extending it. A `clientRequestId` identifies one
  form per caller and turn, even when that caller joined an existing
  request. Joining ends a live wait early and both callers get `pending`.
  A late answer goes to the working turn when possible, otherwise
  to one follow-up turn. In a managed copy, Lever verifies the working
  folder, branch, original folder and harness limits before either
  delivery. A failed check leaves the answer `undelivered`.
  The harness gets the paths
  in `input.file` or `input.files`. A retry gets `status` `submitted`
  until delivery. After delivery the same key gets `provided` without
  paths. The Agent can ask for a correction with a new key or no key
  as soon as the harness takes the follow-up prompt.

  An answered card can show `submitted` or `delivering` until the handoff.
  Keep watching for the follow-up or a final receipt. `provided` confirms
  delivery and `declined` records a refusal. A withdrawn card names the
  reason in `answer` (`timed_out`, `stopped`, `archived`, `deleted`,
  `restarted`, `interrupted`, `access_changed`, `model_changed`,
  `session_changed`, `folder_changed`, `goal_changed`, `unavailable`,
  `undelivered` or `uncertain`). A follow-up that cannot start or is
  explicitly refused is `undelivered`. If the harness may have taken
  the input, Lever reports `uncertain` and never sends the files again.
  Lever clears only the closure reasons included in a prompt the harness
  accepts. Background output from Claude Code leaves them pending until
  it confirms the prompt. An interrupted turn can still have an open
  card with a `secret` descriptor. After reconnecting, offer the form
  only when Lever confirms it is still open.

  ```json
  {"event":"request","thread":"t-01a2b3c4d5e6","turn":1,"request":"r-01a2b3c4d5e6","act":"act-01a2b3c4d5e6","kind":"command","title":"echo hi","detail":"echo hi","answers":[{"answer":"once","name":"Allow once"},{"answer":"always","name":"Always allow"},{"answer":"no","name":"Reject"}],"state":"waiting"}
  ```

- **`subagent`** — a subagent of the thread started, changed title or
  controls, or changed state (`working`, `done`, `stopped`, `failed`, or `interrupted`, with
  optional `ended` and `error`). While any subagent is `working`, the thread
  stays `working`, the harness is not stopped as idle, and the thread is not
  deleted. It still takes the person's messages and changes of
  Model, mode, and effort, though not a message while a subagent's request
  waits (`subagent-asks`, under `send`):

  ```json
  {"event":"subagent","thread":"t-01a2b3c4d5e6","turn":1,"subagent":"sub-01a2b3c4d5e6","title":"Check workspace","state":"working","started":1764000001,"at":0,"order":1}
  ```

  Optional `parent` is the Lever subagent ID of the group that launched
  the reader. Optional `controls` carries a live `run`, the booleans
  `stop` and `steer`, and, where applicable, `stopping` and a `reason`
  to show in place of a control. Each update replaces the controls.
  Their absence grants nothing. Lever saves the relationship and work.
  [Controls](#stop-subagent-and-steer-subagent) come from the live harness
  and expire with the run.

- **`subagent-text`** — a piece of a subagent's `prompt` or `answer`, or a
  message the harness took directly from the person, with role `person`.
  A continuing `answer` after an act begins with a blank line.
  `order` says where the message it belongs to begins, and a piece with
  another `order` than the one before begins a new message. A subagent's
  messages and acts share one sequence, so each prompt stands after the acts
  with a lower `order`. The prompt that starts a subagent has `0`, even when
  its first acts came sooner. The messages of a resumed turn carry the same
  `order`. Those Lever reads from a harness's own history have none:

  ```json
  {"event":"subagent-text","thread":"t-01a2b3c4d5e6","turn":1,"subagent":"sub-01a2b3c4d5e6","role":"answer","text":"Found two files.","order":2}
  ```

- **`subagent-act`** — an act carried out by a subagent (same fields as `act`,
  with `subagent`). Its `at` counts the bytes the subagent had answered when
  the act began, over its `answer` messages only, and its `order`
  counts within that subagent only, in the sequence its messages share (do
  not compare it against the thread-wide `order` values on top-level turn
  items):

  ```json
  {"event":"subagent-act","thread":"t-01a2b3c4d5e6","turn":1,"subagent":"sub-01a2b3c4d5e6","act":"act-01a2b3c4d5e6","kind":"read","title":"Read README.md","state":"done","at":0,"order":1}
  ```

- **`thread-updated`** — the thread's title, working directory (`cwd`), target
  `instance`, `session_instance`, `harness_name`, `pending_move` (`null` when
  cleared), mode, Model, effort, or switches changed, or whether it is unread or being
  titled. It carries what changed: `title`, `cwd`, `instance`,
  `session_instance`, `harness_name`, `pending_move`, `mode`, `model`,
  `effort` (which is `null` for a thread that now has none), `switches` (all
  of them, when one changed), `unread`, and
  `titling`. When Stop or Stop All suppresses a task return, the parent
  can receive this event with no changed fields. List watchers get the
  affected summaries in `thread-changes` so they can clear the parent’s activity.
  Lever reports a thread's Model and effort as soon as it knows them,
  first when the thread’s initial session begins.

  ```json
  {"event":"thread-updated","thread":"t-01a2b3c4d5e6","title":"Inspect workspace"}
  ```

- **`thread-moved`** — broadcast when a cross-instance move commits (or fails)
  at a turn boundary, carrying `thread`, `turn`, `from_instance`,
  `from_harness_name`, optional `from_kind`/`from_accent`/`from_model`,
  `to_instance`, `to_harness_name`, optional `to_kind`/`to_accent`/`to_model`,
  optional `mode_changed_to`, and optional `failed`/`error` when the move
  failed.

- **`title-failed`** — to connections that watch the thread list, when a
  title the person asked for with `regenerate-title` was not written. It
  carries the `thread` and a `message` that says why in words for the person,
  such as "No title was written: The Model took too long to write a title."
  A first title that does not come is in Lever's log alone.

- **`commands`** — the slash commands the thread's session named, each time they
  change, as the [`commands` reply](#commands) has them. To connections that
  sent `watch`, with no `thread`, those of the session Lever opened to read
  what the harness offers:

  ```json
  {"event":"commands","instance":"opencode","thread":"t-01a2b3c4d5e6","commands":[{"name":"review","description":"review changes","hint":"commit, branch, or pr"}]}
  ```

- **`activity`** — to connections that sent `watch`, when the threads working
  or waiting change, as the `watch` reply has them:

  ```json
  {"event":"activity","working":[],"waiting":["t-01a2b3c4d5e6"]}
  ```

- **`models`** — to connections that sent `watch`, when the harness's offered
  Models or modes in the person's home change (for example after `models`
  with `refresh: true` following a sign-in), with the same fields as the
  `models` reply:

  ```json
  {"event":"models","instance":"opencode","supported":true,"models":[{"id":"stub/stub-1","name":"Stub One","provider":"stub","provider_name":"stub","switches":[]}],"default":"stub/stub-1","free_hosted_models":false,"modes":[{"id":"ask-first","name":"Ask first"}],"steering":true}
  ```

- **`free-models`** — to connections that sent `watch`, when `set-free-models`
  changes OpenCode's free hosted Models setting:

  ```json
  {"event":"free-models","instance":"opencode","enabled":true,"models_chosen":true}
  ```

- **`instances`** — to connections that sent `watch`, when harness instances,
  their probed states, delegation choices, copy retention, `new_thread` or
  `settings_error` change. The person's socket includes non-default
  `delegation`, `project_delegation` and `copy_retention` settings,
  `settings_path` and each instance's launch fields
  (`program`, `args`,
  `config_dir`, `env`, `watch_paths`, `signed_in_as`). The surface socket
  omits these fields.

  ```json
  {"event":"instances","instances":[],"new_thread":{},"last_pick":{}}
  ```

- **`turn-changes`** reports the result of a turn's
  [project comparison](#read-changes). It can arrive after the turn ends.

  ```json
  {"event":"turn-changes","thread":"t-01a2b3c4d5e6","turn":40,"changes":{"files":2,"incomplete":false}}
  ```

- **`done`** — the turn finished normally:

  ```json
  {"event":"done","thread":"t-01a2b3c4d5e6","turn":1}
  ```

- **`stopped`** — the turn was stopped by `stop`:

  ```json
  {"event":"stopped","thread":"t-01a2b3c4d5e6","turn":1}
  ```

- **`failed`** — the turn failed with a reason. A turn the harness finished
  also fails, with "Lever could not save all of this turn.", when Lever's
  database did not take all of it: the answer still reached who was watching,
  and the record does not have all of it. `failure` is there when the
  [cause is known](#the-harness), and `retry` when the message
  [can be sent again](#sending-a-message-again).

  ```json
  {"event":"failed","thread":"t-01a2b3c4d5e6","turn":1,"message":"ECONNREFUSED: Unable to connect.","failure":{"cause":"unreachable","instance":"opencode","harness":"OpenCode"},"retry":{}}
  ```

- **`interrupted`** — Lever lost a working turn without a saved Stop
  when the harness exited unexpectedly or Lever shut down or restarted.
  It carries `failure` and `retry` as `failed` does:

  ```json
  {"event":"interrupted","thread":"t-01a2b3c4d5e6","turn":1,"failure":{"cause":"harness-stopped","instance":"opencode","harness":"OpenCode"},"retry":{"ask":"This turn ran “make install”. Retry may repeat that work."}}
  ```

The last frame on a connection Lever closes though its peer did nothing
wrong:

- **`closed`** — `why` is `fell-behind`: the peer let more events wait than
  Lever keeps for it, as [Channels and framing](#channels-and-framing) says.
  `threads` are the threads it watched, which go on working; `resume` reads
  what it missed. Lever closes the connection after it, and the peer reads
  nothing more. Other times Lever closes a connection send no `closed`: a peer
  that broke the protocol is told nothing, one past the limit of connections
  is closed before it states a version, and when Lever stops, every
  connection ends.

  ```json
  {"event":"closed","why":"fell-behind","threads":["t-01a2b3c4d5e6"]}
  ```

Pushed to every connection that sent `waits` with `watch`:

- **`wait`** — a wait was set, came, was held, was lifted, or ended. `state`
  is `waiting`, `held`, or `ended`, and `wait` is the wait as `waits` lists
  it. An ended wait says `why`: `came` (it was for once and its turn
  started), `ended` (the person or the Agent ended it), or `thread` (its
  thread was deleted). A group of Claude Code jobs reports `ended` when
  its ID leaves the list. If jobs remain under a new ID, a `waiting`
  event follows for that group.

  ```json
  {"event":"wait","state":"held","wait":{"wait":"w-01a2b3c4d5e6","thread":"t-01a2b3c4d5e6","on":"window_opened","what":"A window opens (app foot)","repeat":true,"held":"stop","set":1796450000,"turns":1}}
  ```

## State and logging

Lever stores its state in `--state` (mode `0700`, owned by the person):

- `copies/<copy-id>` holds each [project copy](#create-project-copy-project-copies-cancel-project-copy).
  `copies/.copying-<copy-id>` is one that Lever is still making and
  `copies/.removing-<copy-id>` one set aside after a failed start. Lever's
  next start clears these two kinds of unfinished work. A copy under
  `copies/.preparing-<copy-id>` is complete and waits to be published.
  Lever flushes the files before marking the copy prepared and its
  database record before giving the copy its final name. To publish
  the copy, the worker syncs the prepared directory, checks the source
  and the prepared folder's identity, then checks permission to publish
  just before the rename. See the
  [copy measurements](../docs/development/lever-project-copies-2026-12-30.md)
  and [recovery and task start checks](../docs/development/lever-copy-recovery-2026-12-30.md).
  Lever keeps a prepared copy unless it was made for a delegate and no
  task took it.
  Lever can clear an unused delegate’s copy under either its prepared or
  its published name.
  For [removal on request](#review-copies-remove-copies) or
  [after integration](#copy-storage-set-copy-retention), Lever records the
  decision and keeps new work out. `copies/.review-<nonce>` holds a copy
  while Lever rechecks the work. Under `copies/.discard-<nonce>` deletion
  can resume after a restart. Before deletion, Lever saves a fingerprint for
  each approved entry in `copies/.approved-<nonce>`. The intent in the
  database identifies that inventory by its digest. Lever checks each
  remaining entry against it and refuses a replacement or a later edit.
  A link or replacement at either hidden folder leaves the removal pending.
  When the original folder is back, a restart can finish. Lever clears the
  inventory when the folder is gone. The database record stays to identify
  the threads that used the copy.
  The `projects`, `project_folders` and `project_copies` tables in
  the database keep the IDs, choices and folder identities. A thread's
  `copy_id` links it to its working copy. A keyed `launch_requests` row
  holds the copy ID during preparation and the thread ID after launch.
  `project_notes` keeps each project's [notes](#project-notes).
- `lever-v<version>-<fingerprint>.sqlite` (mode `0600`, SQLite WAL mode with `synchronous = NORMAL`,
  plus `0600` sidecar `-wal`/`-shm` files): [Lever's database](#which-databases-lever-opens), holding `threads`
  (each with its Model, effort, and mode), `turns`, `task_groups` and `tasks`
  (linking parent and child turns and recording a requested Stop), `acts`, `thoughts`, `text_parts`,
  `compactions`, `requests`,
  `notes` (with `raw_json` keeping the JSON of each update shown as a note),
  `subagents`, `subagent_messages`, and `subagent_acts`, `generated_images`,
  `viewed_images` and `act_images` (sizes, digests and the files' paths, never
  a picture's bytes), `shared_pictures` (the digests of the last 4096 pictures the
  person shared), `videos` (where a reply embeds each, and its file's path
  and identity), the `waits` that
  outlast their turn (each with its hold, its next time, and when it last
  started turns), `root_asks` (a thread's acts as root that wait on the
  person's answer), and the starting mode.
  `project_conversations` pairs a local project ID with a single thread.
  `draft_sends` keeps each draft key with its thread ID or `NULL`. A keyed
  project message also records its project, a digest of the message and
  explicit choices, its queue ID if it waited and whether it was withdrawn.
  A receipt survives thread deletion so that a delayed send cannot recreate
  the thread. Unsent drafts stay with the client.
  After a write, a worker checks the size of SQLite's write-ahead log
  and copies pages back to the database at SQLite's usual threshold.
  It uses a separate connection and a passive checkpoint so a reader can
  keep its place. If the worker cannot start, SQLite keeps its automatic
  checkpoints. A write that restarts the log after a full checkpoint
  can still wait on the service thread for SQLite to sync the new log
  header. Lever waits for the worker before closing the database.
  SQLite indexes waiting requests by thread so the thread list can skip
  answered and withdrawn requests. It indexes each subagent's messages
  in sequence so Lever can append text or reopen a thread without scanning
  other subagents' messages. Indexes by thread and turn let Lever read
  requests, notes, steers and queued messages without scanning other
  threads' records.
  At [startup](#startup-and-recovery), Lever withdraws waiting requests
  for turns that ended. A working subagent with a saved Stop becomes
  `stopped`. Other working subagents become `interrupted`.
  A write the database does not take is logged as an `error` that names
  what could not be done and nothing a thread said. How a turn or subagent
  ended is tried again until the database takes it,
  so a thread is not left `working` in the record after its work is over, and
  `list` and `resume` say how it ended in the meantime.
- `attachments/<thread>/` (mode `0700`, files `0600`) holds a thread's private
  pictures and documents: what the person attached, `generated/` with the
  thumbnails of generated images, `viewed/` with
  [the pictures the Agent looked at](#pictures-the-agent-looks-at), and
  `videos/` with one still for each [video in a reply](#videos-in-a-reply).
  Archiving keeps the folder and deleting the thread removes it. A fork copies none of it.
- `lever.log` (mode `0600`, rotated at 4 MiB to `lever.log.1`): UTC-timestamped
  lines for `start`, `restart`, `listening`, `connection`, `harness`, `stop`,
  and `error`. Nothing a peer sent, a thread said, or a harness answered is
  ever written to `lever.log`.
- `running` (mode `0600`): holds Lever's PID while running and is removed on a
  clean stop. If present at the next start, Lever logs a `restart` entry naming
  the previous PID. Recovery distinguishes a saved [Stop](#stop) from an
  interruption for both turns and subagents.

### How much of a streamed reply survives a restart

The drawer receives each piece of an answer or thought as it comes.
Reopening the thread shows those words too. Lever saves the first piece
right away, then gathers up to about 50 ms of text at a time. More words
do not push that deadline back. A batch that reaches 8 KiB is saved early.
Lever saves the words so far before an act, a question, a Stop or the end
of a turn, including when the harness exits.

The answer and each thought have separate batches. Lever saves pending
thoughts before the answer starts. It saves each piece of a subagent's
separate message as it comes. Words that arrive after a turn ends go
straight into its saved answer or thought.

If Lever itself is killed, each stream can lose its last unsaved batch.
With the event loop running and the database accepting writes, that is
about 50 ms of text per stream. Lever appends each saved batch to
`text_parts` and joins the pieces once when the turn ends. On restart it
does the same for an interrupted turn. See the [measurements for four harnesses](../docs/development/lever-streamed-text-2026-12-29.md).

### Which databases Lever opens

The database's name holds the version of its schema and a fingerprint of the
schema's text, as in `lever-v1-0a1b2c3d.sqlite`. Lever opens the one with its
own version and fingerprint. It makes that one when it is missing or empty. If
SQLite cannot read it, Lever does not start and leaves the file's contents as
they are.

Version 80 records which assignment a teammate replaced and which
reader's access limit still applies after a refusal. Version 79 lacks
those links. On the first start with version 80, earlier threads,
projects and waiting work stay in their original database. Lever does
not migrate them or run them in the new database.

Version 79 saves an optional UTC deadline with a waiting assignment.
Version 78 cannot read a waiting assignment with a deadline.

Lever never looks for a database with another name. One with another version or
fingerprint, and a `lever.sqlite`, stay as they are, and the Lever that made one
opens it again. The person can delete one, with its `-wal` and `-shm` files,
once they no longer need the Lever that made it.

[Linked goal assignments](fleet-tasks.md#send-part-of-a-project-goal)
add the goal, destination folder and copy to the saved fleet binding
and a remote check to the receipt. Version 77 also records which
turns finished and which requests the person had declined when they
assigned the work. A proposal can name its own goal. Earlier links,
assignments, Agent handoffs and pending Stops stay in the database
that recorded them. Use the Lever that made it to follow up that work.

Version 78 records the [role or team](#named-teams) the person chose
for a message, each member's access and any choice to return to an
earlier thread. The files that define roles and teams stay in the
Agent's home. A new database leaves those files and their history intact.

Some indexes are not part of the schema's text, because they only make reads
faster. Lever adds any that are missing each time it opens its database, so a
new one changes neither the name nor what is saved. A Lever without them can
open the same file. The first start after one is added takes longer with a long
history. When the disk is too full for them, Lever starts without them, says so
in its log and tries again at the next start. See
[what they save and cost](../docs/development/lever-activity-lookups-2026-12-29.md).

The first start with a new name therefore lists no earlier threads, projects,
copies or waits. The folders beside the database and each thread's own files
stay, with any work in them that is saved nowhere else.

Unfinished work can still need attention.

- **A [paired assignment](fleet-tasks.md) without a confirmed outcome**
  can still be running on its owner. Pairings live outside the database.
  The assignment, receipt and any pending Stop stay in the database that
  recorded them. Check the owner before sending the same work again.

- **A [move between paired machines](paired-threads.md#when-a-move-stops-partway)**
  keeps the pending delivery and receipt in the databases that began it.
  Finish the move with those builds on both machines before changing
  versions. A new database cannot check that receipt or retry delivery.

- **A Provider's key that was waiting for removal** stays in the keyring, and
  Lever no longer reports it. With the keyring unlocked, the person can remove
  it in a terminal. `<id>` is the ID the Provider had in `lever.json`. The
  command also removes the key of a Provider that uses that ID now:

  ```sh
  secret-tool clear crowbaros lever-provider provider <id>
  ```

- **A first message whose reply was lost.** [`resolve-draft`](#resolve-draft)
  answers `null` for one that only the earlier database holds, and the drawer
  says it was not sent. Sending it again can do the work twice.

A harness keeps its own sessions, so some conversations come back within
seconds. Lever adds each session it [finds in a harness](#the-harness) as a new
thread, with a new ID and the harness's own title:

- OpenCode, Antigravity and any ACP harness with `watch_paths` do not say who
  started a session. Those Lever started come back too, even one whose thread
  was deleted, if the harness still lists it.
- Claude Code and Codex record where a session was used. Only sessions from a
  terminal come back. A Claude Code session continued in Lever does not.

Such a thread has the access new threads start with, or for Codex none until the
person chooses it, whatever it had before. It has no project until the person
opens its folder as one.

### Pictures the Agent looks at

When an act that opened a picture or got one from a tool is done, Lever keeps
two PNGs of it with the thread's private files:

- `viewed/<id>.png`: a thumbnail of at most 240 px and 64 KiB.
- `viewed/<id>.full.png`: a larger copy of at most 1920 px and 2 MiB.

Changing or deleting the original changes neither. The harness reports a path,
the bytes, or both. With both, the bytes are the picture and the file is only
checked for **Open in Viewer**. A path alone counts only for an act that reads.
One worker thread reads the files and decodes the pictures. The event loop only
writes and reads the two PNGs.
It takes a regular file or returned bytes of at most 20 MiB that hold a PNG,
JPEG or WebP of at most 8192 px a side and 33,554,432 pixels, and at most 16
pictures for one act. Anything else leaves the act with its text, and the turn
goes on.

**Limit.** Apart from [pictures in replies](#pictures-in-a-reply), Lever keeps
64 MiB of larger copies for each thread
(`MAX_VIEWED_COPY_BYTES_PER_THREAD`). Past that it removes the copies whose last
use is oldest and keeps their thumbnails. Seeing the same picture again counts as
a use and brings a removed copy back. The number comes from the 674 PNG and JPEG
pictures under `docs/` in December 2026, encoded by Lever:

| | median | 90th percentile | largest |
|---|---|---|---|
| Thumbnail | 16 KiB | 42 KiB | 63 KiB |
| Larger copy | 141 KiB | 1.16 MiB | 1.99 MiB |

So a thread keeps about 460 larger copies of the median size, 55 at the 90th
percentile and 32 of the largest.

**Captures of the thread's own windows.** When `capture_window`, `capture`,
`zoom` or an input tool with `capture: true` returns a picture of a window the
thread opened, Lever keeps it in the same way. It has no `name` and no original
file. Whose window it is comes from the desktop Fulcrum described just before
the capture, by the window's ID and the thread listed with it. A title, an app
ID, a share or an allowance never makes a window the thread's. When Fulcrum did
not list the window, or a new thread's pending share let the capture through,
Lever keeps nothing. It keeps nothing for an unchanged window or a cancelled
capture either.

An input tool's picture is on the `input` act that Lever records. For the other
tools it is on the act whose `ShareAudit` it belongs to. If no act took it by
the time the turn or the subagent that captured it ends, it goes to the newest
done act of that turn, or that subagent, that may have been its capture. A
subagent with no such act yet has until the turn ends. Lever drops a picture
that no act can show by then, or when the thread is archived first. An act that
runs code and tells of one capture keeps that one alone. A picture that waits for
its act is in memory, at most 256 captures and 64 MiB of base64 for all threads.

**Shared pictures are not kept.** A window, display or clipboard picture that the
person shared reaches the harness, and neither it nor a copy Lever can recognize
is stored. That holds for the person's windows, another thread's windows and
every display, also when the person allowed them for the whole thread, and for
any window attached to a message:

- What a harness reports as the picture of one of Lever's own tools is dropped.
- A file in Lever's volatile capture folder or under `attachments/` is refused
  by where the opened file is, whatever path or link led to it. The bytes the
  harness returned for it are refused with it.
- Lever remembers the digests of the last 4096 shared pictures it handed over,
  by a tool or with a message, across threads. It refuses returned bytes and
  files with one of them, such as a copy the Agent made. The digests are in the
  database, so Lever still knows such a copy after it restarts.
- A harness may encode a picture again. In a turn that was shown a shared
  picture, Lever therefore keeps no picture that a command or a run of code
  returned, and none said to come from a file it cannot check.

Lever does not know a picture the Agent made from a shared one, such as a crop it
saved as a file of its own. When the Agent opens that file, it is kept like any
other. So is a copy that a harness encodes again in a later turn, when the file it
came from is gone before Lever can check it.

A read-only Claude Code child sees only its own folder. Lever reads no path outside that
folder for it, and uses the returned bytes.

### Pictures in a reply

Write `![Launch times](charts/week.png)` on its own line outside code. The
drawer shows the picture there with its description. Choose it to open the
larger copy. The terminal keeps the description and path in the Markdown.
A web address stays a link. Lever never fetches it.

Pictures use the [same paths and placement as videos](#videos-in-a-reply).
A worker checks the real path, reads a regular PNG, JPEG or WebP and makes
the two bounded PNGs described under [Pictures the Agent looks at](#pictures-the-agent-looks-at).
The file name and the real path must both have a picture extension. Lever
refuses captures, attachments, known copies of shares and paths containing a
private answer. When it cannot keep a picture, the drawer shows a link and
says it couldn’t load the picture.

Identical files in a thread share a picture ID. The optional `original_id`
identifies the source file’s contents within the thread even when a tool
returns a different encoding. The drawer replaces a matching work thumbnail
with a reference to the picture in the reply. Both sizes stay with the thread
even if the source changes or goes, outside the limit for work thumbnails'
larger copies. Only an unchanged original opens in Viewer.

### Videos in a reply

A reply embeds a video with `![Name](destination)`, alone on its line and
outside code. The destination is an absolute path, a `file:///` address or a path
relative to the thread's folder, in `<...>` when it has spaces, and its extension
must be one that Viewer opens as a video. `crowbar_protocol::video_embed::media_embeds` finds
these for Lever and for the drawer. An ordinary link stays a link, and an address
with another scheme or a host is never touched.

Lever reads the stored answer, and what each subagent said, for the part that
nothing more is written into. That is up to the last act or thought, after which
the words begin a new paragraph, and all of it once the turn or the subagent ends.
Each video gets a row at once, so the drawer can show its name and **Open in
Viewer** straight away. A turn has at most eight pictures and videos together,
including its subagents’ embeds. The last
words of a turn that Lever's own end cut short are not read for videos.

One thread then opens the file, without reading it, and keeps its real path and
identity: the inode, the size and the time of its last change. A second thread
starts `crowbaros-viewer --headless` for one video at a time and asks for three
stills. Lever keeps the middle one, since a video often begins with an empty
picture. A Viewer that takes more than 22 seconds or prints more than
`MAX_STILLS_REPLY` is stopped with everything it started. The still becomes
`videos/<id>.png`, a PNG of at most 640 px and 256 KiB, kept until the thread is
deleted. The video is not copied. With no still the name and **Open in Viewer**
stay, and nothing about it holds up the reply or the end of the turn.

Stopping the turn, Stop all, archiving or deleting the thread and the end of Lever
end a still under way and start no other. Lever makes no still of a
file in its own folder of captures or under `attachments/`, by any path to it,
and never opens one.

Opening a video compares its identity and never reads the file. When there was
no video to open as the reply came, or its real path held a secret, Lever looks
again at the path the reply gave.
