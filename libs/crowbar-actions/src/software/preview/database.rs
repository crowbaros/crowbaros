// SPDX-License-Identifier: MIT
//! The reader of XBPS's package database, a property list in XML.

use super::{InstalledSizes, PACKAGE_DATABASE, split_preview_package_identifier};
use crate::error::ActionError;
use std::fs;

/// Reads [`PACKAGE_DATABASE`] into the sizes of what is installed.
pub fn read_installed_sizes() -> Result<InstalledSizes, ActionError> {
    let db =
        fs::read_to_string(PACKAGE_DATABASE).map_err(|e| ActionError::io(format!("Reading installed sizes: {e}")))?;
    parse_installed_sizes(&db)
}

/// Reads the text of the package database (`db`): every package it gives
/// both a `pkgver` and an `installed_size`.
pub fn parse_installed_sizes(db: &str) -> Result<InstalledSizes, ActionError> {
    let xml = roxmltree::Document::parse_with_options(
        db,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        },
    )
    .map_err(|e| ActionError::corrupt_state(format!("Reading XBPS database: {e}")))?;
    let dict = xml
        .root_element()
        .first_element_child()
        .filter(|n| n.has_tag_name("dict"))
        .ok_or_else(|| ActionError::corrupt_state("Missing XBPS database dictionary"))?;
    let mut sizes = InstalledSizes::new();
    for item in dict.children().filter(|n| n.has_tag_name("dict")) {
        let get = |key: &str| {
            item.children()
                .find(|n| n.has_tag_name("key") && n.text() == Some(key))?
                .next_sibling_element()?
                .text()
        };
        if let (Some(id), Some(size)) = (get("pkgver"), get("installed_size")) {
            sizes.insert(
                split_preview_package_identifier(id)?.0.to_owned(),
                (
                    id.to_owned(),
                    size.parse()
                        .map_err(|_| ActionError::corrupt_state("Invalid installed size"))?,
                ),
            );
        }
    }
    Ok(sizes)
}
