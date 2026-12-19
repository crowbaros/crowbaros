// SPDX-License-Identifier: MIT

use super::*;
impl Viewer {
    pub(crate) fn toggle_compare(&mut self, cx: &mut Context<Self>) {
        if self.previous.is_some() && self.can_change_file() && self.visible_raster().is_some() {
            self.comparing = !self.comparing;
            cx.notify();
        }
    }

    pub(crate) fn update_pill(&self, w: &Window) -> impl IntoElement + use<> {
        let p = self.palette;
        div()
            .absolute()
            .bottom_2()
            .left_0()
            .right_0()
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .py_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .rounded_full()
                    .px_2()
                    .bg(rgb(p.surface_elevated))
                    .child(
                        self.button(
                            "compare-previous",
                            if self.comparing {
                                "Show current"
                            } else {
                                "Updated · Compare"
                            },
                            ComparePrevious,
                            true,
                            w,
                        )
                        .aria_keyshortcuts("Control+Shift+D"),
                    )
                    .child(
                        self.button("dismiss-update", "Dismiss", Dismiss, true, w)
                            .aria_keyshortcuts("Escape"),
                    ),
            )
    }

    pub(crate) fn comparison(&self) -> Option<AnyElement> {
        if !self.comparing || self.fill.active {
            return None;
        }
        let old = self.previous.as_ref()?;
        let current = self.visible_raster()?;
        let p = self.palette;
        Some(
            div()
                .size_full()
                .flex()
                .gap_4()
                .p_4()
                .children([("Previous", old), ("Current", current)].into_iter().map(|(label, r)| {
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_2()
                        .child(div().text_color(rgb(p.muted)).child(label))
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .child(img(r.image.clone()).size_full().object_fit(ObjectFit::Contain)),
                        )
                }))
                .into_any_element(),
        )
    }
}
