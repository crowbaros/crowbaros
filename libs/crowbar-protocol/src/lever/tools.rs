// SPDX-License-Identifier: MIT
//! The names of the tools Lever serves the Agent over MCP, and how a harness
//! spells them: Lever writes them and the shell reads them, so a tool has one
//! name.

macro_rules! server_name {
    () => {
        "crowbar"
    };
}

/// The MCP server name Lever registers with every harness.
pub const MCP_SERVER_NAME: &str = server_name!();

/// What comes before a tool's name where a harness names the tool by its
/// server and an underscore, as OpenCode does and as Lever writes an act's or
/// a request's title: `crowbar_zoom`.
pub const TOOL_PREFIX: &str = concat!(server_name!(), "_");

/// What comes before a tool's name as Claude Code names an MCP tool:
/// `mcp__crowbar__zoom`.
pub const MCP_TOOL_PREFIX: &str = concat!("mcp__", server_name!(), "__");

pub const TOOL_REQUEST_SECRET: &str = "request_secret";
/// The MCP tool that asks the person to choose one of their threads for the Agent to read.
pub const TOOL_REQUEST_THREAD: &str = "request_thread";
/// The read-only MCP tool that looks up the notes of the calling thread's project.
pub const TOOL_FIND_NOTES: &str = "find_notes";
pub const TOOL_READ_PERSONAL_SKILL: &str = "read_personal_skill";
/// The MCP tool that suggests a project note, which the person keeps or not.
pub const TOOL_KEEP_NOTE: &str = "keep_note";
pub const TOOL_LIST_PROJECTS: &str = "list_projects";
pub const TOOL_UPDATE_PROJECT: &str = "update_project";
pub const TOOL_RUN_PROJECT_SCRIPT: &str = "run_project_script";
pub const TOOL_LAUNCH_THREAD: &str = "launch_thread";
pub const TOOL_DELEGATE_TARGETS: &str = "delegate_targets";
pub const TOOL_DELEGATE: &str = "delegate";
pub const TOOL_PROJECT_GOAL: &str = "project_goal";
pub const TOOL_TASK_RESULT: &str = "task_result";
pub const TOOL_TASK_MESSAGE: &str = "task_message";
pub const TOOL_TASK_MESSAGES: &str = "task_messages";
pub const TOOL_TASK_WORKSPACE: &str = "task_workspace";
pub const TOOL_CANCEL_TASK: &str = "cancel_task";
pub const TOOL_INTEGRATE_TASK: &str = "integrate_task";
pub const TOOL_REMOVE_TASK_COPIES: &str = "remove_task_copies";
pub const TOOL_SEND_THREAD: &str = "send_thread";
pub const TOOL_STOP_THREAD: &str = "stop_thread";
/// The MCP tool that makes the calling thread a project.
pub const TOOL_MAKE_PROJECT: &str = "make_project";
pub const TOOL_WORK_LIMITS: &str = "work_limits";
/// The read-only MCP tool that returns Fulcrum's full desktop state snapshot.
pub const TOOL_DESKTOP_CONTEXT: &str = "desktop_context";
/// The Fulcrum-guarded MCP tool that reads the person's clipboard.
pub const TOOL_READ_CLIPBOARD: &str = "read_clipboard";
/// The Fulcrum-guarded MCP tool that reads the person's primary selection.
pub const TOOL_READ_SELECTION: &str = "read_selection";
/// The Fulcrum-guarded MCP tool that captures one window as PNG.
pub const TOOL_CAPTURE_WINDOW: &str = "capture_window";
/// The Fulcrum-guarded MCP tool that captures one display as PNG.
pub const TOOL_CAPTURE_DISPLAY: &str = "capture_display";
/// The Fulcrum-guarded MCP tool that captures one window as PNG (computer-use naming).
pub const TOOL_CAPTURE: &str = "capture";
/// The Fulcrum-guarded MCP tool that takes an advertised window command or control act.
pub const TOOL_ACT_ON_TREE: &str = "act_on_tree";
/// The Fulcrum-guarded MCP tool that clicks inside a shared window using the Agent's pointer.
pub const TOOL_CLICK: &str = "click";
/// The Fulcrum-guarded MCP tool that double-clicks inside a shared window using the Agent's pointer.
pub const TOOL_DOUBLE_CLICK: &str = "double_click";
/// The Fulcrum-guarded MCP tool that drags between two points inside a shared window.
pub const TOOL_DRAG: &str = "drag";
/// The Fulcrum-guarded MCP tool that scrolls inside a shared window.
pub const TOOL_SCROLL: &str = "scroll";
/// The Fulcrum-guarded MCP tool that types plain UTF-8 text into a shared window.
pub const TOOL_TYPE: &str = "type";
/// The Fulcrum-guarded MCP tool that presses a named key or key chord in a shared window.
pub const TOOL_KEY: &str = "key";
/// The Fulcrum-guarded MCP tool that waits for a shared window to draw (optionally returning a capture).
pub const TOOL_WAIT: &str = "wait";
/// The Fulcrum-guarded MCP tool that captures a cropped zoomed region of a shared window.
pub const TOOL_ZOOM: &str = "zoom";
/// The Fulcrum-guarded MCP tool that reads a shared `foot` terminal window as plain text.
pub const TOOL_READ_TERMINAL: &str = "read_terminal";
/// The Fulcrum-guarded MCP tool that reads the tree of a shared window's controls (#530).
pub const TOOL_READ_TREE: &str = "read_tree";
/// The MCP tool that sets a wait that outlasts the turn, or a schedule.
pub const TOOL_SET_WAIT: &str = "set_wait";
/// The read-only MCP tool that lists the calling thread's waits that outlast their turn.
pub const TOOL_LIST_WAITS: &str = "list_waits";
/// The MCP tool that ends one of the calling thread's waits that outlast their turn.
pub const TOOL_END_WAIT: &str = "end_wait";
/// The MCP tool that runs one explicit command as root behind the person's
/// ask over the Agent's surface.
pub const TOOL_RUN_AS_ROOT: &str = "run_as_root";
/// The MCP tool that runs an ordered list of acts as root behind one ask,
/// stopping at the first that fails.
pub const TOOL_RUN_AS_ROOT_IN_ORDER: &str = "run_as_root_in_order";
/// The read-only MCP tool that reads recorded turns of a thread in Lever.
pub const TOOL_READ_THREAD: &str = "read_thread";
/// The read-only MCP tool that lists recorded threads in Lever.
pub const TOOL_LIST_THREADS: &str = "list_threads";
pub const TOOL_LIST_HARNESSES: &str = "list_harnesses";
pub const TOOL_WAIT_THREAD: &str = "wait_thread";
pub const TOOL_GENERATE_IMAGE: &str = "generate_image";
pub const TOOL_START_RECORDING: &str = "start_recording";
pub const TOOL_STOP_RECORDING: &str = "stop_recording";

pub const THREAD_LINK_PREFIX: &str = "crowbar-thread://";

pub fn thread_link(thread_id: &str, title: &str) -> Option<String> {
    if !crowbar_ipc::cgroup::is_valid_thread_cgroup_name(thread_id) {
        return None;
    }
    let mut label = String::new();
    for c in title.trim().chars().take(256) {
        if matches!(c, '\\' | '[' | ']' | '`' | '*' | '_' | '~' | '<' | '>' | '&') {
            label.push('\\');
        }
        if c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
            label.push(' ');
        } else {
            label.push(c);
        }
    }
    let label = if label.trim().is_empty() { thread_id } else { &label };
    Some(format!("[{label}]({THREAD_LINK_PREFIX}{thread_id})"))
}

/// The name of the tool Lever makes from the OS action `thing` `act`: the two words joined by an
/// underscore, with an underscore for
/// each hyphen, so `software` `search` is `software_search`.
pub fn action_tool_name(thing: &str, act: &str) -> String {
    format!("{}_{}", thing.replace('-', "_"), act.replace('-', "_"))
}

/// An OS action as it appears in the Crowbar MCP server's `tools/list` response.
pub fn action_tool_definition(
    name: &str,
    description: &str,
    input: &serde_json::Value,
    mutates: bool,
) -> serde_json::Value {
    serde_json::json!({
        "name": name,
        "description": description,
        "inputSchema": input,
        "annotations": {
            "readOnlyHint": !mutates,
            "destructiveHint": mutates,
            "idempotentHint": !mutates,
            "openWorldHint": false
        }
    })
}

/// Checks the compact JSON size of a tool array and its largest entry.
#[cfg(feature = "test-support")]
pub fn check_tool_budget(tools: &[serde_json::Value], limit: usize) -> Result<(), String> {
    const ENTRY_LIMIT: usize = 8 * 1024;
    let bytes = serde_json::to_vec(tools).map_err(|e| e.to_string())?.len();
    let mut sizes = Vec::with_capacity(tools.len());
    for tool in tools {
        let name = tool["name"].as_str().ok_or("Missing tool name")?;
        sizes.push((tool.to_string().len(), name));
    }
    sizes.sort_unstable_by_key(|&(size, name)| (std::cmp::Reverse(size), name));
    let largest = sizes
        .iter()
        .take(5)
        .map(|(size, name)| format!("{name} ({size} bytes)"))
        .collect::<Vec<_>>()
        .join(", ");
    let count = tools.len();
    let report = format!(
        "{count} MCP tools use {bytes} bytes of {limit}. The limit per tool is {ENTRY_LIMIT} bytes. The largest are {largest}."
    );
    if bytes > limit || sizes.first().is_some_and(|&(size, _)| size > ENTRY_LIMIT) {
        return Err(format!(
            "{report} Shorten tool and input field descriptions. Keep the argument constraints."
        ));
    }
    println!("{report}");
    Ok(())
}

/// A request for a personal dictionary change can show its word while waiting.
/// Its input stays out of saved requests and acts, including imported history.
pub fn is_personal_word_action(title: &str) -> bool {
    let Some(last) = title.split_whitespace().next_back() else {
        return false;
    };
    let last = last.to_ascii_lowercase();
    ["spelling_add", "spelling_remove"]
        .iter()
        .any(|&tool| last == tool || names_tool(&last, tool))
}

/// A tool's name with [`TOOL_PREFIX`] before it, as Lever writes it in an
/// act's or a request's title.
pub fn prefixed_tool_name(tool: &str) -> String {
    format!("{TOOL_PREFIX}{tool}")
}

/// The bare name of the tool `spelling` names with [`MCP_TOOL_PREFIX`] or
/// [`TOOL_PREFIX`] before it, or `None` when it begins with neither. It
/// compares as written: a reader that takes any case gives it lower case.
pub fn bare_tool_name(spelling: &str) -> Option<&str> {
    spelling
        .strip_prefix(MCP_TOOL_PREFIX)
        .or_else(|| spelling.strip_prefix(TOOL_PREFIX))
}

/// Whether `spelling` is `tool` with the server's name before it, in any
/// way a harness writes one: [`MCP_TOOL_PREFIX`] then the tool, or the
/// server's name, one or more of `_`, `:`, `/`, `.`, `-`, and a space, then
/// the tool. The bare name alone is not one. It compares as written: a
/// reader that takes any case gives it lower case.
pub fn names_tool(spelling: &str, tool: &str) -> bool {
    spelling.strip_prefix(MCP_TOOL_PREFIX) == Some(tool)
        || spelling
            .strip_prefix(MCP_SERVER_NAME)
            .and_then(|rest| rest.strip_suffix(tool))
            .is_some_and(|sep| !sep.is_empty() && sep.chars().all(|c| matches!(c, '_' | ':' | '/' | '.' | '-' | ' ')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_and_its_prefixes_are_spelled_as_harnesses_spell_them() {
        assert_eq!(MCP_SERVER_NAME, "crowbar");
        assert_eq!(TOOL_PREFIX, "crowbar_");
        assert_eq!(MCP_TOOL_PREFIX, "mcp__crowbar__");
    }

    #[test]
    fn a_built_in_tool_keeps_the_name_harnesses_were_given() {
        let names = [
            (TOOL_LIST_PROJECTS, "list_projects"),
            (TOOL_UPDATE_PROJECT, "update_project"),
            (TOOL_RUN_PROJECT_SCRIPT, "run_project_script"),
            (TOOL_LAUNCH_THREAD, "launch_thread"),
            (TOOL_DELEGATE_TARGETS, "delegate_targets"),
            (TOOL_PROJECT_GOAL, "project_goal"),
            (TOOL_DELEGATE, "delegate"),
            (TOOL_TASK_RESULT, "task_result"),
            (TOOL_TASK_MESSAGE, "task_message"),
            (TOOL_TASK_MESSAGES, "task_messages"),
            (TOOL_TASK_WORKSPACE, "task_workspace"),
            (TOOL_CANCEL_TASK, "cancel_task"),
            (TOOL_INTEGRATE_TASK, "integrate_task"),
            (TOOL_REMOVE_TASK_COPIES, "remove_task_copies"),
            (TOOL_SEND_THREAD, "send_thread"),
            (TOOL_STOP_THREAD, "stop_thread"),
            (TOOL_MAKE_PROJECT, "make_project"),
            (TOOL_WORK_LIMITS, "work_limits"),
            (TOOL_DESKTOP_CONTEXT, "desktop_context"),
            (TOOL_READ_CLIPBOARD, "read_clipboard"),
            (TOOL_READ_SELECTION, "read_selection"),
            (TOOL_CAPTURE_WINDOW, "capture_window"),
            (TOOL_CAPTURE_DISPLAY, "capture_display"),
            (TOOL_CAPTURE, "capture"),
            (TOOL_ACT_ON_TREE, "act_on_tree"),
            (TOOL_CLICK, "click"),
            (TOOL_DOUBLE_CLICK, "double_click"),
            (TOOL_DRAG, "drag"),
            (TOOL_SCROLL, "scroll"),
            (TOOL_TYPE, "type"),
            (TOOL_KEY, "key"),
            (TOOL_WAIT, "wait"),
            (TOOL_ZOOM, "zoom"),
            (TOOL_READ_TERMINAL, "read_terminal"),
            (TOOL_READ_TREE, "read_tree"),
            (TOOL_SET_WAIT, "set_wait"),
            (TOOL_LIST_WAITS, "list_waits"),
            (TOOL_END_WAIT, "end_wait"),
            (TOOL_RUN_AS_ROOT, "run_as_root"),
            (TOOL_RUN_AS_ROOT_IN_ORDER, "run_as_root_in_order"),
            (TOOL_READ_THREAD, "read_thread"),
            (TOOL_LIST_THREADS, "list_threads"),
            (TOOL_REQUEST_THREAD, "request_thread"),
            (TOOL_FIND_NOTES, "find_notes"),
            (TOOL_READ_PERSONAL_SKILL, "read_personal_skill"),
            (TOOL_KEEP_NOTE, "keep_note"),
            (TOOL_WAIT_THREAD, "wait_thread"),
            (TOOL_GENERATE_IMAGE, "generate_image"),
            (TOOL_START_RECORDING, "start_recording"),
            (TOOL_STOP_RECORDING, "stop_recording"),
            (TOOL_LIST_HARNESSES, "list_harnesses"),
        ];
        for (name, expected) in names {
            assert_eq!(name, expected);
        }
    }

    #[test]
    fn thread_links_keep_the_destination_separate_from_a_markdown_title() {
        assert_eq!(
            thread_link("t-one", "A]([another]\\\nB").unwrap(),
            r"[A\](\[another\]\\ B](crowbar-thread://t-one)"
        );
        assert_eq!(thread_link("t-one", "  ").unwrap(), "[t-one](crowbar-thread://t-one)");
        assert!(thread_link("t-one) [fake](https://example.org", "Title").is_none());
    }

    #[test]
    fn an_actions_tool_name_joins_its_words_with_underscores_for_hyphens() {
        assert_eq!(action_tool_name("apps", "start"), "apps_start");
        assert_eq!(action_tool_name("software", "search"), "software_search");
        assert_eq!(action_tool_name("night-light", "set"), "night_light_set");
        assert_eq!(
            action_tool_name("windows", "move-to-workspace"),
            "windows_move_to_workspace"
        );
        assert_eq!(action_tool_name("a-b", "c-d-e"), "a_b_c_d_e");
    }

    #[test]
    fn a_prefixed_tool_name_is_the_title_lever_writes() {
        assert_eq!(prefixed_tool_name(TOOL_READ_CLIPBOARD), "crowbar_read_clipboard");
        assert_eq!(prefixed_tool_name("apps_start"), "crowbar_apps_start");
        assert_eq!(prefixed_tool_name("*"), "crowbar_*");
        assert_eq!(
            bare_tool_name(&prefixed_tool_name(TOOL_ZOOM)),
            Some(TOOL_ZOOM),
            "what Lever writes is read back"
        );
    }

    #[test]
    fn a_bare_tool_name_is_what_follows_either_prefix() {
        assert_eq!(bare_tool_name("crowbar_apps_start"), Some("apps_start"));
        assert_eq!(bare_tool_name("mcp__crowbar__apps_start"), Some("apps_start"));
        assert_eq!(bare_tool_name("crowbar_desktop_context"), Some("desktop_context"));
        assert_eq!(bare_tool_name("mcp__crowbar__run_as_root"), Some("run_as_root"));
        assert_eq!(bare_tool_name("crowbar_"), Some(""));
        assert_eq!(bare_tool_name("mcp__crowbar__"), Some(""));
        assert_eq!(bare_tool_name("crowbar__apps_start"), Some("_apps_start"));
    }

    #[test]
    fn a_bare_tool_name_takes_no_other_spelling() {
        for spelling in [
            "",
            "apps_start",
            "crowbar",
            "crowbar:apps_start",
            "crowbar.apps_start",
            "crowbar-apps_start",
            "crowbar apps_start",
            "Crowbar_apps_start",
            "MCP__CROWBAR__apps_start",
            "mcp__other__apps_start",
            "mcp_crowbar_apps_start",
            " crowbar_apps_start",
        ] {
            assert_eq!(bare_tool_name(spelling), None, "{spelling:?}");
        }
    }

    #[test]
    fn a_tool_is_named_with_the_servers_name_before_it() {
        for spelling in [
            "crowbar_read_clipboard",
            "mcp__crowbar__read_clipboard",
            "crowbar:read_clipboard",
            "crowbar/read_clipboard",
            "crowbar.read_clipboard",
            "crowbar-read_clipboard",
            "crowbar read_clipboard",
            "crowbar__read_clipboard",
            "crowbar: read_clipboard",
        ] {
            assert!(names_tool(spelling, TOOL_READ_CLIPBOARD), "{spelling:?}");
        }
    }

    #[test]
    fn a_tool_is_not_named_bare_or_by_another_server_or_tool() {
        for spelling in [
            "",
            "read_clipboard",
            "crowbarread_clipboard",
            "crowbar",
            "crowbar_",
            "mcp__crowbar__",
            "crowbar_read_clipboard_now",
            "crowbar_xread_clipboard",
            "crowbar_my_read_clipboard",
            "mcp__crowbar__my_read_clipboard",
            "mcp__other__read_clipboard",
            "other_read_clipboard",
            "Crowbar_read_clipboard",
            "crowbar_Read_Clipboard",
            " crowbar_read_clipboard",
            "crowbar_read_clipboard ",
            "crowbar_read_selection",
        ] {
            assert!(!names_tool(spelling, TOOL_READ_CLIPBOARD), "{spelling:?}");
        }
    }

    #[test]
    fn a_tool_whose_name_ends_anothers_is_told_apart() {
        assert!(names_tool("crowbar_capture", TOOL_CAPTURE));
        assert!(!names_tool("crowbar_capture_window", TOOL_CAPTURE));
        assert!(names_tool("crowbar_capture_window", TOOL_CAPTURE_WINDOW));
        assert!(!names_tool("crowbar_double_click", TOOL_CLICK));
        assert!(names_tool("crowbar_double_click", TOOL_DOUBLE_CLICK));
        assert!(names_tool("mcp__crowbar__wait", TOOL_WAIT));
        assert!(!names_tool("mcp__crowbar__set_wait", TOOL_WAIT));
        assert!(!names_tool("crowbar_set_wait", TOOL_WAIT));
        assert!(!names_tool("wait", TOOL_WAIT));
    }
}
