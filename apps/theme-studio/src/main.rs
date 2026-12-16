// SPDX-License-Identifier: MIT
#[cfg(feature = "ui")]
mod ui;
use std::{ffi::OsString, path::PathBuf, process::ExitCode};

enum Launch {
    Editor(Option<PathBuf>),
    Command(Vec<String>),
}

fn launch(args: Vec<OsString>) -> Result<Launch, &'static str> {
    match args.as_slice() {
        [] => Ok(Launch::Editor(None)),
        [flag] if flag == "--open" => Ok(Launch::Editor(None)),
        [flag, path] if flag == "--open" && std::path::Path::new(path).is_absolute() => {
            Ok(Launch::Editor(Some(path.into())))
        }
        [flag, ..] if flag == "--open" => Err("Choose one local picture with an absolute path."),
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
        Ok(Launch::Editor(picture)) => {
            #[cfg(feature = "ui")]
            return ui::run(picture);
            #[cfg(not(feature = "ui"))]
            {
                eprintln!("This build supports headless commands only.");
                return if picture.is_some() {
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
    use std::os::unix::ffi::OsStringExt;

    #[test]
    fn desktop_entry_accepts_one_local_picture_and_keeps_the_plain_launch() {
        assert!(
            include_str!("../packaging/com.crowbaros.ThemeStudio.desktop")
                .lines()
                .any(|line| line == "Exec=/usr/local/bin/crowbaros-theme-studio --open %f")
        );
        for args in [vec![], vec![OsString::from("--open")]] {
            assert!(matches!(launch(args), Ok(Launch::Editor(None))));
        }
        for file in [
            OsString::from("/pictures/- blue.png"),
            OsString::from_vec(b"/pics/cloud-\xff.png".to_vec()),
        ] {
            let input = vec![OsString::from("--open"), file.clone()];
            assert!(matches!(launch(input), Ok(Launch::Editor(Some(path))) if path.as_os_str() == file));
        }
        assert!(launch(vec!["--open".into(), "https://example.org/lake.png".into()]).is_err());
        assert!(launch(vec!["--open".into(), "/one".into(), "/two".into()]).is_err());
        for flag in ["--version", "--review-themes", "--list-themes", "--extract"] {
            assert!(matches!(launch(vec![flag.into()]), Ok(Launch::Command(args)) if args == [flag]));
        }
    }
}
