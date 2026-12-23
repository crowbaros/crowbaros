// SPDX-License-Identifier: MIT
//! Pure GPUI view modules reading cached state snapshots from [`crate::controller::FilesController`].
//! No module under `views/` performs filesystem I/O or spawns external processes.

pub(crate) mod folder_menu;
pub(crate) mod header;
mod icons;
pub(crate) mod inspector;
mod menu;
pub(crate) mod open_with;
pub(crate) mod overlays;
pub(crate) mod panes;
mod selection;
pub(crate) mod sidebar;

use crate::{FilesApp, controller::FilesController, fs_model::Entry};
use crowbar_ui::{TEXT_BODY, UiPalette};
use gpui::{Context, Div, ImageSource, ObjectFit, Render, Role, Stateful, Window, div, img, prelude::*, px, rgb};

fn preview_image(
    ctrl: &FilesController,
    entry: &Entry,
    place: &'static str,
    (width, height): (f32, f32),
) -> Option<Stateful<Div>> {
    let source = if ctrl.can_preview_image(entry) {
        ImageSource::from(entry.path.clone())
    } else {
        ctrl.photo.picture(&entry.path)?.into()
    };
    Some(
        div()
            .id("preview-image")
            .role(Role::Image)
            .aria_label(format!("Preview of {}", entry.name))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                img(source)
                    .debug_selector(|| place.into())
                    .max_w(px(width))
                    .max_h(px(height))
                    .object_fit(ObjectFit::Contain)
                    .rounded(px(4.)),
            ),
    )
}

fn loading_preview(p: UiPalette) -> Stateful<Div> {
    div()
        .id("preview-loading")
        .role(Role::Status)
        .aria_label("Loading preview…")
        .flex()
        .items_center()
        .justify_center()
        .text_size(p.interface.px(TEXT_BODY))
        .text_color(rgb(p.muted))
        .child("Loading preview…")
}

fn elide_end(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        let mut trimmed: String = prefix.chars().take(max_chars.saturating_sub(1)).collect();
        trimmed.push('…');
        trimmed
    } else {
        prefix
    }
}

impl Render for FilesApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.prepare_frame(window, cx);
        let compact = self.picker.is_some() && window.viewport_size().width < px(540.);
        let center_bar = panes::render_center_bars(self, p, cx);
        let footer_notice = panes::render_footer_notice(self, p, cx);
        let overlay = overlays::render_overlay(self, window, p, cx);

        let mut panes_row = div().flex_1().min_h(px(0.)).flex();
        for idx in 0..self.controller.panes.len() {
            panes_row = panes_row.child(panes::render_pane(self, idx, p, window, cx));
        }

        self.navigation.begin();
        let header = (!compact).then(|| header::render_header(self, window, p, cx));
        let sidebar = (!compact).then(|| sidebar::render_sidebar(self, p, cx));
        let browser = div()
            .id("files-content")
            .size_full()
            .flex()
            .flex_col()
            .when(overlay.is_some(), |d| {
                d.role(gpui::Role::Group)
                    .aria_label("File browser")
                    .a11y_synthetic_children(|builder| builder.parent_node().set_hidden())
            })
            .when(compact, |d| d.child(header::picker_location(self, p, cx)))
            .when_some(header, gpui::ParentElement::child)
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .when_some(sidebar, gpui::ParentElement::child)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .flex()
                            .flex_col()
                            .when_some(center_bar, gpui::ParentElement::child)
                            .child(panes_row)
                            .when_some(footer_notice, gpui::ParentElement::child),
                    )
                    .when(!compact && self.controller.saved.show_inspector, |d| {
                        d.child(inspector::render_inspector(self, window, p, cx))
                    }),
            )
            .when_some(self.picker.as_ref(), |d, spec| {
                d.child(self.picker_bar(spec, window, p, cx))
            });
        self.root_element(p, window, cx)
            .id("file-browser")
            .role(gpui::Role::Group)
            .aria_label("Files")
            .child(browser)
            .when_some(overlay, gpui::ParentElement::child)
    }
}
