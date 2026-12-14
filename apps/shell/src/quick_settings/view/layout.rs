// SPDX-License-Identifier: MIT

use gpui::{Pixels, Size, px};

pub(super) struct Layout {
    pub compact: bool,
    pub icons: bool,
    pub top: f32,
    pub side: f32,
    pub pad: f32,
    pub inset: f32,
    pub action: f32,
    pub line: f32,
    pub gap: f32,
}

impl Layout {
    pub(super) fn fit(viewport: Size<Pixels>) -> Self {
        if viewport.width < px(350.) || viewport.height < px(256.) {
            Self {
                compact: true,
                icons: viewport.width < px(296.),
                top: 4.,
                side: 8.,
                pad: 3.,
                inset: 2.,
                action: 26.,
                line: 16.,
                gap: 2.,
            }
        } else {
            Self {
                compact: false,
                icons: false,
                top: 8.,
                side: 12.,
                pad: 6.,
                inset: 5.,
                action: 32.,
                line: 18.,
                gap: 6.,
            }
        }
    }
}
