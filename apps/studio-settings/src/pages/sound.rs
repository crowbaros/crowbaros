// SPDX-License-Identifier: MIT
//! Sound page: PipeWire / WirePlumber outputs, microphones, volume, mute, and live sync.

use crate::Settings;
use crate::async_state::AsyncState;
use crate::pages::SettingsPage;
use crate::pages::common::{PageHeader, message_card, page_header, tab_focus, toggled, unavailable_card};
use crate::sound::{AudioBackend, AudioEndpoint, SoundError, SoundSnapshot};
use crate::theme::Palette;
use crowbar_ui::{
    FONT_MONO, TEXT_BODY, TEXT_LABEL, TEXT_SUPPORTING, action_chip, badge, card, divider, section_header,
};
use gpui::{Context, Div, FocusHandle, FontWeight, Role, Window, div, prelude::*, px, rgb};
use std::sync::{Arc, mpsc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AudioOp {
    Default,
    Mute,
    Volume,
}

impl AudioOp {
    fn log_name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Mute => "mute",
            Self::Volume => "volume",
        }
    }

    fn done_status(self) -> &'static str {
        match self {
            Self::Default => "Default audio device updated.",
            Self::Mute => "Mute state updated.",
            Self::Volume => "Volume updated.",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EndpointKind {
    Sink,
    Source,
}

impl EndpointKind {
    fn step_id(self) -> &'static str {
        match self {
            Self::Sink => "sound-sink-step",
            Self::Source => "sound-source-step",
        }
    }

    fn default_id(self) -> &'static str {
        match self {
            Self::Sink => "sound-sink-default",
            Self::Source => "sound-source-default",
        }
    }

    fn minus_id(self) -> &'static str {
        match self {
            Self::Sink => "sound-sink-minus",
            Self::Source => "sound-source-minus",
        }
    }

    fn plus_id(self) -> &'static str {
        match self {
            Self::Sink => "sound-sink-plus",
            Self::Source => "sound-source-plus",
        }
    }

    fn mute_id(self) -> &'static str {
        match self {
            Self::Sink => "sound-sink-mute",
            Self::Source => "sound-source-mute",
        }
    }
}

/// Pure, GPUI-independent state machine for the Sound page.
pub(crate) struct SoundState {
    pub(crate) async_state: AsyncState<SoundSnapshot>,
    pub(crate) watcher_started: bool,
}

impl SoundState {
    pub(crate) fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
            watcher_started: false,
        }
    }

    pub(crate) fn begin_refresh(&mut self) -> bool {
        self.async_state.begin_refresh()
    }

    pub(crate) fn finish_refresh(&mut self, result: Result<SoundSnapshot, SoundError>) {
        match result {
            Ok(snapshot) => self.async_state.finish_ready(snapshot),
            Err(SoundError::Unavailable(reason)) => self.async_state.finish_unavailable(reason),
            Err(SoundError::Failed(reason)) => self.async_state.finish_load_failed(reason),
        }
    }

    /// Applies an external PipeWire watcher snapshot only when it actually changed,
    /// preserving any in-flight mutation busy-lock or inline error.
    pub(crate) fn apply_synced_snapshot(&mut self, snapshot: SoundSnapshot) -> bool {
        if self.async_state.value() == Some(&snapshot) {
            return false;
        }
        self.async_state.sync_value(snapshot);
        true
    }

    pub(crate) fn begin_mutation(&mut self) -> bool {
        self.async_state.begin_mutation(self.async_state.status.clone())
    }

    pub(crate) fn finish_mutation(
        &mut self,
        op: AudioOp,
        result: Result<SoundSnapshot, SoundError>,
    ) -> Result<(), String> {
        match result {
            Ok(snapshot) => {
                self.async_state.finish_mutation_ok(snapshot, op.done_status());
                Ok(())
            }
            Err(err) => {
                let msg = err.message().to_string();
                self.async_state
                    .finish_mutation_err(msg.clone(), "Audio change failed.");
                Err(msg)
            }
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
            if let Some(sink) = snd.default_sink() {
                if sink.muted {
                    format!("Output: {} · Muted", sink.name)
                } else {
                    format!("Output: {} · {}%", sink.name, sink.volume_percent())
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
    refresh_focus: FocusHandle,
}

fn run_audio_mutation(
    backend: &dyn AudioBackend,
    action: impl FnOnce(&dyn AudioBackend) -> Result<(), SoundError>,
) -> Result<SoundSnapshot, SoundError> {
    action(backend)?;
    backend.fetch()
}

impl SoundPage {
    pub(crate) fn new(backend: Arc<dyn AudioBackend>, cx: &mut Context<Settings>) -> Self {
        Self {
            state: SoundState::new(),
            backend,
            refresh_focus: tab_focus(cx),
        }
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
                let updated = this.update(cx, |this, cx| {
                    let sinks = snapshot.sinks.len();
                    let sources = snapshot.sources.len();
                    if this.pages.sound.state.apply_synced_snapshot(snapshot) {
                        log::info!("STUDIO event=sound-synced sinks={sinks} sources={sources}");
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn mutate_sound(
        &mut self,
        id: u32,
        op: AudioOp,
        action: impl FnOnce(&dyn AudioBackend) -> Result<(), SoundError> + Send + 'static,
        cx: &mut Context<Settings>,
    ) {
        if !self.state.begin_mutation() {
            return;
        }
        let backend = Arc::clone(&self.backend);
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { run_audio_mutation(backend.as_ref(), action) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match this.pages.sound.state.finish_mutation(op, result) {
                    Ok(()) => log::info!("STUDIO event=sound-updated id={id} op={}", op.log_name()),
                    Err(msg) => log::warn!("STUDIO event=sound-update-failed id={id} op={} {msg}", op.log_name()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn audio_endpoint_row(
        &self,
        kind: EndpointKind,
        index: usize,
        endpoint: &AudioEndpoint,
        p: Palette,
        cx: &Context<Settings>,
    ) -> Div {
        let id = endpoint.id;
        let pct = endpoint.volume_percent();
        let muted = endpoint.muted;
        let current_vol = endpoint.volume;
        let filled_steps = ((pct.min(100) as f32) / 5.0).round() as usize;

        let slider_id = (
            match kind {
                EndpointKind::Sink => "sink-slider",
                EndpointKind::Source => "source-slider",
            },
            index,
        );
        let mut track = div()
            .id(slider_id)
            .role(Role::Slider)
            .aria_label(format!("{} volume", endpoint.name))
            .aria_numeric_value(f64::from(pct))
            .aria_min_numeric_value(0.0)
            .aria_max_numeric_value(f64::from(pct.max(100)))
            .aria_numeric_value_step(5.0)
            .flex_1()
            .h(px(14.))
            .rounded_full()
            .overflow_hidden()
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(p.line))
            .flex()
            .items_center();

        for step in 1..=20usize {
            let step_vol = (step as f32) * 0.05;
            let active = !muted && step <= filled_steps;
            let seg_id = (kind.step_id(), index * 32 + step);
            track = track.child(
                div()
                    .id(seg_id)
                    .flex_1()
                    .h_full()
                    .bg(rgb(if active { p.accent } else { p.canvas }))
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.85))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pages
                            .sound
                            .mutate_sound(id, AudioOp::Volume, move |b| b.set_volume(id, step_vol), cx);
                    })),
            );
        }

        div()
            .py_2()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w(px(0.))
                            .child(
                                div()
                                    .size(px(8.))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(rgb(if endpoint.is_default { p.accent } else { p.line })),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_LABEL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(endpoint.name.clone()),
                            ),
                    )
                    .child(if endpoint.is_default {
                        badge("Default", p, true).into_any_element()
                    } else {
                        action_chip((kind.default_id(), index), "Set default", p, false)
                            .aria_label(format!("Set {} as default", endpoint.name))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pages
                                    .sound
                                    .mutate_sound(id, AudioOp::Default, move |b| b.set_default(id), cx);
                            }))
                            .into_any_element()
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        action_chip((kind.minus_id(), index), "−", p, false)
                            .aria_label(format!("Decrease {} volume", endpoint.name))
                            .w(px(34.))
                            .px_0()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let target = (current_vol - 0.05).max(0.0);
                                this.pages.sound.mutate_sound(
                                    id,
                                    AudioOp::Volume,
                                    move |b| b.set_volume(id, target),
                                    cx,
                                );
                            })),
                    )
                    .child(track)
                    .child(
                        action_chip((kind.plus_id(), index), "+", p, false)
                            .aria_label(format!("Increase {} volume", endpoint.name))
                            .w(px(34.))
                            .px_0()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let target = (current_vol + 0.05).min(1.0);
                                this.pages.sound.mutate_sound(
                                    id,
                                    AudioOp::Volume,
                                    move |b| b.set_volume(id, target),
                                    cx,
                                );
                            })),
                    )
                    .child(
                        div()
                            .w(px(52.))
                            .flex()
                            .justify_end()
                            .font_family(FONT_MONO)
                            .text_size(px(TEXT_SUPPORTING))
                            .text_color(rgb(if muted { p.muted } else { p.text }))
                            .child(if muted { "Muted".to_string() } else { format!("{pct}%") }),
                    )
                    .child(
                        action_chip((kind.mute_id(), index), if muted { "Unmute" } else { "Mute" }, p, muted)
                            .aria_label(format!("Mute {}", endpoint.name))
                            .aria_toggled(toggled(muted))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pages
                                    .sound
                                    .mutate_sound(id, AudioOp::Mute, move |b| b.set_mute(id, !muted), cx);
                            })),
                    ),
            )
    }
}

impl SettingsPage for SoundPage {
    fn on_enter(&mut self, cx: &mut Context<Settings>) {
        self.start_watcher(cx);
        if self.state.async_state.is_idle() {
            self.refresh(cx);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool {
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
                        snapshot.sinks.len(),
                        snapshot.sources.len()
                    ),
                    Err(SoundError::Unavailable(_)) => {
                        log::info!("STUDIO event=sound-unavailable");
                    }
                    Err(SoundError::Failed(reason)) => {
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
        let mut page = div().flex().flex_col().gap_5().child(page_header(
            PageHeader {
                title: "Sound",
                subtitle: "PipeWire output devices, microphones, and volume levels.",
                refresh_id: "sound-refresh",
                refresh_focus: &self.refresh_focus,
                loading: self.state.async_state.is_loading(),
                disabled: self.state.async_state.busy,
                status_badge: None,
                p,
            },
            window,
            cx,
            |this, _, cx| {
                this.pages.sound.refresh(cx);
            },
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
            return page.child(message_card(p, "No audio state available yet."));
        };

        let mut out_card = card(p).child(section_header(
            "Output",
            Some("Choose the default speaker or headphones and adjust output level."),
            p,
        ));
        if snapshot.sinks.is_empty() {
            out_card = out_card.child(
                div()
                    .text_size(px(TEXT_BODY))
                    .text_color(rgb(p.muted))
                    .child("No output devices reported by PipeWire."),
            );
        } else {
            for (i, sink) in snapshot.sinks.iter().enumerate() {
                if i > 0 {
                    out_card = out_card.child(divider(p));
                }
                out_card = out_card.child(self.audio_endpoint_row(EndpointKind::Sink, i, sink, p, cx));
            }
        }
        page = page.child(out_card);

        let mut in_card = card(p).child(section_header(
            "Input",
            Some("Choose the default microphone and adjust capture level."),
            p,
        ));
        if snapshot.sources.is_empty() {
            in_card = in_card.child(
                div()
                    .text_size(px(TEXT_BODY))
                    .text_color(rgb(p.muted))
                    .child("No input devices connected."),
            );
        } else {
            for (i, source) in snapshot.sources.iter().enumerate() {
                if i > 0 {
                    in_card = in_card.child(divider(p));
                }
                in_card = in_card.child(self.audio_endpoint_row(EndpointKind::Source, i, source, p, cx));
            }
        }
        page.child(in_card)
            .child(div().text_size(px(TEXT_SUPPORTING)).text_color(rgb(p.muted)).child(
                "Volume and mute changes apply immediately and stay in sync with keyboard media keys and the shell.",
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct FakeAudio {
        snap: Mutex<SoundSnapshot>,
    }

    impl AudioBackend for FakeAudio {
        fn fetch(&self) -> Result<SoundSnapshot, SoundError> {
            Ok(self.snap.lock().unwrap().clone())
        }

        fn set_default(&self, id: u32) -> Result<(), SoundError> {
            let mut s = self.snap.lock().unwrap();
            for sink in &mut s.sinks {
                sink.is_default = sink.id == id;
            }
            Ok(())
        }

        fn set_volume(&self, id: u32, volume: f32) -> Result<(), SoundError> {
            let mut s = self.snap.lock().unwrap();
            if let Some(sink) = s.sinks.iter_mut().find(|ep| ep.id == id) {
                sink.volume = volume;
            }
            Ok(())
        }

        fn set_mute(&self, id: u32, muted: bool) -> Result<(), SoundError> {
            let mut s = self.snap.lock().unwrap();
            if let Some(sink) = s.sinks.iter_mut().find(|ep| ep.id == id) {
                sink.muted = muted;
            }
            Ok(())
        }

        fn spawn_watcher(&self, _: mpsc::Sender<SoundSnapshot>) {}
    }

    #[test]
    fn sound_state_syncs_deduplicated_updates_and_tracks_mutations() {
        let audio = FakeAudio {
            snap: Mutex::new(SoundSnapshot {
                sinks: vec![AudioEndpoint {
                    id: 32,
                    name: "Studio Monitors".into(),
                    volume: 0.8,
                    muted: false,
                    is_default: true,
                }],
                sources: vec![],
            }),
        };
        let mut state = SoundState::new();
        assert!(state.begin_refresh());
        state.finish_refresh(audio.fetch());
        assert_eq!(state.footer_status(), "Output: Studio Monitors · 80%");

        assert!(!state.apply_synced_snapshot(audio.fetch().unwrap()));

        audio.set_mute(32, true).unwrap();
        assert!(state.apply_synced_snapshot(audio.fetch().unwrap()));
        assert_eq!(state.footer_status(), "Output: Studio Monitors · Muted");

        assert!(state.begin_mutation());
        assert!(!state.begin_mutation());
        assert!(!state.begin_refresh());
        let res = run_audio_mutation(&audio, |b| b.set_volume(32, 0.5));
        assert!(state.apply_synced_snapshot(res.unwrap()));
        assert!(
            state.async_state.busy,
            "watcher sync during mutation must not clear busy lock"
        );
        assert!(
            state
                .finish_mutation(AudioOp::Volume, Err(SoundError::Failed("wpctl error".into())))
                .is_err()
        );
        assert_eq!(state.async_state.error(), Some("wpctl error"));
        assert_eq!(state.footer_status(), "Audio change failed.");
    }
}
