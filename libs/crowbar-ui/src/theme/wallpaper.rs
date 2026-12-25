// SPDX-License-Identifier: MIT

use crowbar_theme::wallpaper::{Origin, Plain, Status};
use gpui::{App, Context, Global};

struct UserWallpaper(Option<Status>);

impl Global for UserWallpaper {}

pub(super) fn install(updates: async_channel::Receiver<Option<Status>>, cx: &mut App) {
    cx.set_global(UserWallpaper(updates.try_recv().ok().flatten()));
    cx.spawn(async move |cx| {
        while let Ok(status) = updates.recv().await {
            cx.update(|cx| {
                if cx.try_global::<UserWallpaper>().is_some_and(|saved| saved.0 != status) {
                    cx.global_mut::<UserWallpaper>().0 = status;
                }
            });
        }
    })
    .detach();
}

/// Observe the saved picture through the application's theme subscription, even during a preview.
pub fn watch_user_wallpaper<T, F>(cx: &mut Context<T>, mut on_change: F) -> Option<Status>
where
    T: 'static,
    F: FnMut(&mut T, Option<Status>, &mut Context<T>) + 'static,
{
    super::ensure_theme(cx);
    let subscription = cx.observe_global::<UserWallpaper>(move |entity, cx| {
        on_change(entity, cx.global::<UserWallpaper>().0, cx);
    });
    cx.on_release(move |_, _| drop(subscription)).detach();
    cx.global::<UserWallpaper>().0
}

/// Describe the saved source without exposing a path or inferring that a picture belongs to a theme.
pub fn wallpaper_label(status: Option<Status>) -> &'static str {
    let Some(status) = status else {
        return "Wallpaper unavailable";
    };
    let (follows, pinned) = match (status.plain, status.origin) {
        (Some(Plain::Solid), _) => ("Solid color", "Solid color · Pinned"),
        (Some(Plain::Gradient), _) => ("Gradient", "Gradient · Pinned"),
        (None, None) => ("Built-in wallpaper", "Built-in wallpaper · Pinned"),
        (None, Some(Origin::Bundled)) => ("Theme wallpaper", "Theme wallpaper · Pinned"),
        (None, Some(Origin::Personal)) => ("Personal picture", "Personal picture · Pinned"),
        (None, Some(Origin::Ambiguous)) => ("Unverified picture", "Unverified picture · Pinned"),
    };
    if status.pinned() { pinned } else { follows }
}
