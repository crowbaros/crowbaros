// SPDX-License-Identifier: MIT

use super::*;
use crowbar_protocol::launcher::TimeFormat;
use crowbar_theme::{builtin::high_contrast_dark, lock_screen::LockScreenLayout};
use gpui::{Context, Render, TestAppContext, Window};

struct Preview(Face);

impl Render for Preview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.0.still(Words {
            time: "10:09 AM".into(),
            date: "Wednesday, September 30".into(),
            person: "Robin".into(),
        })
    }
}

fn preview(layout: LockScreenLayout, by: f32) -> Face {
    let geometry = Geometry::new(layout, (1920., 1080.), TimeFormat::TwelveHour);
    let mut face = Face::plain(
        geometry,
        UiPalette::default(),
        SurfaceStyle::default(),
        ClockDim::default(),
    );
    face.scale = by;
    face
}

#[gpui::test]
fn a_preview_is_the_whole_lock_screen_made_smaller(cx: &mut TestAppContext) {
    for layout in LockScreenLayout::ALL {
        let places = |by: f32, cx: &mut TestAppContext| {
            let (_, cx) = cx.add_window_view(|_, _| Preview(preview(layout, by)));
            cx.run_until_parked();
            [
                "Lock time",
                "Lock date",
                "Sign-in card",
                "Password field",
                "Unlock",
                "Sign-in status",
            ]
            .map(|name| cx.debug_bounds(name).unwrap())
        };
        let whole = places(1., cx);
        let small = places(0.2, cx);
        for (whole, small) in whole.into_iter().zip(small) {
            for (one, other) in [
                (whole.left(), small.left()),
                (whole.top(), small.top()),
                (whole.size.width, small.size.width),
                (whole.size.height, small.size.height),
            ] {
                assert!((one * 0.2 - other).abs() <= px(1.), "{layout}: {whole:?} {small:?}");
            }
        }
    }
}

#[gpui::test]
fn high_contrast_draws_every_edge_two_pixels_wide(cx: &mut TestAppContext) {
    let palette = UiPalette::from_theme(&high_contrast_dark());
    let mut face = preview(LockScreenLayout::Centered, 1.);
    face.style = palette.surface_style(crowbar_theme::style::StyleSettings::default());
    face.palette = palette;
    let (_, cx) = cx.add_window_view(|_, _| Preview(face));
    cx.run_until_parked();
    let parts = ["Sign-in card", "Password field", "Sign-in avatar"].map(|name| cx.debug_bounds(name).unwrap());
    cx.update(|window, _| {
        let scale = window.scale_factor();
        for part in parts {
            let edge = window
                .painted_quads()
                .into_iter()
                .filter(|quad| quad.bounds == part.scale(scale) && quad.border_color.a > 0.)
                .map(|quad| quad.border_widths.left.0)
                .fold(0., f32::max);
            assert_eq!(edge, 2. * scale, "{part:?}");
        }
    });
}
