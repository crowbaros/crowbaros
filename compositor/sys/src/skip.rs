//! What a test says when the machine it runs on cannot run it.

use std::{ffi::OsStr, fmt::Display, io::Write};

use crate::gles::Gles;

/// Set to `1` where EGL loads, as on CI, where Mesa's software renderer is
/// installed. A test that finds no EGL then fails instead of being skipped.
pub const REQUIRE_EGL: &str = "FULCRUM_REQUIRE_EGL";

/// Says on standard error that a test is skipped, and why, in a line that
/// starts `skipped: `. The line passes libtest's capture of a passing test's
/// output, so a run's log can count the skipped tests.
pub fn skipped(reason: impl Display) {
    let line = format!("skipped: {reason}\n");
    let _ = std::io::stderr().write_all(line.as_bytes());
}

/// Mesa's surfaceless GLES. Where EGL cannot be loaded, the test is skipped,
/// or fails where [`REQUIRE_EGL`] is set.
pub fn surfaceless_gles() -> Option<Gles> {
    match Gles::surfaceless() {
        Ok(gles) => Some(gles),
        Err(error) => {
            assert!(
                !egl_required(std::env::var_os(REQUIRE_EGL).as_deref()),
                "no EGL, though {REQUIRE_EGL} is set: {error}"
            );
            skipped(format_args!("no EGL ({error})"));
            None
        }
    }
}

fn egl_required(value: Option<&OsStr>) -> bool {
    value.is_some_and(|value| value == "1")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn egl_is_required_only_where_the_variable_is_one() {
        assert!(egl_required(Some(OsStr::new("1"))));
        assert!(!egl_required(None));
        assert!(!egl_required(Some(OsStr::new(""))));
        assert!(!egl_required(Some(OsStr::new("0"))));
    }
}
