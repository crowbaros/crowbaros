// SPDX-License-Identifier: MIT
use super::widgets::{WidgetCtx, input_field, message, subtle_button};
use super::*;
use crate::state::AddStep;
use crowbar_ui::PathChoice;
use gpui::{Div, Stateful};
use std::path::PathBuf;

const NOT_OPENED: &str = "Could not use the chooser. Enter the path here or try Browse again.";
const STILL_OPEN: &str = "A chooser is already open. Finish or close it, then try again.";
const NOT_TEXT: &str = "This path has characters Lever cannot use. Rename it or choose another.";
const TOO_LONG: &str = "This path is too long for this field. Choose a shorter one.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PathField {
    LimitFolder,
    ImageFolder,
    Program,
    ConfigFolder,
    NewProgram,
    NewConfigFolder,
}

#[derive(PartialEq, Eq)]
enum Form {
    Limits,
    Images,
    Harness(String),
    NewHarness,
}

struct Asked {
    request: u64,
    field: PathField,
    form: Form,
}

struct Problem {
    field: PathField,
    form: Form,
    text: String,
    message: &'static str,
}

#[derive(Default)]
pub(super) struct Browse {
    requests: u64,
    asked: Option<Asked>,
    problem: Option<Problem>,
}

impl PathField {
    fn id(self) -> &'static str {
        match self {
            Self::LimitFolder => "browse-limit-folder",
            Self::ImageFolder => "browse-image-folder",
            Self::Program => "browse-program",
            Self::ConfigFolder => "browse-config-folder",
            Self::NewProgram => "browse-new-program",
            Self::NewConfigFolder => "browse-new-config-folder",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::LimitFolder | Self::ImageFolder => "Browse for a folder",
            Self::Program | Self::NewProgram => "Browse for the program",
            Self::ConfigFolder | Self::NewConfigFolder => "Browse for a config folder",
        }
    }

    fn choice(self) -> (PathChoice, &'static str) {
        match self {
            Self::Program | Self::NewProgram => (PathChoice::File, "Use program"),
            _ => (PathChoice::Folder, "Use folder"),
        }
    }

    fn input(self, view: &LeverSettingsView) -> &Entity<TextInput> {
        match self {
            Self::LimitFolder => &view.project_folder_input,
            Self::ImageFolder => &view.image_folder_input,
            Self::Program => &view.program_input,
            Self::ConfigFolder => &view.config_dir_input,
            Self::NewProgram => &view.wiz_program_input,
            Self::NewConfigFolder => &view.wiz_config_dir_input,
        }
    }

    fn form(self, view: &LeverSettingsView) -> Option<Form> {
        let state = &view.state;
        match self {
            Self::LimitFolder => (state.page == PageId::Threads && view.project_limits_open).then_some(Form::Limits),
            Self::ImageFolder => view
                .project_images
                .as_ref()
                .is_some_and(|editor| editor.folder.is_empty())
                .then_some(Form::Images),
            Self::Program | Self::ConfigFolder => (state.page == PageId::Harnesses
                && state.add_wizard.is_none()
                && view.detail == harnesses::Detail::Setup)
                .then(|| state.draft.as_ref().and(state.selected_id.clone()))
                .flatten()
                .map(Form::Harness),
            Self::NewProgram | Self::NewConfigFolder => state
                .add_wizard
                .as_ref()
                .filter(|wizard| state.page == PageId::Harnesses && wizard.step == AddStep::Settings)
                .map(|_| Form::NewHarness),
        }
    }
}

pub(super) fn path_field(
    view: &LeverSettingsView,
    field: PathField,
    enabled: bool,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let focus = view.focus_for(field.id(), cx);
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(input_field(field.input(view).clone()).flex_1().min_w_0())
        .child(
            subtle_button(
                field.id(),
                "Browse…",
                false,
                false,
                enabled,
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                view.action_cb(cx, move |this, window, cx| ask(this, field, window, cx)),
            )
            .aria_label(field.name()),
        )
}

pub(super) fn path_problem(
    view: &LeverSettingsView,
    field: PathField,
    palette: UiPalette,
    cx: &Context<LeverSettingsView>,
) -> Option<Stateful<Div>> {
    let problem = view.browse.problem.as_ref()?;
    (problem.field == field && field.input(view).read(cx).text() == problem.text)
        .then(|| message("browse-problem", problem.message.into(), palette.warning, palette))
}

fn fill(input: &Entity<TextInput>, path: PathBuf, cx: &mut Context<LeverSettingsView>) -> Result<(), &'static str> {
    let path = path
        .into_os_string()
        .into_string()
        .ok()
        .filter(|path| !path.chars().any(char::is_control))
        .ok_or(NOT_TEXT)?;
    input.update(cx, |input, cx| {
        let before = input.text().to_owned();
        input.set_text(path.clone(), cx);
        if input.text() == path {
            return Ok(());
        }
        input.set_text(before, cx);
        Err(TOO_LONG)
    })
}

fn ask(view: &mut LeverSettingsView, field: PathField, window: &mut Window, cx: &mut Context<LeverSettingsView>) {
    leave(view);
    let Some(form) = field.form(view) else { return };
    cx.notify();
    if view.browse.asked.is_some() {
        view.browse.problem = Some(Problem {
            field,
            form,
            text: field.input(view).read(cx).text().to_owned(),
            message: STILL_OPEN,
        });
        return;
    }
    view.browse.requests += 1;
    let request = view.browse.requests;
    view.browse.problem = None;
    view.browse.asked = Some(Asked { request, field, form });
    let (choice, label) = field.choice();
    let answer = crowbar_ui::choose_path(choice, label, cx);
    cx.spawn_in(window, async move |this, cx| {
        let answer = answer.await;
        let _ = this.update_in(cx, |view, window, cx| answered(view, request, answer, window, cx));
    })
    .detach();
}

fn answered(
    view: &mut LeverSettingsView,
    request: u64,
    answer: Result<Option<PathBuf>, &'static str>,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) {
    leave(view);
    let Some(Asked { field, form, .. }) = view.browse.asked.take_if(|asked| asked.request == request) else {
        return;
    };
    let input = field.input(view).clone();
    let filled = match answer {
        Ok(Some(path)) => fill(&input, path, cx),
        Ok(None) => Ok(()),
        Err(_) => Err(NOT_OPENED),
    };
    view.browse.problem = filled.err().map(|message| Problem {
        field,
        form,
        text: input.read(cx).text().to_owned(),
        message,
    });
    if view.state.confirm.is_none() {
        window.focus(&input.focus_handle(cx), cx);
    }
    cx.notify();
}

pub(super) fn leave(view: &mut LeverSettingsView) {
    if view
        .browse
        .asked
        .as_ref()
        .is_some_and(|asked| asked.field.form(view).as_ref() != Some(&asked.form))
    {
        view.browse.asked = None;
    }
    if view
        .browse
        .problem
        .as_ref()
        .is_some_and(|problem| problem.field.form(view).as_ref() != Some(&problem.form))
    {
        view.browse.problem = None;
    }
}
