// SPDX-License-Identifier: MIT

use super::is_followable;
use crate::{FollowDesktopWallpaper, FollowThemeWallpaper, PinLockScreen, SetWallpaper, app::Viewer};
use crowbar_actions::appearance::WallpaperTarget;
use gpui::{Div, IntoElement, Role, Stateful, Window, div, prelude::*, px, rgb};

pub(crate) fn pin_tools(view: &Viewer, w: &Window) -> [Stateful<Div>; 2] {
    let ready = !view.busy && view.wallpaper_source.is_some();
    [
        view.button("wallpaper", "Pin as wallpaper", SetWallpaper, ready, w)
            .aria_keyshortcuts("Control+Shift+W"),
        view.button("lock-screen", "Pin as lock screen", PinLockScreen, ready, w)
            .aria_keyshortcuts("Control+Shift+K"),
    ]
}

pub(crate) fn follow_tools(view: &Viewer, w: &Window) -> impl Iterator<Item = impl IntoElement> {
    let p = view.palette;
    let shown = view.wallpaper_source;
    let tools = [
        (
            WallpaperTarget::Desktop,
            "Desktop",
            view.button(
                "follow-theme-wallpaper",
                "Follow theme wallpaper",
                FollowThemeWallpaper,
                !view.busy,
                w,
            )
            .aria_keyshortcuts("Control+Alt+W"),
        ),
        (
            WallpaperTarget::Lock,
            "Lock screen",
            view.button(
                "follow-desktop-wallpaper",
                "Follow desktop wallpaper",
                FollowDesktopWallpaper,
                !view.busy,
                w,
            )
            .aria_keyshortcuts("Control+Alt+K"),
        ),
    ];
    tools
        .into_iter()
        .filter(move |(target, ..)| shown.is_some_and(|shown| is_followable(*target, shown)))
        .map(move |(_, place, follow)| {
            div()
                .id(place)
                .role(Role::Group)
                .aria_label(place)
                .flex()
                .flex_col()
                .items_start()
                .child(
                    div()
                        .pt(px(4.))
                        .px(px(10.))
                        .text_size(p.interface.px(12.))
                        .text_color(rgb(p.muted))
                        .child(place),
                )
                .child(follow)
        })
}
