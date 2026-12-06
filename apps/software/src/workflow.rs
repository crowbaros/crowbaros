// SPDX-License-Identifier: MIT
use super::*;
use crowbaros_software::transactions::{self, Operation, Preview, SearchHit, SoftwarePackage};
use std::collections::VecDeque;

#[derive(Clone)]
pub(super) enum Page {
    Installed,
    Repository,
    Details(SearchHit),
    Preview(Operation),
    Executing,
    Finished(Operation),
}

pub(super) struct Workflow {
    pub page: Page,
    input: Entity<InputState>,
    _submit: Subscription,
    pub buttons: FocusPool<String>,
    results: Vec<SearchHit>,
    query: String,
    searched: bool,
    pending: bool,
    generation: u64,
    error: Option<String>,
    details: Option<SoftwarePackage>,
    preview: Option<Preview>,
    output: VecDeque<char>,
    output_scroll: gpui::ScrollHandle,
    repository_scroll: UniformListScrollHandle,
}

impl Workflow {
    pub fn new(w: &mut Window, cx: &mut Context<Packages>) -> Self {
        let input = cx.new(|cx| InputState::new(w, cx).placeholder("Search package names and descriptions"));
        let submit = cx.subscribe(&input, |app, _, event, cx| {
            if matches!(app.workflow.page, Page::Repository) && matches!(event, InputEvent::PressEnter { .. }) {
                app.search_repository(cx);
            }
        });
        Self {
            page: Page::Installed,
            input,
            _submit: submit,
            buttons: FocusPool::new(),
            results: vec![],
            query: String::new(),
            searched: false,
            pending: false,
            generation: 0,
            error: None,
            details: None,
            preview: None,
            output: VecDeque::new(),
            output_scroll: gpui::ScrollHandle::new(),
            repository_scroll: UniformListScrollHandle::default(),
        }
    }

    fn start(&mut self, page: Page) -> u64 {
        self.page = page;
        self.pending = true;
        self.error = None;
        self.details = None;
        self.preview = None;
        self.generation += 1;
        self.generation
    }
}

impl Packages {
    // All read-only requests may be abandoned. A reply can only update the
    // page that requested it, including when the same query is submitted twice.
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

    pub fn repository(&mut self, w: &mut Window, cx: &mut Context<Self>) {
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

    pub fn preview(&mut self, op: Operation, cx: &mut Context<Self>) {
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
                    let log = &mut app.workflow.output;
                    log.extend(
                        chunk
                            .chars()
                            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t' | '\r'))
                            .map(|c| if c == '\r' { '\n' } else { c }),
                    );
                    log.drain(..log.len().saturating_sub(16_384));
                    app.workflow.output_scroll.scroll_to_bottom();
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

    pub fn focus_search(&self, w: &mut Window, cx: &mut Context<Self>) {
        match self.workflow.page {
            Page::Installed => self.input.read(cx).focus_handle(cx).focus(w, cx),
            Page::Repository => self.workflow.input.read(cx).focus_handle(cx).focus(w, cx),
            _ => (),
        }
    }

    fn return_installed(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.workflow.start(Page::Installed);
        self.workflow.pending = false;
        self.focus_search(w, cx);
        cx.notify();
    }

    pub fn workflow_button(
        &mut self,
        id: String,
        label: &'static str,
        enabled: bool,
        w: &Window,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let handle = self.workflow.buttons.handle(id.clone(), cx);
        let entity = cx.weak_entity();
        action_button(
            gpui::SharedString::from(id),
            &handle,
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

    pub fn workflow_body(&mut self, w: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let page = self.workflow.page.clone();
        let p = self.palette;
        let title = match &page {
            Page::Repository => "Repositories".into(),
            Page::Details(hit) => hit.name.clone(),
            Page::Preview(op) => op.title(),
            Page::Executing => "Transaction in progress".into(),
            Page::Finished(_) => "Transaction output".into(),
            Page::Installed => unreachable!(),
        };
        let mut header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(div().text_xl().child(title));
        if !matches!(page, Page::Executing) {
            header = header.child(
                self.workflow_button("installed".into(), "Installed", true, w, cx, |app, w, cx| {
                    app.return_installed(w, cx)
                }),
            );
        }
        let mut body = div().flex().flex_col().flex_1().min_h_0().gap_2().p_4().child(header);
        if let Some(error) = &self.workflow.error {
            body = body.child(
                div()
                    .id("xbps-error")
                    .max_h(px(180.))
                    .overflow_y_scroll()
                    .text_color(rgb(p.danger))
                    .child(error.clone()),
            );
        }
        match page {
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
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .child(crowbar_ui::component_input(&self.workflow.input, w, cx)),
                        )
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
                body.child(div().text_sm().child(message)).child(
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
                                            .map(|v| format!("Installed {v}"))
                                            .unwrap_or_else(|| "Available".into());
                                        div()
                                            .h(px(64.))
                                            .w_full()
                                            .flex()
                                            .items_center()
                                            .gap_2()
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
                                                            .text_sm()
                                                            .text_color(rgb(p.muted))
                                                            .child(hit.description.clone()),
                                                    ),
                                            )
                                            .child(div().text_sm().child(state))
                                            .child(app.workflow_button(
                                                format!("details-{id}-{i}"),
                                                "Details",
                                                true,
                                                w,
                                                cx,
                                                move |app, _, cx| app.details(hit.clone(), cx),
                                            ))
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
                    .map(|d| d.installed_version.as_deref())
                    .unwrap_or(hit.installed_version.as_deref())
                    .map(str::to_owned);
                let name = pkg.map_or(hit.name.as_str(), |d| d.name.as_str()).to_owned();
                let details_line = pkg.map(transactions::format_details);
                body = body.child(description).child(format!("Version {version}")).child(
                    installed_version
                        .as_ref()
                        .map(|v| format!("Installed {v}"))
                        .unwrap_or_else(|| "Available to install".into()),
                );
                let mut actions = div().flex().gap_2().child(self.workflow_button(
                    "back-search".into(),
                    "Repositories",
                    true,
                    w,
                    cx,
                    |app, w, cx| app.repository(w, cx),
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
                    body = body.child("Reading package details…");
                } else if let Some(details_line) = details_line {
                    body = body.child(details_line);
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
                    return body.child("Calculating transaction…");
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
                        return body.child("No package changes available.");
                    }
                    body = body.child(format!(
                        "Remote archives up to {} bytes   ·   Installed size change {:+} bytes",
                        plan.download, plan.disk_change
                    ));
                    let entity = cx.entity();
                    body = body.child(
                        uniform_list("transaction-rows", plan.rows.len(), move |range, _, cx| {
                            let flow = &entity.read(cx).workflow;
                            range
                                .filter_map(|i| flow.preview.as_ref()?.rows.get(i))
                                .map(|row| div().h(px(28.)).font_family(FONT_MONO).text_sm().child(row.clone()))
                                .collect::<Vec<_>>()
                        })
                        .w_full()
                        .flex_1()
                        .min_h_0(),
                    );
                    let action_label = match &op {
                        Operation::Install(_) => "Install",
                        Operation::Remove(_) => "Remove",
                        Operation::Updates => "Apply updates",
                    };
                    body =
                        body.child("Review the list above and confirm in Fulcrum's ask.")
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
                    body = body.child("Confirm in Fulcrum's ask to run this transaction. Output streams below.");
                }
                let log = self.workflow.output.iter().collect::<String>();
                body.child(
                    div()
                        .id("transaction-output")
                        .track_scroll(&self.workflow.output_scroll)
                        .overflow_y_scroll()
                        .p_2()
                        .flex_1()
                        .min_h_0()
                        .bg(rgb(p.surface))
                        .font_family(FONT_MONO)
                        .text_sm()
                        .child(log),
                )
            }
            Page::Installed => unreachable!(),
        }
    }
}
