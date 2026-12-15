// SPDX-License-Identifier: MIT

use std::path::Path;

use sha2::{Digest, Sha256};

use super::{Source, Unavailable, Words, english, insert};

pub(super) const PINS: &str = include_str!("../../../base/desktop/spelling/SHA256SUMS");

pub(super) fn installed() -> Result<Words, Unavailable> {
    verified(Path::new("/usr/share/crowbaros/spelling"), PINS)
}

pub(super) fn verified(root: &Path, pins: &str) -> Result<Words, Unavailable> {
    let read = |name: &str, limit| {
        let digest = pins
            .lines()
            .filter_map(|line| line.split_once("  "))
            .find_map(|(digest, file)| (file == name).then_some(digest))
            .ok_or(Unavailable)?;
        let bytes = crowbar_fs::read_regular_bounded(&root.join(name), limit).map_err(|_| Unavailable)?;
        if format!("{:x}", Sha256::digest(&bytes)) != digest {
            return Err(Unavailable);
        }
        String::from_utf8(bytes).map_err(|_| Unavailable)
    };
    let affixes = read("en_US.aff", 64 * 1024)?;
    let dictionary = read("en_US.dic", 1024 * 1024)?;
    let names = read("crowbaros.txt", 16 * 1024)?;
    if names.is_empty() {
        return Err(Unavailable);
    }
    let mut words = english::expand(&affixes, &dictionary)?;
    for name in names.lines() {
        insert(&mut words, name, Source::Project)?;
    }
    Ok(words)
}
