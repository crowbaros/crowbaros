// SPDX-License-Identifier: MIT
use crate::child::{self, Failure, Limits};
use crowbar_markup::PixelRect;
use image::{ImageDecoder, RgbaImage, metadata::Orientation};
use std::{
    ffi::OsString,
    fs::File,
    io::Cursor,
    sync::{
        Mutex, MutexGuard, TryLockError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const INPUT: &str = "/proc/self/fd/0";
const SEQUENTIAL: &str = "/proc/self/fd/0[access=sequential,fail-on=error]";
const OUTPUT: &str = ".png[strip,compression=1,bitdepth=8]";
const DECODE: Limits = Limits {
    memory: 1024 << 20,
    cpu_seconds: 15,
    output: 48 << 20,
    wall: Duration::from_secs(20),
};
const EXPORT: Limits = Limits {
    output: 512 << 20,
    ..DECODE
};
const OPTIONS: [&str; 2] = ["--vips-concurrency=1", "--vips-cache-max=0"];

fn reserve(cancelled: &AtomicBool) -> Result<MutexGuard<'static, ()>, String> {
    static READER: Mutex<()> = Mutex::new(());
    let deadline = Instant::now() + DECODE.wall;
    while !cancelled.load(Ordering::Acquire) && Instant::now() < deadline {
        match READER.try_lock() {
            Ok(permit) => return Ok(permit),
            Err(TryLockError::Poisoned(error)) => return Ok(error.into_inner()),
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    Err("The picture reader was stopped or is busy. Try again.".into())
}

fn failure(error: Failure) -> String {
    match error {
        Failure::Start(_) => "Install vips to read large pictures.".into(),
        Failure::Timeout => "The picture reader was cancelled or took too long.".into(),
        Failure::TooLarge => "This operation would exceed the temporary storage budget. Select a smaller area.".into(),
        _ => "Could not read this picture within the decoder's memory and time limits.".into(),
    }
}

pub(crate) fn inspect(file: &File, cancelled: &AtomicBool) -> Result<((u32, u32), Orientation), String> {
    let _permit = reserve(cancelled)?;
    let header = child::run_bounded_with_input(
        "vipsheader",
        &["--vips-concurrency=1".into(), INPUT.into()],
        Limits { output: 4096, ..DECODE },
        Some(file),
        cancelled,
    )
    .map_err(failure)?;
    let dimensions = std::str::from_utf8(&header)
        .ok()
        .and_then(|line| line.strip_prefix("/proc/self/fd/0: "))
        .and_then(|info| info.split_ascii_whitespace().next())
        .and_then(|size| size.split_once('x'))
        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
        .filter(|&(w, h)| w > 0 && h > 0)
        .ok_or("Cannot read the dimensions of this picture.")?;
    let orientation = match child::run_bounded_with_input(
        "vipsheader",
        &[
            "--vips-concurrency=1".into(),
            "-f".into(),
            "orientation".into(),
            INPUT.into(),
        ],
        Limits { output: 4096, ..DECODE },
        Some(file),
        cancelled,
    ) {
        Ok(bytes) => std::str::from_utf8(&bytes)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .and_then(Orientation::from_exif)
            .ok_or("Cannot read this picture's orientation.")?,
        Err(Failure::Exit) => Orientation::NoTransforms,
        Err(error) => return Err(failure(error)),
    };
    Ok((dimensions, orientation))
}

fn crop(rect: PixelRect) -> Vec<OsString> {
    let mut args = OPTIONS.map(OsString::from).to_vec();
    args.extend(["crop", SEQUENTIAL, OUTPUT].map(OsString::from));
    args.extend([rect.x, rect.y, rect.width, rect.height].map(|value| value.to_string().into()));
    args
}

fn resize((width, height): (u32, u32)) -> Vec<OsString> {
    let mut args = OPTIONS.map(OsString::from).to_vec();
    args.extend(["thumbnail", INPUT, OUTPUT].map(OsString::from));
    args.push(width.to_string().into());
    args.push(format!("--height={height}").into());
    args.extend(["--size=force", "--no-rotate", "--fail-on=error"].map(OsString::from));
    args
}

fn write(file: &File, args: &[OsString], out: &File, cancelled: &AtomicBool) -> Result<(), String> {
    child::run_bounded_to_file("vips", args, EXPORT, Some(file), out, cancelled).map_err(failure)
}

pub(crate) const REGION_PIXELS: u64 = 12_000_000;
pub(crate) fn validate((width, height): (u32, u32), rect: PixelRect, output: (u32, u32)) -> Result<(), String> {
    if !rect.fits_inside(width, height)
        || output.0 > rect.width
        || output.1 > rect.height
        || output.0 == 0
        || output.1 == 0
        || output.0.max(output.1) > 16_384
        || u64::from(output.0) * u64::from(output.1) > REGION_PIXELS
    {
        return Err("Choose a smaller area inside the picture.".into());
    }
    Ok(())
}

pub(crate) fn read_region(
    file: &File,
    dimensions: (u32, u32),
    rect: PixelRect,
    output: (u32, u32),
    cancelled: &AtomicBool,
) -> Result<RgbaImage, String> {
    validate(dimensions, rect, output)?;
    let _permit = reserve(cancelled)?;
    let temporary;
    let (input, args) = if output == (rect.width, rect.height) {
        (file, crop(rect))
    } else if (rect.width, rect.height) == dimensions {
        (file, resize(output))
    } else {
        temporary = tempfile::tempfile().map_err(|e| e.to_string())?;
        write(file, &crop(rect), &temporary, cancelled)?;
        (&temporary, resize(output))
    };
    let bytes = child::run_bounded_with_input("vips", &args, DECODE, Some(input), cancelled).map_err(failure)?;
    let decoder = image::codecs::png::PngDecoder::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    if decoder.dimensions() != output || decoder.total_bytes() > DECODE.output {
        return Err("The decoder returned unexpected picture dimensions.".into());
    }
    image::DynamicImage::from_decoder(decoder)
        .map(image::DynamicImage::into_rgba8)
        .map_err(|e| e.to_string())
}

pub(crate) fn save(
    file: &File,
    rect: PixelRect,
    orientation: Orientation,
    out: &File,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    let _permit = reserve(cancelled)?;
    let (operation, argument) = match orientation {
        Orientation::NoTransforms => return write(file, &crop(rect), out, cancelled),
        Orientation::Rotate90 => ("rot", "d90"),
        Orientation::Rotate180 => ("rot", "d180"),
        Orientation::Rotate270 => ("rot", "d270"),
        Orientation::FlipHorizontal => ("flip", "horizontal"),
        Orientation::FlipVertical => ("flip", "vertical"),
        Orientation::Rotate90FlipH => ("rot", "d90"),
        Orientation::Rotate270FlipH => ("rot", "d270"),
    };
    let temp = tempfile::tempfile().map_err(|e| e.to_string())?;
    write(file, &crop(rect), &temp, cancelled)?;
    let transform = |operation: &str, argument: &str| {
        let mut args = OPTIONS.map(OsString::from).to_vec();
        args.extend([operation, INPUT, OUTPUT, argument].map(OsString::from));
        args
    };
    let args = transform(operation, argument);
    if matches!(orientation, Orientation::Rotate90FlipH | Orientation::Rotate270FlipH) {
        let rotated = tempfile::tempfile().map_err(|e| e.to_string())?;
        write(&temp, &args, &rotated, cancelled)?;
        drop(temp);
        write(&rotated, &transform("flip", "horizontal"), out, cancelled)
    } else {
        write(&temp, &args, out, cancelled)
    }
}
