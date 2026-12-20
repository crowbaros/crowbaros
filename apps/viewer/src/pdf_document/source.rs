// SPDX-License-Identifier: MIT
use super::io_error;
use crate::fingerprint::Fingerprint;
use std::{
    fs::File,
    io::{self, Read},
    os::unix::fs::FileExt,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const COPY_LIMIT: u64 = 8 << 20;
const CHANGED: &str = "This PDF changed on disk. Reopen it to continue.";
pub(super) const CANCELLED: &str = "Reading this PDF was cancelled.";

#[derive(Debug)]
pub(crate) struct PdfSource {
    file: File,
    original: Option<Fingerprint>,
    pub(super) cancelled: Arc<AtomicBool>,
}

impl PdfSource {
    pub(super) fn open(path: &Path, cancelled: Arc<AtomicBool>) -> Result<Self, String> {
        let (input, length) = Self::pin(path, cancelled)?;
        let mut snapshot = tempfile::tempfile().map_err(io_error)?;
        if rustix::fs::ioctl_ficlone(&snapshot, &input.file).is_err() {
            if length > COPY_LIMIT {
                return Ok(input);
            }
            io::copy(&mut (&input.file).take(length), &mut snapshot).map_err(io_error)?;
        }
        input.verify()?;
        if snapshot.metadata().map_err(io_error)?.len() != length {
            return Err(CHANGED.into());
        }
        Ok(Self {
            file: snapshot,
            original: None,
            cancelled: input.cancelled,
        })
    }

    fn pin(path: &Path, cancelled: Arc<AtomicBool>) -> Result<(Self, u64), String> {
        if cancelled.load(Ordering::Acquire) {
            return Err(CANCELLED.into());
        }
        let (file, metadata) =
            crowbar_fs::open_regular_nonblock(path, None).map_err(|error| format!("Cannot open this PDF. {error}"))?;
        let input = Self {
            file,
            original: Some(Fingerprint::of(&metadata)),
            cancelled,
        };
        let mut header = [0; 1024];
        let length = metadata.len().min(header.len() as u64) as usize;
        input.file.read_exact_at(&mut header[..length], 0).map_err(io_error)?;
        if !header[..length].windows(5).any(|bytes| bytes == b"%PDF-") {
            return Err("This file does not contain a PDF header.".into());
        }
        Ok((input, metadata.len()))
    }

    pub(crate) fn snapshot(file: File) -> Self {
        Self {
            file,
            original: None,
            cancelled: Arc::default(),
        }
    }

    pub(crate) fn for_export(&self) -> Result<Self, String> {
        let source = Self {
            file: self.file.try_clone().map_err(io_error)?,
            original: self.original,
            cancelled: Arc::default(),
        };
        source.verify()?;
        Ok(source)
    }

    pub(crate) fn verify(&self) -> Result<(), String> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(CANCELLED.into());
        }
        if let Some(original) = self.original
            && Fingerprint::of(&self.file.metadata().map_err(io_error)?) != original
        {
            return Err(CHANGED.into());
        }
        Ok(())
    }

    pub(super) fn read<T>(&self, reader: impl FnOnce(&File) -> T) -> Result<T, String> {
        self.verify()?;
        let output = reader(&self.file);
        self.verify()?;
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf_document::{PdfDocument, tests::fixture_with_large_scan};
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn cancellation_stops_readers_without_discarding_an_installed_page_or_a_pending_export() {
        let file = fixture_with_large_scan();
        let opening = Arc::new(AtomicBool::new(true));
        assert_eq!(
            PdfDocument::open_until(file.path(), opening.clone()).unwrap_err(),
            CANCELLED
        );
        opening.store(false, Ordering::Release);
        let doc = PdfDocument::open_until(file.path(), opening.clone())
            .unwrap()
            .into_session();
        opening.store(true, Ordering::Release);
        assert_eq!(doc.page_size(0).unwrap(), (300., 300.));
        let export = doc.source.for_export().unwrap();
        doc.cancel();
        assert_eq!(doc.page_size(0).unwrap_err(), CANCELLED);
        assert_eq!(doc.render_page(1, 128).unwrap_err(), CANCELLED);
        assert_eq!(doc.outline().unwrap_err(), CANCELLED);
        assert_eq!(doc.search("Original").err().unwrap(), CANCELLED);
        export.verify_copy(file.as_file(), 2).unwrap();
        assert!(export.verify_copy(file.as_file(), 3).is_err());
    }

    #[test]
    fn a_large_sparse_scan_stays_sparse_and_an_in_place_edit_never_replaces_the_opened_page() {
        let file = fixture_with_large_scan();
        let doc = PdfDocument::open(file.path()).unwrap();
        let snapshot = doc.source.file.metadata().unwrap();
        assert!(snapshot.blocks() * 512 < 1 << 20);
        file.as_file().set_len(0).unwrap();
        if doc.source.original.is_some() {
            assert_eq!(doc.page_text(0).unwrap_err(), CHANGED);
        } else {
            assert!(doc.page_text(0).unwrap().contains("Original text"));
        }
    }

    #[test]
    fn retargeting_an_alias_does_not_redirect_pinned_readers() {
        let file = fixture_with_large_scan();
        let dir = tempfile::tempdir().unwrap();
        let alias = dir.path().join("scan.pdf");
        std::os::unix::fs::symlink(file.path(), &alias).unwrap();
        let mut doc = PdfDocument::open(&alias).unwrap();
        doc.source = PdfSource::pin(&alias, Arc::default()).unwrap().0;
        std::fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink("/dev/null", &alias).unwrap();
        assert!(PdfDocument::open(&alias).is_err());
        assert!(doc.page_text(0).unwrap().contains("Original text"));
        assert_eq!(doc.outline().unwrap()[0].page, Some(1));
    }

    #[test]
    fn pinned_readers_discard_results_if_the_original_changes_and_refuse_further_reads() {
        let file = fixture_with_large_scan();
        let mut doc = PdfDocument::open(file.path()).unwrap();
        doc.source = PdfSource::pin(file.path(), Arc::default()).unwrap().0;
        let export = doc.source.for_export().unwrap();
        assert_eq!(doc.page_size(0).unwrap(), (300., 300.));
        let result = doc.source.read(|_| {
            let text = doc.page_text(0).unwrap();
            file.as_file().write_all_at(b"7", 7).unwrap();
            text
        });
        assert_eq!(result.unwrap_err(), CHANGED);
        assert_eq!(doc.source.read(|_| panic!("unexpected reader")).unwrap_err(), CHANGED);
        assert_eq!(doc.page_size(0).unwrap_err(), CHANGED);
        assert_eq!(doc.render_page(0, 128).unwrap_err(), CHANGED);
        assert_eq!(doc.page_text(0).unwrap_err(), CHANGED);
        assert_eq!(doc.outline().unwrap_err(), CHANGED);
        assert_eq!(doc.search("Original").err().unwrap(), CHANGED);
        assert_eq!(export.verify().unwrap_err(), CHANGED);
        assert_eq!(doc.source.for_export().unwrap_err(), CHANGED);
    }
}
