// SPDX-License-Identifier: MIT
//! The drawer's own sizes, and the small parts its views share. The type
//! scale, the radii and the fills every shell card uses come from
//! [`crate::tokens`].

use gpui::{prelude::*, *};
use unicase::UniCase;

use crate::{
    theme::{Palette, literal_font},
    ui::icon,
};

pub(super) use crate::tokens::button_focus;
pub(crate) use crate::tokens::{
    BODY, BODY_LINE, CONTROL, HEADING, META, RADIUS_L, RADIUS_M, RADIUS_S, SMALL, TITLE, UI, accent_ink, block_fill,
    hairline, hover_fill, mix,
};

/// The drawer's side padding.
pub(crate) const GUTTER: f32 = 16.;
pub(super) const LIST_EDGE: f32 = 4.;

/// From this width the drawer shows the list of threads beside the thread.
pub(crate) const WIDE_FROM: f32 = 760.;
pub(crate) const SIDEBAR_WIDTH: f32 = 288.;
const CONTENT_MAX: f32 = 1300.;
const ROOMY_MARGIN: f32 = 40.;
pub(crate) const CARD_MAX: f32 = 648.;

/// A field without chrome of its own, as one of the drawer's bars or rows
/// holds it: its text's designed size, and its height with that text's line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Field {
    pub(crate) text: f32,
    pub(crate) height: f32,
    pub(crate) padding: f32,
}

impl Field {
    const LINE: f32 = 20.;

    /// `input` with this field's measures at the person's text size.
    pub(crate) fn fit(self, input: crowbar_ui::TextInput, p: crowbar_ui::UiPalette) -> crowbar_ui::TextInput {
        let mut input = input
            .with_style(crowbar_ui::TextInputStyle::Bare)
            .with_text_size(self.text)
            .with_line_height(Self::LINE)
            .with_inner_height(self.height)
            .with_inner_padding(self.padding);
        input.set_palette(p);
        input
    }
}

/// The height below which a drawer is cramped: too short to hold larger text in taller rows.
const CRAMPED_BELOW: f32 = 560.;
const UNCRAMPED_FROM: f32 = 720.;
/// The largest body text a cramped drawer draws, in pixels, in rows of their designed height.
const CRAMPED_TEXT: u8 = 13;

/// `p` as a drawer `height` tall draws it: the person's text size, capped while the drawer is cramped.
pub(crate) fn fitted(mut p: Palette, height: Option<f32>) -> Palette {
    let most = crowbar_theme::typography::TextSize::new(CRAMPED_TEXT);
    if let (Some(height), Some(most)) = (height, most)
        && height < CRAMPED_BELOW
    {
        p.ui = p.ui.cramped(most);
    }
    p
}

/// Whether a surface is shorter than `designed`, a height that holds what it
/// must beside the default text: larger text needs more room for the same.
pub(crate) fn shorter_than(window: &Window, designed: f32, p: Palette) -> bool {
    window.viewport_size().height < p.grow(designed)
}

fn rise(value: f32, from: f32, to: f32) -> f32 {
    ((value - from) / (to - from)).clamp(0., 1.)
}

pub(crate) fn column_width(width: f32) -> f32 {
    let margin = GUTTER + (ROOMY_MARGIN - GUTTER) * rise(width, 560., 720.);
    (width - 2. * margin).min(CONTENT_MAX) + 2. * GUTTER
}

pub(crate) fn column_inset(width: f32) -> f32 {
    (width - column_width(width)) / 2. + GUTTER
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MessageRoom {
    pub(crate) height: Pixels,
    pub(crate) below: Pixels,
}

pub(crate) fn message_room(width: f32, height: Pixels, p: Palette) -> MessageRoom {
    let tall = rise(
        height.into(),
        p.grow(CRAMPED_BELOW).into(),
        p.grow(UNCRAMPED_FROM).into(),
    );
    let room = rise(width, 480., 640.).min(tall);
    MessageRoom {
        height: p.grow(76. + 64. * room),
        below: px(12. + 12. * room),
    }
}

/// How the drawer lays out at a width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layout {
    /// The list of threads or the thread, one at a time.
    Single,
    /// The list of threads beside the thread.
    Split,
}

pub(crate) fn layout_for(width: f32) -> Layout {
    if width >= WIDE_FROM {
        Layout::Split
    } else {
        Layout::Single
    }
}

pub(crate) fn primary_focus(p: Palette) -> u32 {
    p.on_accent
}

pub(super) fn stop_fill(p: Palette) -> u32 {
    mix(p.canvas, p.text, 0.065)
}

/// Focused or hovered row fill inside an elevated popover: subtly lifted above
/// `p.elevated()` in dark mode so keyboard focus reads clearly while leaving
/// tonal headroom for filled buttons, and cool blue-tinted surface in light mode.
pub(crate) fn popover_row_focus(p: Palette) -> u32 {
    if p.is_dark() {
        mix(p.elevated(), p.text, 0.05)
    } else {
        p.surface
    }
}

/// Fill colour for a default neutral button inside a share popover (`Once`),
/// lifted clearly above both resting and focused rows and cool-tinted in light.
pub(crate) fn popover_primary_fill(p: Palette, on_focused_row: bool) -> u32 {
    if p.is_dark() {
        mix(p.elevated(), p.text, if on_focused_row { 0.17 } else { 0.10 })
    } else if on_focused_row {
        mix(p.surface, p.line, 0.22)
    } else {
        p.surface
    }
}

/// Layered elevation shadow separating floating popovers from the thread and composer.
pub(crate) fn popover_shadow(p: Palette) -> Vec<BoxShadow> {
    if p.is_dark() {
        vec![
            BoxShadow {
                color: hsla(0., 0., 0., 0.55),
                offset: point(px(0.), px(12.)),
                blur_radius: px(28.),
                spread_radius: px(-2.),
                inset: false,
            },
            BoxShadow {
                color: hsla(0., 0., 0., 0.35),
                offset: point(px(0.), px(2.)),
                blur_radius: px(6.),
                spread_radius: px(0.),
                inset: false,
            },
        ]
    } else {
        vec![
            BoxShadow {
                color: hsla(0.58, 0.25, 0.12, 0.16),
                offset: point(px(0.), px(10.)),
                blur_radius: px(26.),
                spread_radius: px(-2.),
                inset: false,
            },
            BoxShadow {
                color: hsla(0.58, 0.25, 0.12, 0.08),
                offset: point(px(0.), px(2.)),
                blur_radius: px(6.),
                spread_radius: px(0.),
                inset: false,
            },
        ]
    }
}

/// `text` cut in its middle to at most `most` letters, keeping more of its
/// end, where a path has its file's name.
pub(crate) fn middle_ellipsis(text: &str, most: usize) -> String {
    let count = text.chars().count();
    if count <= most || most < 5 {
        return text.to_string();
    }
    let keep = most - 1;
    let head = keep * 2 / 5;
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(count - (keep - head)).collect();
    format!("{start}…{end}")
}

/// How long ago, as the list of threads says it: `now`, `4m`, `3h`, `9d`.
pub(crate) fn ago(now: i64, then: i64) -> String {
    let seconds = (now - then).max(0);
    match seconds {
        0..=59 => "now".into(),
        60..=3599 => format!("{}m", seconds / 60),
        3600..=86_399 => format!("{}h", seconds / 3600),
        86_400..=2_591_999 => format!("{}d", seconds / 86_400),
        _ => format!("{}mo", seconds / 2_592_000),
    }
}

pub(super) fn clipped_text(title: SharedString, tip: SharedString, p: Palette) -> InteractiveText {
    let text = StyledText::new(title.clone());
    let layout = text.layout().clone();
    InteractiveText::new(tip.clone(), text)
        .tooltip(move |_, _, cx| (layout.text() != title.as_ref()).then(|| cx.new(|_| Tip::new(tip.clone(), p)).into()))
}

/// The small label that says what an icon's control does.
pub(crate) struct Tip {
    pub(crate) label: SharedString,
    pub(crate) palette: Palette,
}

impl Tip {
    pub(crate) fn new(label: impl Into<SharedString>, palette: Palette) -> Self {
        Self {
            label: label.into(),
            palette,
        }
    }

    pub(super) fn live(self, key: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Entity<Self> {
        let tip = window.use_keyed_state(key, cx, |_, _| Self::new(self.label.clone(), self.palette));
        tip.update(cx, |current, _| *current = self);
        tip
    }

    pub(crate) fn element(&self, window: &Window) -> Div {
        let p = self.palette;
        div().pt(px(6.)).pb(px(CONTROL)).child(
            div()
                .debug_selector(|| format!("Tip: {}", self.label))
                .max_w((window.viewport_size().width - px(16.)).min(px(420.)))
                .whitespace_normal()
                .px(px(8.))
                .py(px(4.))
                .rounded(px(RADIUS_S))
                .bg(rgb(p.elevated()))
                .border_1()
                .border_color(rgb(p.line))
                .font(literal_font(p.interface))
                .text_size(p.interface.px(SMALL))
                .text_color(rgb(p.text))
                .child(self.label.clone()),
        )
    }
}

impl Render for Tip {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.element(window)
    }
}

/// A control that is an icon alone, with a label that shows under the
/// pointer.
pub(crate) fn icon_button(
    id: impl Into<ElementId>,
    name: &'static str,
    label: impl Into<SharedString>,
    enabled: bool,
    p: Palette,
) -> Stateful<Div> {
    let label: SharedString = label.into();
    untipped_icon_button(id, name, label.clone(), enabled, p).tooltip(move |_, cx| {
        cx.new(|_| Tip {
            label: label.clone(),
            palette: p,
        })
        .into()
    })
}

pub(super) fn keep_focus(control: Stateful<Div>) -> Stateful<Div> {
    control.on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
}

/// An icon button with no tip of its own.
pub(crate) fn untipped_icon_button(
    id: impl Into<ElementId>,
    name: &'static str,
    label: SharedString,
    enabled: bool,
    p: Palette,
) -> Stateful<Div> {
    icon_control(id, label, enabled, p).child(icon(name, p.muted, 16.))
}

pub(super) fn icon_control(id: impl Into<ElementId>, label: SharedString, enabled: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .relative()
        .flex_none()
        .size(px(CONTROL))
        .rounded(px(RADIUS_S))
        .flex()
        .items_center()
        .justify_center()
        .tab_index(0)
        .border_1()
        .border_color(transparent_black())
        .focus(button_focus(p))
        .when(enabled, |s| s.cursor_pointer().hover(move |s| s.bg(rgb(hover_fill(p)))))
        .when(!enabled, |s| s.opacity(0.4))
}

/// Whether a thread is one the person is looking for: every word they
/// typed is in its title or its folder, in any case.
pub(crate) fn thread_matches(title: &str, folder: &str, query: &str) -> bool {
    let title = UniCase::new(title).to_folded_case();
    let folder = UniCase::new(folder).to_folded_case();
    UniCase::new(query)
        .to_folded_case()
        .split_whitespace()
        .all(|word| title.contains(word) || folder.contains(word))
}

/// A dot and a word for how a thread or an act stands.
/// A hairline drawn over a picture's edge, so a picture the colour of the
/// tray still has one.
pub(crate) fn picture_edge(p: Palette, radius: f32) -> Div {
    div()
        .absolute()
        .inset_0()
        .rounded(px(radius))
        .border_1()
        .border_color(if p.is_dark() {
            rgba(0xffff_ff24)
        } else {
            rgba(0x0000_0038)
        })
}

pub(crate) fn state_dot(color: u32) -> Div {
    div().flex_none().size(px(6.)).rounded_full().bg(rgb(color))
}

#[cfg(test)]
mod tests {
    use super::{
        GUTTER, Layout, ago, column_inset, column_width, layout_for, message_room, middle_ellipsis, mix, thread_matches,
    };
    use crate::theme::Palette;
    use crowbar_theme::typography::TextSize;
    use gpui::px;
    use proptest::prelude::*;

    fn palette(text: TextSize) -> Palette {
        let mut p = crate::theme::nullkeel_palettes().next().unwrap().1;
        p.ui = p.ui.with_text_size(text);
        p
    }

    proptest! {
        #[test]
        fn the_column_fills_its_area_smoothly_between_its_margins(width in 320f32..5000., more in 0f32..600.) {
            const SLACK: f32 = 0.01;
            let content = |width| column_width(width) - 2. * GUTTER;
            let (now, wider) = (content(width), content(width + more));
            let margin = column_inset(width);
            prop_assert!((now + 2. * margin - width).abs() <= SLACK);
            prop_assert!((16. - SLACK..).contains(&margin));
            prop_assert!(now <= 1300. + SLACK);
            prop_assert!(width < 720. || margin >= 40. - SLACK);
            prop_assert!(width < 1380. || (now - 1300.).abs() <= SLACK);
            prop_assert!(wider >= now - SLACK);
            prop_assert!(wider - now <= more + SLACK);
        }

        #[test]
        fn the_message_box_takes_more_room_only_as_its_area_grows(
            width in 320f32..3000., height in 200f32..2200., wider in 0f32..400., taller in 0f32..400.,
            text in prop::sample::select(TextSize::STOPS.to_vec()),
        ) {
            let p = palette(text);
            let room = message_room(width, px(height), p);
            let more = message_room(width + wider, px(height + taller), p);
            prop_assert!((p.grow(76.)..=p.grow(140.)).contains(&room.height));
            prop_assert!((px(12.)..=px(24.)).contains(&room.below));
            prop_assert!(more.height >= room.height && more.below >= room.below);
            prop_assert!(more.height - room.height <= px(wider + taller) + px(1.));
            if height < f32::from(p.grow(560.)) || width < 480. {
                prop_assert_eq!(room.height, p.grow(76.));
            }
        }
    }

    #[test]
    fn the_column_has_these_widths() {
        for (width, content, margin) in [
            (340., 308., 16.),
            (427., 395., 16.),
            (560., 528., 16.),
            (640., 584., 28.),
            (720., 640., 40.),
            (1380., 1300., 40.),
            (1448., 1300., 74.),
            (2400., 1300., 550.),
        ] {
            assert_eq!(column_width(width) - 2. * GUTTER, content, "{width}");
            assert_eq!(column_inset(width), margin, "{width}");
        }
    }

    #[test]
    fn the_message_box_is_140_tall_with_24_below_it_where_there_is_room() {
        let room = |width, height| {
            let room = message_room(width, px(height), palette(TextSize::DEFAULT));
            (f32::from(room.height), f32::from(room.below))
        };
        assert_eq!(room(1448., 1664.), (140., 24.));
        assert_eq!(room(640., 720.), (140., 24.));
        assert_eq!(room(360., 1664.), (76., 12.));
        assert_eq!(room(1448., 559.), (76., 12.));
    }

    #[test]
    fn primary_focus_is_visible_inside_the_folder_button() {
        for (id, palette) in crate::theme::nullkeel_palettes() {
            let ink = super::primary_focus(palette);
            assert!(crowbar_theme::contrast_ratio(ink, palette.accent) >= 3.0, "{id}");
        }
    }

    #[test]
    fn a_thread_is_found_by_any_words_of_its_title_or_folder() {
        let (title, folder) = ("Set Chrome as the default browser", "/home/crowbar/Code/crowbaros");
        assert!(thread_matches(title, folder, ""));
        assert!(thread_matches(title, folder, "chrome"));
        assert!(thread_matches(title, folder, "BROWSER chrome"));
        assert!(thread_matches(title, folder, "crowbaros"));
        assert!(thread_matches(title, folder, "default code"));
        assert!(!thread_matches(title, folder, "firefox"));
        assert!(!thread_matches(title, folder, "chrome firefox"));
    }

    #[test]
    fn a_partial_word_in_a_title_or_folder_ignores_case_at_both_ends_of_the_match() {
        for query in ["ΟΣ", "οσ", "ος", "STRASSE", "flower"] {
            let name = "ΚΟΣΜΟΣ Straße ﬂower";
            assert!(thread_matches(name, "", query), "{query}");
            assert!(thread_matches("", name, query), "{query}");
        }
    }

    #[test]
    fn a_long_path_is_cut_in_its_middle_and_keeps_its_files_name() {
        assert_eq!(middle_ellipsis("src/main.rs", 20), "src/main.rs");
        let cut = middle_ellipsis("compositor/src/backend/a_long_module/session.rs", 24);
        assert_eq!(cut.chars().count(), 24);
        assert!(cut.starts_with("composito") && cut.ends_with("/session.rs"), "{cut}");
        assert!(cut.contains('…'));
        assert_eq!(middle_ellipsis("ééééééééééé", 7).chars().count(), 7);
        assert_eq!(middle_ellipsis("abcdefgh", 3), "abcdefgh");
    }

    #[test]
    fn a_mix_goes_from_one_colour_to_the_other() {
        assert_eq!(mix(0x000000, 0xffffff, 0.), 0x000000);
        assert_eq!(mix(0x000000, 0xffffff, 1.), 0xffffff);
        assert_eq!(mix(0x102030, 0x304050, 0.5), 0x203040);
        assert_eq!(mix(0x102030, 0x304050, 7.), 0x304050);
    }

    #[test]
    fn the_list_says_how_long_ago_in_one_short_word() {
        assert_eq!(ago(100, 100), "now");
        assert_eq!(ago(100, 400), "now");
        assert_eq!(ago(1000, 1000 - 240), "4m");
        assert_eq!(ago(100_000, 100_000 - 3 * 3600), "3h");
        assert_eq!(ago(10_000_000, 10_000_000 - 9 * 86_400), "9d");
        assert_eq!(ago(10_000_000, 10_000_000 - 70 * 86_400), "2mo");
    }

    #[test]
    fn the_drawer_shows_the_list_beside_the_thread_once_it_is_wide() {
        assert_eq!(layout_for(427.), Layout::Single);
        assert_eq!(layout_for(759.), Layout::Single);
        assert_eq!(layout_for(760.), Layout::Split);
        assert_eq!(layout_for(1280.), Layout::Split);
    }

    #[test]
    fn accent_ink_meets_wcag_aa_contrast_on_light_and_dark_surfaces() {
        use super::accent_ink;
        use crate::theme::{Palette, Preferences, Theme};

        for (theme, p) in crate::theme::nullkeel_palettes() {
            let ink = accent_ink(p);
            let chip_bg = mix(p.surface, ink, if p.is_dark() { 0.14 } else { 0.09 });
            let row_bg = mix(p.elevated(), ink, if p.is_dark() { 0.10 } else { 0.08 });
            for (name, bg) in [
                ("canvas", p.canvas),
                ("surface", p.surface),
                ("elevated", p.elevated()),
                ("chip", chip_bg),
                ("row", row_bg),
            ] {
                let ratio = crowbar_theme::contrast_ratio(ink, bg);
                assert!(
                    ratio >= 4.5,
                    "theme {theme:?}: accent_ink {ink:#08x} on {name} {bg:#08x} has contrast {ratio:.2} < 4.5"
                );
            }
        }

        let mut light = Palette::for_preferences(&Preferences {
            theme: Theme::Light,
            ..Preferences::default()
        });
        light.ui.accent = 0x49d7e8;
        assert!(crowbar_theme::contrast_ratio(light.accent, light.elevated()) < 4.5);
        assert!(crowbar_theme::contrast_ratio(accent_ink(light), light.elevated()) >= 4.5);
    }
}
