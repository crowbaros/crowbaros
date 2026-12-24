// SPDX-License-Identifier: MIT

use super::{
    AppearancePage, Hint, Panel, Tools, compact_height,
    details::{picture_name, variant},
    layout::HeaderLayout,
};
use crate::{
    Settings,
    layout::{Layout, disclosure},
};
use crowbar_ui::{compact::signal, styled_desktop_scene};
use gpui::{Context, Div, FontWeight, KeyDownEvent, Role, Window, div, prelude::*, px};

fn read_panel(this: &mut Settings, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Settings>) {
    let page = &this.pages.appearance;
    let offset = page.scroll.offset();
    if !this.close_guard.confirming_close
        && !this.pages.any_save_busy()
        && crate::scroll::page(&page.scroll, event)
        && page.scroll.offset() != offset
    {
        window.focus(&page.reader, cx);
        this.navigation.browsing = true;
        cx.stop_propagation();
        cx.notify();
    }
}

impl AppearancePage {
    fn commands(&self, tools: &Tools<'_, '_>) -> Div {
        let Tools { palette: p, cx, .. } = *tools;
        let open = self.panel.is_some();
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                tools
                    .link(
                        "inspect-theme",
                        &self.themes.customize,
                        "Customize",
                        true,
                        |this, window, cx| this.pages.appearance.inspect(window, cx),
                    )
                    .aria_expanded(open)
                    .when(open, |d| d.bg(gpui::rgba((signal(p) << 8) | 0x24)))
                    .gap_2()
                    .child(disclosure(p, open))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if !event.keystroke.modifiers.modified() && event.keystroke.key == "down" {
                            cx.stop_propagation();
                            this.pages.appearance.focus_wallpaper(window, cx);
                        }
                    }))
                    .aria_description(
                        "Theme details. Ctrl I. Ctrl Shift I goes to Style. Ctrl Shift T goes to Typography. \
                        Ctrl Shift O goes to Icons. Ctrl Shift P goes to Cursors. \
                        When open, hold Shift with Page Down or Page Up to scroll.",
                    ),
            )
            .when(self.state.offers_undo(), |d| {
                d.child(
                    tools
                        .link(
                            "undo-saved",
                            &self.themes.undo,
                            "Undo",
                            self.state.editable(),
                            |this, window, cx| this.undo(&crate::Undo, window, cx),
                        )
                        .aria_label("Undo the last saved change")
                        .aria_description("A second Undo brings the change back. Ctrl Z"),
                )
            })
    }

    pub(in super::super) fn header(&self, panel: Option<Div>, tools: &Tools<'_, '_>) -> Div {
        let Tools { palette: p, window, cx } = *tools;
        let state = &self.state;
        let editing = matches!(self.panel, Some(Panel::Style(_)));
        let ready = state.ready();
        let readable = state.readable();
        let active = state.saved_name();
        let favorite = ready && state.theme().is_some_and(|theme| state.favorite(theme));
        let title = if ready { state.title() } else { "Appearance".into() };
        let saved = if !ready {
            "Loading saved appearance…".to_owned()
        } else if readable {
            format!("Active theme: {active}")
        } else {
            "Saved appearance unavailable".to_owned()
        };
        let variant = variant(state);
        let tile = self.themes.pictures.desktop();
        let image = tile.cloned().flatten().filter(|_| readable);
        let label = if !ready {
            "Loading appearance".into()
        } else if !readable || tile.is_some_and(Option::is_none) {
            "Wallpaper unavailable".into()
        } else if image.is_none() {
            "Loading wallpaper".into()
        } else {
            picture_name(state)
        };
        let changed = state.has_unsaved_edits();
        let context = if state.pinned() && image.is_some() {
            format!("{variant} · {label} across themes")
        } else if changed && title.ends_with(variant) {
            label.clone()
        } else {
            format!("{variant} · {label}")
        };
        let detail = if !readable {
            saved.clone()
        } else if changed {
            format!("Saved: {active}")
        } else if state.edited_since_applied() {
            "Edited since you applied it. Choose it again to update.".into()
        } else {
            format!("{context} · Active")
        };
        let HeaderLayout {
            narrow,
            short,
            stack,
            width,
            ..
        } = HeaderLayout::new(window, p.text_size());
        let available = tools.width();
        let compact = available < 456.;
        let sidebar = Layout::fit(window) == Layout::Sidebar;
        let caption = if available < 336. && readable && !changed {
            label.clone()
        } else {
            detail.clone()
        };
        let notice = p.contrast.notice().filter(|_| readable);
        let show_context = !compact && changed && readable && notice.is_none();
        let tight = compact && compact_height(state.needs_footer(), window) < 96.;
        let width = if tight { width.min(56.) } else { width };
        let summary = div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .gap_1()
            .when(tight, |d| d.gap_0().line_height(p.interface.line(16.)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when(favorite, |row| row.child(crowbar_ui::compact::favorite_star(p)))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(p.interface.px(if compact { 15. } else { 23. }))
                            .font_weight(FontWeight::BOLD)
                            .child(title.clone()),
                    )
                    .when(!narrow || (editing && !compact), |d| d.child(self.commands(tools))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_h(p.grow(if tight { 16. } else { 22. }))
                    .when(stack, |d| d.flex_col().items_start().gap_1())
                    .when_some(state.preview_scope().filter(|_| sidebar), |d, preview| {
                        let signal = signal(p);
                        d.child(
                            tools
                                .status("appearance-unsaved", preview.label(), signal)
                                .truncate()
                                .line_height(p.interface.line(18.))
                                .bg(gpui::rgba((signal << 8) | 0x16))
                                .rounded(px(6.))
                                .px_2()
                                .py(px(2.))
                                .flex_shrink_0()
                                .font_weight(p.interface.emphasis())
                                .aria_label("Unsaved changes")
                                .aria_description(preview.label()),
                        )
                    })
                    .when_some(notice, |d, note| {
                        d.child(
                            tools
                                .status("contrast-notice", note, p.focus)
                                .when(!compact, gpui::Styled::flex_shrink_0)
                                .truncate()
                                .font_weight(p.interface.emphasis()),
                        )
                    })
                    .when(!compact || notice.is_none(), |row| {
                        row.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .min_w_0()
                                .when(stack, gpui::Styled::w_full)
                                .when(!stack, gpui::Styled::flex_1)
                                .when(show_context, |row| {
                                    row.child(
                                        tools
                                            .status("preview-context", context.clone(), p.muted)
                                            .truncate()
                                            .flex_1()
                                            .text_size(p.interface.px(13.))
                                            .tooltip(move |_, cx| cx.new(|_| Hint(context.clone().into(), p)).into()),
                                    )
                                })
                                .child(
                                    tools
                                        .status("active-design", caption.clone(), p.muted)
                                        .truncate()
                                        .when(show_context, |item| item.flex_shrink_0().max_w(gpui::relative(0.52)))
                                        .text_size(p.interface.px(if tight { 12. } else { 13. }))
                                        .aria_label(saved)
                                        .aria_description(caption)
                                        .tooltip(move |_, cx| cx.new(|_| Hint(detail.clone().into(), p)).into()),
                                ),
                        )
                    }),
            )
            .when(!editing && stack && !compact, |d| d.child(self.commands(tools).mt_1()))
            .when(!editing && !stack, |d| d.child(self.wallpapers(p, window, cx)));
        let style = p.surface_style(state.preferences().visuals);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .when(tight, gpui::Styled::gap_1)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .when(compact, gpui::Styled::gap_2)
                    .when(!editing, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap_2()
                                .child(
                                    styled_desktop_scene(image, p, width, style)
                                        .id("desktop-preview")
                                        .role(Role::Status)
                                        .aria_label(format!("Desktop preview: {title} · {label}")),
                                )
                                .when(short, |d| d.child(self.commands(tools))),
                        )
                    })
                    .child(summary),
            )
            .when(compact, |d| d.child(self.commands(tools)))
            .when_some(self.themes.studio.notice(), |d, message| {
                d.child(tools.status("studio-launch", message, p.text).truncate())
            })
            .when_some(panel, |d, panel| d.on_key_down(cx.listener(read_panel)).child(panel))
            .when(editing || stack, |d| d.child(self.wallpapers(p, window, cx)))
    }
}
