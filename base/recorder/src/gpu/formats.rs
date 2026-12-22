// SPDX-License-Identifier: MIT
//! Which of the formats Fulcrum offers a buffer is made in.

/// Rows with no tiling.
#[cfg(test)]
const LINEAR: u64 = 0;
/// The modifier that says nothing about the layout.
pub(super) const UNSPECIFIED: u64 = 0x00ff_ffff_ffff_ffff;

pub(super) const XRGB8888: u32 = u32::from_le_bytes(*b"XR24");
const ARGB8888: u32 = u32::from_le_bytes(*b"AR24");
const XBGR8888: u32 = u32::from_le_bytes(*b"XB24");
const ABGR8888: u32 = u32::from_le_bytes(*b"AB24");

const PREFERRED: [u32; 4] = [XRGB8888, ARGB8888, XBGR8888, ABGR8888];

/// A DRM format and the modifiers offered for it, as in `dmabuf_format`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Format {
    pub(crate) fourcc: u32,
    pub(crate) modifiers: Vec<u64>,
}

/// The offered formats of 8 bits a colour that this GPU can sample, the best
/// first. The modifiers of each are those both sides know, and the one that
/// leaves the layout unsaid stands only where there is no other.
pub(super) fn choose(offered: &[Format], sampled: &[(u32, u64)]) -> Vec<Format> {
    PREFERRED
        .iter()
        .filter_map(|&fourcc| {
            let mut modifiers: Vec<u64> = Vec::new();
            for &modifier in offered
                .iter()
                .filter(|format| format.fourcc == fourcc)
                .flat_map(|format| &format.modifiers)
            {
                if sampled.contains(&(fourcc, modifier)) && !modifiers.contains(&modifier) {
                    modifiers.push(modifier);
                }
            }
            if modifiers.iter().any(|modifier| *modifier != UNSPECIFIED) {
                modifiers.retain(|modifier| *modifier != UNSPECIFIED);
            }
            (!modifiers.is_empty()).then_some(Format { fourcc, modifiers })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn fourcc() -> impl Strategy<Value = u32> {
        prop::sample::select(vec![
            XRGB8888,
            ARGB8888,
            XBGR8888,
            ABGR8888,
            u32::from_le_bytes(*b"AR30"),
        ])
    }

    fn modifier() -> impl Strategy<Value = u64> {
        prop::sample::select(vec![LINEAR, UNSPECIFIED, 1, 2, 3])
    }

    proptest! {
        #[test]
        fn a_choice_is_offered_and_sampled_and_misses_nothing_usable(
            offered in prop::collection::vec(
                (fourcc(), prop::collection::vec(modifier(), 0..5)).prop_map(|(fourcc, modifiers)| Format { fourcc, modifiers }),
                0..6,
            ),
            sampled in prop::collection::vec((fourcc(), modifier()), 0..12),
        ) {
            let chosen = choose(&offered, &sampled);
            let is_offered = |fourcc: u32, modifier: u64| {
                offered.iter().any(|format| format.fourcc == fourcc && format.modifiers.contains(&modifier))
            };
            for format in &chosen {
                prop_assert!(!format.modifiers.is_empty());
                for &modifier in &format.modifiers {
                    prop_assert!(is_offered(format.fourcc, modifier) && sampled.contains(&(format.fourcc, modifier)));
                    prop_assert!(modifier != UNSPECIFIED || format.modifiers.len() == 1);
                }
            }
            for &(fourcc, modifier) in &sampled {
                if PREFERRED.contains(&fourcc) && is_offered(fourcc, modifier) {
                    let format = chosen.iter().find(|format| format.fourcc == fourcc);
                    let kept = format.is_some_and(|format| format.modifiers.contains(&modifier));
                    prop_assert!(kept || (modifier == UNSPECIFIED && format.is_some()));
                }
            }
            let order: Vec<_> = chosen
                .iter()
                .filter_map(|format| PREFERRED.iter().position(|fourcc| *fourcc == format.fourcc))
                .collect();
            prop_assert!(order.is_sorted());
        }
    }
}
