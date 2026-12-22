// SPDX-License-Identifier: MIT
use crowbar_ui::{
    ButtonVariant, FocusPool, Icon, UiPalette, WindowControlFocus, action_button, bootstrap_component_app, confirm_bar,
    watch_component_theme, window_controls,
};
use crowbaros_monitor::services::{self as service_actions, ServiceAct, ServiceState};
use crowbaros_monitor::{metrics::*, system::*};
use gpui::{
    App, Bounds, Context, Entity, FocusHandle, Focusable, KeyBinding, PathBuilder, Role, ScrollStrategy, Subscription,
    Task, UniformListScrollHandle, Window, WindowBounds, WindowOptions, actions, canvas, div, point, prelude::*, px,
    rgb, size, uniform_list,
};
use gpui_component::{
    Root,
    input::{InputEvent, InputState},
};
use std::{collections::BTreeMap, time::Duration};

actions!(
    monitor,
    [
        Overview, Processes, Services, Search, End, Force, Confirm, Dismiss, Next, Previous, Quit, Tab, BackTab
    ]
);
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Page {
    Overview,
    Processes,
    Services,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Control {
    Page(Page),
    Sort(Sort),
    End,
    Force,
    Confirm,
    Cancel,
    Close,
    /// Keyed by service-name hash so focus and clicks stay with the same service across list changes.
    Service(u64, ServiceAct),
}

struct Monitor {
    page: Page,
    palette: UiPalette,
    snapshot: Option<Snapshot>,
    error: Option<String>,
    message: String,
    histories: BTreeMap<String, History>,
    query: Entity<InputState>,
    rows: Vec<usize>,
    scroll: UniformListScrollHandle,
    sort: Sort,
    descending: bool,
    selected: Option<(u32, u64)>,
    confirmation: Option<Process>,
    busy: bool,
    service_busy: bool,
    focus: FocusHandle,
    window_controls_focus: WindowControlFocus,
    controls: FocusPool<Control>,
    _search: Subscription,
    _restore_focus: Subscription,
    _poll: Task<()>,
}
impl Monitor {
    fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let poll = cx.spawn_in(w, async move |this, cx| {
            let mut collector = Collector::new();
            loop {
                let Some(entity) = this.upgrade() else {
                    break;
                };
                let details = entity.read_with(cx, |m, _| m.page == Page::Services);
                drop(entity);
                let (next, result) = cx
                    .background_executor()
                    .spawn(async move {
                        let result = collector.sample(details);
                        (collector, result)
                    })
                    .await;
                collector = next;
                if this
                    .update(cx, |m, cx| {
                        m.receive(result, cx);
                    })
                    .is_err()
                {
                    break;
                }
                let active = cx.update(|w, _| w.is_window_active()).unwrap_or(false);
                // Inactive includes hidden workspaces. No frame loop or overlapping samples.
                cx.background_executor()
                    .timer(Duration::from_secs(if active { 1 } else { 5 }))
                    .await;
            }
        });
        Self::with_poll(w, cx, poll)
    }
    fn with_poll(w: &mut Window, cx: &mut Context<Self>, poll: Task<()>) -> Self {
        w.set_window_title("Monitor");
        let (_, palette) = watch_component_theme(cx, |this, _, palette, cx| {
            this.palette = palette;
            cx.notify();
        });
        let query = cx.new(|cx| InputState::new(w, cx).placeholder("Search by name, PID, or user"));
        let search = cx.subscribe(&query, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.refilter(cx);
                cx.notify();
            }
        });
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        Self {
            page: Page::Overview,
            palette,
            snapshot: None,
            error: None,
            message: String::new(),
            histories: BTreeMap::new(),
            query,
            rows: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            sort: Sort::Cpu,
            descending: true,
            selected: None,
            confirmation: None,
            busy: false,
            service_busy: false,
            focus,
            window_controls_focus: WindowControlFocus::new(cx),
            controls: FocusPool::new(),
            _search: search,
            _restore_focus: cx.on_focus_lost(w, |app, w, cx| w.focus(&app.focus, cx)),
            _poll: poll,
        }
    }
    fn refilter(&mut self, cx: &App) {
        self.rows = self.snapshot.as_ref().map_or_default(|s| {
            process_rows(
                &s.processes,
                self.query.read(cx).value().as_str(),
                self.sort,
                self.descending,
            )
        });
        if let Some(snapshot) = &self.snapshot
            && !self
                .rows
                .iter()
                .any(|i| Some((snapshot.processes[*i].pid, snapshot.processes[*i].start)) == self.selected)
        {
            self.selected = None;
        }
    }
    fn receive(&mut self, result: Result<Snapshot, String>, cx: &mut Context<Self>) {
        match result {
            Err(error) => {
                self.error = Some(error);
                for h in self.histories.values_mut() {
                    h.push(None);
                }
            }
            Ok(s) => {
                self.error = None;
                if std::env::var_os("CROWBAR_MONITOR_CHECK").is_some() {
                    eprintln!(
                        "MONITOR sample cpu={} memory={} processes={} details={}",
                        s.cpu.get("cpu").copied().flatten().is_some(),
                        s.memory.total > 0,
                        s.processes.len(),
                        !s.details.storage.is_empty()
                    );
                }
                let mut values = s.cpu.clone();
                values.insert("Memory".into(), Some(s.memory.used as f64));
                values.insert("Swap".into(), Some(s.memory.swap_used as f64));
                values.insert("Disk read".into(), s.disk_read);
                values.insert("Disk write".into(), s.disk_write);
                values.insert("Network received".into(), s.net_read);
                values.insert("Network sent".into(), s.net_write);
                for g in &s.gpus {
                    values.insert(format!("GPU {}", g.name), g.utilization);
                    values.insert(format!("VRAM {}", g.name), g.used.map(|v| v as f64));
                }
                self.histories.retain(|key, _| values.contains_key(key));
                for (key, value) in values {
                    self.histories
                        .entry(key)
                        .or_insert_with(|| History::new(60))
                        .push(value);
                }
                if self
                    .selected
                    .is_some_and(|id| !s.processes.iter().any(|p| (p.pid, p.start) == id))
                {
                    self.selected = None;
                }
                self.snapshot = Some(s);
                self.refilter(cx);
            }
        }
        cx.notify();
    }
    fn selection(&self) -> Option<&Process> {
        self.snapshot
            .as_ref()?
            .processes
            .iter()
            .find(|p| Some((p.pid, p.start)) == self.selected)
    }
    fn execute(&mut self, control: Control, w: &mut Window, cx: &mut Context<Self>) {
        if self.confirmation.is_some() && !matches!(control, Control::Confirm | Control::Cancel | Control::Close) {
            return;
        }
        match control {
            Control::Page(page) => {
                self.page = page;
                self.message.clear();
                self.focus.focus(w, cx);
            }
            Control::Sort(sort) => {
                if self.sort == sort {
                    self.descending = !self.descending;
                } else {
                    self.sort = sort;
                    self.descending = matches!(sort, Sort::Cpu | Sort::Memory);
                }
                self.refilter(cx);
            }
            Control::End => {
                if let Some(p) = self.selection().cloned() {
                    self.signal(p, Signal::Terminate, cx);
                }
            }
            Control::Force => {
                if !self.busy
                    && self.error.is_none()
                    && let Some(p) = self
                        .selection()
                        .filter(|p| can_signal(p, person_uid(), std::process::id()))
                        .cloned()
                {
                    self.message.clear();
                    self.confirmation = Some(p);
                    self.controls.handle(Control::Cancel, cx).focus(w, cx);
                }
            }
            Control::Confirm => {
                if self.error.is_none()
                    && !self.busy
                    && let Some(p) = self.confirmation.take()
                {
                    self.signal(p, Signal::Kill, cx);
                    self.focus.focus(w, cx);
                }
            }
            Control::Cancel => {
                self.confirmation = None;
                self.message.clear();
                self.focus.focus(w, cx);
            }
            Control::Close => w.remove_window(),
            Control::Service(key, act) => self.service_act(key, act, cx),
        }
        if std::env::var_os("CROWBAR_MONITOR_CHECK").is_some() {
            eprintln!(
                "MONITOR page={} confirmation={}",
                match self.page {
                    Page::Overview => "overview",
                    Page::Processes => "processes",
                    Page::Services => "services",
                },
                self.confirmation.is_some()
            );
        }
        cx.notify();
    }
    fn signal(&mut self, p: Process, signal: Signal, cx: &mut Context<Self>) {
        if self.error.is_some() || self.busy || !can_signal(&p, person_uid(), std::process::id()) {
            return;
        }
        let completed = format!(
            "{} sent to {} ({}). The process list will refresh.",
            match signal {
                Signal::Terminate => "SIGTERM",
                Signal::Kill => "SIGKILL",
            },
            p.name,
            p.pid
        );
        self.busy = true;
        self.message = format!("Sending signal to {} ({})…", p.name, p.pid);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { signal_process(&p, signal) })
                .await;
            let _ = this.update(cx, |m, cx| {
                m.busy = false;
                m.message = match result {
                    Ok(()) => completed,
                    Err(e) => e,
                };
                cx.notify();
            });
        })
        .detach();
    }
    fn service_act(&mut self, key: u64, act: ServiceAct, cx: &mut Context<Self>) {
        if self.service_busy {
            return;
        }
        let listed = self
            .snapshot
            .as_ref()
            .and_then(|s| s.details.services.as_ref().ok())
            .map_or_default(Vec::as_slice);
        let Some(name) = service_actions::clicked(listed, key, act).map(|s| s.name.clone()) else {
            return;
        };
        self.service_busy = true;
        self.message = service_actions::waiting(act, &name);
        cx.spawn(async move |this, cx| {
            let message = cx
                .background_executor()
                .spawn(async move { service_actions::run(act, &name) })
                .await;
            let _ = this.update(cx, |m, cx| {
                m.service_busy = false;
                m.message = message;
                cx.notify();
            });
        })
        .detach();
    }
    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.page != Page::Processes || self.confirmation.is_some() || self.rows.is_empty() {
            return;
        }
        if let Some(s) = &self.snapshot {
            let index = self
                .rows
                .iter()
                .position(|i| Some((s.processes[*i].pid, s.processes[*i].start)) == self.selected);
            let next = index.map_or(0, |i| {
                (i as isize + delta).clamp(0, self.rows.len() as isize - 1) as usize
            });
            let p = &s.processes[self.rows[next]];
            self.selected = Some((p.pid, p.start));
            self.scroll.scroll_to_item(next, ScrollStrategy::Top);
            cx.notify();
        }
    }
    fn control(
        &mut self,
        id: impl Into<gpui::ElementId>,
        label: impl Into<gpui::SharedString>,
        action: Control,
        enabled: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let enabled = enabled
            && (self.confirmation.is_none() || matches!(action, Control::Confirm | Control::Cancel | Control::Close));
        let focus = enabled.then(|| self.controls.handle(action, cx));
        let entity = cx.entity().downgrade();
        action_button(
            id,
            focus.as_ref(),
            label,
            self.palette,
            w,
            if matches!(action, Control::Page(page) if page == self.page) {
                ButtonVariant::Primary
            } else {
                ButtonVariant::Secondary
            },
            enabled,
            move |w, cx| {
                let _ = entity.update(cx, |m, cx| m.execute(action, w, cx));
            },
        )
        .when_some(
            match action {
                Control::Page(page) => Some(page == self.page),
                Control::Sort(sort) => Some(sort == self.sort),
                _ => None,
            },
            gpui::StatefulInteractiveElement::aria_selected,
        )
    }
    fn chart(&self, label: &str, key: &str, value: String, maximum: Option<f64>) -> gpui::Stateful<gpui::Div> {
        let p = self.palette;
        let values = self.histories.get(key).map_or_default(History::values);
        let scale = maximum
            .unwrap_or_else(|| values.iter().flatten().copied().fold(1., f64::max))
            .max(1.);
        div()
            .id(gpui::SharedString::from(format!("chart-{key}")))
            .role(Role::Image)
            .aria_label(format!("{label} {value}"))
            .flex()
            .flex_col()
            .gap(px(8.))
            .py(px(12.))
            .border_b_1()
            .border_color(rgb(p.line))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap(px(12.))
                    .child(label.to_string())
                    .child(div().font(p.mono.font()).text_size(p.mono.px(13.)).child(value)),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), w, _| {
                        let width: f32 = bounds.size.width.into();
                        let height: f32 = bounds.size.height.into();
                        let mut path = PathBuilder::stroke(px(1.5));
                        let mut connected = false;
                        let mut segments = 0;
                        for (i, v) in values.iter().enumerate() {
                            let Some(v) = v else {
                                connected = false;
                                continue;
                            };
                            let pt = bounds.origin
                                + point(
                                    px(i as f32 * width / 59.),
                                    px(height * (1. - (*v / scale).clamp(0., 1.) as f32)),
                                );
                            if connected {
                                path.line_to(pt);
                                segments += 1;
                            } else {
                                path.move_to(pt);
                            }
                            connected = true;
                        }
                        if segments > 0
                            && let Ok(path) = path.build()
                        {
                            w.paint_path(path, rgb(p.focus));
                        }
                    },
                )
                .w_full()
                .h(px(56.)),
            )
    }
    fn overview(&self) -> gpui::AnyElement {
        let mut body = div()
            .id("overview")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(8.));
        let Some(s) = &self.snapshot else {
            return body
                .child(status("loading", "Reading system metrics…"))
                .into_any_element();
        };
        body = body
            .child(div().text_size(self.palette.interface.px(28.)).child("Overview"))
            .child(
                div()
                    .text_color(rgb(self.palette.muted))
                    .child("Last 60 samples · 1 second active / 5 seconds inactive"),
            )
            .child(self.chart(
                "CPU · all cores",
                "cpu",
                percent(s.cpu.get("cpu").copied().flatten()),
                Some(100.),
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(12.))
                    .children(s.cores().map(|(name, value)| {
                        div()
                            .w(px(150.))
                            .child(self.chart(name, name, percent(value), Some(100.)))
                    })),
            );
        let pair = |left, right| {
            div()
                .flex()
                .gap(px(24.))
                .child(div().flex_1().min_w_0().child(left))
                .child(div().flex_1().min_w_0().child(right))
        };
        body = body.child(pair(
            self.chart(
                "Memory",
                "Memory",
                format!("{} / {}", bytes(s.memory.used as f64), bytes(s.memory.total as f64)),
                Some(s.memory.total as f64),
            ),
            self.chart(
                "Swap",
                "Swap",
                if s.memory.swap_total == 0 {
                    "Not configured".into()
                } else {
                    format!(
                        "{} / {}",
                        bytes(s.memory.swap_used as f64),
                        bytes(s.memory.swap_total as f64)
                    )
                },
                Some(s.memory.swap_total as f64),
            ),
        ));
        for ((left, left_value), (right, right_value)) in [
            (("Disk read", s.disk_read), ("Disk write", s.disk_write)),
            (("Network received", s.net_read), ("Network sent", s.net_write)),
        ] {
            body = body.child(pair(
                self.chart(left, left, throughput(left_value), None),
                self.chart(right, right, throughput(right_value), None),
            ));
        }
        if s.gpus.is_empty() {
            body = body.child(status("gpu-unavailable", "GPU metrics are not exposed by this system."));
        }
        for gpu in &s.gpus {
            let vram = match (gpu.used, gpu.total) {
                (Some(used), Some(total)) => format!("{} / {} VRAM", bytes(used as f64), bytes(total as f64)),
                _ => "VRAM unavailable".into(),
            };
            body = body.child(self.chart(
                &format!("GPU · {}", gpu.name),
                &format!("GPU {}", gpu.name),
                format!("{} · {vram}", percent(gpu.utilization)),
                Some(100.),
            ));
            if let Some(total) = gpu.total {
                body = body.child(self.chart(
                    &format!("VRAM · {}", gpu.name),
                    &format!("VRAM {}", gpu.name),
                    gpu.used.map_or_else(
                        || "Unavailable".into(),
                        |used| format!("{} / {}", bytes(used as f64), bytes(total as f64)),
                    ),
                    Some(total as f64),
                ));
            }
        }
        body.into_any_element()
    }
    fn processes(&mut self, w: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let p = self.palette;
        let column = process_column(p, w.viewport_size().width.into());
        let headers = [
            ("Name", Sort::Name),
            ("PID", Sort::Pid),
            ("User", Sort::User),
            ("CPU", Sort::Cpu),
            ("Memory", Sort::Memory),
            ("State", Sort::State),
        ];
        let mut header = div().flex().gap(px(4.));
        for (i, (name, sort)) in headers.into_iter().enumerate() {
            let (arrow, direction) = if self.descending {
                (Icon::ArrowDown, "descending")
            } else {
                (Icon::ArrowUp, "ascending")
            };
            header = header.child(
                div()
                    .when(i == 0, gpui::Styled::flex_1)
                    .when(i > 0, |d| d.w(column))
                    .child(
                        self.control(("sort", i), name, Control::Sort(sort), true, w, cx)
                            .w_full()
                            .px(px(4.))
                            .when(self.sort == sort, |button| {
                                button
                                    .aria_label(format!("{name} {direction}"))
                                    .gap(px(4.))
                                    .child(p.icon(arrow, p.text, 14.).flex_none())
                            }),
                    ),
            );
        }
        let entity = cx.entity();
        let list = uniform_list("process-list", self.rows.len(), move |range, _, cx| {
            entity.update(cx, |m, cx| {
                range
                    .filter_map(|row| {
                        let process = m.snapshot.as_ref()?.processes.get(*m.rows.get(row)?)?;
                        let id = (process.pid, process.start);
                        let selected = m.selected == Some(id);
                        let cpu = percent(process.cpu);
                        let memory = bytes(process.rss as f64);
                        Some(
                            div()
                                .id(("pid", process.pid as usize))
                                .role(Role::ListBoxOption)
                                .aria_label(format!(
                                    "{} ({}) · {} · CPU {cpu} · Memory {memory} · State {}",
                                    process.name, process.pid, process.user, process.state
                                ))
                                .aria_selected(selected)
                                .aria_disabled(m.confirmation.is_some())
                                .w_full()
                                .h(p.grow(36.))
                                .flex()
                                .items_center()
                                .gap(px(COLUMN_GAP))
                                .px(px(ROW_INSET))
                                .bg(rgb(if selected { p.surface } else { p.canvas }))
                                .border_b_1()
                                .border_color(rgb(p.line))
                                .when(selected, |d| d.border_1().border_color(rgb(p.focus)))
                                .cursor_pointer()
                                .hover(|d| d.bg(rgb(p.surface)))
                                .on_click(cx.listener(move |m, _, w, cx| {
                                    if m.confirmation.is_none() {
                                        m.selected = Some(id);
                                        m.focus.focus(w, cx);
                                        cx.notify();
                                    }
                                }))
                                .child(div().flex_1().min_w_0().truncate().child(process.name.clone()))
                                .children(
                                    [
                                        process.pid.to_string(),
                                        process.user.clone(),
                                        cpu,
                                        memory,
                                        process.state.clone(),
                                    ]
                                    .into_iter()
                                    .map(|v| {
                                        div()
                                            .w(column)
                                            .flex_shrink_0()
                                            .truncate()
                                            .font(p.mono.font())
                                            .text_size(p.mono.px(13.))
                                            .child(v)
                                    }),
                                ),
                        )
                    })
                    .collect::<Vec<_>>()
            })
        })
        .track_scroll(&self.scroll)
        .w_full()
        .flex_1()
        .min_h_0();
        let allowed = self.error.is_none()
            && !self.busy
            && self
                .selection()
                .is_some_and(|p| can_signal(p, person_uid(), std::process::id()));
        let end_btn = self.control("end-process", "End Process", Control::End, allowed, w, cx);
        let force_btn = self.control("force-quit", "Force Quit…", Control::Force, allowed, w, cx);
        div()
            .flex_1()
            .min_h_0()
            .p(px(PAGE_INSET))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().text_size(p.interface.px(28.)).child("Processes"))
            .child(
                crowbar_ui::component_input(&self.query, w, cx)
                    .aria_label("Search processes")
                    .disabled(self.confirmation.is_some()),
            )
            .child(
                status(
                    "process-count",
                    format!(
                        "{} processes · CPU uses 100% per core · ↑/↓ select · Ctrl+E end · Ctrl+K force quit",
                        self.rows.len()
                    ),
                )
                .text_color(rgb(p.muted)),
            )
            .child(header)
            .when(self.rows.is_empty(), |d| {
                d.child(status("no-processes", "No processes match your search."))
            })
            .child(
                div()
                    .id("processes")
                    .role(Role::ListBox)
                    .aria_label("Processes")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(list),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(end_btn)
                    .child(force_btn)
                    .child(status("process-owner", "Only your own processes can be ended.").text_color(rgb(p.muted))),
            )
            .into_any_element()
    }
    fn services(&mut self, w: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let p = self.palette;
        let d = self.snapshot.as_ref().map(|s| s.details.clone());
        let mut list = div().flex().flex_col();
        match d.as_ref().map(|d| d.services.as_deref()) {
            None | Some(Ok([])) => list = list.child(status("loading-services", "Reading services…")),
            Some(Err(e)) => {
                let error = format!("Service status unavailable: {e}");
                list = list.child(
                    div()
                        .id("service-error")
                        .role(Role::Alert)
                        .aria_label(error.clone())
                        .text_color(rgb(p.warning))
                        .child(error),
                );
            }
            Some(Ok(services)) => {
                for service in services {
                    list = list.child(self.service_row(service, w, cx));
                }
            }
        }
        let storage = d
            .as_ref()
            .map(|d| d.storage.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Reading storage…")
            .to_owned();
        div()
            .id("services")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(div().text_size(p.interface.px(28.)).child("Services & Storage"))
            .child(
                div().text_color(rgb(p.muted)).child(
                    "Each start, stop, or restart waits for your yes · storage and logs refresh every 10 seconds",
                ),
            )
            .child(div().text_size(p.interface.px(16.)).child("Root filesystem"))
            .child(
                div()
                    .id("storage")
                    .role(Role::Status)
                    .aria_label(format!("Root filesystem · {storage}"))
                    .font(p.mono.font())
                    .text_size(p.mono.px(13.))
                    .child(storage),
            )
            .child(div().text_size(p.interface.px(16.)).child("Runit services"))
            .child(list)
            .child(div().text_size(p.interface.px(16.)).child("Recent system logs"))
            .child(
                div()
                    .font(p.mono.font())
                    .text_size(p.mono.px(13.))
                    .child(d.as_ref().map_or_default(|d| {
                        if d.logs.is_empty() {
                            "No recent log lines.".into()
                        } else {
                            d.logs.clone()
                        }
                    })),
            )
            .into_any_element()
    }
    fn service_row(
        &mut self,
        service: &service_actions::Service,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let p = self.palette;
        let running = service.state == ServiceState::Run;
        let changeable = service_actions::can_change(&service.name);
        let mut buttons = div().flex().flex_shrink_0().gap(px(8.));
        for act in [ServiceAct::Start, ServiceAct::Stop, ServiceAct::Restart]
            .into_iter()
            .filter(|_| changeable)
        {
            let enabled = !self.service_busy && service_actions::offered(service, act);
            buttons = buttons.child(
                self.control(
                    gpui::ElementId::named_usize(format!("service-{}", service.name), act as usize),
                    service_actions::label(act),
                    Control::Service(service_actions::key(&service.name), act),
                    enabled,
                    w,
                    cx,
                )
                .aria_label(format!("{} {}", service_actions::label(act), service.name)),
            );
        }
        let state = service_actions::describe_state(service);
        let line = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .size(px(8.))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(rgb(match service.state {
                        ServiceState::Run => p.success,
                        ServiceState::Unknown => p.warning,
                        ServiceState::Down | ServiceState::Finish => p.muted,
                    })),
            )
            .child(
                div()
                    .w(p.grow(220.))
                    .flex_shrink_0()
                    .truncate()
                    .font(p.mono.font())
                    .text_size(p.mono.px(13.))
                    .child(service.name.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(if running { p.text } else { p.muted }))
                    .child(state.clone()),
            )
            .child(buttons);
        div()
            .id(gpui::SharedString::from(format!("service-{}", service.name)))
            .role(Role::Group)
            .aria_label(format!("{} · {state}", service.name))
            .flex()
            .flex_col()
            .gap(px(4.))
            .py(px(8.))
            .border_b_1()
            .border_color(rgb(p.line))
            .child(line)
            .when_some(service.kept_up.clone(), |d, what| {
                d.child(
                    div()
                        .pl(px(20.))
                        .text_size(p.interface.px(12.))
                        .text_color(rgb(p.muted))
                        .child(format!(
                            "Base keeps this up: it is {what}. It can be started here, never stopped or restarted."
                        )),
                )
            })
            .when(!changeable, |d| {
                d.child(
                    div()
                        .pl(px(20.))
                        .text_size(p.interface.px(12.))
                        .text_color(rgb(p.muted))
                        .child("Its name is not one the service actions take, so it cannot be changed here."),
                )
            })
    }
}
impl Focusable for Monitor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for Monitor {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let content = match self.page {
            Page::Overview => self.overview(),
            Page::Processes => self.processes(w, cx),
            Page::Services => self.services(w, cx),
        };
        let overview_btn = self.control("page-overview", "Overview", Control::Page(Page::Overview), true, w, cx);
        let processes_btn = self.control(
            "page-processes",
            "Processes",
            Control::Page(Page::Processes),
            true,
            w,
            cx,
        );
        let services_btn = self.control(
            "page-services",
            "Services & Storage",
            Control::Page(Page::Services),
            true,
            w,
            cx,
        );
        let mut root = div()
            .key_context("Monitor")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .font(p.interface.font())
            .text_size(p.interface.px(13.))
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .on_action(cx.listener(|m, _: &Overview, w, cx| m.execute(Control::Page(Page::Overview), w, cx)))
            .on_action(cx.listener(|m, _: &Processes, w, cx| m.execute(Control::Page(Page::Processes), w, cx)))
            .on_action(cx.listener(|m, _: &Services, w, cx| m.execute(Control::Page(Page::Services), w, cx)))
            .on_action(cx.listener(|m, _: &Search, w, cx| {
                if m.confirmation.is_none() {
                    m.page = Page::Processes;
                    m.message.clear();
                    m.query.read(cx).focus_handle(cx).focus(w, cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|m, _: &End, w, cx| m.execute(Control::End, w, cx)))
            .on_action(cx.listener(|m, _: &Force, w, cx| m.execute(Control::Force, w, cx)))
            .on_action(cx.listener(|m, _: &Confirm, w, cx| m.execute(Control::Confirm, w, cx)))
            .on_action(cx.listener(|m, _: &Dismiss, w, cx| m.execute(Control::Cancel, w, cx)))
            .on_action(cx.listener(|m, _: &Next, _, cx| m.move_selection(1, cx)))
            .on_action(cx.listener(|m, _: &Previous, _, cx| m.move_selection(-1, cx)))
            .on_action(cx.listener(|m, _: &Quit, w, cx| m.execute(Control::Close, w, cx)))
            .on_action(|_: &Tab, w, cx| w.focus_next(cx))
            .on_action(|_: &BackTab, w, cx| w.focus_prev(cx))
            .child(crowbar_ui::titlebar(
                "Monitor",
                window_controls(p, w, {
                    let entity = cx.weak_entity();
                    move |w, cx| {
                        let _ = entity.update(cx, |m, cx| m.execute(Control::Close, w, cx));
                    }
                })
                .focus(&self.window_controls_focus),
                p,
            ))
            .child(
                div()
                    .flex()
                    .px(px(24.))
                    .py(px(12.))
                    .gap(px(8.))
                    .border_b_1()
                    .border_color(rgb(p.line))
                    .child(overview_btn)
                    .child(processes_btn)
                    .child(services_btn),
            )
            .child(content);
        if let Some(process) = self.confirmation.clone() {
            let cancel_btn = self.control("confirm-cancel", "Cancel", Control::Cancel, true, w, cx);
            let confirm_btn = self.control(
                "confirm-kill",
                "Force Quit",
                Control::Confirm,
                !self.busy && self.error.is_none(),
                w,
                cx,
            );
            let question = format!(
                "Force quit {} ({})? Unsaved work may be lost.",
                process.name, process.pid
            );
            root = root.child(
                confirm_bar(question.clone(), p, cancel_btn, confirm_btn)
                    .id("force-question")
                    .role(Role::AlertDialog)
                    .aria_label(question)
                    .border_color(rgb(p.danger)),
            );
        }
        let status = footer_text(
            self.error.as_deref(),
            self.confirmation.is_some(),
            &self.message,
            self.snapshot.as_ref().map_or_default(|s| s.warnings.as_slice()),
        );
        root.child(
            crowbar_ui::status_footer(status.clone(), p)
                .id("monitor-status")
                .role(if self.error.is_some() {
                    Role::Alert
                } else {
                    Role::Status
                })
                .aria_label(status),
        )
    }
}
const MIN_WIDTH: f32 = 840.;
const PAGE_INSET: f32 = 24.;
const ROW_INSET: f32 = 8.;
const COLUMN_GAP: f32 = 4.;
const NAME_COLUMN: f32 = 160.;
const DETAIL_COLUMN: f32 = 100.;
const DETAIL_COLUMNS: f32 = 5.;

fn process_column(p: UiPalette, window: f32) -> gpui::Pixels {
    let beside = 2. * (PAGE_INSET + ROW_INSET) + DETAIL_COLUMNS * COLUMN_GAP + NAME_COLUMN;
    let room = ((window - beside) / DETAIL_COLUMNS).max(DETAIL_COLUMN);
    px(f32::from(p.grow(DETAIL_COLUMN)).min(room))
}

fn footer_text(error: Option<&str>, confirmation: bool, message: &str, warnings: &[String]) -> String {
    let mut status = if let Some(error) = error {
        format!("{error} Displaying the last sample; retrying automatically.")
    } else if confirmation {
        "Force Quit is awaiting confirmation. No SIGKILL signal has been sent.".into()
    } else if !message.is_empty() {
        message.to_string()
    } else {
        "Alt+1 Overview · Alt+2 Processes · Alt+3 Services & Storage · Ctrl+F Search".into()
    };
    if !warnings.is_empty() {
        status.push_str(" · ");
        status.push_str(&warnings.join(" · "));
    }
    status
}

fn status(id: &'static str, text: impl Into<gpui::SharedString>) -> gpui::Stateful<gpui::Div> {
    let text = text.into();
    div().id(id).role(Role::Status).aria_label(text.clone()).child(text)
}

fn percent(value: Option<f64>) -> String {
    value.map_or_else(|| "Unavailable".into(), |v| format!("{v:.1}%"))
}
fn throughput(value: Option<f64>) -> String {
    value.map_or_else(|| "Waiting for samples".into(), |v| format!("{}/s", bytes(v)))
}
fn init(cx: &mut App) {
    bootstrap_component_app(cx);
    cx.bind_keys([
        KeyBinding::new("alt-1", Overview, Some("Monitor")),
        KeyBinding::new("alt-2", Processes, Some("Monitor")),
        KeyBinding::new("alt-3", Services, Some("Monitor")),
        KeyBinding::new("ctrl-f", Search, Some("Monitor")),
        KeyBinding::new("ctrl-e", End, Some("Monitor")),
        KeyBinding::new("ctrl-k", Force, Some("Monitor")),
        KeyBinding::new("ctrl-enter", Confirm, Some("Monitor")),
        KeyBinding::new("escape", Dismiss, Some("Monitor")),
        KeyBinding::new("down", Next, Some("Monitor && !Input")),
        KeyBinding::new("up", Previous, Some("Monitor && !Input")),
        KeyBinding::new("ctrl-q", Quit, Some("Monitor")),
        KeyBinding::new("tab", Tab, Some("Monitor")),
        KeyBinding::new("shift-tab", BackTab, Some("Monitor")),
    ]);
}
fn main() -> std::process::ExitCode {
    if std::env::args().any(|a| a == "--sample") {
        let mut collector = Collector::new();
        return match collector.sample(true) {
            Ok(s) => match serde_json::to_string(&s) {
                Ok(json) => {
                    println!("{json}");
                    std::process::ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{e}");
                    std::process::ExitCode::FAILURE
                }
            },
            Err(e) => {
                eprintln!("{e}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    gpui_platform::application()
        .with_assets(gpui_kit_assets::Assets)
        .run(crowbar_ui::with_user_theme(|cx| {
            init(cx);
            let bounds = Bounds::centered(None, size(px(1000.), px(760.)), cx);
            #[expect(clippy::expect_used, reason = "startup window creation cannot recover on failure")]
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(MIN_WIDTH), px(560.))),
                    app_id: Some("com.crowbaros.Monitor".into()),
                    ..Default::default()
                },
                |w, cx| {
                    let monitor = cx.new(|cx| Monitor::new(w, cx));
                    cx.new(|cx| Root::new(monitor, w, cx))
                },
            )
            .expect("open Monitor window");
        }));
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::{
        COLUMN_GAP, DETAIL_COLUMN, DETAIL_COLUMNS, MIN_WIDTH, NAME_COLUMN, PAGE_INSET, ROW_INSET, footer_text,
        process_column,
    };
    use crowbar_ui::UiPalette;
    use gpui::px;
    #[test]
    fn pending_confirmation_does_not_repeat_a_completed_signal_notice() {
        let status = footer_text(None, true, "Signal sent. The process list will refresh.", &[]);
        assert!(status.contains("awaiting confirmation"));
        assert!(!status.contains("Signal sent."));
    }
    #[test]
    fn process_columns_grow_with_the_text_size_and_leave_the_name_its_width() {
        use crowbar_ui::crowbar_theme::typography::TextSize;

        for size in TextSize::STOPS {
            let p = UiPalette::default().with_text_size(size);
            let widest = p.grow(DETAIL_COLUMN);
            for step in 0_u16..=300 {
                let window = MIN_WIDTH + 4. * f32::from(step);
                let column = process_column(p, window);
                let at = format!("{} px text in {window} px", size.px());
                assert!(column >= px(DETAIL_COLUMN) && column <= widest, "{at}: {column:?}");
                let name = window - 2. * (PAGE_INSET + ROW_INSET) - DETAIL_COLUMNS * (f32::from(column) + COLUMN_GAP);
                assert!(name >= NAME_COLUMN - 0.01, "{at}: {name}");
            }
            assert_eq!(process_column(p, 2040.), widest, "{} px", size.px());
        }
    }

    #[test]
    fn metric_warnings_remain_visible_beside_feedback_and_errors() {
        let warnings = vec!["Network throughput unavailable".into()];
        for (error, confirmation) in [(None, false), (None, true), (Some("CPU metrics unavailable"), false)] {
            let status = footer_text(error, confirmation, "SIGTERM sent to example (42).", &warnings);
            assert!(status.contains("Network throughput unavailable"));
            if error.is_some() {
                assert!(!status.contains("SIGTERM sent"));
            }
        }
    }
}

#[cfg(test)]
mod tree_tests;
