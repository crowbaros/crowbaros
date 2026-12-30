use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use super::{MAX_FRAME, error_reply, ok_reply};
use crate::{
    State,
    event_loop::TimerKey,
    json::{Value, parse_object, quote},
    lock::LOCK_SHOWN_WITHIN,
    model::{
        identity_check::CheckWords,
        ids::{SurfaceId, parse_window_id, window_id},
        layer::ScreenshotOutput,
        window_placement::{AppRule, Placement, WindowPlacementConfig},
        workspaces::WORKSPACES,
    },
};

mod displays;
mod previews;

const MAX_APP_BYTES: usize = 20;
const MAX_SENTENCE_BYTES: usize = 512;

fn check_words(mut fields: BTreeMap<String, Value>) -> Result<CheckWords, String> {
    let mut take = |field: &str, most: usize| match fields.remove(field) {
        None => Ok(None),
        Some(Value::String(words)) if !words.is_empty() && words.len() <= most => Ok(Some(words)),
        Some(_) => Err(format!("{field} is a string of 1 to {most} bytes")),
    };
    let words = CheckWords {
        app: take("app", MAX_APP_BYTES)?.ok_or("check names its app")?,
        sentence: take("sentence", MAX_SENTENCE_BYTES)?.ok_or("check has a sentence")?,
        says: take("says", MAX_FRAME)?,
    };
    match fields.keys().next() {
        Some(field) => Err(format!("check takes no field {field:?}")),
        None => Ok(words),
    }
}

fn replied(result: Result<(), String>) -> String {
    result.map_or_else(|message| error_reply(&message), |()| ok_reply())
}

impl State {
    /// A request on the unlock authority's connection: `lock`, `unlock`, one
    /// of an identity check's, or what a client's program is. `None` while its
    /// reply waits for the person, or for the next program to ask about.
    pub(super) fn authority_request(&mut self, id: u64, request: &str) -> Option<String> {
        let mut request = match parse_object(request) {
            Ok(request) => request,
            Err(error) => return Some(error_reply(&format!("not a request: {error}"))),
        };
        let Some(Value::String(op)) = request.remove("op") else {
            return Some(error_reply("a request names its op"));
        };
        let result = match op.as_str() {
            "check" => check_words(request).and_then(|words| self.open_identity_check(id, words)),
            "program" => match (request.remove("person_only"), request.is_empty()) {
                (Some(Value::Bool(person_only)), true) => self.program_told(id, person_only).map(|the_persons| {
                    if let Some(client) = the_persons {
                        self.agent_input_client_is_the_persons(client);
                    }
                }),
                _ => Err("program says person_only, true or false, and nothing else".into()),
            },
            _ if !request.is_empty() => Err(format!("{op} is a request's op, and nothing else")),
            "tell_programs" => {
                self.authority_tells_programs(id);
                Ok(())
            }
            "check_again" => self.identity_check_was_wrong(id),
            "check_passed" => return Some(replied(self.identity_check_passed(id))),
            "lock" => {
                self.lock("authority");
                self.hold_until_lock_shown(id);
                return Some(ok_reply());
            }
            "unlock" => {
                self.unlock();
                return Some(ok_reply());
            }
            _ => Err(format!(
                "the unlock authority may lock, unlock, check who the person is, and tell programs, and not {op:?}"
            )),
        };
        result.err().map(|message| error_reply(&message))
    }

    pub(super) fn control_request(&mut self, id: u64, message: &str) -> String {
        let request = match parse_object(message) {
            Ok(request) => request,
            Err(error) => return error_reply(&format!("not a request: {error}")),
        };
        let op = match request.get("op") {
            Some(Value::String(op)) => op.clone(),
            _ => return error_reply("a request names its op"),
        };
        let only = |fields: &[&str], request: &BTreeMap<String, Value>| -> Result<(), String> {
            match request
                .keys()
                .find(|key| *key != "op" && !fields.contains(&key.as_str()))
            {
                Some(key) => Err(format!("{op} takes no field {key:?}")),
                None => Ok(()),
            }
        };
        let result = match op.as_str() {
            "prepare_screenshot" => only(&[], &request).and_then(|()| self.prepare_screenshot()),
            "snapshot" => only(&[], &request).map(|()| self.snapshot_reply()),
            "clipboard_start" => only(&[], &request).map(|()| {
                self.clipboard_start(id);
                ok_reply()
            }),
            "clipboard_history" => only(&[], &request).map(|()| self.clipboard_history()),
            "clipboard_clear" => only(&[], &request).map(|()| {
                self.clear_clipboard_history();
                ok_reply()
            }),
            "focus_workspace" => only(&["id"], &request).and_then(|()| match request.get("id") {
                Some(Value::Number(id)) if (1..=i64::from(WORKSPACES)).contains(id) => {
                    self.show_workspace(*id as u32);
                    Ok(ok_reply())
                }
                _ => Err(format!("a workspace is a number from 1 to {WORKSPACES}")),
            }),
            "show_agent_workspace" => only(&["thread"], &request).and_then(|()| match request.get("thread") {
                Some(Value::String(thread)) => self
                    .show_agent_workspace(thread)
                    .map(|()| ok_reply())
                    .map_err(str::to_string),
                _ => Err("thread must be a thread's ID".to_string()),
            }),
            "open_workspace_preview" => only(&["preview", "thread", "window"], &request)
                .and_then(|()| self.open_workspace_preview(id, &request)),
            "workspace_preview_area" => only(&["preview", "x", "y", "width", "height"], &request)
                .and_then(|()| self.workspace_preview_area(id, &request)),
            "workspace_preview" => only(&["preview", "width"], &request)
                .and_then(|()| self.workspace_preview(id, &request)),
            "close_workspace_preview" => only(&["preview"], &request)
                .and_then(|()| self.close_workspace_preview(id, &request)),
            "arrange_agent_workspace" => only(&["action", "thread", "window", "workspace", "visiting"], &request)
                .and_then(|()| {
                    let text = |field: &str| match request.get(field) {
                        Some(Value::String(value)) => Ok(Some(value.as_str())),
                        Some(Value::Null) => Ok(None),
                        _ => Err(format!("{field} must be a string or null")),
                    };
                    let Some(Value::Number(workspace)) = request.get("workspace") else {
                        return Err("a numbered workspace is required".into());
                    };
                    self.arrange_from_drawer(
                        text("action")?.ok_or("an action is required")?,
                        text("thread")?.ok_or("a thread is required")?,
                        text("window")?,
                        u32::try_from(*workspace).map_err(|_| "invalid workspace")?,
                        text("visiting")?,
                    ).map(|()| ok_reply()).map_err(str::to_string)
                }),
            "thread_title" => only(&["thread", "title"], &request).and_then(|()| {
                match (request.get("thread"), request.get("title")) {
                    (Some(Value::String(thread)), Some(Value::String(title))) => {
                        self.set_thread_title(thread, title).map(|()| ok_reply())
                    }
                    _ => Err("thread_title takes a thread's ID and its title".to_string()),
                }
            }),
            "move_window" => only(&["id", "workspace"], &request).and_then(|()| {
                let surface = self.control_window_argument(&request)?;
                match request.get("workspace") {
                    Some(Value::Number(workspace)) if (1..=i64::from(WORKSPACES)).contains(workspace) => {
                        self.move_to_workspace(surface, *workspace as u32);
                        Ok(ok_reply())
                    }
                    _ => Err(format!("a workspace is a number from 1 to {WORKSPACES}")),
                }
            }),
            "return_window" => only(&["id"], &request).and_then(|()| {
                let surface = self.control_window_argument(&request)?;
                self.return_window(surface).map(|()| ok_reply()).map_err(str::to_string)
            }),
            "close_window" => only(&["id"], &request).and_then(|()| {
                let surface = self.control_window_argument(&request)?;
                self.press_close(surface);
                Ok(ok_reply())
            }),
            "window_icon" => only(&["id", "rgba"], &request).and_then(|()| {
                let surface = self.control_window_id(&request)?;
                let Some(Value::String(text)) = request.get("rgba") else {
                    return Err("missing icon".into());
                };
                let icon = if text.is_empty() {
                    self.frame_icon(&self.xdg_surface(surface).ok_or("missing window")?.toplevel.app_id)
                } else {
                    crate::model::icons::Icon::decode(text).ok_or("invalid icon")?
                };
                self.set_frame_icon(surface, icon);
                Ok(ok_reply())
            }),
            "minimize_window" => only(&["id"], &request).and_then(|()| {
                if self.locked() {
                    return Err("the desktop is locked".to_string());
                }
                let surface = self.control_window_id(&request)?;
                self.minimize_window(surface);
                Ok(ok_reply())
            }),
            "follow_window" => only(&["id"], &request).and_then(|()| {
                let window = match request.get("id") {
                    Some(Value::Null) => None,
                    _ => Some(self.control_window_id(&request)?),
                };
                if let Some(connection) = self.controls.connection_mut(id) {
                    connection.follows = window.map(|window| (window, None));
                }
                Ok(ok_reply())
            }),
            "focus_window" => only(&["id"], &request).and_then(|()| {
                let surface = self.control_window_id(&request)?;
                self.focus_window(surface);
                Ok(ok_reply())
            }),
            "focus_agent" => only(&[], &request)
                .and_then(|()| self.focus_agent())
                .map(|()| ok_reply()),
            "unfocus_agent" => only(&[], &request)
                .and_then(|()| self.unfocus_agent())
                .map(|()| ok_reply()),
            "grant_share" => only(&["thread", "kind", "scope", "target", "token", "recording"], &request)
                .and_then(|()| self.control_grant_share(&request))
                .map(|()| ok_reply()),
            "grant_shares" => only(
                &[
                    "thread",
                    "clipboard_scope",
                    "clipboard_token",
                    "visual_kind",
                    "visual_target",
                    "visual_scope",
                    "visual_token",
                    "recording",
                    "desktop_sound_scope",
                    "desktop_sound_token",
                    "use_kind",
                    "use_target",
                    "use_scope",
                    "use_token",
                ],
                &request,
            )
            .and_then(|()| self.control_grant_shares(&request))
            .map(|()| ok_reply()),
            "revoke_share" => only(&["thread", "kind", "target", "token"], &request)
                .and_then(|()| self.control_revoke_share(&request))
                .map(|()| ok_reply()),
            "bind_share" => only(&["from", "thread"], &request)
                .and_then(|()| self.control_bind_share(&request))
                .map(|()| ok_reply()),
            "list_shares" => only(&[], &request).map(|()| self.control_list_shares_reply()),
            "ask_yolo_mode" => only(&["duration"], &request)
                .and_then(|()| self.control_ask_yolo_mode(&request))
                .map(|()| ok_reply()),
            "yolo_mode_off" => only(&[], &request).map(|()| {
                self.yolo_mode_off();
                ok_reply()
            }),
            "ask_root_allowance" => only(&["thread"], &request)
                .and_then(|()| self.control_ask_root_allowance(&request))
                .map(|()| ok_reply()),
            "end_root_allowance" => only(&["thread"], &request)
                .and_then(|()| self.control_end_root_allowance(&request))
                .map(|()| ok_reply()),
            "stop_agent" => only(&[], &request).map(|()| {
                self.stop_all_agent_input();
                ok_reply()
            }),
            "resume_agent" => only(&[], &request)
                .and_then(|()| self.resume_agent_input())
                .map(|()| ok_reply()),
            "frame_capabilities" => only(&[], &request).map(|()| {
                r#"{"reply":"frame_capabilities","version":1,"blur":false,"shadows":true,"icons":true,"cursor":true,"agent":true}"#.into()
            }),
            "set_frame_style" => only(
                &[
                    "version",
                    "focused",
                    "unfocused",
                    "background",
                    "agent",
                    "border",
                    "radius",
                    "shadow",
                    "opacity",
                    "icons",
                    "cursor_family",
                    "cursor_size",
                ],
                &request,
            )
            .and_then(|()| {
                let frames = frame_theme(&request)?;
                let cursor = cursor_style(&request)?;
                self.set_frames(frames);
                self.set_cursor_style(cursor);
                Ok(ok_reply())
            }),
            "set_theme" => only(&["focused", "unfocused", "background"], &request).and_then(|()| {
                self.set_theme_colors(theme_colors(&request)?);
                Ok(ok_reply())
            }),
            "outputs" => only(&[], &request).map(|()| self.outputs_reply()),
            "start_screensaver" => only(&[], &request)
                .and_then(|()| self.start_screensaver().map_err(str::to_owned))
                .map(|()| ok_reply()),
            "lock" => only(&[], &request).map(|()| {
                self.lock("shell");
                self.hold_until_lock_shown(id);
                ok_reply()
            }),
            "unlock" => only(&[], &request).and_then(|()| {
                if self.controls.has_authority() {
                    return Err("the shell's word is not enough: the unlock authority unlocks".into());
                }
                self.unlock();
                Ok(ok_reply())
            }),
            "launching" => only(&[], &request)
                .and_then(|()| self.announce_launch())
                .map(|token| format!(r#"{{"reply":"launching","token":{}}}"#, quote(&token))),
            "configure_output" => only(&["name", "width", "height", "refresh", "x", "y", "scale"], &request)
                .and_then(|()| self.configure_output(&request))
                .map(|()| ok_reply()),
            "trial_output" => only(&["name", "width", "height", "refresh"], &request)
                .and_then(|()| self.trial_output(&request, Duration::from_secs(15))),
            "confirm_output" | "revert_output" => only(&["name", "deadline_ns"], &request)
                .and_then(|()| self.decide_output_trial(&request, op == "confirm_output"))
                .map(|()| ok_reply()),
            "input_config" => only(&[], &request).map(|()| self.input_config_reply()),
            "configure_input" => only(
                &[
                    "layout",
                    "repeat_rate",
                    "repeat_delay",
                    "pointer_speed",
                    "natural_scroll",
                ],
                &request,
            )
            .and_then(|()| self.configure_input(&request))
            .map(|()| ok_reply()),
            "power_config" => only(&[], &request).map(|()| self.power_config_reply()),
            "configure_power" => only(&["lock_after_secs", "suspend_after_secs"], &request)
                .and_then(|()| self.configure_power_request(&request))
                .map(|()| ok_reply()),
            "window_placement_config" => only(&[], &request).map(|()| self.window_placement_reply()),
            "configure_window_default" => only(
                &["clear", "x_bp", "y_bp", "width_bp", "height_bp", "apply_size"],
                &request,
            )
            .and_then(|()| self.configure_window_default(&request))
            .map(|()| ok_reply()),
            "configure_window_app" => only(
                &["app_id", "mode", "x_bp", "y_bp", "width_bp", "height_bp", "apply_size"],
                &request,
            )
            .and_then(|()| self.configure_window_app(&request))
            .map(|()| ok_reply()),
            "clear_window_placement" => only(&["app_id", "all"], &request)
                .and_then(|()| self.clear_window_placement(&request))
                .map(|()| ok_reply()),
            _ => Err(format!("no op {op:?}")),
        };
        result.unwrap_or_else(|message| error_reply(&message))
    }

    /// A connection asked to lock: until every display shows the session
    /// locked, or [`LOCK_SHOWN_WITHIN`] has passed, it hears nothing more,
    /// starting with this request's reply (see `lock.rs`).
    fn hold_until_lock_shown(&mut self, id: u64) {
        if self.lock_shown() {
            return;
        }
        let Some(connection) = self.controls.connection(id) else {
            return;
        };
        if connection.held.is_some() {
            return;
        }
        let timer = self
            .event_loop
            .set_timer(Instant::now() + LOCK_SHOWN_WITHIN, TimerKey::LockShown(id));
        if let Some(connection) = self.controls.connection_mut(id) {
            connection.held = Some((Vec::new(), timer));
        }
    }

    fn control_window_id(&self, request: &BTreeMap<String, Value>) -> Result<SurfaceId, String> {
        match request.get("id") {
            Some(Value::String(id)) => parse_window_id(id),
            _ => None,
        }
        .filter(|surface| self.window_stack().iter().any(|window| window.surface == *surface))
        .ok_or_else(|| "no such window".to_string())
    }

    /// The app's window a request's `id` names, or why not.
    fn control_window_argument(&self, request: &BTreeMap<String, Value>) -> Result<SurfaceId, String> {
        if self.locked() {
            return Err("the desktop is locked".to_string());
        }
        let surface = self.control_window_id(request)?;
        if self.is_agent_window(surface) {
            return Err("no such window".to_string());
        }
        Ok(surface)
    }

    /// Pin the new overlay to the captured output even if the pointer moves
    /// before the frame arrives. Windows are in front-to-back hit-test order.
    fn prepare_screenshot(&mut self) -> Result<String, String> {
        if self.locked() {
            return Err("desktop locked".into());
        }
        let number = self.output_for_new_window().ok_or("no display")?;
        let output = self
            .outputs
            .iter()
            .find(|o| o.number == number)
            .ok_or("display disconnected")?;
        let bounds = output.rect();
        let (windows, window_ids): (Vec<_>, Vec<_>) = self
            .window_stack()
            .iter()
            .rev()
            .filter(|w| w.workspace == self.workspace_on_output(number) && !w.minimized)
            .map(|w| (w.surface, self.window_rect(w).intersection(&bounds)))
            .filter(|(_, r)| !r.is_empty())
            .map(|(surface, r)| {
                (
                    format!("[{},{},{},{}]", r.x - bounds.x, r.y - bounds.y, r.width, r.height),
                    quote(&window_id(surface)),
                )
            })
            .unzip();
        let pointer = self.pointer_at();
        let x = pointer.0 - f64::from(bounds.x);
        let y = pointer.1 - f64::from(bounds.y);
        self.screenshot_output = Some(ScreenshotOutput::Capture(number, Instant::now()));
        Ok(format!(
            r#"{{"reply":"screenshot","output":{},"width":{},"height":{},"scale_120":{},"pointer":[{x},{y}],"windows":[{}],"window_ids":[{}]}}"#,
            quote(&output.name),
            bounds.width,
            bounds.height,
            output.scale_120,
            windows.join(","),
            window_ids.join(",")
        ))
    }

    /// The `window_bounds` event of a window, and whether it is still there.
    pub(super) fn window_bounds_event(&self, window: SurfaceId) -> (String, bool) {
        let place = self
            .window_stack()
            .iter()
            .find(|held| held.surface == window)
            .and_then(|held| {
                let number = self.display_of_window(window)?;
                let output = self.outputs.iter().find(|output| output.number == number)?;
                Some((self.window_rect(held), output))
            });
        let there = self.window_stack().iter().any(|held| held.surface == window);
        let (name, bounds) = place.map_or(("", "null".to_string()), |(rect, output)| {
            let (x, y) = (rect.x - output.position.0, rect.y - output.position.1);
            (
                output.name.as_str(),
                format!("[{x},{y},{},{}]", rect.width, rect.height),
            )
        });
        let displays: Vec<String> = self
            .outputs
            .iter()
            .map(|output| {
                let crate::geometry::Rect { x, y, width, height } = output.rect();
                format!(
                    r#"{{"output":{},"bounds":[{x},{y},{width},{height}]}}"#,
                    quote(&output.name)
                )
            })
            .collect();
        let event = format!(
            r#"{{"event":"window_bounds","id":{},"output":{},"bounds":{bounds},"displays":[{}]}}"#,
            quote(&window_id(window)),
            quote(name),
            displays.join(",")
        );
        (event, there)
    }

    fn snapshot_reply(&self) -> String {
        format!("{{\"reply\":\"snapshot\",{}}}", self.snapshot_fields())
    }

    /// The snapshot's fields, as the reply and the event carry them.
    pub(super) fn snapshot_fields(&self) -> String {
        let active = self
            .keyboard_focus_surface()
            .map(|focus| self.root_of(focus))
            .filter(|root| {
                self.window_stack()
                    .iter()
                    .any(|window| window.surface == *root && self.window_is_shown(window.surface))
            })
            .map_or_else(|| "null".to_string(), |root| quote(&window_id(root)));
        let focus = self
            .desktop_keyboard_focus()
            .and_then(|focus| self.window_of_focus(focus));
        let windows: Vec<String> = self.window_stack().iter()
            .map(|window| {
                let requests = self.xdg_surface(window.surface).map(|xdg| &xdg.toplevel);
                let output = self
                    .display_of_window(window.surface)
                    .and_then(|number| self.outputs.iter().find(|output| output.number == number))
                    .map_or("", |output| output.name.as_str());
                let placement = if window.minimized
                    || !matches!(window.mode, crate::model::modes::Mode::Floating | crate::model::modes::Mode::Left | crate::model::modes::Mode::Right)
                    || !(1..=WORKSPACES).contains(&window.workspace)
                    || !self.reachable_window(window.surface)
                    || requests.is_some_and(|r| crate::model::window_placement::is_guide(&r.app_id))
                {
                    "unavailable"
                } else if focus == Some(window.surface) {
                    "focused"
                } else {
                    "available"
                };
                format!(
                    r#"{{"id":{},"app_id":{},"title":{},"workspace":{},"attention":{},"fullscreen":{},"minimized":{},"placement":"{placement}","output":{},"thread":{},"agent":{}}}"#,
                    quote(&window_id(window.surface)),
                    quote(requests.map_or("", |requests| requests.app_id.as_str())),
                    quote(requests.map_or("", |requests| requests.title.as_str())),
                    crate::agent_workspaces::wire_workspace(window.workspace),
                    window.attention,
                    window.mode == crate::model::modes::Mode::Fullscreen && !window.minimized,
                    window.minimized,
                    quote(output),
                    window.thread.as_deref().map_or_else(|| "null".to_string(), quote),
                    self.is_threads_window(window.surface)
                )
            })
            .collect();
        let visiting = self.visiting_thread().map_or_else(|| "null".to_string(), quote);
        format!(
            "\"workspace\":{},\"active\":{active},\"locked\":{},\"visiting\":{visiting},\"windows\":[{}]",
            self.workspace(),
            self.locked(),
            windows.join(",")
        )
    }

    fn outputs_reply(&self) -> String {
        let outputs: Vec<String> = self
            .outputs
            .iter()
            .map(|output| {
                let modes: Vec<String> = output
                    .modes
                    .iter()
                    .map(|(width, height, refresh)| {
                        format!("{{\"width\":{width},\"height\":{height},\"refresh\":{refresh}}}")
                    })
                    .collect();
                format!(
                    "{{\"name\":{},\"identity\":{},\"width\":{},\"height\":{},\"refresh\":{},\"x\":{},\"y\":{},\"scale\":{},\"modes\":[{}]}}",
                    quote(&output.name),
                    quote(&output.identity),
                    output.size.0,
                    output.size.1,
                    output.refresh,
                    output.position.0,
                    output.position.1,
                    output.scale_120,
                    modes.join(",")
                )
            })
            .collect();
        format!("{{\"reply\":\"outputs\",\"outputs\":[{}]}}", outputs.join(","))
    }

    fn input_config_reply(&self) -> String {
        let cfg = self.input_config();
        format!(
            "{{\"reply\":\"input_config\",\"layout\":{},\"repeat_rate\":{},\"repeat_delay\":{},\"pointer_speed\":{},\"natural_scroll\":{}}}",
            quote(&cfg.layout),
            cfg.repeat_rate,
            cfg.repeat_delay,
            cfg.pointer_speed,
            cfg.natural_scroll
        )
    }

    fn configure_input(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        let mut next = self.input_config().clone();
        if let Some(value) = request.get("layout") {
            let Value::String(layout) = value else {
                return Err("layout must be a string".into());
            };
            if layout.is_empty()
                || layout.len() > 32
                || !layout
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
            {
                return Err(format!("invalid keyboard layout {layout:?}"));
            }
            next.layout.clone_from(layout);
        }
        if let Some(value) = request.get("repeat_rate") {
            let Value::Number(rate) = value else {
                return Err("repeat_rate must be a whole number".into());
            };
            if !(10..=80).contains(rate) {
                return Err(format!("repeat_rate must be 10..=80, not {rate}"));
            }
            next.repeat_rate = *rate as i32;
        }
        if let Some(value) = request.get("repeat_delay") {
            let Value::Number(delay) = value else {
                return Err("repeat_delay must be a whole number".into());
            };
            if !(150..=1000).contains(delay) {
                return Err(format!("repeat_delay must be 150..=1000, not {delay}"));
            }
            next.repeat_delay = *delay as i32;
        }
        if let Some(value) = request.get("pointer_speed") {
            let Value::Number(speed) = value else {
                return Err("pointer_speed must be a whole number".into());
            };
            if !(-10..=10).contains(speed) {
                return Err(format!("pointer_speed must be -10..=10, not {speed}"));
            }
            next.pointer_speed = *speed as i32;
        }
        if let Some(value) = request.get("natural_scroll") {
            let Value::Bool(natural) = value else {
                return Err("natural_scroll must be a boolean".into());
            };
            next.natural_scroll = *natural;
        }
        self.apply_input_config(next)
    }

    fn power_config_reply(&self) -> String {
        let (lock_after_secs, suspend_after_secs) = self.power_timeouts();
        format!(
            "{{\"reply\":\"power_config\",\"lock_after_secs\":{lock_after_secs},\"suspend_after_secs\":{suspend_after_secs}}}"
        )
    }

    fn configure_power_request(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        let (mut lock_secs, mut suspend_secs) = self.power_timeouts();
        if let Some(value) = request.get("lock_after_secs") {
            let Value::Number(secs) = value else {
                return Err("lock_after_secs must be a whole number".into());
            };
            if !(0..=7200).contains(secs) {
                return Err(format!("lock_after_secs must be 0..=7200, not {secs}"));
            }
            lock_secs = *secs as u32;
        }
        if let Some(value) = request.get("suspend_after_secs") {
            let Value::Number(secs) = value else {
                return Err("suspend_after_secs must be a whole number".into());
            };
            if !(0..=14400).contains(secs) {
                return Err(format!("suspend_after_secs must be 0..=14400, not {secs}"));
            }
            suspend_secs = *secs as u32;
        }
        self.configure_power(lock_secs, suspend_secs);
        Ok(())
    }

    fn window_placement_reply(&self) -> String {
        let placement = |value: Placement| {
            format!(
                "{{\"x_bp\":{},\"y_bp\":{},\"width_bp\":{},\"height_bp\":{},\"apply_size\":{}}}",
                value.x_bp, value.y_bp, value.width_bp, value.height_bp, value.apply_size
            )
        };
        let global = self
            .window_placement()
            .global()
            .map_or_else(|| "null".into(), placement);
        let apps = self
            .window_placement()
            .apps()
            .iter()
            .map(|(app_id, rule)| {
                let value = match rule {
                    AppRule::Custom(value) => {
                        format!("{{\"mode\":\"custom\",\"placement\":{}}}", placement(*value))
                    }
                    AppRule::AppDefault => "{\"mode\":\"app_default\"}".into(),
                };
                format!("{}:{value}", quote(app_id))
            })
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "{{\"reply\":\"window_placement_config\",\"schema_version\":1,\"global\":{global},\"apps\":{{{apps}}}}}"
        )
    }

    fn configure_window_default(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        let placement = match request.get("clear") {
            Some(Value::Bool(true)) if request.len() == 2 => None,
            None | Some(Value::Bool(false)) => Some(placement_from_request(request)?),
            _ => return Err("clear must be a boolean and cannot clear and set at once".into()),
        };
        self.window_placement_mut().set_global(placement);
        Ok(())
    }

    fn configure_window_app(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        let (Some(Value::String(app)), Some(Value::String(mode))) = (request.get("app_id"), request.get("mode")) else {
            return Err("configure_window_app requires app_id and mode".into());
        };
        let rule = match mode.as_str() {
            "app_default" if request.len() == 3 => AppRule::AppDefault,
            "custom" => AppRule::Custom(placement_from_request(request)?),
            _ => return Err("choose custom with a placement or app_default without one".into()),
        };
        self.window_placement_mut().set_app(app, Some(rule))
    }

    fn clear_window_placement(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        match (request.get("all"), request.get("app_id")) {
            (Some(Value::Bool(true)), None) => *self.window_placement_mut() = WindowPlacementConfig::default(),
            (None | Some(Value::Bool(false)), Some(Value::String(app))) => {
                return self.window_placement_mut().set_app(app, None);
            }
            (None | Some(Value::Bool(false)), None) => self.window_placement_mut().set_global(None),
            _ => return Err("choose either an app_id or all".into()),
        }
        Ok(())
    }
}

fn placement_from_request(request: &BTreeMap<String, Value>) -> Result<Placement, String> {
    let number = |name: &str| -> Result<u16, String> {
        match request.get(name) {
            Some(Value::Number(value)) if (0..=10_000).contains(value) => Ok(*value as u16),
            _ => Err(format!("{name} must be an integer from 0 to 10000")),
        }
    };
    let apply_size = match request.get("apply_size") {
        None => true,
        Some(Value::Bool(value)) => *value,
        Some(_) => return Err("apply_size must be a boolean".into()),
    };
    Placement::new(
        number("x_bp")?,
        number("y_bp")?,
        number("width_bp")?,
        number("height_bp")?,
        apply_size,
    )
}

fn color(request: &BTreeMap<String, Value>, name: &str) -> Result<u32, String> {
    match request.get(name) {
        Some(Value::String(value))
            if value.len() == 7 && value.starts_with('#') && value[1..].bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            u32::from_str_radix(&value[1..], 16)
                .map(|rgb| 0xff00_0000 | rgb)
                .map_err(|e| e.to_string())
        }
        _ => Err(format!("{name} must be an opaque #rrggbb color")),
    }
}

fn theme_colors(request: &BTreeMap<String, Value>) -> Result<[u32; 3], String> {
    let color = |name| color(request, name);
    Ok([color("focused")?, color("unfocused")?, color("background")?])
}

fn treatment(value: &Value) -> Result<crate::artwork::Treatment, String> {
    use crate::artwork::Treatment;
    match value {
        Value::String(name) => match name.as_str() {
            "outline" => Ok(Treatment::Outline),
            "solid" => Ok(Treatment::Solid),
            "duotone" => Ok(Treatment::Duotone),
            _ => Err("unknown treatment".into()),
        },
        _ => Err("expected a treatment name".into()),
    }
}

fn cursor_style(request: &BTreeMap<String, Value>) -> Result<crate::xcursor::CursorStyle, String> {
    use crate::xcursor::CursorStyle;
    match (request.get("cursor_family"), request.get("cursor_size")) {
        (None, None) => Ok(CursorStyle::default()),
        (Some(name), Some(Value::Number(size))) => {
            CursorStyle::new(treatment(name)?, *size).ok_or_else(|| "cursor_size must be 20, 24, 32, 40 or 48".into())
        }
        (Some(_), Some(_)) => Err("cursor_size must be a whole number".into()),
        _ => Err("cursor_family and cursor_size must be set together".into()),
    }
}

fn frame_theme(request: &BTreeMap<String, Value>) -> Result<crate::model::scene::FrameTheme, String> {
    use crate::model::scene::{FrameStyle, FrameTheme};
    if request.get("version") != Some(&Value::Number(1)) {
        return Err("unsupported frame style version".into());
    }
    if request.get("opacity") != Some(&Value::Number(100)) {
        return Err("frames without blur require opacity 100".into());
    }
    let pixels = |name: &str, max: i32| match request.get(name) {
        Some(Value::Number(n)) if (0..=i64::from(max)).contains(n) => Ok(*n as i32),
        _ => Err(format!("{name} must be a whole number from 0 to {max}")),
    };
    let icons = request.get("icons").map(treatment).transpose()?.unwrap_or_default();
    let style = FrameStyle {
        border: pixels("border", crate::model::scene::FRAME_WIDTH)?,
        radius: pixels("radius", 14)?,
        shadow: pixels("shadow", 12)?,
    };
    let agent = request
        .contains_key("agent")
        .then(|| color(request, "agent"))
        .transpose()?;
    Ok(FrameTheme::new(theme_colors(request)?, agent, style, icons))
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeMap,
        time::{Duration, Instant},
    };

    use crate::{
        State,
        backend::headless::Headless,
        control::ok_reply,
        event_loop::TimerKey,
        json::{Value, parse_object},
        model::{output::PLACE_LIMIT, redraw::monotonic_ns, seat::InputConfig},
    };

    macro_rules! fixture {
        ($message:literal) => {
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/settings-bridge/",
                $message,
                ".json"
            ))
        };
    }

    #[derive(Debug, PartialEq)]
    enum Json {
        Leaf(Value),
        Array(Vec<Json>),
        Object(BTreeMap<String, Json>),
    }

    struct Document<'a> {
        text: &'a str,
        at: usize,
    }

    impl Document<'_> {
        fn peek(&mut self) -> Option<u8> {
            let bytes = self.text.as_bytes();
            self.at += bytes[self.at..]
                .iter()
                .take_while(|byte| byte.is_ascii_whitespace())
                .count();
            bytes.get(self.at).copied()
        }

        fn take(&mut self, byte: u8) -> bool {
            let found = self.peek() == Some(byte);
            self.at += usize::from(found);
            found
        }

        fn leaf(&mut self) -> Value {
            let start = self.at;
            let bytes = self.text.as_bytes();
            if self.take(b'"') {
                while bytes[self.at] != b'"' {
                    self.at += if bytes[self.at] == b'\\' { 2 } else { 1 };
                }
                self.at += 1;
            } else {
                self.at += bytes[self.at..]
                    .iter()
                    .take_while(|byte| !byte.is_ascii_whitespace() && !b",]}".contains(byte))
                    .count();
            }
            let token = &self.text[start..self.at];
            parse_object(&format!("{{\"leaf\":{token}}}"))
                .unwrap_or_else(|error| panic!("{token:?} is no value: {error}"))
                .remove("leaf")
                .unwrap()
        }

        fn value(&mut self) -> Json {
            if self.take(b'[') {
                let mut items = Vec::new();
                while !self.take(b']') {
                    assert!(items.is_empty() || self.take(b','), "an array without its comma");
                    items.push(self.value());
                }
                Json::Array(items)
            } else if self.take(b'{') {
                let mut fields = BTreeMap::new();
                while !self.take(b'}') {
                    assert!(fields.is_empty() || self.take(b','), "an object without its comma");
                    let Value::String(key) = self.leaf() else {
                        panic!("a key that is no string");
                    };
                    assert!(self.take(b':'), "{key:?} has no value");
                    assert!(fields.insert(key, self.value()).is_none(), "a key appears twice");
                }
                Json::Object(fields)
            } else {
                Json::Leaf(self.leaf())
            }
        }
    }

    fn json(text: &str) -> Json {
        let mut document = Document { text, at: 0 };
        let value = document.value();
        assert_eq!(document.peek(), None, "more after the document");
        value
    }

    fn desk_with_two_displays() -> State {
        let mut state = State::new().unwrap();
        let monitor = state.add_output("DP-1", (2560, 1440), 60_000);
        state.identify_output(
            monitor,
            "CRB Studio 27 SN0042",
            vec![(2560, 1440, 60_000), (1920, 1080, 59_951)],
            (597, 336),
        );
        state.add_output("HDMI-A-1", (1920, 1080), 60_000);
        state.set_backend(Headless::default());
        state
    }

    fn input_the_contract_names() -> InputConfig {
        InputConfig {
            layout: "gb".into(),
            repeat_rate: 35,
            repeat_delay: 300,
            pointer_speed: 4,
            natural_scroll: true,
        }
    }

    #[test]
    fn each_request_of_the_settings_bridge_is_read_as_its_op_and_fields() {
        let text = |text: &str| Value::String(text.into());
        for (request, fields) in [
            (fixture!("outputs.request"), vec![("op", text("outputs"))]),
            (
                fixture!("configure_output.request"),
                vec![
                    ("op", text("configure_output")),
                    ("name", text("DP-1")),
                    ("width", Value::Number(1920)),
                    ("height", Value::Number(1080)),
                    ("refresh", Value::Number(59_951)),
                    ("x", Value::Number(2560)),
                    ("y", Value::Number(1080)),
                    ("scale", Value::Number(180)),
                ],
            ),
            (
                fixture!("trial_output.request"),
                vec![
                    ("op", text("trial_output")),
                    ("name", text("DP-1")),
                    ("width", Value::Number(1920)),
                    ("height", Value::Number(1080)),
                    ("refresh", Value::Number(59_951)),
                ],
            ),
            (
                fixture!("confirm_output.request"),
                vec![
                    ("op", text("confirm_output")),
                    ("name", text("DP-1")),
                    ("deadline_ns", Value::Number(15_000_000_000)),
                ],
            ),
            (
                fixture!("revert_output.request"),
                vec![
                    ("op", text("revert_output")),
                    ("name", text("DP-1")),
                    ("deadline_ns", Value::Number(15_000_000_000)),
                ],
            ),
            (fixture!("input_config.request"), vec![("op", text("input_config"))]),
            (
                fixture!("configure_input.request"),
                vec![
                    ("op", text("configure_input")),
                    ("layout", text("gb")),
                    ("repeat_rate", Value::Number(35)),
                    ("repeat_delay", Value::Number(300)),
                    ("pointer_speed", Value::Number(4)),
                    ("natural_scroll", Value::Bool(true)),
                ],
            ),
            (fixture!("power_config.request"), vec![("op", text("power_config"))]),
            (
                fixture!("configure_power.request"),
                vec![
                    ("op", text("configure_power")),
                    ("lock_after_secs", Value::Number(600)),
                    ("suspend_after_secs", Value::Number(1800)),
                ],
            ),
            (
                fixture!("window_placement_config.request"),
                vec![("op", text("window_placement_config"))],
            ),
            (
                fixture!("configure_window_default.request"),
                vec![
                    ("op", text("configure_window_default")),
                    ("clear", Value::Bool(false)),
                    ("x_bp", Value::Number(2000)),
                    ("y_bp", Value::Number(1000)),
                    ("width_bp", Value::Number(6000)),
                    ("height_bp", Value::Number(7500)),
                    ("apply_size", Value::Bool(true)),
                ],
            ),
            (
                fixture!("configure_window_app.request"),
                vec![
                    ("op", text("configure_window_app")),
                    ("app_id", text("org.example.Editor")),
                    ("mode", text("custom")),
                    ("x_bp", Value::Number(1200)),
                    ("y_bp", Value::Number(800)),
                    ("width_bp", Value::Number(5500)),
                    ("height_bp", Value::Number(7000)),
                    ("apply_size", Value::Bool(false)),
                ],
            ),
            (
                fixture!("clear_window_placement.request"),
                vec![
                    ("op", text("clear_window_placement")),
                    ("app_id", text("org.example.Editor")),
                    ("all", Value::Bool(false)),
                ],
            ),
        ] {
            let expected: BTreeMap<String, Value> = fields
                .into_iter()
                .map(|(field, value)| (field.to_string(), value))
                .collect();
            assert_eq!(parse_object(request), Ok(expected));
        }
    }

    #[test]
    fn outputs_is_answered_with_each_display_as_the_contract_writes_it() {
        let mut state = desk_with_two_displays();

        let reply = state.control_request(0, fixture!("outputs.request"));

        assert_eq!(json(&reply), json(fixture!("outputs.reply")));
    }

    #[test]
    fn configure_output_sets_the_mode_place_and_scale_the_contract_names() {
        let mut state = desk_with_two_displays();

        let reply = state.control_request(0, fixture!("configure_output.request"));

        assert_eq!(json(&reply), json(fixture!("configure_output.reply")));
        let output = &state.outputs()[0];
        assert_eq!(
            (
                output.name.as_str(),
                output.size,
                output.refresh,
                output.position,
                output.scale_120
            ),
            ("DP-1", (1920, 1080), 59_951, (2560, 1080), 180)
        );
    }

    #[test]
    fn a_mode_and_an_explicit_scale_reshape_the_desktop_only_once() {
        let mut state = desk_with_two_displays();
        let side = state.outputs()[1].number;
        state.set_output_position(side, (2200, 1440));
        let request = r#"{"op":"configure_output","name":"DP-1","width":1920,"height":1080,"scale":180}"#;
        assert_eq!(state.control_request(0, request), ok_reply());
        assert_eq!(state.outputs()[0].logical_size(), (1280, 720));
        assert_eq!(state.outputs()[1].position, (2200, 1440));
    }

    #[test]
    fn only_the_deadline_fulcrum_issued_can_finish_its_trial() {
        let mut state = desk_with_two_displays();
        let number = state.outputs()[0].number;
        let identity = state.outputs()[0].identity.clone();
        let mut stale = String::new();
        for (request, reply, keep) in [
            (
                fixture!("revert_output.request"),
                fixture!("revert_output.reply"),
                false,
            ),
            (
                fixture!("confirm_output.request"),
                fixture!("confirm_output.reply"),
                true,
            ),
        ] {
            let before = monotonic_ns();
            let trial = state.control_request(0, fixture!("trial_output.request"));
            let after = monotonic_ns();
            let pending = state.outputs()[0].trial.as_ref().unwrap();
            let timer = pending.timer;
            let deadline = pending.deadline_ns;
            assert!((before + 15_000_000_000..=after + 15_000_000_000).contains(&deadline));
            let issued = |json: &str| json.replace("15000000000", &deadline.to_string());
            assert_eq!(json(&trial), json(&issued(fixture!("trial_output.reply"))));
            assert_eq!(state.outputs()[0].mode(), (1920, 1080, 59_951));
            assert_eq!(state.saved_mode(&identity), None);
            assert!(state.timer_is_set(timer));
            if !stale.is_empty() {
                assert!(state.control_request(0, &stale).contains("error"));
                assert_eq!(
                    state.control_request(0, &stale.replace("confirm_output", "revert_output")),
                    ok_reply()
                );
                state.output_trial_expired(number);
                assert!(state.timer_is_set(timer));
                assert_eq!(state.saved_mode(&identity), None);
            }
            let result = state.control_request(0, &issued(request));
            assert_eq!(json(&result), json(reply));
            assert!(!state.timer_is_set(timer));
            assert!(!state.output_trial_active());
            assert_eq!(state.saved_mode(&identity), keep.then_some((1920, 1080, 59_951)));
            stale = issued(fixture!("confirm_output.request"));
        }
    }

    #[test]
    fn the_event_loop_reverts_an_expired_trial_and_refuses_a_late_confirmation() {
        let mut state = desk_with_two_displays();
        let before = state.outputs()[0].mode();
        let request = parse_object(fixture!("trial_output.request")).unwrap();
        state.trial_output(&request, Duration::ZERO).unwrap();
        let deadline = state.outputs()[0].trial.as_ref().unwrap().deadline_ns;
        let decision = fixture!("confirm_output.request").replace("15000000000", &deadline.to_string());
        assert!(state.control_request(0, &decision).contains("error"));
        state.turn(Some(Duration::ZERO)).unwrap();
        assert!(!state.output_trial_active());
        assert_eq!(state.outputs()[0].mode(), before);
        assert_eq!(state.outputs()[1].position, (2560, 0));
        assert_eq!(state.saved_mode(&state.outputs()[0].identity), None);
    }

    #[test]
    fn a_trial_needs_a_current_mode_the_monitor_can_restore() {
        let mut state = desk_with_two_displays();
        let output = &state.outputs()[0];
        let (number, before, identity) = (output.number, output.mode(), output.identity.clone());
        let offered = (1920, 1080, 59_951);
        state.set_output_modes(number, vec![offered]);
        assert!(
            state
                .control_request(0, fixture!("trial_output.request"))
                .contains("error")
        );
        assert_eq!(state.outputs()[0].mode(), before);
        assert!(!state.output_trial_active());
        assert_eq!(state.saved_mode(&identity), None);
        state.set_output_modes(number, vec![offered, before]);
        assert!(
            state
                .control_request(0, fixture!("trial_output.request"))
                .contains("output_trial")
        );
        assert_eq!(state.outputs()[0].mode(), offered);
    }

    #[test]
    fn a_trial_mode_the_monitor_no_longer_offers_cannot_be_saved() {
        let mut state = desk_with_two_displays();
        let output = &state.outputs()[0];
        let (number, before, identity) = (output.number, output.mode(), output.identity.clone());
        state.control_request(0, fixture!("trial_output.request"));
        let deadline = state.outputs()[0].trial.as_ref().unwrap().deadline_ns.to_string();
        let keep = fixture!("confirm_output.request").replace("15000000000", &deadline);
        let revert = fixture!("revert_output.request").replace("15000000000", &deadline);
        state.set_output_modes(number, vec![before]);
        assert!(state.control_request(0, &keep).contains("error"));
        assert_eq!(state.saved_mode(&identity), None);
        assert_eq!(state.control_request(0, &revert), ok_reply());
        assert_eq!(state.outputs()[0].mode(), before);
        assert!(!state.output_trial_active());
    }

    #[test]
    fn a_hotplug_during_a_trial_preserves_the_decision_and_neighbor_positions() {
        let mut state = desk_with_two_displays();
        let number = state.outputs()[0].number;
        let before = state.outputs()[0].mode();
        let replacement = (1600, 900, 60_000);
        state.control_request(0, fixture!("trial_output.request"));
        let applied = state.outputs()[0].mode();
        let pending = state.outputs()[0].trial.as_ref().unwrap();
        let timer = pending.timer;
        let deadline = pending.deadline_ns;
        let mut backend = Headless::default();
        state.set_output_modes(number, vec![before, applied, replacement]);
        for candidate in [replacement, before] {
            assert!(
                state
                    .retake_output_modes(&mut backend, number, [candidate, before])
                    .is_empty()
            );
            assert_eq!(state.outputs()[0].mode(), applied);
            assert_eq!(state.outputs()[1].position, (1920, 0));
            assert!(state.timer_is_set(timer));
            assert_eq!(state.outputs()[0].trial.as_ref().unwrap().deadline_ns, deadline);
        }
        state.set_output_modes(number, vec![before, replacement]);
        assert!(
            state
                .retake_output_modes(&mut backend, number, [replacement, before])
                .is_empty()
        );
        state.turn(Some(Duration::ZERO)).unwrap();
        assert_eq!(state.outputs()[0].mode(), before);
        assert_eq!(state.outputs()[1].position, (2560, 0));
        assert!(!state.output_trial_active());
        assert!(!state.timer_is_set(timer));
        assert_eq!(state.saved_mode(&state.outputs()[0].identity), None);
    }

    #[test]
    fn reverting_preserves_an_independent_resize_on_either_side_of_the_trial() {
        for left in [false, true] {
            for width in [1280, 2560] {
                let mut state = desk_with_two_displays();
                let main = state.outputs()[0].number;
                let side = state.outputs()[1].number;
                if left {
                    state.set_output_position(side, (0, 0));
                    state.set_output_position(main, (1920, 0));
                }
                state.add_output("DP-3", (1280, 720), 60_000);
                state.control_request(0, fixture!("trial_output.request"));
                let deadline = state.outputs()[0].trial.as_ref().unwrap().deadline_ns;
                let mode = (width, 1080, 60_000);
                state.set_output_modes(side, vec![mode]);
                state.retake_output_modes(&mut Headless::default(), side, [mode]);
                assert_eq!(state.outputs()[2].position, (1920 + width, 0));
                let revert = fixture!("revert_output.request").replace("15000000000", &deadline.to_string());
                assert_eq!(state.control_request(0, &revert), ok_reply());
                assert_eq!(state.outputs()[0].position, (if left { width } else { 0 }, 0));
                assert_eq!(state.outputs()[1].position, (if left { 0 } else { 2560 }, 0));
                assert_eq!(state.outputs()[2].position, (2560 + width, 0));
                assert!(state.saved_mode(&state.outputs()[0].identity).is_none());
            }
        }
    }

    #[test]
    fn reverting_leaves_no_display_past_the_farthest_place() {
        let mut state = desk_with_two_displays();
        let side = state.outputs()[1].number;
        let far = state.add_output("DP-3", (1280, 720), 60_000);
        state.set_output_position(far, (PLACE_LIMIT, 0));
        state.control_request(0, fixture!("trial_output.request"));
        let deadline = state.outputs()[0].trial.as_ref().unwrap().deadline_ns;
        let wider = (2560, 1080, 60_000);
        state.set_output_modes(side, vec![wider]);
        state.retake_output_modes(&mut Headless::default(), side, [wider]);
        let revert = fixture!("revert_output.request").replace("15000000000", &deadline.to_string());
        assert_eq!(state.control_request(0, &revert), ok_reply());
        assert_eq!(state.outputs()[2].position, (PLACE_LIMIT, 0));
    }

    #[test]
    fn a_replacement_after_rollback_withdrawal_places_the_neighbor_beside_the_new_mode() {
        for replacement in [(1600, 900, 60_000), (3840, 2160, 60_000)] {
            let mut state = desk_with_two_displays();
            let number = state.outputs()[0].number;
            state.control_request(0, fixture!("trial_output.request"));
            state.set_output_modes(number, vec![replacement]);
            state.retake_output_modes(&mut Headless::default(), number, [replacement]);
            assert_eq!(state.outputs()[0].mode(), replacement);
            assert_eq!(state.outputs()[1].position, (state.outputs()[0].logical_size().0, 0));
            assert!(!state.output_trial_active());
            assert_eq!(state.saved_mode(&state.outputs()[0].identity), None);
        }
    }

    #[test]
    fn a_monitor_that_withdraws_the_rollback_mode_ends_the_trial_without_saving_it() {
        let mut state = desk_with_two_displays();
        let output = &state.outputs()[0];
        let (number, before, identity) = (output.number, output.mode(), output.identity.clone());
        state.control_request(0, fixture!("trial_output.request"));
        let applied = state.outputs()[0].mode();
        let pending = state.outputs()[0].trial.as_ref().unwrap();
        let timer = pending.timer;
        let keep = fixture!("confirm_output.request").replace("15000000000", &pending.deadline_ns.to_string());
        state.set_output_modes(number, vec![before, applied]);
        assert!(state.timer_is_set(timer));
        state.set_output_modes(number, vec![applied]);
        assert!(!state.output_trial_active());
        assert!(!state.timer_is_set(timer));
        assert!(state.control_request(0, &keep).contains("error"));
        assert_eq!(state.saved_mode(&identity), None);
        state.set_output_scale(state.outputs()[1].number, 150).unwrap();
    }

    #[test]
    fn a_scale_change_after_rollback_withdrawal_never_saves_the_trial_mode() {
        for saved in [false, true] {
            let mut state = desk_with_two_displays();
            let output = &state.outputs()[0];
            let (number, before, identity) = (output.number, output.mode(), output.identity.clone());
            if saved {
                let save = r#"{"op":"configure_output","name":"DP-1","width":2560,"height":1440}"#;
                assert_eq!(state.control_request(0, save), ok_reply());
            }
            state.control_request(0, fixture!("trial_output.request"));
            let applied = state.outputs()[0].mode();
            state.set_output_modes(number, vec![applied]);
            assert!(!state.output_trial_active());
            state.set_output_scale(number, 126).unwrap();
            state.schedule_output_layout_persist(number);
            state.flush_pending_layout_persist();
            assert_eq!(state.saved_mode(&identity), saved.then_some(before));
            let scale = r#"{"op":"configure_output","name":"DP-1","scale":150}"#;
            assert_eq!(state.control_request(0, scale), ok_reply());
            assert_eq!(state.saved_mode(&identity), saved.then_some(before));
            assert_eq!(state.layout.get(&identity).unwrap().scale_120, Some(150));
            assert_eq!(
                state.control_request(0, fixture!("configure_output.request")),
                ok_reply()
            );
            assert_eq!(state.saved_mode(&identity), Some(applied));
        }
    }

    #[test]
    fn failed_reverts_remain_protected_and_retry_until_the_backend_can_restore_the_mode() {
        let mut state = desk_with_two_displays();
        let number = state.outputs()[0].number;
        let before = state.outputs()[0].mode();
        state.control_request(0, fixture!("trial_output.request"));
        let pending = state.outputs()[0].trial.as_ref().unwrap();
        let deadline = pending.deadline_ns.to_string();
        let first_timer = pending.timer;
        let revert = fixture!("revert_output.request").replace("15000000000", &deadline);
        let keep = fixture!("confirm_output.request").replace("15000000000", &deadline);
        let backend = state.backend.take();
        assert!(state.control_request(0, &revert).contains("error"));
        let retry = state.outputs()[0].trial.as_ref().unwrap().timer;
        assert!(!state.timer_is_set(first_timer));
        assert!(state.timer_is_set(retry));
        state.output_mode_shown(number);
        assert!(state.timer_is_set(retry));
        state.backend = backend;
        assert!(state.control_request(0, &keep).contains("error"));
        assert_eq!(state.control_request(0, &revert), ok_reply());
        assert!(!state.timer_is_set(retry));
        assert_eq!(state.outputs()[0].mode(), before);
        assert_eq!(state.saved_mode(&state.outputs()[0].identity), None);
    }

    #[derive(Default)]
    struct DeferredDisplay {
        refusals: usize,
    }

    impl crate::state::Backend for DeferredDisplay {
        fn draw(&mut self, _: &State, _: u64) -> crate::state::Drawn {
            crate::state::Drawn::Nothing
        }

        fn set_mode(&mut self, _: &mut State, _: u64, _: (i32, i32, i32)) -> Result<(), String> {
            if self.refusals == 0 {
                return Ok(());
            }
            self.refusals -= 1;
            Err("mode refused".into())
        }

        fn mode_ready(&self, _: u64) -> bool {
            false
        }
    }

    #[test]
    fn a_hotplug_keeps_only_the_untested_modes_for_first_frame_recovery() {
        let candidates = [(6144, 2560, 120_000), (3840, 2160, 60_000), (1920, 1080, 60_000)];
        for refusals in 0..=candidates.len() {
            let mut state = desk_with_two_displays();
            let number = state.outputs()[0].number;
            let before = state.outputs()[0].mode();
            state.set_output_modes(number, candidates.to_vec());
            let mut backend = DeferredDisplay { refusals };
            let untried = state.retake_output_modes(&mut backend, number, candidates);
            assert_eq!(
                state.outputs()[0].mode(),
                candidates.get(refusals).copied().unwrap_or(before)
            );
            assert_eq!(untried, &candidates[(refusals + 1).min(candidates.len())..]);
            assert_eq!(state.outputs()[1].position, (state.outputs()[0].logical_size().0, 0));
            assert!(state.saved_mode(&state.outputs()[0].identity).is_none());
            let position = r#"{"op":"configure_output","name":"DP-1","x":0,"y":12}"#;
            assert_eq!(state.control_request(0, position), ok_reply());
            assert_eq!(
                state.saved_mode(&state.outputs()[0].identity),
                (refusals == 0).then_some(candidates[0])
            );
        }
    }

    #[test]
    fn exhausted_initial_modes_retry_the_frame_with_no_mode_change() {
        let mut state = desk_with_two_displays();
        let number = state.outputs()[0].number;
        let failed = state.outputs()[0].mode();
        state.set_backend(DeferredDisplay { refusals: 2 });
        state.turn(Some(Duration::ZERO)).unwrap();
        let fallbacks = [(1920, 1080, 59_951), (1280, 720, 60_000)];
        state.recover_failed_modeset(number, failed, None, &fallbacks);
        assert_eq!(state.outputs()[0].mode(), failed);
        assert_eq!(state.outputs()[0].redraw, crate::model::redraw::Redraw::Queued);
        state.turn(Some(Duration::ZERO)).unwrap();
        state.recover_failed_modeset(number, failed, None, &[]);
        assert_eq!(state.outputs()[0].redraw, crate::model::redraw::Redraw::Idle);
        assert!(state.saved_mode(&state.outputs()[0].identity).is_none());
    }

    #[test]
    fn the_last_mode_gets_one_delayed_redraw_and_a_new_mode_cancels_it() {
        use crate::model::redraw::Redraw;
        let mut state = desk_with_two_displays();
        state.set_backend(DeferredDisplay::default());
        let number = state.outputs()[0].number;
        let current = state.outputs()[0].mode();
        state.turn(Some(Duration::ZERO)).unwrap();
        state.recover_failed_modeset(number, current, None, &[]);
        let retry = state.outputs()[0].frame_retry.unwrap();
        assert!(state.timer_is_set(retry));
        state.retry_frame(number);
        assert_eq!(state.outputs()[0].redraw, Redraw::Idle);
        state.recover_failed_modeset(number, current, None, &[]);
        assert_eq!(state.outputs()[0].frame_retry, Some(retry));
        state.cancel_timer(retry);
        state.retry_frame(number);
        assert_eq!(state.outputs()[0].redraw, Redraw::Queued);
        state.turn(Some(Duration::ZERO)).unwrap();
        state.recover_failed_modeset(number, current, None, &[]);
        assert_eq!(state.outputs()[0].frame_retry, Some(retry));
        assert!(!state.timer_is_set(retry));
        assert_eq!(state.outputs()[0].redraw, Redraw::Idle);
        state.output_mode_shown(number);
        assert!(state.outputs()[0].frame_retry.is_none());
        state.recover_failed_modeset(number, current, None, &[]);
        let next = state.outputs()[0].frame_retry.unwrap();
        assert!(state.timer_is_set(next));
        state.set_output_mode(number, (1920, 1080, 59_951), None);
        assert!(!state.timer_is_set(next));
        assert!(state.outputs()[0].frame_retry.is_none());
    }

    #[test]
    fn a_failed_initial_modeset_falls_back_once_without_saving_a_choice() {
        let mut state = desk_with_two_displays();
        let number = state.outputs()[0].number;
        let failed = state.outputs()[0].mode();
        let fallback = (1920, 1080, 59_951);
        state.recover_failed_modeset(number, failed, None, &[fallback]);
        assert_eq!(state.outputs()[0].mode(), failed);
        state.set_backend(DeferredDisplay::default());
        state.recover_failed_modeset(number, failed, None, &[fallback]);
        assert_eq!(state.outputs()[0].mode(), fallback);
        state.recover_failed_modeset(number, failed, None, &[failed]);
        assert_eq!(state.outputs()[0].mode(), fallback);
        assert!(state.saved_mode(&state.outputs()[0].identity).is_none());
        let scale = r#"{"op":"configure_output","name":"DP-1","scale":150}"#;
        assert_eq!(state.control_request(0, scale), ok_reply());
        assert_eq!(state.saved_mode(&state.outputs()[0].identity), None);
        assert_eq!(
            state.layout.get(&state.outputs()[0].identity).unwrap().scale_120,
            Some(150)
        );
        assert_eq!(
            state.control_request(0, fixture!("configure_output.request")),
            ok_reply()
        );
        assert_eq!(state.saved_mode(&state.outputs()[0].identity), Some(fallback));
    }

    #[test]
    fn a_refused_frame_cannot_be_kept_and_only_its_own_failure_can_revert_the_trial() {
        let mut state = desk_with_two_displays();
        state.set_backend(DeferredDisplay::default());
        let number = state.outputs()[0].number;
        let before = state.outputs()[0].mode();
        state.control_request(0, fixture!("trial_output.request"));
        let pending = state.outputs()[0].trial.as_ref().unwrap();
        let deadline = pending.deadline_ns;
        let timer = pending.timer;
        let applied = state.outputs()[0].mode();
        let confirm = fixture!("confirm_output.request").replace("15000000000", &deadline.to_string());
        assert!(state.control_request(0, &confirm).contains("error"));
        let other = state.set_timer(Instant::now(), TimerKey::OutputTrial(number));
        state.cancel_timer(other);
        for stale in [None, Some(other)] {
            state.recover_failed_modeset(number, applied, stale, &[before]);
            assert_eq!(state.outputs()[0].mode(), applied);
            assert!(state.timer_is_set(timer));
        }
        state.recover_failed_modeset(number, applied, Some(timer), &[]);
        assert_eq!(state.outputs()[0].mode(), before);
        assert!(!state.timer_is_set(timer));
        let retry = state.outputs()[0].trial.as_ref().unwrap().timer;
        state.output_mode_shown(state.outputs()[1].number);
        assert!(state.timer_is_set(retry));
        state.output_mode_shown(number);
        assert!(!state.timer_is_set(retry));
        assert!(!state.output_trial_active());
        assert!(state.saved_mode(&state.outputs()[0].identity).is_none());
    }

    #[test]
    fn rollback_alternatives_exclude_the_trial_and_modes_the_monitor_has_withdrawn() {
        let mut state = desk_with_two_displays();
        let before = state.outputs()[0].mode();
        state.control_request(0, fixture!("trial_output.request"));
        let mut trial = state.outputs()[0].trial.clone().unwrap();
        let first = (1024, 768, 60_000);
        let preferred = (1600, 900, 60_000);
        let applied = trial.applied;
        for (offered, choice, expected) in [
            (
                vec![first, before, applied, preferred],
                Some(preferred),
                vec![preferred, first],
            ),
            (vec![first, before, applied], Some(preferred), vec![first]),
            (vec![first, before, applied], Some(applied), vec![first]),
            (vec![first, before, applied], Some(first), vec![first]),
            (vec![applied, before], Some(before), vec![]),
            (vec![applied, before], None, vec![]),
        ] {
            let mut cycle = vec![before; 3];
            cycle.extend(expected);
            for (failures, target) in cycle.iter().cycle().take(12).enumerate() {
                trial.restore_failures = failures;
                assert_eq!(trial.restore_mode(&offered, choice), *target);
            }
        }
    }

    #[test]
    fn repeated_rollback_refusals_try_a_safe_mode_without_accepting_the_trial() {
        let mut state = desk_with_two_displays();
        let number = state.outputs()[0].number;
        let before = state.outputs()[0].mode();
        let fallback = (1280, 720, 60_000);
        let save = r#"{"op":"configure_output","name":"DP-1","width":2560,"height":1440}"#;
        assert_eq!(state.control_request(0, save), ok_reply());
        state.control_request(0, fixture!("trial_output.request"));
        let applied = state.outputs()[0].mode();
        let deadline = state.outputs()[0].trial.as_ref().unwrap().deadline_ns;
        let revert = fixture!("revert_output.request").replace("15000000000", &deadline.to_string());
        let keep = fixture!("confirm_output.request").replace("15000000000", &deadline.to_string());
        state.set_output_modes(number, vec![fallback, applied, before]);
        state.set_backend(DeferredDisplay::default());
        let mut stale = state.outputs()[0].trial.as_ref().unwrap().timer;
        assert_eq!(state.control_request(0, &revert), ok_reply());
        for failures in 1..=3 {
            assert_eq!(state.outputs()[0].mode(), before);
            let retry = state.outputs()[0].trial.as_ref().unwrap().timer;
            state.recover_failed_modeset(number, before, Some(stale), &[]);
            assert_eq!(
                state.outputs()[0].trial.as_ref().unwrap().restore_failures,
                failures - 1
            );
            for _ in 0..6 {
                state.recover_failed_modeset(number, before, Some(retry), &[]);
                assert_eq!(state.outputs()[0].trial.as_ref().unwrap().restore_failures, failures);
            }
            stale = retry;
            state.cancel_timer(retry);
            state.output_trial_expired(number);
        }
        assert_eq!(state.outputs()[0].mode(), fallback);
        assert_eq!(state.outputs()[1].position, (1280, 0));
        assert!(state.control_request(0, &keep).contains("error"));
        state.output_mode_shown(number);
        assert!(!state.output_trial_active());
        assert_eq!(state.outputs()[1].position, (1280, 0));
        let scale = r#"{"op":"configure_output","name":"DP-1","scale":150}"#;
        assert_eq!(state.control_request(0, scale), ok_reply());
        assert_eq!(state.saved_mode(&state.outputs()[0].identity), Some(before));
    }

    #[test]
    fn reverting_retries_the_frame_until_the_display_commits_the_restored_mode() {
        let mut state = desk_with_two_displays();
        let number = state.outputs()[0].number;
        let before = state.outputs()[0].mode();
        state.control_request(0, fixture!("trial_output.request"));
        let deadline = state.outputs()[0].trial.as_ref().unwrap().deadline_ns.to_string();
        let revert = fixture!("revert_output.request").replace("15000000000", &deadline);
        let keep = fixture!("confirm_output.request").replace("15000000000", &deadline);
        state.set_backend(DeferredDisplay::default());
        assert_eq!(state.control_request(0, &revert), ok_reply());
        assert_eq!(state.outputs()[0].mode(), before);
        state.turn(Some(Duration::ZERO)).unwrap();
        for _ in 0..2 {
            let trial = state.outputs()[0]
                .trial
                .as_ref()
                .expect("the restored frame is still pending");
            assert!(trial.reverting());
            let retry = trial.timer;
            assert!(state.timer_is_set(retry));
            assert!(state.control_request(0, &keep).contains("error"));
            let passes = state.drawing().1;
            state.cancel_timer(retry);
            state.output_trial_expired(number);
            assert_eq!(state.outputs()[0].redraw, crate::model::redraw::Redraw::Queued);
            state.turn(Some(Duration::ZERO)).unwrap();
            assert_eq!(state.drawing().1, passes + 1);
        }
        let retry = state.outputs()[0].trial.as_ref().unwrap().timer;
        state.set_backend(Headless::default());
        state.cancel_timer(retry);
        state.output_trial_expired(number);
        assert!(!state.output_trial_active());
        assert_eq!(state.outputs()[0].mode(), before);
        assert_eq!(state.saved_mode(&state.outputs()[0].identity), None);
    }

    #[test]
    fn a_native_mode_recovers_density_scaling_after_a_compatibility_mode() {
        let mut state = State::new().unwrap();
        let number = state.add_output("DP-1", (3840, 2160), 60_000);
        state.identify_output(
            number,
            "CRB Wide",
            vec![(3840, 2160, 60_000), (6144, 2560, 119_991)],
            (1210, 500),
        );
        state.set_backend(Headless::default());
        assert_eq!(state.outputs()[0].scale_120, 120);
        let native = r#"{"op":"configure_output","name":"DP-1","width":6144,"height":2560,"refresh":119991}"#;
        assert_eq!(state.control_request(0, native), ok_reply());
        assert_eq!(state.outputs()[0].scale_120, 150);
        let chosen = r#"{"op":"configure_output","name":"DP-1","width":3840,"height":2160,"scale":168}"#;
        assert_eq!(state.control_request(0, chosen), ok_reply());
        assert_eq!(state.control_request(0, native), ok_reply());
        assert_eq!(state.outputs()[0].scale_120, 168);
    }

    #[test]
    fn input_config_is_answered_with_every_setting_as_the_contract_writes_it() {
        let mut state = State::new().unwrap();
        state.apply_input_config(input_the_contract_names()).unwrap();

        let reply = state.control_request(0, fixture!("input_config.request"));

        assert_eq!(json(&reply), json(fixture!("input_config.reply")));
    }

    #[test]
    fn configure_input_sets_every_setting_the_contract_names() {
        let mut state = State::new().unwrap();
        assert_eq!(*state.input_config(), InputConfig::default());

        let reply = state.control_request(0, fixture!("configure_input.request"));

        assert_eq!(json(&reply), json(fixture!("configure_input.reply")));
        assert_eq!(*state.input_config(), input_the_contract_names());
    }

    #[test]
    fn power_config_is_answered_with_both_timers_as_the_contract_writes_it() {
        let mut state = State::new().unwrap();
        state.configure_power(600, 1800);

        let reply = state.control_request(0, fixture!("power_config.request"));

        assert_eq!(json(&reply), json(fixture!("power_config.reply")));
    }

    #[test]
    fn configure_power_sets_both_timers_the_contract_names() {
        let mut state = State::new().unwrap();
        assert_eq!(state.power_timeouts(), (0, 0));

        let reply = state.control_request(0, fixture!("configure_power.request"));

        assert_eq!(json(&reply), json(fixture!("configure_power.reply")));
        assert_eq!(state.power_timeouts(), (600, 1800));
    }

    #[test]
    fn apps_with_dedicated_placement_cannot_acquire_a_rule_through_the_control_channel() {
        let mut state = State::new().unwrap();
        let guide = crate::model::window_placement::GUIDE_ID;
        for id in [crate::LEVER_SETTINGS_APP_ID, guide, &format!("{guide}.foot")] {
            let request = fixture!("configure_window_app.request").replace("org.example.Editor", id);
            assert!(state.control_request(0, &request).contains("\"error\""), "{id}");
            assert!(state.window_placement().apps().is_empty());
        }
    }

    #[test]
    fn window_placement_requests_round_trip_and_validate_the_saved_rules() {
        let mut state = State::new().unwrap();
        assert_eq!(
            json(&state.control_request(0, fixture!("window_placement_config.request"))),
            json(fixture!("window_placement_config.reply"))
        );
        assert_eq!(
            json(&state.control_request(0, fixture!("configure_window_default.request"))),
            json(fixture!("configure_window_default.reply"))
        );
        assert_eq!(
            json(&state.control_request(0, fixture!("configure_window_app.request"))),
            json(fixture!("configure_window_app.reply"))
        );
        let reply = state.control_request(0, fixture!("window_placement_config.request"));
        assert!(reply.contains("\"x_bp\":2000"));
        assert!(reply.contains("\"org.example.Editor\""));
        assert_eq!(
            state.control_request(0, r#"{"op":"clear_window_placement"}"#),
            super::ok_reply()
        );
        let only_app = state.control_request(0, fixture!("window_placement_config.request"));
        assert!(only_app.contains("\"global\":null"));
        assert!(only_app.contains("\"org.example.Editor\""));
        assert_eq!(
            state.control_request(0, fixture!("configure_window_default.request")),
            super::ok_reply()
        );
        assert_eq!(
            json(&state.control_request(0, fixture!("clear_window_placement.request"))),
            json(fixture!("clear_window_placement.reply"))
        );
        let result = state.control_request(0, fixture!("window_placement_config.request"));
        assert!(!result.contains("org.example.Editor"));
        assert!(result.contains("\"x_bp\":2000"));
        assert_eq!(
            state.control_request(0, r#"{"op":"clear_window_placement","all":true}"#),
            super::ok_reply()
        );
        assert_eq!(
            state.control_request(0, fixture!("window_placement_config.request")),
            fixture!("window_placement_config.reply").trim()
        );
    }
}
