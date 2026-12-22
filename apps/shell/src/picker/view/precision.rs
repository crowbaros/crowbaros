// SPDX-License-Identifier: MIT
use crate::{capture::FrozenOutput, capture_ui::rect, theme::Palette};
use crowbar_markup::Point as Pt;
use gpui::{prelude::*, *};
use std::sync::Arc;

pub(super) fn guides(pointer: Pt) -> Div {
    div()
        .absolute()
        .inset_0()
        .debug_selector(|| "Capture guides".into())
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, w, _| {
                    let pixel = px(1. / w.scale_factor());
                    let x = px(pointer.x).clamp(px(0.), (bounds.size.width - pixel).max(px(0.)));
                    let y = px(pointer.y).clamp(px(0.), (bounds.size.height - pixel).max(px(0.)));
                    let horizontal = Bounds::new(bounds.origin + point(px(0.), y), size(bounds.size.width, pixel));
                    let vertical = Bounds::new(bounds.origin + point(x, px(0.)), size(pixel, bounds.size.height));
                    for line in [horizontal, vertical] {
                        w.paint_quad(fill(line, rgba(0x080d12dc)));
                    }
                    let mut at = px(0.);
                    while at < bounds.size.width {
                        let dash = Bounds::new(horizontal.origin + point(at, px(0.)), size(px(4.), pixel));
                        w.paint_quad(fill(dash.intersect(&horizontal), rgba(0xffffffec)));
                        at += px(8.);
                    }
                    let mut at = px(0.);
                    while at < bounds.size.height {
                        let dash = Bounds::new(vertical.origin + point(px(0.), at), size(pixel, px(4.)));
                        w.paint_quad(fill(dash.intersect(&vertical), rgba(0xffffffec)));
                        at += px(8.);
                    }
                },
            )
            .size_full(),
        )
}

fn magnify(bounds: Bounds<Pixels>, center: (u32, u32), scale: u8, frozen: &FrozenOutput, w: &mut Window) {
    let step = px(f32::from(scale));
    let half = step / 2.;
    let origin = bounds.center() - point(half, half);
    let cols = (bounds.size.width / step / 2.).ceil() as i32;
    let rows = (bounds.size.height / step / 2.).ceil() as i32;
    let pixel = px(1. / w.scale_factor());
    w.with_content_mask(Some(ContentMask { bounds }), |w| {
        for row in -rows..=rows {
            let Some(y) = center.1.checked_add_signed(row) else {
                continue;
            };
            for col in -cols..=cols {
                let Some(x) = center.0.checked_add_signed(col) else {
                    continue;
                };
                if let Some(color) = frozen.rgb((x, y)) {
                    let at = origin + point(step * col as f32, step * row as f32);
                    let mut tile = fill(Bounds::new(at, size(step, step)), rgb(color));
                    if scale >= 8 {
                        let grid = if crowbar_theme::contrast_ratio(color, 0) >= 4.5 {
                            rgba(0x00000032)
                        } else {
                            rgba(0xffffff27)
                        };
                        tile = tile
                            .border_widths(Edges {
                                top: pixel,
                                left: pixel,
                                ..Default::default()
                            })
                            .border_color(grid);
                    }
                    w.paint_quad(tile);
                }
            }
        }
        let cell = Bounds::new(origin, size(step, step));
        w.paint_quad(outline(cell.dilate(pixel), black(), BorderStyle::Solid).border_widths(pixel));
        w.paint_quad(outline(cell, white(), BorderStyle::Solid).border_widths(pixel));
    });
}

fn position(pointer: f32, limit: f32, side: f32) -> f32 {
    let last = (limit - side - 4.).max(0.);
    let first = 4f32.min(last);
    if pointer + 20. <= last {
        pointer + 20.
    } else if pointer - side - 20. >= first {
        pointer - side - 20.
    } else if pointer < limit / 2. {
        last
    } else {
        first
    }
}

pub(super) fn loupe(
    frozen: &Arc<FrozenOutput>,
    pointer: Pt,
    viewport: Pt,
    center: (u32, u32),
    dimensions: Option<String>,
    scale: u8,
    p: Palette,
) -> Div {
    let room = viewport.x.max(viewport.y) / 2.;
    let side = (viewport.x.min(viewport.y).min(room) - 8.)
        .floor()
        .clamp(1., p.grow(144.).into());
    let compact = side < f32::from(p.grow(120.));
    let x = position(pointer.x, viewport.x, side);
    let y = position(pointer.y, viewport.y, side);
    let color = frozen.rgb(center).unwrap_or_default();
    let source = frozen.clone();
    let coords = format!("{}, {}", center.0, center.1);
    let hex = format!("#{color:06X}");
    let readout = match &dimensions {
        Some(size) => format!("{scale}× · {coords} · {size} · {hex}"),
        None => format!("{scale}× · {coords} · {hex}"),
    };
    rect(x, y, side, side)
        .debug_selector(|| "Pixel loupe".into())
        .flex()
        .flex_col()
        .p(px(5.))
        .gap(px(3.))
        .border_1()
        .border_color(rgb(p.line))
        .rounded(px(11.))
        .shadow_md()
        .bg(rgb(p.canvas))
        .font(p.mono.font())
        .text_size(p.mono.px(if compact { 10. } else { 11. }))
        .line_height(p.mono.line(14.))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, w, _| magnify(bounds, center, scale, &source, w),
            )
            .flex_1()
            .w_full()
            .bg(rgb(p.surface)),
        )
        .child(
            div()
                .id("loupe-readout")
                .role(Role::Status)
                .aria_label(readout)
                .flex()
                .flex_col()
                .px(px(2.))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(5.))
                        .child(div().min_w_0().truncate().child(coords))
                        .when(!compact, |d| {
                            d.child(div().flex_none().text_color(rgb(p.muted)).child(format!("{scale}×")))
                        }),
                )
                .when_some(dimensions, |d, text| {
                    d.child(
                        div()
                            .debug_selector(|| "Selection dimensions".into())
                            .truncate()
                            .child(text),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .child(
                            crowbar_ui::compact::color_sample(p.ui, color)
                                .size(px(10.))
                                .flex_none()
                                .rounded_full(),
                        )
                        .child(div().min_w_0().truncate().child(hex)),
                ),
        )
}
