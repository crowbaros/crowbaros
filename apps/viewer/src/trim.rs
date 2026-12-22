// SPDX-License-Identifier: MIT
//! Cuts the start and end off a video and saves what is left as a new file.

mod range;
mod save;
#[cfg(test)]
mod tests;
mod view;

pub(crate) use view::render;

use crate::{
    animation,
    app::{Document, Viewer},
    media::Control,
    media_view::{self, Media},
};
use crowbar_ui::FocusPool;
use gpui::{Bounds, Context, Pixels, Window};
use range::{Edge, Move, Range};
use save::{Job, Original, Progress, Saved, Writer};
use std::{
    cell::Cell,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

pub(crate) const NO_LENGTH: &str = "This video does not say how long it is, so it cannot be trimmed.";
const TICK: Duration = Duration::from_millis(250);

/// Where a person goes when they leave Trim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Leave {
    /// Back to the video.
    Trim,
    /// Out of the window.
    Window,
    /// To another file they are about to choose.
    Open,
}

struct Saving {
    job: animation::Job,
    progress: Arc<Progress>,
    replaces: bool,
    /// When the first of the video was written, and how much that was.
    began: Option<(Instant, u64)>,
}

pub(crate) struct Trim {
    range: Range,
    reading: bool,
    dragging: Option<view::Grip>,
    track: Rc<Cell<Option<Bounds<Pixels>>>>,
    asking: Option<Leave>,
    saving: Option<Saving>,
    leaving: Option<Leave>,
    focus: FocusPool<&'static str>,
    focus_next: Option<&'static str>,
    error: Option<String>,
    left_out: Option<&'static str>,
    writer: Writer,
}

fn media(view: &mut Viewer) -> Option<&mut Media> {
    match &mut view.document {
        Some(Document::Media(media)) => Some(media),
        _ => None,
    }
}

/// Whether to offer Trim for the open file, and whether it can be used.
pub(crate) fn offer(view: &Viewer) -> Option<bool> {
    let Some(Document::Media(media)) = &view.document else {
        return None;
    };
    let info = &media.source().info;
    info.video()?;
    Some(info.can_trim() && view.can_change_file())
}

fn left_out(media: &Media) -> Option<&'static str> {
    let info = &media.source().info;
    match (info.subtitle_tracks().next().is_some(), !info.chapters.is_empty()) {
        (true, true) => Some("The trimmed video will have no subtitles and no chapters."),
        (true, false) => Some("The trimmed video will have no subtitles."),
        (false, true) => Some("The trimmed video will have no chapters."),
        (false, false) => None,
    }
}

pub(crate) fn begin(view: &mut Viewer, cx: &mut Context<Viewer>) {
    view.opening_trim = false;
    if !view.can_change_file() {
        return;
    }
    let Some(Document::Media(media)) = &view.document else {
        return;
    };
    let info = &media.source().info;
    if !info.can_trim() {
        let message = if info.video().is_some() {
            NO_LENGTH
        } else {
            "Choose a video to trim."
        };
        view.report(message, cx);
        cx.notify();
        return;
    }
    let trim = Trim {
        range: Range::new(info.length()),
        reading: false,
        dragging: None,
        track: Rc::default(),
        asking: None,
        saving: None,
        leaving: None,
        focus: FocusPool::new(),
        focus_next: Some(view::START),
        error: None,
        left_out: left_out(media),
        writer: Writer::default(),
    };
    view.trim = Some(trim);
    view.inspector = false;
    view.status.clear();
    media_view::control(view, Control::Pause(true), cx);
    media_view::previews(view, cx);
    read_next(view, cx);
    eprintln!("VIEWER trim=opened");
    cx.notify();
}

/// Reads the frames a handle waits for, one look at a time.
fn read_next(view: &mut Viewer, cx: &mut Context<Viewer>) {
    let Some(Document::Media(media)) = &view.document else {
        return;
    };
    let source = media.source().clone();
    let Some(trim) = view.trim.as_mut().filter(|trim| !trim.reading) else {
        return;
    };
    let Some(reading) = trim.range.reading() else { return };
    trim.reading = true;
    let generation = view.generation;
    let cancelled = view.output_job.token();
    let task = cx
        .background_executor()
        .spawn(async move { source.frames_near(reading.at, reading.reach, &cancelled) });
    cx.spawn(async move |this, cx| {
        let frames = task.await;
        let _ = this.update(cx, |view, cx| {
            if view.generation != generation {
                return;
            }
            let Some(trim) = &mut view.trim else { return };
            trim.reading = false;
            let found = frames.and_then(|frames| {
                if trim.range.take(reading, frames) {
                    Ok(())
                } else {
                    Err("Could not find a frame there.".to_owned())
                }
            });
            if let Err(error) = found {
                if trim.range.is_known() {
                    trim.range.stay(reading.edge);
                    trim.error = Some(error);
                } else {
                    leave(view, cx);
                    view.report(format!("Could not trim this video. {error}"), cx);
                }
            } else if trim.range.is_known() {
                show(view, Some(reading.edge));
            }
            read_next(view, cx);
            cx.notify();
        });
    })
    .detach();
}

/// Keeps playback to what is kept, and shows the frame at `edge`.
fn show(view: &mut Viewer, edge: Option<Edge>) {
    let Some(trim) = &view.trim else { return };
    let (first, last) = (trim.range.frame(Edge::Start), trim.range.frame(Edge::End));
    let Some(Document::Media(media)) = &mut view.document else {
        return;
    };
    media.keep_to(Some((first, last)));
    let frame = match edge {
        Some(Edge::Start) => first,
        Some(Edge::End) => last,
        None => return,
    };
    let _ = media.control(Control::Pause(true));
    let _ = media.control(Control::Show(frame.start, frame.end.saturating_sub(frame.start)));
}

fn go(view: &mut Viewer, edge: Edge, to: Move, cx: &mut Context<Viewer>) {
    let Some(trim) = view.trim.as_mut().filter(|trim| trim.is_editable()) else {
        return;
    };
    trim.error = None;
    if trim.range.go(edge, to) {
        show(view, Some(edge));
    } else {
        read_next(view, cx);
    }
    cx.notify();
}

/// Moves a handle to the frame that is playing.
fn mark(view: &mut Viewer, edge: Edge, cx: &mut Context<Viewer>) {
    if let Some(media) = media(view) {
        let at = media.state().position.unwrap_or_default();
        go(view, edge, Move::To((at.max(0.) * 1_000_000.).round() as u64), cx);
    }
}

impl Trim {
    fn is_editable(&self) -> bool {
        self.range.is_known() && self.saving.is_none() && self.asking.is_none()
    }

    fn may_save(&self) -> bool {
        self.is_editable() && self.range.is_settled() && self.range.cuts()
    }
}

/// Whether Trim can be left for `to` now. If not, it asks first.
pub(crate) fn may_leave(view: &mut Viewer, to: Leave, w: &mut Window, cx: &mut Context<Viewer>) -> bool {
    let Some(trim) = &mut view.trim else { return true };
    if trim.leaving.is_some() {
        return false;
    }
    if trim.saving.is_none() && !trim.range.cuts() {
        return true;
    }
    trim.dragging = None;
    trim.asking = Some(to);
    trim.focus.handle(view::KEEP, cx).focus(w, cx);
    cx.notify();
    false
}

/// Asks to leave, or leaves at once.
fn try_leave(view: &mut Viewer, to: Leave, w: &mut Window, cx: &mut Context<Viewer>) {
    if may_leave(view, to, w, cx) {
        go_to(view, to, w, cx);
    }
}

fn answer(view: &mut Viewer, leaves: bool, w: &mut Window, cx: &mut Context<Viewer>) {
    let Some(trim) = &mut view.trim else { return };
    let Some(to) = trim.asking.take() else { return };
    let key = if trim.saving.is_some() { view::STOP } else { view::START };
    if !leaves {
        trim.focus.handle(key, cx).focus(w, cx);
    } else if let Some(saving) = &trim.saving {
        saving.job.cancel();
        trim.leaving = Some(to);
        trim.focus.handle(view::STOP, cx).focus(w, cx);
    } else {
        go_to(view, to, w, cx);
    }
    cx.notify();
}

fn go_to(view: &mut Viewer, to: Leave, w: &mut Window, cx: &mut Context<Viewer>) {
    match to {
        Leave::Window => w.remove_window(),
        Leave::Trim => {
            leave(view, cx);
            view.focus.focus(w, cx);
        }
        Leave::Open => {
            leave(view, cx);
            view.focus.focus(w, cx);
            view.choose(w, cx);
        }
    }
    cx.notify();
}

fn leave(view: &mut Viewer, cx: &mut Context<Viewer>) {
    view.trim = None;
    if let Some(media) = media(view) {
        media.keep_to(None);
    }
    cx.notify();
}

/// Stops a save. The original is all that is left of it.
fn stop(view: &mut Viewer, cx: &mut Context<Viewer>) {
    if let Some(saving) = view.trim.as_ref().and_then(|trim| trim.saving.as_ref()) {
        saving.job.cancel();
        cx.notify();
    }
}

fn save(view: &mut Viewer, replaces: bool, w: &mut Window, cx: &mut Context<Viewer>) {
    let trash = replaces.then(|| view.trash_folder()).transpose();
    let Some(Document::Media(media)) = &view.document else {
        return;
    };
    let source = media.source().clone();
    let Some(trim) = view.trim.as_mut().filter(|trim| trim.may_save()) else {
        return;
    };
    let replace = match trash {
        Ok(trash) => trash,
        Err(error) => {
            trim.error = Some(error);
            cx.notify();
            return;
        }
    };
    let job = Job {
        source,
        first: trim.range.frame(Edge::Start),
        last: trim.range.frame(Edge::End),
        replace,
        writer: trim.writer.clone(),
    };
    let progress = Arc::new(Progress::default());
    let progress_of = progress.clone();
    let running = animation::Job::default();
    let cancelled = running.token();
    let (told, result) = async_channel::bounded(1);
    let writer = std::thread::Builder::new().name("viewer-trim".into()).spawn(move || {
        let _ = told.send_blocking(job.save(&progress_of, &cancelled));
    });
    if let Err(error) = writer {
        trim.error = Some(format!("Could not save the trimmed video. {error}"));
        cx.notify();
        return;
    }
    trim.error = None;
    trim.saving = Some(Saving {
        job: running,
        progress,
        replaces,
        began: None,
    });
    trim.focus.handle(view::STOP, cx).focus(w, cx);
    watch(view, cx);
    cx.spawn_in(w, async move |this, cx| {
        let result = result
            .recv()
            .await
            .unwrap_or_else(|_| Err("Saving stopped unexpectedly.".into()));
        let _ = this.update_in(cx, |view, w, cx| finish(view, result, w, cx));
    })
    .detach();
    cx.notify();
}

/// Draws the progress of a save as long as it runs.
fn watch(view: &Viewer, cx: &mut Context<Viewer>) {
    let generation = view.generation;
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(TICK).await;
            let goes_on = this.update(cx, |view, cx| {
                let saving = view.trim.as_mut().and_then(|trim| trim.saving.as_mut());
                let Some(saving) = saving.filter(|_| view.generation == generation) else {
                    return false;
                };
                let written = saving.progress.written();
                if saving.began.is_none() && written > 0 {
                    saving.began = Some((Instant::now(), written));
                }
                cx.notify();
                true
            });
            if !goes_on.unwrap_or(false) {
                break;
            }
        }
    })
    .detach();
}

fn said(saved: &Saved) -> String {
    let name = saved.path.file_name().unwrap_or_default().to_string_lossy();
    match &saved.original {
        Original::Kept => format!("Saved {name} beside the original."),
        Original::Replaced => format!("Saved {name}. The original is in the Trash."),
        Original::NameTaken => {
            format!("Saved {name}. The original is in the Trash, and another file has its name.")
        }
        Original::Gone => format!("Saved {name}. The original was moved or deleted meanwhile."),
        Original::NotMoved(error) => format!("Saved {name} and kept the original. {error}"),
    }
}

fn finish(view: &mut Viewer, result: Result<Saved, String>, w: &mut Window, cx: &mut Context<Viewer>) {
    let Some(trim) = &mut view.trim else { return };
    let Some(saving) = trim.saving.take() else { return };
    trim.asking = None;
    let leaving = trim.leaving.take();
    match result {
        Ok(saved) => {
            eprintln!("VIEWER trim=saved way={:?}", saved.way);
            let status = said(&saved);
            leave(view, cx);
            view.focus.focus(w, cx);
            if matches!(saved.original, Original::Kept | Original::NotMoved(_)) {
                view.report(status, cx);
            } else {
                view.open_in_place(saved.path, status, cx);
            }
        }
        Err(_) if saving.job.cancelled() => {
            trim.error = Some("Saving stopped. Nothing was saved.".into());
            trim.focus_next = Some(if saving.replaces { view::REPLACE } else { view::SAVE });
        }
        Err(error) => {
            eprintln!("VIEWER trim=failed");
            trim.error = Some(error);
            trim.focus_next = Some(if saving.replaces { view::REPLACE } else { view::SAVE });
        }
    }
    if let Some(to) = leaving {
        go_to(view, to, w, cx);
    }
    cx.notify();
}
