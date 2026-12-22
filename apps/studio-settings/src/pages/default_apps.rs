// SPDX-License-Identifier: MIT

use crate::Settings;
use crate::async_state::AsyncState;
use crate::pages::SettingsPage;
use crate::pages::choices::{Choices, Field};
use crate::pages::common::{message_card, page_header};
use crate::theme::Palette;
use crowbar_actions::ActionError;
use crowbar_actions::apps::FolderApps;
use crowbar_actions::default_apps::{self, AppCategory, CategoryState, DefaultAppsSetArgs};
use crowbar_actions::watch::{DefaultAppsWatcher, WatchHandle};
use crowbar_ui::card;
use gpui::{Context, Div, FocusHandle, Window, div, prelude::*, px};

pub(crate) fn description(category: AppCategory) -> &'static str {
    match category {
        AppCategory::Browser => "Opens links and HTML",
        AppCategory::Terminal => {
            "Super+Enter opens this app, or foot if none is set. The Agent reads text in foot. In other terminals it sees pictures."
        }
        AppCategory::FileManager => "Opens folders",
        AppCategory::TextEditor => "Opens text and Markdown",
        AppCategory::Viewer => "Opens images and PDFs",
        AppCategory::MediaPlayer => "Plays audio and video",
    }
}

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
            Some("Saves on selection")
        } else {
            Some("Saved")
        }
    }

    pub(crate) fn footer_status(&self) -> String {
        if !self.async_state.status.is_empty() {
            self.async_state.status.clone()
        } else if self.async_state.is_loading() {
            "Scanning default applications…".into()
        } else if self.async_state.value().is_none() {
            "Default apps unavailable".into()
        } else {
            "Your choices take effect immediately.".into()
        }
    }
}

pub(crate) struct DefaultAppsPage {
    pub(crate) state: DefaultAppsState,
    paths: Result<FolderApps, ActionError>,
    watch_handle: Option<WatchHandle>,
    refresh_again: bool,
    close_old_choices: bool,
    fields: [Field; AppCategory::ALL.len()],
    choices: Choices,
}

impl DefaultAppsPage {
    pub(crate) fn new(paths: Result<FolderApps, ActionError>, watch: bool, cx: &mut Context<Settings>) -> Self {
        let handle = paths
            .as_ref()
            .ok()
            .filter(|_| watch)
            .and_then(|paths| Self::watch(paths, cx));
        Self {
            state: DefaultAppsState::new(),
            paths,
            watch_handle: handle,
            refresh_again: false,
            close_old_choices: false,
            fields: AppCategory::ALL
                .map(|category| Field::new(category.label(), cx).described_by(description(category))),
            choices: Choices::default(),
        }
    }

    fn watch(paths: &FolderApps, cx: &mut Context<Settings>) -> Option<WatchHandle> {
        let (tx, rx) = async_channel::bounded(1);
        let handle = DefaultAppsWatcher::spawn_with(paths, move || tx.force_send(()).is_ok())
            .inspect_err(|err| log::warn!("STUDIO event=default-apps-watch-failed {err}"))
            .ok()?;
        cx.spawn(async move |this, cx| {
            while rx.recv().await.is_ok() {
                if this.update(cx, |this, cx| this.pages.default_apps.observe(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        Some(handle)
    }

    pub(crate) fn observe(&mut self, cx: &mut Context<Settings>) {
        if self.state.async_state.is_idle() {
            return;
        }
        if self.state.async_state.is_in_flight() {
            self.refresh_again = true;
        } else {
            self.read(true, cx);
        }
    }

    fn finished(&mut self, cx: &mut Context<Settings>) {
        if std::mem::take(&mut self.refresh_again) {
            self.observe(cx);
        }
        cx.notify();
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
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            paths
                .and_then(|paths| {
                    default_apps::set(
                        &paths,
                        &DefaultAppsSetArgs {
                            category,
                            id: desktop_id,
                        },
                    )
                })
                .map(|saved| saved.categories)
                .map_err(|error| error.message)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.default_apps;
                match page.state.finish_update(category, &app_name, result) {
                    Ok(()) => log::info!("STUDIO event=default-app-saved category={category:?}"),
                    Err(err) => {
                        log::warn!("STUDIO event=default-app-failed category={category:?} {err}");
                    }
                }
                page.finished(cx);
            });
        })
        .detach();
    }

    fn read(&mut self, external: bool, cx: &mut Context<Settings>) -> bool {
        let state = &self.state.async_state;
        let last_save = (external && !state.status.is_empty()).then(|| (state.status.clone(), state.error.clone()));
        if !self.state.begin_refresh() {
            return false;
        }
        let paths = self.paths.clone();
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { paths.and_then(|paths| default_apps::get(&paths)) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.default_apps;
                match result {
                    Ok(loaded) => {
                        log::info!("STUDIO event=defaults-loaded count={}", loaded.categories.len());
                        let changed = page.state.categories() != loaded.categories;
                        page.close_old_choices |= changed;
                        page.state.finish_refresh(loaded.categories);
                        if let Some((status, error)) = last_save
                            && (!changed || error.is_some())
                        {
                            page.state.async_state.status = status;
                            page.state.async_state.error = error;
                        }
                    }
                    Err(error) => page.state.async_state.finish_load_failed(error.message),
                }
                page.finished(cx);
            });
        })
        .detach();
        true
    }
}

impl SettingsPage for DefaultAppsPage {
    fn on_enter(&mut self, cx: &mut Context<Settings>) {
        if self.state.async_state.is_idle() || self.watch_handle.is_none() {
            self.refresh(cx);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool {
        self.read(false, cx)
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
        if std::mem::take(&mut self.close_old_choices) {
            self.choices.close(window, cx);
        }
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
            return page.child(message_card(p, "Scanning installed apps…"));
        }
        if self.state.categories().is_empty() {
            return page.child(message_card(
                p,
                "Default apps unavailable. Choose Refresh to try again.",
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
                        page.update_default_app(category, app.id.clone(), app.name.clone(), cx);
                    },
                )
            }));

        page.child(list_card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::PageId;
    use crate::tree_tests::tests::fake_backends;
    use std::fs;

    #[gpui::test]
    fn a_notification_during_a_scan_or_save_reads_again_after_the_result(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let list = backends.default_apps_paths.as_ref().unwrap().personal_mimeapps();
        let (view, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::DefaultApps, w, cx));
        cx.run_until_parked();
        for (saving, id) in [(false, "first.desktop"), (true, "second.desktop")] {
            view.update(cx, |this, cx| {
                let page = &mut this.pages.default_apps;
                let prior = page.state.categories().to_vec();
                let category = AppCategory::Browser;
                if saving {
                    assert!(page.state.begin_update(category, "Firefox"));
                } else {
                    assert!(page.state.begin_refresh());
                }
                fs::write(&list, format!("[Default Applications]\ninode/directory={id}\n")).unwrap();
                page.observe(cx);
                page.observe(cx);
                assert_eq!(page.state.categories(), prior);
                if saving {
                    page.state.finish_update(category, "Firefox", Ok(prior)).unwrap();
                } else {
                    page.state.finish_refresh(prior);
                }
                page.finished(cx);
            });
            cx.run_until_parked();
            cx.read(|cx| {
                let page = &view.read(cx).pages.default_apps;
                assert!(page.can_refresh());
                assert_eq!(page.state.categories()[2].current.as_deref(), Some(id));
                assert_eq!(page.footer_status(), "Your choices take effect immediately.");
            });
        }
    }

    #[gpui::test]
    fn a_queued_external_edit_does_not_hide_a_failed_selection(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let list = backends.default_apps_paths.as_ref().unwrap().personal_mimeapps();
        let (view, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::DefaultApps, w, cx));
        cx.run_until_parked();
        view.update(cx, |this, cx| {
            let page = &mut this.pages.default_apps;
            page.update_default_app(AppCategory::Browser, "gone.desktop".into(), "Gone".into(), cx);
            fs::write(&list, "[Default Applications]\ninode/directory=files.desktop\n").unwrap();
            page.observe(cx);
        });
        cx.run_until_parked();
        view.update(cx, |this, cx| {
            let page = &mut this.pages.default_apps;
            assert_eq!(page.state.categories()[2].current.as_deref(), Some("files.desktop"));
            assert!(page.error().is_some_and(|message| message.contains("gone.desktop")));
            assert!(page.refresh(cx));
        });
        cx.run_until_parked();
        assert!(cx.read(|cx| view.read(cx).pages.default_apps.error().is_none()));
    }

    #[test]
    fn default_apps_state_discovers_and_updates_against_temp_directory() {
        let dir = tempfile::Builder::new().prefix("cb-defaults-page-").tempdir().unwrap();
        let apps_dir = dir.path().join("applications");
        fs::create_dir_all(&apps_dir).unwrap();
        fs::write(
            apps_dir.join("firefox.desktop"),
            "[Desktop Entry]\nType=Application\nName=Firefox\nExec=firefox %U\nMimeType=x-scheme-handler/http;x-scheme-handler/https;\nCategories=WebBrowser;\n",
        )
        .unwrap();
        let paths = FolderApps {
            home: dir.path().to_owned(),
            uid: crowbar_ipc::peer::current_euid(),
            system_mimeapps: dir.path().join("etc/mimeapps.list"),
            system_applications: vec![apps_dir],
        };

        let mut state = DefaultAppsState::new();
        assert!(state.begin_refresh());
        assert!(!state.begin_update(AppCategory::Browser, "Firefox"));
        state.finish_refresh(default_apps::get(&paths).unwrap().categories);
        assert_eq!(state.categories().len(), 6);
        assert_eq!(state.footer_status(), "Your choices take effect immediately.");

        assert!(state.begin_update(AppCategory::Browser, "Firefox"));
        assert!(!state.begin_update(AppCategory::Browser, "Other"));
        let reloaded = default_apps::set(
            &paths,
            &DefaultAppsSetArgs {
                category: AppCategory::Browser,
                id: "firefox.desktop".into(),
            },
        )
        .unwrap()
        .categories;
        assert!(
            state
                .finish_update(AppCategory::Browser, "Firefox", Ok(reloaded))
                .is_ok()
        );
        assert_eq!(state.footer_status(), "Default Web Browser set to Firefox.");
        assert_eq!(state.categories()[0].current.as_deref(), Some("firefox.desktop"));
    }
}
