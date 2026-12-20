// SPDX-License-Identifier: MIT
use crate::{
    PdfDocument, image_document,
    media_worker::{self, Source, milliseconds},
    pdf_layout::{self, PdfRect},
};
use crowbar_actions::{
    ActionError,
    viewer::{self, Bookmark, Chapter, Hit, PageText, Read, Report, Stream, Word},
};
use std::{
    io::{self, Read as _, Write},
    path::Path,
    process::ExitCode,
};

pub(crate) fn run() -> ExitCode {
    let mut bytes = Vec::new();
    let result = io::stdin()
        .take(64 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| ActionError::io(e.to_string()))
        .and_then(|_| {
            if bytes.len() > 64 * 1024 {
                return Err(ActionError::invalid_input("Viewer request exceeds 64 KiB."));
            }
            serde_json::from_slice(&bytes).map_err(|_| ActionError::invalid_input("Invalid Viewer request."))
        })
        .and_then(execute);
    let Ok(mut reply) = serde_json::to_vec(&result) else {
        return ExitCode::FAILURE;
    };
    if reply.len() > viewer::MAX_REPLY {
        let error = Err::<Report, _>(ActionError::invalid_input(
            "Viewer result exceeds 255 KiB. Choose one page or a narrower search.",
        ));
        let Ok(smaller) = serde_json::to_vec(&error) else {
            return ExitCode::FAILURE;
        };
        reply = smaller;
    }
    match io::stdout().write_all(&reply) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn execute(request: Read) -> Result<Report, ActionError> {
    crowbar_actions::viewer::validate_read(&request)?;
    let read = |e: String| ActionError::invalid_input(e);
    let (output, pixels) = match request {
        Read::Info(a) => return info(Path::new(&a.path)).map_err(read),
        Read::Text(a) => return text(a).map_err(read),
        Read::Page(a) => {
            let pdf = PdfDocument::open(Path::new(&a.path)).map_err(read)?;
            let index = (a.page - 1) as usize;
            let dpi = a.dpi.unwrap_or(144);
            let raster = match a.region {
                Some(rect) => pdf.region(index, dpi, rect),
                None => pdf.render_page_at_dpi(index, dpi),
            }
            .map_err(read)?;
            let pixels = image::RgbaImage::from_raw(raster.width, raster.height, raster.rgba)
                .ok_or_else(|| ActionError::io("Invalid PDF raster."))?;
            (a.output, pixels)
        }
        Read::Frame(a) => {
            let stop = Default::default();
            let source = Source::open(Path::new(&a.path), &stop).map_err(read)?;
            let at = viewer::seconds(&a.at)?;
            if source.info.duration().is_some_and(|ms| at > ms as f64 / 1000.) {
                return Err(ActionError::invalid_input("Frame time is outside the media duration."));
            }
            let png = source.frame(at, &stop).map_err(read)?;
            (a.output, media_worker::decode(&png).map_err(read)?)
        }
    };
    crate::markup::save_copy(Path::new(&output), &pixels).map_err(ActionError::io)?;
    Ok(Report::Png {
        output,
        width: pixels.width(),
        height: pixels.height(),
    })
}

fn info(path: &Path) -> Result<Report, String> {
    if crate::is_pdf(path) {
        let pdf = PdfDocument::open(path)?;
        let outline = pdf
            .outline()?
            .into_iter()
            .map(|item| Bookmark {
                title: item.title,
                page: item.page.map(|p| p + 1),
                depth: item.depth,
            })
            .collect();
        Ok(Report::Pdf {
            pages: pdf.page_count(),
            metadata: pdf.metadata,
            outline,
        })
    } else if crate::media::is_media(path) {
        let info = Source::open(path, &Default::default())?.info;
        let duration_ms = info.duration();
        let streams = info
            .streams
            .into_iter()
            .map(|s| Stream {
                index: s.index,
                codec_type: s.codec_type,
                codec_name: s.codec_name,
                width: s.width,
                height: s.height,
            })
            .collect();
        let chapters = info
            .chapters
            .into_iter()
            .filter_map(|c| {
                Some(Chapter {
                    start_ms: milliseconds(c.start_time.parse().ok()?)?,
                    end_ms: milliseconds(c.end_time.parse().ok()?)?,
                    title: c.tags.title,
                })
            })
            .collect();
        Ok(Report::Media {
            duration_ms,
            streams,
            chapters,
            resume_ms: duration_ms
                .and_then(|duration| crate::playback_state::PlaybackState::open(path).resume_ms(duration)),
        })
    } else {
        let image = image_document::load_image(path)?;
        let animated = image.animation.is_some() || image.metadata.iter().any(|(key, _)| key == "Animation");
        Ok(Report::Image {
            width: image.width,
            height: image.height,
            metadata: image.metadata.into_iter().collect(),
            animated,
        })
    }
}

fn rect(r: PdfRect) -> [f32; 4] {
    [r.x_min, r.y_min, r.width(), r.height()]
}

fn text(a: viewer::TextArgs) -> Result<Report, String> {
    let pdf = PdfDocument::open(Path::new(&a.path))?;
    if let Some(query) = &a.search {
        let results = pdf.search(query)?;
        if results.skipped_pages != 0 {
            return Err("Some pages could not be searched. Try reading a single page.".into());
        }
        if results.hits.len() == crate::pdf_document::MAX_SEARCH_HITS {
            return Err("Too many matches. Narrow the search.".into());
        }
        let matches = results
            .hits
            .into_iter()
            .map(|hit| Hit {
                page: hit.page + 1,
                text: hit.matched,
                bounds: hit.highlight.rects.into_iter().map(rect).collect(),
            })
            .collect();
        return Ok(Report::Search { matches });
    }
    let (start, end) = a
        .page
        .map_or((0, pdf.page_count() - 1), |n| ((n - 1) as usize, (n - 1) as usize));
    let xml = pdf.text_layout_xml(start, end)?;
    let mut pages = Vec::new();
    let mut layouts = xml.split_inclusive("</page>");
    for index in start..=end {
        let layout = pdf_layout::parse_bbox_layout(layouts.next().ok_or("Missing PDF page layout.")?)?;
        let words = layout
            .words
            .into_iter()
            .map(|word| Word {
                text: word.text,
                bounds: rect(word.bounds),
            })
            .collect();
        pages.push(PageText {
            page: index + 1,
            text: layout.plain_text,
            words,
        });
    }
    Ok(Report::Text { pages })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;
    use std::{fs, os::unix::fs::symlink};

    proptest! {
        #[test]
        fn page_requests_bound_both_edges_before_rendering(
            x in prop_oneof![0..=16384u32, any::<u32>()],
            y in prop_oneof![0..=16384u32, any::<u32>()],
            width in prop_oneof![0..=5000u32, any::<u32>()],
            height in prop_oneof![0..=5000u32, any::<u32>()],
        ) {
            let request = Read::Page(viewer::PageArgs {
                path: "/book.pdf".into(), page: 1, dpi: None,
                region: Some([x, y, width, height]), output: "/page.png".into(),
            });
            let fits = |origin: u32, span: u32| {
                (1..=4096).contains(&span)
                    && u64::from(origin) + u64::from(span) <= u64::from(crate::pdf_document::MAX_VIRTUAL_EDGE)
            };
            prop_assert_eq!(viewer::validate_read(&request).is_ok(), fits(x, width) && fits(y, height));
        }

        #[test]
        fn frame_requests_and_window_locations_agree_to_the_millisecond(ms in 0..=9_000_000_000_000_u64) {
            let at = format!("{}:{:02}:{:02}.{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
            let request = Read::Frame(viewer::FrameArgs {
                path: "/clip.mp4".into(), at: at.clone(), output: "/frame.png".into(),
            });
            prop_assert!(viewer::validate_read(&request).is_ok());
            prop_assert_eq!(milliseconds(viewer::seconds(&at).unwrap()), Some(ms));
            prop_assert_eq!(crate::location(&["--at".into(), at.into()]).unwrap(), crate::Location::Time(ms));
        }
    }

    #[test]
    fn pdf_pages_words_and_crops_share_viewer_coordinates_and_never_replace_a_copy() {
        let pdf = crate::pdf_document::tests::fixture_with_outlines();
        let root = tempfile::tempdir().unwrap();
        let out = root.path().join("crop.png");
        let path = pdf.path();
        let run =
            |value| execute(serde_json::from_value(value).unwrap()).map(|report| serde_json::to_value(report).unwrap());
        let info = run(json!({"info":{"path":path}})).unwrap();
        assert_eq!(info["pages"], 3);
        assert_eq!(info["outline"][1]["page"], 2);
        assert_eq!(info["outline"][1]["title"], "Section 1.1");
        let hits = run(json!({"text":{"path":path,"search":"outlined"}})).unwrap();
        assert_eq!(hits["matches"].as_array().unwrap().len(), 3);
        let text = run(json!({"text":{"path":path,"page":2}})).unwrap();
        let word = &text["pages"][0]["words"][0];
        assert_eq!(word["text"], "Outlined");
        assert_eq!(hits["matches"][1]["bounds"][0], word["bounds"]);
        assert_eq!(hits["matches"][1]["page"], 2);
        let request = json!({"page":{"path":path,"page":2,"dpi":72,"region":[35,30,155,60],"output":out}});
        assert_eq!(run(request.clone()).unwrap()["width"], 155);
        let original = fs::read(&out).unwrap();
        let pixels = image::load_from_memory(&original).unwrap().to_rgba8();
        assert_eq!(pixels.dimensions(), (155, 60));
        assert!(pixels.pixels().any(|p| p[0] < 100));
        assert!(run(request.clone()).is_err());
        assert_eq!(fs::read(&out).unwrap(), original);
        fs::remove_file(&out).unwrap();
        symlink(path, &out).unwrap();
        assert!(run(request).is_err());
        assert_eq!(run(json!({"info":{"path":path}})).unwrap(), info);
    }

    #[test]
    fn a_single_match_on_the_last_page_does_not_require_the_whole_layout_in_one_buffer() {
        let line = format!("({}) Tj 0 -8 Td ", "book ".repeat(20));
        let body = format!("BT /F1 4 Tf 10 290 Td {} ET", line.repeat(32));
        let mut pages = vec![body.as_str(); 325];
        pages.push("BT /F1 12 Tf 40 200 Td (End of Book) Tj ET");
        let pdf = crate::pdf_document::tests::fixture_with_streams(&pages);
        let request = json!({"text":{"path":pdf.path(),"search":"end of book"}});
        let Report::Search { matches } = execute(serde_json::from_value(request).unwrap()).unwrap() else {
            panic!("Expected search results");
        };
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].page, pages.len());
        assert_eq!(matches[0].text, "End of Book");
        assert_eq!(matches[0].bounds.len(), 1);
    }

    #[test]
    fn captured_frames_use_the_displayed_pixel_before_at_and_after_a_transition() {
        let root = tempfile::tempdir().unwrap();
        let video = crate::media::tests::fixture(root.path(), "mp4");
        let Report::Media {
            streams,
            chapters,
            duration_ms,
            ..
        } = info(&video).unwrap()
        else {
            panic!()
        };
        assert!(streams.iter().any(|s| s.codec_type == "video"));
        assert_eq!(chapters[1].start_ms, 1000);
        assert_eq!(duration_ms, Some(3000));
        for (at, channel) in [("0.999", 0), ("0:01", 2), ("2.999", 1)] {
            let path = root.path().join(format!("{at}.png"));
            let request = json!({"frame":{"path":video,"at":at,"output":path}});
            execute(serde_json::from_value(request).unwrap()).unwrap();
            let pixels = image::open(&path).unwrap().to_rgb8();
            assert!(pixels.get_pixel(0, 0)[channel] > 220);
            assert!(matches!(
                info(&path),
                Ok(Report::Image {
                    width: 96,
                    height: 64,
                    animated: false,
                    ..
                })
            ));
        }
        assert!(
            execute(
                serde_json::from_value(
                    json!({"frame":{"path":video,"at":"3.5","output":root.path().join("late.png")}})
                )
                .unwrap()
            )
            .is_err()
        );
    }

    #[test]
    fn every_reader_refuses_special_and_oversized_inputs_without_writing() {
        let root = tempfile::tempdir().unwrap();
        let link = root.path().join("link");
        symlink("/dev/null", &link).unwrap();
        let pipe = root.path().join("fifo");
        rustix::fs::mkfifoat(rustix::fs::CWD, &pipe, rustix::fs::Mode::RUSR).unwrap();
        let large = root.path().join("large");
        fs::File::create(&large).unwrap().set_len((256 << 30) + 1).unwrap();
        let output = root.path().join("copy.png");
        for path in [root.path(), &link, &pipe, &large] {
            for value in [
                json!({"info":{"path":path}}),
                json!({"frame":{"path":path,"at":"0","output":output}}),
                json!({"page":{"path":path,"page":1,"output":output}}),
                json!({"text":{"path":path}}),
            ] {
                assert!(execute(serde_json::from_value(value).unwrap()).is_err());
                assert!(!output.exists());
            }
        }
    }
}
