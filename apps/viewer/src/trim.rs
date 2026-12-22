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
    media_worker::Info,
};
use crowbar_ui::FocusPool;
use gpui::{Bounds, Context, Pixels, Window};
use range::{Edge, Move, Range};
use save::{Course, Job, Original, Saved, Writer};
use std::{
    cell::Cell,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

const NO_LENGTH: &str = "This video does not say how long it is, so it cannot be trimmed.";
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
    course: Arc<Course>,
    replaces: bool,
    /// When the first of the video was written, and how much that was.
    began: Option<(Instant, u64)>,
    /// Whether the window has taken Cancel away.
    past_stopping: bool,
}

impl Drop for Saving {
    fn drop(&mut self) {
        self.course.stop();
    }
}

pub(crate) struct Trim {
    range: Range,
    reading: bool,
    /// The reading of frames, which ends with this visit to Trim.
    reads: animation::Job,
    dragging: Option<view::Grip>,
    track: Rc<Cell<Option<Bounds<Pixels>>>>,
    asking: Option<Leave>,
    saving: Option<Saving>,
    leaving: Option<Leave>,
    focus: FocusPool<&'static str>,
    focus_next: Option<&'static str>,
    error: Option<String>,
    left_out: Option<String>,
    writer: Writer,
}

fn media(view: &mut Viewer) -> Option<&mut Media> {
    match &mut view.document {
        Some(Document::Media(media)) => Some(media),
        _ => None,
    }
}

pub(crate) struct Offer {
    pub(crate) enabled: bool,
    pub(crate) why_not: Option<&'static str>,
}

fn why_not(info: &Info) -> Option<&'static str> {
    if info.can_trim() {
        None
    } else if info.video().is_none() {
        Some("Choose a video to trim.")
    } else if info.duration().is_none() {
        Some(NO_LENGTH)
    } else if info.hides_its_times() {
        Some("This AVI does not say when its frames are shown, so it cannot be cut exactly.")
    } else {
        Some("This video is a single picture, so there is nothing to trim.")
    }
}

/// Whether to offer Trim for the open file, and why it cannot be used if so.
pub(crate) fn offer(view: &Viewer) -> Option<Offer> {
    let Some(Document::Media(media)) = &view.document else {
        return None;
    };
    let info = &media.source().info;
    info.video()?;
    let why_not = why_not(info);
    Some(Offer {
        enabled: why_not.is_none() && view.can_change_file(),
        why_not,
    })
}

/// Whether playback is left as it is, while a save runs or a question is asked.
pub(crate) fn holds(view: &Viewer) -> bool {
    view.trim
        .as_ref()
        .is_some_and(|trim| trim.saving.is_some() || trim.asking.is_some())
}

/// What the new file will not have of the original.
fn left_out(info: &Info) -> Option<String> {
    let lost = info.audio_tracks().count() - info.kept_sound().count();
    let without: Vec<_> = [
        (info.subtitle_tracks().next().is_some(), "no subtitles"),
        (!info.chapters.is_empty(), "no chapters"),
        (
            lost > 0 && info.kept_sound().next().is_none(),
            "no sound, since it cannot be read",
        ),
    ]
    .into_iter()
    .filter_map(|(is_left_out, what)| is_left_out.then_some(what))
    .collect();
    let mut sentences = Vec::new();
    if let Some((last, others)) = without.split_last() {
        let all = if others.is_empty() {
            (*last).to_owned()
        } else {
            format!("{} and {last}", others.join(", "))
        };
        sentences.push(format!("The trimmed video will have {all}."));
    }
    if lost > 0 && info.kept_sound().next().is_some() {
        sentences.push(match lost {
            1 => "One track of its sound cannot be read and is left out.".into(),
            tracks => format!("{tracks} tracks of its sound cannot be read and are left out."),
        });
    }
    (!sentences.is_empty()).then(|| sentences.join(" "))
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
    if let Some(message) = why_not(info) {
        view.report(message, cx);
        cx.notify();
        return;
    }
    let trim = Trim {
        range: Range::new(info.length()),
        reading: false,
        reads: animation::Job::default(),
        dragging: None,
        track: Rc::default(),
        asking: None,
        saving: None,
        leaving: None,
        focus: FocusPool::new(),
        focus_next: Some(view::START),
        error: None,
        left_out: left_out(info),
        writer: Writer::default(),
    };
    view.trim = Some(trim);
    view.inspector = false;
    view.status.clear();
    media_view::control(view, Control::Pause(true), cx);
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
    let visit = trim.reads.token();
    let cancelled = visit.clone();
    let task = cx
        .background_executor()
        .spawn(async move { source.frames_near(reading.at, reading.reach, &cancelled) });
    cx.spawn(async move |this, cx| {
        let frames = task.await;
        let _ = this.update(cx, |view, cx| {
            let of_this_visit = |trim: &&mut Trim| Arc::ptr_eq(&trim.reads.token(), &visit);
            let Some(trim) = view.trim.as_mut().filter(of_this_visit) else {
                return;
            };
            trim.reading = false;
            let was_known = trim.range.is_known();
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
                    view.refocus = true;
                    view.report(format!("Could not trim this video. {error}"), cx);
                }
            } else if trim.range.is_known() {
                show(view, if was_known { reading.edge } else { Edge::Start });
                media_view::previews(view, cx);
            }
            read_next(view, cx);
            cx.notify();
        });
    })
    .detach();
}

/// Keeps playback to what is kept, and shows the frame at `edge`.
fn show(view: &mut Viewer, edge: Edge) {
    let Some(trim) = &view.trim else { return };
    let (first, last) = (trim.range.frame(Edge::Start), trim.range.frame(Edge::End));
    let Some(Document::Media(media)) = &mut view.document else {
        return;
    };
    media.keep_to(Some((first, last)));
    media.show(match edge {
        Edge::Start => first,
        Edge::End => last,
    });
}

fn go(view: &mut Viewer, edge: Edge, to: Move, cx: &mut Context<Viewer>) {
    let Some(trim) = view.trim.as_mut().filter(|trim| trim.is_editable()) else {
        return;
    };
    trim.error = None;
    if trim.range.go(edge, to) {
        show(view, edge);
    } else {
        read_next(view, cx);
    }
    cx.notify();
}

/// Moves a handle to the frame in view, which is the last kept one once playing has
/// ended.
fn mark(view: &mut Viewer, edge: Edge, cx: &mut Context<Viewer>) {
    let last = view.trim.as_ref().map(|trim| trim.range.frame(Edge::End).start);
    if let (Some(last), Some(media)) = (last, media(view)) {
        let state = media.state();
        let at = if state.ended {
            last
        } else {
            (state.position.unwrap_or_default().max(0.) * 1_000_000.).round() as u64
        };
        go(view, edge, Move::To(at), cx);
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
    if trim.saving.as_ref().is_some_and(|saving| saving.course.goes_through()) {
        trim.leaving = Some(to);
        return false;
    }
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
        saving.course.stop();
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

/// Stops a save, unless it already goes through. The original is all that is left of it.
fn stop(view: &mut Viewer, cx: &mut Context<Viewer>) {
    if let Some(saving) = view.trim.as_ref().and_then(|trim| trim.saving.as_ref()) {
        saving.course.stop();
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
    let course = Arc::new(Course::default());
    let its = course.clone();
    let (told, result) = async_channel::bounded(1);
    let writer = std::thread::Builder::new().name("viewer-trim".into()).spawn(move || {
        let _ = told.send_blocking(job.save(&its));
    });
    if let Err(error) = writer {
        trim.error = Some(format!("Could not save the trimmed video. {error}"));
        cx.notify();
        return;
    }
    trim.error = None;
    trim.dragging = None;
    trim.saving = Some(Saving {
        course,
        replaces,
        began: None,
        past_stopping: false,
    });
    trim.focus.handle(view::STOP, cx).focus(w, cx);
    media_view::control(view, Control::Pause(true), cx);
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
                let same = view.generation == generation;
                let Some(trim) = view.trim.as_mut().filter(|_| same) else {
                    return false;
                };
                let Some(saving) = &mut trim.saving else { return false };
                if saving.course.goes_through() && !saving.past_stopping {
                    saving.past_stopping = true;
                    trim.asking = None;
                    view.refocus = true;
                }
                let written = saving.course.written();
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
        Original::Kept => format!("Saved as {name}"),
        Original::Replaced => "Replaced. The original is in the Trash.".into(),
        Original::NameTaken => format!("Original in the Trash, its name taken by another file. Saved as {name}"),
        Original::Gone => format!("Saved as {name}. The original has gone."),
        Original::NotMoved(error) => {
            eprintln!("VIEWER trim=original-kept {error}");
            format!("Saved as {name}. The original could not go to the Trash.")
        }
        Original::KeptAlone => "The new file was changed or moved at once. The original stays.".into(),
        Original::InTrashAlone => "The original is in the Trash. The new file was changed or moved meanwhile.".into(),
    }
}

fn finish(view: &mut Viewer, result: Result<Saved, String>, w: &mut Window, cx: &mut Context<Viewer>) {
    let Some(trim) = &mut view.trim else { return };
    let Some(saving) = trim.saving.take() else { return };
    trim.asking = None;
    let leaving = trim.leaving.take();
    let leaves = result.is_ok() || saving.course.was_stopped();
    match result {
        Ok(saved) => {
            eprintln!("VIEWER trim=saved way={:?}", saved.way);
            let status = said(&saved);
            leave(view, cx);
            view.focus.focus(w, cx);
            if matches!(
                saved.original,
                Original::Kept | Original::NotMoved(_) | Original::KeptAlone | Original::InTrashAlone
            ) {
                view.report(status, cx);
            } else {
                view.open_in_place(saved.path, status, cx);
            }
        }
        Err(_) if saving.course.was_stopped() => {
            trim.error = Some("Saving stopped. Nothing was saved.".into());
            trim.focus_next = Some(if saving.replaces { view::REPLACE } else { view::SAVE });
        }
        Err(error) => {
            eprintln!("VIEWER trim=failed");
            trim.error = Some(error);
            trim.focus_next = Some(if saving.replaces { view::REPLACE } else { view::SAVE });
        }
    }
    if let Some(to) = leaving.filter(|_| leaves) {
        go_to(view, to, w, cx);
    }
    cx.notify();
}
