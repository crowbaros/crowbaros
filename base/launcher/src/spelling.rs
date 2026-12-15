// SPDX-License-Identifier: MIT

use crate::sys::{self, Account};
use crowbar_actions::{
    spelling::{self, SpellingPaths, SpellingWordArgs},
    watch::SpellingWatcher,
};
use crowbar_ipc::line::write_json_line;
use crowbar_protocol::launcher::{Reply, SpellingEdit, SpellingSnapshot};
use std::{io::Read, net::Shutdown, os::unix::net::UnixStream};

fn paths(person: &Account) -> Result<SpellingPaths, String> {
    if sys::uid() != person.uid {
        return Err("Spelling settings must belong to the person.".into());
    }
    Ok(SpellingPaths::in_dir(crowbar_fs::person_config_dir(&person.dir)))
}

pub(super) fn change(person: &Account, edit: SpellingEdit) -> Result<(), String> {
    let paths = paths(person)?;
    match edit {
        SpellingEdit::Add(word) => spelling::add(&paths, &SpellingWordArgs { word }),
        SpellingEdit::Remove(word) => spelling::remove(&paths, &SpellingWordArgs { word }),
    }
    .map(drop)
    .map_err(|_| "Could not save the personal dictionary.".to_owned())
}

struct Feed(UnixStream);

impl Drop for Feed {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

pub(super) fn serve(person: &Account, mut stream: UnixStream) {
    let (Ok(paths), Ok(output), Ok(())) = (paths(person), stream.try_clone(), stream.set_read_timeout(None)) else {
        return;
    };
    let mut feed = Feed(output);
    let Ok(_watch) = SpellingWatcher::spawn_with(paths, move |next| {
        let reply = match next {
            Ok(saved) => Reply::Accepted(SpellingSnapshot {
                enabled: saved.enabled,
                words: if saved.enabled { saved.words } else { Vec::new() },
            }),
            Err(_) => Reply::refused("Spelling settings unavailable."),
        };
        write_json_line(&mut feed.0, &reply).is_ok()
    }) else {
        return;
    };
    let _ = stream.read(&mut [0]);
}
