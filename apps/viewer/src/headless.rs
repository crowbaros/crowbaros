// SPDX-License-Identifier: MIT
use crate::{
    PdfDocument, image_document,
    media_worker::{self, Source, milliseconds},
    pdf_layout::{self, PdfRect},
};
use crowbar_actions::{
    ActionError,
    viewer::{self, Bookmark, Chapter, Hit, PageText, Preview, Read, Report, Still, Stills, Stream, Word},
};
use std::{
    io::{self, Read as _, Write},
    path::Path,
    process::ExitCode,
    time::Instant,
};

pub(crate) fn run() -> ExitCode {
    let mut bytes = Vec::new();
    let mut limit = viewer::MAX_REPLY;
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
        .and_then(|request| {
            limit = viewer::reply_limit(&request);
            execute(request)
        });
    match reply(&result, limit).map(|reply| io::stdout().write_all(&reply)) {
        Ok(Ok(())) => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}

/// The bytes of a reply, or of a refusal when they are more than `limit`.
fn reply(result: &Result<Report, ActionError>, limit: usize) -> serde_json::Result<Vec<u8>> {
    let reply = serde_json::to_vec(result)?;
    if reply.len() <= limit {
        return Ok(reply);
    }
    let advice = match result {
        Ok(Report::Stills(_)) => "Ask for fewer or smaller stills.",
        Ok(Report::Preview(_)) => "Ask for a smaller preview.",
        _ => "Choose one page or a narrower search.",
    };
    let message = format!("Viewer result exceeds {} KiB. {advice}", limit / 1024);
    serde_json::to_vec(&Err::<Report, _>(ActionError::invalid_input(message)))
}

fn execute(request: Read) -> Result<Report, ActionError> {
    crowbar_actions::viewer::validate_read(&request)?;
    let read = |e: String| ActionError::invalid_input(e);
    let (output, pixels) = match request {
        Read::Info(a) => return info(Path::new(&a.path)).map_err(read),
        Read::Text(a) => return text(a).map_err(read),
        Read::Stills(a) => {
            let deadline = Instant::now() + viewer::STILLS_LIMIT;
            let source = Source::open_before(Path::new(&a.path), deadline, &Default::default()).map_err(read)?;
            return Ok(Report::Stills(stills(&source, a.count, a.edge, deadline)));
        }
        Read::Preview(a) => return preview(Path::new(&a.path), a.edge).map(Report::Preview).map_err(read),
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

fn stills(source: &Source, count: u8, edge: u32, deadline: Instant) -> Stills {
    let stop = Default::default();
    let made = |at_ms: u64| {
        let png = source.still(at_ms as f64 / 1000., edge, deadline, &stop)?;
        let image = crowbar_ui::quote::png(&media_worker::decode(&png)?, "Still")?;
        Ok::<_, String>(Still {
            at_ms,
            png_base64: image.data_base64,
        })
    };
    let moments = source.info.spread(count.into());
    Stills {
        duration_ms: source.info.duration(),
        stills: moments.into_iter().filter_map(|at_ms| made(at_ms).ok()).collect(),
    }
}

fn preview(path: &Path, edge: u32) -> Result<Preview, String> {
    let image = image_document::load_image(path)?;
    let (width, height) = image.dimensions();
    let (across, down) = crate::large_image::fit((image.width, image.height), edge);
    let pixels = image::RgbaImage::from_raw(image.width, image.height, image.rgba).ok_or("Incomplete picture.")?;
    let small = image::imageops::thumbnail(&pixels, across, down);
    Ok(Preview {
        width,
        height,
        png_base64: crowbar_ui::quote::png(&small, "Preview")?.data_base64,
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
        let (width, height) = image.dimensions();
        let animated = image.animation.is_some() || image.metadata.iter().any(|(key, _)| key == "Animation");
        Ok(Report::Image {
            width,
            height,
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

    fn png(data: &str) -> image::RgbImage {
        let bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, data).unwrap();
        image::load_from_memory(&bytes).unwrap().to_rgb8()
    }

    fn seen(still: &viewer::Still) -> image::RgbImage {
        png(&still.png_base64)
    }

    #[test]
    fn a_preview_of_a_photo_is_turned_once_and_as_viewer_shows_it() {
        let root = tempfile::tempdir().unwrap();
        let photo = root.path().join("photo.HEIC");
        let turned: &[u8] = include_bytes!("testdata/turned.heic");
        let tiled: &[u8] = include_bytes!("testdata/tiled.heic");
        for (file, whole, edge, size) in [
            (turned, (48, 64), 1280, (48, 64)),
            (turned, (48, 64), 64, (48, 64)),
            (turned, (48, 64), 32, (24, 32)),
            (tiled, (760, 1000), 1280, (760, 1000)),
            (tiled, (760, 1000), 500, (380, 500)),
        ] {
            fs::write(&photo, file).unwrap();
            let shown = image_document::load_image(&photo).unwrap();
            assert_eq!((shown.width, shown.height), whole);
            let opened = image::RgbaImage::from_raw(whole.0, whole.1, shown.rgba).unwrap();
            let request = json!({"preview":{"path":photo,"edge":edge}});
            let Report::Preview(found) = execute(serde_json::from_value(request).unwrap()).unwrap() else {
                panic!("Expected a preview");
            };
            assert_eq!((found.width, found.height), whole);
            let picture = png(&found.png_base64);
            assert_eq!(picture.dimensions(), size);
            for (right, below, color) in [
                (false, false, [40, 60, 210]),
                (true, false, [220, 40, 40]),
                (false, true, [235, 205, 40]),
                (true, true, [40, 170, 60]),
            ] {
                let at = |far: bool, side: u32| if far { side * 3 / 4 } else { side / 4 };
                let near = |found: &[u8]| found.iter().zip(color).all(|(a, b)| a.abs_diff(b) <= 12);
                let small = picture.get_pixel(at(right, size.0), at(below, size.1));
                let large = opened.get_pixel(at(right, whole.0), at(below, whole.1));
                assert!(near(&small.0) && near(&large.0[..3]), "{edge} {small:?} {large:?}");
            }
        }
        fs::write(&photo, &turned[..400]).unwrap();
        for (path, edge) in [(photo.as_path(), 64), (photo.as_path(), 0), (root.path(), 64)] {
            let request = json!({"preview":{"path":path,"edge":edge}});
            assert!(execute(serde_json::from_value(request).unwrap()).is_err(), "{edge}");
        }
    }

    #[test]
    fn stills_run_from_the_first_frame_to_the_last_and_leave_out_what_time_does_not_allow() {
        let root = tempfile::tempdir().unwrap();
        let video = crate::media::tests::fixture(root.path(), "mp4");
        let ask = |count, edge| viewer::StillsArgs {
            path: video.to_str().unwrap().into(),
            count,
            edge,
        };
        let Report::Stills(found) = execute(Read::Stills(ask(4, 48))).unwrap() else {
            panic!("Expected stills");
        };
        assert_eq!(found.duration_ms, Some(3000));
        assert_eq!(found.stills.len(), 4);
        assert_eq!(found.stills[0].at_ms, 0);
        assert!(
            (2900..3000).contains(&found.stills[3].at_ms),
            "{}",
            found.stills[3].at_ms
        );
        for (still, channel) in found.stills.iter().zip([0, 0, 2, 1]) {
            let picture = seen(still);
            assert_eq!(picture.dimensions(), (48, 32));
            assert!(
                picture.get_pixel(4, 4)[channel] > 200,
                "{} {:?}",
                still.at_ms,
                picture.get_pixel(4, 4)
            );
        }
        let Report::Stills(first) = execute(Read::Stills(ask(1, 1920))).unwrap() else {
            panic!("Expected a still");
        };
        assert_eq!(seen(&first.stills[0]).dimensions(), (96, 64));

        let source = Source::open(&video, &Default::default()).unwrap();
        let late = stills(&source, 4, 48, Instant::now());
        assert_eq!((late.duration_ms, late.stills), (Some(3000), vec![]));
        for (count, edge) in [(0, 48), (5, 48), (1, 0), (1, 1921)] {
            assert!(execute(Read::Stills(ask(count, edge))).is_err(), "{count} {edge}");
        }
    }

    #[test]
    fn stills_reach_the_last_picture_of_a_video_whose_sound_goes_on() {
        let root = tempfile::tempdir().unwrap();
        let video = root.path().join("sound.mp4");
        let made = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i"])
            .arg("color=red:s=96x64:r=60:d=0.5[r];color=lime:s=96x64:r=60:d=0.5[g];[r][g]concat")
            .args([
                "-f",
                "lavfi",
                "-i",
                "sine=duration=2.5",
                "-c:v",
                "libx264",
                "-c:a",
                "aac",
            ])
            .arg(&video)
            .status()
            .unwrap();
        assert!(made.success());
        let source = Source::open(&video, &Default::default()).unwrap();
        let found = stills(&source, 4, 48, Instant::now() + viewer::STILLS_LIMIT);
        assert!(found.duration_ms.is_some_and(|length| length >= 2500));
        assert_eq!(found.stills.len(), 4);
        for (still, channel) in found.stills.iter().zip([0, 1, 1, 1]) {
            assert!(seen(still).get_pixel(4, 4)[channel] > 200, "{}", still.at_ms);
        }
    }

    #[test]
    fn a_video_whose_pictures_are_damaged_still_gives_its_length() {
        let root = tempfile::tempdir().unwrap();
        let video = root.path().join("damaged.mp4");
        let made = std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=96x64:r=10:d=3",
                "-c:v",
                "libx264",
            ])
            .arg(&video)
            .status()
            .unwrap();
        assert!(made.success());
        let mut bytes = fs::read(&video).unwrap();
        let data = bytes.windows(4).position(|kind| kind == b"mdat").unwrap() + 4;
        let length = u32::from_be_bytes(bytes[data - 8..data - 4].try_into().unwrap()) as usize - 8;
        bytes[data..data + length].fill(0);
        fs::write(&video, bytes).unwrap();
        let request = json!({"stills":{"path":video,"count":2,"edge":48}});
        let Report::Stills(found) = execute(serde_json::from_value(request).unwrap()).unwrap() else {
            panic!("Expected stills");
        };
        assert_eq!((found.duration_ms, found.stills), (Some(3000), vec![]));
    }

    #[test]
    fn a_reply_over_its_limit_names_that_limit_and_what_to_ask_for_instead() {
        let stills = Report::Stills(Stills {
            duration_ms: None,
            stills: vec![Still {
                at_ms: 0,
                png_base64: "A".repeat(viewer::MAX_STILLS_REPLY),
            }],
        });
        let search = Report::Text {
            pages: vec![PageText {
                page: 1,
                text: "a".repeat(viewer::MAX_REPLY),
                words: vec![],
            }],
        };
        let preview = Report::Preview(Preview {
            width: 4,
            height: 3,
            png_base64: "A".repeat(viewer::MAX_PREVIEW_REPLY),
        });
        for (report, limit, named) in [
            (stills, viewer::MAX_STILLS_REPLY, ["10926 KiB", "smaller stills"]),
            (preview, viewer::MAX_PREVIEW_REPLY, ["2734 KiB", "smaller preview"]),
            (search, viewer::MAX_REPLY, ["255 KiB", "narrower search"]),
        ] {
            let written = reply(&Ok(report), limit).unwrap();
            assert!(written.len() <= limit);
            let error = serde_json::from_slice::<Result<Report, ActionError>>(&written)
                .unwrap()
                .unwrap_err();
            assert!(
                named.iter().all(|word| error.message.contains(word)),
                "{}",
                error.message
            );
        }
        let small = Ok(Report::Search { matches: vec![] });
        assert_eq!(
            reply(&small, viewer::MAX_REPLY).unwrap(),
            serde_json::to_vec(&small).unwrap()
        );
    }

    #[test]
    fn image_info_reports_original_dimensions_when_the_overview_is_smaller() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wide.jxl");
        fs::write(&path, include_bytes!("testdata/wide.jxl")).unwrap();
        let Report::Image { width, height, .. } = info(&path).unwrap() else {
            panic!("Expected a picture");
        };
        assert_eq!((width, height), (16_385, 2));
    }

    #[test]
    fn page_regions_preserve_single_pixels_at_the_edge_of_a_large_scan() {
        let pdf = crate::pdf_document::tests::fixture_with_large_scan();
        let dir = tempfile::tempdir().unwrap();
        for (y, gray) in [(8183, 0), (8184, 255)] {
            let output = dir.path().join(format!("{y}.png"));
            let request = json!({"page":{"path":pdf.path(),"page":2,"dpi":72,"region":[8191,y,1,1],"output":output}});
            let report = execute(serde_json::from_value(request).unwrap()).unwrap();
            assert!(matches!(
                report,
                Report::Png {
                    width: 1,
                    height: 1,
                    ..
                }
            ));
            assert_eq!(
                image::open(output).unwrap().to_rgba8()[(0, 0)].0,
                [gray, gray, gray, 255]
            );
        }
    }

    #[test]
    fn large_seekable_media_supports_inspection_and_seeking_by_timestamp() {
        let root = tempfile::tempdir().unwrap();
        let video = crate::media::tests::fixture(root.path(), "mp4");
        let mut file = fs::OpenOptions::new().append(true).open(&video).unwrap();
        let free = 256_u64 << 30;
        let length = file.metadata().unwrap().len() + free;
        file.write_all(b"\0\0\0\x01free").unwrap();
        file.write_all(&free.to_be_bytes()).unwrap();
        file.set_len(length).unwrap();
        let original = crate::fingerprint::Fingerprint::read(&video);
        let Report::Media { duration_ms, .. } = info(&video).unwrap() else {
            panic!("Expected a movie");
        };
        assert_eq!(duration_ms, Some(3000));
        let output = root.path().join("blue.png");
        let request = json!({"frame":{"path":video,"at":"1.5","output":output}});
        execute(serde_json::from_value(request).unwrap()).unwrap();
        assert!(image::open(output).unwrap().to_rgb8()[(0, 0)][2] > 220);
        assert_eq!(crate::fingerprint::Fingerprint::read(&video), original);
    }

    #[test]
    fn every_reader_refuses_special_files_and_invalid_large_inputs_without_writing() {
        let root = tempfile::tempdir().unwrap();
        let link = root.path().join("link");
        symlink("/dev/null", &link).unwrap();
        let pipe = root.path().join("fifo");
        rustix::fs::mkfifoat(rustix::fs::CWD, &pipe, rustix::fs::Mode::RUSR).unwrap();
        let large = root.path().join("large");
        fs::File::create(&large).unwrap().set_len((256 << 30) + 1).unwrap();
        let movie = root.path().join("large.mp4");
        fs::hard_link(&large, &movie).unwrap();
        let output = root.path().join("copy.png");
        for path in [root.path(), &link, &pipe, &large, &movie] {
            for value in [
                json!({"info":{"path":path}}),
                json!({"frame":{"path":path,"at":"0","output":output}}),
                json!({"page":{"path":path,"page":1,"output":output}}),
                json!({"text":{"path":path}}),
                json!({"stills":{"path":path,"count":1,"edge":48}}),
                json!({"preview":{"path":path,"edge":48}}),
            ] {
                assert!(execute(serde_json::from_value(value).unwrap()).is_err());
                assert!(!output.exists());
            }
        }
    }
}
