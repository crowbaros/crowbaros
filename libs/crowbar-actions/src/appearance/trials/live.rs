// SPDX-License-Identifier: MIT

use super::{ConnectedTrial, TrialWatch, connect, invalid_reply, request, unavailable, valid};
use crate::{
    ActionError,
    appearance::{
        AppearancePaths, PersonalPicture,
        library::{Picture, WorkingTheme},
        pictures, revision,
        selection::{Background, stays},
    },
};
use crowbar_ipc::line::{read_bounded_line, write_json_line};
use crowbar_protocol::launcher::{EditPreview, EditReady, MAX_REPLY_BYTES, Reply, TrialCommand, TrialInfo};
use crowbar_theme::{ActiveTheme, Appearance, Theme, ThemeColors, accessibility::display_colors, wallpaper};
use std::{
    io::Write,
    net::Shutdown,
    os::unix::net::UnixStream,
    sync::{Arc, Mutex, PoisonError, Weak},
};

#[derive(Clone)]
struct ReviewedPicture(Picture);

impl PartialEq for ReviewedPicture {
    fn eq(&self, other: &Self) -> bool {
        self.0.preview().digest == other.0.preview().digest
    }
}

#[derive(Clone, PartialEq)]
enum PictureSource {
    Keep,
    Builtin,
    Personal(PersonalPicture),
    Listed(Box<Theme>, String, Option<[u8; 32]>),
    Working(ReviewedPicture),
}

impl PictureSource {
    fn satisfies(&self, request: &Self) -> bool {
        match (self, request) {
            (Self::Listed(theme, name, _), Self::Listed(next, background, None)) => theme == next && name == background,
            _ => self == request,
        }
    }
}

#[derive(Clone, PartialEq)]
enum Palette {
    Settings(Box<EditPreview<ActiveTheme>>),
    Design(Box<Design>),
}

#[derive(Clone, PartialEq)]
struct Design {
    id: Option<String>,
    tone: Appearance,
    colors: ThemeColors,
}

/// A visual change in Settings or Theme Studio. Preparing it never takes the appearance writer.
#[derive(Clone, PartialEq)]
pub struct LiveEdit {
    palette: Palette,
    picture: PictureSource,
}

impl LiveEdit {
    /// Unsaved preferences over the saved revision they start from. The wallpaper stays.
    pub fn settings(base_revision: u64, active: ActiveTheme, reduced_motion: bool) -> Self {
        Self {
            palette: Palette::Settings(Box::new(EditPreview {
                base_revision,
                active,
                reduced_motion: Some(reduced_motion),
                keep_wallpaper: true,
                wallpaper_bytes: 0,
            })),
            picture: PictureSource::Keep,
        }
    }

    pub fn personal(mut self, picture: &PersonalPicture) -> Self {
        self.picture = PictureSource::Personal(picture.clone());
        self
    }

    pub fn builtin(mut self) -> Self {
        self.picture = PictureSource::Builtin;
        self
    }

    pub fn catalog(mut self, theme: &Theme, background: &str, digest: Option<[u8; 32]>) -> Self {
        self.picture = PictureSource::Listed(Box::new(theme.clone()), background.into(), digest);
        self
    }

    /// A theme open in Theme Studio, with the wallpaper that applying it would show.
    pub fn design(theme: &WorkingTheme) -> Self {
        let picture = theme.selected().map_or(PictureSource::Builtin, |index| {
            PictureSource::Working(ReviewedPicture(theme.pictures()[index].clone()))
        });
        Self {
            palette: Palette::Design(Box::new(Design {
                id: theme.id().map(str::to_owned),
                tone: theme.appearance(),
                colors: theme.colors(),
            })),
            picture,
        }
    }

    fn prepare(self, paths: &AppearancePaths, cache: &mut Option<Cached>) -> Result<Prepared, ActionError> {
        let saved = paths
            .theme_store()
            .display_appearance()
            .map_err(revision::store_error)?;
        let mut picture = self.picture;
        let mut edit = match self.palette {
            Palette::Settings(edit) => *edit,
            Palette::Design(design) => {
                let chosen = picture != PictureSource::Builtin;
                if saved.wallpaper_pinned() || !chosen && stays(&saved, design.id.as_deref()) {
                    picture = PictureSource::Keep;
                }
                let display = display_colors(design.tone, &design.colors);
                let own = matches!(picture, PictureSource::Working(_));
                EditPreview {
                    base_revision: saved.revision(),
                    active: ActiveTheme {
                        theme_id: "theme-preview".into(),
                        theme_name: "Theme preview".into(),
                        appearance: design.tone,
                        colors: display.colors,
                        contrast: display.contrast,
                        background: own.then(|| "wallpaper".into()),
                        background_revision: None,
                        ..saved.active_without_path()
                    },
                    reduced_motion: None,
                    keep_wallpaper: false,
                    wallpaper_bytes: 0,
                }
            }
        };
        edit.keep_wallpaper = picture == PictureSource::Keep;
        edit.active.wallpaper.clear();
        if edit.keep_wallpaper {
            let shown = saved.wallpaper();
            edit.active.wallpaper.plain = shown.plain;
            edit.active.wallpaper.source.clone_from(&shown.source);
        }
        let pixels = match picture {
            PictureSource::Keep | PictureSource::Builtin => None,
            PictureSource::Personal(photo) => Some(photo.0),
            _ => {
                if cache.as_ref().is_none_or(|cached| !cached.source.satisfies(&picture)) {
                    *cache = Some(Cached::load(paths, picture)?);
                }
                cache.as_ref().map(|cached| cached.pixels.clone())
            }
        };
        if let Some(bytes) = &pixels {
            let (info, _) = wallpaper::decode(bytes).map_err(ActionError::invalid_input)?;
            edit.active.background_revision = Some(info.revision);
            edit.wallpaper_bytes = bytes.len() as u32;
        } else if !edit.keep_wallpaper {
            edit.active.background_revision = None;
        }
        Ok(Prepared { edit, pixels })
    }
}

struct Cached {
    source: PictureSource,
    pixels: Arc<Vec<u8>>,
}

impl Cached {
    fn load(paths: &AppearancePaths, mut source: PictureSource) -> Result<Self, ActionError> {
        let pixels = match &mut source {
            PictureSource::Listed(theme, name, digest) => {
                let store = paths.theme_store();
                if store.get_theme(&theme.id).as_ref() != Some(theme) {
                    return Err(ActionError::conflict("This theme changed. Review it again."));
                }
                let background = Background::stage(&store, theme, name)?;
                if digest.is_some_and(|digest| background.digest != digest) {
                    return Err(ActionError::conflict("This picture changed. Choose it again."));
                }
                *digest = Some(background.digest);
                background.pixels
            }
            PictureSource::Working(ReviewedPicture(picture)) => pictures::bundled_pixels(picture.verified_bytes()?)?,
            _ => return Err(invalid_reply()),
        };
        Ok(Self {
            source,
            pixels: Arc::new(pixels),
        })
    }
}

struct Prepared {
    edit: EditPreview<ActiveTheme>,
    pixels: Option<Arc<Vec<u8>>>,
}

impl Prepared {
    fn publish(self, mut socket: UnixStream) -> Result<ConnectedTrial, ActionError> {
        let ready: EditReady = request(&mut socket, TrialCommand::PreviewEdit {})?;
        write_json_line(&mut socket, &self.edit).map_err(|_| invalid_reply())?;
        if let Some(bytes) = self.pixels
            && self.edit.active.background_revision != ready.wallpaper_revision
        {
            socket.write_all(&bytes).map_err(|_| invalid_reply())?;
        }
        let reply = read_bounded_line(&socket, MAX_REPLY_BYTES).map_err(|_| invalid_reply())?;
        let Reply::Accepted(info) = serde_json::from_str::<Reply<TrialInfo>>(&reply).map_err(|_| invalid_reply())?
        else {
            return Err(invalid_reply());
        };
        if !valid(&info)
            || info.base_revision != self.edit.base_revision
            || info.theme_id != self.edit.active.theme_id
            || info.background != self.edit.active.background
            || info.keeps_photo != self.edit.keep_wallpaper
        {
            return Err(invalid_reply());
        }
        Ok(ConnectedTrial { info, owner: socket })
    }
}

#[derive(Default)]
struct State {
    generation: u64,
    running: bool,
    pending: Option<LiveEdit>,
    sending: Option<UnixStream>,
    shown: Option<TrialWatch>,
    cache: Option<Cached>,
}

impl State {
    fn confirms_picture(&self, previous: &LiveEdit, next: &LiveEdit) -> bool {
        !self.running
            && previous.palette == next.palette
            && next.picture.satisfies(&previous.picture)
            && (self.shown.is_none() || self.cache.as_ref().is_some_and(|cache| cache.source == next.picture))
    }

    fn replace(&mut self, edit: Option<LiveEdit>) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(socket) = self.sending.take() {
            let _ = socket.shutdown(Shutdown::Both);
        }
        self.pending = edit;
        if self.pending.is_none() {
            self.shown = None;
            self.cache = None;
        }
    }
}

struct Worker {
    state: Mutex<State>,
    changed: Box<dyn Fn() + Send + Sync>,
}

impl Worker {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn run(self: Arc<Self>, paths: AppearancePaths) {
        loop {
            let (generation, edit, mut cache) = {
                let mut state = self.lock();
                let Some(edit) = state.pending.take() else {
                    state.running = false;
                    return;
                };
                (state.generation, edit, state.cache.take())
            };
            let result = self.send(&paths, generation, edit, &mut cache);
            let mut state = self.lock();
            state.sending = None;
            if state.generation != generation {
                if state.pending.is_some() {
                    state.cache = cache;
                }
                continue;
            }
            state.cache = cache;
            let weak = Arc::downgrade(&self);
            state.shown = result
                .ok()
                .and_then(|trial| trial.watch_end(move || Self::ended(weak, generation)).ok());
            state.running = false;
            drop(state);
            (self.changed)();
            return;
        }
    }

    fn send(
        &self,
        paths: &AppearancePaths,
        generation: u64,
        edit: LiveEdit,
        cache: &mut Option<Cached>,
    ) -> Result<ConnectedTrial, ActionError> {
        let prepared = edit.prepare(paths, cache)?;
        let socket = connect(paths)?.ok_or_else(unavailable)?;
        {
            let mut state = self.lock();
            if state.generation != generation {
                return Err(unavailable());
            }
            state.sending = Some(socket.try_clone().map_err(|_| unavailable())?);
        }
        prepared.publish(socket)
    }

    fn ended(weak: Weak<Self>, generation: u64) {
        if let Some(worker) = weak.upgrade() {
            let mut state = worker.lock();
            if state.generation == generation {
                state.shown = None;
                state.cache = None;
                drop(state);
                (worker.changed)();
            }
        }
    }
}

/// Coalesce rapid edits on one worker and close a connected preview when the editor releases it.
pub struct LivePreview {
    worker: Arc<Worker>,
    requested: Option<LiveEdit>,
}

impl LivePreview {
    pub fn new(changed: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            worker: Arc::new(Worker {
                state: Mutex::default(),
                changed: Box::new(changed),
            }),
            requested: None,
        }
    }

    pub fn showing(&self) -> bool {
        self.worker.lock().shown.is_some()
    }

    /// Whether a preview is asked for. Without a launcher there is nobody to ask.
    pub fn asked(&self) -> bool {
        self.requested.is_some()
    }

    /// Whether the desktop shows what was asked for last, or none while nothing is asked for or the
    /// answer is still on its way.
    pub fn answer(&self) -> Option<bool> {
        let state = self.worker.lock();
        (self.asked() && !state.running).then(|| state.shown.is_some())
    }

    pub fn update(&mut self, paths: &AppearancePaths, next: Option<LiveEdit>) {
        let next = next.filter(|_| paths.launcher_socket.is_some());
        if self.requested == next {
            return;
        }
        let mut state = self.worker.lock();
        let confirmed = self
            .requested
            .as_ref()
            .zip(next.as_ref())
            .is_some_and(|(previous, next)| state.confirms_picture(previous, next));
        self.requested.clone_from(&next);
        if confirmed {
            return;
        }
        state.replace(next);
        if state.pending.is_some() && !state.running {
            let paths = paths.clone();
            let worker = self.worker.clone();
            state.running = std::thread::Builder::new()
                .name("desktop-edit".into())
                .spawn(move || worker.run(paths))
                .is_ok();
            if !state.running {
                state.shown = None;
            }
        }
    }

    pub fn cancel(&mut self) {
        self.requested = None;
        self.worker.lock().replace(None);
    }
}

impl Drop for LivePreview {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_theme_on_the_desktop_shows_the_wallpaper_that_applying_it_would() {
        use crate::appearance::{
            AppearanceChange, WallpaperChange, apply,
            library::{open_theme, save_and_apply},
            tests::{ONE_BLUE_PIXEL_PNG, ONE_ORANGE_PIXEL_PNG},
        };
        for (shown, keep) in [("@gradient", false), ("@solid", true), ("cove/cove.png", false)] {
            for (id, choose) in [("sky", false), ("sky", true), ("cove", false), ("reef", false)] {
                let dir = tempfile::tempdir().unwrap();
                let paths = AppearancePaths::in_dir(dir.path().join("config"), dir.path().join("system"));
                let active = ActiveTheme::fallback();
                for (name, bytes) in [
                    ("Sky", &ONE_BLUE_PIXEL_PNG[..]),
                    ("Cove", &ONE_ORANGE_PIXEL_PNG[..]),
                    ("Reef", &[&ONE_BLUE_PIXEL_PNG[..], b"reef"].concat()),
                ] {
                    let picture = dir.path().join(format!("{}.png", name.to_lowercase()));
                    std::fs::write(&picture, bytes).unwrap();
                    let store = paths.theme_store();
                    store
                        .save_custom_theme(name, active.colors.clone(), active.appearance, &[picture])
                        .unwrap();
                }
                let change = AppearanceChange {
                    theme: Some("reef".into()),
                    wallpaper: Some(WallpaperChange::from(shown.to_owned())),
                    setup: wallpaper::SetupEdits {
                        keep: Some(keep),
                        ..Default::default()
                    },
                    ..Default::default()
                };
                apply(&paths, &change).unwrap();
                let mut theme = open_theme(&paths, id).unwrap();
                if choose {
                    theme.select(0).unwrap();
                }
                let Prepared { edit: tried, pixels } = LiveEdit::design(&theme).prepare(&paths, &mut None).unwrap();
                let store = paths.theme_store();
                let kept = store.display_appearance().unwrap().wallpaper_bytes(&store).unwrap();
                let (_, applied) = save_and_apply(&paths, &theme, None).unwrap();
                let shown_after = applied.unwrap().revision.choice().clone();
                let applied = shown_after.active_without_path();
                let case = format!("{id} over {shown}, chosen {choose}");
                assert_eq!(tried.active.ground(), applied.ground(), "{case}");
                let drawn = |bytes: Option<Vec<u8>>| bytes.map(|bytes| wallpaper::decode(&bytes).unwrap().1.to_vec());
                let tried_pixels = if tried.keep_wallpaper {
                    kept
                } else {
                    pixels.map(|pixels| pixels.to_vec())
                };
                assert_eq!(
                    drawn(tried_pixels),
                    drawn(shown_after.wallpaper_bytes(&store).unwrap()),
                    "{case}"
                );
                assert_eq!(
                    tried.keep_wallpaper,
                    keep || !choose && (applied.wallpaper.plain.is_some() || id == "reef"),
                    "{case}"
                );
            }
        }
    }

    #[test]
    fn a_thumbnail_confirmation_cannot_extend_or_restart_a_desktop_preview() {
        use crate::appearance::{preview_background, preview_fixture, tests::ONE_BLUE_PIXEL_PNG};
        use std::{os::unix::net::UnixListener, sync::mpsc, time::Duration};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        let paths =
            AppearancePaths::in_dir(dir.path().join("config"), dir.path().join("system")).with_launcher_socket(path);
        let store = paths.theme_store();
        let picture = dir.path().join("sky.png");
        std::fs::write(&picture, ONE_BLUE_PIXEL_PNG).unwrap();
        let active = ActiveTheme::fallback();
        store
            .save_custom_theme("Sky", active.colors.clone(), active.appearance, &[picture])
            .unwrap();
        let theme = store.get_theme("sky").unwrap();
        let digest = preview_background(&paths, &theme, "sky.png").unwrap().digest;
        for (ended, review) in [(false, digest), (true, digest), (false, [0; 32])] {
            let (tx, rx) = mpsc::channel();
            let mut preview = LivePreview::new(move || {
                let _ = tx.send(());
            });
            let edit = LiveEdit::settings(0, active.clone(), false);
            let next = preview_fixture::receive(&listener);
            preview.update(&paths, Some(edit.clone().catalog(&theme, "sky.png", None)));
            rx.recv_timeout(Duration::from_secs(30)).unwrap();
            let shown = next.join().unwrap();
            let generation = preview.worker.lock().generation;
            if ended {
                drop(shown);
                rx.recv_timeout(Duration::from_secs(30)).unwrap();
            }
            preview.update(&paths, Some(edit.catalog(&theme, "sky.png", Some(review))));
            if review == digest {
                assert_eq!(preview.worker.lock().generation, generation);
                assert_eq!(preview.showing(), !ended);
            } else {
                rx.recv_timeout(Duration::from_secs(30)).unwrap();
                assert!(!preview.showing());
            }
        }
    }
}
