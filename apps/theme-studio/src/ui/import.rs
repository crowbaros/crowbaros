// SPDX-License-Identifier: MIT

use super::{
    Action, Key, Page, Studio,
    controls::{Choice, Control, Look, heading, quiet, status, tabs},
    session::Session,
    work::Job,
};
use crowbar_actions::{
    ActionError,
    appearance::library::{self, Imported},
};
use crowbar_ui::{component_input, scroll};
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, InputState};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Source {
    #[default]
    File,
    Github,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Command {
    Source(Source),
    File,
    Fetch,
    Cancel,
}

pub(super) struct Workspace {
    source: Source,
    pub(super) repository: Entity<InputState>,
    _subscription: Subscription,
    pending: Option<Arc<AtomicBool>>,
}

impl Drop for Workspace {
    fn drop(&mut self) {
        if let Some(cancelled) = &self.pending {
            cancelled.store(true, Ordering::Release);
        }
    }
}

pub(super) fn open(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) {
    let repository = cx.new(|cx| {
        InputState::new(w, cx)
            .placeholder("https://github.com/owner/repository")
            .validate(|text, _| text.len() <= 320)
    });
    let subscription = cx.subscribe_in(&repository, w, |s, _, event, w, cx| match event {
        InputEvent::PressEnter { .. } => s.execute(Action::ImportStep(Command::Fetch), w, cx),
        InputEvent::Change => {
            s.quiet();
            cx.notify();
        }
        _ => (),
    });
    s.enter_page(Page::Import(Workspace {
        source: Source::default(),
        repository,
        _subscription: subscription,
        pending: None,
    }));
    s.focus_on(Key::ImportFile, w, cx);
}

pub(super) fn command(s: &mut Studio, command: Command, w: &mut Window, cx: &mut Context<Studio>) {
    let Some(Page::Import(page)) = &mut s.page else { return };
    match command {
        Command::Cancel => s.leave_page(w, cx),
        _ if page.pending.is_some() => (),
        Command::Source(source) => {
            page.source = source;
            s.quiet();
        }
        Command::File => {
            s.quiet();
            s.pick("Import", Key::ImportFile, Job::Import, w, cx);
        }
        Command::Fetch => fetch(s, library::import_omarchy, w, cx),
    }
}

pub(super) fn fetch(
    s: &mut Studio,
    read: impl FnOnce(&str, &dyn Fn() -> bool) -> Result<Imported, ActionError> + Send + 'static,
    w: &mut Window,
    cx: &mut Context<Studio>,
) {
    s.quiet();
    let Some(Page::Import(page)) = &mut s.page else { return };
    let repository = page.repository.read(cx).value().trim().to_owned();
    let cancelled = Arc::new(AtomicBool::new(false));
    page.pending = Some(cancelled.clone());
    let task = cx.background_executor().spawn(async move {
        let result = read(&repository, &|| cancelled.load(Ordering::Acquire)).and_then(Session::imported);
        (cancelled, result)
    });
    s.focus_on(Key::Back, w, cx);
    cx.spawn_in(w, async move |this, cx| {
        let (cancelled, result) = task.await;
        let _ = this.update_in(cx, |s, w, cx| {
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            match result {
                Ok(session) => s.enter_new(session, w, cx),
                Err(error) => {
                    if let Some(Page::Import(page)) = &mut s.page {
                        page.pending = None;
                        page.repository.read(cx).focus_handle(cx).focus(w, cx);
                    }
                    s.fail(error.message);
                }
            }
            cx.notify();
        });
    })
    .detach();
}

pub(super) fn sources(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Option<Stateful<Div>> {
    let p = s.palette;
    let Some(Page::Import(page)) = &s.page else {
        return None;
    };
    if page.pending.is_some() {
        return None;
    }
    let source = page.source;
    let choices = [
        (Source::File, "File", "From a file"),
        (Source::Github, "GitHub", "From GitHub"),
    ]
    .map(|(choice, label, name)| Choice {
        key: Key::ImportStep(Command::Source(choice)),
        label,
        name,
        selected: source == choice,
        help: None,
        action: Action::ImportStep(Command::Source(choice)),
    })
    .into();
    Some(tabs("Import from", choices, &mut s.controls, p, w, cx))
}

pub(super) fn body(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let narrow = s.layout.compact();
    let Some(Page::Import(page)) = &s.page else {
        return div();
    };
    let column = div().flex().flex_col().gap(px(20.));
    if page.pending.is_some() {
        return column.child(status("import-status", p, "Reading colors and wallpapers from GitHub…"));
    }
    let source = page.source;
    let repository = page.repository.clone();
    match source {
        Source::File => {
            let known = [
                ("CrowbarOS", "the theme.json of a theme folder"),
                ("Omarchy", "colors.toml, with the pictures beside it"),
                ("Ghostty", "a theme or a .conf file"),
                ("Base16 and Base24", "a .yaml scheme"),
            ];
            let choose = Control::text(Key::ImportFile, "Choose file…", Action::ImportStep(Command::File))
                .look(Look::Primary)
                .follow();
            column
                .child(div().flex().flex_col().gap(px(6.)).children(known.map(|(name, file)| {
                    div()
                        .flex()
                        .gap(px(12.))
                        .when(narrow, |d| d.flex_col().gap_0().pb(px(4.)))
                        .child(div().flex_none().w(p.grow(132.)).child(name))
                        .child(div().flex_1().min_w_0().text_color(rgb(p.muted)).child(file))
                })))
                .child(div().flex().child(choose.draw(&mut s.controls, p, w, cx)))
                .child(quiet(
                    p,
                    "It opens as a new theme. Nothing is saved until you choose Save.",
                ))
        }
        Source::Github => {
            let focused = repository.read(cx).focus_handle(cx).is_focused(w);
            let empty = repository.read(cx).value().trim().is_empty();
            let fetch = Control::text(
                Key::ImportStep(Command::Fetch),
                "Import",
                Action::ImportStep(Command::Fetch),
            )
            .look(Look::Primary)
            .enabled(!empty)
            .follow();
            let field = component_input(&repository, w, cx).aria_label("Repository address");
            column
                .child(heading(p, "Open an Omarchy theme from GitHub"))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(scroll::target(div().flex_1().min_w_0().child(field), focused))
                        .child(fetch.draw(&mut s.controls, p, w, cx)),
                )
                .child(quiet(
                    p,
                    "Paste the address of a public repository. Add /tree/ and a name for a branch, tag or commit. GitHub sees the request. Nothing is saved until you choose Save.",
                ))
        }
    }
}
