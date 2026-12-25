// SPDX-License-Identifier: MIT

mod field;
mod scan;
mod worker;

pub(super) use field::Writing;
pub(super) use worker::Worker;

use crowbar_actions::{
    spelling::{self, SpellingPaths, SpellingWordArgs},
    watch::SpellingWatcher,
};
use crowbar_protocol::launcher::{SpellingEdit, SpellingSnapshot};

pub(super) fn install(cx: &mut gpui::App) {
    let Ok(paths) = SpellingPaths::for_user() else { return };
    let (sender, updates) = async_channel::bounded(1);
    let watch_paths = paths.clone();
    let task = crowbar_ui::spelling::subscribe(cx, move || {
        let sender = sender.clone();
        subscribe(watch_paths.clone(), move |snapshot| sender.force_send(snapshot).is_ok()).ok()
    });
    cx.spawn(async move |cx| {
        let watch = task.await;
        cx.update(|cx| crowbar_ui::spelling::install(watch, updates, move |edit| change(&paths, edit), cx));
    })
    .detach();
}

fn subscribe(
    paths: SpellingPaths,
    mut publish: impl FnMut(Option<SpellingSnapshot>) -> bool + Send + 'static,
) -> Result<crowbar_actions::watch::WatchHandle, crowbar_actions::ActionError> {
    SpellingWatcher::spawn_with(paths, move |saved| {
        publish(saved.ok().map(|snapshot| SpellingSnapshot {
            enabled: snapshot.enabled,
            words: if snapshot.enabled { snapshot.words } else { Vec::new() },
        }))
    })
}

fn change(paths: &SpellingPaths, edit: SpellingEdit) -> Result<(), crowbar_ui::spelling::SaveError> {
    match edit {
        SpellingEdit::Add(word) => spelling::add(paths, &SpellingWordArgs { word }),
        SpellingEdit::Remove(word) => spelling::remove(paths, &SpellingWordArgs { word }),
    }
    .map(drop)
    .map_err(|_| crowbar_ui::spelling::SaveError::Failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_actions::spelling::SpellingSetArgs;
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn editor_observes_the_first_save_and_shares_explicit_edits_with_the_person() {
        let home = tempfile::tempdir().unwrap();
        let paths = SpellingPaths::in_dir(home.path().join("config"));
        let listen = || {
            let (tx, rx) = mpsc::channel();
            let watch = subscribe(paths.clone(), move |next| tx.send(next).is_ok()).unwrap();
            (watch, move || {
                rx.recv_timeout(Duration::from_secs(30)).unwrap().unwrap()
            })
        };
        let (watch, next) = listen();
        assert!(next().enabled);
        let lock = home.path().join("config/spelling.lock");
        std::fs::create_dir_all(&lock).unwrap();
        assert_eq!(
            change(&paths, SpellingEdit::Add("Northwind".into())),
            Err(crowbar_ui::spelling::SaveError::Failed)
        );
        assert!(spelling::snapshot(&paths).unwrap().words.is_empty());
        std::fs::remove_dir(lock).unwrap();
        change(&paths, SpellingEdit::Add("Northwind".into())).unwrap();
        assert_eq!(next().words, ["Northwind"]);
        assert_eq!(spelling::snapshot(&paths).unwrap().words, ["Northwind"]);
        spelling::set(&paths, &SpellingSetArgs { enabled: false }).unwrap();
        let off = next();
        assert!(!off.enabled && off.words.is_empty());
        drop(watch);
        spelling::set(&paths, &SpellingSetArgs { enabled: true }).unwrap();
        let (_watch, next) = listen();
        assert_eq!(next().words, ["Northwind"]);
        change(&paths, SpellingEdit::Remove("northwind".into())).unwrap();
        assert!(next().words.is_empty());
        assert!(spelling::snapshot(&paths).unwrap().words.is_empty());
    }
}
