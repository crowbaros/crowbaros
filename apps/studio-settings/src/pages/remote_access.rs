// SPDX-License-Identifier: MIT

mod backend;
mod qr;
mod view;

use super::{SettingsPage, common::tab_focus};
use crate::{Settings, async_state::AsyncState, theme::Palette};
use backend::{Change, Snapshot};
pub(crate) use backend::{RemoteBackend, SystemRemoteBackend};
use crowbar_actions::remote::pairing_link;
use crowbar_protocol::remote::{
    Scopes,
    auth::PairingGrant,
    control::{HTTPS_PORT, MAX_NAME_BYTES},
};
use crowbar_ui::{TextInput, TextInputEvent, TextInputStyle};
use gpui::{ClipboardItem, Context, Div, Entity, FocusHandle, Task, Window, prelude::*};
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

struct Pairing {
    grant: PairingGrant,
    image: Option<qr::PairingQr>,
    _expiry: Task<()>,
}

struct DeviceRow {
    id: String,
    focus: FocusHandle,
}

pub(crate) struct RemoteAccessPage {
    backend: Arc<dyn RemoteBackend>,
    state: AsyncState<Snapshot>,
    watch: Option<Task<()>>,
    revision: u64,
    port: Entity<TextInput>,
    name: Entity<TextInput>,
    loaded_name: Option<String>,
    content_focus: FocusHandle,
    power: FocusHandle,
    save: FocusHandle,
    scope: FocusHandle,
    pair: FocusHandle,
    copy_link: FocusHandle,
    copy_code: FocusHandle,
    dismiss: FocusHandle,
    read_only: bool,
    pairing: Option<Pairing>,
    rows: Vec<DeviceRow>,
    confirming: Option<String>,
    cancel: FocusHandle,
    confirm: FocusHandle,
    cleanup: FocusHandle,
}

fn input(label: &'static str, length: usize, cx: &mut Context<Settings>) -> Entity<TextInput> {
    cx.new(|cx| {
        TextInput::new(label, length, cx)
            .with_style(TextInputStyle::Bare)
            .with_text_size(13.)
            .with_line_height(20.)
            .with_aria_label(label)
    })
}

fn lifetime(grant: &PairingGrant) -> Option<Duration> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    Duration::from_secs(grant.expires_at)
        .checked_sub(now)
        .filter(|left| !left.is_zero())
}

impl RemoteAccessPage {
    pub(crate) fn new(backend: Arc<dyn RemoteBackend>, window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let port = input("HTTPS port", 16, cx);
        port.update(cx, |input, cx| input.set_text(HTTPS_PORT.to_string(), cx));
        let name = input("Machine name", MAX_NAME_BYTES, cx);
        cx.subscribe_in(&name, window, |this, _, event, _, cx| {
            let page = &mut this.pages.remote_access;
            match event {
                TextInputEvent::Submit => page.save_name(cx),
                TextInputEvent::Cancel => {
                    if let Some(data) = page.state.value() {
                        page.name
                            .update(cx, |input, cx| input.set_text(data.status.machine.name.clone(), cx));
                    }
                }
                TextInputEvent::Changed => cx.notify(),
            }
        })
        .detach();
        cx.subscribe_in(&port, window, |this, _, event, window, cx| {
            let page = &mut this.pages.remote_access;
            if matches!(event, TextInputEvent::Submit | TextInputEvent::Cancel) {
                window.focus(&page.power, cx);
            }
        })
        .detach();
        Self {
            backend,
            state: AsyncState::new(),
            watch: None,
            revision: 0,
            port,
            name,
            loaded_name: None,
            content_focus: cx.focus_handle(),
            power: tab_focus(cx),
            save: tab_focus(cx),
            scope: tab_focus(cx),
            pair: tab_focus(cx),
            copy_link: tab_focus(cx),
            copy_code: tab_focus(cx),
            dismiss: tab_focus(cx),
            read_only: false,
            pairing: None,
            rows: Vec::new(),
            confirming: None,
            cancel: tab_focus(cx),
            confirm: tab_focus(cx),
            cleanup: tab_focus(cx),
        }
    }

    fn save_name(&mut self, cx: &mut Context<Settings>) {
        let name = self.name.read(cx).text().trim().to_owned();
        if name.is_empty() || name.len() > MAX_NAME_BYTES {
            self.state.error = Some(format!("Choose a machine name of 1 to {MAX_NAME_BYTES} bytes."));
            cx.notify();
            return;
        }
        self.change(Change::Rename(name), cx);
    }

    fn toggle(&mut self, cx: &mut Context<Settings>) {
        let Some(snapshot) = self.state.value() else { return };
        if snapshot.status.enabled {
            self.change(Change::Disable, cx);
        } else {
            let text = self.port.read(cx).text().trim();
            if let Ok(port) = text.parse::<u16>()
                && port != 0
                && text.bytes().all(|b| b.is_ascii_digit())
            {
                self.change(Change::Enable(port), cx);
            } else {
                self.state.error = Some("Choose an HTTPS port from 1 to 65535.".into());
                cx.notify();
            }
        }
    }

    fn change(&mut self, change: Change, cx: &mut Context<Settings>) {
        if !self.state.begin_mutation(change.progress()) {
            return;
        }
        self.revision += 1;
        let revision = self.revision;
        let backend = self.backend.clone();
        let rename = matches!(change, Change::Rename(_));
        let disable = matches!(change, Change::Disable);
        let revoke = matches!(change, Change::Revoke(_));
        if disable {
            self.pairing = None;
        }
        self.confirming = None;
        let task = cx.background_executor().spawn(async move {
            let result = change.apply(backend.as_ref());
            let read = (!matches!(result, Ok(Some(_)))).then(|| Snapshot::read(backend.as_ref()));
            (result, read)
        });
        cx.spawn(async move |this, cx| {
            let (result, read) = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.remote_access;
                page.state.busy = false;
                page.state.status.clear();
                if let Some(read) = read {
                    page.receive(read, rename && result.is_ok(), cx);
                }
                match result {
                    Ok(Some(grant)) if page.revision == revision => page.show(grant, cx),
                    Ok(_) if rename => page.state.status = "Machine name saved.".into(),
                    Ok(_) if revoke => page.state.status = "Device access revoked.".into(),
                    Err(error) if page.state.unavailable().is_none() => page.state.error = Some(error),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn show(&mut self, grant: PairingGrant, cx: &mut Context<Settings>) {
        let Some(left) = lifetime(&grant) else {
            self.expired(cx);
            return;
        };
        let image = qr::image(&pairing_link(&grant));
        let expiry = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(left).await;
            let _ = this.update(cx, |this, cx| this.pages.remote_access.expired(cx));
        });
        self.pairing = Some(Pairing {
            grant,
            image,
            _expiry: expiry,
        });
    }

    fn expired(&mut self, cx: &mut Context<Settings>) {
        self.pairing = None;
        self.state.status = "Code expired. Choose Pair device for a new code.".into();
        cx.notify();
    }

    fn copy(&mut self, link: bool, cx: &mut Context<Settings>) {
        let Some(pairing) = &self.pairing else { return };
        if lifetime(&pairing.grant).is_none() {
            self.expired(cx);
            return;
        }
        let text = if link {
            pairing_link(&pairing.grant)
        } else {
            pairing.grant.grant.as_str().to_owned()
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.state.status = if link {
            "Pairing link copied."
        } else {
            "Pairing code copied."
        }
        .into();
        cx.notify();
    }

    fn receive(&mut self, result: Result<Snapshot, String>, saved: bool, cx: &mut Context<Settings>) {
        let snapshot = match result {
            Ok(snapshot) => snapshot,
            Err(error) => {
                self.pairing = None;
                self.state.status.clear();
                self.state.finish_unavailable(error);
                return;
            }
        };
        let status = &snapshot.status;
        let first = self.loaded_name.is_none();
        if saved
            || self
                .loaded_name
                .as_deref()
                .is_none_or(|old| old == self.name.read(cx).text())
        {
            self.name.update(cx, |input, cx| {
                if input.text() != status.machine.name {
                    input.set_text(status.machine.name.clone(), cx);
                }
            });
        }
        self.loaded_name = Some(status.machine.name.clone());
        if (status.enabled || first)
            && let Some(origin) = status.origin.as_deref()
        {
            let port = origin
                .rsplit_once(':')
                .and_then(|(_, tail)| tail.parse::<u16>().ok())
                .unwrap_or(443);
            self.port.update(cx, |input, cx| {
                if input.text() != port.to_string() {
                    input.set_text(port.to_string(), cx);
                }
            });
        }
        if self
            .state
            .value()
            .is_some_and(|old| old.status.enabled != status.enabled)
        {
            self.state.status.clear();
        }
        if let Some(pairing) = &self.pairing {
            if !status.enabled
                || status.machine.id != pairing.grant.machine.id
                || status.origin.as_ref() != Some(&pairing.grant.origin)
            {
                self.pairing = None;
                self.state.status.clear();
            } else if lifetime(&pairing.grant).is_none() {
                self.expired(cx);
            }
        }
        self.state.finish_ready(snapshot);
    }

    fn watch(cx: &mut Context<Settings>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(10)).await;
                let Ok(read) = this.update(cx, |this, _| {
                    let page = &this.pages.remote_access;
                    page.state.can_refresh().then(|| (page.backend.clone(), page.revision))
                }) else {
                    return;
                };
                let Some((backend, revision)) = read else { continue };
                let snapshot = cx
                    .background_executor()
                    .spawn(async move { Snapshot::read(backend.as_ref()) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    let page = &mut this.pages.remote_access;
                    if page.revision == revision {
                        let error = page.state.error.take();
                        page.receive(snapshot, false, cx);
                        if page.state.unavailable().is_none() {
                            page.state.error = error;
                        }
                        cx.notify();
                    }
                });
            }
        })
    }
}

impl SettingsPage for RemoteAccessPage {
    fn on_enter(&mut self, cx: &mut Context<Settings>) {
        self.refresh(cx);
        self.watch = Some(Self::watch(cx));
    }

    fn on_leave(&mut self, _: &mut Context<Settings>) {
        self.revision += 1;
        self.watch = None;
        self.pairing = None;
        self.confirming = None;
        self.state.status.clear();
    }

    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool {
        if !self.state.begin_refresh() {
            return false;
        }
        self.revision += 1;
        let backend = self.backend.clone();
        let read = cx
            .background_executor()
            .spawn(async move { Snapshot::read(backend.as_ref()) });
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                match &result {
                    Ok(data) => log::info!("STUDIO event=remote-access-loaded enabled={}", data.status.enabled),
                    Err(_) => log::info!("STUDIO event=remote-access-loaded unavailable"),
                }
                this.pages.remote_access.receive(result, false, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        true
    }

    fn can_refresh(&self) -> bool {
        self.state.can_refresh()
    }
    fn blocks_close(&self) -> bool {
        self.state.busy
    }

    fn footer_status(&self) -> String {
        if self.state.is_loading() {
            "Checking remote access…".into()
        } else if !self.state.status.is_empty() {
            self.state.status.clone()
        } else if let Some(data) = self.state.value() {
            if data.status.enabled {
                "Remote access is on."
            } else {
                "Remote access is off."
            }
            .into()
        } else {
            "Remote access unavailable".into()
        }
    }

    fn error(&self) -> Option<String> {
        self.state
            .unavailable()
            .or_else(|| self.state.error())
            .map(str::to_owned)
    }

    fn cancel_escape(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        if let Some(id) = self.confirming.take() {
            if let Some(row) = self.rows.iter().find(|row| row.id == id) {
                window.focus(&row.focus, cx);
            }
        } else if self.pairing.take().is_some() {
            self.state.status.clear();
            window.focus(&self.pair, cx);
        } else {
            return false;
        }
        cx.notify();
        true
    }

    fn prepare_render(&mut self, p: Palette, window: &mut Window, fallback: &FocusHandle, cx: &mut Context<Settings>) {
        self.prepare(p, window, fallback, cx);
    }

    fn render(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        self.content(p, window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{pages::PageId, tree_tests::tests::fake_backends};

    #[gpui::test]
    fn refresh_hides_a_grant_past_its_deadline_even_if_the_timer_has_not_run(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let (view, cx) =
            cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::RemoteAccess, w, cx));
        cx.run_until_parked();
        view.update(cx, |settings, cx| {
            let page = &mut settings.pages.remote_access;
            for refresh_while_enabled in [false, true] {
                page.backend.enable(HTTPS_PORT).unwrap();
                page.receive(Snapshot::read(page.backend.as_ref()), false, cx);
                page.show(page.backend.pair(Scopes::PAIRING).unwrap(), cx);
                page.pairing.as_mut().unwrap().grant.expires_at = 0;
                if refresh_while_enabled {
                    page.receive(Snapshot::read(page.backend.as_ref()), false, cx);
                    assert!(page.pairing.is_none());
                    assert!(page.footer_status().contains("Code expired"));
                }
                page.backend.disable().unwrap();
                page.receive(Snapshot::read(page.backend.as_ref()), false, cx);
                assert!(page.pairing.is_none());
                assert_eq!(page.footer_status(), "Remote access is off.");
            }
        });
    }

    #[gpui::test]
    fn completing_pairing_while_the_scope_has_focus_keeps_keyboard_navigation(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        backends.remote.enable(HTTPS_PORT).unwrap();
        let grant = backends.remote.pair(Scopes::READ_ONLY).unwrap();
        let (view, cx) =
            cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::RemoteAccess, w, cx));
        cx.run_until_parked();
        cx.update(|window, cx| {
            view.update(cx, |settings, cx| {
                let page = &mut settings.pages.remote_access;
                window.focus(&page.scope, cx);
                page.show(grant, cx);
                cx.notify();
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| assert!(view.read(cx).pages.remote_access.copy_link.is_focused(window)));
    }
}
