//! A file's hashes, and the checksum one must have: a SHA-256, or a
//! SHA-512 where that is all the origin publishes.

/// The kind of hash a checksum is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Algorithm {
    Sha256,
    Sha512,
}

impl Algorithm {
    /// Its name, as the command shows it.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Sha256 => "SHA-256",
            Self::Sha512 => "SHA-512",
        }
    }
}

/// The checksum a file must have, in lowercase hex, and where it was read.
#[derive(Clone)]
pub(crate) struct Expected {
    pub(crate) algorithm: Algorithm,
    pub(crate) hex: String,
    pub(crate) source: String,
}

impl Expected {
    /// A SHA-256 read from `source`.
    pub(crate) fn sha256(hex: String, source: String) -> Expected {
        Expected {
            algorithm: Algorithm::Sha256,
            hex,
            source,
        }
    }

    /// Whether a file of these hashes is the one expected.
    pub(crate) fn matches(&self, hashes: &Hashes) -> bool {
        hashes.of(self.algorithm) == self.hex
    }
}

/// Both hashes of a file, in lowercase hex.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Hashes {
    pub(crate) sha256: String,
    pub(crate) sha512: String,
}

impl Hashes {
    pub(crate) fn of(&self, algorithm: Algorithm) -> &str {
        match algorithm {
            Algorithm::Sha256 => &self.sha256,
            Algorithm::Sha512 => &self.sha512,
        }
    }
}

/// A SHA-256 as 64 hex digits, in lowercase, or None.
pub(crate) fn sha256_hex(text: &str) -> Option<String> {
    hex_of_length(text, 64)
}

/// A SHA-512 as 128 hex digits, in lowercase, or None.
pub(crate) fn sha512_hex(text: &str) -> Option<String> {
    hex_of_length(text, 128)
}

fn hex_of_length(text: &str, length: usize) -> Option<String> {
    (text.len() == length && text.chars().all(|c| c.is_ascii_hexdigit())).then(|| text.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_matches_only_by_the_hash_of_the_kind_expected() {
        let hashes = Hashes {
            sha256: "1".repeat(64),
            sha512: "2".repeat(128),
        };
        assert!(Expected::sha256("1".repeat(64), String::new()).matches(&hashes));
        let sha512 = Expected {
            algorithm: Algorithm::Sha512,
            hex: "2".repeat(128),
            source: String::new(),
        };
        assert!(sha512.matches(&hashes));
        let wrong = Expected {
            algorithm: Algorithm::Sha512,
            hex: "1".repeat(64),
            source: String::new(),
        };
        assert!(!wrong.matches(&hashes));
    }
}
