// SPDX-License-Identifier: MIT
//! Default Apps page: MIME handler discovery and atomic `mimeapps.list` updates.

use crate::Settings;
use crate::async_state::AsyncState;
use crate::default_apps::{self, AppCategory, CategoryState, DefaultAppsPaths};
use crate::pages::SettingsPage;
use crate::pages::common::{message_card, page_header, tab_focus};
use crate::theme::Palette;
use crowbar_ui::{
    FONT_MONO, TEXT_LABEL, TEXT_SUPPORTING, TEXT_TECHNICAL, action_chip, badge, card, divider,
    section_header,
};
use gpui::{Context, Div, FocusHandle, FontWeight, Window, div, prelude::*, px, rgb};

/// Pure, GPUI-independent state machine for the Default Apps page.
pub struct DefaultAppsState {
    pub async_state: AsyncState<Vec<CategoryState>>,
}

impl DefaultAppsState {
    pub fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
        }
    }

    pub fn categories(&self) -> &[CategoryState] {
        self.async_state.value().map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn begin_refresh(&mut self) -> bool {
        self.async_state.begin_refresh()
    }

    pub fn finish_refresh(&mut self, categories: Vec<CategoryState>) {
        self.async_state.finish_ready(categories);
    }

    pub fn begin_update(&mut self, category: AppCategory, app_name: &str) -> bool {
        self.async_state
            .begin_mutation(format!("Setting {} to {app_name}…", category.label()))
    }

    pub fn finish_update(
        &mut self,
        category: AppCategory,
        app_name: &str,
        result: Result<Vec<CategoryState>, String>,
    ) -> Result<(), String> {
        match result {
            Ok(categories) => {
                self.async_state.finish_mutation_ok(
                    categories,
                    format!("Default {} set to {app_name}.", category.label()),
                );
                Ok(())
            }
            Err(err) => {
                self.async_state
                    .finish_mutation_err(err.clone(), "Could not update default app.");
                Err(err)
            }
        }
    }

    pub fn footer_status(&self) -> String {
        if !self.async_state.status.is_empty() {
            self.async_state.status.clone()
        } else if self.async_state.is_loading() {
            "Scanning default applications…".into()
        } else {
            format!("{} default app categories", self.categories().len())
        }
    }
}

pub struct DefaultAppsPage {
    pub state: DefaultAppsState,
    paths: DefaultAppsPaths,
    refresh_focus: FocusHandle,
}

impl DefaultAppsPage {
    pub fn new(paths: DefaultAppsPaths, cx: &mut Context<Settings>) -> Self {
        Self {
            state: DefaultAppsState::new(),
            paths,
            refresh_focus: tab_focus(cx),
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
                match this
                    .pages
                    .default_apps
                    .state
                    .finish_update(category, &app_name, result)
                {
                    Ok(()) => log::info!(
                        "STUDIO event=default-app-saved category={category:?} desktop={desktop_id}"
                    ),
                    Err(err) => {
                        log::warn!("STUDIO event=default-app-failed category={category:?} {err}")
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

    fn render(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let page = div().flex().flex_col().gap_4().child(page_header(
            "Default Apps",
            "Choose which applications open links, files, and media.",
            "defaults-refresh",
            &self.refresh_focus,
            self.state.async_state.is_loading(),
            self.state.async_state.busy,
            None,
            p,
            window,
            |this, _, cx| {
                this.pages.default_apps.refresh(cx);
            },
            cx,
        ));

        if self.state.async_state.is_initial_loading() {
            return page.child(message_card(
                p,
                "Scanning installed applications and MIME associations…",
            ));
        }

        let mut list_card = card(p).p_4().gap_3().child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(section_header(
                    "Application handlers",
                    Some("Changes write atomically to your user mimeapps.list for xdg-open."),
                    p,
                ))
                .child(
                    div()
                        .font_family(FONT_MONO)
                        .text_size(px(TEXT_TECHNICAL))
                        .text_color(rgb(p.muted))
                        .child("mimeapps.list"),
                ),
        );

        for (ci, cat) in self.state.categories().iter().enumerate() {
            let current_badge = cat
                .current
                .clone()
                .unwrap_or_else(|| "Not set".to_string());
            let mut chips = div().flex().flex_wrap().gap_2();
            if cat.candidates.is_empty() {
                chips = chips.child(
                    div()
                        .text_size(px(TEXT_SUPPORTING))
                        .text_color(rgb(p.muted))
                        .child("No registered applications found."),
                );
            } else {
                for (ai, candidate) in cat.candidates.iter().enumerate() {
                    let selected = cat.current.as_deref() == Some(candidate.desktop_id.as_str());
                    let category = cat.category;
                    let id = candidate.desktop_id.clone();
                    let name = candidate.name.clone();
                    chips = chips.child(
                        action_chip(
                            ("default-app", ci * 100 + ai),
                            candidate.name.clone(),
                            p,
                            selected,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pages.default_apps.update_default_app(
                                category,
                                id.clone(),
                                name.clone(),
                                cx,
                            );
                        })),
                    );
                }
            }

            list_card = list_card.child(divider(p)).child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .py_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(TEXT_LABEL))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(cat.category.label()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(TEXT_SUPPORTING))
                                            .text_color(rgb(p.muted))
                                            .child(cat.category.description()),
                                    ),
                            )
                            .child(badge(current_badge, p, cat.current.is_some())),
                    )
                    .child(chips),
            );
        }

        page.child(list_card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "cb-defaults-page-{}-{label}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn default_apps_state_discovers_and_updates_against_temp_directory() {
        let dir = TempDir::new("discover");
        let apps_dir = dir.0.join("applications");
        fs::create_dir_all(&apps_dir).unwrap();
        fs::write(
            apps_dir.join("firefox.desktop"),
            "[Desktop Entry]\nName=Firefox\nMimeType=x-scheme-handler/http;x-scheme-handler/https;\nCategories=WebBrowser;\n",
        )
        .unwrap();
        let user_mime = dir.0.join("config/mimeapps.list");
        let paths = DefaultAppsPaths {
            user_mimeapps: Some(user_mime.clone()),
            system_mimeapps: dir.0.join("etc/mimeapps.list"),
            desktop_dirs: vec![apps_dir],
        };

        let mut state = DefaultAppsState::new();
        assert!(state.begin_refresh());
        assert!(!state.begin_update(AppCategory::Browser, "Firefox"));
        state.finish_refresh(default_apps::load_default_apps_from(&paths));
        assert_eq!(state.categories().len(), 6);
        assert_eq!(state.footer_status(), "6 default app categories");

        assert!(state.begin_update(AppCategory::Browser, "Firefox"));
        assert!(!state.begin_update(AppCategory::Browser, "Other"));
        default_apps::set_category_default_at(&user_mime, AppCategory::Browser, "firefox.desktop")
            .unwrap();
        let reloaded = default_apps::load_default_apps_from(&paths);
        assert!(
            state
                .finish_update(AppCategory::Browser, "Firefox", Ok(reloaded))
                .is_ok()
        );
        assert_eq!(state.footer_status(), "Default Web Browser set to Firefox.");
        assert_eq!(
            state.categories()[0].current.as_deref(),
            Some("firefox.desktop")
        );
    }
}
