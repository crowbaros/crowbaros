pub(crate) type ClientId = u64;

pub(crate) type SurfaceId = u64;

pub(crate) type RegionId = u64;

pub(crate) type PoolId = u64;

pub(crate) type BufferId = u64;

pub(crate) type PositionerId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct SourceId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct OfferId(pub u64);

pub(crate) type PrimarySourceId = u64;

pub(crate) type PrimaryOfferId = u64;

pub(crate) type ParamsId = u64;

pub(crate) type InhibitorId = u64;

pub(crate) type ExportId = u64;

pub(crate) type ImportId = u64;

pub(crate) type TimelineId = u64;

pub(crate) type VirtualDeviceId = u64;

pub(crate) type WlrManagerId = u64;

pub(crate) type WlrHandleId = u64;

pub(crate) type ToplevelListId = u64;

pub(crate) type ToplevelHandleId = u64;

pub(crate) type CaptureSourceId = u64;

pub(crate) type CaptureSessionId = u64;

pub(crate) type CaptureFrameId = u64;

pub(crate) type CursorSessionId = u64;

/// A name no client can guess: 128 random bits from the kernel, as hex.
pub(crate) fn random_handle() -> rustix::io::Result<String> {
    let mut bytes = [0u8; 16];
    let mut filled = 0;
    while filled < bytes.len() {
        filled += rustix::rand::getrandom(&mut bytes[filled..], rustix::rand::GetRandomFlags::empty())?;
    }
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// A window's name on the control channel.
pub fn window_id(surface: SurfaceId) -> String {
    format!("0x{surface:x}")
}

pub(crate) fn parse_window_id(text: &str) -> Option<SurfaceId> {
    let digits = text.strip_prefix("0x")?;
    (!digits.is_empty() && digits.len() <= 16)
        .then(|| u64::from_str_radix(digits, 16).ok())
        .flatten()
}
