// SPDX-License-Identifier: MIT
use super::{Overlay, Palette, Pt, Sheet};
use crate::{
    capture_ui::{button, fresh, menu_item, panel},
    picker::{Aside, Picker, taller_tools},
    ui::hint,
};
use gpui::{prelude::*, *};

fn strip_height(count: usize) -> f32 {
    count as f32 * 56. + 6.
}

fn shows_thumbnails(size: Pt, count: usize, p: Palette) -> bool {
    size.x >= 640. && size.y >= strip_height(count) + 164. + 2. * taller_tools(p)
}

impl Overlay {
    pub(super) fn recent_strip(&self, picker: &Picker, size: Pt, p: Palette, cx: &mut Context<Self>) -> Option<Aside> {
        let count = self.model.read(cx).screenshots.recent().len();
        if count == 0 {
            return None;
        }
        let strip = panel(p)
            .absolute()
            .right(px(8.))
            .p(px(4.))
            .rounded(px(9.))
            .on_mouse_move(|_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation());
        if shows_thumbnails(size, count, p) {
            return Some(Aside {
                view: strip
                    .top(px((size.y - strip_height(count)) * 0.5))
                    .child(self.thumbnails(None, 52., p, cx)),
                width: 104.,
            });
        }
        let chip = button("recent-screenshots", format!("Recent ({count})"), p, false)
            .aria_keyshortcuts("H")
            .px(px(5.))
            .h(p.grow(24.))
            .text_size(p.interface.px(12.))
            .child(format!("Recent ({count})"))
            .on_click(cx.listener(|s, event, _, cx| {
                if fresh(event) && !s.busy && s.uncovered() {
                    s.set_sheet(Some(Sheet::Recents(0)));
                    cx.notify();
                }
            }));
        let at_top = picker.tools_at_top();
        Some(Aside {
            view: strip
                .when(!at_top, |d| d.top(px(6.)))
                .when(at_top, |d| d.bottom(px(6.)))
                .child(chip),
            width: p.grow(104.).into(),
        })
    }

    pub(super) fn thumbnails(
        &self,
        cursor: Option<usize>,
        height: f32,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let row = div()
            .id("recent-captures")
            .role(Role::Group)
            .aria_label("Recent screenshots")
            .flex()
            .gap(px(4.))
            .justify_center()
            .when(cursor.is_none(), Styled::flex_col)
            .when(cursor.is_some(), Styled::w_full);
        let captures = self.model.read(cx).screenshots.recent();
        let count = captures.len();
        let images = captures.iter().map(|saved| saved.thumbnail.clone()).collect::<Vec<_>>();
        row.children(images.into_iter().enumerate().map(|(index, thumbnail)| {
            let label = format!("Edit recent screenshot {}", index + 1);
            let tile = button(("recent", index), label.clone(), p, false)
                .px_0()
                .h(px(height))
                .w(px(80.))
                .min_w_0()
                .when(cursor.is_some(), |b| b.flex_1().max_w(px(96.)))
                .bg(rgb(p.surface_elevated))
                .map(|b| menu_item(b, (cursor == Some(index)).then_some(&self.focus), false, p))
                .child(img(thumbnail).size_full().object_fit(ObjectFit::Contain))
                .on_click(cx.listener(move |s, event, w, cx| {
                    if fresh(event)
                        && (if cursor.is_some() {
                            matches!(s.sheet, Some(Sheet::Recents(_)))
                        } else {
                            s.uncovered()
                        })
                        && s.model.read(cx).screenshots.recent().len() == count
                    {
                        s.recall(index, w, cx);
                    }
                }));
            hint(tile, label, p)
        }))
    }
}
