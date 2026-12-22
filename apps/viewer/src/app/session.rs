// SPDX-License-Identifier: MIT

use super::*;
use browser::Collection;
use crowbar_fs::FileTarget;
use std::sync::atomic::AtomicBool;

pub(super) struct InitialPage {
    pub(super) size: (f32, f32),
    pub(super) width: u32,
    pub(super) layout: Option<Arc<pdf_layout::PageTextLayout>>,
}

pub(super) struct Loaded {
    pub(super) pdf: Option<InitialPage>,
    pub(super) playback: Option<animation::Playback>,
    pub(super) document: Document,
    pub(super) raster: Raster,
    pub(super) text: String,
    pub(super) page: usize,
    pub(super) watch: Option<watch::Subscription>,
    pub(super) target: Option<FileTarget>,
}

impl Loaded {
    fn read(
        path: &Path,
        page: usize,
        turns: u8,
        (width, scale_factor): (f32, f32),
        motion: fn() -> bool,
        reload: bool,
        cancelled: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        let watch = watch::Subscription::new(path).ok();
        let target = FileTarget::inspect(path).ok();
        let (document, raster, page, text, pdf, playback) = if is_pdf(path) {
            let doc = PdfDocument::open_until(path, cancelled)?;
            let page = if reload { page.min(doc.page_count() - 1) } else { page };
            let rendered = doc.render_page_viewport(page, width, scale_factor)?;
            let initial = InitialPage {
                size: doc.page_size(page)?,
                width: pdf_document::base_render_width(width, scale_factor),
                layout: doc.page_text_layout(page).ok().map(Arc::new),
            };
            let text = initial.layout.as_ref().map_or_else(
                || readable_pdf_text(doc.unpositioned_text(page)),
                |layout| layout.plain_text.clone(),
            );
            (
                Document::Pdf(Arc::new(doc.into_session())),
                Raster::new(rendered.width, rendered.height, rendered.rgba),
                page,
                text,
                Some(initial),
                None,
            )
        } else {
            let before = fingerprint::Fingerprint::read(path);
            let loaded = Arc::new(image_document::load_image_until(path, cancelled)?);
            let opened = before.filter(|before| fingerprint::Fingerprint::read(path) == Some(*before));
            let playback = loaded
                .animation
                .as_ref()
                .map(|a| animation::Playback::start(a.summary, motion()));
            let raster = Raster::photo(&loaded, 0, turns);
            (
                Document::Image(loaded, opened),
                raster,
                0,
                String::new(),
                None,
                playback,
            )
        };
        if let Some(target) = &target {
            target.verify().map_err(|_| "The file changed while opening.")?;
        }
        Ok(Self {
            pdf,
            playback,
            document,
            raster: raster.ok_or("Invalid raster dimensions.")?,
            page,
            text,
            watch,
            target,
        })
    }
}

pub(super) enum Request {
    Open(Vec<PathBuf>, Location),
    Select(Collection, String),
    Reload(Collection, usize, u8),
}

pub(super) enum Outcome {
    Folder(Collection),
    Media(Collection, PathBuf, String, Option<watch::Subscription>),
    Document(Collection, Result<Box<Loaded>, String>, String),
}

impl Request {
    #[cfg(test)]
    pub(super) fn run(self, width: f32, scale_factor: f32, motion: fn() -> bool) -> Result<Outcome, String> {
        self.run_until(width, scale_factor, motion, Arc::default())
    }

    pub(super) fn run_until(
        self,
        width: f32,
        scale_factor: f32,
        motion: fn() -> bool,
        cancelled: Arc<AtomicBool>,
    ) -> Result<Outcome, String> {
        let reload = matches!(self, Self::Reload(..));
        let (collection, page, turns, status) = match self {
            Request::Open(paths, location) => {
                let collection = Collection::open(paths)?;
                let first = collection.current.map(|index| &collection.paths[index]);
                let page = match location {
                    Location::Start => 0,
                    Location::Page(index) if first.is_some_and(|path| is_pdf(path)) => index,
                    Location::Time(_) if first.is_some_and(|path| media::is_media(path)) => 0,
                    Location::Trim if first.is_some_and(|path| file_kind::kind(path) == file_kind::Kind::Video) => 0,
                    Location::Trim => return Err("Choose a video to trim.".into()),
                    Location::Page(_) => return Err("Choose a PDF for a page citation.".into()),
                    Location::Time(_) => return Err("Choose a video or audio file for a time citation.".into()),
                };
                (collection, page, 0, String::new())
            }
            Request::Select(items, status) => (items, 0, 0, status),
            Request::Reload(items, page, turns) => (items, page, turns, String::new()),
        };
        let Some(index) = collection.current else {
            return Ok(Outcome::Folder(collection));
        };
        let path = &collection.paths[index];
        if media::is_media(path) {
            let path = path.clone();
            let watch = watch::Subscription::new(&path).ok();
            return Ok(Outcome::Media(collection, path, status, watch));
        }
        let document = Loaded::read(path, page, turns, (width, scale_factor), motion, reload, cancelled).map(Box::new);
        Ok(Outcome::Document(collection, document, status))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[gpui::test]
    fn replacing_or_closing_the_view_cancels_pending_frames(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("animation.webp");
        std::fs::write(&path, include_bytes!("../testdata/two-frames.webp")).unwrap();
        cx.update(init);
        let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path.clone()), w, cx));
        win.run_until_parked();
        viewer.update(win, |s, cx| {
            s.step_frame(true, cx);
            let token = s.frame_job.as_ref().unwrap().work.token();
            assert!(!token.load(Ordering::Acquire));
            s.clear_document();
            assert!(token.load(Ordering::Acquire));
            s.open_paths(vec![path], cx);
        });
        win.run_until_parked();
        let token = viewer.update(win, |s, cx| {
            assert_eq!(s.playback.unwrap().displayed(), 0);
            s.step_frame(true, cx);
            s.frame_job.as_ref().unwrap().work.token()
        });
        drop(viewer);
        win.update(|w, _| w.remove_window());
        cx.run_until_parked();
        assert!(token.load(Ordering::Acquire));
    }

    #[gpui::test]
    fn a_damaged_later_frame_pauses_on_the_last_good_pixels(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("damaged.webp");
        let mut bytes = include_bytes!("../testdata/two-frames.webp").to_vec();
        let second = bytes.windows(4).rposition(|chunk| chunk == b"VP8L").unwrap();
        bytes[second + 8] = 0;
        std::fs::write(&path, bytes).unwrap();
        cx.update(init);
        let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path), w, cx));
        win.run_until_parked();
        let first = viewer.read_with(win, |s, _| s.visible_raster().unwrap().image.clone());
        win.simulate_keystrokes(".");
        win.run_until_parked();
        viewer.read_with(win, |s, _| {
            let playback = s.playback.unwrap();
            assert!(!playback.playing());
            assert_eq!((playback.frame(), playback.displayed()), (0, 0));
            assert!(Arc::ptr_eq(&first, &s.visible_raster().unwrap().image));
            assert!(s.displayed_photo().unwrap().0.rgba[0] > 200);
            assert!(s.status.contains("Cannot decode this animation"), "{}", s.status);
        });
    }
}
