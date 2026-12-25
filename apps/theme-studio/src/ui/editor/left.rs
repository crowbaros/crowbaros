// SPDX-License-Identifier: MIT

use super::super::{
    Action, Key, Studio,
    controls::{Control, Look, RADIUS, quiet, status},
    fetch::{self, Fetch},
    session::{Download, Read, Session},
};
use crowbar_actions::{ActionError, appearance::library::PicturesAdded};
use gpui::{prelude::*, *};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(in crate::ui) fn fetch(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) {
    let (fetch, worker) = Fetch::start(cx);
    let Some(session) = s.session.as_mut().filter(|session| session.download.is_none()) else {
        return;
    };
    let Some(pictures) = session.theme.left().cloned() else {
        return;
    };
    let stop = fetch.stop();
    session.download = Some(Download {
        pictures: pictures.clone(),
        fetch,
        read: None,
    });
    let paths = s.paths.clone();
    let rx = fetch::apart(move |tx| {
        let read = worker.watch(|watch| pictures.read(&paths, watch));
        let _ = tx.try_send(read);
    });
    cx.spawn_in(w, async move |this, cx| {
        let read = rx.recv().await;
        let read = read.unwrap_or_else(|_| Err(ActionError::internal("The download did not start. Try again.")));
        let _ = this.update_in(cx, |s, w, cx| {
            if !stop.load(Ordering::Acquire) {
                arrive(s, &stop, read, w, cx);
                cx.notify();
            }
        });
    })
    .detach();
    s.quiet();
    s.focus_on(Key::StopLeft, w, cx);
}

pub(in crate::ui) fn stop(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) {
    if let Some(session) = &mut s.session {
        session.download = None;
    }
    s.focus_on(Key::FetchLeft, w, cx);
    s.say("Download stopped.");
}

pub(in crate::ui) fn join(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) {
    if s.busy {
        return;
    }
    let sessions = s.session.iter_mut().chain(&mut s.kept);
    let ready: Vec<_> = sessions
        .filter_map(|session| {
            let download = session.download.as_mut()?;
            Some((download.fetch.stop(), download.read.take()?))
        })
        .collect();
    for (stop, read) in ready {
        let failed = s.error.then(|| s.message.clone());
        arrive(s, &stop, read, w, cx);
        if let Some(failed) = failed {
            s.fail(failed);
        }
        cx.notify();
    }
}

struct Added {
    count: usize,
    known: usize,
    unread: usize,
    beyond: usize,
}

impl Added {
    fn told(&self, elsewhere: Option<&str>) -> String {
        let mut told = match (self.count, self.known) {
            (0, 0) if self.beyond > 0 => return "There is no room for more wallpapers.".to_owned(),
            (0, 0) => return "None of these wallpapers can be read.".to_owned(),
            (0, known) => {
                let theme = elsewhere.map_or_else(|| "The theme".to_owned(), |title| format!("“{title}”"));
                let part = if self.unread + self.beyond > 0 {
                    format!("{known} of ")
                } else {
                    String::new()
                };
                format!("{theme} has {part}these wallpapers already.")
            }
            (count, _) => {
                let place = elsewhere.map_or_else(String::new, |title| format!(" to “{title}”"));
                let noun = if count == 1 { "wallpaper" } else { "wallpapers" };
                format!("{count} {noun} added{place}.")
            }
        };
        if self.beyond > 0 {
            told = format!("{told} There was no room for {} more.", self.beyond);
        }
        if self.unread > 0 {
            told = format!("{told} {} could not be read.", self.unread);
        }
        told
    }
}

fn arrive(s: &mut Studio, stop: &Arc<AtomicBool>, read: Read, w: &mut Window, cx: &mut Context<Studio>) {
    let holds = |session: &Session| {
        let download = session.download.as_ref();
        download.is_some_and(|download| download.fetch.stops_with(stop))
    };
    let open = s.session.as_ref().is_some_and(holds);
    let had_focus = open && s.focused(&Key::StopLeft, w);
    let (paths, busy) = (s.paths.clone(), s.busy);
    let mut sessions = s.session.iter_mut().chain(&mut s.kept);
    let Some(session) = sessions.find(|session| holds(session)) else {
        return;
    };
    if busy {
        if let Some(download) = &mut session.download {
            download.read = Some(read);
        }
        return;
    }
    session.download = None;
    let title = session.title();
    let added = read.and_then(|(read, unread)| {
        let mut theme = session.theme.clone();
        let came = read.len();
        let PicturesAdded { added, known } = theme.add_pictures(&paths, read)?;
        session.show(theme)?;
        Ok(Added {
            count: added,
            known,
            unread,
            beyond: came - added - known,
        })
    });
    let next = if session.theme.left().is_some() {
        Key::FetchLeft
    } else {
        session.theme.selected().map_or(Key::Add, Key::Picture)
    };
    if open {
        s.follow_edit(w, cx);
        if had_focus {
            s.focus_on(next, w, cx);
        }
    }
    match added {
        Ok(added) if added.count + added.known == 0 => s.fail(added.told(None)),
        Ok(added) => s.say(added.told((!open).then_some(&title))),
        Err(error) => s.fail(error.message),
    }
}

pub(super) fn is_shown(session: &Session) -> bool {
    session.download.is_some() || session.theme.left().is_some()
}

pub(super) fn view(s: &mut Studio, width: f32, w: &Window, cx: &mut Context<Studio>) -> Option<Div> {
    let p = s.palette;
    let session = s.session.as_ref()?;
    let narrow = width < p.text_size().grow(290.);
    let (told, control) = if let Some(running) = &session.download {
        (
            fetch::view("left-status", p, "Downloading…", running.fetch.progress(), narrow),
            Control::text(Key::StopLeft, "Cancel", Action::StopLeft),
        )
    } else {
        let size = session.theme.left()?.left();
        let text = match size.count {
            1 => "1 wallpaper".to_owned(),
            count => format!("{count} wallpapers"),
        };
        (
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(status("left-status", p, text).truncate())
                .child(quiet(p, format!("{} MB to download", fetch::megabytes(size.bytes))).truncate()),
            Control::text(Key::FetchLeft, "Download", Action::FetchLeft),
        )
    };
    let control = control.look(Look::Tinted).follow();
    let lines = p.interface.line(20.) + p.interface.line(17.);
    Some(
        div()
            .mt(px(4.))
            .flex()
            .items_center()
            .gap(px(12.))
            .py(px(8.))
            .pl(px(12.))
            .pr(px(8.))
            .rounded(px(RADIUS + 2.))
            .bg(rgb(p.surface))
            .child(
                told.h(if narrow { lines + px(fetch::BAR) } else { lines })
                    .justify_center(),
            )
            .child(control.draw(&mut s.controls, p, w, cx).flex_none()),
    )
}
