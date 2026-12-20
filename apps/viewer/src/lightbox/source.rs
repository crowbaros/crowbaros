// SPDX-License-Identifier: MIT
use super::*;
use std::{ffi::OsString, sync::atomic::AtomicBool};

pub(super) use crowbar_actions::viewer::MAX_VARIANTS as LIMIT;
const PIXEL_BUDGET: u64 = 2 * image_document::MAX_PIXELS;

pub(crate) struct Launch {
    pub(super) inputs: Vec<Input>,
    pub(super) mode: Mode,
    pub(super) destination: Option<QuoteDestination>,
}

pub(super) enum Input {
    File(PathBuf, Option<Position>),
    Ready(Item),
    Frame(PathBuf, media_view::Frame, u64),
}

#[derive(Clone, Copy)]
pub(super) enum Position {
    Page(u32),
    Frame(u64),
}

impl Launch {
    pub(crate) fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Self, String> {
        let mut inputs = Vec::new();
        let mut mode = None;
        let mut destination = None;
        let mut literal = false;
        while let Some(arg) = args.next() {
            let mut value = || {
                args.next()
                    .and_then(|v| v.into_string().ok())
                    .filter(|value| !value.starts_with("--"))
                    .ok_or("Missing option value.")
            };
            match arg.to_str().filter(|_| !literal) {
                Some("--") => literal = true,
                Some("--mode") if mode.is_none() => {
                    mode = Some(match value()?.as_str() {
                        "side-by-side" => Mode::Side,
                        "swipe" => Mode::Swipe,
                        "onion" => Mode::Onion,
                        "grid" => Mode::Grid,
                        _ => return Err("Choose side-by-side, swipe, onion or grid.".into()),
                    });
                }
                Some("--thread") if destination.is_none() => {
                    let hint = QuoteDestination { thread: value()? };
                    hint.validate()?;
                    destination = Some(hint);
                }
                Some(key @ ("--page" | "--at-ms")) => {
                    let Some(Input::File(_, position @ None)) = inputs.last_mut() else {
                        return Err("Specify one page or time after its file.".into());
                    };
                    *position = Some(if key == "--page" {
                        Position::Page(
                            value()?
                                .parse()
                                .ok()
                                .filter(|&n| n > 0)
                                .ok_or("Use a positive page number.")?,
                        )
                    } else {
                        Position::Frame(value()?.parse().map_err(|_| "Use whole milliseconds.")?)
                    });
                }
                Some(flag) if flag.starts_with('-') => return Err("Unknown or repeated comparison option.".into()),
                _ => {
                    if inputs.len() == LIMIT {
                        return Err(format!("Compare at most {LIMIT} items."));
                    }
                    inputs.push(Input::File(view_model::parse_open_path(&arg)?, None));
                }
            }
        }
        if inputs.len() < 2 {
            return Err("Choose at least two files to compare.".into());
        }
        Ok(Self {
            mode: mode.unwrap_or(if inputs.len() > 2 { Mode::Grid } else { Mode::Side }),
            inputs,
            destination,
        })
    }

    pub(super) fn load(self) -> Result<Lightbox, String> {
        if !(2..=LIMIT).contains(&self.inputs.len()) {
            return Err(format!("Choose 2 to {LIMIT} items."));
        }
        let mut remaining = PIXEL_BUDGET;
        let mut items = Vec::new();
        for (index, input) in self.inputs.into_iter().enumerate() {
            let item = input.load().map_err(|error| format!("Item {} · {error}", index + 1))?;
            remaining = remaining
                .checked_sub(u64::from(item.raster.width) * u64::from(item.raster.height))
                .ok_or("These pictures exceed 80 megapixels together. Choose fewer or smaller files.")?;
            items.push(item);
        }
        Ok(Lightbox::new(items, self.mode, self.destination))
    }
}

impl Input {
    pub(super) fn current(view: &mut Viewer) -> Result<Self, String> {
        if let Some(Document::Media(media)) = &view.document {
            let path = view.path.clone().ok_or("Open a file first.")?;
            let frame = media.frame().ok_or("Wait for a video frame.")?;
            media.freeze()?;
            return Ok(Self::Frame(path, frame, media.position()));
        }
        let raster = view.visible_raster().ok_or("Wait for the page to load.")?.clone();
        if let Some(playback) = &mut view.playback {
            playback.freeze();
        }
        Item::snapshot(view, raster)
            .map(Self::Ready)
            .ok_or_else(|| "Open a file first.".into())
    }

    pub(super) fn load(self) -> Result<Item, String> {
        match self {
            Self::Ready(item) => Ok(item),
            Self::Frame(path, frame, time) => Item::frame(path, frame.pixels()?, time),
            Self::File(path, position) => {
                let path = std::path::absolute(path).map_err(|e| e.to_string())?;
                if is_pdf(&path) {
                    let page = match position {
                        Some(Position::Page(n)) => n,
                        None => 1,
                        _ => return Err("Choose a page for a PDF.".into()),
                    };
                    let rendered = PdfDocument::open(&path)?.render_page(page as usize - 1, 1600)?;
                    let raster =
                        Raster::new(rendered.width, rendered.height, rendered.rgba).ok_or("Invalid page raster.")?;
                    Ok(Item::new(path, raster, Some(Position::Page(page))))
                } else if media::is_media(&path) {
                    let time = match position {
                        Some(Position::Frame(n)) => n,
                        None => 0,
                        _ => return Err("Choose a time for a video.".into()),
                    };
                    let cancelled = AtomicBool::new(false);
                    let source = media_worker::Source::open(&path, &cancelled)?;
                    if media_worker::milliseconds(time as f64 / 1000.) != Some(time)
                        || source.info.duration().is_some_and(|d| time > d)
                    {
                        return Err("Choose a time within the video.".into());
                    }
                    let png = source.frame(time as f64 / 1000., &cancelled)?;
                    Item::frame(path, media_worker::decode(&png)?, time)
                } else {
                    if position.is_some() {
                        return Err("Only PDFs and video take a page or time.".into());
                    }
                    let image = image_document::load_image(&path)?;
                    let raster = Raster::new(image.width, image.height, image.rgba).ok_or("Invalid image raster.")?;
                    Ok(Item::new(path, raster, None))
                }
            }
        }
    }
}

#[derive(Clone)]
pub(crate) struct Item {
    pub(crate) path: PathBuf,
    pub(crate) raster: Raster,
    pub(super) position: Option<Position>,
    pub(super) revision: Option<&'static str>,
    pub(super) rejected: bool,
}

impl Item {
    pub(crate) fn snapshot(view: &Viewer, raster: Raster) -> Option<Self> {
        let position = matches!(view.document, Some(Document::Pdf(_))).then_some(Position::Page(view.page as u32 + 1));
        Some(Self::new(view.path.clone()?, raster, position))
    }

    fn new(path: PathBuf, raster: Raster, position: Option<Position>) -> Self {
        Self {
            path,
            raster,
            position,
            revision: None,
            rejected: false,
        }
    }

    fn frame(path: PathBuf, pixels: image::RgbaImage, time: u64) -> Result<Self, String> {
        let raster = Raster::new(pixels.width(), pixels.height(), pixels.into_raw()).ok_or("Invalid frame.")?;
        Ok(Self::new(path, raster, Some(Position::Frame(time))))
    }

    pub(super) fn label(&self) -> String {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let prefix = self.revision.map_or_else(String::new, |label| format!("{label} · "));
        match self.position {
            Some(Position::Page(n)) => format!("{prefix}Page {n} · {name}"),
            Some(Position::Frame(ms)) => format!("{prefix}{ms} ms · {name}"),
            None => format!("{prefix}{name}"),
        }
    }

    pub(super) fn request(&self, hint: Option<QuoteDestination>, decision: String) -> Result<QuoteRequest, String> {
        let mut request = quote::document("com.crowbaros.Viewer", Some(&self.path), None, None)?;
        let QuoteRequest::Submit {
            metadata,
            destination,
            text,
            ..
        } = &mut request;
        match self.position {
            Some(Position::Page(n)) => metadata.page = Some(n),
            Some(Position::Frame(ms)) => metadata.timestamp_ms = Some(ms),
            None => {}
        }
        *destination = hint;
        *text = Some(format!("{decision} · {}\n{}", self.label(), self.path.display()));
        Ok(request)
    }
}
