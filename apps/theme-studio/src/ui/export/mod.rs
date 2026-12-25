// SPDX-License-Identifier: MIT

use super::{
    Action, Key, Page, Studio, WorkingTheme,
    controls::{Choice, Control, Look, RADIUS, heading, quiet, segments, status, text_field},
};
use crowbar_actions::appearance::{
    export::{ExportReport, ExportSource, ThemeExportArgs, credit_error, name_error},
    library::lacks_license,
};
use crowbar_ui::{Icon, scroll};
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, InputState};
use std::path::PathBuf;

const UNLICENSED: &str = "These colors came without a license. Ask their author before you share them.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Command {
    Open,
    Back,
    Credit,
    Zero,
    Choose,
    Write,
}

struct Review {
    args: ThemeExportArgs,
    report: ExportReport,
}

pub(super) struct Workspace {
    pub(super) author: Entity<InputState>,
    _credit: Subscription,
    zero: bool,
    review: Option<Box<Review>>,
    credit: Option<&'static str>,
}

impl Workspace {
    const fn license(&self) -> &'static str {
        if self.zero { "CC0-1.0" } else { "CC-BY-4.0" }
    }
}

pub(super) fn open(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) {
    let Some(theme) = s.theme() else { return };
    if s.dirty() || theme.id().is_none() {
        s.fail("Save the theme before exporting it.");
        return;
    }
    if s.superseded() {
        s.focus_on(Key::EditCopy, w, cx);
        return;
    }
    if let Some(problem) = name_error(&theme.name) {
        s.fail(problem);
        s.select_name(w, cx);
        return;
    }
    let author = cx.new(|cx| {
        InputState::new(w, cx)
            .placeholder("Your public name")
            .validate(|text, _| text.chars().count() <= 128)
    });
    let credit = cx.subscribe_in(&author, w, |s, field, event, w, cx| match event {
        InputEvent::Change => {
            if let Some(Page::Export(page)) = &mut s.page
                && page.credit.is_some()
            {
                page.credit = credit_error(field.read(cx).value().trim());
                cx.notify();
            }
        }
        InputEvent::PressEnter { .. } => s.execute(Action::Export(Command::Choose), w, cx),
        _ => (),
    });
    author.read(cx).focus_handle(cx).focus(w, cx);
    s.enter_page(Page::Export(Workspace {
        author,
        _credit: credit,
        zero: false,
        review: None,
        credit: None,
    }));
}

pub(super) fn command(s: &mut Studio, command: Command, w: &mut Window, cx: &mut Context<Studio>) {
    let theme = s.theme().cloned();
    let Some(Page::Export(page)) = &mut s.page else { return };
    match command {
        Command::Back if page.review.as_ref().is_some_and(|review| !review.report.written) => {
            page.review = None;
            page.author.read(cx).focus_handle(cx).focus(w, cx);
            s.page_scroll = ScrollHandle::new();
        }
        Command::Back => s.leave_page(w, cx),
        Command::Write => {
            if let Some(review) = page.review.as_ref().filter(|review| !review.report.written)
                && let Some(theme) = theme
            {
                let mut args = review.args.clone();
                args.confirm = Some(review.report.review.clone());
                run(s, args, &theme, w, cx);
            }
        }
        _ if page.review.is_some() => (),
        Command::Credit | Command::Zero => page.zero = command == Command::Zero,
        Command::Choose => {
            let author = page.author.read(cx).value().trim().to_owned();
            page.credit = credit_error(&author);
            if page.credit.is_some() {
                page.author.read(cx).focus_handle(cx).focus(w, cx);
                return;
            }
            let Some(theme) = theme else { return };
            let Some((id, version)) = theme.id().zip(theme.version()) else {
                return;
            };
            let args = ThemeExportArgs {
                source: ExportSource::Theme {
                    theme: id.to_owned(),
                    expected_version: version,
                    author,
                    license: page.license().into(),
                },
                destination: PathBuf::new(),
                confirm: None,
            };
            run(s, args, &theme, w, cx);
        }
        Command::Open => (),
    }
}

fn run(s: &mut Studio, mut args: ThemeExportArgs, theme: &WorkingTheme, w: &mut Window, cx: &mut Context<Studio>) {
    s.quiet();
    s.busy = true;
    let paths = s.paths.clone();
    let picker = args.confirm.is_none().then(|| {
        let home = std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        cx.prompt_for_new_path(&home, Some(&crowbar_theme::slugify(&theme.name)))
    });
    cx.spawn_in(w, async move |this, cx| {
        let result = async {
            if let Some(picker) = picker {
                args.destination = match picker.await {
                    Ok(Ok(Some(path))) => path,
                    Ok(Ok(None)) => return Ok(None),
                    _ => return Err("Could not choose a folder. Try again.".to_owned()),
                };
            }
            cx.background_executor()
                .spawn(async move {
                    crowbar_actions::appearance::export::export(&paths, &args)
                        .map(|report| Some(Box::new(Review { args, report })))
                        .map_err(|error| error.message)
                })
                .await
        }
        .await;
        let _ = this.update_in(cx, |s, w, cx| {
            s.rest(w, cx);
            s.page_scroll = ScrollHandle::new();
            let Some(Page::Export(page)) = &mut s.page else { return };
            let focus = match result {
                Ok(None) => Command::Choose,
                Ok(Some(review)) if review.report.written => {
                    page.review = Some(review);
                    Command::Back
                }
                Ok(Some(review)) => {
                    page.review = Some(review);
                    Command::Write
                }
                Err(reason) => {
                    page.review = None;
                    s.fail(reason);
                    Command::Choose
                }
            };
            let key = if focus == Command::Back {
                Key::Back
            } else {
                Key::Export(focus)
            };
            s.focus_on(key, w, cx);
            cx.notify();
        });
    })
    .detach();
}

fn options(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let Some(Page::Export(page)) = &s.page else {
        return div();
    };
    let (zero, problem, author) = (page.zero, page.credit, page.author.clone());
    let focused = author.read(cx).focus_handle(cx).is_focused(w);
    let title = s.theme().map_or_else(String::new, |theme| theme.name.clone());
    let pictures = s.theme().is_some_and(|theme| !theme.pictures().is_empty());
    let unlicensed = s.theme().and_then(WorkingTheme::credits);
    let unlicensed = unlicensed.is_some_and(|credits| lacks_license(&credits));
    let credit = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child("Credit")
        .child(text_field(&author, p, w, cx).aria_label("Credit"))
        .children(problem.map(|text| status("credit-problem", p, text).text_color(rgb(p.danger))));
    let choices = [
        (
            Command::Credit,
            "CC BY 4.0",
            "Others may share and change it when they name you.",
        ),
        (Command::Zero, "CC0 1.0", "Anyone may use it without naming you."),
    ];
    let explained = choices[usize::from(zero)].2;
    let terms = segments(
        "License",
        choices
            .map(|(command, label, _)| Choice {
                key: Key::Export(command),
                label,
                name: label,
                selected: zero == (command == Command::Zero),
                help: None,
                action: Action::Export(command),
            })
            .into(),
        &mut s.controls,
        p,
        w,
        cx,
    )
    .max_w(p.grow(280.));
    let choose = Control::text(
        Key::Export(Command::Choose),
        "Choose folder…",
        Action::Export(Command::Choose),
    )
    .look(Look::Primary)
    .follow();
    div()
        .flex()
        .flex_col()
        .gap(px(20.))
        .child(heading(p, format!("Export “{title}”")).text_size(p.interface.px(16.)))
        .when(unlicensed, |d| {
            d.child(
                status("no-license", p, UNLICENSED)
                    .text_size(p.interface.px(12.))
                    .text_color(rgb(p.muted)),
            )
        })
        .child(scroll::target(credit, focused))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child("License")
                .child(terms)
                .child(quiet(p, explained)),
        )
        .child(quiet(
            p,
            if pictures {
                "Your wallpapers stay private. You can check what goes into the new folder before it is written."
            } else {
                "You can check what goes into the new folder before it is written."
            },
        ))
        .child(div().flex().child(choose.draw(&mut s.controls, p, w, cx)))
}

fn review(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let Some(Page::Export(page)) = &s.page else {
        return div();
    };
    let Some(review) = &page.review else { return div() };
    let report = &review.report;
    let written = report.written;
    let unlicensed = report.attribution.credits.as_deref().is_some_and(lacks_license);
    let title = format!("{} “{}”", if written { "Exported" } else { "Export" }, report.name);
    let mut facts = vec![
        ("Folder", review.args.destination.display().to_string()),
        ("Credit", report.attribution.author.clone().unwrap_or_default()),
        ("License", page.license().replace('-', " ")),
        ("Wallpaper", "None. The theme shows its canvas color.".to_owned()),
    ];
    if let Some(source) = &report.attribution.credits {
        facts.insert(2, ("Palette", source.clone()));
    }
    if !report.notices.is_empty() {
        facts.push(("Notices", report.notices.join(", ")));
    }
    let private: Vec<_> = report
        .excluded
        .iter()
        .map(|item| format!("{} · {}", item.item.replace('-', " "), item.reason))
        .collect();
    let write = Control::text(Key::Export(Command::Write), "Export", Action::Export(Command::Write))
        .look(Look::Primary)
        .follow();
    div()
        .flex()
        .flex_col()
        .gap(px(20.))
        .child(
            status("export-summary", p, title)
                .text_size(p.interface.px(16.))
                .font_weight(p.interface.emphasis()),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(16.))
                .rounded(px(RADIUS + 2.))
                .bg(rgb(p.surface))
                .children(facts.into_iter().map(|(label, text)| {
                    div()
                        .flex()
                        .gap(px(12.))
                        .child(quiet(p, label).flex_none().w(p.grow(72.)))
                        .child(status(label, p, text).flex_1())
                })),
        )
        .when(!private.is_empty(), |d| {
            d.child(
                div()
                    .id("export-private")
                    .role(Role::Status)
                    .aria_label(format!("Stays private · {}", private.join(", ")))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child("Stays private")
                    .children(private.into_iter().map(|text| quiet(p, text))),
            )
        })
        .when(written, |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(p.icon(Icon::Check, p.success, 16.).flex_none())
                    .child("The folder is ready to share."),
            )
        })
        .when(!written, |d| {
            d.child(quiet(
                p,
                if unlicensed {
                    UNLICENSED
                } else {
                    "Export only work you have permission to share."
                },
            ))
            .child(div().flex().child(write.draw(&mut s.controls, p, w, cx)))
        })
}

pub(super) fn body(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Div {
    match &s.page {
        Some(Page::Export(page)) if page.review.is_some() => review(s, w, cx),
        _ => options(s, w, cx),
    }
}
