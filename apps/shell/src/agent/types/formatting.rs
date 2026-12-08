// SPDX-License-Identifier: MIT
use std::collections::BTreeMap;

use super::turn::{Mark, RootSign};
use super::{DesktopContext, ModelInfo};
use crate::compositor;

/// The modes new threads may start in.
pub(crate) const DEFAULT_MODES: [&str; 2] = ["ask-first", "full-access"];

/// A provider in the Model picker's rail: its ID, and its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Provider {
    pub(crate) id: String,
    pub(crate) name: String,
}

/// The providers the Models come from, in the order the harness lists them.
/// Models with no provider go under one with no ID, named `Other`.
pub(crate) fn providers(models: &[ModelInfo]) -> Vec<Provider> {
    let mut out: Vec<Provider> = Vec::new();
    for model in models {
        let id = model.provider.clone().unwrap_or_default();
        if out.iter().any(|p| p.id == id) {
            continue;
        }
        let name = match (&model.provider_name, id.is_empty()) {
            (Some(name), _) if !name.trim().is_empty() => name.clone(),
            (_, true) => "Other".to_string(),
            (_, false) => id.clone(),
        };
        out.push(Provider { id, name });
    }
    out
}

/// How long a turn worked, as the thread shows it: `8s`, `1m 05s`, `1h 02m`.
pub(crate) fn format_elapsed(seconds: i64) -> String {
    let seconds = seconds.max(0);
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    } else {
        format!("{}h {:02}m", seconds / 3600, (seconds % 3600) / 60)
    }
}

pub(crate) fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    let bytes = haystack.as_bytes();
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(needle) {
        let abs = start + pos;
        let end = abs + needle.len();
        let before_ok = abs == 0 || !bytes[abs - 1].is_ascii_alphanumeric();
        let after_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        start = abs + needle.len();
    }
    false
}

fn is_network_error(lower: &str) -> bool {
    lower.contains("econnrefused")
        || lower.contains("enotfound")
        || lower.contains("eai_again")
        || lower.contains("enetunreach")
        || lower.contains("ehostunreach")
        || lower.contains("ehostdown")
        || lower.contains("etimedout")
        || lower.contains("econnreset")
        || lower.contains("fetch failed")
        || lower.contains("connection error")
        || lower.contains("connect timeout")
        || lower.contains("socket hang up")
        || lower.contains("network error")
        || lower.contains("network unreachable")
        || lower.contains("host unreachable")
        || lower.contains("connection refused")
        || lower.contains("could not connect")
        || lower.contains("unable to connect")
}

fn is_auth_error(lower: &str) -> bool {
    contains_word(lower, "401")
        || contains_word(lower, "403")
        || contains_word(lower, "unauthorized")
        || lower.contains("authentication_error")
        || lower.contains("api key not valid")
        || lower.contains("invalid api key")
        || lower.contains("authentication failed")
}

/// Computes the composer contents after `Sent` acknowledges `submitted`.
pub(crate) fn draft_after_send(current: &str, submitted: &str) -> Option<String> {
    if current == submitted {
        Some(String::new())
    } else {
        current
            .strip_prefix(submitted)
            .map(|rest| rest.trim_start().to_string())
    }
}

/// Maps raw network or provider failure diagnostics into calm, person-facing copy.
pub(crate) fn calm_turn_error(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = if trimmed
        .get(.."internal error:".len())
        .is_some_and(|p| p.eq_ignore_ascii_case("internal error:"))
    {
        trimmed["internal error:".len()..].trim()
    } else {
        trimmed
    };
    let lower = stripped.to_ascii_lowercase();
    if is_network_error(&lower) {
        return "Could not reach the Model right now. Check your connection and try again.".into();
    }
    if is_auth_error(&lower) {
        return "The Model refused the current sign-in. Run `crowbar-agent login` in a terminal to sign in again."
            .into();
    }
    if lower.contains("lever is restarting") {
        return "The Agent is restarting after a settings change; try again once active turns finish.".into();
    }
    if lower.contains("lever is still saving") {
        return "The Agent is still finishing the previous turn; try again in a moment.".into();
    }
    if stripped.is_empty() {
        "The Model could not answer right now.".into()
    } else {
        stripped.to_string()
    }
}

/// Returns the display name where the floating fullscreen mark overlay should
/// appear, or `None` when it should be hidden.
/// While YOLO mode or a root allowance is on, the overlay shows whatever the
/// mark's state, so its sign is always in view.
pub(crate) fn fullscreen_mark_overlay_output(
    mark: Mark,
    root_sign: Option<RootSign>,
    snapshot: &compositor::Snapshot,
    drawer_up: bool,
) -> Option<String> {
    if (mark == Mark::Idle && root_sign.is_none()) || drawer_up || snapshot.locked || !snapshot.connected {
        return None;
    }
    if snapshot.active.fullscreen && snapshot.active.workspace.id == snapshot.workspace {
        return Some(snapshot.active.output.clone());
    }
    snapshot
        .clients
        .iter()
        .find(|c| c.fullscreen && c.workspace.id == snapshot.workspace)
        .map(|c| c.output.clone())
}

fn format_window_summary(win: &crowbar_protocol::lever::DesktopWindow) -> String {
    let base = if win.title.trim().is_empty() {
        format!("(untitled) ({})", win.app_id)
    } else {
        format!("{} ({})", win.title.trim(), win.app_id)
    };
    let mut extras = Vec::new();
    if let Some(mode) = win.mode.as_deref().filter(|m| !m.is_empty()) {
        extras.push(mode.to_string());
    }
    if let Some(display) = win.display.as_deref().filter(|d| !d.is_empty()) {
        extras.push(display.to_string());
    }
    if let Some(rect) = &win.rect {
        extras.push(format!("{}x{} at {},{}", rect.width, rect.height, rect.x, rect.y));
    }
    if win.attention {
        extras.push("attention".to_string());
    }
    let id_part = if win.id.trim().is_empty() {
        String::new()
    } else {
        format!(" [{}]", win.id.trim())
    };
    if extras.is_empty() {
        format!("{base}{id_part}")
    } else {
        format!("{base}{id_part} ({})", extras.join(" · "))
    }
}

/// Concise, readable lines summarizing the desktop context (baseline, delta,
/// or full MCP snapshot) carried by a turn or `desktop_context` act.
pub(crate) fn format_context_summary(ctx: &DesktopContext) -> Vec<String> {
    if let Some(delta) = &ctx.delta {
        let mut lines = Vec::new();
        if let Some((from, to)) = delta.workspace_changed {
            lines.push(format!("Workspace {from} → {to}"));
        }
        if delta.active_changed {
            match &ctx.active {
                Some(win) => lines.push(format!("Active: {}", format_window_summary(win))),
                None => lines.push("Active: none".to_string()),
            }
        }
        if !delta.opened.is_empty() {
            let items: Vec<String> = delta
                .opened
                .iter()
                .map(|w| format!("W{}: {}", w.workspace, format_window_summary(w)))
                .collect();
            lines.push(format!("Opened: {}", items.join(" · ")));
        }
        if !delta.closed.is_empty() {
            let items: Vec<String> = delta
                .closed
                .iter()
                .map(|w| format!("W{}: {}", w.workspace, format_window_summary(w)))
                .collect();
            lines.push(format!("Closed: {}", items.join(" · ")));
        }
        if !delta.moved.is_empty() {
            let items: Vec<String> = delta
                .moved
                .iter()
                .map(|m| {
                    format!(
                        "{} W{} → W{}",
                        format_window_summary(&m.window),
                        m.from_workspace,
                        m.window.workspace
                    )
                })
                .collect();
            lines.push(format!("Moved: {}", items.join(" · ")));
        }
        if !delta.retitled.is_empty() {
            let items: Vec<String> = delta
                .retitled
                .iter()
                .map(|r| {
                    let prev = if r.previous_title.trim().is_empty() {
                        "(untitled)"
                    } else {
                        r.previous_title.trim()
                    };
                    let curr = if r.window.title.trim().is_empty() {
                        "(untitled)"
                    } else {
                        r.window.title.trim()
                    };
                    let app = match &r.previous_app_id {
                        Some(prev_app) => format!("{prev_app} → {}", r.window.app_id),
                        None => r.window.app_id.clone(),
                    };
                    format!("[{}] \"{prev}\" → \"{curr}\" ({app})", r.window.id)
                })
                .collect();
            lines.push(format!("Retitled: {}", items.join(" · ")));
        }
        if lines.is_empty() {
            lines.push(format!("Workspace {}", ctx.workspace));
        }
        return lines;
    }

    let mut lines = Vec::new();
    let active = match &ctx.active {
        Some(win) => format_window_summary(win),
        None => "none".to_string(),
    };
    let mut header = format!("Workspace {} · Active: {active}", ctx.workspace);
    if let Some(pd) = ctx.pointer_display.as_deref().filter(|s| !s.is_empty()) {
        header.push_str(&format!(" · Pointer: {pd}"));
    }
    if ctx.locked {
        header.push_str(" · Locked");
    }
    lines.push(header);

    if !ctx.windows.is_empty() {
        let mut by_ws: BTreeMap<i32, Vec<String>> = BTreeMap::new();
        for win in &ctx.windows {
            by_ws.entry(win.workspace).or_default().push(format_window_summary(win));
        }
        let groups: Vec<String> = by_ws
            .into_iter()
            .map(|(ws, wins)| format!("W{ws}: {}", wins.join(", ")))
            .collect();
        lines.push(format!("Windows: {}", groups.join(" · ")));
    }

    if !ctx.displays.is_empty() {
        let displays: Vec<String> = ctx
            .displays
            .iter()
            .map(|d| {
                let pos = format!("({},{})", d.x, d.y);
                if d.scale == 120 {
                    format!("{} {}x{} at {pos}", d.name, d.width, d.height)
                } else {
                    let scale = d.scale as f32 / 120.0;
                    format!("{} {}x{} at {pos} @{:.2}x", d.name, d.width, d.height, scale)
                }
            })
            .collect();
        lines.push(format!("Displays: {}", displays.join(", ")));
    }
    lines
}
