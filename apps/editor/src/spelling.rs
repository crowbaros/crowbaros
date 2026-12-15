// SPDX-License-Identifier: MIT

use crowbar_actions::{
    spelling::{self, SpellingPaths, SpellingWordArgs},
    watch::SpellingWatcher,
};
use crowbar_protocol::launcher::{SpellingEdit, SpellingSnapshot};

pub(super) fn install(cx: &mut gpui::App) {
    let Ok(paths) = SpellingPaths::for_user() else { return };
    let (sender, updates) = async_channel::bounded(1);
    let subscribe = paths.clone();
    let task = cx.background_executor().spawn(async move {
        SpellingWatcher::spawn_with(subscribe, move |saved| {
            sender
                .force_send(saved.ok().map(|snapshot| SpellingSnapshot {
                    enabled: snapshot.enabled,
                    words: snapshot.words,
                }))
                .is_ok()
        })
    });
    cx.spawn(async move |cx| {
        if let Ok(watch) = task.await {
            cx.update(|cx| crowbar_ui::spelling::install(watch, updates, move |edit| change(&paths, edit), cx));
        }
    })
    .detach();
}

fn change(paths: &SpellingPaths, edit: SpellingEdit) {
    let _ = match edit {
        SpellingEdit::Add(word) => spelling::add(paths, &SpellingWordArgs { word }),
        SpellingEdit::Remove(word) => spelling::remove(paths, &SpellingWordArgs { word }),
    };
}
