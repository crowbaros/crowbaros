use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;
use std::fs::Metadata;
use std::os::unix::fs::MetadataExt;
use std::time::SystemTime;

#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct DirectoryIdentity(pub String);

impl<'de> Deserialize<'de> for DirectoryIdentity {
    fn deserialize<D: Deserializer<'de>>(value: D) -> Result<Self, D::Error> {
        let identity = String::deserialize(value)?;
        if identity.is_empty() {
            return Err(serde::de::Error::custom("Missing folder identity."));
        }
        Ok(Self(identity))
    }
}

impl fmt::Debug for DirectoryIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DirectoryIdentity")
    }
}

impl From<&Metadata> for DirectoryIdentity {
    fn from(metadata: &Metadata) -> Self {
        Self(directory_identity(
            metadata.dev(),
            metadata.ino(),
            metadata.created().ok(),
        ))
    }
}

fn directory_identity(device: u64, inode: u64, created: Option<SystemTime>) -> String {
    match created.and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok()) {
        Some(time) => format!("{device}:{inode}:{}", time.as_nanos()),
        None => format!("{device}:{inode}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_recycled_directory_inode_with_a_new_creation_time_has_another_identity() {
        let first = SystemTime::UNIX_EPOCH + Duration::from_secs(1);
        let second = first + Duration::from_nanos(1);
        assert_eq!(directory_identity(2, 8, Some(first)), "2:8:1000000000");
        assert_eq!(directory_identity(2, 8, Some(second)), "2:8:1000000001");
        assert_eq!(directory_identity(2, 8, None), "2:8");
        assert_ne!(directory_identity(2, 8, None), directory_identity(3, 8, None));
        assert_ne!(directory_identity(2, 8, None), directory_identity(2, 9, None));
    }
}
