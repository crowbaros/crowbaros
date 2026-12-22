use crate::layout::Layout;
use crate::storage::{StorageReport, Volume};
use crate::system_info::format_bytes;
use crate::theme::Palette;
use chrono::DateTime;
use crowbar_actions::snapshots::Snapshot;
use crowbar_actions::time_format::TimeFormat;
use crowbar_ui::{TEXT_BODY, TEXT_LABEL, TEXT_SUPPORTING, card, section_header};
use gpui::{Div, Role, Window, div, prelude::*, px, rgb};

fn space(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 if bytes.is_multiple_of(1024) => format!("{} KiB", bytes / 1024),
        1024..1_048_576 => format!("{:.1} KiB", bytes as f64 / 1024.),
        _ => format_bytes(bytes),
    }
}

pub(super) fn section(p: Palette, window: &Window) -> Div {
    if Layout::fit(window) == Layout::Compact {
        div().flex().flex_col().gap_3().line_height(p.interface.line(17.))
    } else {
        card(p)
    }
}

pub(super) fn message(text: &str, id: &'static str, p: Palette) -> impl IntoElement {
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(text.to_owned())
        .text_size(p.interface.px(TEXT_BODY))
        .text_color(rgb(p.muted))
        .child(text.to_owned())
}

fn volume_row(index: usize, volume: &Volume, stacked: bool, p: Palette) -> impl IntoElement {
    let available = volume.avail.map_or_else(
        || "Available space unknown".into(),
        |n| format!("{} available", space(n)),
    );
    let total = volume
        .size
        .map_or_else(|| "Total size unknown".into(), |n| format!("{} total", space(n)));
    let target = volume.target.clone();
    let title = div()
        .min_w_0()
        .font(p.mono.font())
        .text_size(p.mono.px(TEXT_LABEL))
        .when(!stacked, gpui::Styled::flex_1)
        .child(format!("{target} · {}", volume.fstype));
    div()
        .id(("mounted-volume", index))
        .debug_selector(move || target)
        .role(Role::Group)
        .aria_label(format!("Volume {}", volume.target))
        .aria_description(format!("{} · {available} · {total}", volume.fstype))
        .flex()
        .min_w_0()
        .when(stacked, gpui::Styled::flex_col)
        .when(!stacked, |d| d.gap_3().items_start())
        .child(title)
        .child(
            div()
                .when(!stacked, |d| d.w(p.grow(155.)).flex_shrink_0())
                .text_size(p.interface.px(TEXT_BODY))
                .font_weight(p.interface.emphasis())
                .child(available),
        )
        .child(
            div()
                .when(!stacked, |d| d.w(p.grow(130.)).flex_shrink_0())
                .text_size(p.interface.px(TEXT_SUPPORTING))
                .text_color(rgb(p.muted))
                .child(total),
        )
}

pub(super) fn volumes(report: &StorageReport, p: Palette, window: &Window) -> Div {
    let group = section(p, window).when(Layout::fit(window) == Layout::Sidebar, |d| {
        d.child(section_header("Mounted volumes", None, p))
    });
    if report.volumes.is_empty() {
        return group.child(message("No mounted volumes found.", "no-volumes", p));
    }
    let stacked = window.viewport_size().width < px(456.);
    let mut rows = report.volumes.iter().collect::<Vec<_>>();
    rows.sort_by_key(|v| v.target != "/");
    group.children(
        rows.into_iter()
            .enumerate()
            .map(|(index, volume)| volume_row(index, volume, stacked, p)),
    )
}

pub(super) fn layout(report: &StorageReport, stacked: bool, p: Palette) -> impl IntoElement {
    let scope = report.snapshot_status();
    let layout = report.root().filter(|root| root.fstype == "btrfs").map(|root| {
        if stacked {
            let path = &root.fsroot;
            return match root.subvolume_id() {
                Some(5) => format!("Btrfs {path} · top level (5)"),
                Some(id) => format!("Btrfs {path} · ID {id}"),
                None => format!("Btrfs root {path}"),
            };
        }
        let origin = match root.subvolume_id() {
            Some(5) => "Btrfs top level (ID 5)".to_owned(),
            Some(id) => format!("Btrfs subvolume ID {id}"),
            None => "Btrfs".to_owned(),
        };
        format!("{origin} · root {}", root.fsroot)
    });
    div()
        .id("snapshot-layout")
        .debug_selector(|| "Snapshot layout".into())
        .role(Role::Group)
        .aria_label("System snapshots")
        .aria_description(
            layout
                .as_ref()
                .map_or_else(|| scope.to_owned(), |root| format!("{root}. {scope}")),
        )
        .flex()
        .flex_col()
        .gap_1()
        .child(section_header("System snapshots", None, p))
        .when_some(layout, |d, root| {
            d.child(
                div()
                    .font(p.mono.font())
                    .text_size(p.mono.px(TEXT_SUPPORTING))
                    .child(root),
            )
        })
        .child(
            div()
                .text_size(p.interface.px(TEXT_BODY))
                .text_color(rgb(p.muted))
                .child(scope),
        )
}

fn created_at(recorded: &str, format: TimeFormat) -> String {
    DateTime::parse_from_str(recorded, "%Y-%m-%d %H:%M:%S %z")
        .map_or_else(|_| recorded.to_owned(), |at| crate::pages::common::moment(&at, format))
}

pub(super) fn snapshot(
    entry: &Snapshot,
    name: String,
    action: impl IntoElement,
    focused: bool,
    stacked: bool,
    p: Palette,
    cx: &gpui::Context<crate::Settings>,
) -> impl IntoElement {
    let created = entry.created.clone();
    let label = name.clone();
    let date = format!("Created {}", created_at(&created, crowbar_ui::time_format::current(cx)));
    let size = entry.exclusive_bytes.map_or_else(
        || "Exclusive size unknown".to_owned(),
        |n| format!("Exclusive size {}", space(n)),
    );
    let title = div()
        .debug_selector(move || label)
        .min_w_0()
        .text_size(p.interface.px(TEXT_BODY))
        .font_weight(p.interface.emphasis())
        .when(stacked, |d| {
            d.font(p.mono.font())
                .text_size(p.mono.px(TEXT_SUPPORTING))
                .line_height(p.mono.line(14.))
                .w_full()
        })
        .when(!stacked, gpui::Styled::flex_1)
        .child(name);
    let target = div()
        .flex()
        .min_w_0()
        .gap_2()
        .items_center()
        .when(stacked, |d| d.flex_col().items_start().gap(px(1.)))
        .child(title)
        .child(action);
    div()
        .id(format!("snapshot-entry-{}", entry.label))
        .role(Role::Group)
        .aria_label(format!("Snapshot {}", entry.label))
        .aria_description(format!("{date} · {size}"))
        .flex()
        .flex_col()
        .min_w_0()
        .text_size(p.interface.px(TEXT_SUPPORTING))
        .child(super::reveal_group(target, focused, cx))
        .child(
            div()
                .debug_selector(move || created)
                .text_color(rgb(p.muted))
                .child(date),
        )
        .child(div().text_color(rgb(p.muted)).child(size))
}
