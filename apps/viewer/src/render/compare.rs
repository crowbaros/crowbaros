// SPDX-License-Identifier: MIT

use super::*;
impl Viewer {
    pub(crate) fn update_pill(&self, w: &Window) -> impl IntoElement + use<> {
        let p = self.palette;
        div()
            .absolute()
            .bottom(px(8.))
            .left_0()
            .right_0()
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .py(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .rounded_full()
                    .px(px(8.))
                    .bg(rgb(p.surface_elevated))
                    .child(
                        self.button("compare-previous", "Updated · Compare", ComparePrevious, true, w)
                            .aria_keyshortcuts("Control+Shift+D"),
                    )
                    .child(
                        self.button("dismiss-update", "Dismiss", Dismiss, true, w)
                            .aria_keyshortcuts("Escape"),
                    ),
            )
    }
}
