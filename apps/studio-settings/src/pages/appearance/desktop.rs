// SPDX-License-Identifier: MIT

use super::{Palette, pictures::Thumbnail};
use gpui::{Div, Role, prelude::*};

pub(super) fn preview(
    title: &str,
    label: &str,
    image: Option<&Thumbnail>,
    p: Palette,
    width: f32,
    style: crowbar_theme::style::SurfaceStyle,
) -> gpui::Stateful<Div> {
    crowbar_ui::styled_desktop_scene(image.map(|tile| tile.image.clone()), p, width, style)
        .id("desktop-preview")
        .role(Role::Status)
        .aria_label(format!("Desktop preview: {title} · {label}"))
}
