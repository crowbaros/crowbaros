// SPDX-License-Identifier: MIT
mod jump;
mod surface;
use crate::ActionError;
pub use crowbar_protocol::viewer::*;
pub use jump::{Highlight, JumpLocation, JumpRequest, JumpServer};
use std::{
    io::{Read as _, Write},
    path::Path,
    process::{Command, Stdio},
};
pub(crate) use surface::present_jump;
pub use surface::{bind_jump, inspect, jump_socket, launch_person, present, validate_presentation};

fn invalid(message: &str) -> ActionError {
    ActionError::invalid_input(message)
}

pub fn seconds(value: &str) -> Result<f64, ActionError> {
    let error = || invalid("Use nonnegative seconds or [HH:]MM:SS with up to six fractional digits.");
    let (whole, fraction) = value.split_once('.').map_or((value, None), |(w, f)| (w, Some(f)));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if value.len() > 24 || fraction.is_some_and(|f| !digits(f) || f.len() > 6) {
        return Err(error());
    }
    let mut total = 0u64;
    for (i, part) in whole.split(':').enumerate() {
        if i > 2 || !digits(part) {
            return Err(error());
        }
        let n = part.parse::<u64>().map_err(|_| error())?;
        if i > 0 && (n >= 60 || part.len() != 2) {
            return Err(error());
        }
        total = total.checked_mul(60).and_then(|t| t.checked_add(n)).ok_or_else(error)?;
    }
    let seconds = total as f64
        + fraction
            .map_or(Ok(0.), |s| format!("0.{s}").parse::<f64>())
            .map_err(|_| error())?;
    if seconds > 9_000_000_000. {
        return Err(error());
    }
    Ok(seconds)
}

fn path(value: &str) -> Result<(), ActionError> {
    if !Path::new(value).is_absolute() || value.len() > 4096 || value.chars().any(char::is_control) {
        return Err(invalid(
            "Provide an absolute local path up to 4096 bytes without control characters.",
        ));
    }
    Ok(())
}

fn query(value: &str) -> Result<(), ActionError> {
    if value.trim().is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
        return Err(invalid(
            "Provide a nonempty query up to 512 bytes without control characters.",
        ));
    }
    Ok(())
}

fn page_number(n: u32) -> Result<(), ActionError> {
    if !(1..=2000).contains(&n) {
        return Err(invalid("Choose a page from 1 to 2000."));
    }
    Ok(())
}

pub fn validate_read(request: &Read) -> Result<(), ActionError> {
    let (input, output) = match request {
        Read::Info(a) => (&a.path, None),
        Read::Frame(a) => {
            seconds(&a.at)?;
            (&a.path, Some(&a.output))
        }
        Read::Page(a) => {
            page_number(a.page)?;
            if a.dpi.is_some_and(|dpi| !(36..=432).contains(&dpi)) {
                return Err(invalid("Choose a DPI from 36 to 432."));
            }
            if let Some([x, y, w, h]) = a.region
                && (w == 0
                    || h == 0
                    || w > 4096
                    || h > 4096
                    || x.saturating_add(w) > 16384
                    || y.saturating_add(h) > 16384)
            {
                return Err(invalid(
                    "Choose a nonempty region within the page, up to 4096 pixels per side.",
                ));
            }
            (&a.path, Some(&a.output))
        }
        Read::Text(a) => {
            if let Some(n) = a.page {
                page_number(n)?;
            }
            if let Some(q) = &a.search {
                if a.page.is_some() {
                    return Err(invalid("Choose either a page or a search."));
                }
                query(q)?;
            }
            (&a.path, None)
        }
    };
    path(input)?;
    if let Some(output) = output {
        path(output)?;
        if Path::new(output)
            .extension()
            .is_none_or(|ext| !ext.eq_ignore_ascii_case("png"))
        {
            return Err(invalid("Choose a new .png file."));
        }
    }
    Ok(())
}

pub fn read(request: Read) -> Result<Report, ActionError> {
    validate_read(&request)?;
    let bytes = serde_json::to_vec(&request).map_err(|e| ActionError::internal(e.to_string()))?;
    let mut child = Command::new(VIEWER_PROGRAM)
        .arg(HEADLESS)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| ActionError::unavailable(format!("Cannot start Viewer: {e}")))?;
    let written = child
        .stdin
        .take()
        .is_some_and(|mut pipe| pipe.write_all(&bytes).is_ok());
    let mut reply = Vec::new();
    let received = written
        && child.stdout.take().is_some_and(|pipe| {
            pipe.take(MAX_REPLY as u64 + 1).read_to_end(&mut reply).is_ok() && reply.len() <= MAX_REPLY
        });
    if !received {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|e| ActionError::io(e.to_string()))?;
    if !received || !status.success() {
        return Err(ActionError::io("Viewer could not finish reading the file."));
    }
    serde_json::from_slice::<Result<Report, ActionError>>(&reply)
        .map_err(|_| ActionError::io("Viewer returned an invalid result."))?
}
