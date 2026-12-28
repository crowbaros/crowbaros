// SPDX-License-Identifier: MIT

use super::compact::{focused, resize, visible};
use super::styles::reach;
use super::tests::{apply_theme, click_control, fake_backends, keypress, notify, palette};
use crate::Settings;
use crate::pages::{PageId, remote_access::RemoteBackend};
use crowbar_protocol::remote::{
    Machine, MachineId, Scopes,
    auth::{Device, DeviceList, PairingGrant},
    control::{HTTPS_PORT, Status},
};
use crowbar_theme::{builtin, contrast_ratio};
use crowbar_ui::{assert_window_omits, assert_window_tree, bind_text_input_keys};
use gpui::{Role, TestAppContext, Toggled, VisualTestContext};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

const INSTALL: &str = "Install Tailscale in Software, then sign in.";
const TAKEN: &str = "Tailscale Serve already uses port 443. Choose a different HTTPS port.";
const CODE: &str = "sample_pairing-code";

pub(super) struct Remote {
    offline: Mutex<bool>,
    status: Mutex<Status>,
    devices: Mutex<Vec<Device>>,
    grants: Mutex<Vec<Scopes>>,
}

impl Default for Remote {
    fn default() -> Self {
        Self {
            offline: Mutex::default(),
            status: Mutex::new(Status {
                enabled: false,
                machine: Machine {
                    id: MachineId::generate().unwrap(),
                    name: "Studio".into(),
                },
                origin: None,
                sessions: 0,
                diagnostic: None,
            }),
            devices: Mutex::default(),
            grants: Mutex::default(),
        }
    }
}

impl RemoteBackend for Remote {
    fn status(&self) -> Result<Status, String> {
        if *self.offline.lock().unwrap() {
            return Err("Remote access unavailable.".into());
        }
        let mut status = self.status.lock().unwrap().clone();
        status.sessions = self.devices.lock().unwrap().len();
        Ok(status)
    }

    fn devices(&self) -> Result<DeviceList, String> {
        Ok(DeviceList {
            devices: self.devices.lock().unwrap().clone(),
        })
    }

    fn enable(&self, port: u16) -> Result<(), String> {
        if port == 443 {
            return Err(TAKEN.into());
        }
        let mut status = self.status.lock().unwrap();
        status.enabled = true;
        status.origin = Some(format!("https://desktop.example.org:{port}"));
        Ok(())
    }

    fn disable(&self) -> Result<(), String> {
        let mut status = self.status.lock().unwrap();
        status.enabled = false;
        status.origin = None;
        status.diagnostic = None;
        Ok(())
    }

    fn name(&self, name: String) -> Result<(), String> {
        self.status.lock().unwrap().machine.name = name;
        Ok(())
    }

    fn pair(&self, scopes: Scopes) -> Result<PairingGrant, String> {
        let status = self.status()?;
        let mut grants = self.grants.lock().unwrap();
        grants.push(scopes);
        Ok(PairingGrant {
            machine: status.machine,
            origin: status.origin.unwrap(),
            grant: format!("{CODE}-{}", grants.len()).into(),
            scopes,
            expires_at: SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_secs()
                + 300,
        })
    }

    fn revoke(&self, id: String) -> Result<(), String> {
        self.devices.lock().unwrap().retain(|device| device.device_id != id);
        Ok(())
    }
}

fn activate(cx: &mut VisualTestContext, role: Role, name: &str) {
    reach(cx, name);
    focused(cx, role, name);
    keypress(cx, if role == Role::Switch { "space" } else { "enter" });
}

fn edit(cx: &mut VisualTestContext, label: &str, value: &str) {
    reach(cx, label);
    focused(cx, Role::TextInput, label);
    keypress(cx, "ctrl-a");
    cx.simulate_input(value);
    cx.run_until_parked();
}

#[gpui::test]
fn keyboard_setup_recovers_from_missing_tailscale_and_a_busy_port(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let remote = Arc::new(Remote::default());
    remote.status.lock().unwrap().diagnostic = Some(INSTALL.into());
    backends.remote = remote.clone();
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 480., 400.);
    keypress(cx, "ctrl-l");
    for _ in 0..PageId::RemoteAccess.index() {
        keypress(cx, "down");
    }
    focused(cx, Role::Tab, "Remote Access");
    keypress(cx, "enter");
    resize(cx, 980., 720.);
    visible(cx, Role::Status, INSTALL);
    let tree = assert_window_tree(cx);
    assert_eq!(
        tree.assert_visible(Role::Switch, "Remote access").toggled,
        Some(Toggled::False)
    );
    assert_eq!(
        tree.assert_visible(Role::TextInput, "HTTPS port").value.as_deref(),
        Some("8443")
    );
    remote.status.lock().unwrap().diagnostic = None;
    keypress(cx, "f5");
    assert!(assert_window_tree(cx).find(Role::Status, INSTALL).is_none());

    edit(cx, "HTTPS port", "443");
    activate(cx, Role::Switch, "Remote access");
    visible(cx, Role::Status, TAKEN);
    assert!(!remote.status().unwrap().enabled);
    edit(cx, "HTTPS port", "9443");
    activate(cx, Role::Switch, "Remote access");
    visible(cx, Role::Status, "https://desktop.example.org:9443");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Status, TAKEN).is_none());
    assert_eq!(
        tree.assert_visible(Role::Switch, "Remote access").toggled,
        Some(Toggled::True)
    );

    edit(cx, "Machine name", "workshop");
    activate(cx, Role::Button, "Save name");
    assert_eq!(remote.status().unwrap().machine.name, "workshop");
    activate(cx, Role::Switch, "Remote access");
    assert!(!remote.status().unwrap().enabled);
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Status, "https://desktop.example.org:9443").is_none());
    assert_eq!(
        tree.assert_visible(Role::Switch, "Remote access").toggled,
        Some(Toggled::False)
    );
}

#[gpui::test]
fn interrupted_removal_can_finish_without_turning_access_back_on(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let remote = Arc::new(Remote::default());
    let message = "Remote access is off. The Tailscale route still needs to be removed.";
    {
        let mut status = remote.status.lock().unwrap();
        status.origin = Some("https://desktop.example.org:9443".into());
        status.diagnostic = Some(message.into());
    }
    backends.remote = remote.clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::RemoteAccess, w, cx));
    resize(cx, 980., 720.);
    visible(cx, Role::Status, message);
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Pair device").is_none());
    assert_eq!(
        tree.assert_visible(Role::TextInput, "HTTPS port").value.as_deref(),
        Some("9443")
    );
    activate(cx, Role::Button, "Finish turning off");
    focused(cx, Role::Switch, "Remote access");
    let status = remote.status().unwrap();
    assert!(!status.enabled && status.origin.is_none());
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Status, message).is_none());
    assert!(tree.find(Role::Button, "Finish turning off").is_none());
}

#[gpui::test]
fn pairing_offers_both_scopes_and_only_copies_the_grant_on_request(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let remote = Arc::new(Remote::default());
    remote.enable(HTTPS_PORT).unwrap();
    backends.remote = remote.clone();
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::RemoteAccess, w, cx));
    resize(cx, 980., 1000.);
    let clipboard =
        |cx: &mut VisualTestContext| cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    for (number, scope) in [(1, Scopes::PAIRING), (2, Scopes::READ_ONLY)] {
        if scope == Scopes::READ_ONLY {
            activate(cx, Role::Switch, "Read only");
        }
        let before = clipboard(cx);
        activate(cx, Role::Button, "Pair device");
        assert_eq!(clipboard(cx), before);
        assert_eq!(remote.grants.lock().unwrap().last(), Some(&scope));
        visible(cx, Role::Image, "Pairing QR code");
        assert_window_omits(cx, CODE);
        let code = format!("{CODE}-{number}");
        activate(cx, Role::Button, "Copy link");
        let link = format!("crowbar://pair?host=https%3A%2F%2Fdesktop.example.org%3A8443&code={code}");
        assert_eq!(clipboard(cx), Some(link));
        activate(cx, Role::Button, "Copy code");
        assert_eq!(clipboard(cx), Some(code));
        activate(cx, Role::Button, "Dismiss");
        assert!(assert_window_tree(cx).find(Role::Image, "Pairing QR code").is_none());
    }
    assert_eq!(*remote.grants.lock().unwrap(), [Scopes::PAIRING, Scopes::READ_ONLY]);
}

#[gpui::test]
fn remote_controls_stay_legible_in_light_dark_and_paper(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let remote = Arc::new(Remote::default());
    remote.enable(HTTPS_PORT).unwrap();
    backends.remote = remote;
    cx.update(crate::bind_settings_keys);
    let (view, cx) =
        cx.add_window_view(|w, cx| Settings::new_at_page(paths.clone(), backends, PageId::RemoteAccess, w, cx));
    resize(cx, 980., 720.);
    for theme in [
        builtin::nullkeel_light(),
        builtin::nullkeel_dark(),
        builtin::nullkeel_paper(),
        builtin::warm_paper(),
    ] {
        apply_theme(&paths, &theme.id, None);
        notify(cx, &view);
        let p = palette(cx, &view);
        assert_eq!(p.canvas, theme.colors.canvas);
        let theme = &theme.id;
        for background in [p.canvas, p.surface] {
            for ink in [p.text, p.muted] {
                assert!(contrast_ratio(ink, background) >= 4.5, "{theme}");
            }
            assert!(contrast_ratio(p.focus, background) >= 3., "{theme}");
        }
        assert!(contrast_ratio(p.on_accent, p.accent) >= 4.5, "{theme}");
        visible(cx, Role::Button, "Pair device");
        visible(cx, Role::Switch, "Read only");
    }
}

#[gpui::test]
fn revocation_needs_confirmation_and_removes_only_the_chosen_device(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let remote = Arc::new(Remote::default());
    remote.enable(HTTPS_PORT).unwrap();
    backends.remote = remote.clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 960.);
    click_control(cx, Role::Tab, "Remote Access");
    for (id, name, scopes) in [("one", "Tablet", Scopes::READ_ONLY), ("two", "Phone", Scopes::PAIRING)] {
        remote.devices.lock().unwrap().push(Device {
            device_id: id.into(),
            device_name: name.into(),
            scopes,
            created_at: 1_700_000_000,
            last_used_at: 1_700_123_456,
        });
    }
    keypress(cx, "f5");
    let tree = assert_window_tree(cx);
    assert_ne!(
        tree.assert_visible(Role::Label, "Tablet").id,
        tree.assert_visible(Role::Label, "Phone").id
    );
    click_control(cx, Role::Button, "Revoke Phone");
    activate(cx, Role::Button, "Cancel");
    assert_eq!(remote.devices().unwrap().devices.len(), 2);
    resize(cx, 480., 400.);
    activate(cx, Role::Button, "Revoke Phone");
    activate(cx, Role::Button, "Confirm revoke");
    let devices = remote.devices().unwrap().devices;
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].device_id, "one");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Revoke Tablet").is_some());
    assert!(tree.find(Role::Button, "Revoke Phone").is_none());
}

#[gpui::test]
fn the_whole_code_stays_beside_copy_in_a_compact_window_and_disappears_on_expiry(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let remote = Arc::new(Remote::default());
    remote.enable(HTTPS_PORT).unwrap();
    backends.remote = remote;
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::RemoteAccess, w, cx));
    resize(cx, 980., 720.);
    activate(cx, Role::Button, "Pair device");
    for (width, height) in [(480., 400.), (240., 350.)] {
        resize(cx, width, height);
        focused(cx, Role::Button, "Copy link");
        let tree = assert_window_tree(cx);
        let qr = tree.assert_visible(Role::Image, "Pairing QR code").bounds.unwrap();
        assert!((qr.width() - qr.height()).abs() <= 1., "{width} × {height}: {qr:?}");
    }
    cx.executor().advance_clock(std::time::Duration::from_secs(301));
    cx.run_until_parked();
    focused(cx, Role::Button, "Pair device");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Image, "Pairing QR code").is_none());
    assert!(tree.find(Role::Button, "Copy code").is_none());
}

fn poll(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(std::time::Duration::from_secs(11));
    cx.run_until_parked();
}

#[gpui::test]
fn losing_the_service_while_pairing_moves_focus_to_refresh(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let remote = Arc::new(Remote::default());
    remote.enable(HTTPS_PORT).unwrap();
    backends.remote = remote.clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::RemoteAccess, w, cx));
    resize(cx, 980., 720.);
    activate(cx, Role::Button, "Pair device");
    focused(cx, Role::Button, "Copy link");
    *remote.offline.lock().unwrap() = true;
    poll(cx);
    focused(cx, Role::Button, "Refresh");
    assert!(assert_window_tree(cx).find(Role::Image, "Pairing QR code").is_none());
    *remote.offline.lock().unwrap() = false;
    keypress(cx, "enter");
    visible(cx, Role::Button, "Pair device");
}

#[gpui::test]
fn a_transient_outage_preserves_the_machine_name_draft(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let remote = Arc::new(Remote::default());
    backends.remote = remote.clone();
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::RemoteAccess, w, cx));
    resize(cx, 980., 720.);
    edit(cx, "Machine name", "Workshop");
    *remote.offline.lock().unwrap() = true;
    poll(cx);
    *remote.offline.lock().unwrap() = false;
    poll(cx);
    let tree = assert_window_tree(cx);
    assert_eq!(
        tree.assert_visible(Role::TextInput, "Machine name").value.as_deref(),
        Some("Workshop")
    );
    activate(cx, Role::Button, "Save name");
    assert_eq!(remote.status().unwrap().machine.name, "Workshop");
}

#[gpui::test]
fn a_device_using_another_grant_does_not_hide_this_code(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let remote = Arc::new(Remote::default());
    remote.enable(HTTPS_PORT).unwrap();
    backends.remote = remote.clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::RemoteAccess, w, cx));
    resize(cx, 980., 900.);
    activate(cx, Role::Button, "Pair device");
    remote.devices.lock().unwrap().push(Device {
        device_id: "other".into(),
        device_name: "Tablet".into(),
        scopes: Scopes::READ_ONLY,
        created_at: 1_700_000_000,
        last_used_at: 1_700_123_456,
    });
    poll(cx);
    visible(cx, Role::Button, "Revoke Tablet");
    visible(cx, Role::Image, "Pairing QR code");
    focused(cx, Role::Button, "Copy link");
    remote.disable().unwrap();
    poll(cx);
    assert!(assert_window_tree(cx).find(Role::Image, "Pairing QR code").is_none());
    focused(cx, Role::Switch, "Remote access");
}

#[gpui::test]
fn a_failed_action_does_not_leave_an_outage_error_after_recovery(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let remote = Arc::new(Remote::default());
    remote.enable(HTTPS_PORT).unwrap();
    backends.remote = remote.clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::RemoteAccess, w, cx));
    resize(cx, 980., 720.);
    *remote.offline.lock().unwrap() = true;
    activate(cx, Role::Button, "Pair device");
    visible(cx, Role::Status, "Remote access unavailable.");
    *remote.offline.lock().unwrap() = false;
    poll(cx);
    visible(cx, Role::Button, "Pair device");
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "Remote access unavailable.")
            .is_none()
    );
}
