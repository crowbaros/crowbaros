//! The person's default terminal and web browser, for the shell's Super+Enter
//! and Super+Shift+Enter: the shell cannot read the person's `mimeapps.list` or their own launcher entries, so the launcher service
//! finds the entry to start.

use crate::sys::Account;
pub(super) use actions_apps::FolderApps as Places;
use crowbar_actions::apps as actions_apps;
use std::path::PathBuf;

pub(super) fn for_person(person: &Account) -> Places {
    Places {
        home: person.dir.clone(),
        uid: person.uid,
        system_applications: vec!["/usr/local/share/applications".into(), "/usr/share/applications".into()],
        system_mimeapps: actions_apps::SYSTEM_MIMEAPPS.into(),
    }
}

pub(super) fn entry(places: &Places, path: &str) -> Result<PathBuf, String> {
    places.terminal(
        path.as_ref(),
        &crate::app::system_locale(std::path::Path::new(crate::app::LOCALE)),
    )
}

pub(super) fn browser(places: &Places, path: &str) -> Result<actions_apps::DesktopEntry, String> {
    places.browser(
        path.as_ref(),
        &crate::app::system_locale(std::path::Path::new(crate::app::LOCALE)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    const GHOSTTY: &str = "com.mitchellh.ghostty.desktop";

    struct Machine {
        home: TempDir,
        system: TempDir,
    }

    impl Machine {
        fn new() -> Self {
            let machine = Self {
                home: TempDir::new().unwrap(),
                system: TempDir::new().unwrap(),
            };
            std::fs::create_dir_all(machine.system_applications()).unwrap();
            machine.install(actions_apps::FALLBACK_TERMINAL, "Foot");
            machine
        }

        fn system_applications(&self) -> PathBuf {
            self.system.path().join("applications")
        }

        fn places(&self) -> Places {
            Places {
                home: self.home.path().into(),
                uid: crate::sys::uid(),
                system_applications: vec![self.system_applications()],
                system_mimeapps: self.system.path().join("mimeapps.list"),
            }
        }

        fn install(&self, id: &str, name: &str) -> PathBuf {
            let entry = self.system_applications().join(id);
            std::fs::write(
                &entry,
                format!(
                    "[Desktop Entry]\nType=Application\nName={name}\nExec={name}\nCategories=System;TerminalEmulator;\n"
                ),
            )
            .unwrap();
            entry
        }

        fn choose(&self, id: &str) {
            let config = self.home.path().join(".config");
            std::fs::create_dir_all(&config).unwrap();
            std::fs::write(
                config.join("mimeapps.list"),
                format!("[Default Applications]\n{}={id}\n", actions_apps::TERMINAL_HANDLER),
            )
            .unwrap();
        }

        fn foot(&self) -> PathBuf {
            self.system_applications().join(actions_apps::FALLBACK_TERMINAL)
        }
    }

    #[test]
    fn the_terminal_the_person_chose_in_studio_settings_is_started() {
        let machine = Machine::new();
        let ghostty = machine.install(GHOSTTY, "Ghostty");
        machine.choose(GHOSTTY);
        assert_eq!(entry(&machine.places(), "/usr/bin"), Ok(ghostty));
    }

    #[test]
    fn with_no_terminal_chosen_foot_is_started() {
        let machine = Machine::new();
        machine.install(GHOSTTY, "Ghostty");
        assert_eq!(entry(&machine.places(), "/usr/bin"), Ok(machine.foot()));
    }

    #[test]
    fn once_the_chosen_terminal_is_removed_foot_is_started() {
        let machine = Machine::new();
        let ghostty = machine.install(GHOSTTY, "Ghostty");
        machine.choose(GHOSTTY);
        std::fs::remove_file(ghostty).unwrap();
        assert_eq!(entry(&machine.places(), "/usr/bin"), Ok(machine.foot()));
    }

    #[test]
    fn a_terminal_of_the_persons_own_can_be_chosen() {
        let machine = Machine::new();
        let apps = machine.home.path().join(actions_apps::PERSONAL_APPLICATIONS);
        std::fs::create_dir_all(&apps).unwrap();
        let mine = apps.join("my-terminal.desktop");
        std::fs::write(&mine, "[Desktop Entry]\nType=Application\nName=Mine\nExec=mine\n").unwrap();
        machine.choose("my-terminal.desktop");
        assert_eq!(entry(&machine.places(), "/usr/bin"), Ok(mine));
    }

    #[test]
    fn a_mimeapps_list_that_is_a_link_is_not_read() {
        let machine = Machine::new();
        machine.install(GHOSTTY, "Ghostty");
        let elsewhere = machine.system.path().join("elsewhere.list");
        std::fs::write(
            &elsewhere,
            format!("[Default Applications]\n{}={GHOSTTY}\n", actions_apps::TERMINAL_HANDLER),
        )
        .unwrap();
        let config = machine.home.path().join(".config");
        std::fs::create_dir_all(&config).unwrap();
        std::os::unix::fs::symlink(&elsewhere, config.join("mimeapps.list")).unwrap();
        assert_eq!(entry(&machine.places(), "/usr/bin"), Ok(machine.foot()));
    }

    #[test]
    fn foot_hidden_from_the_launcher_is_still_the_fallback() {
        let machine = Machine::new();
        let apps = machine.home.path().join(actions_apps::PERSONAL_APPLICATIONS);
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(
            apps.join(actions_apps::FALLBACK_TERMINAL),
            "[Desktop Entry]\nType=Application\nName=Foot\nExec=foot\nHidden=true\n",
        )
        .unwrap();
        assert_eq!(entry(&machine.places(), "/usr/bin"), Ok(machine.foot()));
    }

    #[test]
    fn the_systems_choice_stands_when_the_person_made_none() {
        let machine = Machine::new();
        let ghostty = machine.install(GHOSTTY, "Ghostty");
        std::fs::write(
            machine.system.path().join("mimeapps.list"),
            format!("[Default Applications]\n{}={GHOSTTY}\n", actions_apps::TERMINAL_HANDLER),
        )
        .unwrap();
        assert_eq!(entry(&machine.places(), "/usr/bin"), Ok(ghostty));
    }

    #[test]
    fn with_no_terminal_installed_the_shell_is_told_so() {
        let machine = Machine::new();
        std::fs::remove_file(machine.foot()).unwrap();
        assert_eq!(
            entry(&machine.places(), "/usr/bin"),
            Err("No terminal is installed".into())
        );
    }
}
