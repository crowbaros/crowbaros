use super::validate::{VerifiedOutputImage, VerifiedReferenceImage, verify_output_image};
use super::{CancelHandle, ImageGenError};
use crate::sys;
use crowbar_fs::{ReadError, ensure_dir, open_regular_beneath_nofollow, refuse_symlink_ancestors};
use crowbar_protocol::lever::MAX_OUTPUT_IMAGE_BYTES;
use std::fs::{self, OpenOptions, Permissions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

const MAX_IMAGE_CANDIDATES: usize = 64;
const STAGING_PARENT_DIR: &str = "image-gen-staging";
const BRAIN_SUBDIR: &str = ".gemini/antigravity-cli/brain";

pub(crate) struct PrivateStagingDir {
    root: PathBuf,
    output_dir: PathBuf,
    reference_paths: Vec<PathBuf>,
}

impl PrivateStagingDir {
    pub(crate) fn create(
        base_dir: &Path,
        run_id: u64,
        references: &[VerifiedReferenceImage],
    ) -> Result<Self, ImageGenError> {
        let parent = base_dir.join(STAGING_PARENT_DIR);
        refuse_symlink_ancestors(&parent)
            .map_err(|_| ImageGenError::storage("Image-generation staging base is unsafe."))?;
        ensure_dir(&parent, 0o700)
            .map_err(|_| ImageGenError::storage("Could not create private image-generation staging base."))?;
        let _ = fs::set_permissions(&parent, Permissions::from_mode(0o700));

        let root = parent.join(format!("run-{run_id}-{}", sys::random_hex(8)));
        ensure_dir(&root, 0o700)
            .map_err(|_| ImageGenError::storage("Could not create private image-generation staging directory."))?;
        fs::set_permissions(&root, Permissions::from_mode(0o700)).map_err(|_| {
            ImageGenError::storage("Could not set private permissions on image-generation staging directory.")
        })?;

        let output_dir = root.join("output");
        let refs_dir = root.join("refs");
        for sub in [&output_dir, &refs_dir] {
            if ensure_dir(sub, 0o700).is_err() {
                let _ = fs::remove_dir_all(&root);
                return Err(ImageGenError::storage(
                    "Could not create private image-generation staging subdirectory.",
                ));
            }
        }

        let mut reference_paths = Vec::with_capacity(references.len());
        for (idx, reference) in references.iter().enumerate() {
            let file_path = refs_dir.join(format!("ref-{}.{}", idx + 1, reference.format.extension()));
            let write_result = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&file_path)
                .and_then(|mut file| {
                    file.write_all(&reference.bytes)?;
                    file.sync_all()?;
                    file.set_permissions(Permissions::from_mode(0o400))
                });
            if write_result.is_err() {
                let _ = fs::remove_dir_all(&root);
                return Err(ImageGenError::storage(
                    "Could not stage reference image into private folder.",
                ));
            }
            reference_paths.push(file_path);
        }

        Ok(Self {
            root,
            output_dir,
            reference_paths,
        })
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn output_dir(&self) -> &Path {
        &self.output_dir
    }

    pub(crate) fn reference_paths(&self) -> &[PathBuf] {
        &self.reference_paths
    }

    pub(crate) fn extract_generated_image(
        &self,
        answer_text: &str,
        session_id: Option<&str>,
        cancel: &CancelHandle,
    ) -> Result<VerifiedOutputImage, ImageGenError> {
        let mut allowed_parents = Vec::with_capacity(2);
        if let Some(session_rel) = session_id
            .filter(|id| is_safe_session_segment(id))
            .map(|id| Path::new(BRAIN_SUBDIR).join(id))
        {
            allowed_parents.push(session_rel);
        }
        allowed_parents.push(PathBuf::from("output"));

        let reported = extract_reported_paths(answer_text)?;
        let candidates = if !reported.is_empty() {
            reported
        } else {
            let mut scanned = Vec::new();
            for rel_parent in &allowed_parents {
                let dir = self.root.join(rel_parent);
                if refuse_symlink_ancestors(&dir).is_err() {
                    continue;
                }
                if let Ok(entries) = fs::read_dir(&dir) {
                    let mut found: Vec<PathBuf> = entries
                        .take(MAX_IMAGE_CANDIDATES + 1)
                        .filter_map(Result::ok)
                        .map(|entry| entry.path())
                        .collect();
                    found.sort();
                    scanned.extend(found);
                }
            }
            scanned
        };

        if candidates.len() > MAX_IMAGE_CANDIDATES {
            return Err(ImageGenError::provider(
                "The harness left too many possible image files.",
            ));
        }
        let mut last_error: Option<ImageGenError> = None;
        for candidate in candidates {
            if cancel.is_cancelled() {
                return Err(ImageGenError::cancelled());
            }
            let bytes = match self.read_staging_image_candidate(&candidate, &allowed_parents) {
                Ok(bytes) => bytes,
                Err(err) => {
                    last_error = Some(err);
                    continue;
                }
            };
            if cancel.is_cancelled() {
                return Err(ImageGenError::cancelled());
            }
            match verify_output_image(&bytes) {
                Ok(image) => return Ok(image),
                Err(err) => last_error = Some(err),
            }
        }
        Err(last_error.unwrap_or_else(|| {
            ImageGenError::provider("The harness finished without writing a generated image in the staging folder.")
        }))
    }

    fn read_staging_image_candidate(
        &self,
        candidate: &Path,
        allowed_parents: &[PathBuf],
    ) -> Result<Vec<u8>, ImageGenError> {
        if candidate
            .as_os_str()
            .to_str()
            .is_some_and(|text| text.chars().any(char::is_control))
        {
            return Err(ImageGenError::provider("Generated image path was rejected."));
        }
        let resolved = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            self.root.join(candidate)
        };
        if resolved
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        {
            return Err(ImageGenError::provider(
                "Generated image path contained relative traversal components and was rejected.",
            ));
        }
        let Ok(rel) = resolved.strip_prefix(&self.root) else {
            return Err(ImageGenError::provider(
                "Generated image path pointed outside the allowed staging folder and was rejected.",
            ));
        };
        let is_direct_child_of_allowed = rel.file_name().is_some()
            && rel
                .parent()
                .is_some_and(|parent| allowed_parents.iter().any(|allowed| allowed == parent));
        if !is_direct_child_of_allowed {
            return Err(ImageGenError::provider(
                "Generated image path was outside the allowed session output folder and was rejected.",
            ));
        }

        let (file, meta) = open_regular_beneath_nofollow(&self.root, rel, Some(MAX_OUTPUT_IMAGE_BYTES as u64))
            .map_err(|err| match err {
                ReadError::NotFound(_) => {
                    ImageGenError::provider("Reported generated image file was not found in staging.")
                }
                ReadError::NotRegularFile => {
                    ImageGenError::provider("Generated image path was not a regular non-symlink file.")
                }
                ReadError::TooLarge { max_bytes } => {
                    ImageGenError::provider(format!("Generated image exceeded the {max_bytes}-byte limit."))
                }
                ReadError::PermissionDenied(_) | ReadError::Io(_) => {
                    ImageGenError::provider("Could not read generated image safely from staging.")
                }
            })?;

        if meta.nlink() != 1 {
            return Err(ImageGenError::provider(
                "Generated image file had multiple hard links and was rejected.",
            ));
        }

        let cap = (meta.len() as usize).min(MAX_OUTPUT_IMAGE_BYTES);
        let mut bytes = Vec::with_capacity(cap);
        file.take((MAX_OUTPUT_IMAGE_BYTES as u64).saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|_| ImageGenError::provider("Could not read generated image safely from staging."))?;
        if bytes.is_empty() {
            return Err(ImageGenError::provider("Generated image file in staging was empty."));
        }
        if bytes.len() > MAX_OUTPUT_IMAGE_BYTES {
            return Err(ImageGenError::provider(format!(
                "Generated image exceeded the {MAX_OUTPUT_IMAGE_BYTES}-byte limit."
            )));
        }
        Ok(bytes)
    }

    fn cleanup(&self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Drop for PrivateStagingDir {
    fn drop(&mut self) {
        self.cleanup();
    }
}

fn is_safe_session_segment(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn extract_reported_paths(answer_text: &str) -> Result<Vec<PathBuf>, ImageGenError> {
    let mut paths = Vec::new();
    for line in answer_text.lines() {
        let trimmed = line.trim();
        let rest = trimmed
            .strip_prefix("IMAGE_PATH:")
            .or_else(|| trimmed.strip_prefix("image_path:"))
            .map(str::trim);
        if let Some(raw) = rest {
            let cleaned = raw.trim_matches(|c: char| matches!(c, '`' | '"' | '\'' | '<' | '>'));
            if cleaned.is_empty() || cleaned.chars().any(char::is_control) {
                return Err(ImageGenError::provider("The Harness reported an invalid image path."));
            }
            paths.push(PathBuf::from(cleaned));
        }
    }
    Ok(paths)
}

pub(crate) fn is_expected_native_image_act(
    native_tool: &str,
    kind: Option<&str>,
    title: Option<&str>,
    require_title: bool,
) -> bool {
    if kind.is_some_and(|k| k != "other") {
        return false;
    }
    let Some(raw_title) = title else {
        return !require_title;
    };
    let lower = raw_title.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return !require_title;
    }
    lower == native_tool || lower == native_tool.replace('_', " ") || lower.strip_prefix("run ") == Some(native_tool)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_gen::validate::VerifiedImageFormat;
    use std::os::unix::fs::symlink;

    fn sample_png() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([20, 120, 220, 255]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn staging_dir_sets_private_permissions_and_cleans_up_without_touching_symlink_targets() {
        let base = std::env::temp_dir().join(format!(
            "crowbar-stage-test-{}-{}",
            std::process::id(),
            sys::random_hex(6)
        ));
        ensure_dir(&base, 0o700).unwrap();
        let outside_secret = base.join("outside-readonly.txt");
        fs::write(&outside_secret, b"keep-0400").unwrap();
        fs::set_permissions(&outside_secret, Permissions::from_mode(0o400)).unwrap();

        let root_path = {
            let stage = PrivateStagingDir::create(
                &base,
                1,
                &[VerifiedReferenceImage {
                    format: VerifiedImageFormat::Png,
                    bytes: sample_png(),
                }],
            )
            .unwrap();
            assert_eq!(fs::metadata(stage.root()).unwrap().permissions().mode() & 0o777, 0o700);
            assert_eq!(stage.reference_paths().len(), 1);
            assert_eq!(
                fs::metadata(&stage.reference_paths()[0]).unwrap().permissions().mode() & 0o777,
                0o400
            );
            symlink(&outside_secret, stage.root().join("refs/evil-link")).unwrap();
            symlink(&outside_secret, stage.output_dir().join("evil-link")).unwrap();
            stage.root().to_path_buf()
        };
        assert!(!root_path.exists(), "staging directory must be removed on Drop");
        assert!(outside_secret.exists(), "external symlink target must remain intact");
        assert_eq!(
            fs::metadata(&outside_secret).unwrap().permissions().mode() & 0o777,
            0o400,
            "cleanup must not follow symlinks or chmod external targets"
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn extraction_accepts_direct_brain_and_output_files_and_rejects_escapes_links_and_nested_paths() {
        let base = std::env::temp_dir().join(format!(
            "crowbar-extract-test-{}-{}",
            std::process::id(),
            sys::random_hex(6)
        ));
        ensure_dir(&base, 0o700).unwrap();
        let outside = base.join("outside.png");
        fs::write(&outside, sample_png()).unwrap();

        let stage = PrivateStagingDir::create(
            &base,
            2,
            &[VerifiedReferenceImage {
                format: VerifiedImageFormat::Png,
                bytes: sample_png(),
            }],
        )
        .unwrap();

        let cancel = CancelHandle::new();
        let err = stage
            .extract_generated_image(&format!("IMAGE_PATH: {}", outside.display()), Some("sess-1"), &cancel)
            .unwrap_err();
        assert!(err.message.contains("outside"), "{}", err.message);
        assert!(!err.message.contains(&outside.display().to_string()));

        let brain_dir = stage.root().join(".gemini/antigravity-cli/brain/sess-1");
        ensure_dir(&brain_dir, 0o700).unwrap();
        let other_brain = stage.root().join(".gemini/antigravity-cli/brain/sess-other");
        ensure_dir(&other_brain, 0o700).unwrap();
        let other_file = other_brain.join("other.jpg");
        fs::write(&other_file, sample_png()).unwrap();
        let err = stage
            .extract_generated_image(
                &format!("IMAGE_PATH: {}", other_file.display()),
                Some("sess-1"),
                &cancel,
            )
            .unwrap_err();
        assert!(err.message.contains("outside"), "{}", err.message);
        assert!(!err.message.contains("sess-other"));

        let nested_dir = brain_dir.join("nested");
        ensure_dir(&nested_dir, 0o700).unwrap();
        let nested_file = nested_dir.join("nested.jpg");
        fs::write(&nested_file, sample_png()).unwrap();
        let err = stage
            .extract_generated_image(
                &format!("IMAGE_PATH: {}", nested_file.display()),
                Some("sess-1"),
                &cancel,
            )
            .unwrap_err();
        assert!(err.message.contains("outside"), "{}", err.message);

        let hardlink_path = brain_dir.join("linked.jpg");
        fs::hard_link(&outside, &hardlink_path).unwrap();
        let err = stage
            .extract_generated_image(
                &format!("IMAGE_PATH: {}", hardlink_path.display()),
                Some("sess-1"),
                &cancel,
            )
            .unwrap_err();
        assert!(err.message.contains("hard links"), "{}", err.message);
        let _ = fs::remove_file(&hardlink_path);

        let symlink_path = brain_dir.join("sym.jpg");
        symlink(&outside, &symlink_path).unwrap();
        let err = stage
            .extract_generated_image(
                &format!("IMAGE_PATH: {}", symlink_path.display()),
                Some("sess-1"),
                &cancel,
            )
            .unwrap_err();
        assert!(err.message.contains("regular"), "{}", err.message);
        let _ = fs::remove_file(&symlink_path);

        let err = stage
            .extract_generated_image(
                &format!("IMAGE_PATH: {}", stage.reference_paths()[0].display()),
                Some("sess-1"),
                &cancel,
            )
            .unwrap_err();
        assert!(err.message.contains("outside"), "{}", err.message);

        let expected_bytes = sample_png();
        let brain_file = brain_dir.join("generated.jpg");
        fs::write(&brain_file, &expected_bytes).unwrap();
        let got = stage
            .extract_generated_image(
                &format!("IMAGE_PATH: {}", brain_file.display()),
                Some("sess-1"),
                &cancel,
            )
            .unwrap();
        assert_eq!(got.bytes, expected_bytes);
        let _ = fs::remove_file(&brain_file);

        let output_file = stage.output_dir().join("generated.png");
        fs::write(&output_file, &expected_bytes).unwrap();
        let got = stage.extract_generated_image("", Some("sess-1"), &cancel).unwrap();
        assert_eq!(got.bytes, expected_bytes);

        drop(stage);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn unreported_output_skips_metadata_and_invalid_images_but_never_overrides_a_reported_path() {
        let base = std::env::temp_dir().join(format!("crowbar-image-scan-{}", sys::random_hex(8)));
        ensure_dir(&base, 0o700).unwrap();
        let stage = PrivateStagingDir::create(&base, 3, &[]).unwrap();
        let session = stage.root().join(BRAIN_SUBDIR).join("current");
        ensure_dir(&session, 0o700).unwrap();
        fs::write(session.join("00-metadata.json"), b"{}").unwrap();
        fs::write(session.join("01-partial.png"), b"\x89PNG\r\n\x1a\n").unwrap();
        let png = sample_png();
        fs::write(session.join("02-result"), &png).unwrap();

        let cancel = CancelHandle::new();
        let got = stage.extract_generated_image("", Some("current"), &cancel).unwrap();
        assert_eq!(got.bytes, png);
        for malformed in ["IMAGE_PATH:", "image_path: <>", "IMAGE_PATH: image\0.png"] {
            assert!(
                stage
                    .extract_generated_image(malformed, Some("current"), &cancel)
                    .is_err()
            );
        }
        let reported = format!("IMAGE_PATH: {}", session.join("01-partial.png").display());
        assert!(
            stage
                .extract_generated_image(&reported, Some("current"), &cancel)
                .is_err()
        );
        assert!(cancel.cancel());
        let stopped = stage.extract_generated_image("", Some("current"), &cancel).unwrap_err();
        assert_eq!(stopped.kind, crate::image_gen::ImageGenErrorKind::Cancelled);

        drop(stage);
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn unreported_output_refuses_an_oversized_scan_without_limiting_a_single_reported_image() {
        let base = std::env::temp_dir().join(format!("crowbar-image-limit-{}", sys::random_hex(8)));
        ensure_dir(&base, 0o700).unwrap();
        let stage = PrivateStagingDir::create(&base, 4, &[]).unwrap();
        let cancel = CancelHandle::new();
        let image = stage.output_dir().join("image.png");
        let png = sample_png();
        fs::write(&image, &png).unwrap();
        for i in 1..MAX_IMAGE_CANDIDATES {
            fs::write(stage.output_dir().join(i.to_string()), b"{}").unwrap();
        }
        assert_eq!(stage.extract_generated_image("", None, &cancel).unwrap().bytes, png);
        fs::write(stage.output_dir().join("extra"), b"{}").unwrap();
        let err = stage.extract_generated_image("", None, &cancel).unwrap_err();
        assert!(err.message.contains("too many"));
        let reported = format!("IMAGE_PATH: {}", image.display());
        assert_eq!(
            stage.extract_generated_image(&reported, None, &cancel).unwrap().bytes,
            png
        );
        drop(stage);
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn native_image_act_gate_allows_only_expected_native_tool() {
        assert!(is_expected_native_image_act(
            "generate_image",
            Some("other"),
            Some("generate_image"),
            true
        ));
        assert!(is_expected_native_image_act(
            "generate_image",
            Some("other"),
            Some("Generate image"),
            true
        ));
        assert!(is_expected_native_image_act(
            "generate_image",
            Some("other"),
            Some("Run generate_image"),
            true
        ));
        for title in [
            "Generating arbitrary output",
            "another_generate_image",
            "Run generate_image then list",
            "Generate image metadata",
        ] {
            assert!(
                !is_expected_native_image_act("generate_image", Some("other"), Some(title), true),
                "{title}"
            );
        }
        assert!(is_expected_native_image_act("generate_image", None, None, false));
        assert!(!is_expected_native_image_act("generate_image", None, None, true));
        assert!(!is_expected_native_image_act(
            "generate_image",
            Some("command"),
            Some("generate_image"),
            true
        ));
        assert!(!is_expected_native_image_act(
            "generate_image",
            Some("read"),
            Some("read_file"),
            true
        ));
        assert!(!is_expected_native_image_act(
            "generate_image",
            Some("other"),
            Some("MCP Tool generate_image"),
            true
        ));
        assert!(!is_expected_native_image_act(
            "generate_image",
            Some("other"),
            Some("invoke_subagent"),
            true
        ));
        assert!(!is_expected_native_image_act(
            "generate_image",
            Some("other"),
            Some("Subagent"),
            true
        ));
    }
}
