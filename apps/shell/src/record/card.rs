// SPDX-License-Identifier: MIT
//! The card for a finished recording. Everything that reads or moves the file is done by the
//! launcher service, as the person.
#[cfg(test)]
mod tests;

use std::{path::Path, sync::Arc, time::Duration};

use crowbar_protocol::{
    recorder::{Ending, Saved},
    viewer::{MAX_STILL_EDGE, MAX_STILLS},
};
use crowbar_ui::Icon;
use gpui::{prelude::*, *};

use super::{mark::clock, named, quote};
use crate::{
    drawer::decode_png_thumbnail_base64,
    global_quote,
    model::Model,
    quote_intake::PreparedQuote,
    recorder::{Finished, Place, Removal},
    result_card::{self, Card, Content, Host, Thumbnail},
    screenshot,
    ui::CAPTURE_NOTICE_LAYER,
};

/// The most pixels along the longer edge of the card's picture.
const PICTURE_EDGE: u32 = 240;
/// How long a card that lost its window waits to be opened again.
const RETRY: Duration = Duration::from_secs(1);
const GONE: &str = "File no longer there";
const MOVING: &str = "Moving to Trash…";
const NOT_MOVED: &str = "Could not move to Trash";

#[derive(Clone, Copy)]
enum Action {
    Open,
    Copy,
    Trim,
    Ask,
    Delete,
}

enum Outcome {
    Opened,
    Found,
    Ask(Box<PreparedQuote>),
    Deleted,
    Gone,
}

/// What was read of the file.
struct Reading {
    length_ms: Option<u64>,
    picture: Option<Arc<RenderImage>>,
}

/// What became of the file.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    There,
    /// On its way to the Trash.
    Leaving,
    Trashed,
    Gone,
}

pub(super) struct RecordingCard {
    model: Entity<Model>,
    finished: Finished,
    length_ms: Option<u64>,
    picture: Option<Arc<RenderImage>>,
    fate: Fate,
    window: Option<AnyWindowHandle>,
    card: Card,
}

impl Host for RecordingCard {
    fn card(&mut self) -> &mut Card {
        &mut self.card
    }

    fn current(&self, w: &Window, cx: &App) -> bool {
        let model = self.model.read(cx);
        !model.snapshot.locked && model.screenshot_notice == Some(w.window_handle())
    }

    fn dismiss(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).screenshot_notice == Some(w.window_handle()) {
            self.model.update(cx, |m, _| m.screenshot_notice = None);
        }
        w.remove_window();
    }
}

fn ending(ending: Ending) -> &'static str {
    match ending {
        Ending::Stopped | Ending::PersonStopped | Ending::TimeLimit | Ending::ShareEnded | Ending::TurnEnded => {
            "Recording saved"
        }
        Ending::Locked => "Desktop locked",
        Ending::WindowClosed => "Window closed",
        Ending::DisplayRemoved => "Display removed",
        Ending::LowDisk => "Disk almost full",
        Ending::Failed => "Stopped early",
        Ending::Interrupted => "Interrupted",
    }
}

fn name(saved: &Saved) -> String {
    let name = Path::new(&saved.path).file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

impl RecordingCard {
    /// The recording to show again, if there is one. One on its way to the Trash may yet stay.
    fn kept(&self) -> Option<Finished> {
        let removal = match self.fate {
            Fate::There => Removal::None,
            Fate::Leaving => Removal::Moving,
            Fate::Trashed | Fate::Gone => return None,
        };
        Some(Finished {
            removal,
            ..self.finished.clone()
        })
    }

    /// Has the card shown again when Fulcrum closed its window, as when its display goes. The
    /// shell gives up the card's place before it closes the window itself.
    fn window_went(&mut self, cx: &mut App) {
        if self.window.is_none() || self.model.read(cx).screenshot_notice != self.window {
            return;
        }
        self.model.update(cx, |m, _| m.screenshot_notice = None);
        if let Some(finished) = self.kept() {
            log::info!("SHELL recording card lost its window");
            wait_again(&self.model, finished, cx);
        }
    }

    fn details(&self) -> String {
        let saved = &self.finished.saved;
        let length = self.length_ms.map(|ms| clock(ms / 1000));
        [
            Some(ending(saved.ending).to_owned()),
            length,
            Some(crowbar_ui::file_size(saved.bytes)),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
    }

    fn read(&self, w: &Window, cx: &mut Context<Self>) {
        let launcher = self.model.read(cx).launcher_client.clone();
        let name = name(&self.finished.saved);
        let work = cx.background_executor().spawn(async move {
            let found = launcher.recording_stills(&name, 1, PICTURE_EDGE)?;
            anyhow::Ok(found.map(|found| {
                let first = found.stills.first();
                let picture = first.and_then(|still| decode_png_thumbnail_base64(&still.png_base64));
                Reading {
                    length_ms: found.duration_ms,
                    picture: picture.map(|(_, _, picture)| picture),
                }
            }))
        });
        cx.spawn_in(w, async move |view, cx| {
            let result = work.await;
            let _ = view.update_in(cx, |s, w, cx| s.take_reading(result, w, cx));
        })
        .detach();
    }

    fn take_reading(&mut self, result: anyhow::Result<Option<Reading>>, w: &Window, cx: &mut Context<Self>) {
        self.card.release();
        if self.fate != Fate::There || !self.current(w, cx) {
            return;
        }
        match result {
            Ok(Some(Reading { length_ms, picture })) => {
                self.length_ms = length_ms;
                self.picture = picture;
                log::info!(
                    "SHELL recording card length={} picture={}",
                    self.length_ms.is_some(),
                    self.picture.is_some()
                );
            }
            Ok(None) => return self.gone(w, cx),
            Err(error) => log::warn!("Reading the recording: {error}"),
        }
        self.card.restart(w, cx);
    }

    /// Says that the file is gone, over whatever the card says and does.
    fn gone(&mut self, w: &Window, cx: &mut Context<Self>) {
        self.fate = Fate::Gone;
        self.card.release();
        self.card.finish(Some(GONE), w, cx);
    }

    fn offer_file(&self, cx: &mut App) -> bool {
        let offered = crowbar_fs::file_selection([Path::new(&self.finished.saved.path)], false);
        let entries = offered.map(|(kind, bytes)| ClipboardEntry::Mime(kind, bytes)).into();
        let revision = cx.clipboard_revision();
        cx.write_to_clipboard(ClipboardItem { entries });
        cx.clipboard_revision() != revision || cx.clipboard_mime_types().is_none()
    }

    fn perform(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        let launcher = self.model.read(cx).launcher_client.clone();
        let saved = self.finished.saved.clone();
        let length_ms = self.length_ms;
        if matches!(action, Action::Delete) {
            self.fate = Fate::Leaving;
        }
        let (doing, failed) = match action {
            Action::Open => ("Opening…", "Open failed"),
            Action::Copy => ("Copying…", "Copy failed"),
            Action::Trim => ("Opening…", "Trim failed"),
            Action::Ask => ("Opening…", "Quote unavailable"),
            Action::Delete => (MOVING, NOT_MOVED),
        };
        let work = cx.background_executor().spawn(async move {
            let name = name(&saved);
            let result = match action {
                Action::Open => launcher.open_file(Path::new(&saved.path)).map(|()| Outcome::Opened),
                Action::Trim => launcher.trim_recording(&name).map(|()| Outcome::Opened),
                Action::Copy => launcher
                    .recording_is_missing(&name)
                    .map(|missing| if missing { Outcome::Gone } else { Outcome::Found }),
                Action::Delete => launcher.trash_recording(&name).map(|()| Outcome::Deleted),
                Action::Ask => match launcher.recording_stills(&name, MAX_STILLS, MAX_STILL_EDGE) {
                    Ok(Some(found)) => quote::prepare(&saved.path, found.duration_ms.or(length_ms), found.stills)
                        .map(|quote| Outcome::Ask(Box::new(quote))),
                    Ok(None) => Ok(Outcome::Gone),
                    Err(error) => Err(error),
                },
            };
            result.or_else(|error| match launcher.recording_is_missing(&name) {
                Ok(true) => Ok(Outcome::Gone),
                _ => Err(error),
            })
        });
        self.card.start(doing, cx);
        if matches!(action, Action::Delete) {
            let (model, path) = (self.model.clone(), self.finished.saved.path.clone());
            cx.spawn(async move |_, cx| {
                let result = work.await;
                cx.update(|cx| settle_removal(&model, &path, result, cx));
            })
            .detach();
            return;
        }
        cx.spawn_in(w, async move |view, cx| {
            let result = work.await;
            let _ = view.update_in(cx, |s, w, cx| s.settle(result, failed, w, cx));
        })
        .detach();
    }

    /// Says what came of an action.
    fn settle(
        &mut self,
        result: anyhow::Result<Outcome>,
        failed: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.current(w, cx) {
            return;
        }
        let message = match result {
            Ok(Outcome::Opened) => return self.dismiss(w, cx),
            Ok(Outcome::Ask(quote)) => {
                if global_quote::show_prepared(&self.model, &quote, None, cx).is_ok() {
                    return self.dismiss(w, cx);
                }
                failed
            }
            Ok(Outcome::Found) if self.fate == Fate::There && self.offer_file(cx) => "Recording copied",
            Ok(Outcome::Found) => failed,
            Ok(Outcome::Deleted) => {
                self.fate = Fate::Trashed;
                self.card.release();
                "Moved to Trash"
            }
            Ok(Outcome::Gone) => return self.gone(w, cx),
            Err(error) => {
                log::warn!("Recording card: {error}");
                if self.fate == Fate::Leaving {
                    self.fate = Fate::There;
                    if self.picture.is_none() {
                        self.card.hold();
                        self.read(w, cx);
                    }
                }
                failed
            }
        };
        if self.fate != Fate::Gone {
            self.card.finish(Some(message), w, cx);
        }
    }
}

/// Says what came of a move to the Trash on the recording's card, which may have another window by
/// now or be waiting for one.
fn settle_removal(model: &Entity<Model>, path: &str, result: anyhow::Result<Outcome>, cx: &mut App) {
    let shown = model
        .read(cx)
        .screenshot_notice
        .and_then(|card| card.downcast::<RecordingCard>())
        .filter(|card| {
            card.read_with(cx, |s, _| s.finished.saved.path == path)
                .unwrap_or(false)
        });
    if let Some(card) = shown {
        let _ = card.update(cx, |s, w, cx| s.settle(result, NOT_MOVED, w, cx));
        return;
    }
    if let Err(error) = &result {
        log::warn!("Recording card: {error}");
    }
    model.update(cx, |m, _| {
        let Some(waiting) = m.recording.waiting.take_if(|waiting| waiting.saved.path == path) else {
            return;
        };
        if result.is_err() {
            m.recording.waiting = Some(Finished {
                removal: Removal::Failed,
                ..waiting
            });
        }
    });
}

impl Render for RecordingCard {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use result_card::Action as Button;
        let actions = if matches!(self.fate, Fate::Trashed | Fate::Gone) {
            Vec::new()
        } else {
            vec![
                Button::new("Open", |s: &mut Self, w, cx| s.perform(Action::Open, w, cx)),
                Button::new("Copy", |s, w, cx| s.perform(Action::Copy, w, cx)),
                Button::new("Trim", |s, w, cx| s.perform(Action::Trim, w, cx)),
                Button::new("Ask", |s, w, cx| s.perform(Action::Ask, w, cx)),
                Button::new("Delete", |s, w, cx| s.perform(Action::Delete, w, cx)),
            ]
        };
        let content = Content {
            name: "Recording",
            thumbnail: self
                .picture
                .clone()
                .map_or(Thumbnail::Blank(Icon::Video), Thumbnail::Picture),
            details: self.details().into(),
            actions,
        };
        self.card.view(content, self.model.read(cx).palette(), w, cx)
    }
}

/// Whether the desktop may show a card now. A shell that has not heard of the desktop yet does not
/// know that it is unlocked.
fn may_show(model: &Entity<Model>, cx: &App) -> bool {
    let m = model.read(cx);
    m.snapshot.connected && !m.snapshot.locked && !m.recording.flow.is_locked()
}

/// Shows the card of a recording that has its file, as soon as the desktop may. It takes the place
/// of an earlier one that still waits. An interrupted one may be from an earlier run of the recorder,
/// and leaves the display of the recording that runs to that one.
pub(super) fn saved(model: &Entity<Model>, saved: Saved, cx: &mut App) {
    log::info!("SHELL recording saved ending={:?}", saved.ending);
    model.update(cx, |m, _| {
        let mark = m.recording.place.clone();
        let started = match saved.ending {
            Ending::Interrupted => m.recording.started.clone(),
            _ => m.recording.started.take(),
        };
        let place = started.map(|started| {
            let same = mark.filter(|mark| mark.output == started.place.output);
            Place {
                display: started.place.display.or_else(|| same?.display),
                ..started.place
            }
        });
        m.recording.waiting = Some(Finished {
            saved,
            place,
            removal: Removal::None,
        });
        m.recording.placing = None;
    });
    show_waiting(model, cx);
}

/// Says something of a finished recording on its card, which a notice would take the place of, or
/// has the card say it when it opens. False if its card is neither up nor waiting.
pub(super) fn say(model: &Entity<Model>, saved: &Saved, message: &str, cx: &mut App) -> bool {
    let shown = model
        .read(cx)
        .screenshot_notice
        .and_then(|card| card.downcast::<RecordingCard>());
    let said = shown.is_some_and(|card| {
        card.update(cx, |s, w, cx| {
            let its = s.finished.saved.path == saved.path;
            if its {
                s.card.say(message.to_owned().into(), w, cx);
            }
            its
        })
        .unwrap_or(false)
    });
    said || model.update(cx, |m, _| {
        m.recording.late = Some((saved.clone(), message.to_owned()));
        let waiting = m.recording.waiting.as_ref();
        waiting.is_some_and(|waiting| waiting.saved.path == saved.path)
    })
}

/// Keeps a card that is up for when the desktop is unlocked, and shows one that waits.
pub(super) fn lock(model: &Entity<Model>, locked: bool, cx: &mut App) {
    if !locked {
        let model = model.clone();
        cx.defer(move |cx| show_waiting(&model, cx));
        return;
    }
    let shown = model
        .read(cx)
        .screenshot_notice
        .and_then(|card| card.downcast::<RecordingCard>());
    let kept = shown.and_then(|card| card.read_with(cx, |s, _| s.kept()).ok().flatten());
    model.update(cx, |m, _| {
        if m.recording.waiting.is_none() {
            m.recording.waiting = kept;
        }
    });
}

pub(super) fn show_waiting(model: &Entity<Model>, cx: &mut App) {
    let recording = &model.read(cx).recording;
    let Some(finished) = &recording.waiting else { return };
    if recording.placing.is_some() || !may_show(model, cx) {
        return;
    }
    let place = finished.place.clone();
    let displays = cx.displays();
    let there = place
        .as_ref()
        .and_then(|place| place.display)
        .filter(|id| displays.iter().any(|display| display.id() == *id));
    let output = place.map(|place| place.output).filter(|output| !output.is_empty());
    let Some(output) = output.filter(|_| there.is_none() && displays.len() > 1) else {
        return open(model, there, cx);
    };
    let compositor = model.read(cx).compositor.clone();
    let work = cx.background_executor().spawn(async move { compositor.outputs() });
    let owner = model.clone();
    let task = cx.spawn(async move |cx| {
        let outputs = work.await.unwrap_or_default();
        cx.update(|cx| {
            owner.update(cx, |m, _| m.recording.placing = None);
            if may_show(&owner, cx) {
                let display = named(&outputs, &output, cx);
                open(&owner, display, cx);
            }
        });
    });
    model.update(cx, |m, _| m.recording.placing = Some(task));
}

/// Opens the card that waits, or leaves it waiting while there is no display for it.
fn open(model: &Entity<Model>, display: Option<DisplayId>, cx: &mut App) {
    if cx.displays().is_empty() {
        return;
    }
    let Some(finished) = model.update(cx, |m, _| m.recording.waiting.take()) else {
        return;
    };
    let late = model
        .update(cx, |m, _| m.recording.late.take())
        .filter(|(saved, _)| saved.path == finished.saved.path)
        .map(|(_, message)| message.into());
    screenshot::close_notice(model, cx);
    let (owner, kept) = (model.clone(), finished.clone());
    let view = result_card::open(model, CAPTURE_NOTICE_LAYER, display, cx, move |cx| {
        cx.on_release(|s: &mut RecordingCard, cx| {
            if let Some(picture) = s.picture.take() {
                cx.drop_image(picture, None);
            }
            s.window_went(cx);
        })
        .detach();
        let removal = finished.removal;
        let failed = (removal == Removal::Failed).then(|| NOT_MOVED.into());
        let mut card = Card::new(failed.or(late)).held();
        let mut fate = Fate::There;
        if removal == Removal::Moving {
            fate = Fate::Leaving;
            card.start(MOVING, cx);
        }
        RecordingCard {
            model: owner,
            finished,
            length_ms: None,
            picture: None,
            fate,
            window: None,
            card,
        }
    });
    match view {
        Ok(view) => {
            model.update(cx, |m, _| m.screenshot_notice = Some(view.into()));
            let _ = view.update(cx, |s, w, cx| {
                s.window = Some(w.window_handle());
                if s.fate == Fate::There {
                    s.read(w, cx);
                }
            });
            log::info!("SHELL recording card=true");
        }
        Err(error) => {
            log::error!("Opening the recording's card: {error}");
            wait_again(model, kept, cx);
        }
    }
}

/// Shows a card again in a moment, or once there is a display.
fn wait_again(model: &Entity<Model>, finished: Finished, cx: &mut App) {
    model.update(cx, |m, _| {
        m.recording.waiting.get_or_insert(finished);
    });
    let model = model.downgrade();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(RETRY).await;
        cx.update(|cx| {
            if let Some(model) = model.upgrade() {
                show_waiting(&model, cx);
            }
        });
    })
    .detach();
}
