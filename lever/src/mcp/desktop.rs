use super::{
    TOOL_CAPTURE, TOOL_CAPTURE_WINDOW, TOOL_CLICK, TOOL_DESKTOP_CONTEXT, TOOL_DOUBLE_CLICK, TOOL_DRAG, TOOL_KEY,
    TOOL_READ_TREE, TOOL_SCROLL, TOOL_TYPE, TOOL_WAIT, TOOL_ZOOM,
};
use serde_json::{Value, json};

pub(crate) fn start_tool() -> String {
    crowbar_protocol::lever::action_tool_name("apps", "start")
}

const EVENTS: [&str; 4] = ["window_opened", "window_closed", "window_drawn", "process_exited"];
const TOOLS: &[(&str, &str)] = &[
    (
        TOOL_DESKTOP_CONTEXT,
        "List only this task’s windows and whether the desktop is locked.",
    ),
    (
        TOOL_CAPTURE,
        "Capture one of this task’s windows for inspection or pointer coordinates.",
    ),
    (TOOL_CAPTURE_WINDOW, "Alias for capture in this task’s windows."),
    (
        TOOL_READ_TREE,
        "Inspect up to 600 controls and their coordinates in this task’s window.",
    ),
    (TOOL_CLICK, "Click once at capture coordinates in this task’s window."),
    (
        TOOL_DOUBLE_CLICK,
        "Double-click at capture coordinates in this task’s window.",
    ),
    (TOOL_DRAG, "Drag between capture coordinates in this task’s window."),
    (TOOL_SCROLL, "Scroll in this task’s window."),
    (TOOL_TYPE, "Type in this task’s window."),
    (TOOL_KEY, "Send a key or chord to this task’s window."),
    (TOOL_ZOOM, "Inspect part of this task’s window at capture coordinates."),
    (
        TOOL_WAIT,
        "Wait in this turn for this task’s window or process. Returns the event or timed_out.",
    ),
];

pub(crate) fn definitions(mut start: Value) -> Vec<Value> {
    let mut tools = Vec::new();
    if let Value::Array(builtins) = super::tool_definitions() {
        for mut tool in builtins {
            let Some((name, description)) = TOOLS.iter().find(|(name, _)| tool["name"] == *name) else {
                continue;
            };
            tool["description"] = json!(description);
            if *name == TOOL_WAIT {
                let properties = &mut tool["inputSchema"]["properties"];
                properties["on"]["enum"] = json!(EVENTS);
                if let Some(properties) = properties.as_object_mut() {
                    properties.retain(|key, _| !matches!(key.as_str(), "app" | "service" | "path"));
                }
            }
            tools.push(tool);
        }
    }
    start["description"] = json!(
        "Open an installed app by desktop entry ID in this task’s workspace. Wait for its window before using it."
    );
    start["inputSchema"] = json!({"type":"object","properties":{
            "id":{"type":"string","minLength":1},
            "for":{"type":"string","enum":["agent"]}
        },"required":["id"],"additionalProperties":false});
    tools.push(start);
    tools
}

pub(crate) fn verified_tools(tools: &Value) -> bool {
    tools.as_object().is_some_and(|entries| {
        entries.len() == TOOLS.len() + 1
            && TOOLS
                .iter()
                .map(|(name, _)| *name)
                .chain([start_tool().as_str()])
                .all(|name| entries.get(name).is_some_and(|value| value["name"] == name))
    })
}

pub(crate) fn window<'a>(tool: &str, arguments: &'a Value) -> Result<Option<&'a str>, &'static str> {
    if tool == start_tool() {
        return if arguments.as_object().is_some_and(|args| {
            args.keys().all(|key| matches!(key.as_str(), "id" | "for"))
                && args.get("for").is_none_or(|v| v == "agent")
                && args
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| !id.trim().is_empty())
        }) {
            Ok(None)
        } else {
            Err("Open an app by ID in this task’s workspace. Omit files, links and other launch options.")
        };
    }
    if !TOOLS.iter().any(|(name, _)| *name == tool) {
        return Err("This desktop task can only open and use its own windows and wait for its own work.");
    }
    if tool == TOOL_DESKTOP_CONTEXT {
        return Ok(None);
    }
    if tool == TOOL_WAIT {
        match arguments.get("on") {
            None => {}
            Some(Value::String(event)) if EVENTS.contains(&event.as_str()) => {
                if event != "window_drawn" {
                    return Ok(None);
                }
            }
            _ => return Err("Wait for one of this task’s windows or processes."),
        }
    }
    arguments
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(Some)
        .ok_or("Choose a window from this task’s desktop context.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_desktop_tool_set_is_advertised_and_accepted() {
        let mut by_name = serde_json::Map::new();
        for tool in definitions(json!({"name":start_tool()})) {
            let name = tool["name"].as_str().unwrap().to_owned();
            assert!(window(&name, &json!({"id":"0x1"})).is_ok(), "{name}");
            if name == TOOL_WAIT {
                let options = &tool["inputSchema"]["properties"];
                assert_eq!(options["on"]["enum"], json!(EVENTS));
                assert!(options.get("service").is_none() && options.get("path").is_none());
            }
            assert!(by_name.insert(name, tool).is_none());
        }
        for tool in super::super::tool_definitions()
            .as_array()
            .unwrap()
            .iter()
            .cloned()
            .chain(super::super::review_tool_definitions())
        {
            let name = tool["name"].as_str().unwrap();
            assert_eq!(
                window(name, &json!({"id":"0x1"})).is_ok(),
                by_name.contains_key(name),
                "{name}"
            );
        }
        for denied in [
            "run_as_root",
            "delegate",
            "launch_thread",
            "set_wait",
            "read_clipboard",
            "capture_display",
            "apps_list",
            "request_secret",
            "start_recording",
            "stop_recording",
            "task_message",
            "task_messages",
            "unknown",
        ] {
            assert!(window(denied, &json!({"id":"0x1"})).is_err(), "{denied}");
        }
        let mut ready = Value::Object(by_name);
        assert!(verified_tools(&ready));
        ready["other"] = json!({"name":"other"});
        assert!(!verified_tools(&ready));
        ready.as_object_mut().unwrap().remove(&start_tool());
        assert!(!verified_tools(&ready));
    }

    #[test]
    fn desktop_can_only_start_its_own_app_and_wait_for_its_own_work() {
        for args in [json!({"id":"demo"}), json!({"id":"demo","for":"agent"})] {
            assert_eq!(window(&start_tool(), &args), Ok(None));
        }
        for args in [
            json!({"id":"demo","for":"person"}),
            json!({"id":"demo","for":null}),
            json!({"id":"demo","files":[]}),
            json!({"id":"demo","link":"example.org"}),
            json!({}),
        ] {
            assert!(window(&start_tool(), &args).is_err());
        }
        for event in [
            "file_changed",
            "service_started",
            "service_failed",
            "notification_arrived",
            "unknown",
        ] {
            assert!(window(TOOL_WAIT, &json!({"on":event})).is_err());
        }
        assert_eq!(window(TOOL_WAIT, &json!({"id":"0x3"})), Ok(Some("0x3")));
        assert_eq!(
            window(TOOL_WAIT, &json!({"on":"window_drawn","id":"0x3"})),
            Ok(Some("0x3"))
        );
        assert!(window(TOOL_WAIT, &json!({"on":"window_drawn"})).is_err());
    }
}
