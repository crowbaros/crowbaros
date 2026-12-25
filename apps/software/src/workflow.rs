// SPDX-License-Identifier: MIT
use super::updates::Updates;
use super::*;
use crowbaros_software::transactions::{
    self, Operation, Preview, SearchHit, SoftwarePackage, VendorAppCheckItem, VendorAppCheckStatus, VendorAppDetails,
    VendorAppSummary, VendorOperation,
};
use std::collections::BTreeMap;
use std::collections::VecDeque;

#[derive(Clone)]
pub(super) enum Page {
    Installed,
    Repository,
    Details(SearchHit),
    Preview(Operation),
    Executing,
    Finished(Operation),
    VendorApps,
    VendorDetails(String),
    VendorExecuting(VendorOperation),
    VendorFinished(VendorOperation),
    Updates,
}

pub(super) struct Workflow {
    pub page: Page,
    input: Entity<InputState>,
    _submit: Subscription,
    vendor_input: Entity<InputState>,
    _vendor_filter: Subscription,
    pub buttons: FocusPool<String>,
    results: Vec<SearchHit>,
    query: String,
    searched: bool,
    pending: bool,
    generation: u64,
    error: Option<String>,
    details: Option<SoftwarePackage>,
    preview: Option<Preview>,
    vendor_apps: Vec<VendorAppSummary>,
    vendor_visible: Vec<usize>,
    vendor_warnings: Vec<String>,
    vendor_details: Option<VendorAppDetails>,
    vendor_scroll: UniformListScrollHandle,
    vendor_checks: BTreeMap<String, VendorAppCheckItem>,
    vendor_checking: bool,
    vendor_check_generation: u64,
    /// Whether the vendors should be asked again the next time the list loads.
    vendor_checks_stale: bool,
    output: VecDeque<char>,
    output_scroll: gpui::ScrollHandle,
    repository_scroll: UniformListScrollHandle,
    pub(super) updates: Entity<Updates>,
}

impl Workflow {
    pub(super) fn new(w: &mut Window, cx: &mut Context<Packages>) -> Self {
        let input = cx.new(|cx| InputState::new(w, cx).placeholder("Search package names and descriptions"));
        let submit = cx.subscribe(&input, |app, _, event, cx| {
            if matches!(app.workflow.page, Page::Repository) && matches!(event, InputEvent::PressEnter { .. }) {
                app.search_repository(cx);
            }
        });
        let vendor_input = cx.new(|cx| InputState::new(w, cx).placeholder("Filter vendor apps by name or description"));
        let vendor_filter = cx.subscribe(&vendor_input, |app, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                app.refilter_vendor_apps(cx);
            }
        });
        Self {
            page: Page::Installed,
            input,
            _submit: submit,
            vendor_input,
            _vendor_filter: vendor_filter,
            buttons: FocusPool::new(),
            results: vec![],
            query: String::new(),
            searched: false,
            pending: false,
            generation: 0,
            error: None,
            details: None,
            preview: None,
            vendor_apps: vec![],
            vendor_visible: vec![],
            vendor_warnings: vec![],
            vendor_details: None,
            vendor_scroll: UniformListScrollHandle::default(),
            vendor_checks: BTreeMap::new(),
            vendor_checking: false,
            vendor_check_generation: 0,
            vendor_checks_stale: true,
            output: VecDeque::new(),
            output_scroll: gpui::ScrollHandle::new(),
            repository_scroll: UniformListScrollHandle::default(),
            updates: cx.new(Updates::new),
        }
    }

    fn start(&mut self, page: Page) -> u64 {
        self.page = page;
        self.pending = true;
        self.error = None;
        self.details = None;
        self.preview = None;
        self.vendor_details = None;
        self.generation += 1;
        self.generation
    }

    fn details_loaded(&mut self, details: VendorAppDetails) {
        if let Some(row) = self.vendor_apps.iter_mut().find(|app| app.name == details.name) {
            row.title.clone_from(&details.title);
            row.source.clone_from(&details.source);
            row.replaces_shipped = details.replaces_shipped;
        }
        self.vendor_details = Some(details);
    }

    fn append_output(&mut self, chunk: &str) {
        let log = &mut self.output;
        log.extend(
            chunk
                .chars()
                .filter(|c| !c.is_control() || matches!(c, '\n' | '\t' | '\r'))
                .map(|c| if c == '\r' { '\n' } else { c }),
        );
        log.drain(..log.len().saturating_sub(16_384));
        self.output_scroll.scroll_to_bottom();
    }
}

impl Packages {
    // Drop stale or superseded replies (even for duplicate queries) via generation.
    fn request<T: Send + 'static>(
        &mut self,
        page: Page,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&mut Workflow, T) + 'static,
    ) {
        let generation = self.workflow.start(page);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { work() }).await;
            let _ = this.update(cx, |app, cx| {
                if app.workflow.generation != generation {
                    return;
                }
                app.workflow.pending = false;
                match result {
                    Ok(value) => done(&mut app.workflow, value),
                    Err(error) => app.workflow.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn repository(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.workflow.start(Page::Repository);
        self.workflow.pending = false;
        self.workflow.input.read(cx).focus_handle(cx).focus(w, cx);
        if !self.workflow.searched {
            self.search_repository(cx);
        }
        cx.notify();
    }

    fn search_repository(&mut self, cx: &mut Context<Self>) {
        if self.workflow.pending {
            return;
        }
        let query = self.workflow.input.read(cx).value().trim().to_owned();
        self.workflow.results.clear();
        self.workflow.query.clone_from(&query);
        self.workflow.searched = false;
        self.request(
            Page::Repository,
            cx,
            move || transactions::search(&query),
            |flow, rows| {
                flow.results = rows;
                flow.searched = true;
                if !flow.results.is_empty() {
                    flow.repository_scroll.scroll_to_item(0, ScrollStrategy::Top);
                }
            },
        );
    }

    fn details(&mut self, hit: SearchHit, cx: &mut Context<Self>) {
        self.request(
            Page::Details(hit.clone()),
            cx,
            move || transactions::details(&hit),
            |flow, pkg| flow.details = Some(pkg),
        );
    }

    pub(super) fn preview(&mut self, op: Operation, cx: &mut Context<Self>) {
        self.request(
            Page::Preview(op.clone()),
            cx,
            move || transactions::preview(&op),
            |flow, plan| flow.preview = Some(plan),
        );
    }

    fn apply(&mut self, op: Operation, cx: &mut Context<Self>) {
        if !matches!(&self.workflow.page,Page::Preview(current) if *current==op)
            || self.workflow.preview.as_ref().is_none_or(|p| p.rows.is_empty())
        {
            return;
        }
        self.workflow.start(Page::Executing);
        self.workflow.output.clear();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (tx, rx) = async_channel::bounded(16);
            let operation = op.clone();
            let task = cx.background_executor().spawn(async move {
                transactions::execute(&operation, |s| {
                    let _ = tx.send_blocking(s.to_owned());
                })
            });
            while let Ok(chunk) = rx.recv().await {
                let _ = this.update(cx, |app, cx| {
                    app.workflow.append_output(&chunk);
                    cx.notify();
                });
            }
            let result = task.await;
            let _ = this.update(cx, |app, cx| {
                app.workflow.page = Page::Finished(op);
                app.workflow.pending = false;
                app.workflow.error = result.err();
                app.workflow.results.clear();
                app.workflow.searched = false;
                // A failure can follow partial package changes.
                app.load(cx);
            });
        })
        .detach();
    }

    pub(super) fn vendor_apps(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.workflow.vendor_input.read(cx).focus_handle(cx).focus(w, cx);
        self.load_vendor_apps(cx);
    }

    fn load_vendor_apps(&mut self, cx: &mut Context<Self>) {
        let generation = self.workflow.start(Page::VendorApps);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async { transactions::vendor_list() })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.workflow.generation != generation {
                    return;
                }
                app.workflow.pending = false;
                match result {
                    Ok(list) => {
                        app.workflow.vendor_apps = list.apps;
                        app.workflow.vendor_warnings = list.warnings;
                        app.refilter_vendor_apps(cx);
                        if app.workflow.vendor_checks_stale {
                            app.check_vendor_apps(cx);
                        }
                    }
                    Err(error) => {
                        app.workflow.error = Some(error);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn check_vendor_apps(&mut self, cx: &mut Context<Self>) {
        self.workflow.vendor_check_generation += 1;
        self.workflow.vendor_checks.clear();
        self.workflow.vendor_checking = false;
        self.workflow.vendor_checks_stale = false;
        if !self
            .workflow
            .vendor_apps
            .iter()
            .any(|a| a.installed && a.updates_itself == Some(false))
        {
            return;
        }
        let generation = self.workflow.vendor_check_generation;
        self.workflow.vendor_checking = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async { transactions::vendor_check() })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.workflow.vendor_check_generation != generation {
                    return;
                }
                app.workflow.vendor_checking = false;
                app.workflow.vendor_checks = match result {
                    Ok(found) => found
                        .results
                        .into_iter()
                        .map(|item| (item.name.clone(), item))
                        .collect(),
                    Err(_) => {
                        app.workflow.vendor_checks_stale = true;
                        BTreeMap::new()
                    }
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn refilter_vendor_apps(&mut self, cx: &mut Context<Self>) {
        let query = self.workflow.vendor_input.read(cx).value().trim().to_lowercase();
        self.workflow.vendor_visible = self
            .workflow
            .vendor_apps
            .iter()
            .enumerate()
            .filter(|(_, app)| {
                query.is_empty()
                    || app.name.to_lowercase().contains(&query)
                    || app.title.to_lowercase().contains(&query)
                    || app.description.to_lowercase().contains(&query)
                    || app.origin.as_deref().is_some_and(|o| o.to_lowercase().contains(&query))
            })
            .map(|(i, _)| i)
            .collect();
        if !self.workflow.vendor_visible.is_empty() {
            self.workflow.vendor_scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        cx.notify();
    }

    fn vendor_label(&self, name: &str, cx: &gpui::App) -> String {
        self.workflow
            .vendor_apps
            .iter()
            .find(|app| app.name == name)
            .map(vendor_label)
            .or_else(|| self.workflow.updates.read(cx).label_of(name))
            .unwrap_or_else(|| name.to_string())
    }

    fn vendor_details(&mut self, name: String, w: &mut Window, cx: &mut Context<Self>) {
        self.workflow.buttons.handle("back-vendor-apps".into(), cx).focus(w, cx);
        let query = name.clone();
        self.request(
            Page::VendorDetails(name),
            cx,
            move || transactions::vendor_show(&query),
            Workflow::details_loaded,
        );
    }

    pub(super) fn run_vendor_op(&mut self, op: VendorOperation, w: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.workflow.page, Page::Executing | Page::VendorExecuting(_)) {
            return;
        }
        self.workflow.start(Page::VendorExecuting(op.clone()));
        self.workflow.output.clear();
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let (tx, rx) = async_channel::bounded(32);
            let operation = op.clone();
            let task = cx.background_executor().spawn(async move {
                transactions::vendor_execute(&operation, |s| {
                    let _ = tx.send_blocking(s.to_owned());
                })
            });
            while let Ok(chunk) = rx.recv().await {
                let _ = this.update(cx, |app, cx| {
                    app.workflow.append_output(&chunk);
                    cx.notify();
                });
            }
            let result = task.await;
            let _ = this.update_in(cx, |app, w, cx| {
                app.workflow.page = Page::VendorFinished(op);
                app.workflow.pending = false;
                app.workflow.vendor_check_generation += 1;
                app.workflow.vendor_checking = false;
                app.workflow.vendor_checks.clear();
                app.workflow.vendor_checks_stale = true;
                match result {
                    Ok(went) => app
                        .workflow
                        .updates
                        .update(cx, |updates, cx| updates.apps_updated_since(went, cx)),
                    Err(error) => app.workflow.error = Some(error),
                }
                app.workflow
                    .buttons
                    .handle("back-vendor-apps-done".into(), cx)
                    .focus(w, cx);
                // Refresh Void's Installed view too in case `[root] packages` changed XBPS packages.
                app.load(cx);
            });
        })
        .detach();
    }

    pub(super) fn open_updates(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.workflow.start(Page::Updates);
        self.workflow.pending = false;
        w.focus(&self.focus, cx);
        self.workflow.updates.update(cx, Updates::open);
        cx.notify();
    }

    pub(super) fn focus_search(&self, w: &mut Window, cx: &mut Context<Self>) {
        match self.workflow.page {
            Page::Installed => self.input.read(cx).focus_handle(cx).focus(w, cx),
            Page::Repository => self.workflow.input.read(cx).focus_handle(cx).focus(w, cx),
            Page::VendorApps => self.workflow.vendor_input.read(cx).focus_handle(cx).focus(w, cx),
            _ => (),
        }
    }

    fn return_installed(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.workflow.page, Page::Updates) {
            self.workflow.updates.update(cx, Updates::leave_the_result);
        }
        self.workflow.start(Page::Installed);
        self.workflow.pending = false;
        self.focus_search(w, cx);
        cx.notify();
    }

    pub(super) fn workflow_button(
        &mut self,
        id: String,
        label: &'static str,
        enabled: bool,
        w: &Window,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let handle = enabled.then(|| self.workflow.buttons.handle(id.clone(), cx));
        let entity = cx.weak_entity();
        action_button(
            gpui::SharedString::from(id),
            handle.as_ref(),
            label,
            self.palette,
            w,
            ButtonVariant::Secondary,
            enabled,
            move |w, cx| {
                let _ = entity.update(cx, |app, cx| action(app, w, cx));
            },
        )
    }

    pub(super) fn workflow_body(&mut self, w: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let page = self.workflow.page.clone();
        let p = self.palette;
        let title = match &page {
            Page::Repository => "Repositories".into(),
            Page::Details(hit) => hit.name.clone(),
            Page::Preview(op) => op.title(),
            Page::Executing => "Transaction in progress".into(),
            Page::Finished(_) => "Transaction output".into(),
            Page::VendorApps => "Vendor apps".into(),
            Page::VendorDetails(name) => self.vendor_label(name, cx),
            Page::VendorExecuting(op) => op.title(|name| self.vendor_label(name, cx)),
            Page::VendorFinished(op) => format!("{} — output", op.title(|name| self.vendor_label(name, cx))),
            Page::Updates => self.workflow.updates.read(cx).title().into(),
            Page::Installed => unreachable!(),
        };
        let mut header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(text("workflow-title", Role::Heading, title).text_size(p.interface.px(20.)));
        if !matches!(page, Page::Executing | Page::VendorExecuting(_)) {
            header = header.child(self.workflow_button(
                "installed".into(),
                "Installed",
                true,
                w,
                cx,
                Self::return_installed,
            ));
        }
        let mut body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(8.))
            .p(px(16.))
            .child(header);
        if let Some(error) = &self.workflow.error {
            body = body.child(
                div()
                    .id("xbps-error")
                    .role(Role::Alert)
                    .aria_label(diagnostic(error, "Package operation failed."))
                    .max_h(px(180.))
                    .overflow_y_scroll()
                    .text_color(rgb(p.danger))
                    .child(error.clone()),
            );
        }
        match page {
            Page::Updates => body.child(div().flex_1().min_h_0().child(self.workflow.updates.clone())),
            Page::Repository => {
                let label = if self.workflow.error.is_some() {
                    "Retry"
                } else {
                    "Search"
                };
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().flex_1().child(
                            crowbar_ui::component_input(&self.workflow.input, w, cx).aria_label("Search repositories"),
                        ))
                        .child(self.workflow_button(
                            "search".into(),
                            label,
                            !self.workflow.pending,
                            w,
                            cx,
                            |app, _, cx| app.search_repository(cx),
                        )),
                );
                let message = if self.workflow.pending {
                    "Searching repositories…".into()
                } else if self.workflow.searched {
                    if self.workflow.query.is_empty() {
                        format!("{} packages", self.workflow.results.len())
                    } else {
                        format!("{} matches for “{}”", self.workflow.results.len(), self.workflow.query)
                    }
                } else {
                    String::new()
                };
                let entity = cx.entity();
                body.child(text("repository-state", Role::Status, message).text_size(p.interface.px(14.)))
                    .child(
                        uniform_list(
                            "repository-results",
                            self.workflow.results.len(),
                            move |range, w, cx| {
                                entity.update(cx, |app, cx| {
                                    range
                                        .map(|i| {
                                            let hit = app.workflow.results[i].clone();
                                            let id = format!("{}-{}", hit.name, hit.version);
                                            let state = hit
                                                .installed_version
                                                .as_ref()
                                                .map_or_else(|| "Available".into(), |v| format!("Installed {v}"));
                                            div()
                                                .id(("repository", i))
                                                .role(Role::Group)
                                                .aria_label(format!("{id} · {} · {state}", hit.description))
                                                .h(p.grow(64.))
                                                .w_full()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.))
                                                .border_b_1()
                                                .border_color(rgb(p.line))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .child(div().truncate().child(id.clone()))
                                                        .child(
                                                            div()
                                                                .truncate()
                                                                .text_size(p.interface.px(14.))
                                                                .text_color(rgb(p.muted))
                                                                .child(hit.description.clone()),
                                                        ),
                                                )
                                                .child(div().text_size(p.interface.px(14.)).child(state))
                                                .child(
                                                    app.workflow_button(
                                                        format!("details-{id}-{i}"),
                                                        "Details",
                                                        true,
                                                        w,
                                                        cx,
                                                        move |app, _, cx| app.details(hit.clone(), cx),
                                                    )
                                                    .aria_label(format!("Details for {id}")),
                                                )
                                        })
                                        .collect::<Vec<_>>()
                                })
                            },
                        )
                        .track_scroll(&self.workflow.repository_scroll)
                        .w_full()
                        .flex_1()
                        .min_h_0(),
                    )
            }
            Page::Details(hit) => {
                let pkg = self.workflow.details.as_ref();
                let description = pkg
                    .filter(|d| !d.description.is_empty())
                    .map_or(hit.description.as_str(), |d| d.description.as_str())
                    .to_owned();
                let version = pkg.map_or(hit.version.as_str(), |d| d.version.as_str()).to_owned();
                let installed_version = pkg
                    .map_or(hit.installed_version.as_deref(), |d| d.installed_version.as_deref())
                    .map(str::to_owned);
                let name = pkg.map_or(hit.name.as_str(), |d| d.name.as_str()).to_owned();
                let details_line = pkg.map(transactions::format_details);
                body = body
                    .child(text("description", Role::Label, description))
                    .child(text("version", Role::Label, format!("Version {version}")))
                    .child(text(
                        "installed-version",
                        Role::Label,
                        installed_version
                            .as_ref()
                            .map_or_else(|| "Available to install".into(), |v| format!("Installed {v}")),
                    ));
                let mut actions = div().flex().gap(px(8.)).child(self.workflow_button(
                    "back-search".into(),
                    "Repositories",
                    true,
                    w,
                    cx,
                    Self::repository,
                ));
                if self.workflow.error.is_some() {
                    actions = actions.child(self.workflow_button(
                        "retry-details".into(),
                        "Retry",
                        true,
                        w,
                        cx,
                        move |app, _, cx| app.details(hit.clone(), cx),
                    ));
                } else if self.workflow.pending {
                    body = body.child(text("details-loading", Role::Status, "Reading package details…"));
                } else if let Some(details_line) = details_line {
                    body = body.child(text("details", Role::Label, details_line));
                    if installed_version.as_ref() != Some(&version) {
                        let label = if installed_version.is_some() {
                            "Preview update"
                        } else {
                            "Preview install"
                        };
                        let op = Operation::Install(format!("{name}-{version}"));
                        actions = actions.child(self.workflow_button(
                            "preview-install".into(),
                            label,
                            true,
                            w,
                            cx,
                            move |app, _, cx| app.preview(op.clone(), cx),
                        ));
                    }
                }
                body.child(actions)
            }
            Page::Preview(op) => {
                if self.workflow.pending {
                    return body.child(text("progress", Role::Status, "Calculating transaction…"));
                }
                if self.workflow.error.is_some() {
                    return body.child(self.workflow_button(
                        "retry-preview".into(),
                        "Retry",
                        true,
                        w,
                        cx,
                        move |app, _, cx| app.preview(op.clone(), cx),
                    ));
                }
                if let Some(plan) = &self.workflow.preview {
                    if plan.rows.is_empty() {
                        return body.child(text("progress", Role::Status, "No package changes available."));
                    }
                    body = body.child(text(
                        "transaction-size",
                        Role::Label,
                        format!(
                            "Remote archives up to {} bytes   ·   Installed size change {:+} bytes",
                            plan.download, plan.disk_change
                        ),
                    ));
                    let entity = cx.entity();
                    body = body.child(
                        uniform_list("transaction-rows", plan.rows.len(), move |range, _, cx| {
                            let flow = &entity.read(cx).workflow;
                            range
                                .filter_map(|i| {
                                    let row = flow.preview.as_ref()?.rows.get(i)?;
                                    Some(
                                        text(("transaction", i), Role::Label, row.clone())
                                            .h(p.grow(28.))
                                            .font(p.mono.font())
                                            .text_size(p.mono.px(14.)),
                                    )
                                })
                                .collect::<Vec<_>>()
                        })
                        .w_full()
                        .flex_1()
                        .min_h_0(),
                    );
                    let action_label = match &op {
                        Operation::Install(_) => "Install",
                        Operation::Remove(_) => "Remove",
                    };
                    body = body
                        .child(text(
                            "progress",
                            Role::Status,
                            "Review the list above and confirm in Fulcrum's ask.",
                        ))
                        .child(self.workflow_button(
                            "continue".into(),
                            action_label,
                            true,
                            w,
                            cx,
                            move |app, _, cx| app.apply(op.clone(), cx),
                        ));
                }
                body
            }
            Page::Executing | Page::Finished(_) => {
                if let Page::Finished(op) = &page
                    && self.workflow.error.is_some()
                {
                    let op = op.clone();
                    body = body.child(self.workflow_button(
                        "retry-apply".into(),
                        "Review again",
                        true,
                        w,
                        cx,
                        move |app, _, cx| app.preview(op.clone(), cx),
                    ));
                }
                if matches!(page, Page::Executing) {
                    body = body.child(text(
                        "progress",
                        Role::Status,
                        "Confirm in Fulcrum's ask to run this transaction. Output streams below.",
                    ));
                }
                let log = self.workflow.output.iter().collect::<String>();
                body.child(
                    div()
                        .id("transaction-output")
                        .track_scroll(&self.workflow.output_scroll)
                        .overflow_y_scroll()
                        .p(px(8.))
                        .flex_1()
                        .min_h_0()
                        .bg(rgb(p.surface))
                        .font(p.mono.font())
                        .text_size(p.mono.px(14.))
                        .child(log),
                )
            }
            Page::VendorApps => {
                let available = self
                    .workflow
                    .vendor_checks
                    .values()
                    .filter(|c| c.status == VendorAppCheckStatus::Available)
                    .count();
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div().flex_1().child(
                                crowbar_ui::component_input(&self.workflow.vendor_input, w, cx)
                                    .aria_label("Filter vendor apps"),
                            ),
                        )
                        .child(self.workflow_button(
                            "vendor-refresh".into(),
                            if self.workflow.error.is_some() {
                                "Retry"
                            } else {
                                "Refresh"
                            },
                            !self.workflow.pending,
                            w,
                            cx,
                            |app, _, cx| {
                                app.workflow.vendor_checks_stale = true;
                                app.load_vendor_apps(cx);
                            },
                        )),
                );
                let installed_count = self.workflow.vendor_apps.iter().filter(|a| a.installed).count();
                let summary = if self.workflow.pending {
                    "Reading vendor apps…".into()
                } else if self.workflow.vendor_checking {
                    "Checking vendors for updates…".into()
                } else if available > 0 && self.workflow.vendor_visible.len() == self.workflow.vendor_apps.len() {
                    format!(
                        "{} with an update available ({} vendor apps, {} installed)",
                        if available == 1 {
                            "1 app".to_string()
                        } else {
                            format!("{available} apps")
                        },
                        self.workflow.vendor_apps.len(),
                        installed_count
                    )
                } else if self.workflow.vendor_apps.is_empty() {
                    "No vendor-app recipes found.".into()
                } else if self.workflow.vendor_visible.is_empty() {
                    "No matching vendor apps.".into()
                } else {
                    format!(
                        "Showing {} of {} vendor apps ({} installed)",
                        self.workflow.vendor_visible.len(),
                        self.workflow.vendor_apps.len(),
                        installed_count
                    )
                };
                body = body.child(
                    text("vendor-state", Role::Status, summary)
                        .text_size(p.interface.px(14.))
                        .text_color(rgb(p.muted)),
                );
                if !self.workflow.vendor_warnings.is_empty() {
                    let warnings = self.workflow.vendor_warnings.join(" · ");
                    body = body.child(
                        div()
                            .id("vendor-warnings")
                            .role(Role::Alert)
                            .aria_label(diagnostic(&warnings, "Vendor app warning."))
                            .text_size(p.interface.px(12.))
                            .text_color(rgb(p.danger))
                            .child(warnings),
                    );
                }
                let entity = cx.entity();
                body.child(
                    uniform_list(
                        "vendor-app-rows",
                        self.workflow.vendor_visible.len(),
                        move |range, w, cx| {
                            entity.update(cx, |app, cx| {
                                range
                                    .map(|i| {
                                        let row = app.workflow.vendor_apps[app.workflow.vendor_visible[i]].clone();
                                        let name = row.name.clone();
                                        let label = vendor_label(&row);
                                        let detail_name = name.clone();
                                        let op_name = name.clone();
                                        let badge = match row.source.as_str() {
                                            "person" => "Custom",
                                            "missing" => "No recipe",
                                            "refused" => "Recipe refused",
                                            _ => "Shipped",
                                        };
                                        let meta = [
                                            Some(badge),
                                            row.replaces_shipped.then_some("Replaces CrowbarOS's recipe"),
                                            row.needs_root.then_some("May ask for root"),
                                        ]
                                        .into_iter()
                                        .flatten()
                                        .collect::<Vec<_>>()
                                        .join(" · ");
                                        let line = if row.description.is_empty() {
                                            meta.clone()
                                        } else {
                                            format!("{meta} · {}", row.description)
                                        };
                                        let file = (row.source != "shipped").then(|| format!("({name})"));
                                        let check =
                                            app.workflow.vendor_checks.get(&name).filter(|c| {
                                                row.installed && c.status == VendorAppCheckStatus::Available
                                            });
                                        let state = match check {
                                            Some(check) => update_label(check),
                                            None if row.installed => match &row.version {
                                                Some(v) => format!("Installed {v}"),
                                                None => "Installed".into(),
                                            },
                                            None => "Available".into(),
                                        };
                                        let update_name = check.map(|_| name.clone());
                                        let action_label = if row.installed { "Remove…" } else { "Install" };
                                        let action_name = if row.installed {
                                            format!("Remove {label}…")
                                        } else {
                                            format!("Install {label}")
                                        };
                                        let can_act =
                                            !app.workflow.pending && (row.installed || usable_recipe(&row.source));
                                        let is_installed = row.installed;
                                        div()
                                            .id(("vendor", app.workflow.vendor_visible[i]))
                                            .role(Role::Group)
                                            .aria_label(format!("{label} · {} · {meta} · {state}", row.description))
                                            .h(p.grow(68.))
                                            .w_full()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .border_b_1()
                                            .border_color(rgb(p.line))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .child(
                                                        div()
                                                            .debug_selector(|| format!("vendor-name {name}"))
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(4.))
                                                            .overflow_hidden()
                                                            .child(div().truncate().child(row.title.clone()))
                                                            .when_some(file, |line, file| {
                                                                line.child(
                                                                    div()
                                                                        .debug_selector(|| {
                                                                            format!("vendor-file {name}")
                                                                        })
                                                                        .flex_none()
                                                                        .max_w(gpui::relative(0.65))
                                                                        .truncate()
                                                                        .text_size(p.interface.px(14.))
                                                                        .child(file),
                                                                )
                                                            }),
                                                    )
                                                    .child(
                                                        div()
                                                            .truncate()
                                                            .text_size(p.interface.px(14.))
                                                            .text_color(rgb(p.muted))
                                                            .child(line),
                                                    ),
                                            )
                                            .child(div().font(p.mono.font()).text_size(p.mono.px(12.)).child(state))
                                            .when_some(update_name, |row, update_name| {
                                                row.child(
                                                    app.workflow_button(
                                                        format!("vendor-update-{name}-{i}"),
                                                        "Update",
                                                        !app.workflow.pending,
                                                        w,
                                                        cx,
                                                        move |app, w, cx| {
                                                            app.run_vendor_op(
                                                                VendorOperation::Update(update_name.clone()),
                                                                w,
                                                                cx,
                                                            );
                                                        },
                                                    )
                                                    .aria_label(format!("Update {label}")),
                                                )
                                            })
                                            .child(
                                                app.workflow_button(
                                                    format!("vendor-details-{name}-{i}"),
                                                    "Details",
                                                    true,
                                                    w,
                                                    cx,
                                                    move |app, w, cx| app.vendor_details(detail_name.clone(), w, cx),
                                                )
                                                .aria_label(format!("Details for {label}")),
                                            )
                                            .child(
                                                app.workflow_button(
                                                    format!("vendor-act-{name}-{i}"),
                                                    action_label,
                                                    can_act,
                                                    w,
                                                    cx,
                                                    move |app, w, cx| {
                                                        if is_installed {
                                                            // Open Details before removing so one stray list click cannot uninstall immediately.
                                                            app.vendor_details(op_name.clone(), w, cx);
                                                        } else {
                                                            app.run_vendor_op(
                                                                VendorOperation::Install(op_name.clone()),
                                                                w,
                                                                cx,
                                                            );
                                                        }
                                                    },
                                                )
                                                .aria_label(action_name),
                                            )
                                    })
                                    .collect::<Vec<_>>()
                            })
                        },
                    )
                    .track_scroll(&self.workflow.vendor_scroll)
                    .w_full()
                    .flex_1()
                    .min_h_0(),
                )
            }
            Page::VendorDetails(name) => {
                let mut actions = div().flex().gap(px(8.)).child(self.workflow_button(
                    "back-vendor-apps".into(),
                    "Vendor apps",
                    true,
                    w,
                    cx,
                    Self::vendor_apps,
                ));
                if self.workflow.pending {
                    body = body.child(text("progress", Role::Status, "Reading vendor app details…"));
                } else if self.workflow.error.is_some() {
                    let retry_name = name.clone();
                    actions = actions.child(self.workflow_button(
                        "retry-vendor-details".into(),
                        "Retry",
                        true,
                        w,
                        cx,
                        move |app, w, cx| app.vendor_details(retry_name.clone(), w, cx),
                    ));
                } else if let Some(details) = self.workflow.vendor_details.clone() {
                    if !details.description.is_empty() {
                        body = body.child(text("vendor-description", Role::Label, details.description.clone()));
                    }
                    let origin = details.origin.as_deref().unwrap_or("Unknown");
                    let source = match details.source.as_str() {
                        "person" if details.replaces_shipped => "Your recipe (replaces CrowbarOS's)",
                        "person" => "Your recipe",
                        "missing" => "Recipe missing",
                        "refused" => "Recipe refused",
                        _ => "CrowbarOS recipe",
                    };
                    let facts: Vec<String> = [
                        Some(format!("Recipe {name}")),
                        details.format.as_deref().map(|format| format!("Format {format}")),
                        Some(format!("Source {source}")),
                    ]
                    .into_iter()
                    .flatten()
                    .collect();
                    if let Some(error) = &details.recipe_error {
                        body = body.child(
                            text("vendor-recipe-error", Role::Alert, recipe_warning(error))
                                .aria_label(recipe_warning(&diagnostic(error, "The recipe is refused.")))
                                .text_color(rgb(p.danger)),
                        );
                    }
                    body = body
                        .child(text("vendor-format", Role::Label, facts.join("   ·   ")))
                        .child(format!("Origin {origin}"))
                        .child(text(
                            "vendor-version",
                            Role::Label,
                            if details.installed {
                                match &details.version {
                                    Some(v) => format!("Installed {v}"),
                                    None => "Installed".into(),
                                }
                            } else {
                                "Available to install".into()
                            },
                        ));
                    if let Some(check) = self
                        .workflow
                        .vendor_checks
                        .get(name.as_str())
                        .filter(|c| details.installed && c.status == VendorAppCheckStatus::Available)
                    {
                        body = body.child(text("available-update", Role::Label, update_label(check)));
                        if !check.running.is_empty() {
                            body = body.child(text(
                                "running-warning",
                                Role::Alert,
                                running_warning(&self.vendor_label(&name, cx), check),
                            ));
                        }
                    }
                    if let Some(updates_itself) = details.updates_itself {
                        body = body.child(text(
                            "vendor-updates",
                            Role::Label,
                            if updates_itself {
                                "Updates itself once installed."
                            } else {
                                "Updated through Vendor apps."
                            },
                        ));
                    }
                    if details.needs_root {
                        let root = root_text(&details);
                        body = body.child(
                            div()
                                .p(px(8.))
                                .bg(rgb(p.surface))
                                .font(p.mono.font())
                                .text_size(p.mono.px(12.))
                                .id("vendor-root")
                                .role(Role::Label)
                                .aria_label(root.clone())
                                .child(root),
                        );
                    }
                    if usable_recipe(&details.source) {
                        let install_name = name.clone();
                        let label = if details.installed { "Reinstall" } else { "Install" };
                        actions = actions.child(self.workflow_button(
                            "vendor-detail-install".into(),
                            label,
                            true,
                            w,
                            cx,
                            move |app, w, cx| app.run_vendor_op(VendorOperation::Install(install_name.clone()), w, cx),
                        ));
                    }
                    if details.installed && details.updates_itself == Some(false) && usable_recipe(&details.source) {
                        let update_name = name.clone();
                        actions = actions.child(self.workflow_button(
                            "vendor-detail-update".into(),
                            "Update",
                            true,
                            w,
                            cx,
                            move |app, w, cx| app.run_vendor_op(VendorOperation::Update(update_name.clone()), w, cx),
                        ));
                    }
                    if details.installed {
                        let remove_name = name.clone();
                        actions = actions.child(self.workflow_button(
                            "vendor-detail-remove".into(),
                            "Remove",
                            true,
                            w,
                            cx,
                            move |app, w, cx| app.run_vendor_op(VendorOperation::Remove(remove_name.clone()), w, cx),
                        ));
                    }
                }
                body.child(actions)
            }
            Page::VendorExecuting(_) | Page::VendorFinished(_) => {
                if matches!(page, Page::VendorExecuting(_)) {
                    body = body.child(text("vendor-progress", Role::Status,
                        "Running vendor app action. If this recipe declares root acts, confirm in Fulcrum's ask. Output streams below.",
                    ));
                } else {
                    body = body.child(div().flex().gap(px(8.)).child(self.workflow_button(
                        "back-vendor-apps-done".into(),
                        "Vendor apps",
                        true,
                        w,
                        cx,
                        Self::vendor_apps,
                    )));
                }
                let log = self.workflow.output.iter().collect::<String>();
                body.child(
                    div()
                        .id("vendor-output")
                        .track_scroll(&self.workflow.output_scroll)
                        .overflow_y_scroll()
                        .p(px(8.))
                        .flex_1()
                        .min_h_0()
                        .bg(rgb(p.surface))
                        .font(p.mono.font())
                        .text_size(p.mono.px(14.))
                        .child(log),
                )
            }
            Page::Installed => unreachable!(),
        }
    }
}

fn vendor_label(app: &VendorAppSummary) -> String {
    crowbar_actions::vendor_apps::label(&app.title, &app.name, app.source == "shipped")
}

fn usable_recipe(source: &str) -> bool {
    !matches!(source, "missing" | "refused")
}

fn recipe_warning(error: &str) -> String {
    format!("Until its recipe is corrected, this app can only be removed: {error}")
}

fn root_text(details: &VendorAppDetails) -> String {
    let packages = details.root_packages.join(", ");
    if details.root_install.is_empty() && details.root_remove.is_empty() {
        return format!("Asks for root once if any of these Void packages are missing:\n  {packages}");
    }
    let mut lines = vec!["Requires root via Base's root helper behind one Fulcrum ask:".to_string()];
    if !packages.is_empty() {
        lines.push(format!("  Void packages, if missing: {packages}"));
    }
    for (when, commands) in [("Install", &details.root_install), ("Remove", &details.root_remove)] {
        for cmd in commands {
            lines.push(format!("  {when}: {} (in {})", cmd.argv.join(" "), cmd.cwd));
        }
    }
    lines.join("\n")
}

/// What a row and the details say of an update available.
fn update_label(check: &VendorAppCheckItem) -> String {
    let release = check.release.as_deref().unwrap_or("A newer release");
    let running = if check.running.is_empty() { "" } else { " · running" };
    match &check.version {
        Some(version) => format!("{release} available · {version} installed{running}"),
        None => format!("{release} available{running}"),
    }
}

/// What the details say of an app that runs while an update is available.
fn running_warning(name: &str, check: &VendorAppCheckItem) -> String {
    let pids: Vec<String> = check.running.iter().map(|p| p.pid.to_string()).collect();
    format!(
        "{name} is running now (process {}). Updating replaces its program; restart it afterwards.",
        pids.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_actions::vendor_apps::VendorAppProcess;

    fn check(version: Option<&str>, running: &[u32]) -> VendorAppCheckItem {
        VendorAppCheckItem {
            name: "codex".into(),
            label: "Codex".into(),
            status: VendorAppCheckStatus::Available,
            release: Some("rust-v0.2.0".into()),
            version: version.map(str::to_string),
            message: None,
            download: None,
            running: running
                .iter()
                .map(|pid| VendorAppProcess {
                    pid: *pid,
                    command: "codex".into(),
                })
                .collect(),
        }
    }

    #[test]
    fn an_update_says_the_release_the_version_installed_and_whether_the_app_runs() {
        assert_eq!(
            update_label(&check(Some("codex-cli 0.1.0"), &[])),
            "rust-v0.2.0 available · codex-cli 0.1.0 installed"
        );
        assert_eq!(update_label(&check(None, &[7])), "rust-v0.2.0 available · running");
        assert_eq!(
            running_warning("codex", &check(None, &[7, 9])),
            "codex is running now (process 7, 9). Updating replaces its program; restart it afterwards."
        );
    }
}

#[cfg(test)]
pub(crate) mod tree_tests;
