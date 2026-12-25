// SPDX-License-Identifier: MIT

mod code;
mod controls;
mod desktop;

use super::{
    Action, Key, Studio,
    controls::{Choice, Control, Look, RADIUS, quiet, ringed, status, tabs},
    menu,
    session::Session,
};
use crowbar_theme::{
    Appearance,
    accessibility::display_colors,
    color::Rgb,
    editing::{Group, Measurement, Role as Ink, Vision},
    style::SurfaceStyle,
};
use crowbar_ui::{Icon, UiPalette, bind_activate, compact, toggle_pill};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;
use std::sync::Arc;

const SHARP: (u32, u32) = (1600, 900);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Scene {
    #[default]
    Desktop,
    Code,
    Controls,
}

impl Scene {
    pub(super) const ALL: [Self; 3] = [Self::Desktop, Self::Code, Self::Controls];

    const fn name(self) -> &'static str {
        match self {
            Self::Desktop => "Desktop",
            Self::Code => "Code and terminal",
            Self::Controls => "Controls and Agent",
        }
    }

    const fn short(self) -> &'static str {
        match self {
            Self::Desktop => "Desktop",
            Self::Code => "Code",
            Self::Controls => "Controls",
        }
    }

    fn shows(self, role: Ink) -> bool {
        match role.group() {
            Group::Terminal | Group::Syntax => self == Self::Code,
            Group::Status => self == Self::Controls,
            Group::Interaction => self != Self::Code,
            Group::Surfaces | Group::Text => true,
        }
    }
}

struct Sharp {
    digest: [u8; 32],
    image: Option<Arc<RenderImage>>,
}

#[derive(Default)]
pub(super) struct Preview {
    pub(super) scene: Scene,
    pub(super) vision: Vision,
    pub(super) on_desktop: bool,
    shown: bool,
    sharp: Option<Sharp>,
}

impl Preview {
    pub(super) fn show(&mut self, role: Ink) {
        if let Some(&scene) = Scene::ALL.iter().find(|scene| scene.shows(role))
            && !self.scene.shows(role)
        {
            self.scene = scene;
        }
    }

    pub(super) fn settle(&mut self, showing: bool) -> Option<&'static str> {
        let was = std::mem::replace(&mut self.shown, showing);
        if showing || !self.on_desktop {
            return None;
        }
        self.on_desktop = false;
        Some(if was {
            "The desktop preview ended."
        } else {
            "The desktop cannot show a preview now."
        })
    }

    pub(super) fn forget(&mut self, w: &mut Window) {
        if let Some(image) = self.sharp.take().and_then(|sharp| sharp.image) {
            let _ = w.drop_image(image);
        }
    }
}

pub(super) const fn vision_name(vision: Vision) -> &'static str {
    match vision {
        Vision::Standard => "Full color vision",
        Vision::Protanopia => "Protanopia",
        Vision::Deuteranopia => "Deuteranopia",
        Vision::Tritanopia => "Tritanopia",
    }
}

fn picture(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) -> Option<Arc<RenderImage>> {
    let session = s.session.as_ref()?;
    let index = session.theme.selected()?;
    let small = session.tiles.get(index)?.clone();
    let picture = session.theme.pictures().get(index)?.clone();
    let digest = picture.preview().digest;
    if let Some(sharp) = &s.preview.sharp
        && sharp.digest == digest
    {
        return Some(sharp.image.clone().unwrap_or(small));
    }
    if s.layout.preview * w.scale_factor() <= picture.preview().width as f32 {
        return Some(small);
    }
    s.preview.forget(w);
    s.preview.sharp = Some(Sharp { digest, image: None });
    let task = cx.background_executor().spawn(async move {
        let shown = picture.sharp(SHARP.0, SHARP.1).ok()?;
        crowbar_ui::render_image_from_rgba(shown.width, shown.height, shown.rgba)
    });
    cx.spawn_in(w, async move |this, cx| {
        let image = task.await;
        let _ = this.update_in(cx, |s, w, cx| {
            match &mut s.preview.sharp {
                Some(sharp) if sharp.digest == digest => sharp.image = image,
                _ => {
                    if let Some(image) = image {
                        let _ = w.drop_image(image);
                    }
                }
            }
            cx.notify();
        });
    })
    .detach();
    Some(small)
}

struct Stage {
    p: UiPalette,
    ansi: [u32; 16],
    selected_text: u32,
    agent: u32,
    style: SurfaceStyle,
    name: String,
}

impl Stage {
    fn new(s: &Studio, session: &Session) -> Self {
        let theme = &session.theme;
        let mut shown = display_colors(theme.appearance, &theme.colors());
        let vision = s.preview.vision;
        if vision != Vision::Standard {
            let colors = &mut shown.colors;
            let inks = colors.inks();
            for base in [
                &mut colors.canvas,
                &mut colors.surface,
                &mut colors.surface_elevated,
                &mut colors.text,
                &mut colors.muted,
                &mut colors.line,
                &mut colors.accent,
                &mut colors.on_accent,
                &mut colors.focus,
                &mut colors.danger,
                &mut colors.warning,
                &mut colors.success,
            ] {
                *base = vision.show(*base);
            }
            for slot in &mut colors.ansi {
                *slot = vision.show(*slot);
            }
            let seen = |ink| Some(Rgb::from_color(vision.show(ink)));
            let details = &mut colors.details;
            details.hover = seen(inks.hover);
            details.pressed = seen(inks.pressed);
            details.selection = seen(inks.selection);
            details.keyword = seen(inks.keyword);
            details.comment = seen(inks.comment);
            details.string = seen(inks.string);
            details.number = seen(inks.number);
            details.punctuation = seen(inks.punctuation);
        }
        let own = UiPalette::from_display(&shown);
        let p = UiPalette {
            interface: s.palette.interface,
            mono: s.palette.mono,
            room: s.palette.room,
            icons: crowbar_ui::IconPalette {
                treatment: s.palette.icons.treatment,
                folder: own.icons.folder,
            },
            ..own
        };
        Self {
            style: p.surface_style(s.style),
            ansi: shown.colors.ansi,
            selected_text: shown.colors.terminal_selection_text(),
            agent: shown.colors.agent(),
            name: session.title(),
            p,
        }
    }

    fn frame(&self, focused: bool, ground: u32) -> Div {
        let p = self.p;
        let border = f32::from(self.style.frame_border);
        div()
            .overflow_hidden()
            .rounded_t(px(f32::from(self.style.corners)))
            .bg(rgb(ground))
            .border(px(border))
            .border_color(rgb(if focused { p.focus } else { p.line }))
            .when(self.style.shadow > 0, |d| {
                d.shadow(vec![
                    BoxShadow::new(px(0.), px(2.), rgba(0x0000_0038).into())
                        .blur_radius(px(f32::from(self.style.shadow))),
                ])
            })
            .flex()
            .flex_col()
    }

    fn titlebar(&self, icon: Icon, title: &str, focused: bool, scale: f32) -> Div {
        let p = self.p;
        let radius = f32::from(self.style.corners) - f32::from(self.style.frame_border);
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8. * scale))
            .h(px(f32::from(self.style.title_height) * scale))
            .px(px(10. * scale))
            .rounded_t(px(radius.max(0.)))
            .bg(rgb(p.surface))
            .when(focused && self.style.frame_border == 0, |d| {
                d.border_b_2().border_color(rgb(p.focus))
            })
            .child(
                p.icon(
                    icon,
                    if icon == Icon::Folder { p.icons.folder } else { p.text },
                    14. * scale,
                )
                .flex_none(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(p.interface.px(12.) * scale)
                    .text_color(rgb(if focused { p.text } else { p.muted }))
                    .child(title.to_owned()),
            )
            .children(
                [Icon::Minus, Icon::Rectangle, Icon::Close].map(|icon| p.icon(icon, p.muted, 11. * scale).flex_none()),
            )
    }
}

fn pair_name(pair: &Measurement) -> String {
    let place = if pair.selected { " in a selected row" } else { "" };
    let ink = match pair.ink.label().split_once(" · ") {
        Some((_, name)) => format!("Terminal {}", name.to_lowercase()),
        None => pair.ink.label().to_owned(),
    };
    format!("{ink} on {}{place}", pair.ground.label().to_lowercase())
}

fn contrast(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Option<Div> {
    let p = s.palette;
    let session = s.session.as_ref().filter(|session| !session.loading)?;
    let row = div().flex().flex_none().items_center().gap(px(10.)).min_h(p.grow(40.));
    let Some(failing) = session.failing() else {
        return s.picker.open.is_some().then_some(row);
    };
    let pair = failing.worst.contrast;
    let ratio = (pair.ratio() * 10.).floor() / 10.;
    let text = format!("{} is hard to read", pair_name(&failing.worst));
    let mut measured = format!("{ratio:.1}:1, needs {:.1}:1", pair.minimum);
    match failing.count - 1 {
        0 => (),
        1 => measured += " · 1 more pair",
        more => measured = format!("{measured} · {more} more pairs"),
    }
    let tip = format!("{text}\n{measured}");
    let repair = Control::text(Key::Repair, "Repair", Action::Repair)
        .look(Look::Tinted)
        .help("Change only what is needed. You can undo it");
    Some(
        row.child(p.icon(Icon::Info, p.warning, 16.).flex_none())
            .child(
                status("contrast", p, text.clone())
                    .aria_description(measured.clone())
                    .flex_1()
                    .child(quiet(p, measured).truncate())
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx)),
            )
            .child(repair.draw(&mut s.controls, p, w, cx)),
    )
}

fn desktop_switch(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Stateful<Div> {
    let p = s.palette;
    let on = s.preview.on_desktop;
    let focus = s.controls.handle(Key::Desktop, cx);
    let focused = ringed(&focus, w);
    let studio = cx.weak_entity();
    let row = div()
        .id("desktop-preview")
        .role(Role::Switch)
        .aria_label("Preview on desktop")
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .track_focus(&focus)
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.))
        .h(p.grow(32.))
        .px(px(8.))
        .mx(px(-8.))
        .rounded(px(RADIUS))
        .border_2()
        .border_color(transparent_black())
        .cursor_pointer()
        .text_size(p.interface.px(12.))
        .hover(move |d| d.bg(rgb(p.surface)))
        .when(focused, |d| d.border_dashed().border_color(rgb(p.focus)))
        .child("Preview on desktop")
        .child(toggle_pill(on, p))
        .tooltip(|w, cx| Tooltip::new("Show this theme on the whole desktop while you work").build(w, cx));
    bind_activate(row, true, move |w, cx| {
        let _ = studio.update(cx, |s, cx| s.execute(Action::Desktop, w, cx));
    })
}

pub(super) fn view(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let margin = if s.layout.beside { 20. } else { s.layout.margin() };
    let width = s.layout.preview - 2. * margin;
    let pane = div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .gap(px(12.))
        .px(px(margin))
        .pt(px(if s.layout.low() { 4. } else { 16. }))
        .pb(px(if s.layout.low() { 4. } else { 12. }))
        .when(s.layout.beside, |d| {
            d.border_l_1().border_color(rgb(p.surface_elevated))
        });
    let image = picture(s, w, cx);
    if let Some(sampler) = s.picker.sampler {
        let room = size(px(width), px((s.layout.height - 110.).max(40.)));
        return pane.child(sampler.view(s, image, room, w, cx));
    }
    let Some(session) = &s.session else { return pane };
    let stage = Stage::new(s, session);
    let short = width < p.text_size().grow(400.);
    let scene = s.preview.scene;
    let choices = Scene::ALL
        .map(|choice| Choice {
            key: Key::Scene(choice),
            label: if short { choice.short() } else { choice.name() },
            name: choice.name(),
            selected: scene == choice,
            help: None,
            action: Action::Scene(choice),
        })
        .into();
    let tabs = tabs("Preview", choices, &mut s.controls, p, w, cx).flex_none();
    let body = match scene {
        Scene::Desktop => desktop::view(&stage, image, width, w).into_any_element(),
        Scene::Code => code::view(&stage, width).into_any_element(),
        Scene::Controls => controls::view(&stage, width, w).into_any_element(),
    };
    let tone = match session.theme.appearance {
        Appearance::Dark => "dark",
        Appearance::Light => "light",
    };
    let frame = div()
        .id("live-preview")
        .role(Role::Group)
        .aria_label("Live preview")
        .aria_value(format!("{}, {tone}, {}", stage.name, vision_name(s.preview.vision)))
        .flex_1()
        .min_h(px(40.))
        .rounded(px(RADIUS + 2.))
        .overflow_hidden()
        .border_1()
        .border_color(rgb(p.surface_elevated))
        .child(body);
    let vision = Control::text(
        Key::Vision,
        if s.preview.vision == Vision::Standard {
            "Color vision"
        } else {
            vision_name(s.preview.vision)
        },
        Action::Menu(Key::Vision),
    )
    .help("See the colors as people with a color vision deficiency do");
    let simulated = s.preview.vision != Vision::Standard;
    let vision = {
        let open = s.menu.as_ref().is_some_and(|menu| menu.opener == Key::Vision);
        let menu = menu::anchored(s, &Key::Vision, true, w, cx);
        div()
            .flex_none()
            .relative()
            .child(
                vision
                    .tips(!open)
                    .draw(&mut s.controls, p, w, cx)
                    .aria_expanded(open)
                    .px(px(8.))
                    .mr(px(-8.))
                    .text_size(p.interface.px(12.))
                    .text_color(rgb(if simulated { compact::signal(p) } else { p.muted })),
            )
            .child(div().absolute().bottom_0().right_0().children(menu))
    };
    let notice = contrast(s, w, cx);
    pane.child(tabs)
        .child(frame)
        .children(notice)
        .when(!s.layout.low(), |d| {
            d.child(
                div()
                    .flex()
                    .flex_none()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .child(desktop_switch(s, w, cx))
                    .child(vision),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::{Ink, Preview, Scene};

    #[test]
    fn opening_a_color_shows_a_scene_that_uses_it_and_stays_where_it_can() {
        for scene in Scene::ALL {
            for &role in Ink::ALL {
                let mut preview = Preview {
                    scene,
                    ..Preview::default()
                };
                preview.show(role);
                assert!(preview.scene.shows(role), "{role}");
                assert!(preview.scene == scene || !scene.shows(role), "{role}");
            }
        }
    }

    #[test]
    fn a_desktop_preview_that_ends_or_never_starts_turns_its_switch_off() {
        let mut preview = Preview {
            on_desktop: true,
            ..Preview::default()
        };
        assert_eq!(preview.settle(true), None);
        assert!(preview.on_desktop);
        assert_eq!(preview.settle(false), Some("The desktop preview ended."));
        assert!(!preview.on_desktop);
        preview.on_desktop = true;
        assert_eq!(preview.settle(false), Some("The desktop cannot show a preview now."));
        assert_eq!(preview.settle(false), None);
    }
}
