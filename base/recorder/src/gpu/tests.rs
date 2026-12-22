// SPDX-License-Identifier: MIT
//! Whole routes, on a GPU where there is one. What a machine lacks is said on
//! standard error, and its test passes.

use super::{
    egl::{Context, Texture},
    *,
};
use crate::bubble::{Disc, Overlay, Worn, disc, tests::halves};
use crate::picture::{LARGEST, Size};
use crowbar_protocol::recorder::Bubble;
use std::{
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

const RATE: u32 = 60;

pub(crate) fn skipped(reason: impl std::fmt::Display) {
    let line = format!("skipped: {reason}\n");
    let _ = std::io::stderr().write_all(line.as_bytes());
}

fn render_node() -> Option<PathBuf> {
    std::fs::read_dir("/dev/dri")
        .ok()?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .find(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("renderD"))
        })
}

/// The GPU, and the number of its render node.
pub(crate) fn gpu_and_device() -> Option<(Gpu, u64)> {
    use std::os::unix::fs::MetadataExt;
    let (gpu, _) = gpu()?;
    let device = std::fs::metadata(render_node()?).unwrap().rdev();
    Some((gpu, device))
}

/// The GPU, and every format it could be offered.
fn gpu() -> Option<(Gpu, Vec<Format>)> {
    let Some(node) = render_node() else {
        skipped("no render node");
        return None;
    };
    let gpu = match Gpu::open(&node) {
        Ok(gpu) => gpu,
        Err(error) => {
            skipped(error);
            return None;
        }
    };
    let offered = gpu.formats();
    Some((gpu, offered))
}

fn whole(width: u32, height: u32) -> Part {
    Part {
        x: 0,
        y: 0,
        width,
        height,
    }
}

const RED: [f32; 3] = [1., 0., 0.];
const GREEN: [f32; 3] = [0., 1., 0.];
const BLUE: [f32; 3] = [0., 0., 1.];
const WHITE: [f32; 3] = [1., 1., 1.];
const BLACK: [f32; 3] = [0., 0., 0.];
const GREY: [f32; 3] = [0.5, 0.5, 0.5];

/// Red, green, blue and white from the top left, in reading order.
fn quarters(width: u32, height: u32) -> [(Part, [f32; 3]); 4] {
    let (x, y) = (width / 2, height / 2);
    let part = |left, top| Part {
        x: left,
        y: top,
        width: width - x,
        height: height - y,
    };
    [
        (part(0, 0), RED),
        (part(x, 0), GREEN),
        (part(0, y), BLUE),
        (part(x, y), WHITE),
    ]
}

/// BT.709 in limited range, by its definition.
fn expected([red, green, blue]: [f32; 3]) -> [f32; 3] {
    let luma = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
    [
        16. + 219. * luma,
        128. + 224. * (blue - luma) / (2. * (1. - 0.0722)),
        128. + 224. * (red - luma) / (2. * (1. - 0.2126)),
    ]
}

/// The luma and chroma of an NV12 frame at a luma pixel.
fn sample(frame: &[u8], size: Size, x: u32, y: u32) -> [f32; 3] {
    let at = |index: u32| f32::from(frame[usize::try_from(index).unwrap()]);
    let chroma = size.width * size.height + y / 2 * size.width + (x & !1);
    [at(y * size.width + x), at(chroma), at(chroma + 1)]
}

fn assert_colour(frame: &[u8], size: Size, (x, y): (u32, u32), colour: [f32; 3], tolerance: f32) {
    let (seen, wanted) = (sample(frame, size, x, y), expected(colour));
    assert!(
        seen.iter()
            .zip(wanted)
            .all(|(seen, wanted)| (seen - wanted).abs() <= tolerance),
        "at {x},{y} of {size:?}: {seen:?} is not {wanted:?}"
    );
}

/// Checks a frame that holds `quarters` in `inside`, and black around it.
fn assert_quarters(frame: &[u8], size: Size, inside: Part, tolerance: f32) {
    assert_eq!(
        u64::try_from(frame.len()).unwrap(),
        u64::from(size.width) * u64::from(size.height) * 3 / 2
    );
    let (right, bottom) = (inside.x + inside.width, inside.y + inside.height);
    let (x, y) = (inside.x + inside.width / 2, inside.y + inside.height / 2);
    for ((left, end), (top, foot), colour) in [
        ((inside.x, x), (inside.y, y), RED),
        ((x, right), (inside.y, y), GREEN),
        ((inside.x, x), (y, bottom), BLUE),
        ((x, right), (y, bottom), WHITE),
    ] {
        for at in [
            (left + 4, top + 4),
            (end - 6, top + 4),
            (left + 4, foot - 6),
            (end - 6, foot - 6),
        ] {
            assert_colour(frame, size, at, colour, tolerance);
        }
    }
    let outside = [
        (inside.x >= 16).then_some((inside.x / 2, size.height / 2)),
        (size.width - right >= 16).then(|| (right + (size.width - right) / 2, size.height / 2)),
        (inside.y >= 16).then_some((size.width / 2, inside.y / 2)),
        (size.height - bottom >= 16).then(|| (size.width / 2, bottom + (size.height - bottom) / 2)),
    ];
    for at in outside.into_iter().flatten() {
        assert_colour(frame, size, at, BLACK, tolerance);
    }
}

/// A picture's size, a frame, and where in the frame the picture goes.
fn cases() -> Vec<(Size, Size, Part)> {
    let size = |width, height| Size { width, height };
    vec![
        (size(640, 360), size(640, 360), whole(640, 360)),
        (size(401, 301), size(400, 300), whole(400, 300)),
        (
            size(400, 300),
            size(640, 360),
            Part {
                x: 120,
                y: 30,
                width: 400,
                height: 300,
            },
        ),
        (
            size(800, 1200),
            size(640, 360),
            Part {
                x: 200,
                y: 0,
                width: 240,
                height: 360,
            },
        ),
        (size(5120, 2880), LARGEST, whole(3840, 2160)),
        (
            size(5120, 1440),
            LARGEST,
            Part {
                x: 0,
                y: 540,
                width: 3840,
                height: 1080,
            },
        ),
    ]
}

/// The raw frames in an H.264 stream, as FFmpeg decodes them.
fn decoded(video: Vec<u8>) -> Option<Vec<u8>> {
    if !crate::tests::tools::installed(&["ffmpeg"]) {
        return None;
    }
    let mut child = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-f", "h264", "-i", "pipe:0"])
        .args(["-f", "rawvideo", "-pix_fmt", "nv12", "pipe:1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || input.write_all(&video));
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap().unwrap();
    assert!(output.status.success());
    Some(output.stdout)
}

fn nvidia(gpu: &Gpu, size: Size) -> Option<NvidiaEncoder> {
    match NvidiaEncoder::new(gpu, size, RATE) {
        Ok(encoder) => Some(encoder),
        Err(error) => {
            skipped(error);
            None
        }
    }
}

#[test]
fn a_picture_is_read_back_in_its_place_and_colours_on_any_renderer() {
    let context = match Context::surfaceless() {
        Ok(context) => context,
        Err(error) => return skipped(error),
    };
    for (picture, frame, inside) in cases() {
        let mut texture = Texture::picture(&context, picture.width, picture.height).unwrap();
        texture.paint(&quarters(picture.width, picture.height)).unwrap();
        let mut reader = PictureReader::on(&context, frame).unwrap();
        reader.draw_texture(&texture).unwrap().wait().unwrap();
        assert_quarters(reader.tick().unwrap(), frame, inside, 1.5);
    }
}

#[test]
fn a_buffer_is_read_back_in_its_place_and_colours() {
    let Some((gpu, offered)) = gpu() else { return };
    for (picture, frame, inside) in cases() {
        let mut buffer = gpu.allocate(picture, &offered).unwrap();
        buffer.paint(&quarters(picture.width, picture.height)).unwrap();
        let mut reader = PictureReader::new(&gpu, frame).unwrap();
        reader.draw(&buffer).unwrap().wait().unwrap();
        assert_quarters(reader.tick().unwrap(), frame, inside, 1.5);
    }
}

const ORANGE: [u8; 3] = [0, 128, 255];
const VIOLET: [u8; 3] = [255, 0, 128];

fn worn(serial: u64, bubble: Bubble) -> Worn {
    Worn {
        face: halves(serial, ORANGE, VIOLET),
        bubble,
    }
}

/// A bubble in two places of a picture, one of them partly over the other.
fn bubbles(picture: Size) -> [Bubble; 2] {
    let of = [picture.width, picture.height].map(u32::cast_signed);
    let side = of[0].min(of[1]) / 2;
    [
        Bubble { x: 0, y: 0, side, of },
        Bubble {
            x: side / 2,
            y: side / 3,
            side: side / 2 * 3,
            of,
        },
    ]
}

/// Checks a frame against the same bubble drawn in memory over `plain`. The
/// two scale the camera's frame in their own ways, so its middle is left out.
fn assert_worn(frame: &[u8], plain: &[u8], size: Size, picture: Size, worn: &Worn, tolerance: u8) {
    let spot: Disc = disc(worn.bubble, picture.placed_in(size));
    let mut wanted = plain.to_vec();
    Overlay::default().lay(&worn.face, spot, size, &mut wanted);
    let luma = (size.width * size.height) as usize;
    let middle = spot.x + spot.side / 2;
    for (at, (seen, wanted)) in frame.iter().zip(&wanted).enumerate() {
        let x = at as u32 % size.width;
        if x.abs_diff(middle) > 8 {
            let plane = if at < luma { "luma" } else { "chroma" };
            assert!(
                seen.abs_diff(*wanted) <= tolerance,
                "{plane} {x},{} of {size:?} with {spot:?}: {seen} is not {wanted}",
                at as u32 / size.width
            );
        }
    }
}

/// Puts a bubble on, moves it, draws a new picture below it and takes it off.
fn wears(reader: &mut PictureReader, picture: Size, frame: Size, draw: &dyn Fn(&mut PictureReader)) {
    let settled = |reader: &mut PictureReader| {
        for _ in 0..4 {
            reader.tick().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
        reader.tick().unwrap().to_vec()
    };
    draw(reader);
    let plain = settled(reader);
    for (serial, bubble) in (0..).zip(bubbles(picture)) {
        let worn = worn(serial, bubble);
        reader.wear(Some(worn.clone()));
        assert_worn(&settled(reader), &plain, frame, picture, &worn, 3);
        draw(reader);
        assert_worn(&settled(reader), &plain, frame, picture, &worn, 3);
    }
    reader.wear(None);
    assert!(settled(reader) == plain, "something of the bubble stays");
}

#[test]
fn a_bubble_is_over_the_picture_and_leaves_nothing_behind_on_any_renderer() {
    let context = match Context::surfaceless() {
        Ok(context) => context,
        Err(error) => return skipped(error),
    };
    for (picture, frame, _) in cases() {
        let mut texture = Texture::picture(&context, picture.width, picture.height).unwrap();
        texture.paint(&quarters(picture.width, picture.height)).unwrap();
        let mut reader = PictureReader::on(&context, frame).unwrap();
        wears(&mut reader, picture, frame, &|reader| {
            reader.draw_texture(&texture).unwrap().wait().unwrap();
        });
    }
}

#[test]
fn a_bubble_over_a_still_picture_is_encoded_and_taken_off() {
    let Some((gpu, offered)) = gpu() else { return };
    for (picture, frame, inside) in cases() {
        let Some(mut encoder) = nvidia(&gpu, frame) else { return };
        let mut buffer = gpu.allocate(picture, &offered).unwrap();
        buffer.paint(&quarters(picture.width, picture.height)).unwrap();
        encoder.draw(&buffer).unwrap().wait().unwrap();
        let mut video = Vec::new();
        let mut worns = vec![None];
        worns.extend(
            (0..)
                .zip(bubbles(picture))
                .map(|(serial, bubble)| Some(worn(serial, bubble))),
        );
        worns.push(None);
        for worn in &worns {
            encoder.wear(worn.clone());
            for _ in 0..2 {
                video.extend_from_slice(encoder.tick().unwrap());
            }
        }
        video.extend_from_slice(encoder.finish().unwrap());
        let Some(frames) = decoded(video) else { return };
        let frames: Vec<_> = frames.chunks_exact(frame.frame_len()).collect();
        assert_eq!(frames.len(), worns.len() * 2);
        for (seen, worn) in frames.iter().zip(worns.iter().flat_map(|worn| [worn, worn])) {
            let Some(worn) = worn else {
                assert_quarters(seen, frame, inside, 4.);
                continue;
            };
            let spot = disc(worn.bubble, picture.placed_in(frame));
            let y = spot.y + spot.side / 2;
            for (x, [blue, green, red]) in [(spot.side / 4, ORANGE), (spot.side / 4 * 3, VIOLET)] {
                let colour = [red, green, blue].map(|value| f32::from(value) / 255.);
                assert_colour(seen, frame, (spot.x + x, y), colour, 6.);
            }
        }
    }
}

#[test]
fn a_buffer_is_encoded_in_its_place_and_colours() {
    let Some((gpu, offered)) = gpu() else { return };
    for (picture, frame, inside) in cases() {
        let Some(mut encoder) = nvidia(&gpu, frame) else { return };
        let mut buffer = gpu.allocate(picture, &offered).unwrap();
        buffer.paint(&quarters(picture.width, picture.height)).unwrap();
        encoder.draw(&buffer).unwrap().wait().unwrap();
        let mut video = Vec::new();
        for _ in 0..5 {
            video.extend_from_slice(encoder.tick().unwrap());
        }
        video.extend_from_slice(encoder.finish().unwrap());
        let Some(frames) = decoded(video) else { return };
        let length = frame.frame_len();
        assert_eq!(frames.len(), length * 5);
        for frame_bytes in frames.chunks_exact(length) {
            assert_quarters(frame_bytes, frame, inside, 4.);
        }
    }
}

#[test]
fn each_frame_shows_the_last_picture_drawn_before_it() {
    let Some((gpu, offered)) = gpu() else { return };
    let size = Size {
        width: 640,
        height: 360,
    };
    let Some(mut encoder) = nvidia(&gpu, size) else { return };
    let colours = [RED, GREEN, BLUE, WHITE, BLACK, GREY];
    let mut buffers: Vec<Buffer> = (0..2).map(|_| gpu.allocate(size, &offered).unwrap()).collect();
    let mut video = Vec::new();
    let mut wanted = Vec::new();
    for (index, colour) in colours.iter().cycle().take(30).enumerate() {
        let buffer = &mut buffers[index % 2];
        buffer.paint(&[(whole(size.width, size.height), *colour)]).unwrap();
        encoder.draw(buffer).unwrap().wait().unwrap();
        for _ in 0..index % 4 {
            video.extend_from_slice(encoder.tick().unwrap());
            wanted.push(*colour);
        }
    }
    video.extend_from_slice(encoder.finish().unwrap());
    let Some(frames) = decoded(video) else { return };
    assert_eq!(frames.len(), wanted.len() * size.frame_len());
    for (frame, colour) in frames.chunks_exact(size.frame_len()).zip(wanted) {
        assert_colour(frame, size, (320, 180), colour, 4.);
    }
}

/// Open descriptors, and resident memory in KiB.
fn held() -> (usize, u64) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let resident = status.lines().find_map(|line| line.strip_prefix("VmRSS:")).unwrap();
    (
        std::fs::read_dir("/proc/self/fd").unwrap().count(),
        resident.trim().trim_end_matches(" kB").parse().unwrap(),
    )
}

/// Runs alone in a process of its own, since the tests beside it open and
/// close things too.
#[test]
fn starting_and_stopping_leaves_nothing_behind() {
    const ALONE: &str = "CROWBAR_RECORDER_TEST_ALONE";
    if std::env::var_os(ALONE).is_none() {
        let name = "starting_and_stopping_leaves_nothing_behind";
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--nocapture", "--test-threads=1", name])
            .env(ALONE, "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let size = Size {
        width: 1280,
        height: 720,
    };
    let mut after_warming = None;
    for round in 0..25 {
        let Some((gpu, offered)) = gpu() else { return };
        let mut buffer = gpu.allocate(size, &offered).unwrap();
        buffer.paint(&quarters(size.width, size.height)).unwrap();
        let mut reader = PictureReader::new(&gpu, size).unwrap();
        reader.draw(&buffer).unwrap().wait().unwrap();
        assert_eq!(reader.tick().unwrap().len(), size.frame_len());
        if let Some(mut encoder) = nvidia(&gpu, size) {
            for _ in 0..3 {
                encoder.draw(&buffer).unwrap().wait().unwrap();
                encoder.tick().unwrap();
            }
            if round % 2 == 0 {
                encoder.finish().unwrap();
            }
        }
        drop((buffer, reader, gpu));
        if round == 4 {
            after_warming = Some(held());
        }
    }
    let (before, after) = (after_warming.unwrap(), held());
    assert!(after.0 <= before.0, "descriptors: {before:?}, then {after:?}");
    assert!(
        after.1 <= before.1 + 20 * 1024,
        "memory in KiB: {before:?}, then {after:?}"
    );
}
