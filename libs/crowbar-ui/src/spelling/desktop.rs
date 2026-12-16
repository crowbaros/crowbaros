// SPDX-License-Identifier: MIT

use super::{SaveError, listen};
use crowbar_protocol::launcher::{SpellingEdit, SpellingSnapshot};
use crowbar_spelling::{Checker, Unavailable};
use std::{
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    path::Path,
    sync::{Arc, mpsc},
    time::Duration,
};

const TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Add,
    Remove,
    Recover,
}

pub struct Desktop {
    driver: UnixStream,
}

pub struct Updates {
    changes: mpsc::Receiver<Option<SpellingSnapshot>>,
    updates: async_channel::Sender<Option<SpellingSnapshot>>,
}

pub fn load() -> Result<Checker, Unavailable> {
    let data = Path::new("dictionary");
    let pins = std::fs::read_to_string(data.join("SHA256SUMS")).map_err(|_| Unavailable)?;
    Checker::verified_for_tests(data, &pins)
}

impl Desktop {
    pub fn connect() -> io::Result<(Stage, Self)> {
        let root = std::env::current_dir()?;
        let home = root.join("home");
        assert!(std::env::var_os("HOME").as_deref() == Some(home.as_os_str()));
        assert!(std::env::var_os("XDG_CONFIG_HOME").as_deref() == Some(home.join(".config").as_os_str()));
        let mut driver = UnixStream::connect(root.join("driver"))?;
        driver.set_read_timeout(Some(TIMEOUT))?;
        driver.set_write_timeout(Some(TIMEOUT))?;
        let mut stage = [0];
        driver.read_exact(&mut stage)?;
        let stage = match stage[0] {
            b'A' => Stage::Add,
            b'R' => Stage::Remove,
            b'F' => Stage::Recover,
            _ => panic!("Unknown spelling check"),
        };
        Ok((stage, Self { driver }))
    }

    pub fn assert_quiet(win: &mut gpui::VisualTestContext) {
        let Some(tree) = crate::capture_window_tree(win) else {
            panic!("Missing window tree")
        };
        for (_, node) in &tree.nodes {
            for text in [node.label(), node.description(), node.value()].into_iter().flatten() {
                let message = text.to_lowercase();
                assert!(
                    !message.contains("unavailable")
                        || !(message.contains("dictionary") || message.contains("spelling"))
                );
            }
        }
    }

    pub fn meet(&mut self, step: &str) -> io::Result<()> {
        writeln!(self.driver, "{step}")?;
        let mut answer = [0];
        self.driver.read_exact(&mut answer)?;
        assert_eq!(answer, [b'+']);
        Ok(())
    }
}

impl Updates {
    pub fn install(
        changes: mpsc::Receiver<Option<SpellingSnapshot>>,
        save: impl Fn(SpellingEdit) -> Result<(), SaveError> + Send + Sync + 'static,
        cx: &mut gpui::App,
    ) -> Self {
        let (updates, stream) = async_channel::bounded(1);
        listen((), stream, Arc::new(save), load, cx);
        Self { changes, updates }
    }

    pub fn deliver(&self, enabled: bool, words: &[&str]) -> io::Result<()> {
        let next = self
            .changes
            .recv_timeout(TIMEOUT)
            .map_err(io::Error::other)?
            .ok_or_else(|| io::Error::other("Missing spelling snapshot"))?;
        assert!(next.enabled == enabled && next.words == words);
        self.updates
            .try_send(Some(next))
            .map_err(|_| io::Error::other("Spelling subscription stalled"))
    }
}
