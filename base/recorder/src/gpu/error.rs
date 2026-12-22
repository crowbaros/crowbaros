// SPDX-License-Identifier: MIT
use std::fmt;

/// Why the GPU could not be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Error {
    /// A library, or a function of one, is not on this machine.
    Missing(String),
    /// The GPU or its driver cannot do what a recording needs.
    Unsupported(String),
    /// The card has no H.264 encoder.
    NoEncoder,
    /// Other programs use every encoder session the driver allows.
    SessionLimit,
    /// The driver speaks an older NVENC than this program, as (major, minor).
    DriverTooOld { offered: (u32, u32), needed: (u32, u32) },
    /// The GPU was reset or is gone. Everything made on it is lost.
    DeviceLost,
    /// A call failed.
    Failed(String),
}

impl Error {
    pub(super) fn failed(call: &str, detail: impl fmt::Display) -> Self {
        Self::Failed(format!("{call} failed: {detail}"))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(name) => write!(f, "{name} is not available"),
            Self::Unsupported(what) => write!(f, "the GPU cannot record: {what}"),
            Self::NoEncoder => write!(f, "the graphics card has no H.264 encoder"),
            Self::SessionLimit => write!(f, "other programs use every video encoder session"),
            Self::DriverTooOld { offered, needed } => write!(
                f,
                "the NVIDIA driver offers NVENC {}.{}, and {}.{} is needed",
                offered.0, offered.1, needed.0, needed.1
            ),
            Self::DeviceLost => write!(f, "the GPU was reset"),
            Self::Failed(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}
