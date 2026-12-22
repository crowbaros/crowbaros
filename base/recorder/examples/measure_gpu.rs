// SPDX-License-Identifier: MIT
//! Records made pictures at 60 frames a second through each GPU route, and
//! says whether it kept time and what it cost.
//!
//! `cargo run --release -p crowbar-recorder --features test-support --example measure_gpu -- [seconds] [width] [height]`
//!
//! NVENC's video goes to FFmpeg, as in a recording. Raw frames go to a program
//! that drops them, so no other encoder's speed is in the numbers. The CPU
//! time is this program's alone.

#[path = "../src/gpu/mod.rs"]
mod gpu;
#[path = "../src/picture.rs"]
#[expect(dead_code, reason = "the picture's size is all of it that a GPU route takes")]
mod picture;

use gpu::{Buffer, Format, Gpu, NvidiaEncoder, Part, PictureReader, Plane, Reading};
use picture::Size;
use std::{
    error::Error,
    io::Write,
    os::unix::fs::MetadataExt,
    process::{Child, Command, ExitCode, Stdio},
    time::{Duration, Instant},
};

const RATE: u32 = 60;
const PICTURES: u32 = 8;
const PARTS: u32 = 1500;
/// Frames written before the clock starts, while FFmpeg does.
const WARMING: u32 = 30;
const KERNEL_TICKS: f64 = 100.;

enum Route {
    Nvidia(NvidiaEncoder),
    Readback(PictureReader),
}

impl Route {
    fn draw(&mut self, buffer: &Buffer) -> Result<Reading, gpu::Error> {
        match self {
            Self::Nvidia(encoder) => encoder.draw(buffer),
            Self::Readback(reader) => reader.draw(buffer),
        }
    }

    fn first_tick(&mut self) -> Result<&[u8], gpu::Error> {
        match self {
            Self::Nvidia(encoder) => encoder.tick_at_once(),
            Self::Readback(reader) => reader.tick(),
        }
    }

    fn tick(&mut self) -> Result<&[u8], gpu::Error> {
        match self {
            Self::Nvidia(encoder) => encoder.tick(),
            Self::Readback(reader) => reader.tick(),
        }
    }

    fn finish(&mut self) -> Result<&[u8], gpu::Error> {
        match self {
            Self::Nvidia(encoder) => encoder.finish(),
            Self::Readback(_) => Ok(&[]),
        }
    }

    fn child(&self) -> std::io::Result<Child> {
        let mut command = match self {
            Self::Nvidia(_) => {
                let mut command = Command::new("ffmpeg");
                command
                    .args(["-hide_banner", "-loglevel", "error", "-framerate", &RATE.to_string()])
                    .args(["-f", "h264", "-i", "pipe:0", "-c", "copy", "-f", "null", "-"]);
                command
            }
            Self::Readback(_) => Command::new("cat"),
        };
        command.stdin(Stdio::piped()).stdout(Stdio::null()).spawn()
    }
}

fn random(state: &mut u32, below: u32) -> u32 {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
    *state % below.max(1)
}

fn paint(buffer: &mut Buffer, size: Size, state: &mut u32) -> Result<(), gpu::Error> {
    let shade = |state: &mut u32| random(state, 256) as f32 / 255.;
    let parts: Vec<_> = (0..PARTS)
        .map(|_| {
            let part = Part {
                x: random(state, size.width),
                y: random(state, size.height),
                width: 8 + random(state, 200),
                height: 4 + random(state, 60),
            };
            (part, [shade(state), shade(state), shade(state)])
        })
        .collect();
    buffer.paint(&parts)
}

fn cpu_seconds() -> Result<f64, Box<dyn Error>> {
    let stat = std::fs::read_to_string("/proc/self/stat")?;
    let fields: Vec<&str> = stat.rsplit(") ").next().unwrap_or_default().split(' ').collect();
    let ticks = |field: usize| fields.get(field).unwrap_or(&"").parse::<f64>();
    Ok((ticks(11)? + ticks(12)?) / KERNEL_TICKS)
}

fn measure(name: &str, mut route: Route, buffers: &[Buffer], frames: u32) -> Result<(), Box<dyn Error>> {
    let mut child = route.child()?;
    let mut input = child.stdin.take().ok_or("FFmpeg has no input")?;
    let _ = rustix::pipe::fcntl_setpipe_size(&input, 1 << 20);
    let step = Duration::from_secs(1) / RATE;
    let first = buffers.first().ok_or("there are no pictures")?;
    let mut reading = Some(route.draw(first)?);
    let mut bytes = 0;
    for frame in 0..WARMING {
        let video = if frame == 0 { route.first_tick()? } else { route.tick()? };
        bytes += video.len();
        input.write_all(video)?;
    }
    let (mut late, mut last_late) = (0, 0.);
    let (mut worst, mut drawing, mut giving) = (Duration::ZERO, Duration::ZERO, Duration::ZERO);
    let (start, cpu) = (Instant::now(), cpu_seconds()?);
    for (frame, buffer) in (0..frames).zip(buffers.iter().cycle()) {
        let begun = Instant::now();
        if let Some(reading) = reading.take() {
            reading.wait()?;
        }
        reading = Some(route.draw(buffer)?);
        let drawn = Instant::now();
        let video = route.tick()?;
        bytes += video.len();
        let given = Instant::now();
        input.write_all(video)?;
        let done = Instant::now();
        drawing += drawn - begun;
        giving += given - drawn;
        worst = worst.max(done - begun);
        let due = start + step * (frame + 1);
        if done > due {
            late += 1;
            last_late = (done - start).as_secs_f64();
        } else {
            std::thread::sleep(due - done);
        }
    }
    let video = route.finish()?;
    bytes += video.len();
    input.write_all(video)?;
    let (elapsed, cpu) = (start.elapsed().as_secs_f64(), cpu_seconds()? - cpu);
    drop(input);
    child.wait()?;
    println!(
        "{name}: {frames} frames in {elapsed:.2} s, {:.1} a second, {late} late (the last at {last_late:.1} s), own CPU {:.1}% of a core, \
         draw {:.2} ms, tick {:.2} ms, slowest frame {:.2} ms, {:.1} MB a second",
        f64::from(frames) / elapsed,
        cpu / elapsed * 100.,
        drawing.as_secs_f64() * 1000. / f64::from(frames),
        giving.as_secs_f64() * 1000. / f64::from(frames),
        worst.as_secs_f64() * 1000.,
        bytes as f64 / elapsed / 1e6,
    );
    Ok(())
}

fn run() -> Result<(), Box<dyn Error>> {
    let mut arguments = std::env::args().skip(1).map(|argument| argument.parse::<u32>());
    let mut next = |otherwise| arguments.next().unwrap_or(Ok(otherwise));
    let seconds = next(10)?;
    let picture = Size {
        width: next(picture::LARGEST.width)?,
        height: next(picture::LARGEST.height)?,
    };
    let size = picture.of_video();
    let node = std::fs::read_dir("/dev/dri")?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .find(|path| path.to_string_lossy().contains("renderD"))
        .ok_or("there is no render node")?;
    let gpu = Gpu::open_device(std::fs::metadata(&node)?.rdev())?;
    let offered: Vec<Format> = gpu.formats();
    let mut state = 1;
    let mut buffers = Vec::new();
    for _ in 0..PICTURES {
        let mut buffer = gpu.allocate(picture, &offered)?;
        paint(&mut buffer, picture, &mut state)?;
        buffers.push(buffer);
    }
    if let Some(buffer) = buffers.first() {
        let planes: Vec<Plane> = buffer.planes()?;
        println!(
            "{}, format {:#x}, modifier {:#x}, {} planes",
            node.display(),
            buffer.fourcc(),
            buffer.modifier(),
            planes.len()
        );
    }
    let frames = seconds * RATE;
    match NvidiaEncoder::new(&gpu, size, RATE) {
        Ok(encoder) => measure("NVIDIA", Route::Nvidia(encoder), &buffers, frames)?,
        Err(error) => println!("NVIDIA: {error}"),
    }
    let reader = PictureReader::new(&gpu, size)?;
    measure("readback", Route::Readback(reader), &buffers, frames)
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
