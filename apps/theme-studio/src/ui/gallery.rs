// SPDX-License-Identifier: MIT

use super::{
    Action, Key, Page, Studio,
    controls::{RADIUS, quiet, ringed},
    work::Job,
};
use crowbar_actions::appearance::{
    AppearancePaths, WallpaperFile,
    library::WorkingTheme,
    thumbnails::{ThumbnailQueue, ThumbnailRequest, ThumbnailSize},
    wallpapers,
};
use crowbar_theme::wallpaper::Source;
use crowbar_ui::{Icon, bind_activate, compact, wallpaper_title};
use gpui::{prelude::*, *};
use gpui_component::{
    input::{InputEvent, InputState},
    tooltip::Tooltip,
};
use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    sync::Arc,
};

const TILE: f32 = 208.;
const GAP: f32 = 16.;

struct Listed {
    file: PathBuf,
    name: String,
    origin: String,
    words: String,
    ground: Option<u32>,
}

pub(super) struct Workspace {
    pub(super) query: Entity<InputState>,
    listed: Vec<Listed>,
    shown: Vec<usize>,
    pictures: HashMap<PathBuf, Option<Arc<RenderImage>>>,
    queue: ThumbnailQueue<Option<Arc<RenderImage>>>,
    added: BTreeSet<PathBuf>,
    asked: Option<PathBuf>,
    at: usize,
    read: bool,
    scroll: UniformListScrollHandle,
    _search: Subscription,
    _arrivals: Task<()>,
}

impl Workspace {
    pub(super) fn release(self, w: &mut Window) {
        for image in self.pictures.into_values().flatten() {
            let _ = w.drop_image(image);
        }
    }

    fn filter(&mut self, query: &str) {
        let query = query.to_lowercase();
        self.shown = (0..self.listed.len())
            .filter(|&index| {
                let words = &self.listed[index].words;
                query.split_whitespace().all(|word| words.contains(word))
            })
            .collect();
        self.at = 0;
    }
}

fn read(paths: &AppearancePaths, open: Option<&str>) -> Vec<Listed> {
    let store = paths.theme_store();
    let ground = |file: &WallpaperFile| match file.source() {
        Source::Theme { id, .. } => Some(store.get_theme(id)?.colors.surface),
        _ => None,
    };
    wallpapers(paths)
        .into_iter()
        .filter(|file| open.is_none_or(|open| !file.in_theme(open)))
        .map(|file| Listed {
            name: wallpaper_title(file.source()),
            origin: file.origin(),
            words: format!(
                "{} {} {}",
                wallpaper_title(file.source()),
                file.origin(),
                file.themes.join(" ")
            )
            .to_lowercase(),
            ground: ground(&file),
            file: file.file,
        })
        .collect()
}

pub(super) fn open(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) {
    let query = cx.new(|cx| InputState::new(w, cx).placeholder("Search wallpapers"));
    let search = cx.subscribe_in(&query, w, |s, field, event, _, cx| {
        if matches!(event, InputEvent::Change)
            && let Some(Page::Gallery(page)) = &mut s.page
        {
            page.filter(&field.read(cx).value());
            page.scroll.scroll_to_item(0, ScrollStrategy::Top);
            cx.notify();
        }
    });
    let (queue, mut arrivals) = s.paths.thumbnails().queue(|made| {
        let made = made.ok()?;
        crowbar_ui::render_wallpaper(made.width, made.height, made.rgba)
    });
    let paths = s.paths.clone();
    let open = s.theme().and_then(WorkingTheme::id).map(str::to_owned);
    let list = cx
        .background_executor()
        .spawn(async move { read(&paths, open.as_deref()) });
    let incoming = cx.spawn(async move |this, cx| {
        let listed = list.await;
        let _ = this.update(cx, |s, cx| {
            if let Some(Page::Gallery(page)) = &mut s.page {
                page.listed = listed;
                page.read = true;
                let query = page.query.read(cx).value();
                page.filter(&query);
                cx.notify();
            }
        });
        while let Some((request, image)) = arrivals.next().await {
            let stored = this.update(cx, |s, cx| {
                if let Some(Page::Gallery(page)) = &mut s.page {
                    page.pictures.insert(request.file, image);
                    cx.notify();
                }
            });
            if stored.is_err() {
                break;
            }
        }
    });
    query.read(cx).focus_handle(cx).focus(w, cx);
    s.enter_page(Page::Gallery(Box::new(Workspace {
        query,
        listed: Vec::new(),
        shown: Vec::new(),
        pictures: HashMap::new(),
        queue,
        added: BTreeSet::new(),
        asked: None,
        at: 0,
        read: false,
        scroll: UniformListScrollHandle::new(),
        _search: search,
        _arrivals: incoming,
    })));
}

pub(super) fn choose(s: &mut Studio, index: usize, w: &mut Window, cx: &mut Context<Studio>) {
    let Some(Page::Gallery(page)) = &mut s.page else { return };
    let Some(entry) = page.shown.get(index).and_then(|&at| page.listed.get(at)) else {
        return;
    };
    page.at = index;
    let file = entry.file.clone();
    if !page.added.contains(&file) {
        page.asked = Some(file.clone());
        s.run(Job::AddPictures(vec![file]), w, cx);
    }
}

pub(super) fn answered(s: &mut Studio, added: bool) {
    if let Some(Page::Gallery(page)) = &mut s.page {
        page.added.extend(page.asked.take().filter(|_| added));
    }
}

fn columns(s: &Studio) -> usize {
    let room = s.layout.width - 2. * side(s);
    (((room + GAP) / (s.palette.text_size().grow(TILE) + GAP)) as usize).max(1)
}

fn side(s: &Studio) -> f32 {
    if s.layout.width < 480. { 12. } else { 24. }
}

fn grid_key(s: &mut Studio, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Studio>) {
    let across = columns(s);
    let Some(Page::Gallery(page)) = &s.page else { return };
    let count = page.shown.len();
    if count == 0 || event.keystroke.modifiers.modified() {
        return;
    }
    let at = page.at.min(count - 1);
    let searching = page.query.read(cx).focus_handle(cx).is_focused(w);
    let next = match event.keystroke.key.as_str() {
        "down" if searching => at,
        _ if searching => return,
        "left" => at.saturating_sub(1),
        "right" => (at + 1).min(count - 1),
        "up" => at.checked_sub(across).unwrap_or(at),
        "down" => (at + across).min(count - 1),
        "home" => 0,
        "end" => count - 1,
        _ => return,
    };
    if let Some(Page::Gallery(page)) = &mut s.page {
        page.at = next;
        page.scroll.scroll_to_item(next / across, ScrollStrategy::Nearest);
    }
    s.focus_on(Key::Wallpaper(next), w, cx);
    cx.stop_propagation();
    cx.notify();
}

fn tile(
    s: &mut Studio,
    index: usize,
    size: Size<Pixels>,
    w: &Window,
    cx: &mut Context<Studio>,
) -> Option<Stateful<Div>> {
    let p = s.palette;
    let Some(Page::Gallery(page)) = &s.page else {
        return None;
    };
    let entry = page.listed.get(*page.shown.get(index)?)?;
    let image = page.pictures.get(&entry.file).cloned().flatten();
    let added = page.added.contains(&entry.file);
    let (name, origin) = (entry.name.clone(), entry.origin.clone());
    let ground = entry.ground.unwrap_or(p.surface);
    let stop = page.at == index;
    let focus = s.controls.handle(Key::Wallpaper(index), cx).tab_stop(stop);
    let focused = ringed(&focus, w);
    let studio = cx.weak_entity();
    let tip = format!("{name} · {origin}");
    let picture = div()
        .relative()
        .w(size.width)
        .h(size.height)
        .rounded(px(RADIUS))
        .bg(rgb(ground))
        .overflow_hidden()
        .children(image.map(|image| {
            img(image)
                .debug_selector(|| "Wallpaper picture".into())
                .absolute()
                .inset_0()
                .size_full()
                .rounded(px(RADIUS))
                .object_fit(ObjectFit::Cover)
        }))
        .when(added, |d| {
            d.child(
                div()
                    .absolute()
                    .top(px(8.))
                    .right(px(8.))
                    .size(px(24.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(p.accent))
                    .child(p.icon(Icon::Check, p.on_accent, 16.)),
            )
        });
    let tile = div()
        .id(("wallpaper", index))
        .role(Role::Button)
        .aria_label(format!("Add {name}"))
        .aria_value(if added {
            format!("{origin} · Added")
        } else {
            origin.clone()
        })
        .track_focus(&focus)
        .w(size.width)
        .flex_none()
        .rounded(px(RADIUS + 2.))
        .cursor_pointer()
        .when(focused, |d| compact::focus_ring(d, p))
        .child(picture)
        .child(
            div()
                .flex()
                .gap(px(8.))
                .pt(px(6.))
                .px(px(2.))
                .h(p.grow(28.))
                .text_size(p.interface.px(12.))
                .child(div().flex_none().max_w(relative(0.6)).truncate().child(name))
                .child(quiet(p, origin).flex_1().min_w_0().truncate()),
        )
        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx));
    Some(bind_activate(tile, true, move |w, cx| {
        let _ = studio.update(cx, |s, cx| s.execute(Action::PickFrom(index), w, cx));
    }))
}

pub(super) fn body(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let (side, across) = (side(s), columns(s));
    let Some(Page::Gallery(page)) = &s.page else {
        return div();
    };
    let width = (s.layout.width - 2. * side - GAP * (across - 1) as f32) / across as f32;
    let tile_size = size(px(width), px((width * 9. / 16.).round()));
    let row_height = tile_size.height + p.grow(28.) + px(GAP);
    let count = page.shown.len();
    let empty = page.read && count == 0;
    let thumbnail = ThumbnailSize::for_width((width * w.scale_factor()) as u32);
    let list = uniform_list(
        "wallpaper-grid",
        count.div_ceil(across),
        cx.processor(move |s: &mut Studio, range: std::ops::Range<usize>, w, cx| {
            if let Some(Page::Gallery(page)) = &s.page {
                let from = range.start * across;
                let to = ((range.end + 2) * across).min(page.shown.len());
                let wanted: Vec<_> = page.shown[from.min(to)..to]
                    .iter()
                    .map(|&index| page.listed[index].file.clone())
                    .filter(|file| !page.pictures.contains_key(file))
                    .map(|file| ThumbnailRequest { file, size: thumbnail })
                    .collect();
                page.queue.show(wanted);
            }
            range
                .map(|row| {
                    let mut line = div().flex().h(row_height).pt(px(4.)).px(px(side)).gap(px(GAP));
                    for index in row * across..(row + 1) * across {
                        line = line.children(tile(s, index, tile_size, w, cx));
                    }
                    line
                })
                .collect()
        }),
    )
    .track_scroll(&page.scroll)
    .flex_1()
    .min_h_0();
    let query = crowbar_ui::component_input(&page.query, w, cx).aria_label("Search wallpapers");
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .on_key_down(cx.listener(grid_key))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(16.))
                .px(px(side))
                .py(px(if s.layout.low() { 4. } else { 16. }))
                .child(div().w_full().max_w(p.grow(320.)).child(query))
                .when(!s.layout.narrower_than(640.), |d| {
                    d.child(quiet(p, "Choose one to add it to the open theme."))
                }),
        )
        .when(empty, |d| d.child(quiet(p, "No wallpaper has this name.").px(px(side))))
        .child(list)
}
