//! How a checked download becomes the app's folder. Only a tarball for now;
//! an AppImage and a bare binary follow.

pub mod tarball;

use std::path::Path;

use crate::recipe::Format;

/// Makes the app's folder, `into`, from the checked download.
pub fn unpack(format: Format, download: &Path, into: &Path) -> Result<(), String> {
    match format {
        Format::Tarball => tarball::unpack(download, into),
        other => Err(format!("the format `{}` is not supported yet", other.name())),
    }
}
