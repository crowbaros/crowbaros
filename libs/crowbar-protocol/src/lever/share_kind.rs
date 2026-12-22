// SPDX-License-Identifier: MIT
//! The words for a Share's kind: the `kind` of a share on a send, of a share
//! request, and of a share's audit. Lever writes them and the shell reads
//! them, so a kind has one spelling. The field stays a string, and a word
//! this build does not know is none of these.

/// A read of the clipboard.
pub const SHARE_KIND_CLIPBOARD: &str = "clipboard";
/// A read of the primary selection.
pub const SHARE_KIND_SELECTION: &str = "selection";
/// A capture of one window.
pub const SHARE_KIND_WINDOW: &str = "window";
/// A capture of one display.
pub const SHARE_KIND_DISPLAY: &str = "display";
/// The use of one window: the Agent's pointer and keyboard in it.
pub const SHARE_KIND_USE_WINDOW: &str = "use_window";
/// The use of every window on one display.
pub const SHARE_KIND_USE_DISPLAY: &str = "use_display";

/// What the desktop plays, for a recording: Fulcrum's word for that share.
pub const SHARE_KIND_DESKTOP_SOUND: &str = "desktop_sound";
/// A recording of one window.
pub const SHARE_KIND_RECORD_WINDOW: &str = "record_window";
/// A recording of one display.
pub const SHARE_KIND_RECORD_DISPLAY: &str = "record_display";
/// What the desktop plays, in a recording of what is shared already.
pub const SHARE_KIND_RECORD_SOUND: &str = "record_sound";

/// Whether `kind` is asked for a recording.
pub fn share_kind_is_recording(kind: &str) -> bool {
    matches!(
        kind,
        SHARE_KIND_RECORD_WINDOW | SHARE_KIND_RECORD_DISPLAY | SHARE_KIND_RECORD_SOUND
    )
}

/// Whether `kind` is a use Share, of a window or of a display.
pub fn share_kind_is_use(kind: &str) -> bool {
    matches!(kind, SHARE_KIND_USE_WINDOW | SHARE_KIND_USE_DISPLAY)
}

/// Whether `kind` is a Share of a display, to be seen or to be used.
pub fn share_kind_is_of_display(kind: &str) -> bool {
    matches!(kind, SHARE_KIND_DISPLAY | SHARE_KIND_USE_DISPLAY)
}

/// Whether `kind` is a capture, of a window or of a display, and not its use.
pub fn share_kind_is_capture(kind: &str) -> bool {
    matches!(kind, SHARE_KIND_WINDOW | SHARE_KIND_DISPLAY)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVERY_KIND: [&str; 10] = [
        SHARE_KIND_CLIPBOARD,
        SHARE_KIND_SELECTION,
        SHARE_KIND_WINDOW,
        SHARE_KIND_DISPLAY,
        SHARE_KIND_USE_WINDOW,
        SHARE_KIND_USE_DISPLAY,
        SHARE_KIND_DESKTOP_SOUND,
        SHARE_KIND_RECORD_WINDOW,
        SHARE_KIND_RECORD_DISPLAY,
        SHARE_KIND_RECORD_SOUND,
    ];

    fn kinds_that(question: fn(&str) -> bool) -> Vec<&'static str> {
        EVERY_KIND.into_iter().filter(|kind| question(kind)).collect()
    }

    #[test]
    fn each_share_kind_is_the_word_on_the_wire() {
        assert_eq!(SHARE_KIND_CLIPBOARD, "clipboard");
        assert_eq!(SHARE_KIND_SELECTION, "selection");
        assert_eq!(SHARE_KIND_WINDOW, "window");
        assert_eq!(SHARE_KIND_DISPLAY, "display");
        assert_eq!(SHARE_KIND_USE_WINDOW, "use_window");
        assert_eq!(SHARE_KIND_USE_DISPLAY, "use_display");
        assert_eq!(SHARE_KIND_RECORD_WINDOW, "record_window");
        assert_eq!(SHARE_KIND_RECORD_DISPLAY, "record_display");
        assert_eq!(SHARE_KIND_RECORD_SOUND, "record_sound");
    }

    #[test]
    fn a_recording_is_asked_for_with_kinds_of_its_own() {
        assert_eq!(
            kinds_that(share_kind_is_recording),
            ["record_window", "record_display", "record_sound"]
        );
    }

    #[test]
    fn a_use_share_is_the_use_of_a_window_or_of_a_display() {
        assert_eq!(kinds_that(share_kind_is_use), ["use_window", "use_display"]);
    }

    #[test]
    fn a_share_of_a_display_is_its_capture_or_its_use() {
        assert_eq!(kinds_that(share_kind_is_of_display), ["display", "use_display"]);
    }

    #[test]
    fn a_capture_is_of_a_window_or_of_a_display() {
        assert_eq!(kinds_that(share_kind_is_capture), ["window", "display"]);
    }

    #[test]
    fn a_word_that_is_no_share_kind_answers_no_to_every_question() {
        for word in ["", "terminal", "Window", "use", "use_clipboard"] {
            assert!(!share_kind_is_use(word), "{word}");
            assert!(!share_kind_is_of_display(word), "{word}");
            assert!(!share_kind_is_capture(word), "{word}");
        }
    }
}
