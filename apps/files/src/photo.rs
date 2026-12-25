// SPDX-License-Identifier: MIT
//! The one HEIC photo the inspector or quick preview shows. Viewer decodes it for a background
//! worker and hands back a smaller copy, already turned.

use crate::{
    fs_model::{self, ImageFingerprint},
    launcher::ExternalLauncher,
};
use base64::Engine as _;
use crowbar_actions::viewer::PreviewArgs;
use gpui::RenderImage;
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const PHOTO_EDGE: u32 = 1280;
const STOP_WAIT: Duration = Duration::from_secs(2);

pub(crate) struct Photo {
    fingerprint: ImageFingerprint,
    picture: Option<Arc<RenderImage>>,
}

struct Reading {
    serial: u64,
    cancelled: Arc<AtomicBool>,
}

#[derive(Default)]
struct Work {
    closed: bool,
    reading: Option<Arc<AtomicBool>>,
}

#[derive(Clone, Default)]
pub(crate) struct Worker(Arc<(Mutex<Work>, Condvar)>);

impl Worker {
    pub(crate) fn close(&self) {
        let (work, ended) = &*self.0;
        let mut work = work.lock().unwrap_or_else(PoisonError::into_inner);
        work.closed = true;
        if let Some(cancelled) = &work.reading {
            cancelled.store(true, Ordering::Release);
        }
        let _ = ended.wait_timeout_while(work, STOP_WAIT, |work| work.reading.is_some());
    }

    fn start(&self, cancelled: &Arc<AtomicBool>) -> Option<Busy<'_>> {
        let mut work = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        if work.closed || cancelled.load(Ordering::Acquire) {
            return None;
        }
        work.reading = Some(Arc::clone(cancelled));
        Some(Busy(self))
    }
}

struct Busy<'a>(&'a Worker);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        let (work, ended) = &*self.0.0;
        work.lock().unwrap_or_else(PoisonError::into_inner).reading = None;
        ended.notify_all();
    }
}

#[derive(Default)]
pub(crate) struct PhotoPreview {
    wanted: Option<PathBuf>,
    photo: Option<Photo>,
    checked: bool,
    serial: u64,
    reading: Option<Reading>,
    worker: Worker,
    released: Vec<Arc<RenderImage>>,
}

impl PhotoPreview {
    pub(crate) fn worker(&self) -> Worker {
        self.worker.clone()
    }

    pub(crate) fn set_wanted(&mut self, wanted: Option<&Path>) {
        if self.wanted.as_deref() != wanted {
            self.recheck();
            self.replace(None);
            self.wanted = wanted.map(Path::to_path_buf);
        }
    }

    pub(crate) fn recheck(&mut self) {
        self.checked = false;
        if let Some(reading) = &self.reading {
            reading.cancelled.store(true, Ordering::Release);
        }
    }

    pub(crate) fn job(&mut self, launcher: &Arc<dyn ExternalLauncher>) -> Option<PhotoJob> {
        if self.reading.is_some() || self.checked {
            return None;
        }
        let path = self.wanted.clone()?;
        self.serial = self.serial.wrapping_add(1);
        let cancelled = Arc::<AtomicBool>::default();
        self.reading = Some(Reading {
            serial: self.serial,
            cancelled: Arc::clone(&cancelled),
        });
        Some(PhotoJob {
            serial: self.serial,
            path,
            known: self.photo.as_ref().map(|photo| photo.fingerprint),
            cancelled,
            worker: self.worker.clone(),
            launcher: Arc::clone(launcher),
        })
    }

    pub(crate) fn finish(&mut self, serial: u64, outcome: PhotoOutcome) -> bool {
        let Some(reading) = self.reading.take_if(|reading| reading.serial == serial) else {
            return false;
        };
        if reading.cancelled.load(Ordering::Acquire) {
            return false;
        }
        self.checked = true;
        match outcome {
            PhotoOutcome::Unchanged => {}
            PhotoOutcome::Read(photo) => self.replace(Some(photo)),
            PhotoOutcome::Unknown => self.replace(None),
        }
        true
    }

    fn replace(&mut self, photo: Option<Photo>) {
        let old = std::mem::replace(&mut self.photo, photo);
        self.released.extend(old.and_then(|photo| photo.picture));
    }

    pub(crate) fn picture(&self, path: &Path) -> Option<Arc<RenderImage>> {
        let photo = self.photo.as_ref().filter(|_| self.wanted.as_deref() == Some(path))?;
        photo.picture.clone()
    }

    pub(crate) fn is_loading(&self, path: &Path) -> bool {
        self.wanted.as_deref() == Some(path) && self.photo.is_none() && !self.checked
    }

    pub(crate) fn take_released(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.released)
    }
}

pub(crate) enum PhotoOutcome {
    Unchanged,
    Read(Photo),
    Unknown,
}

pub(crate) struct PhotoJob {
    pub(crate) serial: u64,
    path: PathBuf,
    known: Option<ImageFingerprint>,
    cancelled: Arc<AtomicBool>,
    worker: Worker,
    launcher: Arc<dyn ExternalLauncher>,
}

impl PhotoJob {
    pub(crate) fn run(self) -> PhotoOutcome {
        let Some(_busy) = self.worker.start(&self.cancelled) else {
            return PhotoOutcome::Unknown;
        };
        let Some(fingerprint) = self.fingerprint() else {
            return PhotoOutcome::Unknown;
        };
        if self.known == Some(fingerprint) {
            return PhotoOutcome::Unchanged;
        }
        let picture = self.read();
        if self.fingerprint() == Some(fingerprint) {
            PhotoOutcome::Read(Photo { fingerprint, picture })
        } else {
            PhotoOutcome::Unknown
        }
    }

    fn fingerprint(&self) -> Option<ImageFingerprint> {
        fs::metadata(&self.path)
            .ok()
            .map(|meta| fs_model::image_fingerprint(&meta))
    }

    fn read(&self) -> Option<Arc<RenderImage>> {
        fs_model::photo_size(&self.path)?;
        let args = PreviewArgs {
            path: self.path.to_str()?.to_owned(),
            edge: PHOTO_EDGE,
        };
        let preview = match self.launcher.read_photo(args, &self.cancelled) {
            Ok(preview) => preview,
            Err(error) => {
                if !self.cancelled.load(Ordering::Acquire) {
                    log::warn!("a photo without a preview: {error}");
                }
                return None;
            }
        };
        fs_model::fits_preview((preview.width, preview.height))
            .then(|| decode(&preview.png_base64))
            .flatten()
    }
}

fn decode(png_base64: &str) -> Option<Arc<RenderImage>> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(png_base64).ok()?;
    let mut reader = image::ImageReader::with_format(io::Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(PHOTO_EDGE);
    limits.max_image_height = Some(PHOTO_EDGE);
    reader.limits(limits);
    let pixels = reader.decode().ok()?.into_rgba8();
    crowbar_ui::render_image_from_rgba(pixels.width(), pixels.height(), pixels.into_raw())
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crowbar_actions::{apps::AppsStartArgs, open_with::FileApps, viewer::Preview};

    pub(crate) const PHOTO: &[u8] = include_bytes!("testdata/photo.heic");

    pub(crate) fn photo_sized(width: u32, height: u32) -> Vec<u8> {
        let mut file = PHOTO.to_vec();
        let at = file.windows(4).position(|kind| kind == b"ispe").unwrap() + 8;
        file[at..at + 4].copy_from_slice(&width.to_be_bytes());
        file[at + 4..at + 8].copy_from_slice(&height.to_be_bytes());
        file
    }

    pub(crate) struct Reader {
        pub(crate) asked: Mutex<Vec<PreviewArgs>>,
        pub(crate) size: (u32, u32),
        pub(crate) meanwhile: Box<dyn Fn(&AtomicBool) + Send + Sync>,
    }

    impl Default for Reader {
        fn default() -> Self {
            Self {
                asked: Mutex::default(),
                size: (3024, 4032),
                meanwhile: Box::new(|_| ()),
            }
        }
    }

    impl Reader {
        pub(crate) fn paths(&self) -> Vec<PathBuf> {
            self.asked
                .lock()
                .unwrap()
                .iter()
                .map(|args| PathBuf::from(&args.path))
                .collect()
        }
    }

    impl ExternalLauncher for Reader {
        fn read_photo(&self, args: PreviewArgs, cancelled: &AtomicBool) -> Result<Preview, String> {
            assert!(!cancelled.load(Ordering::Acquire), "a read that was stopped");
            self.asked.lock().unwrap().push(args);
            (self.meanwhile)(cancelled);
            let mut png = Vec::new();
            image::RgbImage::from_pixel(960, 1280, image::Rgb([200, 60, 40]))
                .write_to(&mut io::Cursor::new(&mut png), image::ImageFormat::Png)
                .unwrap();
            Ok(Preview {
                width: self.size.0,
                height: self.size.1,
                png_base64: base64::engine::general_purpose::STANDARD.encode(png),
            })
        }

        fn apps_for(&self, _: &[String]) -> Result<FileApps, String> {
            unreachable!()
        }

        fn open_with(&self, _: &str, _: &[String]) -> Result<(), String> {
            unreachable!()
        }

        fn open_default_apps(&self) -> Result<(), String> {
            unreachable!()
        }

        fn open_file(&self, _: &Path) -> Result<(), String> {
            unreachable!()
        }

        fn open_terminal(&self, _: &Path) -> Result<(), String> {
            unreachable!()
        }

        fn open_theme_studio(&self, _: &AppsStartArgs) -> Result<(), String> {
            unreachable!()
        }

        fn open_transfer(&self, _: &AppsStartArgs) -> Result<(), String> {
            unreachable!()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        test_support::{PHOTO, Reader, photo_sized},
        *,
    };
    use crate::fs_model::test_support::wait_for_a_later_time;

    fn read(preview: &mut PhotoPreview, reader: &Arc<Reader>) -> bool {
        let launcher: Arc<dyn ExternalLauncher> = reader.clone();
        let job = preview.job(&launcher).unwrap();
        let serial = job.serial;
        preview.finish(serial, job.run())
    }

    #[test]
    fn one_photo_is_read_at_a_time_and_one_left_behind_is_stopped_and_never_shown() {
        let dir = tempfile::tempdir().unwrap();
        let [first, second] = ["first.heic", "second.heic"].map(|name| dir.path().join(name));
        fs::write(&first, PHOTO).unwrap();
        fs::write(&second, PHOTO).unwrap();
        let reader = Arc::new(Reader::default());
        let launcher: Arc<dyn ExternalLauncher> = reader.clone();
        let mut preview = PhotoPreview::default();
        assert!(preview.job(&launcher).is_none());

        preview.set_wanted(Some(&first));
        let left = preview.job(&launcher).unwrap();
        assert!(preview.is_loading(&first) && !preview.is_loading(&second));
        let (serial, cancelled) = (left.serial, Arc::clone(&left.cancelled));
        let outcome = left.run();
        assert!(matches!(outcome, PhotoOutcome::Read(_)));
        assert!(!cancelled.load(Ordering::Acquire));
        preview.set_wanted(Some(&second));
        assert!(cancelled.load(Ordering::Acquire));
        assert!(
            preview.job(&launcher).is_none(),
            "the first read must end before another starts"
        );
        assert!(!preview.finish(serial, outcome));
        assert!(preview.picture(&first).is_none() && preview.picture(&second).is_none());
        assert!(preview.is_loading(&second));

        assert!(read(&mut preview, &reader));
        assert_eq!(reader.paths(), [first.clone(), second.clone()]);
        assert!(preview.picture(&second).is_some() && preview.picture(&first).is_none());
        assert!(!preview.finish(serial, PhotoOutcome::Unknown));
        assert!(preview.picture(&second).is_some());

        preview.set_wanted(None);
        assert!(preview.picture(&second).is_none());
        assert_eq!(preview.take_released().len(), 1);
    }

    #[test]
    fn no_read_starts_once_files_is_quitting() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("photo.heic");
        fs::write(&photo, PHOTO).unwrap();
        let reader = Arc::new(Reader::default());
        let launcher: Arc<dyn ExternalLauncher> = reader.clone();
        let mut preview = PhotoPreview::default();
        preview.set_wanted(Some(&photo));
        let job = preview.job(&launcher).unwrap();
        preview.worker().close();
        assert!(matches!(job.run(), PhotoOutcome::Unknown));
        assert!(reader.paths().is_empty());
    }

    #[test]
    fn a_read_stopped_before_it_starts_never_reaches_viewer() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("photo.heic");
        fs::write(&photo, PHOTO).unwrap();
        let reader = Arc::new(Reader::default());
        let launcher: Arc<dyn ExternalLauncher> = reader.clone();
        let mut preview = PhotoPreview::default();
        preview.set_wanted(Some(&photo));
        let job = preview.job(&launcher).unwrap();
        preview.recheck();
        assert!(matches!(job.run(), PhotoOutcome::Unknown));
        assert!(reader.paths().is_empty());
    }

    #[test]
    fn a_failure_is_remembered_until_the_file_changes_but_a_stopped_read_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("photo.heic");
        fs::write(&photo, PHOTO).unwrap();
        let stop = Arc::new(AtomicBool::new(true));
        let stopping = Arc::clone(&stop);
        let reader = Arc::new(Reader {
            size: (5001, 8000),
            meanwhile: Box::new(move |cancelled| cancelled.store(stopping.load(Ordering::Acquire), Ordering::Release)),
            ..Reader::default()
        });
        let mut preview = PhotoPreview::default();
        preview.set_wanted(Some(&photo));
        assert!(!read(&mut preview, &reader));
        assert!(preview.is_loading(&photo));
        stop.store(false, Ordering::Release);
        for (file, reads) in [(PHOTO, 2), (&photo_sized(48, 48), 3)] {
            wait_for_a_later_time(&photo);
            fs::write(&photo, file).unwrap();
            for _ in 0..2 {
                preview.recheck();
                assert!(read(&mut preview, &reader));
                assert_eq!(reader.paths().len(), reads);
                assert!(!preview.is_loading(&photo) && preview.picture(&photo).is_none());
            }
        }
        preview.set_wanted(None);
        preview.set_wanted(Some(&photo));
        assert!(preview.is_loading(&photo));
        assert!(read(&mut preview, &reader));
        assert_eq!(reader.paths().len(), 4, "a photo chosen again is tried again");
    }

    #[test]
    fn a_photo_stays_through_a_reload_and_is_read_again_only_when_its_file_changed() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("photo.heic");
        fs::write(&photo, PHOTO).unwrap();
        let reader = Arc::new(Reader::default());
        let mut preview = PhotoPreview::default();
        preview.set_wanted(Some(&photo));
        assert!(read(&mut preview, &reader));
        let shown = preview.picture(&photo).unwrap();

        preview.recheck();
        assert!(Arc::ptr_eq(&shown, &preview.picture(&photo).unwrap()));
        assert!(!preview.is_loading(&photo));
        assert!(read(&mut preview, &reader));
        assert_eq!(reader.paths().len(), 1);
        assert!(Arc::ptr_eq(&shown, &preview.picture(&photo).unwrap()));
        assert!(preview.take_released().is_empty());

        wait_for_a_later_time(&photo);
        fs::write(&photo, photo_sized(48, 48)).unwrap();
        preview.recheck();
        assert!(read(&mut preview, &reader));
        assert_eq!(reader.paths().len(), 2);
        assert!(!Arc::ptr_eq(&shown, &preview.picture(&photo).unwrap()));
        assert!(Arc::ptr_eq(&shown, &preview.take_released()[0]));

        fs::remove_file(&photo).unwrap();
        preview.recheck();
        assert!(read(&mut preview, &reader));
        assert!(preview.picture(&photo).is_none() && !preview.is_loading(&photo));
    }

    #[test]
    fn a_photo_is_refused_by_its_header_and_again_by_what_was_decoded() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("photo.heic");
        let outcome = |file: &[u8], reader: Reader| {
            fs::write(&photo, file).unwrap();
            let reader = Arc::new(reader);
            let mut preview = PhotoPreview::default();
            preview.set_wanted(Some(&photo));
            assert!(read(&mut preview, &reader));
            assert!(!preview.is_loading(&photo));
            (preview.picture(&photo).is_some(), reader.paths().len())
        };
        assert_eq!(outcome(&photo_sized(5000, 8000), Reader::default()), (true, 1));
        assert_eq!(outcome(&photo_sized(5001, 8000), Reader::default()), (false, 0));
        assert_eq!(outcome(&photo_sized(1, 16_385), Reader::default()), (false, 0));
        assert_eq!(outcome(&PHOTO[..300], Reader::default()), (false, 0));
        for size in [(5001, 8000), (1, 16_385)] {
            let reader = Reader {
                size,
                ..Reader::default()
            };
            assert_eq!(outcome(PHOTO, reader), (false, 1));
        }
        let replaced = photo.clone();
        let reader = Reader {
            meanwhile: Box::new(move |_| {
                wait_for_a_later_time(&replaced);
                fs::write(&replaced, photo_sized(48, 48)).unwrap();
            }),
            ..Reader::default()
        };
        assert_eq!(outcome(PHOTO, reader), (false, 1));
    }

    #[test]
    fn a_copy_larger_than_asked_for_or_not_a_picture_is_refused() {
        let encoded = |width, height| {
            let mut png = Vec::new();
            image::RgbImage::new(width, height)
                .write_to(&mut io::Cursor::new(&mut png), image::ImageFormat::Png)
                .unwrap();
            base64::engine::general_purpose::STANDARD.encode(png)
        };
        assert!(decode(&encoded(PHOTO_EDGE, 1)).is_some());
        assert!(decode(&encoded(PHOTO_EDGE + 1, 1)).is_none());
        assert!(decode("not a picture").is_none());
        assert!(decode("").is_none());
    }
}
