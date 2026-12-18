// SPDX-License-Identifier: MIT

use super::{
    AppearanceState, Settings,
    editor::{self, Editor},
    status,
};
use crate::pages::choices::{Choices, Field, Rows};
use crowbar_theme::applications::{AppChoice, AppDesign, Application};
use gpui::{Context, Div, Role, Window, div, prelude::*, px, rgb};

pub(super) struct Controls {
    programs: [Program; 3],
    options: Options,
}

struct Program {
    app: Application,
    mode: Field,
    theme: Field,
}

#[derive(Default, PartialEq)]
struct Options {
    modes: Vec<AppChoice>,
    themes: Vec<(String, AppChoice)>,
    current: [AppChoice; 3],
}

impl Controls {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            programs: Application::ALL.map(|app| Program {
                app,
                mode: Field::new(app.label(), cx),
                theme: Field::new(
                    match app {
                        Application::Editor => "Editor theme",
                        Application::Foot => "Foot theme",
                        Application::Ghostty => "Ghostty theme",
                    },
                    cx,
                )
                .caption("Theme"),
            }),
            options: Options::default(),
        }
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut Context<Settings>) {
        self.programs[0].mode.focus(window, cx);
    }

    pub(super) fn focused(&self, window: &Window) -> bool {
        self.programs
            .iter()
            .any(|p| p.mode.is_focused(window) || p.theme.is_focused(window))
    }

    pub(super) fn prepare(
        &mut self,
        state: &AppearanceState,
        choices: &mut Choices,
        w: &mut Window,
        cx: &mut Context<Settings>,
    ) {
        let options = Options {
            modes: [AppChoice::FollowDesktop, AppChoice::AlwaysDark, AppChoice::AlwaysLight]
                .into_iter()
                .filter(|choice| state.app_design(choice) != AppDesign::Unavailable)
                .collect(),
            themes: state
                .app_catalog()
                .map(|theme| (state.design_name(theme), AppChoice::specific(theme)))
                .collect(),
            current: Application::ALL.map(|app| state.personalization().map_or_default(|prefs| prefs.app(app).clone())),
        };
        if options != self.options {
            choices.close(w, cx);
            self.options = options;
        }
        for (program, choice) in self.programs.iter().zip(&self.options.current) {
            if program.theme.is_focused(w) && !matches!(choice, AppChoice::Specific { .. }) {
                program.mode.focus(w, cx);
            }
        }
    }

    pub(super) fn render(&self, editor: &Editor<'_, '_>) -> Div {
        let p = editor.tools.palette;
        let mut panel = div()
            .id("application-details")
            .role(Role::Group)
            .aria_label("Application colors")
            .track_focus(editor.reader)
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .when(super::content_width(editor.tools.window) < 568., Styled::p_2)
            .bg(rgb(p.surface))
            .rounded(px(10.))
            .child(editor.heading("Applications"))
            .child(status(
                p,
                "apps-priority",
                "Choose colors for each app. Locks, Studio Mode and accessibility still apply.",
                p.muted,
            ));
        for tone in [AppChoice::AlwaysDark, AppChoice::AlwaysLight] {
            if editor.state.latest_revision().is_some() && !self.options.modes.contains(&tone) {
                panel = panel.child(status(
                    p,
                    gpui::SharedString::from(tone.to_string()),
                    format!("{tone} is unavailable for this theme. Choose a specific theme instead."),
                    p.text,
                ));
            }
        }
        div().flex().flex_col().child(
            panel.children(
                self.programs
                    .iter()
                    .zip(&self.options.current)
                    .map(|(program, choice)| program.render(editor, choice, &self.options)),
            ),
        )
    }
}

impl Program {
    fn row(
        &self,
        rows: &Rows<'_>,
        field: &Field,
        current: &AppChoice,
        options: Vec<(String, AppChoice)>,
        selected: bool,
    ) -> Div {
        let app = self.app;
        let value = options
            .iter()
            .find(|(_, choice)| choice == current)
            .map_or_else(|| current.to_string(), |(name, _)| name.clone());
        let labels = options
            .iter()
            .map(|(name, choice)| (name.clone(), selected && choice == current))
            .collect::<Vec<_>>();
        rows.row(field, value, labels, move |this, index, cx| {
            editor::edit(this, cx, |state| {
                let choice = options[index].1.clone();
                let selected = match state.app_design(&choice) {
                    AppDesign::Selected(theme) => Some(theme.clone()),
                    _ => None,
                };
                state.change_personalization(|prefs| prefs.select_app(app, choice, selected.as_ref()));
            });
        })
    }

    fn render(&self, editor: &Editor<'_, '_>, current: &AppChoice, options: &Options) -> Div {
        let state = editor.state;
        let p = editor.tools.palette;
        let mut modes = options
            .modes
            .iter()
            .map(|choice| (choice.to_string(), choice.clone()))
            .collect::<Vec<_>>();
        let specific = matches!(current, AppChoice::Specific { .. });
        if let Some((_, first)) = options.themes.first() {
            let selected = if specific {
                current.clone()
            } else {
                state
                    .chosen_design()
                    .map(AppChoice::specific)
                    .filter(|choice| options.themes.iter().any(|(_, candidate)| candidate == choice))
                    .unwrap_or_else(|| first.clone())
            };
            modes.push(("Specific theme".into(), selected));
        }
        if self.app != Application::Editor {
            modes.push((AppChoice::LeaveUnchanged.to_string(), AppChoice::LeaveUnchanged));
        }
        let changed = state.app_edition_changed(self.app);
        let row = div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap_1()
            .border_t_1()
            .border_color(rgb(p.line))
            .pt_1()
            .child(self.row(&editor.rows, &self.mode, current, modes, specific || !changed))
            .when(specific, |d| {
                d.child(self.row(&editor.rows, &self.theme, current, options.themes.clone(), !changed))
            });
        let Some(revision) = state.latest_revision() else {
            return row;
        };
        let design = state.app_design(current);
        if design == AppDesign::Unchanged {
            return row.child(status(
                p,
                self.app.label(),
                "CrowbarOS will leave this app’s files alone and skip reloads.",
                p.muted,
            ));
        }
        let palette = state.app_palette(self.app);
        let theme = palette.as_ref().or_else(|| state.chosen_design());
        let name = theme.map_or_else(|| state.saved_name(), |theme| theme.name.clone());
        let edited = state
            .selection
            .personalization
            .as_ref()
            .is_some_and(|draft| draft.edited_apps().any(|app| app == self.app));
        let message = if changed && palette.is_some() {
            if edited {
                let next = if design == AppDesign::Unavailable {
                    "Choose another appearance before saving.".to_owned()
                } else {
                    let label = if specific { name.clone() } else { current.to_string() };
                    format!("Select {label} again to review the current colors before saving.")
                };
                format!("Using reviewed {name} colors. {next}")
            } else {
                format!("Using saved {name} colors. That edition is unavailable.")
            }
        } else if changed && matches!(design, AppDesign::Selected(_)) {
            format!("Using the desktop ({name}). Select {current} again to use the new variant.")
        } else if design == AppDesign::Unavailable && edited {
            format!("{current} is unavailable. Choose another appearance before saving.")
        } else if design == AppDesign::Unavailable {
            format!("{current} is unavailable. Using the desktop ({name}).")
        } else {
            format!("Palette · {name}.")
        };
        let support = revision.app_support(self.app);
        row.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .when_some(state.display_colors(theme), |d, display| {
                    d.child(
                        div()
                            .flex_none()
                            .rounded(px(5.))
                            .px_2()
                            .py_1()
                            .bg(rgb(display.colors.canvas))
                            .text_color(rgb(display.colors.text))
                            .text_size(p.interface.px(15.))
                            .child("Aa"),
                    )
                })
                .child(status(
                    p,
                    self.app.label(),
                    format!("{message} {}", support.description()),
                    p.muted,
                )),
        )
    }
}
