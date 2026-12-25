// SPDX-License-Identifier: MIT
//! Looks again for the chosen fonts when a font comes, changes or goes.

use super::{FontBook, FontFiles, FontRole, Search};
use crowbar_fs::dir_watcher::{SnapshotWatcher, WatchHandle};
use crowbar_theme::fontconfig::FontFolders;
use gpui::App;

struct Watch {
    _watch: Option<WatchHandle>,
}

impl gpui::Global for Watch {}

pub(super) fn follow(cx: &mut App) {
    if cx.default_global::<Search>().chosen.is_default() || cx.has_global::<Watch>() || cx.has_global::<FontFiles>() {
        return;
    }
    cx.set_global(Watch { _watch: None });
    let (changed, changes) = async_channel::bounded(1);
    let started = cx.background_executor().spawn(async move {
        let home = std::env::home_dir()?;
        let folders = FontFolders::for_person(&home).ok()?;
        let watch = folders.watch_in_thread("font-folders", move |_| {
            !matches!(changed.try_send(()), Err(async_channel::TrySendError::Closed(())))
        });
        watch.ok()
    });
    cx.spawn(async move |cx| {
        let watch = started.await;
        cx.update(|cx| {
            cx.set_global(Watch { _watch: watch });
            let chosen = cx.default_global::<Search>().chosen;
            for role in FontRole::ALL {
                FontBook::look_for(role, role.of(chosen), cx);
            }
        });
        while changes.recv().await.is_ok() {
            cx.update(FontBook::look_again);
        }
    })
    .detach();
}
