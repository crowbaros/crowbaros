// SPDX-License-Identifier: MIT

use crate::{layout::Layout, theme::Palette};
pub(crate) use crowbar_ui::scroll::{follow, read, target};
use gpui::{ScrollHandle, Window, prelude::*};

pub(crate) fn bar(handle: &ScrollHandle, p: Palette, window: &Window) -> impl IntoElement {
    bar_named("page-scroll", handle, p, window)
}

pub(crate) fn bar_named(id: &'static str, handle: &ScrollHandle, p: Palette, window: &Window) -> impl IntoElement {
    crowbar_ui::scroll::bar(id, handle, p, Layout::fit(window) == Layout::Compact)
}
