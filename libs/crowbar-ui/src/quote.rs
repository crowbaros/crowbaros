use base64::Engine as _;
use crowbar_protocol::quote::{self, MAX_PATH_CHARS, MAX_TEXT_BYTES, QuoteSubmitError};
pub use crowbar_protocol::quote::{QuoteDestination, QuoteImage, QuoteMetadata, QuoteOffer, QuoteRegion, QuoteRequest};
use gpui::Context;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

fn full_path(path: &Path) -> Result<&str, String> {
    path.to_str()
        .filter(|s| path.is_absolute() && s.chars().count() <= MAX_PATH_CHARS && !s.chars().any(char::is_control))
        .ok_or_else(|| "Choose a file or folder with a displayable full path.".into())
}

fn request(text: String, metadata: QuoteMetadata) -> Result<QuoteRequest, String> {
    let request = QuoteRequest::Submit {
        destination: None,
        text: Some(text),
        images: Vec::new(),
        metadata,
    };
    quote::validate_request(&request)?;
    Ok(request)
}

pub fn paths<'a>(app: &str, paths: impl IntoIterator<Item = &'a Path>) -> Result<QuoteRequest, String> {
    let mut text = String::new();
    for path in paths {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(full_path(path)?);
        if text.len() > MAX_TEXT_BYTES {
            return Err("Select fewer files or folders to quote.".into());
        }
    }
    if text.is_empty() {
        return Err("Choose a file or folder to quote.".into());
    }
    let file_path = (!text.contains('\n')).then(|| text.clone());
    request(
        text,
        QuoteMetadata {
            app: Some(app.into()),
            file_path,
            ..Default::default()
        },
    )
}

#[cfg(feature = "gpui-component")]
pub fn document(
    app: &str,
    path: Option<&Path>,
    selection: Option<(&gpui_component::Rope, std::ops::Range<usize>)>,
    page: Option<u32>,
) -> Result<QuoteRequest, String> {
    use gpui_component::RopeExt;

    let mut metadata = QuoteMetadata {
        app: Some(app.into()),
        file_path: path.map(full_path).transpose()?.map(str::to_owned),
        page,
        ..Default::default()
    };
    if let Some((buffer, range)) = &selection
        && (range.start > range.end
            || range.end > buffer.len()
            || !buffer.is_char_boundary(range.start)
            || !buffer.is_char_boundary(range.end))
    {
        return Err("Select the text again before quoting it.".into());
    }
    let text = if let Some((buffer, range)) = selection.filter(|(_, range)| !range.is_empty()) {
        if range.len() > MAX_TEXT_BYTES {
            return Err(format!("Select up to {} KiB of text to quote.", MAX_TEXT_BYTES / 1024));
        }
        let text = buffer.slice(range.clone()).to_string();
        if page.is_none() && path.is_some() {
            let start = buffer.offset_to_position(range.start).line + 1;
            let lines = text.lines().count().max(1);
            metadata.line_start = Some(start);
            metadata.line_end = Some(start + u32::try_from(lines - 1).unwrap_or_default());
        }
        text
    } else {
        metadata
            .file_path
            .clone()
            .ok_or("Select text or save the file before quoting it.")?
    };
    request(text, metadata)
}

/// Encode a flattened selection for the shell without sending its original file or metadata.
pub fn png(pixels: &image::RgbaImage, label: &str) -> Result<QuoteImage, String> {
    use image::ImageEncoder as _;
    if pixels.width() == 0 || pixels.height() == 0 {
        return Err("Select a nonempty image.".into());
    }
    let longest = pixels.width().max(pixels.height());
    for edge in std::iter::once(longest.min(1920)).chain([1280, 960, 640].into_iter().filter(|&edge| edge < longest)) {
        let scaled;
        let image = if longest > edge {
            let fit = |n: u32| ((u64::from(n) * u64::from(edge) / u64::from(longest)) as u32).max(1);
            scaled = image::imageops::thumbnail(pixels, fit(pixels.width()), fit(pixels.height()));
            &scaled
        } else {
            pixels
        };
        let mut bytes = Vec::new();
        image::codecs::png::PngEncoder::new(&mut bytes)
            .write_image(
                image.as_raw(),
                image.width(),
                image.height(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|_| "Could not encode the selected image.")?;
        if bytes.len() <= quote::MAX_IMAGE_BYTES {
            return Ok(QuoteImage {
                mime_type: "image/png".into(),
                data_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
                label: Some(label.into()),
            });
        }
    }
    Err("Select a smaller image to quote.".into())
}

fn message(error: QuoteSubmitError) -> String {
    match error {
        QuoteSubmitError::Transport(_) => "Could not reach the Agent drawer. Try again.".into(),
        QuoteSubmitError::Validation(message) | QuoteSubmitError::Rejected { message, .. } => message,
    }
}

/// Show a path or selection first and encode the frozen visible pixels only on request.
pub fn offer<V: 'static>(
    request: QuoteRequest,
    kind: QuoteOffer,
    snapshot: impl FnOnce() -> Result<QuoteImage, String> + Send + 'static,
    cx: &mut Context<V>,
    failed: fn(&mut V, String),
) {
    let offer = send_offer(move || quote::offer_to(&quote::socket_path(), request, kind, snapshot).map_err(message));
    show_error(offer, cx, failed);
}

pub fn open<V: 'static>(quote: Result<QuoteRequest, String>, cx: &mut Context<V>, failed: fn(&mut V, String)) {
    let task = cx.background_executor().spawn(async move {
        quote::submit_to(&quote::socket_path(), &quote?, quote::DEFAULT_TIMEOUT).map_err(message)
    });
    show_error(task, cx, failed);
}

static ACTIVE_OFFERS: AtomicUsize = AtomicUsize::new(0);

struct OfferSlot;

impl OfferSlot {
    fn reserve() -> Result<Self, String> {
        ACTIVE_OFFERS
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| (n < 4).then_some(n + 1))
            .map(|_| Self)
            .map_err(|_| "Finish an open quote before asking again.".to_owned())
    }
}

impl Drop for OfferSlot {
    fn drop(&mut self) {
        ACTIVE_OFFERS.fetch_sub(1, Ordering::Relaxed);
    }
}

async fn send_offer(work: impl FnOnce() -> Result<(), String> + Send + 'static) -> Result<(), String> {
    let slot = OfferSlot::reserve()?;
    let (tx, rx) = async_channel::bounded(1);
    std::thread::Builder::new()
        .name("quote-intake".into())
        .spawn(move || {
            let result = work();
            drop(slot);
            let _ = tx.try_send(result);
        })
        .map_err(|_| "Could not start the quote. Try again.")?;
    rx.recv().await.map_err(|_| "The quote was interrupted.")?
}

fn show_error<V: 'static>(
    task: impl Future<Output = Result<(), String>> + 'static,
    cx: &mut Context<V>,
    failed: fn(&mut V, String),
) {
    cx.spawn(async move |this, cx| {
        if let Err(error) = task.await {
            let _ = this.update(cx, |view, cx| {
                failed(view, error);
                cx.notify();
            });
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_work_is_bounded_and_dropping_a_slot_releases_it() {
        let slots = (0..4).map(|_| OfferSlot::reserve().unwrap()).collect::<Vec<_>>();
        assert!(OfferSlot::reserve().is_err());
        drop(slots);
        assert!(OfferSlot::reserve().is_ok());
    }

    #[test]
    fn quote_png_limits_long_edges_without_discarding_a_one_pixel_dimension() {
        for (w, h, expected) in [(3400, 1, (1920, 1)), (1, 3400, (1, 1920)), (4, 7, (4, 7))] {
            let color = image::Rgba([240, 120, 40, 255]);
            let pixels = image::RgbaImage::from_pixel(w, h, color);
            let encoded = png(&pixels, "Selection").unwrap();
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(encoded.data_base64)
                .unwrap();
            let decoded = image::load_from_memory(&bytes).unwrap().to_rgba8();
            assert_eq!(decoded.dimensions(), expected);
            assert!(decoded.pixels().all(|p| *p == color));
        }
        assert!(png(&image::RgbaImage::new(0, 1), "Empty").is_err());
    }

    #[test]
    fn paths_quote_names_only_and_never_turn_a_single_name_into_several() {
        let path = Path::new("/work/Book & notes");
        let QuoteRequest::Submit {
            text, images, metadata, ..
        } = paths("Files", [path]).unwrap();
        assert_eq!(text.as_deref(), Some("/work/Book & notes"));
        assert_eq!(metadata.file_path, text);
        assert!(images.is_empty());
        let QuoteRequest::Submit { text, metadata, .. } = paths("Files", [path, Path::new("/work/Two")]).unwrap();
        assert_eq!(text.as_deref(), Some("/work/Book & notes\n/work/Two"));
        assert!(metadata.file_path.is_none());
        for invalid in ["relative", "/work/one\ntwo"] {
            assert!(paths("Files", [Path::new(invalid)]).is_err());
        }
        assert!(paths("Files", std::iter::empty()).is_err());
        assert!(paths("Files", std::iter::repeat_n(path, MAX_TEXT_BYTES)).is_err());
    }

    #[cfg(feature = "gpui-component")]
    #[test]
    fn document_quotes_preserve_exact_text_and_use_one_based_file_lines_or_pdf_page() {
        use gpui_component::Rope;

        let path = Some(Path::new("/work/Notes"));
        let before = "Not selected\n";
        let selected = " café\n📚 word\n";
        let text = Rope::from(format!("{before}{selected}Private").as_str());
        let span = before.len()..before.len() + selected.len();
        for (app, page) in [("Editor", None), ("Viewer", Some(6))] {
            let QuoteRequest::Submit {
                text, images, metadata, ..
            } = document(app, path, Some((&text, span.clone())), page).unwrap();
            assert_eq!(text.as_deref(), Some(selected));
            assert!(images.is_empty());
            assert_eq!(metadata.file_path.as_deref(), Some("/work/Notes"));
            assert_eq!(metadata.line_start, page.is_none().then_some(2));
            assert_eq!(metadata.line_end, page.is_none().then_some(3));
            assert_eq!(metadata.page, page);
        }
        let QuoteRequest::Submit {
            text: excerpt,
            metadata,
            ..
        } = document("Editor", None, Some((&text, span)), None).unwrap();
        assert_eq!(excerpt.as_deref(), Some(selected));
        assert!(metadata.file_path.is_none() && metadata.line_start.is_none());
        assert!(document("Editor", None, None, None).is_err());
        let mid_character = before.len() + " caf".len() + 1;
        for range in [0..mid_character, mid_character..text.len(), 0..text.len() + 1] {
            assert!(document("Editor", path, Some((&text, range)), None).is_err());
        }
        let QuoteRequest::Submit { text: reference, .. } = document("Editor", path, Some((&text, 0..0)), None).unwrap();
        assert_eq!(reference.as_deref(), Some("/work/Notes"));
        let large = Rope::from("x".repeat(MAX_TEXT_BYTES + 1).as_str());
        assert!(document("Editor", path, Some((&large, 0..large.len())), None).is_err());
    }
}
