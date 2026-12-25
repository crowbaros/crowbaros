// SPDX-License-Identifier: MIT

use crowbar_actions::{ActionError, ErrorKind, appearance::AppearancePaths};
use std::path::Path;

fn shown(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

fn without_code(message: &str) -> String {
    let words = message
        .split(" (os error ")
        .next()
        .unwrap_or(message)
        .trim_end_matches('.');
    format!("{words}.")
}

pub(super) fn explained(paths: &AppearancePaths, error: ActionError) -> ActionError {
    let message = if error.kind == ErrorKind::PermissionDenied {
        format!(
            "CrowbarOS cannot use {}. Give your account read and write access to that folder, then try again.",
            shown(&paths.refused_folder(), std::env::home_dir().as_deref())
        )
    } else {
        without_code(&error.message)
    };
    ActionError { message, ..error }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_names_the_folder_and_never_a_system_code() {
        let paths = AppearancePaths::in_dir("/home/alice/.config/crowbaros".into(), "/usr/share/themes".into());
        let denied = explained(
            &paths,
            ActionError::permission_denied("Permission denied (os error 13)"),
        );
        assert_eq!(
            denied.message,
            "CrowbarOS cannot use /home/alice/.config/crowbaros. Give your account read and write access to that \
             folder, then try again."
        );
        assert_eq!(denied.kind, ErrorKind::PermissionDenied);
        for (raw, plain) in [
            ("No space left on device (os error 28)", "No space left on device."),
            ("Theme not found.", "Theme not found."),
        ] {
            assert_eq!(explained(&paths, ActionError::io(raw)).message, plain);
        }
        let home = Some(Path::new("/home/alice"));
        assert_eq!(shown(paths.config_dir(), home), "~/.config/crowbaros");
        assert_eq!(shown(Path::new("/srv/settings"), home), "/srv/settings");
    }
}
