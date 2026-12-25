// SPDX-License-Identifier: MIT

use super::super::{
    Action, Key, Studio,
    controls::{Control, RADIUS, heading, quiet, ringed, status},
    topbar,
};
use super::left;
use crowbar_theme::{
    store::SavedAppearance,
    wallpaper::{Plain, Source},
};
use crowbar_ui::{Icon, bind_activate, compact, wallpaper_title};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;

fn tile(
    s: &mut Studio,
    index: usize,
    size: Size<Pixels>,
    w: &Window,
    cx: &mut Context<Studio>,
) -> Option<Stateful<Div>> {
    let p = s.palette;
    let session = s.session.as_ref()?;
    let selected = session.theme.selected() == Some(index);
    let name = wallpaper_title(&Source::Theme {
        id: session.theme.id().unwrap_or_default().to_owned(),
        file: session.theme.pictures().get(index)?.name().to_owned(),
    });
    let image = session.tiles.get(index)?.clone();
    let stop = session.theme.selected().unwrap_or(0) == index;
    let focus = s.controls.handle(Key::Picture(index), cx).tab_stop(stop);
    let focused = ringed(&focus, w);
    let tip = if selected && s.pinned() {
        format!("{name} · your pinned wallpaper stays when you apply")
    } else if selected {
        format!("{name} · shown when you apply")
    } else {
        name.clone()
    };
    let studio = cx.weak_entity();
    let tile = compact::choice_frame(
        div()
            .id(("picture", index))
            .role(Role::RadioButton)
            .aria_label(name)
            .aria_selected(selected)
            .aria_toggled(if selected { Toggled::True } else { Toggled::False })
            .track_focus(&focus)
            .flex_none()
            .relative()
            .p(px(2.))
            .rounded(px(RADIUS + 2.))
            .cursor_pointer(),
        p,
        selected,
        focused,
    )
    .child(
        div()
            .relative()
            .w(size.width)
            .h(size.height)
            .rounded(px(RADIUS - 2.))
            .overflow_hidden()
            .child(
                img(image)
                    .debug_selector(|| "Tile picture".into())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .rounded(px(RADIUS - 2.))
                    .object_fit(ObjectFit::Cover),
            ),
    )
    .child(
        div()
            .absolute()
            .inset(px(2.))
            .rounded(px(RADIUS - 2.))
            .border_1()
            .border_color(rgba((p.text << 8) | 0x24)),
    )
    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx));
    Some(bind_activate(tile, true, move |w, cx| {
        let _ = studio.update(cx, |s, cx| s.execute(Action::ShowPicture(index), w, cx));
    }))
}

fn strip_key(s: &mut Studio, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Studio>) {
    let count = s.theme().map_or(0, |theme| theme.pictures().len());
    let Some(at) = (0..count).find(|&index| s.focused(&Key::Picture(index), w)) else {
        return;
    };
    let next = match event.keystroke.key.as_str() {
        "left" => at.saturating_sub(1),
        "right" => (at + 1).min(count - 1),
        "home" => 0,
        "end" => count - 1,
        "delete" => {
            s.execute(Action::RemovePicture, w, cx);
            cx.stop_propagation();
            return;
        }
        _ => return,
    };
    cx.stop_propagation();
    s.execute(Action::ShowPicture(next), w, cx);
    s.focus_on(Key::Picture(next), w, cx);
}

fn left_alone(desktop: &SavedAppearance, count: usize) -> String {
    let setup = desktop.wallpaper();
    let kept = match (&setup.plain, &setup.source) {
        _ if setup.keep => "your pinned wallpaper".to_owned(),
        (Some(plain), _) => match plain.kind {
            Plain::Solid => "its solid color".to_owned(),
            Plain::Gradient => "its gradient".to_owned(),
        },
        (_, Some(source)) => format!("“{}”", wallpaper_title(source)),
        _ => "its own picture".to_owned(),
    };
    if count == 0 {
        format!("None yet. The desktop keeps {kept} with this theme.")
    } else {
        format!("The desktop keeps {kept}. Choose a wallpaper here to show it instead.")
    }
}

pub(super) fn view(s: &mut Studio, width: f32, w: &Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let Some(session) = &s.session else { return div() };
    let loading = session.loading;
    let chosen = session.theme.selected().is_some();
    let left_alone = s
        .left_alone()
        .map(|desktop| left_alone(desktop, session.theme.pictures().len()));
    let count = if loading {
        let listed = session.theme.id().and_then(|id| s.library.entry(id));
        listed.map_or(0, |entry| entry.theme.backgrounds.len())
    } else {
        session.theme.pictures().len()
    };
    let waits = left::is_shown(session);
    let narrow = width < p.text_size().grow(440.);
    let button = |key, icon, label: &'static str, action| {
        if narrow {
            Control::icon(key, icon, label, action).follow()
        } else {
            Control::text(key, label, action).follow()
        }
    };
    let colors = button(
        Key::PictureColors,
        Icon::Palette,
        "Use its colors",
        Action::PictureColors,
    )
    .enabled(chosen)
    .help("Take a new palette from the selected wallpaper");
    let remove = button(Key::RemovePicture, Icon::Trash, "Remove", Action::RemovePicture)
        .enabled(chosen)
        .help("Remove the selected wallpaper")
        .shortcut("Delete");
    let add = if narrow {
        Control::icon(Key::Add, Icon::Plus, "Add a wallpaper", Action::Menu(Key::Add)).follow()
    } else {
        Control::leading(Key::Add, Icon::Plus, "Add", Action::Menu(Key::Add)).follow()
    };
    let has = count > 0 && !loading;
    let head = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(if narrow { 4. } else { 8. }))
        .child(heading(p, "Wallpapers"))
        .when(count > 1, |d| d.child(quiet(p, count.to_string())))
        .child(div().flex_1().min_w(px(4.)))
        .when(has, |d| {
            d.child(colors.draw(&mut s.controls, p, w, cx))
                .child(remove.draw(&mut s.controls, p, w, cx))
        })
        .child(topbar::with_menu(s, Key::Add, add, w, cx))
        .mr(px(-8.));
    let across = width / count.clamp(2, 4) as f32 - 14.;
    let tile_width = across.clamp(104., 176.);
    let size = size(px(tile_width), px((tile_width * 9. / 16.).round()));
    let mut strip = div()
        .id("wallpapers")
        .role(Role::RadioGroup)
        .aria_label("Wallpapers")
        .on_key_down(cx.listener(strip_key))
        .ml(px(-8.))
        .w(px(width + 12.))
        .py(px(4.))
        .pl(px(4.))
        .flex()
        .gap(px(6.))
        .overflow_x_scroll()
        .track_scroll(&s.strip_scroll);
    for index in 0..count {
        strip = if loading {
            strip.child(
                div()
                    .flex_none()
                    .m(px(4.))
                    .w(size.width)
                    .h(size.height)
                    .rounded(px(RADIUS - 2.))
                    .bg(rgb(p.surface)),
            )
        } else {
            strip.children(tile(s, index, size, w, cx))
        };
    }
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(head)
        .when(count > 0, |d| d.child(strip))
        .children(match left_alone {
            Some(note) if count > 0 || !waits => Some(
                status("wallpapers-note", p, note)
                    .text_color(rgb(p.muted))
                    .into_any_element(),
            ),
            None if count == 0 && !waits => {
                Some(quiet(p, "None yet. The desktop shows its built-in wallpaper with this theme.").into_any_element())
            }
            _ => None,
        })
        .children(left::view(s, width, w, cx))
}
