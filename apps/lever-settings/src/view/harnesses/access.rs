use super::Detail;
use crate::state::{ModelQuery, PageId};
use crate::view::widgets::{
    WidgetCtx, dropdown_box, dropdown_wrap, ghost_action, message, select_option, select_trigger, subtle_button,
};
use crate::view::{Dropdown, LeverSettingsView};
use crowbar_protocol::lever::{AccessChange, AccessChoice, AccessMode, InstanceAccess, InstanceState};
use gpui::{Context, Div, Window, div, prelude::*, px};

const CHOICES: [(AccessChoice, &str); 3] = [
    (AccessChoice::Auto, "Auto"),
    (AccessChoice::AskFirst, "Ask first"),
    (AccessChoice::FullAccess, "Full access"),
];

pub(in crate::view) struct AccessEditor {
    query: ModelQuery,
    result: Option<Result<InstanceAccess, String>>,
    choice: Option<AccessChoice>,
    saved: bool,
    _task: gpui::Task<()>,
}

impl AccessEditor {
    pub(in crate::view) fn load_instance_access(view: &mut LeverSettingsView, cx: &mut Context<LeverSettingsView>) {
        let query = view.state.selected_models_fetch_target().filter(|_| {
            view.state.page == PageId::Harnesses
                && view.state.add_wizard.is_none()
                && view.detail == Detail::Setup
                && view.state.connected
                && view.state.selected_instance().is_some_and(|i| {
                    i.config.enabled
                        && i.config.kind.configured_access()
                        && !matches!(
                            i.state,
                            InstanceState::NotInstalled | InstanceState::UnsupportedVersion | InstanceState::Off
                        )
                })
        });
        if view.access.as_ref().map(|editor| &editor.query) == query.as_ref() {
            return;
        }
        if view.open_dropdown == Some(Dropdown::InstanceAccess) {
            view.open_dropdown = None;
        }
        view.access = None;
        if let Some(query) = query {
            Self::check_access(view, query, None, cx);
        }
    }

    fn check_access(
        view: &mut LeverSettingsView,
        query: ModelQuery,
        change: Option<AccessChange>,
        cx: &mut Context<LeverSettingsView>,
    ) {
        let id = query.instance.clone();
        let backend = view.backend.clone();
        let saving = change.is_some();
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { backend.instance_access(&id, change).map_err(|error| error.to_string()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(editor) = &mut this.access {
                    let refresh = saving && result.is_ok();
                    editor.result = Some(result);
                    if refresh {
                        let instance = editor.query.instance.clone();
                        this.spawn_refresh_models(instance, false, cx);
                    }
                    cx.notify();
                }
            });
        });
        view.access = Some(AccessEditor {
            query,
            result: None,
            choice: None,
            saved: saving,
            _task: task,
        });
    }

    pub(super) fn render(
        &self,
        view: &LeverSettingsView,
        window: &mut Window,
        cx: &mut Context<LeverSettingsView>,
    ) -> Div {
        let palette = view.palette;
        let mut group = div().flex_none().flex().flex_col().gap(px(4.)).mx(px(16.)).my(px(8.));
        let Some(result) = &self.result else {
            let progress = if self.saved {
                "Saving Codex access…"
            } else {
                "Checking Codex access…"
            };
            return group.child(message("access-progress", progress.into(), palette.muted, palette));
        };
        let access = match result {
            Ok(access) => access,
            Err(error) => {
                let focus = view.focus_for("retry-access", cx);
                let query = self.query.clone();
                return group
                    .items_start()
                    .child(message("access-error", error.clone(), palette.text, palette))
                    .child(ghost_action(
                        "retry-access",
                        "Check access again",
                        false,
                        true,
                        WidgetCtx::new(&focus, focus.is_focused(window), palette),
                        view.action_cb(cx, move |this, _, cx| {
                            Self::check_access(this, query.clone(), None, cx);
                            cx.notify();
                        }),
                    ));
            }
        };
        if access.mode == crowbar_protocol::lever::CHOOSE_ACCESS {
            return group.child(message(
                "access-managed",
                "Managed settings don’t allow the access in config.toml. Check access in Codex.".into(),
                palette.text,
                palette,
            ));
        }
        let preset = CHOICES.iter().find(|(choice, _)| choice.mode().id() == access.mode);
        let name = preset.map_or_else(
            || AccessMode::parse(&access.mode).map_or_else(|| "Custom".into(), AccessMode::display_name),
            |(_, label)| (*label).to_string(),
        );
        if access.conflict {
            group = group.child(message(
                "access-conflict",
                "config.toml changed. Check the new settings and choose again.".into(),
                palette.text,
                palette,
            ));
        }
        let Some(version) = &access.version else {
            let source = access.source.map_or("Codex", |source| source.in_sentence());
            return group.child(message(
                "access-locked",
                format!("Codex access · {name} from {source}. Change it there."),
                palette.text,
                palette,
            ));
        };
        let overridden = view
            .state
            .snapshot()
            .new_thread
            .access_for(&self.query.instance)
            .is_some();
        let status = if self.saved && !access.conflict {
            format!("Saved {name} in config.toml.")
        } else if access.source.is_none() {
            "Access isn’t set in config.toml.".into()
        } else if !access.complete {
            format!("Codex defaults to {name}. Folder trust can change access.")
        } else {
            format!("Codex access in config.toml · {name}")
        };
        let applies = if overridden {
            "Also affects Codex in the terminal. The mode in Threads takes priority in Lever."
        } else {
            "Applies to new threads and to Codex in the terminal. Existing threads keep their access."
        };
        group = group
            .child(message("access-current", status, palette.text, palette))
            .child(message("access-scope", applies.into(), palette.muted, palette));
        let enabled = !view.state.draft_is_dirty() && view.state.snapshot().settings_error.is_none();
        let open = enabled && view.open_dropdown == Some(Dropdown::InstanceAccess);
        let selected = self
            .choice
            .or_else(|| access.source.and(preset.map(|(choice, _)| *choice)));
        let label = CHOICES
            .iter()
            .find(|(choice, _)| Some(*choice) == selected)
            .map_or("Choose access", |(_, label)| *label);
        let key = Dropdown::InstanceAccess.trigger();
        let focus = view.focus_for(&key, cx);
        let trigger = select_trigger(
            key,
            "Codex access",
            label,
            open,
            enabled,
            WidgetCtx::new(&focus, focus.is_focused(window), palette),
            view.action_cb(cx, |this, _, cx| {
                this.toggle_dropdown(Dropdown::InstanceAccess);
                cx.notify();
            }),
        );
        let menu = open.then(|| {
            let mut menu = dropdown_box();
            for (choice, label) in CHOICES {
                let key = format!("access-option-{label}");
                let focus = view.focus_for(&key, cx);
                let changed = !access.complete || access.mode != choice.mode().id();
                menu = menu.child(select_option(
                    key,
                    label,
                    Some(choice) == selected,
                    WidgetCtx::new(&focus, focus.is_focused(window), palette),
                    view.action_cb(cx, move |this, window, cx| {
                        this.close_dropdown(window, cx);
                        if let Some(editor) = &mut this.access {
                            editor.choice = changed.then_some(choice);
                        }
                        cx.notify();
                    }),
                ));
            }
            menu
        });
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(dropdown_wrap(trigger, menu, view, window, cx));
        if let Some(choice) = self.choice {
            let query = self.query.clone();
            let change = AccessChange {
                choice,
                version: version.clone(),
            };
            let focus = view.focus_for("save-access", cx);
            row = row.child(subtle_button(
                "save-access",
                "Save access",
                false,
                false,
                enabled,
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                view.action_cb(cx, move |this, window, cx| {
                    window.focus(&this.focus_for(Dropdown::InstanceAccess.trigger(), cx), cx);
                    Self::check_access(this, query.clone(), Some(change.clone()), cx);
                    cx.notify();
                }),
            ));
            group = group.child(message(
                "access-description",
                if choice == AccessChoice::Auto {
                    access.auto_notice.as_ref().map_or_else(
                        || choice.mode().description(),
                        |notice| format!("{notice} {}", choice.mode().description()),
                    )
                } else {
                    choice.mode().description()
                },
                palette.text,
                palette,
            ));
        }
        group.child(row)
    }
}
