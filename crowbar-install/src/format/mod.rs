//! How a checked download becomes the app's folder: a tarball, or one bare
//! program. An AppImage follows.

pub mod binary;
pub mod tarball;

use std::path::Path;

use crate::recipe::Format;

/// Makes the app's folder, `into`, from the checked download, which came
/// as the file `asset`. The download may be gone afterwards.
pub fn unpack(format: Format, download: &Path, asset: &str, into: &Path) -> Result<(), String> {
    match format {
        Format::Tarball => tarball::unpack(download, into),
        Format::Binary => binary::unpack(download, asset, into),
        other => Err(format!("the format `{}` is not supported yet", other.name())),
    }
}
