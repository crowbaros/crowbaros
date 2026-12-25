// SPDX-License-Identifier: MIT

use super::{
    Page, Settings, Tools, controls, edit,
    parts::{Group, Item, Measures, note, row, section},
};
use crowbar_actions::fulcrum::FulcrumBridge;
use crowbar_theme::cursor::{Family, Size};
use crowbar_ui::{CursorShape, TEXT_SUPPORTING};
use gpui::{Context, Div, Window, div, img, prelude::*, px, rgb};
use std::{rc::Rc, sync::Arc};

pub(super) struct Controls {
    family: Group,
    size: Group,
    checking: bool,
    note: Option<&'static str>,
}

impl Controls {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            family: Group::new("Cursor style", Family::ALL.len(), cx),
            size: Group::new("Cursor size", Size::ALL.len(), cx),
            checking: false,
            note: None,
        }
    }

    pub(super) fn focus(&self, chosen: Family, window: &mut Window, cx: &mut Context<Settings>) {
        let at = Family::ALL.iter().position(|family| *family == chosen);
        self.family.focus(at.unwrap_or(0), window, cx);
    }

    pub(super) fn check(&mut self, bridge: Arc<dyn FulcrumBridge>, cx: &mut Context<Settings>) {
        if std::mem::replace(&mut self.checking, true) {
            return;
        }
        let query = cx.background_executor().spawn(async move { bridge.supports_cursor() });
        cx.spawn(async move |this, cx| {
            let answer = query.await;
            let _ = this.update(cx, |this, cx| {
                let cursor = &mut controls(this).cursor;
                cursor.checking = false;
                cursor.note = match answer {
                    Ok(true) => None,
                    Ok(false) => Some("This desktop keeps its own cursor. The choice is still saved."),
                    Err(_) => Some("Could not ask the desktop about cursors. The choice is still saved."),
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render(&self, page: &Page<'_>, m: Measures, tools: &Tools<'_, '_>) -> Div {
        let p = tools.palette;
        let cursor = page.state.preferences().cursor;
        let families = Family::ALL
            .map(|family| {
                let shapes = [CursorShape::Arrow, CursorShape::Pointer, CursorShape::Text];
                let face = div()
                    .h(px(64.))
                    .w_full()
                    .rounded(px(6.))
                    .bg(rgb(p.surface))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(10.))
                    .children(shapes.map(|shape| img(shape.image(family)).size(px(24.)).flex_none()));
                Item::new(family.to_string(), family == cursor.family, face)
            })
            .into();
        let sizes = Size::ALL
            .map(|size| {
                let pixels = size.pixels();
                let face = div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .h(px(48.))
                            .flex()
                            .items_end()
                            .child(img(CursorShape::Arrow.image(cursor.family)).size(px(pixels.into()))),
                    )
                    .child(
                        div()
                            .text_size(p.interface.px(TEXT_SUPPORTING))
                            .child(pixels.to_string()),
                    );
                Item::new(size.to_string(), size == cursor.size, face)
            })
            .into();
        section("Cursor", p)
            .child(row(
                "Style",
                self.family.pictures(
                    families,
                    3,
                    page.editable,
                    Rc::new(|this, at, cx| edit(this, cx, |preferences| preferences.cursor.family = Family::ALL[at])),
                    tools,
                ),
                m,
                p,
            ))
            .child(row(
                "Size",
                self.size.strip(
                    sizes,
                    60. + f32::from(p.grow(18.)),
                    page.editable,
                    Rc::new(|this, at, cx| edit(this, cx, |preferences| preferences.cursor.size = Size::ALL[at])),
                    tools,
                ),
                m,
                p,
            ))
            .when_some(self.note, |d, text| {
                d.child(tools.status("cursor-support", text, p.muted))
            })
            .when(self.note.is_none(), |d| {
                d.child(note("Some apps bring their own cursors.", p))
            })
    }
}
