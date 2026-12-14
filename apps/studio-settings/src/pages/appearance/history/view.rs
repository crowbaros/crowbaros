// SPDX-License-Identifier: MIT

use super::super::Tools;
use super::{
    Browser, Command, Settings,
    records::{Card, Change, Comparison, Step},
};
use crate::{
    pages::common::{PageAction, page_action_button},
    theme::Palette,
};
use chrono::{DateTime, Local};
use crowbar_actions::appearance::{ChangeSource, HistoryEntry, WallpaperOrigin};
use gpui::{Context, Div, FocusHandle, FontWeight, KeyDownEvent, Role, Stateful, Window, div, prelude::*, px, rgb};

fn time(entry: &HistoryEntry) -> String {
    i64::try_from(entry.unix_seconds)
        .ok()
        .and_then(|seconds| DateTime::from_timestamp(seconds, 0))
        .map_or_else(
            || "Time unavailable".into(),
            |date| date.with_timezone(&Local).format("%b %-d, %Y · %H:%M").to_string(),
        )
}

fn source(entry: &HistoryEntry) -> String {
    let action = match entry.source {
        ChangeSource::Appearance => "Appearance",
        ChangeSource::Theme => "Theme",
        ChangeSource::Wallpaper => "Wallpaper",
        ChangeSource::Restore => "Restore",
        ChangeSource::Undo => "Undo",
        ChangeSource::Reset => "Reset",
    };
    let who = if entry.from_agent { "Agent · " } else { "" };
    let pin = if entry.pinned { " · Pinned" } else { "" };
    format!("{who}{action}{pin}")
}

fn picture(card: &Card) -> String {
    let choice = &card.entry.after;
    if !card.scene.picture_available {
        return "Picture unavailable".into();
    }
    match choice.picture.as_ref().map(|p| p.origin) {
        Some(WallpaperOrigin::Personal) => "Personal picture · Locked".into(),
        Some(WallpaperOrigin::Ambiguous) => "Unverified picture · Locked".into(),
        Some(WallpaperOrigin::Bundled) => choice
            .background
            .as_deref()
            .filter(|_| choice.background_revision.as_deref() == choice.picture.as_ref().map(|p| p.revision.as_str()))
            .map_or_else(
                || "Saved artwork".into(),
                |name| super::super::catalog::picture_label(!choice.personal_theme, name),
            ),
        None => choice.wallpaper.label().into(),
    }
}

fn status(id: &'static str, text: impl Into<String>, color: u32) -> Stateful<Div> {
    let text = text.into();
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(text.clone())
        .min_w_0()
        .text_size(px(12.))
        .text_color(rgb(color))
        .child(text)
}

fn card(card: &Card, current: bool, p: Palette, accent_index: usize, width: f32, focus: bool) -> Div {
    let side = if current { "Current" } else { "Selected" };
    let entry = &card.entry;
    let other = card
        .other_accents()
        .nth(accent_index)
        .or_else(|| card.other_accents().last());
    let name = format!("{side} · {} · {}", entry.revision, card.scene.name);
    let desktop = Palette::from_colors(&card.scene.colors, card.scene.dark);
    let switches = format!(
        "Studio {} · Reduced motion {}",
        if entry.after.studio { "on" } else { "off" },
        if entry.after.reduced_motion { "on" } else { "off" }
    );
    let label = if current { "history-current" } else { "history-selected" };
    let picture_id = if current { "current-picture" } else { "selected-picture" };
    let asset_id = if current { "current-design" } else { "selected-design" };
    let meta_id = if current { "current-source" } else { "selected-source" };
    let switch_id = if current {
        "current-switches"
    } else {
        "selected-switches"
    };
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .flex_1()
        .gap_1()
        .p_3()
        .rounded(px(12.))
        .border_2()
        .border_color(gpui::transparent_black())
        .when(focus, |d| d.border_color(rgb(p.focus)).border_dashed())
        .bg(rgb(p.surface))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    status(label, card.scene.name.clone(), p.text)
                        .aria_label(name)
                        .flex_1()
                        .text_size(px(18.))
                        .font_weight(FontWeight::BOLD)
                        .truncate(),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(if current { p.muted } else { p.focus }))
                        .child(format!("{side} · {}", entry.revision)),
                ),
        )
        .child(
            status(
                meta_id,
                format!("{} · {}", time(entry), source(entry)),
                if entry.pinned { p.focus } else { p.muted },
            )
            .truncate(),
        )
        .child(
            div()
                .flex()
                .justify_center()
                .my_2()
                .child(crowbar_ui::desktop_scene(None, desktop, width)),
        )
        .child(
            status(
                picture_id,
                picture(card),
                if card.scene.picture_available { p.text } else { p.focus },
            )
            .truncate(),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .size(px(12.))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(rgb(desktop.accent)),
                )
                .child(
                    status(
                        if current { "current-accent" } else { "selected-accent" },
                        format!("Accent: {}", entry.after.accent.explanation()),
                        p.text,
                    )
                    .flex_1(),
                ),
        )
        .when_some(entry.after.masked_accent(), |d, local| {
            let id = if current { "current-local" } else { "selected-local" };
            d.child(status(id, local, p.muted))
        })
        .when_some(other, |d, edit| {
            let id = if current {
                "current-other-accent"
            } else {
                "selected-other-accent"
            };
            d.child(status(id, edit.to_string(), p.muted))
        })
        .child(status(switch_id, switches, p.muted).truncate())
        .when(!card.scene.in_catalog, |d| {
            d.child(status(asset_id, "Design unavailable · saved colors", p.focus))
        })
}

impl Browser {
    pub(in crate::pages::appearance) fn render(
        &self,
        busy: bool,
        p: Palette,
        window: &Window,
        cx: &Context<Settings>,
    ) -> Div {
        let controls = &self.controls;
        let tools = Tools { palette: p, window, cx };
        let button = |id: &'static str,
                      label: &'static str,
                      focus: &FocusHandle,
                      command: Command,
                      enabled: bool,
                      primary: bool| {
            let activate = move |this: &mut Settings, w: &mut Window, cx: &mut Context<Settings>| {
                if !this.close_guard.confirming_close && !this.pages.any_save_busy() {
                    this.pages.appearance.history_command(command, w, cx);
                }
            };
            if primary {
                page_action_button(
                    PageAction {
                        id: id.into(),
                        focus,
                        label: label.into(),
                        p,
                        primary: true,
                        enabled: enabled && !busy,
                    },
                    window,
                    cx,
                    activate,
                )
                .px_3()
                .h(px(34.))
                .whitespace_nowrap()
                .rounded(px(8.))
            } else {
                tools.link(id, focus, label, enabled && !busy, activate)
            }
        };
        let row = || div().flex().items_center().gap_2().flex_shrink_0();
        let accents = self.comparison.as_ref().map_or(0, Comparison::accent_count);
        let header = row()
            .flex_wrap()
            .child(
                div()
                    .text_size(px(21.))
                    .font_weight(FontWeight::BOLD)
                    .child("Appearance history"),
            )
            .child(div().flex_1())
            .when(accents > 1 && self.prompt.is_none(), |row| {
                row.child(status(
                    "history-accent-position",
                    format!("{} of {accents}", self.accent_index + 1),
                    p.muted,
                ))
                .child(
                    button(
                        "history-next-accent",
                        "Next accent",
                        &controls.next_accent,
                        Command::NextAccent,
                        self.loading.is_none(),
                        false,
                    )
                    .aria_description("Press A to cycle through changes to other themes."),
                )
            })
            .child(button(
                "history-back",
                "Back to Appearance",
                &controls.back,
                Command::Back,
                true,
                false,
            ));
        let compare = div()
            .id("history-compare")
            .track_focus(&controls.compare)
            .role(Role::Group)
            .aria_label("Compare appearances")
            .aria_description(
                "Arrow keys browse. Home and End jump within a page. Page Up and Page Down change pages. \
                A cycles through other accents. Enter reviews a restore. P pins or unpins. \
                Delete removes an entry. U reviews Undo restore.",
            )
            .flex()
            .gap_3()
            .flex_shrink_0();
        let focus = controls.compare.is_focused(window) && window.last_input_was_keyboard();
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_3()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, w, cx| {
                if this.close_guard.confirming_close || this.pages.any_save_busy() {
                    return;
                }
                if let Some(command) = this.pages.appearance.history.as_ref().and_then(|h| h.command(event, w)) {
                    cx.stop_propagation();
                    this.pages.appearance.history_command(command, w, cx);
                }
            }))
            .child(header)
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(p.muted))
                    .child("Compare saved colors. Samples keep your windows and personal pictures private."),
            );
        if let Some(page) = &self.comparison {
            let same = page.current.entry.revision == page.selected.entry.revision;
            let can_browse = page.step(&page.position, Step::Older).is_some() || !same;
            let width = ((super::super::content_width(window) - 12.) / 2. - 28.).clamp(196., 430.);
            let compare = compare.child(card(&page.current, true, p, self.accent_index, width, same && focus));
            panel = panel.child(if same {
                compare.child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .justify_center()
                        .items_center()
                        .gap_2()
                        .p_3()
                        .child(
                            status(
                                "history-first",
                                if can_browse {
                                    "This is your current appearance"
                                } else {
                                    "No earlier appearances yet"
                                },
                                p.text,
                            )
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(div().text_size(px(12.)).text_color(rgb(p.muted)).child(if can_browse {
                            "Choose Older to compare a previous desktop."
                        } else {
                            "Save another appearance to compare it here."
                        })),
                )
            } else {
                compare.child(card(&page.selected, false, p, self.accent_index, width, focus))
            });
            if let Some(prompt) = self.prompt {
                let label = match prompt.change {
                    Change::Unpin => "Unpin",
                    Change::Pin => "Pin",
                    Change::Remove => "Remove",
                    Change::Restore => "Restore",
                    Change::Undo => "Undo restore",
                };
                panel = panel.child(
                    row()
                        .child(status("history-question", prompt.prompt(), p.text).flex_1())
                        .child(button(
                            "history-cancel",
                            "Cancel",
                            &controls.cancel,
                            Command::Cancel,
                            true,
                            false,
                        ))
                        .child(button(
                            "history-confirm",
                            label,
                            &controls.confirm,
                            Command::Confirm,
                            true,
                            true,
                        )),
                );
            } else {
                let nav = |step| page.step(&self.wanted, step).is_some();
                let edit = |change| self.loading.is_none() && page.action(change).is_some();
                let pin = self.toggle_pin();
                let mut actions = row()
                    .flex_wrap()
                    .when(can_browse, |row| {
                        row.child(button(
                            "history-newer",
                            "Newer",
                            &controls.newer,
                            Command::Move(Step::Newer),
                            nav(Step::Newer),
                            false,
                        ))
                        .child(button(
                            "history-older",
                            "Older",
                            &controls.older,
                            Command::Move(Step::Older),
                            nav(Step::Older),
                            false,
                        ))
                    })
                    .child(div().flex_1())
                    .child(button(
                        "history-pin",
                        if pin == Change::Pin { "Pin" } else { "Unpin" },
                        &controls.pin,
                        Command::Edit(pin),
                        edit(pin),
                        false,
                    ))
                    .when(page.action(Change::Remove).is_some(), |row| {
                        row.child(button(
                            "history-remove",
                            "Remove",
                            &controls.remove,
                            Command::Edit(Change::Remove),
                            edit(Change::Remove),
                            false,
                        ))
                    });
                if page.current.entry.source == ChangeSource::Restore {
                    actions = actions.child(button(
                        "history-undo",
                        "Undo restore",
                        &controls.undo,
                        Command::Edit(Change::Undo),
                        edit(Change::Undo),
                        false,
                    ));
                }
                panel = panel.child(actions.when(!same, |row| {
                    row.child(button(
                        "history-restore",
                        "Restore",
                        &controls.restore,
                        Command::Edit(Change::Restore),
                        edit(Change::Restore),
                        true,
                    ))
                }));
            }
        } else {
            panel = panel.child(
                compare
                    .when(focus, |el| {
                        el.border_2().rounded(px(8.)).border_dashed().border_color(rgb(p.focus))
                    })
                    .child(
                        status(
                            "history-empty",
                            if self.loading.is_some() {
                                "Loading history…"
                            } else if self.note.is_some() {
                                "History unavailable"
                            } else {
                                "No saved appearances yet"
                            },
                            p.muted,
                        )
                        .p_3(),
                    ),
            );
        }
        if let Some(message) = &self.note {
            panel = panel.child(status("history-note", message.clone(), p.text));
        }
        panel
    }
}
