// SPDX-License-Identifier: MIT
mod app;
mod app_icon;
mod cache;
mod controller;
mod focus;
mod fs_model;
mod launcher;
mod layout;
mod photo;
mod picker;
mod save;
mod state;
mod transfer;
#[cfg(test)]
mod tree_tests;
mod views;

pub(crate) use app::FilesApp;
use crowbar_actions::watch::TimeFormatWatcher;
use crowbar_protocol::picker::{PICK, Picker};
use crowbar_ui::{bind_text_input_keys, bootstrap_app};
use gpui::{
    App, AppContext, Bounds, KeyBinding, TitlebarOptions, WindowBounds, WindowKind, WindowOptions, actions, px, size,
};
use state::SavedState;
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

actions!(
    files,
    [
        MoveUp,
        MoveDown,
        MoveLeft,
        MoveRight,
        SelectFirst,
        SelectLast,
        OpenSelected,
        AcceptPicker,
        SelectAllForPicker,
        QuickPreview,
        GoUp,
        GoBack,
        GoForward,
        ViewColumns,
        ViewList,
        ViewGrid,
        FocusPath,
        FocusSearch,
        CopyItem,
        CopyFullPath,
        CutItem,
        PasteItem,
        DuplicateItem,
        CompressItem,
        ChooseZip,
        ChooseTar,
        ExtendUp,
        ExtendDown,
        ExtractItem,
        CancelArchive,
        RenameItem,
        TrashItem,
        DeletePermanent,
        NewFolder,
        TogglePin,
        CreateTheme,
        PinWallpaper,
        FollowThemeWallpaper,
        ToggleHidden,
        ToggleInspector,
        ToggleSplit,
        SwitchPane,
        OpenTerminal,
        AskAgent,
        SendToDevice,
        OpenContextMenu,
        ToggleHelp,
        Refresh,
        CancelOverlay,
        Quit,
    ]
);

enum CliAction {
    ExitOk,
    Pick(Picker),
    Launch(PathBuf),
    Open(PathBuf),
}

fn reveal_requested(value: Option<&OsStr>) -> bool {
    value == Some(OsStr::new("1"))
}

fn parse_cli(args: &[OsString], home: &Path, reveal: bool) -> Result<CliAction, String> {
    match args {
        [flag] if flag == PICK => serde_json::from_reader(std::io::stdin().lock())
            .map(CliAction::Pick)
            .map_err(|e| e.to_string()),
        [flag, tail @ ..]
            if flag == "--open" && tail.len() <= 1 && tail.first().is_none_or(|p| !p.as_bytes().starts_with(b"-")) =>
        {
            match parse_cli(tail, home, reveal)? {
                CliAction::Launch(path) if reveal => Ok(CliAction::Launch(path)),
                CliAction::Launch(path) => Ok(CliAction::Open(path)),
                _ => Err("Expected a path or file URI.".into()),
            }
        }
        [] => Ok(CliAction::Launch(home.to_path_buf())),
        [arg] if *arg == "--version" || *arg == "-V" => {
            println!("crowbaros-files {} (GPUI 0.3.15; Wayland)", env!("CARGO_PKG_VERSION"));
            Ok(CliAction::ExitOk)
        }
        [arg] if *arg == "--help" || *arg == "-h" => {
            println!("Usage: crowbaros-files [--version] [PATH|file://URI]");
            Ok(CliAction::ExitOk)
        }
        [arg] if !arg.as_bytes().starts_with(b"-") => {
            let cwd = std::env::current_dir().unwrap_or_else(|_| home.to_path_buf());
            if let Some(uri_path) = crowbar_fs::parse_file_uri_lenient(arg) {
                return Ok(CliAction::Launch(fs_model::normalize_path(&uri_path)));
            }
            // A path is taken as given, byte for byte, spaces and all.
            Ok(CliAction::Launch(fs_model::normalize_path(&cwd.join(arg))))
        }
        _ => Err("Usage: crowbaros-files [--version] [PATH]".into()),
    }
}

/// Files' own keys. Escape is a way out of every context the root can be in: a binding here, or
/// the root's key listener while the toolbar or sidebar has the keyboard.
fn key_bindings(picking: bool) -> Vec<KeyBinding> {
    let mut keys = vec![
        KeyBinding::new("up", MoveUp, Some("FilesBrowser")),
        KeyBinding::new("down", MoveDown, Some("FilesBrowser")),
        KeyBinding::new("left", MoveLeft, Some("FilesBrowser")),
        KeyBinding::new("right", MoveRight, Some("FilesBrowser")),
        KeyBinding::new("home", SelectFirst, Some("FilesBrowser")),
        KeyBinding::new("end", SelectLast, Some("FilesBrowser")),
        KeyBinding::new("enter", OpenSelected, Some("FilesBrowser")),
        KeyBinding::new("space", QuickPreview, Some("FilesBrowser")),
        KeyBinding::new("backspace", GoUp, Some("FilesBrowser")),
        KeyBinding::new("alt-left", GoBack, Some("FilesBrowser")),
        KeyBinding::new("alt-right", GoForward, Some("FilesBrowser")),
        KeyBinding::new("ctrl-1", ViewColumns, Some("FilesBrowser")),
        KeyBinding::new("ctrl-2", ViewList, Some("FilesBrowser")),
        KeyBinding::new("ctrl-3", ViewGrid, Some("FilesBrowser")),
        KeyBinding::new("ctrl-l", FocusPath, Some("FilesBrowser")),
        KeyBinding::new("ctrl-l", FocusPath, Some("FilesNavigation")),
        KeyBinding::new("ctrl-q", Quit, Some("FilesNavigation")),
        KeyBinding::new("/", FocusSearch, Some("FilesBrowser")),
        KeyBinding::new("shift-up", ExtendUp, Some("FilesBrowser")),
        KeyBinding::new("shift-down", ExtendDown, Some("FilesBrowser")),
        KeyBinding::new("ctrl-h", ToggleHidden, Some("FilesBrowser")),
        KeyBinding::new("ctrl-i", ToggleInspector, Some("FilesBrowser")),
        KeyBinding::new("ctrl-alt-n", ToggleSplit, Some("FilesBrowser")),
        KeyBinding::new("tab", SwitchPane, Some("FilesBrowser")),
        KeyBinding::new("f5", Refresh, Some("FilesBrowser")),
        KeyBinding::new("ctrl-r", Refresh, Some("FilesBrowser")),
        KeyBinding::new("escape", CancelOverlay, Some("FilesBrowser")),
        KeyBinding::new("ctrl-q", Quit, Some("FilesBrowser")),
        KeyBinding::new("escape", CancelOverlay, Some("FilesOverlay")),
        KeyBinding::new("escape", CancelOverlay, Some("FilesPrompting")),
        KeyBinding::new("ctrl-q", Quit, Some("FilesPrompting")),
        KeyBinding::new("space", QuickPreview, Some("FilesOverlay && !FilesChoices")),
        KeyBinding::new("ctrl-q", Quit, Some("FilesOverlay")),
    ];
    if picking {
        keys.extend([
            KeyBinding::new("ctrl-enter", AcceptPicker, Some("FilesBrowser")),
            KeyBinding::new("ctrl-a", SelectAllForPicker, Some("FilesBrowser")),
            KeyBinding::new("tab", SwitchPane, Some("FilesNaming")),
            KeyBinding::new("ctrl-l", FocusPath, Some("FilesNaming")),
            KeyBinding::new("ctrl-enter", AcceptPicker, Some("FilesNaming")),
            KeyBinding::new("ctrl-q", Quit, Some("FilesNaming")),
        ]);
    } else {
        keys.extend([
            KeyBinding::new("ctrl-c", CopyItem, Some("FilesBrowser")),
            KeyBinding::new("ctrl-alt-c", CopyFullPath, Some("FilesBrowser")),
            KeyBinding::new("ctrl-x", CutItem, Some("FilesBrowser")),
            KeyBinding::new("ctrl-v", PasteItem, Some("FilesBrowser")),
            KeyBinding::new("z", ChooseZip, Some("FilesOverlay")),
            KeyBinding::new("t", ChooseTar, Some("FilesOverlay")),
            KeyBinding::new("ctrl-shift-c", CompressItem, Some("FilesBrowser")),
            KeyBinding::new("ctrl-shift-e", ExtractItem, Some("FilesBrowser")),
            KeyBinding::new("ctrl-escape", CancelArchive, Some("FilesBrowser")),
            KeyBinding::new("ctrl-d", DuplicateItem, Some("FilesBrowser")),
            KeyBinding::new("f2", RenameItem, Some("FilesBrowser")),
            KeyBinding::new("delete", TrashItem, Some("FilesBrowser")),
            KeyBinding::new("shift-delete", DeletePermanent, Some("FilesBrowser")),
            KeyBinding::new("ctrl-shift-n", NewFolder, Some("FilesBrowser")),
            KeyBinding::new("ctrl-p", TogglePin, Some("FilesBrowser")),
            KeyBinding::new("ctrl-shift-p", CreateTheme, Some("FilesBrowser")),
            KeyBinding::new("ctrl-shift-p", CreateTheme, Some("FilesOverlay")),
            KeyBinding::new("ctrl-shift-w", PinWallpaper, Some("FilesBrowser")),
            KeyBinding::new("ctrl-alt-w", FollowThemeWallpaper, Some("FilesBrowser")),
            KeyBinding::new("ctrl-shift-t", OpenTerminal, Some("FilesBrowser")),
            KeyBinding::new("ctrl-shift-a", AskAgent, Some("FilesBrowser")),
            KeyBinding::new("ctrl-shift-s", SendToDevice, Some("FilesBrowser")),
            KeyBinding::new("alt-enter", OpenContextMenu, Some("FilesBrowser")),
            KeyBinding::new("?", ToggleHelp, Some("FilesBrowser")),
            KeyBinding::new("?", ToggleHelp, Some("FilesOverlay")),
        ]);
    }
    keys
}

/// Browser keys apply only while nothing else has the keyboard: while a prompt is open they would
/// eat typed characters, and while an overlay is open they would act on a selection it hides.
pub(crate) fn root_key_context(prompt_open: bool, overlay_open: bool) -> &'static str {
    if prompt_open {
        "FilesPrompting"
    } else if overlay_open {
        "FilesOverlay"
    } else {
        "FilesBrowser"
    }
}

fn main() -> std::process::ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let home = fs_model::home_dir();
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let reveal = reveal_requested(std::env::var_os(crowbar_protocol::launcher::FILES_REVEAL_ENV).as_deref());
    let (initial_dir, open_archive, mut picker) = match parse_cli(&args, &home, reveal) {
        Ok(CliAction::ExitOk) => return std::process::ExitCode::SUCCESS,
        Ok(CliAction::Launch(path)) => (path, false, None),
        Ok(CliAction::Open(path)) => (path, true, None),
        Ok(CliAction::Pick(mut spec)) => {
            let dir = spec
                .folder
                .take()
                .map(|bytes| PathBuf::from(OsString::from_vec(bytes)))
                .filter(|dir| dir.is_absolute())
                .unwrap_or(home);
            (dir, false, Some(spec))
        }
        Err(e) => {
            eprintln!("Files: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };

    let saved = SavedState::load();

    let app = gpui_platform::application();
    app.run(crowbar_ui::with_user_theme(move |cx: &mut App| {
        bootstrap_app(cx);
        crowbar_ui::time_format::follow(cx, |updates| {
            TimeFormatWatcher::for_user(move |format| updates.force_send(format).is_ok()).ok()
        });

        bind_text_input_keys(cx);
        cx.bind_keys(key_bindings(picker.is_some()));

        let parent = picker.as_mut().and_then(|spec| spec.wayland_parent.take());
        let dimensions = if picker.is_some() {
            size(px(880.), px(560.))
        } else {
            size(px(1160.), px(740.))
        };
        let bounds = Bounds::centered(None, dimensions, cx);
        let picking = picker.is_some();
        let display = cx.primary_display().or_else(|| match cx.displays().as_slice() {
            [only] => Some(only.clone()),
            _ => None,
        });
        let placement = match display.filter(|_| picking).map(|d| d.visible_bounds().size) {
            Some(room) if room.height < px(300.) => WindowBounds::Fullscreen(bounds),
            Some(room) if room.width < dimensions.width || room.height < dimensions.height + px(96.) => {
                WindowBounds::Maximized(bounds)
            }
            _ => WindowBounds::Windowed(bounds),
        };
        #[expect(clippy::expect_used, reason = "startup window creation cannot recover on failure")]
        cx.open_window(
            WindowOptions {
                window_bounds: Some(placement),
                kind: if parent.is_some() {
                    WindowKind::Dialog
                } else {
                    WindowKind::Normal
                },
                window_min_size: Some(if picking {
                    size(px(210.), px(128.))
                } else {
                    size(px(780.), px(520.))
                }),
                titlebar: Some(TitlebarOptions {
                    title: Some("Files".into()),
                    ..Default::default()
                }),
                app_id: Some("com.crowbaros.Files".into()),
                ..Default::default()
            },
            |w, cx| {
                if let Some(handle) = parent
                    && !w.set_wayland_parent(&handle)
                {
                    cx.quit();
                }
                let entity = cx.new(|cx| FilesApp::new(initial_dir, open_archive, picker, saved, w, cx));
                let weak = entity.downgrade();
                w.on_window_should_close(cx, move |_window, cx| {
                    weak.update(cx, FilesApp::request_window_close).unwrap_or(true)
                });
                entity
            },
        )
        .expect("open Files window");
    }));
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_steps_by_the_columns_its_pane_shows() {
        assert_eq!(layout::grid_columns(28. + 124.), 1);
        assert_eq!(layout::grid_columns(28. + 124. * 2. + 10.), 2);
        assert_eq!(layout::grid_columns(28. + 124. * 2. + 10. - 1.), 1);
        assert_eq!(layout::grid_columns(28. + 124. * 4. + 30.), 4);
        assert_eq!(layout::grid_columns(28. + 124. * 7. + 60.), 7);
        assert_eq!(layout::grid_columns(0.), 1);
        assert_eq!(layout::grid_columns(60.), 1);
    }

    #[test]
    fn picture_shortcuts_belong_to_the_browser_and_stay_out_of_pickers() {
        for picking in [false, true] {
            for key in ["ctrl-shift-w", "ctrl-alt-w", "ctrl-shift-p"] {
                assert_eq!(
                    key_bindings(picking).iter().any(|binding| binding
                        .predicate()
                        .is_some_and(|p| p.to_string() == "FilesBrowser")
                        && binding.keystrokes()[0].unparse(gpui::OperatingSystem::Linux) == key),
                    !picking
                );
            }
        }
    }

    #[test]
    fn picker_can_confirm_a_folder_without_navigating_into_it() {
        for picking in [false, true] {
            assert_eq!(
                key_bindings(picking).iter().any(|binding| {
                    binding.action().partial_eq(&AcceptPicker)
                        && binding.predicate().is_some_and(|p| p.to_string() == "FilesBrowser")
                        && binding.keystrokes()[0].unparse(gpui::OperatingSystem::Linux) == "ctrl-enter"
                }),
                picking
            );
        }
    }

    #[test]
    fn every_root_context_has_a_way_out() {
        for bindings in [key_bindings(false), key_bindings(true)] {
            for (prompt, overlay) in [(false, false), (true, false), (false, true)] {
                let context = root_key_context(prompt, overlay);
                assert!(
                    bindings.iter().any(|b| {
                        b.predicate().is_some_and(|p| p.to_string() == context)
                            && b.keystrokes()
                                .iter()
                                .map(|k| k.unparse(gpui::OperatingSystem::Linux))
                                .collect::<Vec<_>>()
                                == ["escape"]
                    }),
                    "{context} has no Escape"
                );
            }
        }
    }

    #[test]
    fn browser_keys_stand_down_while_a_prompt_or_overlay_is_open() {
        assert_eq!(root_key_context(false, false), "FilesBrowser");
        assert_eq!(root_key_context(true, false), "FilesPrompting");
        assert_eq!(root_key_context(true, true), "FilesPrompting");
        assert_eq!(root_key_context(false, true), "FilesOverlay");
    }

    #[test]
    fn only_an_explicit_request_to_select_a_file_changes_how_it_opens() {
        assert!(reveal_requested(Some(OsStr::new("1"))));
        for setting in [None, Some("0"), Some(""), Some("false")] {
            assert!(!reveal_requested(setting.map(OsStr::new)));
        }
    }

    #[test]
    fn showing_an_archive_selects_it_without_extracting_it() {
        let home = Path::new("/home/alex");
        let args = ["--open".into(), "file:///tmp/two%20words.zip".into()];
        let archive = Path::new("/tmp/two words.zip");
        assert!(matches!(parse_cli(&args, home, true).unwrap(), CliAction::Launch(path) if path == archive));
        assert!(matches!(parse_cli(&args, home, false).unwrap(), CliAction::Open(path) if path == archive));
    }

    #[test]
    fn cli_parses_version_and_paths() {
        let home = Path::new("/home/crowbar");
        assert!(matches!(
            parse_cli(&[], home, false).unwrap(),
            CliAction::Launch(p) if p == home
        ));
        assert!(matches!(
            parse_cli(&["--version".into()], home, false).unwrap(),
            CliAction::ExitOk
        ));
        assert!(matches!(
            parse_cli(&["file:///tmp/demo".into()], home, false).unwrap(),
            CliAction::Launch(p) if p == Path::new("/tmp/demo")
        ));
        assert!(parse_cli(&["--bogus".into()], home, false).is_err());

        use std::os::unix::ffi::OsStringExt;
        let odd = OsString::from_vec(b"/tmp/caf\xe9 ".to_vec());
        assert!(matches!(
            parse_cli(&[odd], home, false).unwrap(),
            CliAction::Launch(p) if p.as_os_str().as_bytes() == b"/tmp/caf\xe9 "
        ));
    }

    #[test]
    fn interface_and_technical_data_follow_their_own_font_roles() {
        let ui_files: [(&str, &str); 10] = [
            ("app.rs", include_str!("app.rs")),
            ("views/mod.rs", include_str!("views/mod.rs")),
            ("views/header.rs", include_str!("views/header.rs")),
            ("views/sidebar.rs", include_str!("views/sidebar.rs")),
            ("views/panes.rs", include_str!("views/panes.rs")),
            ("views/inspector.rs", include_str!("views/inspector.rs")),
            ("views/overlays.rs", include_str!("views/overlays.rs")),
            ("views/menu.rs", include_str!("views/menu.rs")),
            ("views/folder_menu.rs", include_str!("views/folder_menu.rs")),
            ("views/open_with.rs", include_str!("views/open_with.rs")),
        ];

        let mut mono_sites = 0usize;
        for (name, code) in ui_files {
            assert!(
                !code.contains(".font_family(") && !code.contains("FONT_MONO") && !code.contains("FONT_UI"),
                "{name} must use the resolved font for each role"
            );
            assert!(
                !code.contains(".px(10.")
                    && !code.contains(".text_size(px(10.")
                    && !code.contains(".text_size(px(10))"),
                "{name} copy must not drop below DESIGN.md technical size (11px)"
            );
            mono_sites += code.matches(".mono.font()").count() + code.matches(".set_monospace(is_path)").count();
        }

        assert_eq!(
            mono_sites, 13,
            "expected monospace only on prompts, paths, metadata, shortcuts and previews"
        );
        assert!(
            ui_files[0].1.contains(".font(p.interface.font())") && ui_files[0].1.contains("watch_user_palette("),
            "the root must follow the live interface font"
        );
    }

    #[test]
    fn views_and_render_perform_no_disk_io_or_process_spawning() {
        let view_files: [(&str, &str); 9] = [
            ("views/mod.rs", include_str!("views/mod.rs")),
            ("views/header.rs", include_str!("views/header.rs")),
            ("views/sidebar.rs", include_str!("views/sidebar.rs")),
            ("views/panes.rs", include_str!("views/panes.rs")),
            ("views/inspector.rs", include_str!("views/inspector.rs")),
            ("views/overlays.rs", include_str!("views/overlays.rs")),
            ("views/menu.rs", include_str!("views/menu.rs")),
            ("views/folder_menu.rs", include_str!("views/folder_menu.rs")),
            ("views/open_with.rs", include_str!("views/open_with.rs")),
        ];
        let forbidden = [
            "std::fs",
            "fs::",
            ".is_dir()",
            ".is_file()",
            ".exists()",
            "metadata(",
            "canonicalize(",
            "read_directory",
            "still_image_size",
            "probe_image",
            "read_text_preview",
            "read_recents",
            "read_trash",
            "search_below",
            "home_folders",
            "drives(",
            "item_identity",
            "normalize_path",
            "fs_model::copy_entry",
            "fs_model::Moves",
            "fs_model::rename_entry",
            "delete_permanently",
            "move_to_trash",
            "restore_from_trash",
            "Command::new",
        ];
        for (name, code) in view_files {
            for pat in forbidden {
                assert!(
                    !code.contains(pat),
                    "{name} must not perform disk I/O or spawn processes ({pat})"
                );
            }
        }
        let app_code = include_str!("app.rs");
        for pat in forbidden {
            assert!(
                !app_code.contains(pat),
                "FilesApp/Render in app.rs must delegate disk I/O and process spawning to background jobs ({pat})"
            );
        }
    }

    #[test]
    fn parse_cli_decodes_non_utf8_file_uris_byte_for_byte() {
        use std::os::unix::ffi::OsStringExt;
        let raw = OsString::from_vec(b"file://laptop/tmp/dir-\xff-%20".to_vec());
        let action = parse_cli(&[raw], Path::new("/home/alex"), false).unwrap();
        match action {
            CliAction::Launch(path) => {
                assert_eq!(path.as_os_str().as_bytes(), b"/tmp/dir-\xff- ");
            }
            _ => panic!("expected Launch"),
        }
    }
}
