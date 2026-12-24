// SPDX-License-Identifier: MIT
#[cfg(feature = "ui")]
mod ui;
use crowbar_protocol::launcher::linked_theme;
use std::{ffi::OsString, path::PathBuf, process::ExitCode};

#[derive(Debug, PartialEq)]
enum Open {
    Theme(String),
    Picture(PathBuf),
}

impl Open {
    fn parse(target: &OsString) -> Option<Self> {
        if let Some(id) = target.to_str().and_then(linked_theme) {
            return Some(Self::Theme(id.to_owned()));
        }
        let path = crowbar_fs::parse_file_uri(target)
            .ok()?
            .unwrap_or_else(|| target.into());
        path.is_absolute().then_some(Self::Picture(path))
    }
}

enum Launch {
    Editor(Option<Open>),
    Command(Vec<String>),
}

const OPEN_USAGE: &str =
    "Open one theme by its crowbar-theme-studio:// link or one local picture by its absolute path.";

fn launch(args: Vec<OsString>) -> Result<Launch, &'static str> {
    match args.as_slice() {
        [] => Ok(Launch::Editor(None)),
        [flag] if flag == "--open" => Ok(Launch::Editor(None)),
        [flag, target] if flag == "--open" => Open::parse(target)
            .map(|open| Launch::Editor(Some(open)))
            .ok_or(OPEN_USAGE),
        [flag, ..] if flag == "--open" => Err(OPEN_USAGE),
        _ => args
            .into_iter()
            .map(|arg| arg.into_string().map_err(|_| "Use UTF-8 text for commands."))
            .collect::<Result<_, _>>()
            .map(Launch::Command),
    }
}

fn command(args: &[String]) -> Result<String, String> {
    match args.first().map(String::as_str) {
        Some("--version") => Ok(format!("crowbaros-theme-studio {}", env!("CARGO_PKG_VERSION"))),
        Some("--review-themes") => crowbaros_theme_studio::review_command(args),
        _ => crowbar_theme::ThemeStore::for_user().and_then(|store| crowbaros_theme_studio::command(args, &store)),
    }
}

fn main() -> ExitCode {
    let result = match launch(std::env::args_os().skip(1).collect()) {
        Ok(Launch::Editor(open)) => {
            #[cfg(feature = "ui")]
            return ui::run(open);
            #[cfg(not(feature = "ui"))]
            {
                eprintln!("This build supports headless commands only.");
                return if open.is_some() {
                    ExitCode::FAILURE
                } else {
                    ExitCode::SUCCESS
                };
            }
        }
        Ok(Launch::Command(args)) => command(&args),
        Err(error) => Err(error.to_owned()),
    };
    match result {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::launcher::theme_link;
    use std::os::unix::ffi::OsStringExt;

    #[test]
    fn the_desktop_entry_opens_one_theme_or_one_local_picture_and_keeps_the_plain_launch() {
        assert!(
            include_str!("../packaging/com.crowbaros.ThemeStudio.desktop")
                .lines()
                .any(|line| line == "Exec=/usr/local/bin/crowbaros-theme-studio --open %u")
        );
        for args in [vec![], vec![OsString::from("--open")]] {
            assert!(matches!(launch(args), Ok(Launch::Editor(None))));
        }
        let raw = OsString::from_vec(b"/pics/cloud-\xff.png".to_vec());
        for (target, expected) in [
            (theme_link("nord").into(), Open::Theme("nord".into())),
            (
                "/pictures/- blue.png".into(),
                Open::Picture("/pictures/- blue.png".into()),
            ),
            (raw.clone(), Open::Picture(raw.clone().into())),
            (
                "file:///pictures/-%20blue%231.png".into(),
                Open::Picture("/pictures/- blue#1.png".into()),
            ),
            ("file:///pics/cloud-%FF.png".into(), Open::Picture(raw.into())),
        ] {
            let Ok(Launch::Editor(Some(open))) = launch(vec!["--open".into(), target]) else {
                panic!("{expected:?}");
            };
            assert_eq!(open, expected);
        }
        for refused in [
            "https://example.org/lake.png",
            "file://example.org/lake.png",
            "lake.png",
            "nord",
            "crowbar-theme-studio://",
            "crowbar-theme-studio://../nord",
        ] {
            assert!(launch(vec!["--open".into(), refused.into()]).is_err(), "{refused}");
        }
        assert!(launch(vec!["--open".into(), "/one".into(), "/two".into()]).is_err());
        for flag in ["--version", "--review-themes", "--list-themes", "--extract"] {
            assert!(matches!(launch(vec![flag.into()]), Ok(Launch::Command(args)) if args == [flag]));
        }
    }
}
