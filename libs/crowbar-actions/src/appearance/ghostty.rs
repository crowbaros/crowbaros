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

pub(super) fn reload(paths: &AppearancePaths) {
    if paths.xdg_config_dir().join("ghostty/config").is_file()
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
