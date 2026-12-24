// SPDX-License-Identifier: MIT
//! Authoring tools for editable theme palettes.

mod comparison;
mod contrast;
mod formats;
mod plan;
mod plane;
mod roles;
mod vision;

pub use comparison::{Difference, differences};
pub use contrast::{Measurement, measurements};
pub use formats::{
    ColorFormat, MAX_CHROMA, SrgbGamut, Swatch, from_oklch as oklch_to_rgb, max_srgb_chroma, oklch as rgb_to_oklch,
    ramp, retone,
};
pub use plan::{ColorPlan, Link, counterpart};
pub use plane::{ColorPlane, ContrastTargets};
pub use roles::{Group, Role};
pub use vision::Vision;

#[cfg(test)]
mod tests;
