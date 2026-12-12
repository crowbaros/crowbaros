// SPDX-License-Identifier: MIT

use super::AppearancePaths;
use std::collections::HashMap;
use zbus::{Message, blocking::Connection, message::Flags, zvariant::Value};

fn reload_message() -> zbus::Result<Message> {
    Message::method_call("/com/mitchellh/ghostty", "Activate")?
        .destination("com.mitchellh.ghostty")?
        .interface("org.gtk.Actions")?
        .with_flags(Flags::NoAutoStart)?
        .with_flags(Flags::NoReplyExpected)?
        .build(&("reload-config", Vec::<Value>::new(), HashMap::<&str, Value>::new()))
}

fn configured(config: &std::path::Path) -> bool {
    config.join("ghostty/config").is_file() || config.join("ghostty/config.ghostty").is_file()
}

pub(super) fn reload(paths: &AppearancePaths) {
    if configured(paths.xdg_config_dir())
        && let Ok(message) = reload_message()
        && let Ok(bus) = Connection::session()
    {
        let _ = bus.send(&message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn either_ghostty_config_name_enables_reload() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("ghostty");
        std::fs::create_dir(&dir).unwrap();
        assert!(!configured(root.path()));
        for name in ["config", "config.ghostty"] {
            let file = dir.join(name);
            std::fs::write(&file, "config-file = ../crowbaros/ghostty.conf").unwrap();
            assert!(configured(root.path()), "{name}");
            std::fs::remove_file(file).unwrap();
        }
    }

    #[test]
    fn reload_targets_the_running_gtk_application_without_starting_it() {
        let message = reload_message().unwrap();
        let header = message.header();
        assert_eq!(header.destination().unwrap().as_str(), "com.mitchellh.ghostty");
        assert_eq!(header.path().unwrap().as_str(), "/com/mitchellh/ghostty");
        assert_eq!(header.interface().unwrap().as_str(), "org.gtk.Actions");
        assert_eq!(header.member().unwrap().as_str(), "Activate");
        let flags = message.primary_header().flags();
        assert!(flags.contains(Flags::NoAutoStart));
        assert!(flags.contains(Flags::NoReplyExpected));
        let body = message.body();
        let (action, args, data): (&str, Vec<Value>, HashMap<&str, Value>) = body.deserialize().unwrap();
        assert_eq!(action, "reload-config");
        assert!(args.is_empty() && data.is_empty());
    }
}
