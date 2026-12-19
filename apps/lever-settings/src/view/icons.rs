// SPDX-License-Identifier: MIT
use gpui::{Svg, prelude::*, px, rgb, svg};

#[derive(Clone, Copy)]
pub(super) enum Icon {
    Harnesses,
    Threads,
    Projects,
    General,
    Providers,
    Capabilities,
    Star(bool),
    Earlier,
    Later,
    Expand(bool),
    Disclosure(bool),
    Check,
    Warning,
    Lock,
    Progress,
    Close,
}

impl Icon {
    pub(super) fn progress(size: f32, color: u32) -> impl IntoElement {
        Self::Progress.draw(size, color).with_timed_transformation(
            gpui::TimedTransformation::new(std::time::Duration::from_secs(1))
                .to(gpui::Transformation::rotate(gpui::radians(std::f32::consts::TAU))),
        )
    }

    pub(super) fn draw(self, size: f32, color: u32) -> Svg {
        let path = match self {
            Self::Harnesses => "M3 7 12 3 21 7 12 11Z M3 12 12 16 21 12 M3 17 12 21 21 17",
            Self::Threads => "M8 18 3 21V6Q3 3 6 3H18Q21 3 21 6V15Q21 18 18 18Z M8 8H16 M8 13H13",
            Self::Projects => "M3 6Q3 4 5 4H10L13 7H19Q21 7 21 9V18Q21 20 19 20H5Q3 20 3 18Z M3 10H21",
            Self::Providers => "M4 4H20V10H4Z M4 14H20V20H4Z M7 7H9 M7 17H9",
            Self::Capabilities => {
                "M3 12H9Q12 12 12 9V7Q12 5 14 5H21 M17 1L21 5L17 9 M9 12Q12 12 12 15V17Q12 19 14 19H21 M17 15L21 19L17 23"
            }
            Self::General => {
                "M3 7H7 M13 7H21 M3 17H12 M18 17H21 M7 7a3 3 0 1 0 6 0a3 3 0 1 0-6 0 M12 17a3 3 0 1 0 6 0a3 3 0 1 0-6 0"
            }
            Self::Star(_) => "M12 2.5 15 8.6 21.7 9.6 16.9 14.3 18 21 12 17.8 6 21 7.1 14.3 2.3 9.6 9 8.6Z",
            Self::Earlier => "M5 10 12 3 19 10 M12 4V21",
            Self::Later => "M5 14 12 21 19 14 M12 20V3",
            Self::Expand(true) => "M5 15 12 8 19 15",
            Self::Disclosure(false) => "M9 5 16 12 9 19",
            Self::Expand(false) | Self::Disclosure(true) => "M5 9 12 16 19 9",
            Self::Check => "M4 12 10 18 20 6",
            Self::Warning => "M12 3 22 20H2Z M12 9V13 M12 16.5V17",
            Self::Lock => "M5 10H19V21H5Z M8 10V7a4 4 0 1 1 8 0V10 M12 14V17",
            Self::Progress => "M12 3a9 9 0 1 1-9 9",
            Self::Close => "M6 6 18 18 M18 6 6 18",
        };
        let fill = if matches!(self, Self::Star(true)) {
            "black"
        } else {
            "none"
        };
        let data = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="{path}" fill="{fill}" stroke="black" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/></svg>"#
        );
        svg()
            .data(data.as_bytes())
            .size(px(size))
            .flex_none()
            .text_color(rgb(color))
    }
}
