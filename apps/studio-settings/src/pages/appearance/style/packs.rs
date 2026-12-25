// SPDX-License-Identifier: MIT
//! What is installed, what can be, and the installs under way. All of it is read and done off the
//! window's thread.

use super::{Settings, controls};
use crate::theme::Palette;
use crowbar_actions::{
    ActionError,
    packs::{AddedFonts, FontFamily, FontRefusal, IconPack, PACKS, Pack, Packs, Progress, RemovedFont, font_title},
};
use crowbar_theme::{
    icons::{AppIcons, PackName},
    typography::FontName,
};
use crowbar_ui::{FontBook, FontRole, Icon};
use gpui::{AnyElement, Context, RenderImage, font, img, prelude::*, px};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

const SHOWN_APPS: [&str; 5] = ["chromium", "foot", "mpv", "firefox", "steam"];
const LOOKED_FOR: usize = 16;

pub(crate) trait Library: Send + Sync {
    fn fonts(&self) -> Result<[Vec<FontFamily>; 2], ActionError>;
    fn has(&self, pack: &Pack) -> bool;
    fn icon_packs(&self) -> Vec<IconPack>;
    fn icon(&self, pack: Option<PackName>, app: &str) -> Option<Vec<u8>>;
    fn install(&self, pack: &'static Pack, progress: &Progress<'_>) -> Result<(), ActionError>;
    fn remove(&self, pack: &'static Pack) -> Result<bool, ActionError>;
    fn add_fonts(&self, files: &[PathBuf]) -> Result<AddedFonts, ActionError>;
    fn remove_added(&self, name: FontName) -> Result<Option<RemovedFont>, ActionError>;
    fn refusal(&self, name: FontName) -> Option<FontRefusal>;
}

impl Library for Packs {
    fn fonts(&self) -> Result<[Vec<FontFamily>; 2], ActionError> {
        Packs::fonts(self)
    }

    fn has(&self, pack: &Pack) -> bool {
        Packs::has(self, pack)
    }

    fn icon_packs(&self) -> Vec<IconPack> {
        Packs::icon_packs(self)
    }

    fn icon(&self, pack: Option<PackName>, app: &str) -> Option<Vec<u8>> {
        self.icon_folders().with_pack(pack).draw(app)
    }

    fn install(&self, pack: &'static Pack, progress: &Progress<'_>) -> Result<(), ActionError> {
        Packs::install(self, pack, progress).map(drop)
    }

    fn remove(&self, pack: &'static Pack) -> Result<bool, ActionError> {
        Packs::remove(self, pack)
    }

    fn add_fonts(&self, files: &[PathBuf]) -> Result<AddedFonts, ActionError> {
        Packs::add_fonts(self, files)
    }

    fn remove_added(&self, name: FontName) -> Result<Option<RemovedFont>, ActionError> {
        Packs::remove_added(self, name)
    }

    fn refusal(&self, name: FontName) -> Option<FontRefusal> {
        Packs::font_files(self, name).err()
    }
}

#[cfg(test)]
pub(crate) struct Given(pub(crate) Arc<dyn Library>);

#[cfg(test)]
impl gpui::Global for Given {}

#[cfg(test)]
fn library(cx: &Context<Settings>) -> Option<Arc<dyn Library>> {
    cx.try_global::<Given>().map(|given| given.0.clone())
}

#[cfg(not(test))]
fn library(_: &Context<Settings>) -> Option<Arc<dyn Library>> {
    Packs::for_person().ok().map(|packs| Arc::new(packs) as _)
}

#[derive(Clone)]
pub(super) enum AppIcon {
    Symbol(Icon),
    Picture(Arc<RenderImage>),
}

impl AppIcon {
    fn read(pixels: Vec<u8>) -> Option<Self> {
        let edge = crowbar_protocol::launcher::ICON_EDGE;
        crowbar_ui::render_image_from_rgba(edge, edge, pixels).map(Self::Picture)
    }

    pub(super) fn draw(&self, size: f32, p: Palette) -> AnyElement {
        match self {
            Self::Symbol(symbol) => p.icon(*symbol, p.text, size).into_any_element(),
            Self::Picture(image) => img(image.clone()).size(px(size)).flex_none().into_any_element(),
        }
    }
}

#[derive(Clone)]
pub(super) struct Dress {
    pub(super) pack: Option<IconPack>,
    pub(super) apps: Vec<AppIcon>,
}

impl Dress {
    pub(super) fn own(player: Option<AppIcon>) -> Self {
        Self {
            pack: None,
            apps: vec![
                AppIcon::Symbol(Icon::Browser),
                AppIcon::Symbol(Icon::Terminal),
                player.unwrap_or(AppIcon::Symbol(Icon::Application)),
            ],
        }
    }

    pub(super) fn choice(&self) -> AppIcons {
        let pack = self.pack.as_ref().and_then(IconPack::choice);
        pack.map_or(AppIcons::Own, AppIcons::Pack)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum About {
    Fonts,
    Icons,
}

impl About {
    fn of(pack: &Pack) -> Self {
        if pack.is_font() { Self::Fonts } else { Self::Icons }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum End {
    Done,
    Stopped,
    Failed,
}

pub(super) struct Notice {
    pub(super) about: About,
    pub(super) end: End,
    pub(super) text: String,
}

struct Job {
    pack: &'static Pack,
    downloaded: Arc<AtomicU64>,
    cancelled: Arc<AtomicBool>,
}

#[derive(Default)]
pub(super) struct Shelf {
    library: Option<Arc<dyn Library>>,
    pub(super) fonts: [Vec<FontFamily>; 2],
    pub(super) dresses: Vec<Dress>,
    undressed: Vec<AppIcon>,
    installed: HashSet<&'static str>,
    drawable: HashSet<FontName>,
    refused: HashMap<FontName, FontRefusal>,
    jobs: Vec<Job>,
    pub(super) notice: Option<Notice>,
    pub(super) read: bool,
    reading: bool,
    stale: bool,
    seeking: bool,
}

struct Reading {
    fonts: Result<[Vec<FontFamily>; 2], ActionError>,
    dresses: Vec<Dress>,
    undressed: Vec<AppIcon>,
    installed: HashSet<&'static str>,
}

fn read(library: &dyn Library) -> Reading {
    let picture = |pack: Option<PackName>, app: &str| library.icon(pack, app).and_then(AppIcon::read);
    let own = Dress::own(picture(None, "mpv"));
    let packs = library.icon_packs().into_iter().map(|pack| {
        let choice = pack.choice();
        Dress {
            apps: SHOWN_APPS.iter().filter_map(|app| picture(choice, app)).collect(),
            pack: Some(pack),
        }
    });
    Reading {
        fonts: library.fonts(),
        dresses: std::iter::once(own).chain(packs).collect(),
        undressed: SHOWN_APPS.iter().filter_map(|app| picture(None, app)).collect(),
        installed: PACKS
            .iter()
            .filter(|pack| library.has(pack))
            .map(|pack| pack.id)
            .collect(),
    }
}

impl Shelf {
    pub(super) fn new() -> Self {
        Self {
            dresses: vec![Dress::own(None)],
            ..Default::default()
        }
    }

    pub(super) fn reading(&self) -> bool {
        self.reading
    }

    pub(super) fn knows(&self) -> bool {
        self.read && !self.seeking
    }

    pub(super) fn place(&self, choice: AppIcons) -> Option<usize> {
        self.dresses.iter().position(|dress| dress.choice() == choice)
    }

    pub(super) fn role(role: FontRole) -> usize {
        usize::from(role == FontRole::Monospace)
    }

    pub(super) fn dress(&self, choice: AppIcons) -> &[AppIcon] {
        match self.dresses.iter().find(|dress| dress.choice() == choice) {
            Some(dress) => &dress.apps,
            None if !self.undressed.is_empty() => &self.undressed,
            None => &self.dresses[0].apps,
        }
    }

    pub(super) fn has(&self, pack: &Pack) -> bool {
        self.installed.contains(pack.id)
    }

    pub(super) fn progress(&self, pack: &Pack) -> Option<f32> {
        let job = self.jobs.iter().find(|job| job.pack == pack)?;
        Some((job.downloaded.load(Ordering::Relaxed) as f32 / pack.bytes() as f32).min(1.))
    }

    pub(super) fn draws(&self, role: FontRole, name: FontName, cx: &gpui::App) -> bool {
        self.drawable.contains(&name) || FontBook::current(cx).state(role, name) == Some(crowbar_ui::FontState::Ready)
    }

    pub(super) fn refusal(&self, name: FontName) -> Option<FontRefusal> {
        self.refused.get(&name).copied()
    }

    pub(super) fn forget_success(&mut self) {
        self.notice.take_if(|notice| notice.end == End::Done);
    }

    pub(super) fn move_on(&mut self) {
        self.notice.take_if(|notice| notice.about == About::Fonts);
    }

    pub(super) fn said(&self, about: About) -> Option<&Notice> {
        self.notice.as_ref().filter(|notice| notice.about == about)
    }
}

fn shelf(this: &mut Settings) -> &mut Shelf {
    &mut controls(this).shelf
}

impl super::Controls {
    pub(super) fn seek(&mut self, choice: AppIcons, cx: &mut Context<Settings>) {
        let shelf = &mut self.shelf;
        if (shelf.read || shelf.reading) && shelf.place(choice).is_none() {
            shelf.seeking = true;
            self.read_shelf(cx);
        }
    }

    pub(super) fn read_shelf(&mut self, cx: &mut Context<Settings>) {
        let shelf = &mut self.shelf;
        if shelf.library.is_none() {
            shelf.library = library(cx);
        }
        let Some(library) = shelf.library.clone() else {
            shelf.read = true;
            shelf.seeking = false;
            return;
        };
        if std::mem::replace(&mut shelf.reading, true) {
            shelf.stale = true;
            return;
        }
        let task = cx.background_executor().spawn(async move { read(library.as_ref()) });
        cx.spawn(async move |this, cx| {
            let read = task.await;
            let _ = this.update(cx, |this, cx| {
                let style = controls(this);
                let shelf = &mut style.shelf;
                shelf.reading = false;
                shelf.read = true;
                shelf.dresses = read.dresses;
                shelf.undressed = read.undressed;
                shelf.installed = read.installed;
                match read.fonts {
                    Ok(fonts) => shelf.fonts = fonts,
                    Err(error) => {
                        shelf.notice = Some(Notice {
                            about: About::Fonts,
                            end: End::Failed,
                            text: error.message,
                        });
                    }
                }
                let stale = std::mem::take(&mut shelf.stale);
                shelf.seeking &= stale;
                style.icons.follow(&style.shelf.dresses, cx);
                for picker in &mut style.pickers {
                    picker.refresh(&style.shelf, cx);
                }
                prepare_faces(this, cx);
                controls(this).ask_for_the_desktop(cx);
                if stale {
                    controls(this).read_shelf(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl super::Controls {
    pub(super) fn ask_for_the_desktop(&mut self, cx: &mut Context<Settings>) {
        let Some(library) = self.shelf.library.clone() else {
            return;
        };
        let chosen = FontRole::ALL.map(|role| role.of(self.fonts));
        let asked = cx.background_executor().spawn(async move {
            let chosen = chosen.into_iter().filter(|name| !name.is_bundled());
            chosen.map(|name| (name, library.refusal(name))).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let answers = asked.await;
            let _ = this.update(cx, |this, cx| {
                let refused = &mut controls(this).shelf.refused;
                for (name, refusal) in answers {
                    match refusal {
                        Some(refusal) => refused.insert(name, refusal),
                        None => refused.remove(&name),
                    };
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn prepare_faces(this: &mut Settings, cx: &mut Context<Settings>) {
    let text = cx.text_system().clone();
    let shelf = shelf(this);
    let names: Vec<_> = FontRole::ALL
        .into_iter()
        .flat_map(|role| {
            shelf.fonts[Shelf::role(role)]
                .iter()
                .map(move |family| (role, family.name))
        })
        .filter(|(_, name)| !shelf.drawable.contains(name))
        .collect();
    if names.is_empty() {
        return;
    }
    let (tx, rx) = async_channel::unbounded();
    cx.background_executor()
        .spawn(async move {
            let known: HashSet<_> = text.all_font_names().into_iter().collect();
            let (there, new): (Vec<_>, Vec<_>) = names.into_iter().partition(|(_, name)| known.contains(name.as_str()));
            let _ = tx.send((Vec::new(), new)).await;
            for some in there.chunks(16) {
                for (_, name) in some {
                    text.resolve_font(&font(name.to_string()));
                }
                let ready = some.iter().map(|(_, name)| *name).collect();
                if tx.send((ready, Vec::new())).await.is_err() {
                    return;
                }
            }
        })
        .detach();
    cx.spawn(async move |this, cx| {
        while let Ok((ready, new)) = rx.recv().await {
            let updated = this.update(cx, |this, cx| {
                controls(this).shelf.drawable.extend(ready);
                for (role, name) in new.into_iter().take(LOOKED_FOR) {
                    FontBook::look_for(role, name, cx);
                }
                cx.notify();
            });
            if updated.is_err() {
                return;
            }
        }
    })
    .detach();
}

fn finish(this: &mut Settings, about: About, (end, text): (End, String), cx: &mut Context<Settings>) {
    let style = controls(this);
    style.shelf.notice = Some(Notice { about, end, text });
    style.read_shelf(cx);
    cx.notify();
}

fn ended(result: Result<String, ActionError>) -> (End, String) {
    match result {
        Ok(text) => (End::Done, text),
        Err(error) => (End::Failed, error.message),
    }
}

fn change(
    this: &mut Settings,
    about: About,
    work: impl FnOnce(&dyn Library) -> Result<String, ActionError> + Send + 'static,
    cx: &mut Context<Settings>,
) {
    let shelf = shelf(this);
    shelf.notice = None;
    let Some(library) = shelf.library.clone() else { return };
    let task = cx.background_executor().spawn(async move { work(library.as_ref()) });
    cx.spawn(async move |this, cx| {
        let result = task.await;
        let _ = this.update(cx, |this, cx| finish(this, about, ended(result), cx));
    })
    .detach();
    cx.notify();
}

pub(super) fn install(this: &mut Settings, pack: &'static Pack, cx: &mut Context<Settings>) {
    let shelf = shelf(this);
    let Some(library) = shelf.library.clone() else { return };
    if shelf.progress(pack).is_some() || shelf.has(pack) {
        return;
    }
    let (downloaded, cancelled) = (Arc::<AtomicU64>::default(), Arc::<AtomicBool>::default());
    shelf.notice = None;
    shelf.jobs.push(Job {
        pack,
        downloaded: downloaded.clone(),
        cancelled: cancelled.clone(),
    });
    if shelf.jobs.len() == 1 {
        watch_jobs(cx);
    }
    let stop = cancelled.clone();
    let (done, installed) = async_channel::bounded(1);
    let started = std::thread::Builder::new().name("pack-install".into()).spawn(move || {
        let progress = Progress {
            downloaded: &|bytes| downloaded.store(bytes, Ordering::Relaxed),
            cancelled: &|| cancelled.load(Ordering::Relaxed),
        };
        let _ = done.try_send(library.install(pack, &progress));
    });
    if let Err(error) = started {
        log::warn!("STUDIO event=install-failed {error}");
    }
    cx.spawn(async move |this, cx| {
        let result = installed.recv().await.unwrap_or_else(|_| {
            Err(ActionError::internal(format!(
                "Could not install {}. Try again.",
                pack.name
            )))
        });
        let _ = this.update(cx, |this, cx| {
            controls(this).shelf.jobs.retain(|job| job.pack != pack);
            let end = if result.is_err() && stop.load(Ordering::Relaxed) {
                (End::Stopped, format!("Stopped. {} was not installed.", pack.name))
            } else {
                ended(result.map(|()| format!("{} is installed.", pack.name)))
            };
            finish(this, About::of(pack), end, cx);
        });
    })
    .detach();
    cx.notify();
}

pub(super) fn cancel(this: &mut Settings, pack: &Pack, cx: &mut Context<Settings>) {
    if let Some(job) = shelf(this).jobs.iter().find(|job| job.pack == pack) {
        job.cancelled.store(true, Ordering::Relaxed);
    }
    cx.notify();
}

fn watch_jobs(cx: &mut Context<Settings>) {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            let more = this.update(cx, |this, cx| {
                cx.notify();
                !controls(this).shelf.jobs.is_empty()
            });
            if !more.unwrap_or(false) {
                return;
            }
        }
    })
    .detach();
}

pub(super) fn remove(this: &mut Settings, pack: &'static Pack, cx: &mut Context<Settings>) {
    change(
        this,
        About::of(pack),
        move |library| {
            let removed = library.remove(pack)?;
            Ok(format!(
                "{} {}",
                pack.name,
                if removed { "is removed." } else { "was gone already." }
            ))
        },
        cx,
    );
}

pub(super) fn remove_font(this: &mut Settings, name: FontName, cx: &mut Context<Settings>) {
    change(
        this,
        About::Fonts,
        move |library| {
            let Some(removed) = library.remove_added(name)? else {
                return Ok(format!("{} was gone already.", font_title(name.as_str())));
            };
            let names: Vec<_> = removed.names.iter().map(|name| font_title(name.as_str())).collect();
            let done = match names.len() {
                0 => format!("{} is still installed.", font_title(name.as_str())),
                1 => format!("{} is in the Trash.", names[0]),
                _ => format!("{} are in the Trash.", names.join(", ")),
            };
            Ok(match removed.kept.as_slice() {
                [] => done,
                [file] => format!("{done} {file} was changed since it was added, so it stays."),
                files => format!(
                    "{done} {} files were changed since they were added, so they stay.",
                    files.len()
                ),
            })
        },
        cx,
    );
}

pub(super) fn add_files(this: &mut Settings, files: Vec<PathBuf>, cx: &mut Context<Settings>) {
    if files.is_empty() {
        return;
    }
    change(
        this,
        About::Fonts,
        move |library| {
            let added = library.add_fonts(&files)?;
            let names = added
                .names
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            let verb = match (added.changed, added.names.len()) {
                (true, 1) => "is added.",
                (true, _) => "are added.",
                (false, 1) => "was there already.",
                (false, _) => "were there already.",
            };
            let refused = match added.refused.len() {
                0 => String::new(),
                1 => format!(" {} is not a font.", added.refused[0]),
                count => format!(" {count} other files are not fonts."),
            };
            let unread = match added.unread.len() {
                0 => String::new(),
                1 => format!(" {} could not be read.", added.unread[0]),
                count => format!(" {count} other files could not be read."),
            };
            Ok(format!("{names} {verb}{refused}{unread}"))
        },
        cx,
    );
}

pub(super) fn pick_files(cx: &mut Context<Settings>) {
    let picker = crowbar_ui::choose_files("Add fonts", cx);
    cx.spawn(async move |this, cx| {
        let picked = picker.await;
        let _ = this.update(cx, |this, cx| match picked {
            Ok(files) => add_files(this, files, cx),
            Err(message) => finish(this, About::Fonts, (End::Failed, message.into()), cx),
        });
    })
    .detach();
}
