//! How a checked download becomes the app's folder: a tarball, one bare
//! program, or a Debian package's files, unpacked; or an AppImage, kept
//! whole (`appimage`).

pub mod appimage;
pub mod binary;
pub mod deb;
pub mod tarball;

use std::path::Path;

use crate::vendor_apps::recipe::Format;

/// Makes the app's folder, `into`, from the checked download, which came
/// as the file `asset`. The download may be gone afterwards.
pub fn unpack(format: Format, download: &Path, asset: &str, into: &Path) -> Result<(), String> {
    match format {
        Format::Tarball => tarball::unpack(download, into),
        Format::Binary => binary::unpack(download, asset, into),
        Format::Deb => deb::unpack(download, into),
        // Kept whole, never unpacked: see `appimage`.
        Format::Appimage => Err("an AppImage is kept whole, not unpacked".into()),
    }
}
