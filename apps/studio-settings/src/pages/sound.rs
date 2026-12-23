// SPDX-License-Identifier: MIT
//! Sound page: PipeWire / WirePlumber outputs, microphones, volume, mute, and live sync.

mod slider;

use crate::Settings;
use crate::async_state::AsyncState;
use crate::layout::Layout;
use crate::pages::common::{DeviceName, message_card, page_header, tab_focus, toggled, unavailable_card};
use crate::pages::{PageId, SettingsPage, choices};
use crate::sound::AudioBackend;
use crate::theme::Palette;
use crowbar_actions::sound::{AudioEndpoint, Change, EndpointKind, SoundSetArgs, SoundSnapshot, Target};
use crowbar_actions::{ActionError, ErrorKind};
use crowbar_ui::{TEXT_SECTION, TEXT_SUPPORTING, card, compact::signal, toggle_pill};
use gpui::{Context, Div, FocusHandle, Role, Window, div, prelude::*, px, rgb};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, mpsc};

fn feedback(change: Change) -> (&'static str, &'static str) {
    match change {
        Change::Default {} => ("default", "Default audio device updated."),
        Change::Mute { .. } => ("mute", "Mute state updated."),
        Change::Volume { .. } => ("volume", "Volume updated."),
    }
}

fn device_label(kind: EndpointKind, default: bool) -> &'static str {
    match (kind, default) {
        (EndpointKind::Output, true) => "Default output",
        (EndpointKind::Output, false) => "Output",
        (EndpointKind::Input, true) => "Default microphone",
        (EndpointKind::Input, false) => "Microphone",
    }
}

struct Controls {
    target: Target,
    volume: FocusHandle,
    mute: FocusHandle,
    set_default: FocusHandle,
    name_clipped: Rc<Cell<bool>>,
}

impl Controls {
    fn new(target: Target, cx: &mut Context<Settings>) -> Self {
        Self {
            target,
            volume: tab_focus(cx),
            mute: tab_focus(cx),
            set_default: tab_focus(cx),
            name_clipped: Rc::default(),
        }
    }

    fn focused(&self, window: &Window) -> bool {
        self.volume.is_focused(window) || self.mute.is_focused(window) || self.set_default.is_focused(window)
    }
}

fn endpoints(snapshot: &SoundSnapshot) -> impl Iterator<Item = (EndpointKind, &AudioEndpoint)> {
    [EndpointKind::Output, EndpointKind::Input]
        .into_iter()
        .flat_map(move |kind| {
            let list = kind.endpoints(snapshot);
            list.iter()
                .filter(|e| e.is_default)
                .chain(list.iter().filter(|e| !e.is_default))
                .map(move |e| (kind, e))
        })
}

/// Pure, GPUI-independent state machine for the Sound page.
pub(crate) struct SoundState {
    pub(crate) async_state: AsyncState<SoundSnapshot>,
    pub(crate) watcher_started: bool,
    /// Whether the watcher reported a change while the page made one, so
    /// which came last is not known.
    overtaken: bool,
}

impl SoundState {
    pub(crate) fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
            watcher_started: false,
            overtaken: false,
        }
    }

    pub(crate) fn begin_refresh(&mut self) -> bool {
        self.async_state.begin_refresh()
    }

    pub(crate) fn finish_refresh(&mut self, result: Result<SoundSnapshot, ActionError>) {
        match result {
            Ok(snapshot) => self.async_state.finish_ready(snapshot),
            Err(err) if err.kind == ErrorKind::Unavailable => self.async_state.finish_unavailable(err.message),
            Err(err) => self.async_state.finish_load_failed(err.message),
        }
    }

    /// Applies an external PipeWire watcher snapshot only when it actually changed,
    /// preserving any in-flight mutation busy-lock or inline error.
    pub(crate) fn apply_synced_snapshot(&mut self, snapshot: SoundSnapshot) -> bool {
        if self.async_state.value() == Some(&snapshot) {
            return false;
        }
        if !self.async_state.is_in_flight() && self.async_state.error().is_none() {
            self.async_state.status.clear();
        }
        self.overtaken |= self.async_state.is_in_flight();
        self.async_state.sync_value(snapshot);
        true
    }

    pub(crate) fn begin_mutation(&mut self) -> bool {
        self.overtaken = false;
        self.async_state.begin_mutation("Updating audio…")
    }

    pub(crate) fn finish_mutation(
        &mut self,
        status: &str,
        result: Result<SoundSnapshot, ActionError>,
    ) -> Result<(), String> {
        match result {
            Ok(snapshot) => {
                self.async_state.finish_mutation_ok(snapshot, status);
                Ok(())
            }
            Err(err) => {
                let msg = match err.kind {
                    ErrorKind::Conflict => "Audio devices changed. Choose Refresh and try again.".to_string(),
                    _ => err.message,
                };
                self.async_state
                    .finish_mutation_err(msg.clone(), "Audio change failed.");
                Err(msg)
            }
        }
    }

    pub(crate) fn compact_notice(&self) -> Option<&'static str> {
        let state = &self.async_state;
        if state.is_loading() {
            Some("Reading…")
        } else if state.busy {
            Some("Updating…")
        } else if state.error().is_some() {
            None
        } else if state.unavailable().is_some() {
            Some("Unavailable")
        } else if let Some(snapshot) = state.value() {
            Some(if snapshot.outputs.is_empty() && snapshot.inputs.is_empty() {
                "No devices"
            } else if state.status.is_empty() {
                "Changes are live"
            } else {
                "Updated"
            })
        } else {
            None
        }
    }

    pub(crate) fn footer_status(&self) -> String {
        if !self.async_state.status.is_empty() {
            self.async_state.status.clone()
        } else if self.async_state.is_loading() {
            "Reading PipeWire audio devices…".into()
        } else if self.async_state.unavailable().is_some() {
            "PipeWire audio unavailable".into()
        } else if let Some(snd) = self.async_state.value() {
            if let Some(sink) = snd
                .outputs
                .iter()
                .find(|s| s.is_default)
                .or_else(|| snd.outputs.first())
            {
                if sink.muted {
                    format!("Output: {} · Muted", sink.name)
                } else {
                    format!("Output: {} · {}%", sink.name, sink.volume_percent)
                }
            } else {
                "No output devices".into()
            }
        } else {
            "PipeWire ready".into()
        }
    }
}

pub(crate) struct SoundPage {
    pub(crate) state: SoundState,
    backend: Arc<dyn AudioBackend>,
    controls: Vec<Controls>,
    drag: Option<slider::Drag>,
}

fn device_layout(snapshot: &SoundSnapshot) -> impl Iterator<Item = (EndpointKind, u32, &str, bool)> {
    endpoints(snapshot).map(|(kind, ep)| (kind, ep.id, ep.name.as_str(), ep.is_default))
}

impl Settings {
    pub(crate) fn sync_sound(&mut self, snapshot: SoundSnapshot, cx: &mut Context<Self>) {
        let sinks = snapshot.outputs.len();
        let sources = snapshot.inputs.len();
        let state = &mut self.pages.sound.state;
        let rearranged = state
            .async_state
            .value()
            .is_some_and(|before| device_layout(before).ne(device_layout(&snapshot)));
        if state.apply_synced_snapshot(snapshot) {
            if self.page == PageId::Sound && rearranged {
                self.navigation.browsing = false;
                self.navigation.reveal = true;
            }
            log::info!("STUDIO event=sound-synced sinks={sinks} sources={sources}");
            cx.notify();
        }
    }
}

impl SoundPage {
    pub(crate) fn new(backend: Arc<dyn AudioBackend>) -> Self {
        Self {
            state: SoundState::new(),
            backend,
            controls: Vec::new(),
            drag: None,
        }
    }

    pub(crate) fn clipped_name(&self, window: &Window) -> Option<&str> {
        if self.state.async_state.is_in_flight() {
            return None;
        }
        self.controls
            .iter()
            .find(|row| row.focused(window) && row.name_clipped.get())
            .map(|row| row.target.name.as_str())
    }

    fn start_watcher(&mut self, cx: &mut Context<Settings>) {
        if self.state.watcher_started {
            return;
        }
        self.state.watcher_started = true;
        let (tx, rx) = mpsc::channel();
        self.backend.spawn_watcher(tx);
        cx.spawn(async move |this, cx| {
            let mut receiver = rx;
            loop {
                let next_task = cx.background_executor().spawn(async move {
                    let received = receiver.recv().ok();
                    (received, receiver)
                });
                let (received, back) = next_task.await;
                receiver = back;
                let Some(snapshot) = received else {
                    break;
                };
                let updated = this.update(cx, |this, cx| this.sync_sound(snapshot, cx));
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn set_level(&mut self, target: Target, level: u32, cx: &mut Context<Settings>) {
        if self
            .state
            .async_state
            .value()
            .and_then(|s| target.find(s))
            .is_some_and(|ep| ep.volume_percent != level)
        {
            self.mutate_sound(target, Change::Volume { percent: level }, cx);
        }
    }

    fn mutate_sound(&mut self, target: Target, change: Change, cx: &mut Context<Settings>) {
        if self.state.async_state.value().and_then(|s| target.find(s)).is_none() || !self.state.begin_mutation() {
            return;
        }
        self.drag = None;
        let id = target.id;
        let (op, status) = feedback(change);
        let backend = Arc::clone(&self.backend);
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { backend.set(&SoundSetArgs { target, change }) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match this.pages.sound.state.finish_mutation(status, result) {
                    Ok(()) => log::info!("STUDIO event=sound-updated id={id} op={op}"),
                    Err(msg) => log::warn!("STUDIO event=sound-update-failed id={id} op={op} {msg}"),
                }
                if this.page == PageId::Sound {
                    this.navigation.reveal = true;
                }
                if std::mem::take(&mut this.pages.sound.state.overtaken) {
                    this.pages.sound.read_again(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn read_again(&self, cx: &mut Context<Settings>) {
        let backend = Arc::clone(&self.backend);
        let task = cx.background_executor().spawn(async move { backend.fetch() });
        cx.spawn(async move |this, cx| {
            if let Ok(snapshot) = task.await {
                let _ = this.update(cx, |this, cx| this.sync_sound(snapshot, cx));
            }
        })
        .detach();
    }
}

impl Controls {
    fn render(
        &self,
        endpoint: &AudioEndpoint,
        page: &SoundPage,
        default_column: bool,
        p: Palette,
        window: &Window,
        cx: &Context<Settings>,
    ) -> Div {
        let compact = Layout::fit(window) == Layout::Compact;
        let stacked = choices::stacked(window);
        let enabled = !page.state.async_state.is_in_flight();
        let muted = endpoint.muted;
        let label = device_label(self.target.kind, endpoint.is_default);
        let short_mic = stacked && !endpoint.is_default && self.target.kind == EndpointKind::Input;
        let level = page
            .drag
            .as_ref()
            .filter(|d| d.target == self.target)
            .map_or(endpoint.volume_percent, |d| d.level);
        let leading = compact && page.controls.first().is_some_and(|row| row.target == self.target);
        let controls = if stacked && !endpoint.is_default { 50. } else { 42. };
        let name_space = Layout::height(window) - Layout::PAGE_BAR - Layout::ACTIONS - controls;
        let top = (name_space - 16.).clamp(0., 6.);
        let title = div()
            .id("device-name")
            .debug_selector(move || format!("{label} name"))
            .min_w_0()
            .flex_1()
            .text_size(p.interface.px(TEXT_SECTION))
            .line_height(p.interface.line(if compact { 16. } else { 20. }))
            .font_weight(p.interface.emphasis())
            .when(leading, |title| {
                let lines = ((name_space - top) / f32::from(p.interface.px(16.))).max(1.) as usize;
                let name = endpoint.name.clone();
                title
                    .when(lines == 1, |d| d.truncate().text_ellipsis_middle())
                    .when(lines > 1, |d| d.line_clamp(lines).text_ellipsis())
                    .tooltip(move |_, cx| cx.new(|_| DeviceName(name.clone(), p)).into())
            })
            .child(endpoint.name.clone());
        let kind = div()
            .text_size(p.interface.px(TEXT_SUPPORTING))
            .text_color(rgb(p.muted))
            .line_height(p.interface.line(if compact { 15. } else { 18. }))
            .child(if short_mic { "Mic" } else { label });
        let percent = div()
            .flex_shrink_0()
            .font(p.mono.font())
            .w(p.grow(38.))
            .text_right()
            .text_size(p.mono.px(TEXT_SUPPORTING))
            .line_height(p.mono.line(if compact { 15. } else { 18. }))
            .child(format!("{level}%"));
        let switch = choices::control(&self.mute, p, window, enabled)
            .role(Role::Switch)
            .aria_label(format!("Mute {}", endpoint.name))
            .aria_description(label)
            .aria_toggled(toggled(muted))
            .flex_shrink_0()
            .min_h(p.grow(24.))
            .py_0()
            .px(px(3.))
            .gap(px(4.))
            .text_size(p.interface.px(TEXT_SUPPORTING))
            .child(if muted { "Muted" } else { "Mute" })
            .child(toggle_pill(muted, p));
        let focus = self.mute.clone();
        let target = self.target.clone();
        let mute = choices::activate(switch, enabled, cx, move |this, w, cx| {
            w.focus(&focus, cx);
            this.navigation.reveal = true;
            this.pages
                .sound
                .mutate_sound(target.clone(), Change::Mute { muted: !muted }, cx);
        });
        let set_default = (!endpoint.is_default).then(|| {
            let target = self.target.clone();
            let focus = self.set_default.clone();
            let button = choices::control(&focus, p, window, enabled)
                .role(Role::Button)
                .aria_label(format!("Set {} as default", endpoint.name))
                .aria_description(label)
                .text_color(rgb(signal(p)))
                .flex_shrink_0()
                .min_h(p.grow(24.))
                .px(px(3.))
                .py_0()
                .text_size(p.interface.px(TEXT_SUPPORTING))
                .child("Set default");
            choices::activate(button, enabled, cx, move |this, w, cx| {
                w.focus(&focus, cx);
                this.navigation.browsing = false;
                this.navigation.reveal = true;
                this.pages.sound.mutate_sound(target.clone(), Change::Default {}, cx);
            })
        });
        let slider = self.slider(endpoint, level, enabled, p, window, cx);
        let row = || div().flex().items_center().justify_between().gap_1().min_w_0();
        let device = div()
            .id(("sound-device", endpoint.id as usize))
            .role(Role::Group)
            .aria_label(format!("{label}: {}", endpoint.name))
            .flex()
            .flex_col()
            .min_w_0();
        let device = if !compact {
            device
                .child(
                    row()
                        .justify_start()
                        .gap_3()
                        .child(title.flex_initial())
                        .child(kind.flex_shrink_0()),
                )
                .child(
                    row()
                        .mt_1()
                        .gap_2()
                        .child(slider)
                        .child(percent)
                        .child(mute.w(p.grow(88.)).justify_between())
                        .when(default_column, |d| {
                            d.child(div().w(p.grow(86.)).flex_shrink_0().children(set_default))
                        }),
                )
        } else if stacked && set_default.is_some() {
            device
                .child(row().items_start().child(title).child(kind.flex_shrink_0()))
                .child(row().child(slider).child(percent))
                .child(row().child(mute).children(set_default))
        } else {
            device
                .child(row().child(title))
                .child(row().child(kind.min_w_0()).child(percent))
                .child(row().mt(px(1.)).child(slider).child(mute).children(set_default))
        };
        div()
            .when(leading, |d| d.mt(px(top - 6.)))
            .child(device)
            .when(self.focused(window), |container| {
                let settings = cx.weak_entity();
                let clipped = self.name_clipped.clone();
                container.on_children_prepainted(move |children, window, cx| {
                    let Some(settings) = settings.upgrade() else { return };
                    let navigation = &settings.read(cx).navigation;
                    let viewport = navigation.content.bounds();
                    let bounds = children[0];
                    if !navigation.browsing
                        && let Some(control) = window.take_autoscroll()
                    {
                        let mut group = bounds;
                        group.size.height = bounds.size.height.min(viewport.size.height);
                        group.origin.y = (bounds.bottom() - group.size.height).min(control.top());
                        window.request_autoscroll(group);
                    }
                    let hidden = compact && bounds.top() < viewport.top();
                    if clipped.replace(hidden) != hidden {
                        window.defer(cx, |window, _| window.refresh());
                    }
                })
            })
    }
}

impl SettingsPage for SoundPage {
    fn on_enter(&mut self, cx: &mut Context<Settings>) {
        self.start_watcher(cx);
        if self.state.async_state.is_idle() {
            self.refresh(cx);
        }
    }

    fn on_leave(&mut self, _: &mut Context<Settings>) {
        self.drag = None;
    }

    fn cancel_escape(&mut self, _: &mut Window, cx: &mut Context<Settings>) -> bool {
        if self.drag.take().is_none() {
            return false;
        }
        cx.notify();
        true
    }

    fn prepare_render(&mut self, _: Palette, window: &mut Window, fallback: &FocusHandle, cx: &mut Context<Settings>) {
        let snapshot = self.state.async_state.value();
        let mut previous = std::mem::take(&mut self.controls);
        self.controls = snapshot
            .into_iter()
            .flat_map(endpoints)
            .map(|(kind, endpoint)| {
                let target = Target::new(kind, endpoint);
                let row = match previous.iter().position(|c| c.target == target) {
                    Some(index) => previous.swap_remove(index),
                    None => Controls::new(target, cx),
                };
                if endpoint.is_default && row.set_default.is_focused(window) {
                    window.focus(&row.volume, cx);
                }
                row
            })
            .collect();
        if previous.iter().any(|row| row.focused(window)) {
            window.focus(fallback, cx);
        }
        if let Some(drag) = &self.drag
            && !self
                .controls
                .iter()
                .any(|row| row.target == drag.target && row.volume.is_focused(window))
        {
            self.drag = None;
        }
    }

    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool {
        self.drag = None;
        if !self.state.begin_refresh() {
            return false;
        }
        let backend = Arc::clone(&self.backend);
        cx.notify();
        let task = cx.background_executor().spawn(async move { backend.fetch() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match &result {
                    Ok(snapshot) => log::info!(
                        "STUDIO event=sound-loaded sinks={} sources={}",
                        snapshot.outputs.len(),
                        snapshot.inputs.len()
                    ),
                    Err(err) if err.kind == ErrorKind::Unavailable => {
                        log::info!("STUDIO event=sound-unavailable");
                    }
                    Err(reason) => {
                        log::warn!("STUDIO event=sound-load-failed {reason}");
                    }
                }
                this.pages.sound.state.finish_refresh(result);
                cx.notify();
            });
        })
        .detach();
        true
    }

    fn can_refresh(&self) -> bool {
        self.state.async_state.can_refresh()
    }

    fn footer_status(&self) -> String {
        self.state.footer_status()
    }

    fn error(&self) -> Option<String> {
        self.state.async_state.error().map(str::to_string)
    }

    fn render(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let mut page = div().flex().flex_col().gap_4().children(page_header(
            "Sound",
            "Changes take effect immediately. Click or drag the volume bar, or use the arrow keys.",
            None,
            p,
            window,
        ));

        if self.state.async_state.is_initial_loading() {
            return page.child(message_card(p, "Reading PipeWire audio devices…"));
        }

        if let Some(reason) = self.state.async_state.unavailable() {
            return page.child(unavailable_card(
                "Audio unavailable",
                reason,
                "Start PipeWire and WirePlumber to manage output volume, mute, and audio devices.",
                p,
            ));
        }

        let Some(snapshot) = self.state.async_state.value() else {
            return page.child(message_card(p, "Choose Refresh to read audio devices again."));
        };
        if self.controls.is_empty() {
            let message = "No outputs or microphones connected.";
            return page.child(
                message_card(p, message)
                    .id("sound-empty")
                    .role(Role::Status)
                    .aria_label(message),
            );
        }
        let devices = if Layout::fit(window) == Layout::Compact {
            div().flex().flex_col()
        } else {
            card(p)
        };
        let default_column = endpoints(snapshot).any(|(_, endpoint)| !endpoint.is_default);
        let devices = devices.gap_4().children(
            self.controls
                .iter()
                .zip(endpoints(snapshot))
                .map(|(row, (_, endpoint))| row.render(endpoint, self, default_column, p, window, cx)),
        );
        page = page.child(devices);
        if snapshot.inputs.is_empty() || snapshot.outputs.is_empty() {
            let message = if snapshot.inputs.is_empty() {
                "No microphones connected."
            } else {
                "No outputs connected."
            };
            page = page.child(
                div()
                    .text_size(p.interface.px(TEXT_SUPPORTING))
                    .text_color(rgb(p.muted))
                    .child(message),
            );
        }
        page.child(slider::tracking(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_state_syncs_deduplicated_updates_and_tracks_mutations() {
        let mut snapshot = SoundSnapshot {
            outputs: vec![AudioEndpoint {
                id: 32,
                name: "Studio Monitors".into(),
                volume_percent: 80,
                muted: false,
                is_default: false,
            }],
            inputs: vec![],
        };
        let mut state = SoundState::new();
        assert!(state.begin_refresh());
        state.finish_refresh(Ok(snapshot.clone()));
        assert_eq!(state.footer_status(), "Output: Studio Monitors · 80%");
        assert!(!state.apply_synced_snapshot(snapshot.clone()));

        snapshot.outputs[0].muted = true;
        assert!(state.apply_synced_snapshot(snapshot.clone()));
        assert_eq!(state.footer_status(), "Output: Studio Monitors · Muted");

        assert!(state.begin_mutation());
        assert_eq!(state.footer_status(), "Updating audio…");
        assert!(!state.begin_mutation());
        assert!(!state.begin_refresh());
        snapshot.outputs[0].volume_percent = 50;
        assert!(state.apply_synced_snapshot(snapshot));
        assert!(
            state.async_state.busy,
            "watcher sync during mutation must not clear busy lock"
        );
        assert!(
            state
                .finish_mutation("Volume updated.", Err(ActionError::io("Audio error")))
                .is_err()
        );
        assert_eq!(state.async_state.error(), Some("Audio error"));
        assert_eq!(state.footer_status(), "Audio change failed.");
    }
}
