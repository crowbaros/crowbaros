// SPDX-License-Identifier: MIT
mod activation;
mod model;

use crowbar_protocol::transfer::{self, Event, Reply, Request};
use crowbar_ui::{
    ButtonVariant, FocusPool, TextInput, TextInputEvent, TextInputStyle, UiPalette, WindowControlFocus, action_button,
    bind_activate, bind_text_input_keys, bootstrap_app, toggle_pill, watch_user_palette, window_controls,
};
use gpui::{
    App, Bounds, Context, Entity, FocusHandle, Focusable, KeyBinding, SharedString, Subscription, Task, Window,
    WindowBounds, WindowOptions, actions, div, prelude::*, px, relative, rgb, size,
};
use model::{IncomingDecision, Page, TransferModel, unix_now};
use std::path::{Path, PathBuf};
use std::time::Duration;

actions!(
    transfer,
    [
        Send, Refresh, Pick, Accept, Trust, Decline, Copy, Open, AskAgent, Cancel, Settings, Recent, Quit, Tab, BackTab
    ]
);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Control {
    Page(Page),
    Refresh,
    PickFiles,
    PickFolders,
    Send,
    Accept(String),
    Trust(String),
    Decline(String),
    Copy(String),
    Open(String),
    AskAgent(String),
    Cancel(String),
    Discoverable,
    SaveSettings,
    Revoke(String),
    Close,
}

fn control_id(control: &Control) -> String {
    format!("transfer-action-{control:?}")
}

enum Message {
    Status(Result<Reply, String>),
    Event(Result<Event, String>),
    Picked(Result<Vec<PathBuf>, String>),
    Reconnect,
}

struct TransferApp {
    model: TransferModel,
    palette: UiPalette,
    focus: FocusHandle,
    window_controls_focus: WindowControlFocus,
    controls: FocusPool<Control>,
    snippet: Entity<TextInput>,
    alias: Entity<TextInput>,
    download_dir: Entity<TextInput>,
    _snippet_sub: Subscription,
    _alias_sub: Subscription,
    _download_sub: Subscription,
    _events: Task<()>,
    _expiry: Task<()>,
    _initial_paths: Vec<PathBuf>,
    trust_pending: Option<String>,
}

impl TransferApp {
    fn new(initial_paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        window.set_window_title("Transfer");
        let palette = watch_user_palette(cx, |this, next, cx| {
            this.palette = next;
            for field in [&this.snippet, &this.alias, &this.download_dir] {
                field.update(cx, |input, _| input.palette = next);
            }
            cx.notify();
        });
        let snippet = cx.new(|cx| {
            TextInput::new("Text or URL to send", transfer::MAX_TEXT, cx)
                .with_style(TextInputStyle::Field)
                .with_aria_label("Text or URL to send")
        });
        let alias = cx.new(|cx| {
            TextInput::new("Device name", transfer::MAX_ALIAS, cx)
                .with_style(TextInputStyle::Field)
                .with_aria_label("Device display name")
        });
        let download_dir = cx.new(|cx| {
            TextInput::new("Download folder", transfer::MAX_PATH, cx)
                .with_style(TextInputStyle::Field)
                .with_aria_label("Download folder")
        });
        for field in [&snippet, &alias, &download_dir] {
            field.update(cx, |input, _| input.palette = palette);
        }
        let snippet_sub = cx.subscribe(&snippet, |this, _, event: &TextInputEvent, cx| {
            if matches!(event, TextInputEvent::Changed) {
                this.model.snippet = this.snippet.read(cx).text().to_owned();
                cx.notify();
            }
        });
        let alias_sub = cx.subscribe(&alias, |_, _, _, _| {});
        let download_sub = cx.subscribe(&download_dir, |_, _, _, _| {});
        let (tx, rx) = async_channel::unbounded::<Message>();
        let events_tx = tx.clone();
        std::thread::spawn(move || {
            loop {
                match transfer::subscribe() {
                    Ok(events) => {
                        if events_tx.send_blocking(Message::Reconnect).is_err() {
                            return;
                        }
                        for event in events {
                            if events_tx
                                .send_blocking(Message::Event(event.map_err(|error| error.to_string())))
                                .is_err()
                            {
                                return;
                            }
                        }
                    }
                    Err(error) => {
                        if events_tx.send_blocking(Message::Event(Err(error.to_string()))).is_err() {
                            return;
                        }
                    }
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        });
        let events = cx.spawn(async move |this, cx| {
            while let Ok(message) = rx.recv().await {
                if this.update(cx, |app, cx| app.receive(message, cx)).is_err() {
                    break;
                }
            }
        });
        let expiry = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this
                    .update(cx, |app, cx| {
                        app.model.expire_peers(unix_now());
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let app = Self {
            model: TransferModel {
                selected_paths: initial_paths.clone(),
                ..TransferModel::default()
            },
            palette,
            focus: cx.focus_handle(),
            window_controls_focus: WindowControlFocus::new(cx),
            controls: FocusPool::new(),
            snippet,
            alias,
            download_dir,
            _snippet_sub: snippet_sub,
            _alias_sub: alias_sub,
            _download_sub: download_sub,
            _events: events,
            _expiry: expiry,
            _initial_paths: initial_paths,
            trust_pending: None,
        };
        app.load_status(cx);
        app
    }

    fn load_status(&self, cx: &mut Context<Self>) {
        self.request(Request::Status, cx);
        self.request(Request::Devices, cx);
    }

    fn request(&self, request: Request, cx: &mut Context<Self>) {
        let task = cx
            .background_executor()
            .spawn(async move { transfer::exchange(&request).map_err(|error| error.to_string()) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |app, cx| app.receive(Message::Status(result), cx));
        })
        .detach();
    }

    fn receive(&mut self, message: Message, cx: &mut Context<Self>) {
        match message {
            Message::Status(Ok(reply)) => self.receive_reply(reply, cx),
            Message::Status(Err(error)) => self.model.error = Some(error),
            Message::Event(Ok(event)) => self.model.apply_event(event),
            Message::Event(Err(error)) => self.model.error = Some(error),
            Message::Picked(Ok(paths)) => self.model.selected_paths.extend(paths),
            Message::Picked(Err(error)) => self.model.error = Some(error),
            Message::Reconnect => self.load_status(cx),
        }
        self.model.expire_peers(unix_now());
        cx.notify();
    }

    fn receive_reply(&mut self, reply: Reply, cx: &mut Context<Self>) {
        match reply {
            Reply::Status { status } => {
                self.model = TransferModel {
                    selected_paths: self.model.selected_paths.clone(),
                    snippet: self.model.snippet.clone(),
                    page: self.model.page,
                    peers: self.model.peers.clone(),
                    selected_peer: self.model.selected_peer.clone(),
                    ..TransferModel::from_status(status)
                };
                self.alias
                    .update(cx, |input, cx| input.set_text(&self.model.config.alias, cx));
                self.download_dir
                    .update(cx, |input, cx| input.set_text(&self.model.config.download_dir, cx));
            }
            Reply::Config { config } => self.model.config = config,
            Reply::Devices { devices } => self.model.peers = devices,
            Reply::Accepted { id } => {
                self.model.pending.retain(|item| item.id != id);
                if self.trust_pending.as_deref() == Some(id.as_str()) {
                    self.trust_pending = None;
                }
                self.model.notice = Some("Transfer accepted".into());
            }
            Reply::Declined { id } => {
                self.model.pending.retain(|item| item.id != id);
                if self.trust_pending.as_deref() == Some(id.as_str()) {
                    self.trust_pending = None;
                }
                self.model.notice = Some("Transfer declined".into());
            }
            Reply::Sent { id } => {
                self.model.notice = Some(format!("Sending transfer {id}"));
                self.model.selected_paths.clear();
            }
            Reply::Cancelled { id } => self.model.active.retain(|item| item.id != id),
            Reply::Recent { items } => self.model.recent = items,
            Reply::Subscribed => {}
            Reply::Error { message } => self.model.error = Some(message),
        }
    }

    fn run_request(&mut self, request: Result<Request, String>, cx: &mut Context<Self>) {
        match request {
            Ok(request) => self.request(request, cx),
            Err(error) => self.model.error = Some(error),
        }
    }

    fn execute(&mut self, control: Control, window: &mut Window, cx: &mut Context<Self>) {
        match control {
            Control::Page(page) => self.model.page = Some(page),
            Control::Refresh => {
                self.request(Request::Devices, cx);
                self.request(Request::Status, cx);
            }
            Control::PickFiles => self.pick_paths(true, false, cx),
            Control::PickFolders => self.pick_paths(false, true, cx),
            Control::Send => self.run_request(self.model.send_request(), cx),
            Control::Accept(id) => {
                let trust = self.trust_pending.as_deref() == Some(id.as_str());
                self.run_request(self.model.accept_request(&id, trust), cx);
            }
            Control::Trust(id) => {
                if self
                    .model
                    .pending
                    .iter()
                    .find(|item| item.id == id)
                    .is_some_and(|item| item.verified)
                {
                    self.trust_pending = if self.trust_pending.as_deref() == Some(id.as_str()) {
                        None
                    } else {
                        Some(id)
                    };
                }
            }
            Control::Decline(id) => self.run_request(self.model.incoming_request(&id, IncomingDecision::Decline), cx),
            Control::Copy(id) => self.copy_received(&id, cx),
            Control::Open(id) => self.open_received(&id, cx),
            Control::AskAgent(id) => self.ask_agent(&id, cx),
            Control::Cancel(id) => self.run_request(Ok(Request::Cancel { id }), cx),
            Control::Discoverable => self.set_discoverable(!self.model.config.discoverable, cx),
            Control::SaveSettings => self.save_settings(cx),
            Control::Revoke(fingerprint) => self.run_request(
                Ok(Request::Set {
                    discoverable: None,
                    alias: None,
                    download_dir: None,
                    trust_peer: None,
                    revoke_peer: Some(fingerprint),
                }),
                cx,
            ),
            Control::Close => window.remove_window(),
        }
        cx.notify();
    }

    fn set_discoverable(&mut self, value: bool, cx: &mut Context<Self>) {
        self.model.config.discoverable = value;
        self.save_settings(cx);
    }

    fn save_settings(&mut self, cx: &mut Context<Self>) {
        let args = crowbar_actions::transfer::TransferSetArgs {
            discoverable: Some(self.model.config.discoverable),
            alias: Some(self.alias.read(cx).text().to_owned()),
            download_dir: Some(self.download_dir.read(cx).text().to_owned()),
            revoke_peer: None,
        };
        let task = cx.background_executor().spawn(async move {
            crowbar_actions::transfer::set(&args)
                .map(|view| view.value)
                .map_err(|error| error.message)
        });
        cx.spawn(async move |this, cx| match task.await {
            Ok(config) => {
                let _ = this.update(cx, |app, cx| {
                    app.model.config = config;
                    app.model.notice = Some("Transfer settings saved".into());
                    cx.notify();
                });
            }
            Err(error) => {
                let _ = this.update(cx, |app, cx| {
                    app.model.error = Some(error);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn pick_paths(&mut self, files: bool, directories: bool, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files,
            directories,
            multiple: true,
            prompt: Some("Choose files or folders to send".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = match receiver.await {
                Ok(Ok(Some(paths))) => Ok(paths),
                Ok(Ok(None)) => Ok(Vec::new()),
                Ok(Err(error)) => Err(error.to_string()),
                Err(_) => Err("The file picker was cancelled.".into()),
            };
            let _ = this.update(cx, |app, cx| app.receive(Message::Picked(result), cx));
        })
        .detach();
    }

    fn copy_received(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(record) = self.model.recent.iter().find(|item| item.id == id) else {
            return;
        };
        match TransferModel::copy_text(record.text.as_deref()) {
            Ok(text) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                self.model.notice = Some("Copied to clipboard".into());
            }
            Err(error) => self.model.error = Some(error),
        }
    }

    fn open_received(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(record) = self.model.recent.iter().find(|item| item.id == id) else {
            return;
        };
        if let Some(url) = record.text.as_deref().filter(|value| model::is_http_url(value.trim())) {
            if let Err(error) = open_url(url.trim()) {
                self.model.error = Some(error);
            }
        } else if let Some(path) = record.paths.first() {
            if let Err(error) = crowbar_actions::apps::start(&crowbar_actions::apps::AppsStartArgs {
                id: "com.crowbaros.Files.desktop".into(),
                files: vec![path.clone()],
                link: None,
                start_for: None,
            }) {
                self.model.error = Some(error.message);
            }
        }
        cx.notify();
    }

    fn ask_agent(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(record) = self.model.recent.iter().find(|item| item.id == id).cloned() else {
            return;
        };
        crowbar_ui::quote::open(TransferModel::agent_quote(&record), cx, |app, error| {
            app.model.error = Some(error)
        });
    }

    fn control_button(
        &mut self,
        control: Control,
        label: &'static str,
        variant: ButtonVariant,
        enabled: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let focus = self.controls.handle(control.clone(), cx);
        let entity = cx.weak_entity();
        let action = control.clone();
        let id = control_id(&control);
        action_button(id, &focus, label, self.palette, w, variant, enabled, move |w, cx| {
            let _ = entity.update(cx, |app, cx| app.execute(action.clone(), w, cx));
        })
    }

    fn pending_card(&mut self, w: &Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let record = self.model.pending.first()?.clone();
        let id = record.id.clone();
        let mut card = div()
            .id("incoming-card")
            .p_4()
            .rounded(px(12.))
            .bg(rgb(self.palette.surface))
            .border_1()
            .border_color(rgb(self.palette.line))
            .flex()
            .flex_col()
            .gap_2();
        card = card.child(
            div()
                .font_weight(self.palette.interface.emphasis())
                .child(format!("Incoming transfer from {}", record.sender)),
        );
        if !record.model.is_empty() || !record.device_type.is_empty() {
            card = card.child(
                div()
                    .text_color(rgb(self.palette.muted))
                    .text_size(self.palette.interface.px(12.))
                    .child(format!("{} · {}", record.model, record.device_type)),
            );
        }
        card = card.child(
            div()
                .font(self.palette.mono.font())
                .text_size(self.palette.mono.px(11.))
                .child(format!("Certificate fingerprint: {}", record.fingerprint)),
        );
        if !record.paths.is_empty() {
            card = card.child(div().text_color(rgb(self.palette.muted)).child(format!(
                "{} item(s) · {} bytes",
                record.paths.len(),
                record.total_bytes
            )));
            for path in &record.paths {
                let name = Path::new(path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or(path);
                card = card.child(div().child(name.to_owned()));
            }
        } else if let Some(text) = &record.text {
            card = card.child(div().text_color(rgb(self.palette.muted)).child(text.clone()));
        }
        let trust_id = id.clone();
        let trust_focus = self.controls.handle(Control::Trust(trust_id.clone()), cx);
        let trust_on = self.trust_pending.as_deref() == Some(trust_id.as_str());
        let trust_enabled = record.verified;
        let entity = cx.weak_entity();
        let trust_toggle = bind_activate(
            div()
                .id(control_id(&Control::Trust(trust_id.clone())))
                .track_focus(&trust_focus)
                .role(gpui::Role::Switch)
                .aria_label("Trust this device")
                .aria_toggled(trust_on.into())
                .aria_disabled(!trust_enabled)
                .p_2()
                .rounded(px(8.))
                .flex()
                .items_center()
                .gap_2()
                .when(!trust_enabled, |d| d.opacity(0.6))
                .child("Trust this device")
                .child(toggle_pill(trust_on, self.palette)),
            trust_enabled,
            move |w, cx| {
                let _ = entity.update(cx, |app, cx| {
                    app.execute(Control::Trust(trust_id.clone()), w, cx);
                });
            },
        );
        let actions = div().flex().gap_2().children([
            self.control_button(
                Control::Accept(id.clone()),
                "Accept",
                ButtonVariant::Primary,
                true,
                w,
                cx,
            )
            .into_any_element(),
            self.control_button(Control::Decline(id), "Decline", ButtonVariant::Secondary, true, w, cx)
                .into_any_element(),
            trust_toggle.into_any_element(),
        ]);
        Some(card.child(actions.into_any_element()).into_any_element())
    }
}

impl Focusable for TransferApp {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TransferApp {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let page = self.model.page.unwrap_or(Page::Send);
        let mut body = div()
            .id("transfer-body")
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .overflow_y_scroll();
        if let Some(card) = self.pending_card(w, cx) {
            body = body.child(card);
        }
        match page {
            Page::Send => {
                let mut peers = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().font_weight(p.interface.emphasis()).child("Nearby devices"));
                for (peer_index, peer) in self.model.peers.clone().into_iter().enumerate() {
                    let selected = self.model.selected_peer.as_deref() == Some(peer.fingerprint.as_str());
                    let fingerprint = peer.fingerprint.clone();
                    let entity = cx.weak_entity();
                    peers = peers.child(
                        div()
                            .id(("peer", peer_index))
                            .role(gpui::Role::RadioButton)
                            .aria_label(peer.alias.clone())
                            .aria_toggled(selected.into())
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(if selected { p.accent } else { p.line }))
                            .bg(rgb(if selected { p.canvas } else { p.surface }))
                            .cursor_pointer()
                            .on_click(move |_, _, cx| {
                                let _ = entity.update(cx, |app, cx| {
                                    app.model.select_peer(&fingerprint);
                                    cx.notify();
                                });
                            })
                            .child(div().flex().justify_between().child(peer.alias))
                            .child(
                                div()
                                    .text_color(rgb(p.muted))
                                    .text_size(p.interface.px(12.))
                                    .child(format!(
                                        "{}{}",
                                        peer.model,
                                        if peer.trusted { " · trusted" } else { "" }
                                    )),
                            ),
                    );
                }
                let snippet = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child("Text or URL")
                    .child(self.snippet.clone());
                body = body
                    .child(div().flex().justify_between().child(peers).child(self.control_button(
                        Control::Refresh,
                        "Refresh",
                        ButtonVariant::Secondary,
                        true,
                        w,
                        cx,
                    )))
                    .child(
                        div()
                            .text_color(rgb(p.muted))
                            .child(if self.model.selected_paths.is_empty() {
                                "No files selected".into()
                            } else {
                                format!("{} file(s) selected", self.model.selected_paths.len())
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(self.control_button(
                                Control::PickFiles,
                                "Choose files",
                                ButtonVariant::Secondary,
                                true,
                                w,
                                cx,
                            ))
                            .child(self.control_button(
                                Control::PickFolders,
                                "Choose folders",
                                ButtonVariant::Secondary,
                                true,
                                w,
                                cx,
                            ))
                            .child(self.control_button(
                                Control::Send,
                                "Send",
                                ButtonVariant::Primary,
                                self.model.send_request().is_ok(),
                                w,
                                cx,
                            )),
                    )
                    .child(snippet);
                for progress in self.model.active.clone() {
                    let label = progress.total.map_or_else(
                        || format!("{} bytes", progress.received),
                        |total| format!("{} / {} bytes", progress.received, total),
                    );
                    let ratio = progress
                        .total
                        .filter(|total| *total > 0)
                        .map_or(0., |total| (progress.received as f32 / total as f32).clamp(0., 1.));
                    let mut progress_bar = div()
                        .id(SharedString::from(format!("transfer-progress-{}", progress.id)))
                        .role(gpui::Role::ProgressIndicator)
                        .aria_label(format!("Transfer progress {}", progress.id))
                        .aria_value(label.clone())
                        .aria_numeric_value(progress.received as f64)
                        .aria_min_numeric_value(0.)
                        .h(px(8.))
                        .w_full()
                        .rounded_full()
                        .bg(rgb(p.line));
                    if let Some(total) = progress.total {
                        progress_bar = progress_bar.aria_max_numeric_value(total as f64);
                    }
                    body = body.child(
                        div()
                            .id(SharedString::from(format!("transfer-active-{}", progress.id)))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().flex().justify_between().child(label).child(self.control_button(
                                Control::Cancel(progress.id.clone()),
                                "Cancel",
                                ButtonVariant::Secondary,
                                true,
                                w,
                                cx,
                            )))
                            .child(
                                progress_bar.child(div().h_full().w(relative(ratio)).rounded_full().bg(rgb(p.accent))),
                            ),
                    );
                }
            }
            Page::Recent => {
                for record in self.model.recent.clone() {
                    let id = record.id.clone();
                    let mut row = div()
                        .id(SharedString::from(format!("recent-{}", record.id)))
                        .p_3()
                        .rounded(px(8.))
                        .bg(rgb(p.surface))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().font_weight(p.interface.emphasis()).child(record.sender));
                    row = row.child(
                        div()
                            .text_color(rgb(p.muted))
                            .child(format!("Received at {}", record.timestamp)),
                    );
                    if let Some(text) = record.text {
                        row = row.child(div().text_color(rgb(p.muted)).child(text));
                        row = row.child(
                            div().flex().gap_2().children([
                                self.control_button(
                                    Control::Copy(id.clone()),
                                    "Copy",
                                    ButtonVariant::Secondary,
                                    true,
                                    w,
                                    cx,
                                )
                                .into_any_element(),
                                self.control_button(
                                    Control::Open(id.clone()),
                                    "Open",
                                    ButtonVariant::Secondary,
                                    true,
                                    w,
                                    cx,
                                )
                                .into_any_element(),
                                self.control_button(
                                    Control::AskAgent(id),
                                    "Ask Agent",
                                    ButtonVariant::Secondary,
                                    true,
                                    w,
                                    cx,
                                )
                                .into_any_element(),
                            ]),
                        );
                    } else {
                        row = row
                            .child(
                                div()
                                    .text_color(rgb(p.muted))
                                    .child(format!("{} file(s)", record.paths.len())),
                            )
                            .child(
                                div().flex().gap_2().children([
                                    self.control_button(
                                        Control::Open(id.clone()),
                                        "Open in Files",
                                        ButtonVariant::Secondary,
                                        true,
                                        w,
                                        cx,
                                    )
                                    .into_any_element(),
                                    self.control_button(
                                        Control::AskAgent(id),
                                        "Ask Agent",
                                        ButtonVariant::Secondary,
                                        true,
                                        w,
                                        cx,
                                    )
                                    .into_any_element(),
                                ]),
                            );
                    }
                    body = body.child(row);
                }
            }
            Page::Settings => {
                let toggle = div()
                    .id("discoverable")
                    .role(gpui::Role::Switch)
                    .aria_label("Discoverable")
                    .aria_toggled(self.model.config.discoverable.into())
                    .p_3()
                    .bg(rgb(p.surface))
                    .rounded(px(8.))
                    .flex()
                    .justify_between()
                    .cursor_pointer()
                    .on_click(cx.listener(|app, _, w, cx| app.execute(Control::Discoverable, w, cx)))
                    .child("Discoverable")
                    .child(toggle_pill(self.model.config.discoverable, p));
                body = body
                    .child(toggle)
                    .child(
                        div()
                            .text_color(rgb(p.muted))
                            .child("Allow nearby LocalSend devices to discover this computer."),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child("Device display name")
                            .child(self.alias.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child("Download folder")
                            .child(self.download_dir.clone()),
                    )
                    .child(self.control_button(
                        Control::SaveSettings,
                        "Save settings",
                        ButtonVariant::Primary,
                        true,
                        w,
                        cx,
                    ));
                for peer in self.model.config.trusted_peers.clone() {
                    let fingerprint = peer.fingerprint.clone();
                    body = body.child(
                        div()
                            .flex()
                            .justify_between()
                            .child(format!("{} · {}", peer.alias, short_fingerprint(&fingerprint)))
                            .child(self.control_button(
                                Control::Revoke(fingerprint),
                                "Revoke",
                                ButtonVariant::Secondary,
                                true,
                                w,
                                cx,
                            )),
                    );
                }
            }
        }
        let tabs = div()
            .flex()
            .gap_2()
            .p_3()
            .border_b_1()
            .border_color(rgb(p.line))
            .children([
                self.control_button(
                    Control::Page(Page::Send),
                    "Send",
                    if page == Page::Send {
                        ButtonVariant::Primary
                    } else {
                        ButtonVariant::Secondary
                    },
                    true,
                    w,
                    cx,
                )
                .into_any_element(),
                self.control_button(
                    Control::Page(Page::Recent),
                    "Recent",
                    if page == Page::Recent {
                        ButtonVariant::Primary
                    } else {
                        ButtonVariant::Secondary
                    },
                    true,
                    w,
                    cx,
                )
                .into_any_element(),
                self.control_button(
                    Control::Page(Page::Settings),
                    "Settings",
                    if page == Page::Settings {
                        ButtonVariant::Primary
                    } else {
                        ButtonVariant::Secondary
                    },
                    true,
                    w,
                    cx,
                )
                .into_any_element(),
            ]);
        div()
            .id("transfer-root")
            .key_context("Transfer")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .font(p.interface.font())
            .child(crowbar_ui::titlebar(
                "Transfer",
                window_controls(p, w, {
                    let entity = cx.weak_entity();
                    move |w, cx| {
                        let _ = entity.update(cx, |app, cx| app.execute(Control::Close, w, cx));
                    }
                })
                .focus(&self.window_controls_focus),
                p,
            ))
            .child(tabs)
            .child(body)
            .child(
                div()
                    .h(px(30.))
                    .flex()
                    .items_center()
                    .px_4()
                    .border_t_1()
                    .border_color(rgb(p.line))
                    .text_size(p.interface.px(12.))
                    .text_color(rgb(p.muted))
                    .child(
                        self.model
                            .error
                            .clone()
                            .or(self.model.notice.clone())
                            .unwrap_or_else(|| "Ctrl+R refreshes devices · Tab moves through controls".into()),
                    ),
            )
            .on_action(cx.listener(|app, _: &Refresh, w, cx| app.execute(Control::Refresh, w, cx)))
            .on_action(cx.listener(|app, _: &Pick, w, cx| app.execute(Control::PickFiles, w, cx)))
            .on_action(cx.listener(|app, _: &Send, w, cx| app.execute(Control::Send, w, cx)))
            .on_action(cx.listener(|app, _: &Settings, w, cx| app.execute(Control::Page(Page::Settings), w, cx)))
            .on_action(cx.listener(|app, _: &Recent, w, cx| app.execute(Control::Page(Page::Recent), w, cx)))
            .on_action(cx.listener(|app, _: &Quit, w, cx| app.execute(Control::Close, w, cx)))
    }
}

fn short_fingerprint(fingerprint: &str) -> String {
    if fingerprint.len() > 16 {
        format!("{}…{}", &fingerprint[..8], &fingerprint[fingerprint.len() - 8..])
    } else {
        fingerprint.to_owned()
    }
}

fn open_url(url: &str) -> Result<(), String> {
    let handler = if url[..url.find("://").unwrap_or(0)].eq_ignore_ascii_case("http") {
        "x-scheme-handler/http"
    } else {
        "x-scheme-handler/https"
    };
    let mut candidates = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        let path = PathBuf::from(home).join(crowbar_actions::apps::PERSONAL_MIMEAPPS);
        if let Ok(text) = std::fs::read_to_string(path) {
            candidates.extend(
                crowbar_actions::apps::default_apps_for(&text, handler)
                    .into_iter()
                    .map(str::to_owned),
            );
        }
    }
    if let Ok(text) = std::fs::read_to_string(crowbar_actions::apps::SYSTEM_MIMEAPPS) {
        candidates.extend(
            crowbar_actions::apps::default_apps_for(&text, handler)
                .into_iter()
                .map(str::to_owned),
        );
    }
    candidates.push("chromium.desktop".into());
    candidates.dedup();
    let mut failure = String::from("No browser is available for this URL.");
    for id in candidates {
        match crowbar_actions::apps::start(&crowbar_actions::apps::AppsStartArgs {
            id,
            files: Vec::new(),
            link: Some(url.to_owned()),
            start_for: None,
        }) {
            Ok(_) => return Ok(()),
            Err(error) => failure = error.message,
        }
    }
    Err(failure)
}

fn initial_paths() -> Vec<PathBuf> {
    std::env::args_os()
        .skip(1)
        .filter(|arg| arg != "--help" && arg != "-h" && arg != "--version" && arg != "-V")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Control, Page, control_id};
    use std::collections::BTreeSet;

    #[test]
    fn repeated_receipt_actions_have_distinct_accessibility_ids() {
        let controls = [
            Control::AskAgent("text".into()),
            Control::AskAgent("file".into()),
            Control::Cancel("first".into()),
            Control::Cancel("second".into()),
            Control::Revoke("a".repeat(64)),
            Control::Revoke("b".repeat(64)),
            Control::Page(Page::Recent),
            Control::Page(Page::Settings),
        ];
        let ids: BTreeSet<_> = controls.iter().map(control_id).collect();
        assert_eq!(ids.len(), controls.len());
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    if std::env::args().any(|arg| arg == "--version" || arg == "-V") {
        println!("crowbaros-transfer {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let paths = initial_paths();
    if activation::focus_existing(&paths) {
        return;
    }
    gpui_platform::application().run(crowbar_ui::with_user_theme(move |cx| {
        bootstrap_app(cx);
        bind_text_input_keys(cx);
        cx.bind_keys([
            KeyBinding::new("ctrl-r", Refresh, Some("Transfer")),
            KeyBinding::new("ctrl-enter", Send, Some("Transfer")),
            KeyBinding::new("ctrl-q", Quit, Some("Transfer")),
            KeyBinding::new("tab", Tab, Some("Transfer")),
            KeyBinding::new("shift-tab", BackTab, Some("Transfer")),
        ]);
        let bounds = Bounds::centered(None, size(px(760.), px(680.)), cx);
        if let Err(error) = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(440.), px(400.))),
                app_id: Some(activation::APP_ID.into()),
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| TransferApp::new(paths, window, cx)),
        ) {
            log::error!("Opening Transfer window: {error}");
        }
    }));
}
