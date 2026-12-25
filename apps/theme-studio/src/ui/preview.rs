// SPDX-License-Identifier: MIT

mod code;
mod controls;
mod desktop;

use super::{
    Action, Key, Studio,
    controls::{Choice, Control, Look, RADIUS, quiet, ringed, status, tabs},
    menu::{self, Item},
    session::Session,
    topbar,
};
use crowbar_actions::appearance::{AppearancePaths, BackgroundPreview, library::Picture, wallpaper_pixels};
use crowbar_theme::{
    Appearance,
    accessibility::{DisplayColors, display_colors},
    builtin::nullkeel,
    color::Rgb,
    editing::{Group, Measurement, Role as Ink, Vision},
    store::SavedAppearance,
    style::SurfaceStyle,
    wallpaper::{Fit, Setup},
};
use crowbar_ui::{Icon, SampleWallpaper, UiPalette, bind_activate, compact, toggle_pill};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;
use std::{path::PathBuf, sync::Arc};

const SHARP: (u32, u32) = (1600, 900);
const TITLEBAR: f32 = 28.;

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

#[derive(Clone, PartialEq)]
enum Subject {
    Own([u8; 32]),
    Desktop(PathBuf),
}

enum Source {
    Own(Box<Picture>),
    Desktop(PathBuf),
}

impl Source {
    fn read(&self) -> Option<(BackgroundPreview, (u32, u32))> {
        match self {
            Self::Own(picture) => picture.sharp(SHARP.0, SHARP.1).ok(),
            Self::Desktop(file) => wallpaper_pixels(file, SHARP.0, SHARP.1).ok(),
        }
    }
}

type Drawn = (Arc<RenderImage>, (u32, u32));

struct Sharp {
    subject: Subject,
    drawn: Option<Drawn>,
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
        if let Some((image, _)) = self.sharp.take().and_then(|sharp| sharp.drawn) {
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

pub(super) fn visions(s: &Studio) -> impl Iterator<Item = Item> + use<> {
    let present = s.preview.vision;
    Vision::ALL.into_iter().map(move |vision| {
        let item = Item::new(Icon::Highlight, vision_name(vision), "", Action::Vision(vision));
        item.chosen(vision == present)
    })
}

fn setup(s: &Studio) -> Setup {
    let desktop = s.saved.as_ref().map(SavedAppearance::wallpaper);
    let stays = s.left_alone().is_some();
    Setup {
        adjustments: desktop.map_or_default(|setup| setup.adjustments),
        plain: desktop.filter(|_| stays).and_then(|setup| setup.plain),
        ..Setup::default()
    }
}

fn shown_file(paths: &AppearancePaths, desktop: &SavedAppearance) -> PathBuf {
    let store = paths.theme_store();
    let saved = desktop.wallpaper_file(&store);
    saved.unwrap_or_else(|| store.wallpaper_path(desktop.builtin_wallpaper()))
}

fn picture(s: &mut Studio, fit: Fit, w: &mut Window, cx: &mut Context<Studio>) -> Option<Drawn> {
    let theme = &s.session.as_ref()?.theme;
    let (subject, source, small) = if let Some(index) = theme.selected() {
        let picture = theme.pictures().get(index)?.clone();
        let (shown, tile) = (picture.preview(), s.session.as_ref()?.tiles.get(index)?.clone());
        let small = (tile, (shown.width, shown.height));
        (Subject::Own(shown.digest), Source::Own(Box::new(picture)), Some(small))
    } else {
        let desktop = s.left_alone().filter(|desktop| desktop.wallpaper().plain.is_none())?;
        let file = shown_file(&s.paths, desktop);
        (Subject::Desktop(file.clone()), Source::Desktop(file), None)
    };
    let wide = small.as_ref().map_or(0, |(_, (width, _))| *width);
    let small = small.filter(|_| fit != Fit::Center);
    if let Some(sharp) = s.preview.sharp.as_ref().filter(|sharp| sharp.subject == subject) {
        return sharp.drawn.clone().or(small);
    }
    if small.is_some() && s.layout.preview * w.scale_factor() <= wide as f32 {
        return small;
    }
    s.preview.forget(w);
    s.preview.sharp = Some(Sharp {
        subject: subject.clone(),
        drawn: None,
    });
    let task = cx.background_executor().spawn(async move {
        let (shown, own) = source.read()?;
        let image = crowbar_ui::render_wallpaper(shown.width, shown.height, shown.rgba)?;
        Some((image, own))
    });
    cx.spawn_in(w, async move |this, cx| {
        let drawn = task.await;
        let _ = this.update_in(cx, |s, w, cx| {
            match &mut s.preview.sharp {
                Some(sharp) if sharp.subject == subject => sharp.drawn = drawn,
                _ => {
                    if let Some((image, _)) = drawn {
                        let _ = w.drop_image(image);
                    }
                }
            }
            cx.notify();
        });
    })
    .detach();
    small
}

#[derive(Clone)]
struct Stage {
    p: UiPalette,
    ansi: [u32; 16],
    selected_text: u32,
    agent: u32,
    style: SurfaceStyle,
    name: String,
    wallpaper: SampleWallpaper,
}

impl Stage {
    fn new(s: &Studio, session: &Session, setup: &Setup, picture: Option<Drawn>, display: Option<f32>) -> Self {
        let theme = &session.theme;
        let colors = theme.colors();
        let mut shown = DisplayColors {
            is_dark: theme.appearance().is_dark(),
            contrast: display_colors(theme.appearance(), &colors).contrast,
            colors,
        };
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
                folder: own.icons.folder,
                ..s.palette.icons
            },
            ..own
        };
        Self {
            style: p.surface_style(s.style),
            ansi: shown.colors.ansi,
            selected_text: shown.colors.terminal_selection_text(),
            agent: shown.colors.agent(),
            name: session.title(),
            wallpaper: SampleWallpaper {
                image: picture,
                ground: setup.plain.map(|plain| plain.ground(&shown.colors)),
                fit: setup.adjustments.fit,
                veil: setup.veil(&shown.colors),
                display,
                arriving: None,
            },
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
            .h(px(TITLEBAR * scale))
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

fn ground(stage: &Stage) -> Div {
    let p = stage.p;
    let wallpaper = stage.wallpaper.clone();
    let layer = canvas(
        move |area, w, cx| {
            let (width, height) = (area.size.width, area.size.height);
            let layer = wallpaper.layer((width.into(), height.into()), 9.);
            let mut layer = div().relative().w(width).h(height).child(layer).into_any_element();
            layer.prepaint_as_root(area.origin, area.size.map(AvailableSpace::Definite), w, cx);
            layer
        },
        |_, mut layer, w, cx| layer.paint(w, cx),
    );
    div()
        .relative()
        .size_full()
        .overflow_hidden()
        .rounded(px(9.))
        .bg(rgb(p.canvas))
        .text_color(rgb(p.text))
        .child(layer.absolute().inset_0().size_full())
}

fn complaint(pair: &Measurement) -> String {
    let what = match (pair.ink, pair.ink.group()) {
        (Ink::Text | Ink::OnAccent, _) => "Text is hard to read".to_owned(),
        (Ink::Muted | Ink::Danger | Ink::Warning | Ink::Success, _) => {
            format!("{} text is hard to read", pair.ink.label())
        }
        (Ink::Line, _) => "Lines are hard to see".to_owned(),
        (Ink::Focus, _) => "The focus color is hard to see".to_owned(),
        (Ink::Selection, _) => "The edge of a selection is hard to see".to_owned(),
        (Ink::Accent, _) => "The accent is hard to see".to_owned(),
        (Ink::Hover | Ink::Pressed, _) => format!("{} buttons are hard to see", pair.ink.label()),
        (Ink::Comment, _) => "Comments in code are hard to read".to_owned(),
        (Ink::Punctuation, _) => "Punctuation in code is hard to read".to_owned(),
        (_, Group::Terminal) => {
            let name = pair.ink.label();
            let name = name.split_once(" · ").map_or(name, |(_, name)| name);
            format!("{name} is hard to read in the terminal")
        }
        _ => format!("{}s in code are hard to read", pair.ink.label()),
    };
    let place = match (pair.ground, pair.ink) {
        _ if pair.selected && pair.ink != Ink::Selection => " in a selected row",
        (_, ink) if matches!(ink.group(), Group::Terminal | Group::Syntax) => "",
        (Ink::Canvas, _) => " on the canvas",
        (Ink::Surface, _) => " on panels",
        (Ink::Elevated, _) => " on menus and dialogs",
        (Ink::Accent, _) => " on accent buttons",
        (Ink::Hover, _) => " on a button under the pointer",
        (Ink::Pressed, _) => " on a pressed button",
        _ => "",
    };
    format!("{what}{place}")
}

fn contrast(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Option<Div> {
    let p = s.palette;
    let session = s.session.as_ref().filter(|session| !session.loading)?;
    let failing = session.failing()?;
    let pair = failing.worst.contrast;
    let ratio = (pair.ratio() * 10.).floor() / 10.;
    let mut text = complaint(&failing.worst);
    let mut detail = format!("{ratio:.1}:1, needs {:.1}:1", pair.minimum);
    match failing.count - 1 {
        0 => (),
        1 => detail += " · 1 more pair",
        more => detail = format!("{detail} · {more} more pairs"),
    }
    let mut tip = format!("{text}\n{detail}\nThe desktop shifts such colors until they can be read.");
    if failing.unreadable {
        let usual = nullkeel(session.theme.appearance()).name;
        tip = format!("{text}\n{detail}");
        detail = match failing.count {
            1 => text,
            count => format!("{count} pairs of colors are hard to read"),
        };
        text = format!("The desktop would use {usual} instead");
    }
    let repair = Control::text(Key::Repair, "Repair", Action::Repair)
        .look(Look::Tinted)
        .help("Change only what is needed. You can undo it");
    let low = s.layout.low();
    Some(
        div()
            .absolute()
            .bottom(px(8.))
            .left(px(8.))
            .right(px(8.))
            .flex()
            .items_center()
            .gap(px(10.))
            .min_h(p.grow(if low { 36. } else { 48. }))
            .pl(px(12.))
            .pr(px(8.))
            .rounded(px(RADIUS))
            .bg(rgb(p.surface))
            .border_1()
            .border_color(rgb(p.line))
            .shadow(vec![
                BoxShadow::new(px(0.), px(2.), rgba(0x0000_0038).into()).blur_radius(px(12.)),
            ])
            .occlude()
            .child(p.icon(Icon::Info, p.warning, 16.).flex_none())
            .child(
                status("contrast", p, text)
                    .aria_description(detail.clone())
                    .flex_1()
                    .truncate()
                    .when(!low, |d| d.child(quiet(p, detail).truncate()))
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
    let setup = setup(s);
    let picture = picture(s, setup.adjustments.fit, w, cx);
    if let Some(sampler) = s.picker.sampler {
        let own = s.session.as_ref().and_then(Session::selected_tile);
        let image = own.map(|tile| picture.map_or(tile, |(image, _)| image));
        let room = size(px(width), px((s.layout.height - 110.).max(40.)));
        return pane.child(sampler.view(s, image, room, w, cx));
    }
    let Some(session) = &s.session else { return pane };
    let display = w.display(cx).and_then(|display| display.physical_size());
    let display = display.map(|size| size.width.0 as f32);
    let stage = Stage::new(s, session, &setup, picture, display);
    let tone = match session.theme.appearance() {
        Appearance::Dark => "dark",
        Appearance::Light => "light",
    };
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
    let low = s.layout.low();
    let tabs = tabs("Preview", choices, &mut s.controls, p, w, cx).flex_none();
    let options = low.then(|| {
        let options = Control::icon(Key::Options, Icon::More, "Preview options", Action::Menu(Key::Options));
        topbar::with_menu(s, Key::Options, options, w, cx)
    });
    let head = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .child(tabs)
        .children(options);
    let body = match scene {
        Scene::Desktop => desktop::view(&stage, width, w).into_any_element(),
        Scene::Code => code::view(&stage, width).into_any_element(),
        Scene::Controls => controls::view(&stage, width, w).into_any_element(),
    };
    let notice = contrast(s, w, cx);
    let frame = div()
        .id("live-preview")
        .relative()
        .role(Role::Group)
        .aria_label("Live preview")
        .aria_value(format!("{}, {tone}, {}", stage.name, vision_name(s.preview.vision)))
        .flex_1()
        .min_h(px(40.))
        .rounded(px(RADIUS + 2.))
        .overflow_hidden()
        .border_1()
        .border_color(rgb(p.surface_elevated))
        .child(body)
        .children(notice);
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
    let vision = (!low).then(|| {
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
    });
    let foot = vision.map(|vision| {
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .justify_between()
            .child(desktop_switch(s, w, cx))
            .child(vision)
    });
    pane.child(head).child(frame).children(foot)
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
