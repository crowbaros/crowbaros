use std::{collections::BTreeSet, path::PathBuf};

use super::json::Json;

pub(crate) struct Contract {
    channel: String,
    dir: PathBuf,
    read: BTreeSet<String>,
}

impl Contract {
    pub(crate) fn of(channel: &str) -> Contract {
        Contract {
            channel: channel.to_string(),
            dir: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(channel),
            read: BTreeSet::new(),
        }
    }

    pub(crate) fn file(&mut self, name: &str) -> String {
        self.read.insert(name.to_string());
        std::fs::read_to_string(self.dir.join(name)).unwrap_or_else(|error| panic!("{name}: {error}"))
    }

    pub(crate) fn request(&mut self, name: &str) -> String {
        self.file(&format!("{name}.request.json"))
    }

    fn assert_sent(&mut self, name: &str, direction: &str, sent: &str) {
        let file = format!("{name}.{direction}.json");
        let written = self.file(&file);
        assert_eq!(
            Json::read(sent),
            Json::read(&written),
            "{file} is not what Fulcrum sends: {sent}"
        );
    }

    pub(crate) fn assert_reply(&mut self, name: &str, sent: &str) {
        self.assert_sent(name, "reply", sent);
    }

    pub(crate) fn assert_event(&mut self, name: &str, sent: &str) {
        self.assert_sent(name, "event", sent);
    }

    pub(crate) fn every_file_was_read(&self) {
        let mut held: BTreeSet<String> = std::fs::read_dir(&self.dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        assert!(held.remove("README.md"), "the contract has no README.md");
        assert_eq!(held, self.read, "the files of the {} contract", self.channel);
    }
}
