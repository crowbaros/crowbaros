// SPDX-License-Identifier: MIT

use super::*;
use browser::Collection;
use crowbar_fs::FileTarget;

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
        width: f32,
        scale_factor: f32,
        motion: fn() -> bool,
        reload: bool,
    ) -> Result<Self, String> {
        let watch = watch::Subscription::new(path).ok();
        let target = FileTarget::inspect(path).ok();
        let (document, raster, page, text, pdf, playback) = if is_pdf(path) {
            let doc = Arc::new(PdfDocument::open(path)?);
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
                Document::Pdf(doc),
                Raster::new(rendered.width, rendered.height, rendered.rgba),
                page,
                text,
                Some(initial),
                None,
            )
        } else {
            let before = handoff::Fingerprint::read(path);
            let loaded = Arc::new(image_document::load_image(path)?);
            let opened = before.filter(|before| handoff::Fingerprint::read(path) == Some(*before));
            let playback = loaded
                .animation
                .as_ref()
                .map(|a| animation::Playback::new(a.frames.len(), motion(), a.repeats));
            let data = rotated_pixels(&loaded, 0, turns).ok_or("Invalid image dimensions.")?;
            (
                Document::Image(loaded, opened),
                Raster::new(data.width(), data.height(), data.into_raw()),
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
    pub(super) fn run(self, width: f32, scale_factor: f32, motion: fn() -> bool) -> Result<Outcome, String> {
        let reload = matches!(self, Self::Reload(..));
        let (collection, page, turns, status) = match self {
            Request::Open(paths, location) => {
                let collection = Collection::open(paths)?;
                let first = collection.current.map(|index| &collection.paths[index]);
                let page = match location {
                    Location::Start => 0,
                    Location::Page(index) if first.is_some_and(|path| is_pdf(path)) => index,
                    Location::Time(_) if first.is_some_and(|path| media::is_media(path)) => 0,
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
        let document = Loaded::read(path, page, turns, width, scale_factor, motion, reload).map(Box::new);
        Ok(Outcome::Document(collection, document, status))
    }
}
