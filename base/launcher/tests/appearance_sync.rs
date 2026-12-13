// SPDX-License-Identifier: MIT

mod bus;

use bus::{Bus, OPT_IN};
use crowbar_actions::appearance::{self, AppStatus, AppearancePaths, AppearanceSetArgs, NoAnimations, Theme};
use std::{
    collections::HashMap,
    fs,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use zvariant::OwnedValue;

struct Terminal {
    reject: Arc<AtomicBool>,
    paths: AppearancePaths,
}

#[zbus::interface(name = "org.gtk.Actions")]
impl Terminal {
    fn activate(&self, name: &str, args: Vec<OwnedValue>, data: HashMap<String, OwnedValue>) -> zbus::fdo::Result<()> {
        let store = self.paths.theme_store();
        let lock = store
            .lock_appearance()
            .map_err(|_| zbus::fdo::Error::Failed("still locked".into()))?;
        if name == "reload-config"
            && args.is_empty()
            && data.is_empty()
            && lock.current().theme_id() == "nullkeel-light"
            && fs::read_to_string(store.config_dir().join("ghostty.conf"))
                .is_ok_and(|text| text.contains("background = #f4f7f9"))
            && !self.reject.load(Ordering::Acquire)
        {
            Ok(())
        } else {
            Err(zbus::fdo::Error::Failed("the application declined the reload".into()))
        }
    }
}

#[test]
fn an_existing_terminal_can_refuse_a_reload_and_accept_a_retry_without_another_save() {
    if std::env::var(OPT_IN).as_deref() != Ok("1") {
        eprintln!("skipped: set {OPT_IN}=1 to start a private test bus");
        return;
    }
    let bus = Bus::start().unwrap();
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("crowbaros"), home.path().join("themes"))
        .with_session_bus(bus.address());
    fs::create_dir(home.path().join("ghostty")).unwrap();
    fs::write(
        home.path().join("ghostty/config"),
        "config-file = ../crowbaros/ghostty.conf\n",
    )
    .unwrap();
    let save = |theme| {
        appearance::set_with_motion(
            &paths,
            &AppearanceSetArgs {
                theme: Some(theme),
                ..Default::default()
            },
            &NoAnimations,
        )
        .unwrap()
    };
    assert_eq!(save(Theme::Dark).applications.unwrap().ghostty, AppStatus::NotRunning);
    let reject = Arc::new(AtomicBool::new(true));
    let _service = zbus::blocking::connection::Builder::address(bus.address().as_str())
        .unwrap()
        .name("com.mitchellh.ghostty")
        .unwrap()
        .serve_at(
            "/com/mitchellh/ghostty",
            Terminal {
                reject: reject.clone(),
                paths: paths.clone(),
            },
        )
        .unwrap()
        .build()
        .unwrap();
    let saved = save(Theme::Light);
    assert_eq!(saved.applications.unwrap().ghostty, AppStatus::ReloadFailed);
    let warning = saved.theme_sync_warning.unwrap();
    assert!(warning.contains("Appearance saved") && warning.contains("Ghostty") && warning.contains("restart"));
    assert!(!warning.contains('/') && !warning.contains("declined"));
    let before = paths.theme_store().active_fingerprint();
    reject.store(false, Ordering::Release);
    let result = appearance::sync_apps(&paths).unwrap();
    assert_eq!(result.ghostty, AppStatus::ReloadRequested);
    assert_eq!(result.revision, 2);
    assert_eq!(paths.theme_store().active_fingerprint(), before);
}
