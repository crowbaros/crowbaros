//! How a checked download becomes the app's folder: a tarball, one bare
//! program, or a Debian package's files, unpacked; or an AppImage, kept
//! whole (`appimage`). `unpacked` reads the launcher entry and icons of an
//! app unpacked.

pub(crate) mod appimage;
pub(crate) mod binary;
pub(crate) mod deb;
pub(crate) mod tarball;
pub(crate) mod unpacked;
mod zstd;

use std::path::Path;

use crowbar_actions::vendor_apps::recipe::Format;

/// Makes the app's folder, `into`, from the checked download, which came
/// as the file `asset`. The download may be gone afterwards.
pub(crate) fn unpack(format: Format, download: &Path, asset: &str, into: &Path) -> Result<(), String> {
    match format {
        Format::Tarball => tarball::unpack(download, asset, into),
        Format::Binary => binary::unpack(download, asset, into),
        Format::Deb => deb::unpack(download, into),
        Format::Appimage => Err("an AppImage is kept whole, not unpacked".into()),
    }
}
