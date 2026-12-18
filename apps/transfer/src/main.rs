// SPDX-License-Identifier: MIT

mod activation;
mod model;
mod session;
mod view;

#[cfg(test)]
mod tests;

use crowbar_actions::transfer::TransferSetArgs;
use crowbar_protocol::transfer::{self, Request};
use crowbar_ui::{
    FocusPool, TextInput, TextInputEvent, TextInputStyle, UiPalette, WindowControlFocus, bind_text_input_keys,
    bootstrap_app, watch_user_palette,
};
use gpui::{
    App, Bounds, Context, Entity, FocusHandle, Focusable, KeyBinding, ScrollHandle, Subscription, Window, WindowBounds,
    WindowOptions, actions, prelude::*, px, size,
};
use model::{IncomingDecision, Page, TransferModel};
use session::{Command, Session};
use std::path::{Path, PathBuf};

actions!(
    transfer,
    [
        Send,
        Compose,
        Refresh,
        Pick,
        PickFolders,
        Settings,
        Recent,
        Quit,
        Tab,
        BackTab
    ]
);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Control {
    Page(Page),
    Refresh,
    PickFiles,
    PickFolders,
    Remove(usize),
    Select(String),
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
    _restore_focus: Subscription,
    session: Session,
    scroll: ScrollHandle,
    reveal_review: bool,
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
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            model: TransferModel {
                selected_paths: initial_paths,
                ..TransferModel::default()
            },
            palette,
            focus,
            window_controls_focus: WindowControlFocus::new(cx),
            controls: FocusPool::new(),
            snippet,
            alias,
            download_dir,
            _snippet_sub: snippet_sub,
            _restore_focus: cx.on_focus_lost(window, |app, window, cx| window.focus(&app.focus, cx)),
            session: Session::default(),
            scroll: ScrollHandle::new(),
            reveal_review: false,
            trust_pending: None,
        }
    }

    fn execute(&mut self, control: Control, window: &mut Window, cx: &mut Context<Self>) {
        self.model.error = None;
        self.model.notice = None;
        match control {
            Control::Page(page) => {
                self.model.page = page;
                window.focus(&self.controls.handle(Control::Page(page), cx), cx);
                self.scroll.set_offset(Default::default());
            }
            Control::Refresh => self.refresh(cx),
            Control::PickFiles => self.pick_paths(true, false, cx),
            Control::PickFolders => self.pick_paths(false, true, cx),
            Control::Select(peer) => {
                self.model.select_peer(&peer);
            }
            Control::Remove(index) => {
                if index < self.model.selected_paths.len() {
                    self.model.selected_paths.remove(index);
                }
            }
            Control::Send => {
                if self.model.page == Page::Send {
                    self.submit(self.model.send_draft().map(Command::Send).map_err(String::from), cx);
                }
            }
            Control::Accept(id) => {
                let trust = self.trust_pending.as_deref() == Some(id.as_str());
                self.submit(self.model.accept_request(&id, trust).map(Command::Decision), cx);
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
            Control::Decline(id) => self.submit(
                self.model
                    .incoming_request(&id, IncomingDecision::Decline)
                    .map(Command::Decision),
                cx,
            ),
            Control::Copy(id) => self.copy_received(&id, cx),
            Control::Open(id) => self.open_received(&id, cx),
            Control::AskAgent(id) => self.ask_agent(&id, cx),
            Control::Cancel(id) => self.submit(Ok(Command::Decision(Request::Cancel { id })), cx),
            Control::Discoverable => self.configure(
                TransferSetArgs {
                    discoverable: Some(!self.model.config.discoverable),
                    ..Default::default()
                },
                cx,
            ),
            Control::SaveSettings => {
                let alias = self.alias.read(cx).text();
                let download_dir = self.download_dir.read(cx).text();
                self.configure(
                    TransferSetArgs {
                        alias: (alias != self.model.config.alias).then(|| alias.to_owned()),
                        download_dir: (download_dir != self.model.config.download_dir).then(|| download_dir.to_owned()),
                        ..Default::default()
                    },
                    cx,
                );
            }
            Control::Revoke(fingerprint) => self.configure(
                TransferSetArgs {
                    revoke_peer: Some(fingerprint),
                    ..Default::default()
                },
                cx,
            ),
            Control::Close => window.remove_window(),
        }
        cx.notify();
    }

    fn configure(&mut self, args: TransferSetArgs, cx: &mut Context<Self>) {
        if args == TransferSetArgs::default() {
            self.model.notice = Some("Settings are up to date".into());
        } else {
            self.submit(Ok(Command::Set(args)), cx);
        }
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
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(paths) => {
                        for path in paths {
                            if !app.model.selected_paths.contains(&path) {
                                app.model.selected_paths.push(path);
                            }
                        }
                        app.model.page = Page::Send;
                    }
                    Err(error) => app.model.error = Some(error),
                }
                cx.notify();
            });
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
        let url = record
            .text
            .as_deref()
            .map(str::trim)
            .filter(|value| model::is_http_url(value))
            .map(str::to_owned);
        let directory = record
            .paths
            .first()
            .and_then(|path| Path::new(path).parent())
            .and_then(Path::to_str)
            .map(str::to_owned);
        let task = cx.background_executor().spawn(async move {
            if let Some(url) = url {
                open_url(&url)
            } else if let Some(directory) = directory {
                crowbar_actions::apps::start(&crowbar_actions::apps::AppsStartArgs {
                    id: "com.crowbaros.Files.desktop".into(),
                    files: vec![directory],
                    link: None,
                    start_for: None,
                })
                .map(|_| ())
                .map_err(|error| error.message)
            } else {
                Err("This item cannot be opened.".into())
            }
        });
        cx.spawn(async move |this, cx| {
            if let Err(error) = task.await {
                let _ = this.update(cx, |app, cx| {
                    app.model.error = Some(error);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn ask_agent(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(record) = self.model.recent.iter().find(|item| item.id == id).cloned() else {
            return;
        };
        crowbar_ui::quote::open(TransferModel::agent_quote(&record), cx, |app, error| {
            app.model.error = Some(error);
        });
    }
}

impl Focusable for TransferApp {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn open_url(url: &str) -> Result<(), String> {
    let handler = if url
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://"))
    {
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

fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("ctrl-r", Refresh, Some("Transfer")),
        KeyBinding::new("ctrl-o", Pick, Some("Transfer")),
        KeyBinding::new("ctrl-shift-o", PickFolders, Some("Transfer")),
        KeyBinding::new("ctrl-enter", Send, Some("Transfer")),
        KeyBinding::new("ctrl-1", Compose, Some("Transfer")),
        KeyBinding::new("ctrl-2", Recent, Some("Transfer")),
        KeyBinding::new("ctrl-3", Settings, Some("Transfer")),
        KeyBinding::new("ctrl-q", Quit, Some("Transfer")),
        KeyBinding::new("tab", Tab, Some("Transfer")),
        KeyBinding::new("shift-tab", BackTab, Some("Transfer")),
    ]
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    if std::env::args_os().any(|arg| arg == "--version" || arg == "-V") {
        println!("crowbaros-transfer {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let mut paths = Vec::new();
    for arg in std::env::args_os().skip(1) {
        if arg == "--help" || arg == "-h" {
            println!("Usage: crowbaros-transfer [FILE_OR_FOLDER ...]");
            return;
        }
        if arg != "--" {
            let path = std::path::absolute(&arg).unwrap_or_else(|_| PathBuf::from(arg));
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    if activation::focus_existing(&paths) {
        return;
    }
    gpui_platform::application().run(crowbar_ui::with_user_theme(move |cx| {
        bootstrap_app(cx);
        bind_text_input_keys(cx);
        cx.bind_keys(key_bindings());
        let bounds = Bounds::centered(None, size(px(760.), px(680.)), cx);
        if let Err(error) = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(440.), px(400.))),
                app_id: Some(activation::APP_ID.into()),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| {
                    let mut app = TransferApp::new(paths, window, cx);
                    app.connect(cx);
                    app
                })
            },
        ) {
            log::error!("Opening Transfer window: {error}");
        }
    }));
}
