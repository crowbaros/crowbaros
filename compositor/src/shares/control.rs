use std::{collections::BTreeMap, time::Instant};

use super::{MAX_SHARE_TOKEN_BYTES, MAX_THREAD_ID_BYTES};
use crate::{
    State,
    json::{Value, quote},
    log,
    model::{
        ids::parse_window_id,
        shares::{ShareGrant, ShareScope, ShareTarget},
    },
};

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
        // Each real human press authorizes at most one grant.
        self.shares.clear_human_input();
        let grant = ShareGrant {
            session_id,
            workspace: self.workspace_showing_for(&target),
        };
        match scope {
            ShareScope::Once => {
                self.shares.once.insert((thread.clone(), target.clone(), token), grant);
            }
            ShareScope::Allowance => {
                self.shares.allowances.insert((thread.clone(), target.clone()), grant);
            }
        }
        log::info!(
            "share granted thread={thread} kind={} scope={scope:?}",
            target.kind_str()
        );
        Ok(())
    }

    /// Shell control op `grant_shares`: atomically grants one clipboard Share
    /// and/or one visual (window or display) Share for a single `thread` from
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
        // Single real human press authorizes this single atomic batch.
        self.shares.clear_human_input();
        for (target, scope, token) in grants {
            let grant = ShareGrant {
                session_id,
                workspace: self.workspace_showing_for(&target),
            };
            match scope {
                ShareScope::Once => {
                    self.shares.once.insert((thread.clone(), target.clone(), token), grant);
                }
                ShareScope::Allowance => {
                    self.shares.allowances.insert((thread.clone(), target.clone()), grant);
                }
            }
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
                .outputs
                .iter()
                .find(|output| output.name == *name)
                .map_or(self.workspace, |output| self.workspace_on_output(output.number)),
            _ => self.workspace,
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
                self.shares.once.retain(|(t, _, _), _| t != &thread);
                self.shares.allowances.retain(|(t, _), _| t != &thread);
                self.agent_input_share_revoked(&thread);
            }
            Some(kind_val) => {
                let kind = match kind_val {
                    Value::String(s) => s.as_str(),
                    _ => return Err("kind must be a string".into()),
                };
                if let Some(tok) = token {
                    let target = self.parse_share_target(Some(kind_val), request.get("target"), false)?;
                    self.shares.once.remove(&(thread.clone(), target.clone(), Some(tok)));
                    if target.is_use() {
                        self.agent_input_share_revoked(&thread);
                    }
                    return Ok(());
                }
                match request.get("target") {
                    None | Some(Value::Null) => {
                        let matches_kind = |target: &ShareTarget| target.kind_str() == kind;
                        if !matches!(kind, "clipboard" | "window" | "display" | "use_window" | "use_display") {
                            return Err(format!("unknown share kind {kind:?}"));
                        }
                        self.shares
                            .once
                            .retain(|(t, k, _), _| !(t == &thread && matches_kind(k)));
                        self.shares
                            .allowances
                            .retain(|(t, k), _| !(t == &thread && matches_kind(k)));
                        if matches!(kind, "use_window" | "use_display") {
                            self.agent_input_share_revoked(&thread);
                        }
                    }
                    Some(_) => {
                        let target = self.parse_share_target(Some(kind_val), request.get("target"), false)?;
                        self.shares.once.retain(|(t, k, _), _| !(t == &thread && k == &target));
                        self.shares.allowances.remove(&(thread.clone(), target.clone()));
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
        let moved_once: Vec<(ShareTarget, Option<String>, ShareGrant)> = self
            .shares
            .once
            .iter()
            .filter(|((t, _, _), _)| t == &from)
            .map(|((_, k, tok), g)| (k.clone(), tok.clone(), *g))
            .collect();
        for (target, token, grant) in moved_once {
            self.shares.once.remove(&(from.clone(), target.clone(), token.clone()));
            self.shares.once.insert((thread.clone(), target, token), grant);
        }
        let moved_allow: Vec<(ShareTarget, ShareGrant)> = self
            .shares
            .allowances
            .iter()
            .filter(|((t, _), _)| t == &from)
            .map(|((_, k), g)| (k.clone(), *g))
            .collect();
        for (target, grant) in moved_allow {
            self.shares.allowances.remove(&(from.clone(), target.clone()));
            self.shares.allowances.insert((thread.clone(), target), grant);
        }
        self.agent_input_rebind_thread(&from, &thread);
        Ok(())
    }

    /// Shell control op `list_shares`.
    pub(crate) fn control_list_shares_reply(&self) -> String {
        let allowances = self.shares.allowances_json();
        let turn_uses = self.shares.turn_uses_json();
        let active_uses = self.agent_input.active_uses_json();
        let active_streams = self.active_streams_json();
        let mut out = format!(r#"{{"reply":"shares","allowances":{allowances}"#);
        if turn_uses != "[]" {
            out.push_str(&format!(r#","turn_uses":{turn_uses}"#));
        }
        if active_uses != "[]" {
            out.push_str(&format!(r#","active_uses":{active_uses}"#));
        }
        if active_streams != "[]" {
            out.push_str(&format!(r#","active_streams":{active_streams}"#));
        }
        if self.agent_input.global_stop {
            out.push_str(r#","stopped":true"#);
        }
        out.push('}');
        out
    }

    /// Revokes all shares, allowances, and Agent input state for `thread`.
    pub(crate) fn revoke_thread_shares_for_thread(&mut self, thread: &str) {
        self.shares.once.retain(|(t, _, _), _| t != thread);
        self.shares.allowances.retain(|(t, _), _| t != thread);
        self.end_root_allowance(thread, true);
        self.agent_input_thread_ended(thread);
    }

    /// Renders a capture scene into CPU pixels (for shared-memory capture
    /// buffers), using the GPU backend when available and falling back to the
    /// CPU renderer for non-GPU scenes.
    pub(crate) fn render_capture(
        &mut self,
        scene: &crate::model::scene::Scene,
    ) -> Result<crate::image::Image, &'static str> {
        if let Some(mut backend) = self.backend.take() {
            let gpu = backend.capture_scene_gpu(self, scene);
            self.backend = Some(backend);
            if let Some(image) = gpu {
                self.captures.shm_draws += 1;
                self.captures.gpu_readbacks += 1;
                return Ok(image);
            }
        }
        if let Some(gles) = self.dmabufs.gpu_context() {
            let mut renderer = self
                .capture_renderer
                .take()
                .unwrap_or_else(|| crate::model::render::Renderer::new(gles));
            let rendered = renderer.draw_to_image(self, scene);
            self.capture_renderer = Some(renderer);
            if let Ok(image) = rendered {
                self.captures.shm_draws += 1;
                self.captures.gpu_readbacks += 1;
                return Ok(image);
            }
        }
        if self.scene_has_gpu_content(scene) {
            return Err("GPU capture failed for a hardware-rendered surface");
        }
        self.captures.shm_draws += 1;
        Ok(self.draw_scene(scene))
    }

    /// Draws a capture scene straight into an already-prepared GPU dma-buf
    /// render `target` inside `draw_damage`, with zero CPU pixel readback (ADR 0047).
    pub(crate) fn render_capture_to_dmabuf_target(
        &mut self,
        target: &fulcrum_sys::gles::Target,
        scene: &crate::model::scene::Scene,
        draw_damage: &[crate::geometry::Rect],
    ) -> Result<(), &'static str> {
        let mut drew = false;
        if let Some(mut backend) = self.backend.take() {
            drew = backend.render_scene_to_target(self, scene, target, draw_damage);
            self.backend = Some(backend);
        }
        if !drew && let Some(gles) = self.dmabufs.gpu_context() {
            let mut renderer = self
                .capture_renderer
                .take()
                .unwrap_or_else(|| crate::model::render::Renderer::new(gles));
            renderer.draw(self, scene, target, draw_damage);
            self.capture_renderer = Some(renderer);
            drew = true;
        }
        if !drew {
            return Err("no GPU renderer available for dma-buf capture");
        }
        self.captures.dmabuf_draws += 1;
        Ok(())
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
                    "kind must be \"clipboard\", \"window\", \"display\", \"use_window\", or \"use_display\"".into(),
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
            "window" | "use_window" => {
                let Some(Value::String(id)) = target else {
                    return Err("window share requires a window ID target".into());
                };
                let surface = parse_window_id(id).ok_or_else(|| "invalid window ID".to_string())?;
                if require_live {
                    let exists = self
                        .windows
                        .iter()
                        .any(|w| w.surface == surface && !self.is_agent_window(w.surface));
                    if !exists {
                        return Err("no such shareable window".into());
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
                if require_live && !self.outputs.iter().any(|o| o.name == *name) {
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

    pub(crate) fn emit_share_take(&mut self, thread: &str, kind: &str, target: Option<&str>) {
        let target_json = target.map_or_else(|| "null".to_string(), quote);
        let fields = format!(
            r#""thread":{},"kind":{},"target":{target_json}"#,
            quote(thread),
            quote(kind)
        );
        self.control_event_with("share_take", &fields);
        self.notify_thread_share_take(thread, kind, target);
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
