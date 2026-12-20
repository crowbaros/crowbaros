// SPDX-License-Identifier: MIT
use crate::{
    app::Document,
    media::{Control, Frames, Playback, Update},
    media_worker::{decode, milliseconds},
    *,
};
use crowbar_ui::quote::{self, QuoteOffer, QuoteRequest};

pub(crate) struct Media {
    playback: Playback,
    latest: Update,
    strip: Option<Vec<(u64, Arc<RenderImage>)>>,
}

pub(crate) struct Frame {
    at: f64,
    reader: Frames,
}

impl Frame {
    fn png(self) -> Result<Vec<u8>, String> {
        self.reader
            .capture(self.at)?
            .recv_blocking()
            .map_err(|_| "The video closed.")?
    }

    pub(crate) fn pixels(self) -> Result<image::RgbaImage, String> {
        decode(&self.png()?)
    }
}

impl Media {
    pub(crate) fn retire(self, retired: &mut Vec<Arc<RenderImage>>) {
        retired.extend(self.latest.image);
        retired.extend(self.strip.into_iter().flatten().map(|(_, image)| image));
    }

    pub(crate) fn frame(&self) -> Option<Frame> {
        self.latest.image.as_ref()?;
        Some(Frame {
            at: self.latest.state.position?,
            reader: self.playback.frames.clone(),
        })
    }

    fn position(&self) -> u64 {
        self.latest.state.position.and_then(milliseconds).unwrap_or_default()
    }

    pub(crate) fn request(&self, path: Option<&Path>) -> Result<QuoteRequest, String> {
        let mut request = quote::document("com.crowbaros.Viewer", path, None, None)?;
        let QuoteRequest::Submit { metadata, .. } = &mut request;
        metadata.timestamp_ms = Some(self.position());
        Ok(request)
    }

    pub(crate) fn offer(&self, request: QuoteRequest, cx: &mut Context<Viewer>) {
        let failed = |s: &mut Viewer, error| s.status = error;
        if let Some(frame) = self.frame() {
            quote::offer(
                request,
                QuoteOffer::Frame,
                move || quote::png(&frame.pixels()?, "Video frame"),
                cx,
                failed,
            );
        } else {
            quote::open(Ok(request), cx, failed);
        }
    }

    pub(crate) fn boundary(&self, last: bool) -> Option<Control> {
        Some(Control::Seek(if last {
            self.latest.source.info.duration()?.saturating_sub(1)
        } else {
            0
        }))
    }

    pub(crate) fn step(&self, forward: bool) -> Control {
        let end = self.latest.source.info.duration().unwrap_or(u64::MAX).saturating_sub(1);
        let at = self.position();
        Control::Seek(if forward {
            at.saturating_add(5000).min(end)
        } else {
            at.saturating_sub(5000)
        })
    }

    pub(crate) fn freeze(&self) -> Result<(), String> {
        self.playback.send(Control::Pause(true))
    }
}

pub(crate) fn open(
    view: &mut Viewer,
    path: PathBuf,
    cx: &mut Context<Viewer>,
    install: impl FnOnce(&mut Viewer) + 'static,
) {
    let (player, updates) = match Playback::start(path.clone()) {
        Ok(pair) => pair,
        Err(error) => {
            view.status = error;
            return;
        }
    };
    view.opening_media = Some(player);
    view.busy = true;
    cx.spawn(async move |this, cx| {
        let first = updates.recv().await.unwrap_or_else(|_| Err("Playback stopped.".into()));
        let Ok(Some(generation)) = this.update(cx, |view, cx| {
            view.busy = false;
            let playback = view.opening_media.take()?;
            cx.notify();
            let latest = match first {
                Err(error) => {
                    view.status = error;
                    return None;
                }
                Ok(update) => update,
            };
            view.replace_document(path, latest.source.target.clone());
            install(view);
            view.document = Some(Document::Media(Box::new(Media {
                playback,
                latest,
                strip: None,
            })));
            view.inspector = false;
            Some(view.generation)
        }) else {
            return;
        };
        while let Ok(result) = updates.recv().await {
            if !this
                .update(cx, |view, cx| {
                    if view.generation != generation {
                        return false;
                    }
                    let Some(Document::Media(media)) = &mut view.document else {
                        return false;
                    };
                    cx.notify();
                    match result {
                        Ok(latest) => {
                            if let Some(old) = media.latest.image.take()
                                && !latest.image.as_ref().is_some_and(|image| Arc::ptr_eq(image, &old))
                            {
                                cx.drop_image(old, None);
                            }
                            media.latest = latest;
                            true
                        }
                        Err(error) => {
                            view.playback_failed(error, cx);
                            false
                        }
                    }
                })
                .unwrap_or(false)
            {
                break;
            }
        }
    })
    .detach();
}

pub(crate) fn control(view: &mut Viewer, command: Control, cx: &mut Context<Viewer>) {
    if let Some(Document::Media(media)) = &view.document
        && let Err(error) = media.playback.send(command)
    {
        view.status = error;
        cx.notify();
    }
}

pub(crate) fn toggle(view: &mut Viewer, cx: &mut Context<Viewer>) {
    if let Some(Document::Media(media)) = &view.document {
        let state = media.latest.state;
        if state.ended {
            control(view, Control::Seek(0), cx);
        }
        control(view, Control::Pause(!state.paused && !state.ended), cx);
    }
}

pub(crate) fn capture(view: &mut Viewer, pin: Option<crowbar_theme::wallpaper::Status>, cx: &mut Context<Viewer>) {
    if view.busy || view.prompt.is_some() {
        return;
    }
    let Some(Document::Media(media)) = &view.document else {
        return;
    };
    let Some(frame) = media.frame() else { return };
    view.busy = true;
    view.status = "Capturing frame…".into();
    cx.notify();
    let task = cx.background_executor().spawn(async move {
        if let Some(status) = pin {
            let pixels = frame.pixels()?;
            let image = LoadedImage {
                width: pixels.width(),
                height: pixels.height(),
                rgba: pixels.into_raw(),
                metadata: Vec::new(),
                animation: None,
                native_format: None,
            };
            wallpaper::change(status, Some((&image, 0, 0)))?;
            Ok::<_, String>(None)
        } else {
            frame.png().map(Some)
        }
    });
    cx.spawn(async move |this, cx| {
        let result = task.await;
        let _ = this.update(cx, |s, cx| {
            s.busy = false;
            s.status = match result {
                Ok(Some(bytes)) => {
                    cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, bytes)));
                    "Frame copied.".into()
                }
                Ok(None) => "Frame pinned across themes.".into(),
                Err(error) => error,
            };
            cx.notify();
        });
    })
    .detach();
}

pub(crate) fn previews(view: &mut Viewer, cx: &mut Context<Viewer>) {
    let Some(Document::Media(media)) = &mut view.document else {
        return;
    };
    if !view.inspector || media.strip.is_some() || media.latest.image.is_none() {
        return;
    }
    let generation = view.generation;
    let pending = media.playback.frames.preview();
    media.strip = Some(Vec::new());
    cx.spawn(async move |this, cx| {
        let result = match pending {
            Ok(rx) => rx.recv().await.unwrap_or_else(|_| Err("Preview cancelled.".into())),
            Err(error) => Err(error),
        };
        let _ = this.update(cx, |s, cx| {
            if s.generation == generation
                && let Some(Document::Media(media)) = &mut s.document
            {
                match result {
                    Ok(frames) => {
                        media.strip = Some(
                            frames
                                .into_iter()
                                .filter_map(|(at, pixels)| {
                                    Some((
                                        at,
                                        crowbar_ui::render_image_from_rgba(
                                            pixels.width(),
                                            pixels.height(),
                                            pixels.into_raw(),
                                        )?,
                                    ))
                                })
                                .collect(),
                        );
                    }
                    Err(error) => {
                        s.status = error;
                        media.strip = None;
                    }
                }
                cx.notify();
            }
        });
    })
    .detach();
}

fn clock(ms: u64) -> String {
    format!("{}:{:02}:{:02}", ms / 3600000, ms / 60000 % 60, ms / 1000 % 60)
}

pub(crate) fn surface(view: &Viewer, media: &Media, w: &Window, cx: &mut Context<Viewer>) -> AnyElement {
    let p = view.palette;
    let info = &media.latest.source.info;
    let state = media.latest.state;
    let mut position = clock(media.position());
    if let Some(duration) = info.duration() {
        position = format!("{position} / {}", clock(duration));
    }
    let center = div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .child(if let Some(image) = &media.latest.image {
            img(image.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        } else {
            div()
                .font_weight(p.interface.emphasis())
                .text_size(p.interface.px(20.))
                .child("Audio")
                .into_any_element()
        });
    let controls = div()
        .flex()
        .items_center()
        .justify_center()
        .gap_2()
        .w_full()
        .h(px(44.))
        .flex_shrink_0()
        .child(
            view.button("back-five", "Back 5 s", Previous, true, w)
                .aria_keyshortcuts("ArrowLeft"),
        )
        .child(
            view.button(
                "play",
                if state.ended {
                    "Replay"
                } else if state.paused {
                    "Play"
                } else {
                    "Pause"
                },
                TogglePlayback,
                true,
                w,
            )
            .aria_keyshortcuts("Space"),
        )
        .child(
            view.button("ahead-five", "Forward 5 s", Next, true, w)
                .aria_keyshortcuts("ArrowRight"),
        )
        .child(div().font(p.mono.font()).text_size(p.mono.px(12.)).child(position));
    let stage = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .h_full()
        .child(center)
        .child(controls);
    div()
        .flex()
        .size_full()
        .child(stage)
        .when(view.inspector, |row| {
            let mut panel = div()
                .id("media-tools")
                .w(px(264.))
                .h_full()
                .overflow_y_scroll()
                .flex_shrink_0()
                .bg(rgb(p.surface))
                .p_3()
                .flex()
                .flex_col()
                .gap_2();
            if media.latest.image.is_some() {
                panel = panel
                    .child(div().font_weight(p.interface.emphasis()).child("Frame tools"))
                    .child(
                        view.button("save-frame", "Save frame…", SaveCopy, !view.busy, w)
                            .aria_keyshortcuts("Control+S"),
                    )
                    .child(
                        view.button("copy-frame", "Copy frame", CopyImage, !view.busy, w)
                            .aria_keyshortcuts("Control+C"),
                    )
                    .child(view.button(
                        "pin-frame",
                        "Pin as wallpaper",
                        SetWallpaper,
                        !view.busy && view.wallpaper_source.is_some(),
                        w,
                    ))
                    .child(
                        view.button(
                            "frame-theme",
                            "Create theme in Theme Studio",
                            CreateTheme,
                            !view.busy,
                            w,
                        )
                        .aria_keyshortcuts("Control+Shift+P"),
                    );
                if let Some(strip) = &media.strip {
                    panel = panel.children(strip.iter().enumerate().map(|(i, (at, image))| {
                        let time = *at;
                        crowbar_ui::button(
                            ("preview", i),
                            None,
                            clock(time),
                            p,
                            w,
                            crowbar_ui::ButtonVariant::Ghost,
                            true,
                        )
                        .h(px(60.))
                        .flex_shrink_0()
                        .gap_2()
                        .child(img(image.clone()).w(px(88.)).h(px(56.)).object_fit(ObjectFit::Contain))
                        .on_click(cx.listener(move |view, _, _, cx| control(view, Control::Seek(time), cx)))
                    }));
                }
            }
            panel = panel
                .child(div().pt_2().font_weight(p.interface.emphasis()).child("Tracks"))
                .children(info.streams.iter().map(|s| {
                    div().child(format!(
                        "{} · {}",
                        s.codec_type,
                        s.codec_name.as_deref().unwrap_or("Unknown")
                    ))
                }));
            if !info.chapters.is_empty() {
                panel = panel
                    .child(div().pt_2().font_weight(p.interface.emphasis()).child("Chapters"))
                    .children(info.chapters.iter().map(|c| {
                        div().child(format!(
                            "{}  {}",
                            clock(c.start_time.parse().ok().and_then(milliseconds).unwrap_or_default()),
                            c.tags.title.as_deref().unwrap_or("Untitled")
                        ))
                    }));
            }
            row.child(panel)
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[gpui::test]
    fn home_and_end_seek_to_the_bounds_of_the_recording(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recording.wav");
        assert!(
            std::process::Command::new("ffmpeg")
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=440:duration=12"
                ])
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        cx.update(init);
        let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path), w, cx));
        for (key, expected) in [(None, 0), (Some("end"), 12_000), (Some("home"), 0)] {
            if let Some(key) = key {
                win.simulate_keystrokes(key);
            }
            let start = Instant::now();
            loop {
                win.run_until_parked();
                let position = win.update(|_, cx| match &viewer.read(cx).document {
                    Some(Document::Media(media)) => Some(media.position()),
                    _ => None,
                });
                if position.is_some_and(|ms| ms.abs_diff(expected) < 150) {
                    break;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(8),
                    "{key:?} at {position:?}, expected {expected}"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}
