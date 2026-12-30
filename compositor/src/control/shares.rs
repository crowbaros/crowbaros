use std::fmt::Write as _;
use std::{collections::BTreeMap, time::Instant};

use crate::{
    State,
    json::Value,
    log,
    model::{
        ids::parse_window_id,
        shares::{ShareGrant, ShareScope, ShareTarget},
    },
};

/// Maximum length of a thread identifier accepted on the share ops.
const MAX_THREAD_ID_BYTES: usize = 128;
/// Maximum length of an optional single-use share token.
const MAX_SHARE_TOKEN_BYTES: usize = 128;

/// Whether a share is given for a recording: what the desktop plays always is,
/// and a window or a display where the request says so.
fn is_for_recording(request: &BTreeMap<String, Value>, target: &ShareTarget) -> Result<bool, String> {
    let said = match request.get("recording") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(said)) => *said,
        Some(_) => return Err("recording must be true or false".into()),
    };
    let seen = matches!(target, ShareTarget::Window(_) | ShareTarget::Display(_));
    Ok(*target == ShareTarget::DesktopSound || said && seen)
}

impl State {
    /// Shell control op `grant_share`.
    pub(crate) fn control_grant_share(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        if self.locked() {
            return Err("cannot grant a share while the desktop is locked".into());
        }
        if !self.is_agent_surface_visible() {
            return Err("cannot grant a share while the Agent's surface is not shown".into());
        }
        if !self.shares.has_recent_human_input(Instant::now()) {
            return Err("share grant requires recent real human input on the Agent's surface".into());
        }
        let Some(session_id) = self.active_agent_session_id() else {
            return Err("cannot grant a share while no Agent is connected".into());
        };
        let thread = parse_thread_id(request.get("thread"))?;
        let scope = match request.get("scope") {
            Some(Value::String(s)) if s == "once" => ShareScope::Once,
            Some(Value::String(s)) if s == "allowance" => ShareScope::Allowance,
            _ => return Err("scope must be \"once\" or \"allowance\"".into()),
        };
        let target = self.parse_share_target(request.get("kind"), request.get("target"), true)?;
        let token = parse_optional_token(request.get("token"))?;
        if token.is_some() && scope != ShareScope::Once {
            return Err("token is only valid for \"once\" shares".into());
        }
        let grant = ShareGrant {
            session_id,
            workspace: self.workspace_showing_for(&target),
            for_recording: is_for_recording(request, &target)?,
        };
        // Each real human press authorizes at most one grant.
        self.shares.spend_human_input();
        self.shares.grant(scope, &thread, target.clone(), token, grant);
        log::info!(
            "share granted thread={thread} kind={} scope={scope:?}",
            target.kind_str()
        );
        Ok(())
    }

    /// Shell control op `grant_shares`: atomically grants a clipboard Share, a
    /// visual (window or display) Share, a Share of the desktop's sound, or
    /// several of them, for a single `thread` from
    /// one real human press on the Agent's surface, consuming the input token
    /// once after validating all targets.
    pub(crate) fn control_grant_shares(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        if self.locked() {
            return Err("cannot grant a share while the desktop is locked".into());
        }
        if !self.is_agent_surface_visible() {
            return Err("cannot grant a share while the Agent's surface is not shown".into());
        }
        if !self.shares.has_recent_human_input(Instant::now()) {
            return Err("share grant requires recent real human input on the Agent's surface".into());
        }
        let Some(session_id) = self.active_agent_session_id() else {
            return Err("cannot grant a share while no Agent is connected".into());
        };
        let thread = parse_thread_id(request.get("thread"))?;
        let mut grants: Vec<(ShareTarget, ShareScope, Option<String>)> = Vec::new();
        if let Some(val) = request.get("clipboard_scope")
            && !matches!(val, Value::Null)
        {
            let scope = parse_share_scope(Some(val))?;
            let token = parse_optional_token(request.get("clipboard_token"))?;
            if token.is_some() && scope != ShareScope::Once {
                return Err("clipboard_token is only valid for \"once\" shares".into());
            }
            grants.push((ShareTarget::Clipboard, scope, token));
        }
        let has_visual = request.get("visual_kind").is_some_and(|v| !matches!(v, Value::Null))
            || request.get("visual_target").is_some_and(|v| !matches!(v, Value::Null))
            || request.get("visual_scope").is_some_and(|v| !matches!(v, Value::Null));
        if has_visual {
            let kind_val = request.get("visual_kind");
            match kind_val {
                Some(Value::String(s)) if matches!(s.as_str(), "window" | "display") => {}
                _ => return Err("visual_kind must be \"window\" or \"display\"".into()),
            }
            let target = self.parse_share_target(kind_val, request.get("visual_target"), true)?;
            let scope = parse_share_scope(request.get("visual_scope"))?;
            let token = parse_optional_token(request.get("visual_token"))?;
            if token.is_some() && scope != ShareScope::Once {
                return Err("visual_token is only valid for \"once\" shares".into());
            }
            grants.push((target, scope, token));
        }
        if let Some(val) = request.get("desktop_sound_scope")
            && !matches!(val, Value::Null)
        {
            let scope = parse_share_scope(Some(val))?;
            let token = parse_optional_token(request.get("desktop_sound_token"))?;
            if token.is_some() && scope != ShareScope::Once {
                return Err("desktop_sound_token is only valid for \"once\" shares".into());
            }
            grants.push((ShareTarget::DesktopSound, scope, token));
        }
        let has_use = request.get("use_kind").is_some_and(|v| !matches!(v, Value::Null))
            || request.get("use_target").is_some_and(|v| !matches!(v, Value::Null))
            || request.get("use_scope").is_some_and(|v| !matches!(v, Value::Null));
        if has_use {
            let kind_val = request.get("use_kind");
            match kind_val {
                Some(Value::String(s)) if matches!(s.as_str(), "use_window" | "use_display") => {}
                _ => return Err("use_kind must be \"use_window\" or \"use_display\"".into()),
            }
            let target = self.parse_share_target(kind_val, request.get("use_target"), true)?;
            let scope = parse_share_scope(request.get("use_scope"))?;
            let token = parse_optional_token(request.get("use_token"))?;
            if token.is_some() && scope != ShareScope::Once {
                return Err("use_token is only valid for \"once\" shares".into());
            }
            grants.push((target, scope, token));
        }
        if grants.is_empty() {
            return Err("grant_shares requires at least one share grant".into());
        }
        let grants: Vec<_> = grants
            .into_iter()
            .map(|(target, scope, token)| Ok((is_for_recording(request, &target)?, target, scope, token)))
            .collect::<Result<_, String>>()?;
        // Single real human press authorizes this single atomic batch.
        self.shares.spend_human_input();
        for (for_recording, target, scope, token) in grants {
            let grant = ShareGrant {
                session_id,
                workspace: self.workspace_showing_for(&target),
                for_recording,
            };
            self.shares.grant(scope, &thread, target.clone(), token, grant);
            log::info!(
                "share granted thread={thread} kind={} scope={scope:?}",
                target.kind_str()
            );
        }
        Ok(())
    }

    /// The workspace a share is pinned to: the one its display shows, which
    /// is an Agent's workspace while the person visits one there, and
    /// otherwise the person's.
    fn workspace_showing_for(&self, target: &ShareTarget) -> u32 {
        match target {
            ShareTarget::Display(name) | ShareTarget::UseDisplay(name) => self
                .outputs()
                .iter()
                .find(|output| output.name == *name)
                .map_or(self.workspace(), |output| self.workspace_on_output(output.number)),
            _ => self.workspace(),
        }
    }

    /// Shell control op `revoke_share`.
    pub(crate) fn control_revoke_share(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        let thread = parse_thread_id(request.get("thread"))?;
        let token = parse_optional_token(request.get("token"))?;
        match request.get("kind") {
            None | Some(Value::Null) => {
                if request.get("target").is_some_and(|v| !matches!(v, Value::Null)) {
                    return Err("target requires kind".into());
                }
                if token.is_some() {
                    return Err("token requires kind".into());
                }
                self.shares.revoke_thread(&thread);
                self.end_workspace_previews_where(|_, preview| preview.thread == thread);
                self.agent_input_share_revoked(&thread);
            }
            Some(kind_val) => {
                let kind = match kind_val {
                    Value::String(s) => s.as_str(),
                    _ => return Err("kind must be a string".into()),
                };
                if let Some(tok) = token {
                    let target = self.parse_share_target(Some(kind_val), request.get("target"), false)?;
                    self.shares.revoke_once(&thread, &target, tok);
                    if target.is_use() {
                        self.agent_input_share_revoked(&thread);
                    }
                    return Ok(());
                }
                match request.get("target") {
                    None | Some(Value::Null) => {
                        if !matches!(
                            kind,
                            "clipboard" | "desktop_sound" | "window" | "display" | "use_window" | "use_display"
                        ) {
                            return Err(format!("unknown share kind {kind:?}"));
                        }
                        self.shares.revoke_kind(&thread, kind);
                        if matches!(kind, "use_window" | "use_display") {
                            self.agent_input_share_revoked(&thread);
                        }
                    }
                    Some(_) => {
                        let target = self.parse_share_target(Some(kind_val), request.get("target"), false)?;
                        self.shares.revoke_target(&thread, &target);
                        if target.is_use() {
                            self.agent_input_share_revoked(&thread);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Shell control op `bind_share`: rebinds an already human-verified
    /// `"pending:..."` share (created when starting a new thread) to the real
    /// thread ID assigned by Lever.
    pub(crate) fn control_bind_share(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        let from = parse_thread_id(request.get("from"))?;
        let thread = parse_thread_id(request.get("thread"))?;
        if !from.starts_with("pending:") {
            return Err("from must be a pending share key".into());
        }
        if thread.starts_with("pending:") {
            return Err("thread must not be a pending share key".into());
        }
        self.shares.rebind_thread(&from, &thread);
        self.agent_input_rebind_thread(&from, &thread);
        Ok(())
    }

    /// Shell control op `list_shares`.
    pub(crate) fn control_list_shares_reply(&self) -> String {
        let allowances = self.shares.allowances_json();
        let turn_uses = self.shares.turn_uses_json();
        let active_uses = self.agent_active_uses_json();
        let active_streams = self.active_streams_json();
        let mut out = format!(r#"{{"reply":"shares","allowances":{allowances}"#);
        if turn_uses != "[]" {
            let _ = write!(out, r#","turn_uses":{turn_uses}"#);
        }
        if active_uses != "[]" {
            let _ = write!(out, r#","active_uses":{active_uses}"#);
        }
        if active_streams != "[]" {
            let _ = write!(out, r#","active_streams":{active_streams}"#);
        }
        if self.agent_input_stopped() {
            out.push_str(r#","stopped":true"#);
        }
        out.push('}');
        out
    }

    fn parse_share_target(
        &self,
        kind: Option<&Value>,
        target: Option<&Value>,
        require_live: bool,
    ) -> Result<ShareTarget, String> {
        let kind = match kind {
            Some(Value::String(s)) => s.as_str(),
            _ => {
                return Err(
                    "kind must be \"clipboard\", \"desktop_sound\", \"window\", \"display\", \"use_window\", or \"use_display\""
                        .into(),
                );
            }
        };
        match kind {
            "clipboard" => {
                if target.is_some_and(|v| !matches!(v, Value::Null)) {
                    return Err("clipboard share takes no target".into());
                }
                Ok(ShareTarget::Clipboard)
            }
            "desktop_sound" => {
                if target.is_some_and(|v| !matches!(v, Value::Null)) {
                    return Err("desktop sound share takes no target".into());
                }
                Ok(ShareTarget::DesktopSound)
            }
            "window" | "use_window" => {
                let Some(Value::String(id)) = target else {
                    return Err("window share requires a window ID target".into());
                };
                let surface = parse_window_id(id).ok_or_else(|| "invalid window ID".to_string())?;
                if require_live {
                    let exists = self
                        .window_stack()
                        .iter()
                        .any(|w| w.surface == surface && !self.is_agent_window(w.surface));
                    if !exists {
                        return Err("no such shareable window".into());
                    }
                    if kind == "use_window" && self.only_the_person_uses(surface) {
                        return Err("only you can use that app's windows".into());
                    }
                    if kind == "use_window" && !self.is_program_told(surface) {
                        return Err("which app that window belongs to is not known yet, try again in a moment".into());
                    }
                }
                if kind == "use_window" {
                    Ok(ShareTarget::UseWindow(surface))
                } else {
                    Ok(ShareTarget::Window(surface))
                }
            }
            "display" | "use_display" => {
                let Some(Value::String(name)) = target else {
                    return Err("display share requires a display name target".into());
                };
                if name.is_empty() {
                    return Err("display share requires a non-empty display name".into());
                }
                if require_live && !self.outputs().iter().any(|o| o.name == *name) {
                    return Err(format!("no output {name:?}"));
                }
                if kind == "use_display" {
                    Ok(ShareTarget::UseDisplay(name.clone()))
                } else {
                    Ok(ShareTarget::Display(name.clone()))
                }
            }
            _ => Err(format!("unknown share kind {kind:?}")),
        }
    }
}

pub(crate) fn parse_thread_id(val: Option<&Value>) -> Result<String, String> {
    match val {
        Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_THREAD_ID_BYTES => Ok(s.clone()),
        _ => Err("thread must be a non-empty string".into()),
    }
}

fn parse_optional_token(val: Option<&Value>) -> Result<Option<String>, String> {
    match val {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_SHARE_TOKEN_BYTES => Ok(Some(s.clone())),
        _ => Err("token must be a non-empty string".into()),
    }
}

fn parse_share_scope(val: Option<&Value>) -> Result<ShareScope, String> {
    match val {
        Some(Value::String(s)) if s == "once" => Ok(ShareScope::Once),
        Some(Value::String(s)) if s == "allowance" => Ok(ShareScope::Allowance),
        _ => Err("scope must be \"once\" or \"allowance\"".into()),
    }
}
