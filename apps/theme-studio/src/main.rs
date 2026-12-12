// SPDX-License-Identifier: MIT
#[cfg(feature = "ui")]
mod ui;
fn main() -> std::process::ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--version") {
        println!("crowbaros-theme-studio {}", env!("CARGO_PKG_VERSION"));
        return std::process::ExitCode::SUCCESS;
    }
    if args == ["--review-themes"] {
        println!("{}", crowbaros_theme_studio::review_report());
        return std::process::ExitCode::SUCCESS;
    }
    if !args.is_empty() {
        let result =
            crowbar_theme::ThemeStore::for_user().and_then(|store| crowbaros_theme_studio::command(&args, &store));
        return match result {
            Ok(text) => {
                println!("{text}");
                std::process::ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("{error}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    #[cfg(feature = "ui")]
    {
        ui::run()
    }
    #[cfg(not(feature = "ui"))]
    {
        eprintln!("This build supports headless commands only.");
        std::process::ExitCode::SUCCESS
    }
}
