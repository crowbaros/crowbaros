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
    loaded_or_skipped(
        Gles::surfaceless(),
        egl_required(std::env::var_os(REQUIRE_EGL).as_deref()),
        skipped,
    )
}

fn loaded_or_skipped<T>(loaded: std::io::Result<T>, required: bool, skip: impl FnOnce(String)) -> Option<T> {
    match loaded {
        Ok(gles) => Some(gles),
        Err(error) => {
            assert!(!required, "no EGL, though {REQUIRE_EGL} is set: {error}");
            skip(format!("no EGL ({error})"));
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

    fn no_egl() -> std::io::Result<()> {
        Err(std::io::Error::other("EGL has no EGL_MESA_platform_surfaceless"))
    }

    #[test]
    fn egl_that_loads_is_handed_on_and_nothing_is_skipped() {
        let mut said = None;
        assert_eq!(loaded_or_skipped(Ok(7), true, |reason| said = Some(reason)), Some(7));
        assert_eq!(said, None);
    }

    #[test]
    fn no_egl_skips_the_test_and_says_why_where_it_is_not_required() {
        let mut said = None;
        assert_eq!(loaded_or_skipped(no_egl(), false, |reason| said = Some(reason)), None);
        assert_eq!(
            said.as_deref(),
            Some("no EGL (EGL has no EGL_MESA_platform_surfaceless)")
        );
    }

    #[test]
    #[should_panic(expected = "no EGL, though FULCRUM_REQUIRE_EGL is set")]
    fn no_egl_fails_the_test_where_it_is_required() {
        loaded_or_skipped(no_egl(), true, |_| {});
    }

    #[test]
    fn egl_is_required_only_where_the_variable_is_one() {
        assert!(egl_required(Some(OsStr::new("1"))));
        assert!(!egl_required(None));
        assert!(!egl_required(Some(OsStr::new(""))));
        assert!(!egl_required(Some(OsStr::new("0"))));
    }
}
