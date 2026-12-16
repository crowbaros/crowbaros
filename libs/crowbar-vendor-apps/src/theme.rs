// SPDX-License-Identifier: MIT

use super::Engine;
use crowbar_actions::{
    ActionError,
    appearance::install::{MAX_ARCHIVE_BYTES, ThemeArchive, ThemePackagesPort},
};
use flate2::bufread::GzDecoder;
use std::io::Read;
use tar::Header;

fn invalid() -> ActionError {
    ActionError::invalid_input("Malformed or unsupported theme archive. Use a tar or tar.gz of regular data files.")
}

impl ThemePackagesPort for Engine {
    fn fetch(
        &self,
        origin: &crowbar_actions::appearance::install::ThemeDownloadArgs,
    ) -> Result<Box<dyn Read>, ActionError> {
        super::fetch::theme_archive(&origin.archive_url()?)
    }

    fn read_archive(&self, mut bytes: &[u8], into: &mut ThemeArchive<'_>) -> Result<(), ActionError> {
        if bytes.len() as u64 > MAX_ARCHIVE_BYTES {
            return Err(invalid());
        }
        if bytes.starts_with(&[0x1f, 0x8b]) {
            let mut decoder = GzDecoder::new(bytes);
            read_tar(&mut decoder, into)?;
            if !decoder.into_inner().is_empty() {
                return Err(invalid());
            }
            Ok(())
        } else {
            read_tar(&mut bytes, into)
        }
    }
}

fn padded(bytes: &[u8]) -> bool {
    bytes.iter().skip_while(|&&b| b != 0).all(|&b| b == 0)
}

fn read_tar(reader: &mut dyn Read, into: &mut ThemeArchive<'_>) -> Result<(), ActionError> {
    let mut stream = reader.take(MAX_ARCHIVE_BYTES + 1);
    let mut block = [0; 512];
    loop {
        stream.read_exact(&mut block).map_err(|_| invalid())?;
        if block == [0; 512] {
            let mut count = 0;
            loop {
                let n = stream.read(&mut block).map_err(|_| invalid())?;
                if n == 0 {
                    return if count >= 512 && count % 512 == 0 && stream.limit() > 0 {
                        Ok(())
                    } else {
                        Err(invalid())
                    };
                }
                count += n;
                if count > 1024 * 1024 || block[..n].iter().any(|&b| b != 0) {
                    return Err(invalid());
                }
            }
        }
        let header = Header::from_byte_slice(&block);
        let mut checked = header.clone();
        checked.set_cksum();
        let old = header.as_old();
        if header.cksum().map_err(|_| invalid())? != checked.cksum().map_err(|_| invalid())?
            || !padded(&old.name)
            || old.linkname.iter().any(|&b| b != 0)
            || !header.as_ustar().is_some_and(|h| padded(&h.prefix)) && header.as_gnu().is_none()
        {
            return Err(invalid());
        }
        let path = header.path_bytes();
        let name = std::str::from_utf8(&path).map_err(|_| invalid())?;
        let mode = header.mode().map_err(|_| invalid())?;
        let size = header.entry_size().map_err(|_| invalid())?;
        if mode > 0o777 || size > stream.limit() {
            return Err(invalid());
        }
        match header.entry_type().as_byte() {
            0 | b'0' if mode & 0o111 == 0 => into.entry(name, false, size, &mut stream)?,
            b'5' if size == 0 => into.entry(name, true, size, &mut stream)?,
            b'g' if name == "pax_global_header" && size == 52 && mode & 0o111 == 0 => {
                let mut record = [0; 52];
                stream.read_exact(&mut record).map_err(|_| invalid())?;
                let hash = std::str::from_utf8(&record)
                    .ok()
                    .and_then(|s| s.strip_prefix("52 comment="))
                    .and_then(|s| s.strip_suffix('\n'))
                    .ok_or_else(invalid)?;
                into.git_commit(hash)?;
            }
            _ => return Err(invalid()),
        }
        let padding = (512 - size as usize % 512) % 512;
        stream.read_exact(&mut block[..padding]).map_err(|_| invalid())?;
        if block[..padding].iter().any(|&b| b != 0) {
            return Err(invalid());
        }
    }
}
