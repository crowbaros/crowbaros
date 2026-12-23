use crate::layout::Layout;
use crate::network::link_label;
use crate::theme::Palette;
use crowbar_actions::network::{EthernetInterface, LinkState, WifiStation};
use crowbar_ui::{TEXT_BODY, TEXT_SECTION, TEXT_SUPPORTING, card};
use gpui::{Div, Role, Window, div, prelude::*, px, rgb};

pub(super) fn section(p: Palette, w: &Window) -> Div {
    if Layout::fit(w) == Layout::Compact {
        div().flex().flex_col().gap_3().line_height(p.interface.line(17.))
    } else {
        card(p)
    }
}

fn heading(name: String, p: Palette) -> Div {
    let label = name.clone();
    div()
        .debug_selector(move || label)
        .text_size(p.interface.px(TEXT_SECTION))
        .font_weight(p.interface.emphasis())
        .child(name)
}

fn detail(value: &str, p: Palette) -> Div {
    let label = value.to_owned();
    div()
        .debug_selector(move || label)
        .min_w_0()
        .font(p.mono.font())
        .text_color(rgb(p.muted))
        .text_size(p.mono.px(TEXT_SUPPORTING))
        .child(value.to_owned())
}

fn addresses(values: &[String], connected: bool, p: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .when(connected && values.is_empty(), |d| {
            d.child(
                div()
                    .text_size(p.interface.px(TEXT_BODY))
                    .child("Waiting for an IP address"),
            )
        })
        .children(values.iter().map(|address| detail(address, p)))
}

pub(super) fn ethernet(links: &[EthernetInterface], p: Palette, window: &Window) -> Div {
    let section = section(p, window);
    if links.is_empty() {
        return section.child(
            div()
                .id("no-ethernet")
                .role(Role::Status)
                .aria_label("No Ethernet adapter")
                .text_size(p.interface.px(TEXT_BODY))
                .text_color(rgb(p.muted))
                .child("No Ethernet adapter"),
        );
    }
    let stacked = window.viewport_size().width < px(456.);
    let mut ordered = links.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|link| link.state != LinkState::Up);
    section.children(ordered.into_iter().map(|link| {
        let title = format!("Ethernet {}", link_label(link.state).to_lowercase());
        let connected = link.state == LinkState::Up;
        let mut details = vec![link.name.as_str()];
        details.extend(link.addresses.iter().map(String::as_str));
        if connected && link.addresses.is_empty() {
            details.push("Waiting for an IP address");
        }
        let hardware = link.mac.as_ref().map(|mac| format!("MAC {mac}"));
        details.extend(hardware.as_deref());
        let primary = div()
            .flex()
            .flex_col()
            .min_w_0()
            .when(!stacked, gpui::Styled::flex_1)
            .child(heading(title.clone(), p))
            .child(detail(&link.name, p));
        let secondary = addresses(&link.addresses, connected, p)
            .when(!stacked, gpui::Styled::flex_1)
            .when_some(hardware.as_deref(), |d, mac| d.child(detail(mac, p)));
        div()
            .id(format!("ethernet-{}", link.name))
            .role(Role::Group)
            .aria_label(title)
            .aria_description(details.join(" · "))
            .flex()
            .min_w_0()
            .when(stacked, gpui::Styled::flex_col)
            .when(!stacked, |d| d.gap_3().items_start())
            .child(primary)
            .child(secondary)
    }))
}

pub(super) fn wireless(station: &WifiStation, p: Palette) -> impl IntoElement {
    let ssid = station.connected_ssid.as_deref().filter(|_| station.powered);
    let state = if !station.powered {
        "Wi-Fi off".into()
    } else if ssid.is_some() {
        "Wi-Fi connected".into()
    } else if let Some(net) = station.joining() {
        format!("Connecting to {}…", net.ssid)
    } else if station.scanning {
        "Scanning for Wi-Fi…".into()
    } else {
        "Wi-Fi disconnected".into()
    };
    let summary = ssid.map_or_else(
        || station.adapter.clone(),
        |name| format!("{name} · {}", station.adapter),
    );
    let mut details = vec![summary.as_str()];
    if ssid.is_some() {
        details.extend(station.addresses.iter().map(String::as_str));
        if station.addresses.is_empty() {
            details.push("Waiting for an IP address");
        }
    }
    div()
        .id("wifi-station")
        .role(Role::Group)
        .aria_label(state.clone())
        .aria_description(details.join(" · "))
        .flex()
        .flex_col()
        .min_w_0()
        .child(heading(state, p))
        .child(div().text_size(p.interface.px(TEXT_BODY)).child(summary))
        .when(ssid.is_some(), |d| d.child(addresses(&station.addresses, true, p)))
}

pub(super) fn unavailable(reason: &str, p: Palette, w: &Window) -> Div {
    section(p, w).child(
        div()
            .id("wifi-unavailable")
            .role(Role::Group)
            .aria_label("Wi-Fi unavailable")
            .aria_description(reason.to_owned())
            .flex()
            .flex_col()
            .child(heading("Wi-Fi unavailable".into(), p))
            .child(
                div()
                    .text_size(p.interface.px(TEXT_BODY))
                    .text_color(rgb(p.muted))
                    .child(reason.to_owned()),
            ),
    )
}
