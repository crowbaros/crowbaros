// SPDX-License-Identifier: MIT
use super::*;

pub(crate) const CANVAS: &str = "ViewerCanvas";
const ON_CANVAS: &str = "ViewerCanvas && !Input && !Signing && !ViewerMarkup";
const MEDIA: &str = "ViewerCanvas && ViewerMedia && !Input && !Signing && !ViewerMarkup";
const PICTURE: &str = "ViewerCanvas && !ViewerMedia && !Input && !Signing && !ViewerMarkup";
const ANYWHERE: &str = "Viewer";
const WITH_SHEET: &str = "Viewer || ViewerShortcuts";
const OUTSIDE_TEXT: &str = "Viewer && !Input";
const GRID: &str = "ViewerGrid";
const NOT_SIGNING: &str = "Viewer && !Signing";
const PLAIN: &str = "Viewer && !Input && !Signing";
const MENU: &str = "ViewerMenu";
const MENU_OUTSIDE_TEXT: &str = "ViewerMenu && !Input";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Open,
    AskAgent,
    OpenMenu,
    MarkUp,
    AskArea,
    SaveCopy,
    Quit,
    ZoomIn,
    ZoomOut,
    Fit,
    Actual,
    Rotate,
    RotateBack,
    Inspector,
    Previous,
    Next,
    PreviousPage,
    NextPage,
    PanUp,
    PanDown,
    First,
    Last,
    Find,
    GoTo,
    FillSign,
    TrimVideo,
    Thumbnails,
    Outline,
    Text,
    CopyImage,
    SetWallpaper,
    FollowThemeWallpaper,
    PinLockScreen,
    FollowDesktopWallpaper,
    CreateTheme,
    CopyPageText,
    SelectAll,
    SelectLeft,
    SelectRight,
    SelectUp,
    SelectDown,
    NextMatch,
    PreviousMatch,
    Confirm,
    Dismiss,
    ToggleChrome,
    ToggleFullscreen,
    Shortcuts,
    FindInField,
    TogglePlayback,
    NextFrame,
    PreviousFrame,
    ToggleGrid,
    Delete,
    Undo,
    Compare,
    Hold,
    ComparePrevious,
    PreviousFile,
    NextFile,
    OpenTile,
    SmallPrevious,
    SmallNext,
    ChapterPrevious,
    ChapterNext,
    SpeedDown,
    SpeedUp,
    SpeedReset,
    ToggleLoop,
    VolumeUp,
    VolumeDown,
    FocusSlider,
    ToggleMute,
    CycleSubtitle,
    CycleAudio,
    SeekTenth,
    PlayNext,
}

pub(crate) struct Shortcut {
    pub(crate) keys: &'static [&'static str],
    pub(crate) context: &'static str,
    pub(crate) command: Command,
    pub(crate) row: Option<(&'static str, &'static str)>,
}

const fn key(
    keys: &'static [&'static str],
    context: &'static str,
    command: Command,
    shown: &'static str,
    does: &'static str,
) -> Shortcut {
    Shortcut {
        keys,
        context,
        command,
        row: Some((shown, does)),
    }
}

const fn hidden(keys: &'static [&'static str], context: &'static str, command: Command) -> Shortcut {
    Shortcut {
        keys,
        context,
        command,
        row: None,
    }
}

pub(crate) const SHORTCUTS: &[Shortcut] = &[
    key(
        &["tab"],
        ON_CANVAS,
        Command::ToggleChrome,
        "Tab",
        "Hide or show controls",
    ),
    key(
        &["f"],
        ON_CANVAS,
        Command::ToggleFullscreen,
        "F",
        "Fullscreen (or double-click)",
    ),
    key(&["escape"], WITH_SHEET, Command::Dismiss, "Esc", "Close the top layer"),
    key(&["?"], ON_CANVAS, Command::Shortcuts, "?", "Show these shortcuts"),
    key(&["+", "="], ON_CANVAS, Command::ZoomIn, "+ or = / Ctrl+=", "Zoom in"),
    key(&["-"], ON_CANVAS, Command::ZoomOut, "- / Ctrl+-", "Zoom out"),
    hidden(&["ctrl-=", "ctrl-+"], ANYWHERE, Command::ZoomIn),
    hidden(&["ctrl--"], ANYWHERE, Command::ZoomOut),
    key(&["0"], PICTURE, Command::Fit, "0 / Ctrl+0", "Fit to window"),
    key(&["1"], PICTURE, Command::Actual, "1 / Ctrl+1", "Actual size"),
    hidden(&["ctrl-0"], ANYWHERE, Command::Fit),
    hidden(&["ctrl-1"], ANYWHERE, Command::Actual),
    key(&["r"], PICTURE, Command::Rotate, "R / Ctrl+R", "Rotate clockwise"),
    hidden(&["ctrl-r"], ANYWHERE, Command::Rotate),
    key(
        &["shift-r"],
        ON_CANVAS,
        Command::RotateBack,
        "Shift+R",
        "Rotate counterclockwise",
    ),
    key(
        &["i"],
        ON_CANVAS,
        Command::Inspector,
        "I / Ctrl+I",
        "Image tools and details",
    ),
    hidden(&["ctrl-i"], ANYWHERE, Command::Inspector),
    key(
        &["n"],
        ON_CANVAS,
        Command::NextPage,
        "N / Page Down",
        "Next picture or page",
    ),
    key(
        &["p"],
        ON_CANVAS,
        Command::PreviousPage,
        "P / Page Up",
        "Previous picture or page",
    ),
    hidden(&["pagedown"], OUTSIDE_TEXT, Command::NextPage),
    hidden(&["pageup"], OUTSIDE_TEXT, Command::PreviousPage),
    key(
        &["right"],
        PLAIN,
        Command::Next,
        "Left / Right",
        "Browse, pan a page or seek five seconds",
    ),
    hidden(&["left"], PLAIN, Command::Previous),
    key(&["down"], PLAIN, Command::PanDown, "Up / Down", "Pan a PDF"),
    hidden(&["up"], PLAIN, Command::PanUp),
    key(
        &["space"],
        ON_CANVAS,
        Command::TogglePlayback,
        "Space",
        "Play or pause media or animation",
    ),
    key(&["."], ON_CANVAS, Command::NextFrame, ". / ,", "Next / previous frame"),
    hidden(&[","], ON_CANVAS, Command::PreviousFrame),
    key(
        &["home"],
        ON_CANVAS,
        Command::First,
        "Home",
        "First picture, page or start of playback",
    ),
    key(
        &["end"],
        ON_CANVAS,
        Command::Last,
        "End",
        "Last picture, page or end of playback",
    ),
    key(&["ctrl-o"], ANYWHERE, Command::Open, "Ctrl+O", "Open a picture or PDF"),
    key(&["ctrl-s"], PLAIN, Command::SaveCopy, "Ctrl+S", "Save a PNG copy"),
    key(&["ctrl-e"], PLAIN, Command::MarkUp, "Ctrl+E", "Mark up"),
    key(
        &["ctrl-shift-l"],
        PLAIN,
        Command::AskArea,
        "Ctrl+Shift+L",
        "Select an area to quote",
    ),
    key(
        &["ctrl-c"],
        OUTSIDE_TEXT,
        Command::CopyImage,
        "Ctrl+C",
        "Copy the picture or selection",
    ),
    key(
        &["ctrl-shift-w"],
        OUTSIDE_TEXT,
        Command::SetWallpaper,
        "Ctrl+Shift+W",
        "Pin as wallpaper",
    ),
    key(
        &["ctrl-alt-w"],
        OUTSIDE_TEXT,
        Command::FollowThemeWallpaper,
        "Ctrl+Alt+W",
        "Follow theme wallpaper",
    ),
    key(
        &["ctrl-shift-k"],
        OUTSIDE_TEXT,
        Command::PinLockScreen,
        "Ctrl+Shift+K",
        "Pin as lock screen",
    ),
    key(
        &["ctrl-alt-k"],
        OUTSIDE_TEXT,
        Command::FollowDesktopWallpaper,
        "Ctrl+Alt+K",
        "Follow desktop wallpaper on the lock screen",
    ),
    key(
        &["ctrl-shift-p"],
        OUTSIDE_TEXT,
        Command::CreateTheme,
        "Ctrl+Shift+P",
        "Create theme in Theme Studio",
    ),
    key(&["ctrl-f"], NOT_SIGNING, Command::Find, "Ctrl+F", "Find text in a PDF"),
    hidden(&["ctrl-f"], "Viewer && !Signing > Input", Command::FindInField),
    key(
        &["f3"],
        NOT_SIGNING,
        Command::NextMatch,
        "F3 / Shift+F3",
        "Next / previous match",
    ),
    hidden(&["shift-f3"], NOT_SIGNING, Command::PreviousMatch),
    key(&["ctrl-g"], ANYWHERE, Command::GoTo, "Ctrl+G", "Go to a PDF page"),
    key(
        &["ctrl-b"],
        ANYWHERE,
        Command::Thumbnails,
        "Ctrl+B",
        "PDF page thumbnails",
    ),
    key(
        &["ctrl-shift-o"],
        ANYWHERE,
        Command::Outline,
        "Ctrl+Shift+O",
        "PDF outline",
    ),
    key(&["ctrl-t"], NOT_SIGNING, Command::Text, "Ctrl+T", "PDF page text"),
    key(
        &["ctrl-a"],
        PLAIN,
        Command::SelectAll,
        "Ctrl+A / Shift+Arrows",
        "Select text on the page",
    ),
    hidden(&["shift-left"], PLAIN, Command::SelectLeft),
    hidden(&["shift-right"], PLAIN, Command::SelectRight),
    hidden(&["shift-up"], PLAIN, Command::SelectUp),
    hidden(&["shift-down"], PLAIN, Command::SelectDown),
    key(
        &["ctrl-shift-c"],
        ANYWHERE,
        Command::CopyPageText,
        "Ctrl+Shift+C",
        "Copy the page's text",
    ),
    key(
        &["ctrl-shift-s"],
        OUTSIDE_TEXT,
        Command::FillSign,
        "Ctrl+Shift+S",
        "Fill & Sign",
    ),
    key(
        &["ctrl-shift-t"],
        PLAIN,
        Command::TrimVideo,
        "Ctrl+Shift+T",
        "Trim a video",
    ),
    key(
        &["ctrl-shift-a"],
        NOT_SIGNING,
        Command::AskAgent,
        "Ctrl+Shift+A",
        "Ask Agent about this file",
    ),
    key(
        &["shift-f10", "menu"],
        NOT_SIGNING,
        Command::OpenMenu,
        "Shift+F10 / Menu",
        "Open the menu (or right-click)",
    ),
    hidden(&["ctrl-shift-a"], MENU, Command::AskAgent),
    hidden(&["ctrl-q"], MENU, Command::Quit),
    hidden(&["ctrl-c"], MENU_OUTSIDE_TEXT, Command::CopyImage),
    hidden(&["ctrl-a"], MENU_OUTSIDE_TEXT, Command::SelectAll),
    hidden(&["enter"], "ViewerPrompt > Input", Command::Confirm),
    hidden(&["up"], "ViewerOutline", Command::PanUp),
    hidden(&["down"], "ViewerOutline", Command::PanDown),
    hidden(&["enter"], "ViewerOutline", Command::Confirm),
    key(&["ctrl-q"], WITH_SHEET, Command::Quit, "Ctrl+Q", "Quit"),
    key(
        &["ctrl-m"],
        PLAIN,
        Command::ToggleGrid,
        "Ctrl+M",
        "Show or hide the grid",
    ),
    key(&["delete"], PLAIN, Command::Delete, "Delete", "Move file to Trash"),
    key(&["ctrl-z"], PLAIN, Command::Undo, "Ctrl+Z", "Undo move to Trash"),
    key(
        &["ctrl-d"],
        PLAIN,
        Command::Compare,
        "Ctrl+D",
        "Compare pictures, pages or frames",
    ),
    key(
        &["ctrl-shift-b"],
        PLAIN,
        Command::Hold,
        "Ctrl+Shift+B",
        "Hold or release a view",
    ),
    key(
        &["ctrl-shift-d"],
        PLAIN,
        Command::ComparePrevious,
        "Ctrl+Shift+D",
        "Compare with the previous version",
    ),
    key(&["alt-left"], PLAIN, Command::PreviousFile, "Alt+Left", "Previous file"),
    key(&["alt-right"], PLAIN, Command::NextFile, "Alt+Right", "Next file"),
    key(
        &["shift-left"],
        MEDIA,
        Command::SmallPrevious,
        "Shift+Left / Shift+Right",
        "Seek one second",
    ),
    hidden(&["shift-right"], MEDIA, Command::SmallNext),
    key(
        &["pageup"],
        MEDIA,
        Command::ChapterPrevious,
        "Page Up / Page Down",
        "Previous or next chapter",
    ),
    hidden(&["pagedown"], MEDIA, Command::ChapterNext),
    key(
        &["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"],
        MEDIA,
        Command::SeekTenth,
        "0–9",
        "Seek to a tenth of the recording",
    ),
    key(&["["], MEDIA, Command::SpeedDown, "[ / ]", "Slow down or speed up"),
    hidden(&["]"], MEDIA, Command::SpeedUp),
    key(
        &["backspace"],
        MEDIA,
        Command::SpeedReset,
        "Backspace",
        "Reset playback speed",
    ),
    key(&["r"], MEDIA, Command::ToggleLoop, "R", "Loop this recording"),
    key(&["up"], MEDIA, Command::VolumeUp, "Up / Down", "Adjust playback volume"),
    hidden(&["down"], MEDIA, Command::VolumeDown),
    key(
        &["f6"],
        MEDIA,
        Command::FocusSlider,
        "F6",
        "Focus or leave the timeline",
    ),
    key(&["m"], MEDIA, Command::ToggleMute, "M", "Mute or unmute"),
    key(&["c"], MEDIA, Command::CycleSubtitle, "C", "Change subtitles"),
    key(&["a"], MEDIA, Command::CycleAudio, "A", "Change audio track"),
    key(
        &["enter"],
        MEDIA,
        Command::PlayNext,
        "Enter",
        "Play the next file at the end",
    ),
    hidden(&["ctrl-m"], GRID, Command::ToggleGrid),
    hidden(&["escape"], GRID, Command::Dismiss),
    hidden(&["ctrl-o"], GRID, Command::Open),
    hidden(&["ctrl-q"], GRID, Command::Quit),
    hidden(&["enter"], GRID, Command::OpenTile),
    hidden(&["delete"], GRID, Command::Delete),
    hidden(&["ctrl-z"], GRID, Command::Undo),
    hidden(&["ctrl-=", "ctrl-+", "ctrl-shift-="], GRID, Command::ZoomIn),
    hidden(&["ctrl--"], GRID, Command::ZoomOut),
];

pub(crate) fn bindings() -> Vec<KeyBinding> {
    SHORTCUTS
        .iter()
        .flat_map(|shortcut| {
            shortcut
                .keys
                .iter()
                .map(move |key| bind(key, shortcut.command, shortcut.context))
        })
        .collect()
}

pub(crate) fn rows() -> impl Iterator<Item = (&'static str, &'static str)> {
    SHORTCUTS.iter().filter_map(|shortcut| shortcut.row)
}

fn bind(key: &'static str, command: Command, context: &'static str) -> KeyBinding {
    let context = Some(context);
    match command {
        Command::Find | Command::FindInField => KeyBinding::new(key, Find, context),
        Command::Open => KeyBinding::new(key, Open, context),
        Command::AskAgent => KeyBinding::new(key, AskAgent, context),
        Command::OpenMenu => KeyBinding::new(key, OpenMenu, context),
        Command::MarkUp => KeyBinding::new(key, MarkUp, context),
        Command::AskArea => KeyBinding::new(key, AskArea, context),
        Command::SaveCopy => KeyBinding::new(key, SaveCopy, context),
        Command::Quit => KeyBinding::new(key, Quit, context),
        Command::ZoomIn => KeyBinding::new(key, ZoomIn, context),
        Command::ZoomOut => KeyBinding::new(key, ZoomOut, context),
        Command::Fit => KeyBinding::new(key, Fit, context),
        Command::Actual => KeyBinding::new(key, Actual, context),
        Command::Rotate => KeyBinding::new(key, Rotate, context),
        Command::RotateBack => KeyBinding::new(key, RotateBack, context),
        Command::Inspector => KeyBinding::new(key, Inspector, context),
        Command::Previous => KeyBinding::new(key, Previous, context),
        Command::Next => KeyBinding::new(key, Next, context),
        Command::PreviousPage => KeyBinding::new(key, PreviousPage, context),
        Command::NextPage => KeyBinding::new(key, NextPage, context),
        Command::PanUp => KeyBinding::new(key, PanUp, context),
        Command::PanDown => KeyBinding::new(key, PanDown, context),
        Command::First => KeyBinding::new(key, First, context),
        Command::Last => KeyBinding::new(key, Last, context),
        Command::GoTo => KeyBinding::new(key, GoTo, context),
        Command::FillSign => KeyBinding::new(key, FillSign, context),
        Command::TrimVideo => KeyBinding::new(key, TrimVideo, context),
        Command::Thumbnails => KeyBinding::new(key, Thumbnails, context),
        Command::Outline => KeyBinding::new(key, Outline, context),
        Command::Text => KeyBinding::new(key, Text, context),
        Command::CopyImage => KeyBinding::new(key, CopyImage, context),
        Command::SetWallpaper => KeyBinding::new(key, SetWallpaper, context),
        Command::FollowThemeWallpaper => KeyBinding::new(key, FollowThemeWallpaper, context),
        Command::PinLockScreen => KeyBinding::new(key, PinLockScreen, context),
        Command::FollowDesktopWallpaper => KeyBinding::new(key, FollowDesktopWallpaper, context),
        Command::CreateTheme => KeyBinding::new(key, CreateTheme, context),
        Command::CopyPageText => KeyBinding::new(key, CopyPageText, context),
        Command::SelectAll => KeyBinding::new(key, SelectAll, context),
        Command::SelectLeft => KeyBinding::new(key, SelectLeft, context),
        Command::SelectRight => KeyBinding::new(key, SelectRight, context),
        Command::SelectUp => KeyBinding::new(key, SelectUp, context),
        Command::SelectDown => KeyBinding::new(key, SelectDown, context),
        Command::NextMatch => KeyBinding::new(key, NextMatch, context),
        Command::PreviousMatch => KeyBinding::new(key, PreviousMatch, context),
        Command::Confirm => KeyBinding::new(key, Confirm, context),
        Command::Dismiss => KeyBinding::new(key, Dismiss, context),
        Command::ToggleChrome => KeyBinding::new(key, ToggleChrome, context),
        Command::ToggleFullscreen => KeyBinding::new(key, ToggleFullscreen, context),
        Command::Shortcuts => KeyBinding::new(key, Shortcuts, context),
        Command::TogglePlayback => KeyBinding::new(key, TogglePlayback, context),
        Command::NextFrame => KeyBinding::new(key, NextFrame, context),
        Command::PreviousFrame => KeyBinding::new(key, PreviousFrame, context),
        Command::ToggleGrid => KeyBinding::new(key, ToggleGrid, context),
        Command::Delete => KeyBinding::new(key, Delete, context),
        Command::Undo => KeyBinding::new(key, Undo, context),
        Command::Compare => KeyBinding::new(key, Compare, context),
        Command::Hold => KeyBinding::new(key, Hold, context),
        Command::ComparePrevious => KeyBinding::new(key, ComparePrevious, context),
        Command::PreviousFile => KeyBinding::new(key, PreviousFile, context),
        Command::NextFile => KeyBinding::new(key, NextFile, context),
        Command::SmallPrevious => KeyBinding::new(key, SmallPrevious, context),
        Command::SmallNext => KeyBinding::new(key, SmallNext, context),
        Command::ChapterPrevious => KeyBinding::new(key, ChapterPrevious, context),
        Command::ChapterNext => KeyBinding::new(key, ChapterNext, context),
        Command::SpeedDown => KeyBinding::new(key, SpeedDown, context),
        Command::SpeedUp => KeyBinding::new(key, SpeedUp, context),
        Command::SpeedReset => KeyBinding::new(key, SpeedReset, context),
        Command::ToggleLoop => KeyBinding::new(key, ToggleLoop, context),
        Command::VolumeUp => KeyBinding::new(key, VolumeUp, context),
        Command::VolumeDown => KeyBinding::new(key, VolumeDown, context),
        Command::FocusSlider => KeyBinding::new(key, FocusSlider, context),
        Command::ToggleMute => KeyBinding::new(key, ToggleMute, context),
        Command::CycleSubtitle => KeyBinding::new(key, CycleSubtitle, context),
        Command::CycleAudio => KeyBinding::new(key, CycleAudio, context),
        Command::PlayNext => KeyBinding::new(key, PlayNext, context),
        Command::SeekTenth => KeyBinding::new(key, SeekTenth(key.as_bytes()[0] - b'0'), context),
        Command::OpenTile => KeyBinding::new(key, OpenTile, context),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Keystroke;
    use std::collections::BTreeMap;

    fn plain_typing(key: &'static str) -> bool {
        let stroke = Keystroke::parse(key).unwrap();
        let modified = stroke.modifiers.control || stroke.modifiers.alt || stroke.modifiers.platform;
        !modified && (stroke.key.chars().count() == 1 || matches!(stroke.key.as_str(), "space" | "tab"))
    }

    fn sheet_label(key: &str) -> String {
        match key {
            "f6" => "F6".into(),
            "tab" => "Tab".into(),
            "space" => "Space".into(),
            "escape" => "Esc".into(),
            "home" => "Home".into(),
            "end" => "End".into(),
            "shift-r" => "Shift+R".into(),
            "shift-left" => "Shift+Left".into(),
            "shift-right" => "Shift+Right".into(),
            "pageup" => "Page Up".into(),
            "pagedown" => "Page Down".into(),
            "up" => "Up".into(),
            "down" => "Down".into(),
            "backspace" => "Backspace".into(),
            "enter" => "Enter".into(),
            single if single.chars().count() == 1 => single.to_uppercase(),
            other => other.into(),
        }
    }

    #[test]
    fn every_key_parses_and_binds() {
        let count: usize = SHORTCUTS.iter().map(|shortcut| shortcut.keys.len()).sum();
        assert_eq!(bindings().len(), count);
    }

    #[test]
    fn a_key_means_one_thing_in_each_context() {
        let mut seen = BTreeMap::new();
        for shortcut in SHORTCUTS {
            for key in shortcut.keys {
                let stroke = Keystroke::parse(key).unwrap();
                let slot = (format!("{:?}", stroke.modifiers), stroke.key, shortcut.context);
                if let Some(other) = seen.insert(slot, shortcut.command) {
                    assert_eq!(other, shortcut.command, "{key} in {} is bound twice", shortcut.context);
                }
            }
        }
    }

    #[test]
    fn single_keys_act_only_on_the_canvas_outside_text() {
        for shortcut in SHORTCUTS {
            for key in shortcut.keys {
                if plain_typing(key) {
                    assert!(
                        shortcut.context.starts_with(CANVAS)
                            && shortcut.context.contains("!Input")
                            && shortcut.context.contains("!Signing")
                            && shortcut.context.contains("!ViewerMarkup"),
                        "{key} would take typing from a field"
                    );
                }
            }
        }
        assert!(ON_CANVAS.starts_with(CANVAS));
    }

    #[test]
    fn the_sheet_lists_every_single_key() {
        let shown = SHORTCUTS
            .iter()
            .filter_map(|shortcut| shortcut.row.map(|(keys, _)| keys))
            .collect::<Vec<_>>();
        for shortcut in SHORTCUTS.iter().filter(|shortcut| shortcut.context.starts_with(CANVAS)) {
            for key in shortcut.keys {
                if shortcut.command == Command::SeekTenth {
                    assert!(shown.contains(&"0–9"));
                    continue;
                }
                let label = sheet_label(key);
                assert!(
                    shown
                        .iter()
                        .any(|keys| keys.split(" / ").any(|part| part.split(" or ").any(|k| k == label))),
                    "{key} is missing from the sheet"
                );
            }
        }
        let rows = rows().map(|(_, does)| does).collect::<Vec<_>>();
        let mut unique = rows.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), rows.len(), "each row describes a different act");
    }
}
