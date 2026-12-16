// SPDX-License-Identifier: MIT

mod view;
use crowbar_actions::appearance::{AppearancePaths, drafts::DraftSummary};
pub(super) use view::panel;

use super::{Action, ControlSpec, Draft, Studio, StudioControl as Control, toggled};
use crowbar_actions::appearance::export::{ExportReport, ExportSource, ThemeExportArgs};
use crowbar_ui::{FocusPool, scroll};
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, InputState};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Command {
    Open,
    Back,
    Credit,
    Zero,
    Artwork,
    Choose,
    Write,
}

struct Review {
    args: ThemeExportArgs,
    report: ExportReport,
}

enum Failure {
    Credit(&'static str),
    Export(String),
}

fn credit_error(author: &str) -> Option<Failure> {
    if author.trim().is_empty() {
        Some(Failure::Credit("Enter a public credit."))
    } else if !crowbar_theme::validation::public_label(author.trim()) {
        Some(Failure::Credit("Use a name without paths or addresses."))
    } else {
        None
    }
}

pub(super) struct Workspace {
    author: Entity<InputState>,
    _credit: Subscription,
    zero: bool,
    generated: usize,
    include: bool,
    review: Option<Box<Review>>,
    error: Option<Failure>,
    scroll: ScrollHandle,
}

impl Workspace {
    fn license(&self) -> &'static str {
        if self.zero { "CC0-1.0" } else { "CC-BY-4.0" }
    }

    pub(super) fn tab(
        &self,
        backwards: bool,
        controls: &mut FocusPool<Control>,
        w: &mut Window,
        cx: &mut Context<Studio>,
    ) {
        let mut handles = vec![controls.handle(Control::Export(Command::Back), cx)];
        if let Some(review) = &self.review {
            if !review.report.written {
                handles.push(controls.handle(Control::Export(Command::Write), cx));
            }
        } else {
            handles.push(self.author.read(cx).focus_handle(cx));
            for command in [Command::Credit, Command::Zero, Command::Artwork, Command::Choose] {
                if command != Command::Artwork || self.generated > 0 {
                    handles.push(controls.handle(Control::Export(command), cx));
                }
            }
        }
        let n = handles.len();
        let index = handles.iter().position(|h| h.is_focused(w)).unwrap_or(0);
        handles[(index + if backwards { n - 1 } else { 1 }) % n].focus(w, cx);
    }

    pub(super) fn scroll(&self, event: &KeyDownEvent, w: &Window, cx: &App) -> bool {
        if self.review.is_none() && self.author.read(cx).focus_handle(cx).is_focused(w) {
            scroll::page(&self.scroll, event)
        } else {
            scroll::read(&self.scroll, event)
        }
    }
}

pub(super) enum Outcome {
    Stay,
    Working,
    Close { written: bool },
}

impl Workspace {
    pub(super) fn new(draft: &Draft, w: &mut Window, cx: &mut Context<Studio>) -> Self {
        let generated = draft
            .pictures()
            .iter()
            .filter(|art| art.authored_recipe().is_some())
            .count();
        let author = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("Public credit")
                .validate(|s, _| s.chars().count() <= 128)
        });
        let credit = cx.subscribe_in(&author, w, |s, field, event, _, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(page) = &mut s.export
                && matches!(page.error, Some(Failure::Credit(_)))
            {
                page.error = credit_error(&field.read(cx).value());
                cx.notify();
            }
        });
        author.read(cx).focus_handle(cx).focus(w, cx);
        Self {
            author,
            _credit: credit,
            zero: false,
            generated,
            include: false,
            review: None,
            error: None,
            scroll: ScrollHandle::new(),
        }
    }

    pub(super) fn command(
        &mut self,
        command: Command,
        paths: &AppearancePaths,
        saved: &DraftSummary,
        w: &mut Window,
        cx: &mut Context<Studio>,
    ) -> Outcome {
        match command {
            Command::Back if self.review.as_ref().is_some_and(|r| !r.report.written) => {
                self.review = None;
                self.scroll = ScrollHandle::new();
                self.author.read(cx).focus_handle(cx).focus(w, cx);
            }
            Command::Back => {
                return Outcome::Close {
                    written: self.review.is_some(),
                };
            }
            Command::Write => {
                if let Some(review) = &self.review
                    && !review.report.written
                {
                    let mut args = review.args.clone();
                    args.confirm = Some(review.report.review.clone());
                    return Self::run(args, paths.clone(), saved.clone(), w, cx);
                }
            }
            _ if self.review.is_some() => (),
            Command::Credit | Command::Zero => self.zero = command == Command::Zero,
            Command::Artwork if self.generated > 0 => self.include = !self.include,
            Command::Choose => {
                let author = self.author.read(cx).value().trim().to_owned();
                if let Some(error) = credit_error(&author) {
                    self.error = Some(error);
                    self.author.read(cx).focus_handle(cx).focus(w, cx);
                    return Outcome::Stay;
                }
                self.error = None;
                let source = ExportSource::Draft {
                    draft: saved.info.id.clone(),
                    expected_revision: saved.info.revision,
                    author,
                    license: self.license().into(),
                    include_generated: self.include,
                };
                let args = ThemeExportArgs {
                    source,
                    destination: PathBuf::new(),
                    confirm: None,
                };
                return Self::run(args, paths.clone(), saved.clone(), w, cx);
            }
            _ => (),
        }
        Outcome::Stay
    }

    fn run(
        mut args: ThemeExportArgs,
        paths: AppearancePaths,
        saved: DraftSummary,
        w: &mut Window,
        cx: &mut Context<Studio>,
    ) -> Outcome {
        let picker = args.confirm.is_none().then(|| {
            let home = std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"));
            let name = crowbar_theme::slugify(&saved.info.name);
            cx.prompt_for_new_path(&home, Some(&name))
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
                        crowbar_actions::appearance::export::export_saved(&paths, &args, &saved)
                            .map(|report| Some(Box::new(Review { args, report })))
                            .map_err(|error| error.message)
                    })
                    .await
            }
            .await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.busy = false;
                s.browsing = false;
                let Some(page) = &mut s.export else { return };
                let focus = match result {
                    Ok(None) => Command::Choose,
                    Ok(Some(review)) => {
                        page.scroll = ScrollHandle::new();
                        page.review = Some(review);
                        Command::Back
                    }
                    Err(reason) => {
                        page.scroll = ScrollHandle::new();
                        page.review = None;
                        page.error = Some(Failure::Export(reason));
                        Command::Back
                    }
                };
                s.controls.handle(Control::Export(focus), cx).focus(w, cx);
                cx.notify();
            });
        })
        .detach();
        Outcome::Working
    }
}
