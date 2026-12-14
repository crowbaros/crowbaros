// SPDX-License-Identifier: MIT

use super::{Palette, pictures::Thumbnail};
use gpui::{Div, Role, prelude::*};

pub(super) fn preview(
    title: &str,
    label: &str,
    image: Option<&Thumbnail>,
    p: Palette,
    width: f32,
) -> gpui::Stateful<Div> {
    crowbar_ui::desktop_scene(image.map(|tile| tile.image.clone()), p, width)
        .id("desktop-preview")
        .role(Role::Status)
        .aria_label(format!("Desktop preview: {title} · {label}"))
}
