// SPDX-License-Identifier: MIT
//! Default Apps page: MIME handler discovery and atomic `mimeapps.list` updates.

use crate::Settings;
use crate::async_state::AsyncState;
use crate::default_apps::{self, AppCategory, CategoryState, DefaultAppsPaths};
use crate::pages::SettingsPage;
use crate::pages::choices::{Choices, Field};
use crate::pages::common::{message_card, page_header};
use crate::theme::Palette;
use crowbar_ui::{TEXT_SUPPORTING, card};
use gpui::{Context, Div, FocusHandle, Window, div, prelude::*, px, rgb};

/// Pure, GPUI-independent state machine for the Default Apps page.
pub(crate) struct DefaultAppsState {
    pub(crate) async_state: AsyncState<Vec<CategoryState>>,
}

impl DefaultAppsState {
    pub(crate) fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
        }
    }

    pub(crate) fn categories(&self) -> &[CategoryState] {
        self.async_state.value().map_or_default(Vec::as_slice)
    }

    pub(crate) fn begin_refresh(&mut self) -> bool {
        self.async_state.begin_refresh()
    }

    pub(crate) fn finish_refresh(&mut self, categories: Vec<CategoryState>) {
        self.async_state.finish_ready(categories);
    }

    pub(crate) fn begin_update(&mut self, category: AppCategory, app_name: &str) -> bool {
        self.async_state
            .begin_mutation(format!("Setting {} to {app_name}…", category.label()))
    }

    pub(crate) fn finish_update(
        &mut self,
        category: AppCategory,
        app_name: &str,
        result: Result<Vec<CategoryState>, String>,
    ) -> Result<(), String> {
        match result {
            Ok(categories) => {
                self.async_state
                    .finish_mutation_ok(categories, format!("Default {} set to {app_name}.", category.label()));
                Ok(())
            }
            Err(err) => {
                self.async_state
                    .finish_mutation_err(err.clone(), "Could not update default app.");
                Err(err)
            }
        }
    }

    pub(crate) fn compact_notice(&self) -> Option<&'static str> {
        if self.async_state.is_loading() {
            Some("Scanning…")
        } else if self.async_state.busy {
            Some("Saving…")
        } else if self.async_state.error().is_some() {
            None
        } else if self.async_state.status.is_empty() {
            Some("Apps loaded")
        } else {
            Some("Saved")
        }
    }

    pub(crate) fn footer_status(&self) -> String {
        if !self.async_state.status.is_empty() {
            self.async_state.status.clone()
        } else if self.async_state.is_loading() {
            "Scanning default applications…".into()
        } else {
            format!("{} default app categories", self.categories().len())
        }
    }
}

pub(crate) struct DefaultAppsPage {
    pub(crate) state: DefaultAppsState,
    paths: DefaultAppsPaths,
    fields: [Field; AppCategory::ALL.len()],
    choices: Choices,
}

impl DefaultAppsPage {
    pub(crate) fn new(paths: DefaultAppsPaths, cx: &mut Context<Settings>) -> Self {
        Self {
            state: DefaultAppsState::new(),
            paths,
            fields: AppCategory::ALL
                .map(|category| Field::new(category.label(), cx).described_by(category.description())),
            choices: Choices::default(),
        }
    }

    fn update_default_app(
        &mut self,
        category: AppCategory,
        desktop_id: String,
        app_name: String,
        cx: &mut Context<Settings>,
    ) {
        if !self.state.begin_update(category, &app_name) {
            return;
        }
        let paths = self.paths.clone();
        let id_clone = desktop_id.clone();
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            match &paths.user_mimeapps {
                Some(path) => default_apps::set_category_default_at(path, category, &id_clone)?,
                None => default_apps::set_category_default(category, &id_clone)?,
            }
            Ok::<_, String>(default_apps::load_default_apps_from(&paths))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match this.pages.default_apps.state.finish_update(category, &app_name, result) {
                    Ok(()) => log::info!("STUDIO event=default-app-saved category={category:?} desktop={desktop_id}"),
                    Err(err) => {
                        log::warn!("STUDIO event=default-app-failed category={category:?} {err}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl SettingsPage for DefaultAppsPage {
    fn on_enter(&mut self, cx: &mut Context<Settings>) {
        if self.state.async_state.is_idle() {
            self.refresh(cx);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool {
        if !self.state.begin_refresh() {
            return false;
        }
        let paths = self.paths.clone();
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { default_apps::load_default_apps_from(&paths) });
        cx.spawn(async move |this, cx| {
            let categories = task.await;
            let _ = this.update(cx, |this, cx| {
                log::info!("STUDIO event=defaults-loaded count={}", categories.len());
                this.pages.default_apps.state.finish_refresh(categories);
                cx.notify();
            });
        })
        .detach();
        true
    }

    fn can_refresh(&self) -> bool {
        self.state.async_state.can_refresh()
    }

    fn blocks_close(&self) -> bool {
        self.state.async_state.busy
    }

    fn footer_status(&self) -> String {
        self.state.footer_status()
    }

    fn error(&self) -> Option<String> {
        self.state.async_state.error().map(str::to_string)
    }

    fn on_leave(&mut self, _: &mut Context<Settings>) {
        self.choices.hide();
    }

    fn close_choices(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        self.choices.close(window, cx)
    }

    fn prepare_render(&mut self, _: Palette, window: &mut Window, fallback: &FocusHandle, cx: &mut Context<Settings>) {
        self.choices.prepare(window);
        for (field, state) in self.fields.iter().zip(self.state.categories()) {
            if field.is_focused(window) && !state.has_alternatives() {
                window.focus(fallback, cx);
                break;
            }
        }
    }

    fn render(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let page = div().flex().flex_col().gap_4().children(page_header(
            "Default Apps",
            "Choose which applications open links, files, and media.",
            None,
            p,
            window,
        ));

        if self.state.async_state.is_initial_loading() {
            return page.child(message_card(
                p,
                "Scanning installed applications and MIME associations…",
            ));
        }

        let rows = self.choices.rows(
            |this| &mut this.pages.default_apps.choices,
            !self.state.async_state.is_in_flight(),
            p,
            window,
            cx,
        );
        let list_card = card(p)
            .p_2()
            .gap(px(6.))
            .children(self.fields.iter().zip(self.state.categories()).map(|(field, state)| {
                let category = state.category;
                rows.row(
                    field,
                    state.current_label(),
                    state
                        .candidates
                        .iter()
                        .map(|app| (app.name.clone(), state.selected(app))),
                    move |this, index, cx| {
                        let page = &mut this.pages.default_apps;
                        let Some(app) = page
                            .state
                            .categories()
                            .iter()
                            .find(|item| item.category == category)
                            .and_then(|item| item.candidates.get(index))
                        else {
                            return;
                        };
                        page.update_default_app(category, app.desktop_id.clone(), app.name.clone(), cx);
                    },
                )
            }))
            .child(
                div()
                    .debug_selector(|| "App choices".into())
                    .px(px(9.))
                    .text_size(px(TEXT_SUPPORTING))
                    .text_color(rgb(p.muted))
                    .child("Your choices take effect immediately."),
            );

        page.child(list_card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn default_apps_state_discovers_and_updates_against_temp_directory() {
        let dir = tempfile::Builder::new().prefix("cb-defaults-page-").tempdir().unwrap();
        let apps_dir = dir.path().join("applications");
        fs::create_dir_all(&apps_dir).unwrap();
        fs::write(
            apps_dir.join("firefox.desktop"),
            "[Desktop Entry]\nName=Firefox\nMimeType=x-scheme-handler/http;x-scheme-handler/https;\nCategories=WebBrowser;\n",
        )
        .unwrap();
        let user_mime = dir.path().join("config/mimeapps.list");
        let paths = DefaultAppsPaths {
            user_mimeapps: Some(user_mime.clone()),
            system_mimeapps: dir.path().join("etc/mimeapps.list"),
            desktop_dirs: vec![apps_dir],
        };

        let mut state = DefaultAppsState::new();
        assert!(state.begin_refresh());
        assert!(!state.begin_update(AppCategory::Browser, "Firefox"));
        state.finish_refresh(default_apps::load_default_apps_from(&paths));
        assert_eq!(state.categories().len(), 6);
        assert_eq!(state.footer_status(), "Your choices take effect immediately.");

        assert!(state.begin_update(AppCategory::Browser, "Firefox"));
        assert!(!state.begin_update(AppCategory::Browser, "Other"));
        default_apps::set_category_default_at(&user_mime, AppCategory::Browser, "firefox.desktop").unwrap();
        let reloaded = default_apps::load_default_apps_from(&paths);
        assert!(
            state
                .finish_update(AppCategory::Browser, "Firefox", Ok(reloaded))
                .is_ok()
        );
        assert_eq!(state.footer_status(), "Default Web Browser set to Firefox.");
        assert_eq!(state.categories()[0].current.as_deref(), Some("firefox.desktop"));
    }
}
