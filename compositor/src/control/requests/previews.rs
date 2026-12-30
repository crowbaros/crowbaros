// SPDX-License-Identifier: MIT
use std::{collections::BTreeMap, time::Instant};

use crate::control::{ok_reply, shares::parse_thread_id};
use crate::{
    State,
    geometry::Rect,
    json::Value,
    model::{
        control::{PreviewStatus, WorkspacePreview},
        ids::parse_window_id,
    },
};

const MAX_PREVIEWS: usize = 8;
const MAX_WIDTH: i64 = 192;
const UNAVAILABLE: &str = "workspace preview unavailable";

fn preview_number(request: &BTreeMap<String, Value>) -> Result<u64, String> {
    match request.get("preview") {
        Some(Value::Number(number)) if *number > 0 => Ok(*number as u64),
        _ => Err("preview must be a positive number".into()),
    }
}

impl State {
    pub(in crate::control) fn workspace_preview_status(&self, preview: &WorkspacePreview) -> PreviewStatus {
        if self.locked()
            || self.agent_input_stopped()
            || self.active_agent_session_id() != Some(preview.session)
            || self.agent_surface() != Some(preview.drawer)
            || !self.is_agent_surface_visible()
            || self.agent_workspace_thread(preview.workspace) != Some(&preview.thread)
        {
            return PreviewStatus::Ended;
        }
        let mut found = false;
        let mut waiting = self.showing_idle_art() || self.ask_or_cover_active();
        for window in self
            .window_stack()
            .iter()
            .filter(|w| w.workspace == preview.workspace && !w.minimized)
        {
            if window.thread.as_ref() != Some(&preview.thread)
                || self.is_agent_window(window.surface)
                || self.only_the_person_uses(window.surface)
            {
                return PreviewStatus::Ended;
            }
            waiting |= !self.is_program_told(window.surface);
            found |= window.surface == preview.window;
        }
        if !found {
            PreviewStatus::Ended
        } else if waiting
            || (self.is_agent_window(preview.drawer) && self.window_area_covered(preview.drawer, preview.area))
        {
            PreviewStatus::Paused
        } else {
            PreviewStatus::Visible
        }
    }

    pub(super) fn open_workspace_preview(
        &mut self,
        id: u64,
        request: &BTreeMap<String, Value>,
    ) -> Result<String, String> {
        let number = preview_number(request)?;
        let thread = parse_thread_id(request.get("thread"))?;
        let Some(Value::String(window)) = request.get("window") else {
            return Err("a window is required".into());
        };
        let preview = WorkspacePreview {
            number,
            status: PreviewStatus::Visible,
            area: None,
            session: self.active_agent_session_id().ok_or(UNAVAILABLE)?,
            drawer: self.agent_surface().ok_or(UNAVAILABLE)?,
            workspace: self.agent_workspace_of(&thread).ok_or(UNAVAILABLE)?,
            thread,
            window: parse_window_id(window).ok_or(UNAVAILABLE)?,
        };
        if !self.shares.has_recent_human_input(Instant::now())
            || self.workspace_preview_status(&preview) != PreviewStatus::Visible
        {
            return Err(UNAVAILABLE.into());
        }
        let connection = self.controls.connection_mut(id).ok_or(UNAVAILABLE)?;
        if connection.previews.len() >= MAX_PREVIEWS || connection.previews.iter().any(|p| p.number == number) {
            return Err(UNAVAILABLE.into());
        }
        self.shares.spend_human_input();
        connection.previews.push(preview);
        Ok(ok_reply())
    }

    pub(super) fn close_workspace_preview(
        &mut self,
        id: u64,
        request: &BTreeMap<String, Value>,
    ) -> Result<String, String> {
        let number = preview_number(request)?;
        self.controls
            .connection_mut(id)
            .ok_or(UNAVAILABLE)?
            .close_preview(number);
        Ok(ok_reply())
    }

    pub(super) fn workspace_preview_area(
        &mut self,
        id: u64,
        request: &BTreeMap<String, Value>,
    ) -> Result<String, String> {
        let number = preview_number(request)?;
        let coordinate = |name: &str, min| match request.get(name) {
            Some(Value::Number(n)) if (min..=i64::from(u16::MAX)).contains(n) => Ok(*n as i32),
            _ => Err(format!("invalid preview {name}")),
        };
        let area = Rect::new(
            coordinate("x", 0)?,
            coordinate("y", 0)?,
            coordinate("width", 1)?,
            coordinate("height", 1)?,
        );
        let preview = self
            .controls
            .connection_mut(id)
            .and_then(|connection| connection.previews.iter_mut().find(|p| p.number == number))
            .ok_or(UNAVAILABLE)?;
        preview.area = Some(area);
        Ok(ok_reply())
    }

    pub(super) fn workspace_preview(&mut self, id: u64, request: &BTreeMap<String, Value>) -> Result<String, String> {
        let number = preview_number(request)?;
        let Some(Value::Number(width @ 8..=MAX_WIDTH)) = request.get("width") else {
            return Err("invalid preview width".into());
        };
        self.update_workspace_previews(Self::workspace_preview_status);
        let preview = self
            .controls
            .connection(id)
            .and_then(|connection| connection.previews.iter().find(|p| p.number == number))
            .ok_or(UNAVAILABLE)?;
        if self.is_agent_window(preview.drawer) && preview.area.is_none() {
            return Err("a popped-out preview needs its area".into());
        }
        if preview.status == PreviewStatus::Paused {
            return Ok(format!(r#"{{"reply":"workspace_preview_paused","preview":{number}}}"#));
        }
        let scene = self
            .workspace_preview_scene(preview.workspace, *width as i32)
            .ok_or(UNAVAILABLE)?;
        let image = self.render_capture(&scene).map_err(|_| UNAVAILABLE)?;
        let mut reply = format!(
            r#"{{"reply":"workspace_preview","preview":{number},"width":{},"height":{},"rgb":""#,
            image.width, image.height
        );
        const HEX: &[u8; 16] = b"0123456789abcdef";
        reply.reserve(image.pixels.len() * 6 + 2);
        for pixel in image.pixels {
            let [_, r, g, b] = pixel.to_be_bytes();
            for byte in [r, g, b] {
                reply.push(char::from(HEX[usize::from(byte >> 4)]));
                reply.push(char::from(HEX[usize::from(byte & 15)]));
            }
        }
        reply.push_str(r#""}"#);
        Ok(reply)
    }
}
