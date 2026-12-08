use std::collections::BTreeMap;

use super::{error_reply, ok_reply};
use crate::{
    State,
    control::{parse_window_id, window_id},
    json::{Value, parse_object, quote},
    surface::SurfaceId,
    workspaces::WORKSPACES,
};

impl State {
    /// A request on the unlock authority's connection: `lock` or `unlock`.
    pub(super) fn authority_request(&mut self, id: u64, request: &str) -> String {
        let op = match parse_object(request) {
            Ok(request) if request.len() == 1 => match request.get("op") {
                Some(Value::String(op)) => op.clone(),
                _ => return error_reply("a request names its op, and nothing else"),
            },
            Ok(_) => return error_reply("a request names its op, and nothing else"),
            Err(error) => return error_reply(&format!("not a request: {error}")),
        };
        let result = match op.as_str() {
            "lock" => {
                self.lock("authority");
                self.hold_until_lock_shown(id);
                Ok(())
            }
            "unlock" => {
                self.unlock();
                Ok(())
            }
            _ => Err(format!("the unlock authority may lock and unlock, and not {op:?}")),
        };
        result.map_or_else(|message| error_reply(&message), |()| ok_reply())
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
                self.close_toplevel(surface);
                Ok(ok_reply())
            }),
            "focus_window" => only(&["id"], &request).and_then(|()| {
                let surface = match request.get("id") {
                    Some(Value::String(id)) => parse_window_id(id),
                    _ => None,
                }
                .filter(|surface| self.windows.iter().any(|window| window.surface == *surface))
                .ok_or_else(|| "no such window".to_string())?;
                self.focus_window(surface);
                Ok(ok_reply())
            }),
            "focus_agent" => only(&[], &request)
                .and_then(|()| self.focus_agent())
                .map(|()| ok_reply()),
            "unfocus_agent" => only(&[], &request)
                .and_then(|()| self.unfocus_agent())
                .map(|()| ok_reply()),
            "grant_share" => only(&["thread", "kind", "scope", "target", "token"], &request)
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
            "ask_yolo_mode" => only(&[], &request)
                .and_then(|()| self.control_ask_yolo_mode())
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
            "set_theme" => only(&["focused", "unfocused", "background"], &request).and_then(|()| {
                let color = |name: &str| -> Result<u32, String> {
                    match request.get(name) {
                        Some(Value::String(value))
                            if value.len() == 7
                                && value.starts_with('#')
                                && value[1..].bytes().all(|b| b.is_ascii_hexdigit()) =>
                        {
                            u32::from_str_radix(&value[1..], 16)
                                .map(|rgb| 0xff00_0000 | rgb)
                                .map_err(|e| e.to_string())
                        }
                        _ => Err(format!("{name} must be an opaque #rrggbb color")),
                    }
                };
                let colors = [color("focused")?, color("unfocused")?, color("background")?];
                if self.theme_colors != colors {
                    self.theme_colors = colors;
                    self.queue_redraw_all();
                }
                Ok(ok_reply())
            }),
            "outputs" => only(&[], &request).map(|()| self.outputs_reply()),
            "lock" => only(&[], &request).map(|()| {
                self.lock("shell");
                self.hold_until_lock_shown(id);
                ok_reply()
            }),
            "unlock" => only(&[], &request).and_then(|()| {
                if self.controls.authority.is_some() {
                    return Err("the shell's word is not enough: the unlock authority unlocks".into());
                }
                self.unlock();
                Ok(ok_reply())
            }),
            "launching" => only(&[], &request).map(|()| ok_reply()),
            "configure_output" => only(&["name", "width", "height", "refresh", "x", "y", "scale"], &request)
                .and_then(|()| self.configure_output(&request))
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
            _ => Err(format!("no op {op:?}")),
        };
        result.unwrap_or_else(|message| error_reply(&message))
    }

    /// Shows a window's workspace, raises the window, and gives it the
    /// keyboard.
    pub(crate) fn focus_window(&mut self, surface: SurfaceId) {
        // Leave an already-visible window on its current display rather than moving an agent visit.
        if let Some(workspace) = self.workspace_of(surface).filter(|_| !self.window_is_shown(surface)) {
            match self.agent_workspace_thread(workspace).map(str::to_string) {
                Some(thread) => {
                    // Ignore refusal while locked because focus changes are no-ops when locked anyway.
                    let _ = self.show_agent_workspace(&thread);
                }
                _ => self.show_workspace(workspace),
            }
        }
        self.raise(surface);
        self.set_keyboard_focus(Some(surface));
    }

    /// The app's window a request's `id` names, or why not.
    fn control_window_argument(&self, request: &BTreeMap<String, Value>) -> Result<SurfaceId, String> {
        if self.locked() {
            return Err("the desktop is locked".to_string());
        }
        match request.get("id") {
            Some(Value::String(id)) => parse_window_id(id),
            _ => None,
        }
        .filter(|surface| self.windows.iter().any(|window| window.surface == *surface))
        .filter(|surface| !self.is_agent_window(*surface))
        .ok_or_else(|| "no such window".to_string())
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
        let windows: Vec<_> = self
            .windows
            .iter()
            .rev()
            .filter(|w| w.workspace == self.workspace_on_output(number))
            .map(|w| self.window_rect(w).intersection(&bounds))
            .filter(|r| !r.is_empty())
            .map(|r| format!("[{},{},{},{}]", r.x - bounds.x, r.y - bounds.y, r.width, r.height))
            .collect();
        self.screenshot_output = Some(number);
        Ok(format!(
            r#"{{"reply":"screenshot","output":{},"width":{},"height":{},"scale_120":{},"windows":[{}]}}"#,
            quote(&output.name),
            bounds.width,
            bounds.height,
            output.scale_120,
            windows.join(",")
        ))
    }

    fn snapshot_reply(&self) -> String {
        format!("{{\"reply\":\"snapshot\",{}}}", self.snapshot_fields())
    }

    /// The snapshot's fields, as the reply and the event carry them.
    pub(super) fn snapshot_fields(&self) -> String {
        let active = self
            .seat
            .keyboard_focus
            .map(|focus| self.root_of(focus))
            .filter(|root| {
                self.windows
                    .iter()
                    .any(|window| window.surface == *root && self.workspace_is_showing(window.workspace))
            })
            .map_or_else(|| "null".to_string(), |root| quote(&window_id(root)));
        let windows: Vec<String> = self
            .windows
            .iter()
            .map(|window| {
                let requests = self.xdg.get(&window.surface).map(|xdg| &xdg.toplevel);
                let output = self
                    .display_of_window(window.surface)
                    .and_then(|number| self.outputs.iter().find(|output| output.number == number))
                    .map_or("", |output| output.name.as_str());
                format!(
                    r#"{{"id":{},"app_id":{},"title":{},"workspace":{},"attention":{},"fullscreen":{},"output":{},"thread":{}}}"#,
                    quote(&window_id(window.surface)),
                    quote(requests.map_or("", |requests| requests.app_id.as_str())),
                    quote(requests.map_or("", |requests| requests.title.as_str())),
                    crate::agent_workspaces::wire_workspace(window.workspace),
                    window.attention,
                    window.mode == crate::modes::Mode::Fullscreen,
                    quote(output),
                    window.thread.as_deref().map_or_else(|| "null".to_string(), quote)
                )
            })
            .collect();
        let visiting = self.visiting_thread().map_or_else(|| "null".to_string(), quote);
        format!(
            "\"workspace\":{},\"active\":{active},\"locked\":{},\"visiting\":{visiting},\"windows\":[{}]",
            self.workspace,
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

    /// Sets what a request names of an output's mode, place, and scale, and
    /// keeps the output's whole placement for its monitor.
    fn configure_output(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        let name = match request.get("name") {
            Some(Value::String(name)) => name.clone(),
            _ => return Err("an output is named by its name".into()),
        };
        let mut fields = request.clone();
        fields.remove("name");
        let wanted = crate::layout::placement_of(&fields)?;
        let Some(output) = self.outputs.iter().find(|output| output.name == name) else {
            return Err(format!("no output {name:?}"));
        };
        let number = output.number;
        if let Some(scale) = wanted.scale_120
            && (!(120..=360).contains(&scale) || scale % 30 != 0)
        {
            return Err(format!("a scale is from 120 to 360 in steps of 30, not {scale}"));
        }
        if let Some((width, height, refresh)) = wanted.mode {
            let known = output
                .modes
                .iter()
                .find(|(w, h, r)| (*w, *h) == (width, height) && (refresh == 0 || *r == refresh))
                .copied()
                .ok_or_else(|| format!("{name} has no mode {width}x{height} at {refresh} mHz"))?;
            if known != (output.size.0, output.size.1, output.refresh) {
                let Some(mut backend) = self.backend.take() else {
                    return Err("no backend to show the mode".into());
                };
                let result = backend.set_mode(self, number, known);
                if self.backend.is_none() {
                    self.backend = Some(backend);
                }
                result?;
            }
        }
        if let Some(scale) = wanted.scale_120 {
            self.set_output_scale(number, scale)?;
        }
        if let Some(position) = wanted.position {
            self.set_output_position(number, position);
        }
        // Persist the output's resulting placement rather than only the requested fields.
        let Some(output) = self.outputs.iter().find(|output| output.number == number) else {
            return Ok(());
        };
        let identity = output.identity.clone();
        let placement = crate::layout::Placement {
            mode: Some((output.size.0, output.size.1, output.refresh)),
            position: Some(output.position),
            scale_120: Some(output.scale_120),
        };
        self.layout.set(&identity, placement);
        Ok(())
    }

    fn input_config_reply(&self) -> String {
        let cfg = &self.seat.input;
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
        let mut next = self.seat.input.clone();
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
            next.layout = layout.clone();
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
}
