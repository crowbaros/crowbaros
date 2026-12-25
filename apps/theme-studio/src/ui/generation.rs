// SPDX-License-Identifier: MIT

use super::{
    Action, Job, Key, Outcome, Page, Studio, WorkingTheme,
    controls::{Control, Look, RADIUS, heading, quiet, status, text_field},
    session::Session,
    work::Listing,
};
use crowbar_actions::{
    ActionError, ErrorKind,
    appearance::library::{self, ArtworkGeneration, ArtworkOffer},
};
use crowbar_ui::scroll;
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, InputState};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Command {
    Cancel,
    Choose,
    Remove,
    Check,
    Generate,
}

#[derive(Clone, Copy)]
enum After {
    Leave,
    Close,
}

struct Running {
    request: ArtworkGeneration,
    after: Option<After>,
    _observer: Task<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.request.cancel();
    }
}

enum Made {
    Theme(Box<Session>),
    Wallpaper(Box<library::Picture>),
}

pub(super) struct Workspace {
    pub(super) joins: bool,
    pub(super) prompt: Entity<InputState>,
    offer: Result<ArtworkOffer, String>,
    _edits: Subscription,
    reference: Option<PathBuf>,
    running: Option<Running>,
}

impl Workspace {
    pub(super) fn close_after_cleanup(&mut self) -> bool {
        let Some(running) = &mut self.running else { return false };
        running.request.cancel();
        running.after = Some(After::Close);
        true
    }

    #[cfg(test)]
    pub(super) fn running(&self) -> bool {
        self.running.is_some()
    }

    fn ready(&self, cx: &App) -> bool {
        self.running.is_none() && self.offer.is_ok() && !self.prompt.read(cx).value().trim().is_empty()
    }
}

pub(super) fn show(
    s: &mut Studio,
    offer: Result<ArtworkOffer, String>,
    joins: bool,
    w: &mut Window,
    cx: &mut Context<Studio>,
) {
    if let Some(Page::Generation(page)) = &mut s.page {
        page.offer = offer;
        page.prompt.read(cx).focus_handle(cx).focus(w, cx);
        return;
    }
    let prompt = cx.new(|cx| InputState::new(w, cx).placeholder("A misty coast at sunrise"));
    let edits = cx.subscribe_in(&prompt, w, |s, _, event, w, cx| match event {
        InputEvent::Change => {
            s.quiet();
            cx.notify();
        }
        InputEvent::PressEnter { .. } => s.execute(Action::Generation(Command::Generate), w, cx),
        _ => (),
    });
    let ready = offer.is_ok();
    s.enter_page(Page::Generation(Box::new(Workspace {
        joins,
        offer,
        prompt: prompt.clone(),
        _edits: edits,
        reference: None,
        running: None,
    })));
    if ready {
        prompt.read(cx).focus_handle(cx).focus(w, cx);
    } else {
        s.focus_on(Key::Generation(Command::Check), w, cx);
    }
}

pub(super) fn command(s: &mut Studio, command: Command, w: &mut Window, cx: &mut Context<Studio>) {
    let Some(Page::Generation(page)) = &mut s.page else {
        return;
    };
    match command {
        Command::Cancel => match &mut page.running {
            Some(running) => {
                if running.request.cancel() {
                    running.after = Some(After::Leave);
                }
            }
            None => s.leave_page(w, cx),
        },
        _ if page.running.is_some() => return,
        Command::Check => {
            let joins = page.joins;
            s.run(Job::CheckArtwork { joins }, w, cx);
        }
        Command::Choose => {
            s.busy = true;
            let picker = crowbar_ui::choose_file("Use as reference", cx);
            cx.spawn_in(w, async move |this, cx| {
                let result = picker.await;
                let _ = this.update_in(cx, |s, w, cx| {
                    s.rest(w, cx);
                    let Some(Page::Generation(page)) = &mut s.page else {
                        return;
                    };
                    match result {
                        Ok(Some(path)) => page.reference = Some(path),
                        Ok(None) => (),
                        Err(reason) => s.fail(reason),
                    }
                    s.focus_on(Key::Generation(Command::Choose), w, cx);
                    cx.notify();
                });
            })
            .detach();
        }
        Command::Remove => {
            page.reference = None;
            s.focus_on(Key::Generation(Command::Choose), w, cx);
        }
        Command::Generate if page.ready(cx) => {
            let prompt = page.prompt.read(cx).value().to_string();
            let Ok(offer) = &page.offer else { return };
            let request = ArtworkGeneration::new(offer, prompt, page.reference.clone());
            let worker = request.clone();
            let paths = s.paths.clone();
            let joins = page.joins;
            let (tx, rx) = async_channel::bounded(1);
            let started = std::thread::Builder::new()
                .name("wallpaper-generation".into())
                .spawn(move || {
                    let result = library::generate_picture(&paths, &worker, &|| false).and_then(|picture| {
                        if joins {
                            return Ok(Made::Wallpaper(Box::new(picture)));
                        }
                        let theme = WorkingTheme::from_picture(picture)?;
                        Ok(Made::Theme(Box::new(Session::prepare(theme)?)))
                    });
                    let _ = tx.try_send((result, Listing::read(&paths)));
                });
            if started.is_err() {
                s.fail("Could not start image generation. Try again.");
                return;
            }
            let observer = cx.spawn_in(w, async move |this, cx| {
                let result = rx.recv().await;
                let _ = this.update_in(cx, |s, w, cx| match result {
                    Ok((made, listing)) => finish(s, made, Some(listing), w, cx),
                    Err(_) => finish(s, Err(ActionError::internal("Image generation stopped.")), None, w, cx),
                });
            });
            page.running = Some(Running {
                request,
                after: None,
                _observer: observer,
            });
            s.quiet();
            s.focus_on(Key::Generation(Command::Cancel), w, cx);
        }
        Command::Generate => (),
    }
    cx.notify();
}

fn finish(
    s: &mut Studio,
    result: Result<Made, ActionError>,
    listing: Option<Listing>,
    w: &mut Window,
    cx: &mut Context<Studio>,
) {
    let Some(Page::Generation(page)) = &mut s.page else {
        return;
    };
    let after = page.running.take().and_then(|running| running.after);
    cx.notify();
    match after {
        Some(After::Close) => {
            s.leave_page(w, cx);
            s.execute(Action::Close, w, cx);
            return;
        }
        Some(After::Leave) => {
            s.leave_page(w, cx);
            s.say("Cancelled. Nothing was added.");
            return;
        }
        None => (),
    }
    let open = s.session.as_ref().map(|session| session.theme.clone());
    let joined = result.and_then(|made| match (made, open) {
        (Made::Theme(session), _) => Ok(Outcome::Made(session)),
        (Made::Wallpaper(picture), Some(mut theme)) => {
            theme.add_picture(&s.paths, *picture, None)?;
            Ok(Outcome::Changed(Box::new(theme), "Wallpaper added.".into()))
        }
        (Made::Wallpaper(_), None) => Err(ActionError::internal("The theme is no longer open.")),
    });
    let outcome = match joined {
        Ok(outcome) => {
            if matches!(outcome, Outcome::Changed(..)) {
                s.leave_page(w, cx);
            }
            outcome
        }
        Err(error) => {
            if error.kind == ErrorKind::Conflict {
                page.offer = Err(error.message);
            } else {
                page.prompt.read(cx).focus_handle(cx).focus(w, cx);
                s.fail(error.message);
            }
            return;
        }
    };
    if let Some(listing) = listing
        && let Err(error) = s.finish(outcome, listing, w, cx)
    {
        s.fail(error.message);
    }
}

pub(super) fn body(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let Some(Page::Generation(page)) = &s.page else {
        return div();
    };
    let joins = page.joins;
    let running = page.running.is_some();
    let stopping = page.running.as_ref().is_some_and(|run| run.after.is_some());
    let ready = page.ready(cx);
    let recipient = page.offer.as_ref().map(ArtworkOffer::disclosure).map_err(Clone::clone);
    let reference = page.reference.as_ref().map(|path| {
        path.file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned()
    });
    let prompt = page.prompt.clone();
    let mut button = |command, label: &'static str, look, enabled: bool, cx: &mut Context<Studio>| {
        Control::text(Key::Generation(command), label, Action::Generation(command))
            .look(look)
            .enabled(enabled)
            .follow()
            .draw(&mut s.controls, p, w, cx)
    };
    let column = div().flex().flex_col().gap(px(20.));
    let recipient = match recipient {
        Ok(recipient) => recipient,
        Err(reason) => {
            return column
                .child(status("generation-unavailable", p, reason))
                .child(
                    div()
                        .flex()
                        .child(button(Command::Check, "Check again", Look::Primary, true, cx)),
                );
        }
    };
    let focused = prompt.read(cx).focus_handle(cx).is_focused(w);
    let title = if stopping {
        "Stopping…"
    } else if running {
        "Making your wallpaper…"
    } else {
        "Describe the wallpaper"
    };
    let field = text_field(&prompt, p, w, cx)
        .aria_label("Describe the wallpaper")
        .disabled(running);
    let told = if running {
        "It is working from your words and any reference picture."
    } else {
        "Generate sends your words and any reference picture there. Nothing else leaves this computer."
    };
    let result = if joins {
        "The picture joins the open theme. Its colors stay as they are."
    } else {
        "The picture starts a new theme with its own colors."
    };
    let mut column = column
        .child(heading(p, title))
        .child(scroll::target(div().child(field), focused));
    if !running {
        let name = reference.clone();
        column = column.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(button(
                    Command::Choose,
                    if reference.is_some() {
                        "Change reference…"
                    } else {
                        "Add a reference picture…"
                    },
                    Look::Tinted,
                    true,
                    cx,
                ))
                .children(name.map(|name| status("generation-reference", p, name).truncate()))
                .when(reference.is_some(), |d| {
                    d.child(button(Command::Remove, "Remove", Look::Quiet, true, cx))
                }),
        );
    }
    column
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .p(px(16.))
                .rounded(px(RADIUS + 2.))
                .bg(rgb(p.surface))
                .child(status("generation-recipient", p, recipient))
                .child(quiet(p, told)),
        )
        .child(quiet(p, format!("{result} Nothing is saved until you choose Save.")))
        .child(div().flex().child(if running {
            button(Command::Cancel, "Cancel", Look::Tinted, !stopping, cx)
        } else {
            button(Command::Generate, "Generate", Look::Primary, ready, cx)
        }))
}
