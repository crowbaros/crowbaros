// SPDX-License-Identifier: MIT
//! C libraries loaded at run time, and tables of their functions. A library
//! that was opened is never closed, so every function taken from it stays
//! valid for the life of the process.

use super::error::Error;
use std::ffi::{CStr, c_void};

pub(super) struct Library(&'static libloading::Library);

impl Library {
    /// Opens the first of `names` that loads.
    pub(super) fn open(names: &[&str]) -> Result<Self, Error> {
        names
            .iter()
            .find_map(|name| {
                // SAFETY: the names are those of the system's graphics
                // libraries, whose initializers any program may run.
                unsafe { libloading::Library::new(name) }.ok()
            })
            .map(|library| Self(Box::leak(Box::new(library))))
            .ok_or_else(|| Error::Missing(names.first().copied().unwrap_or_default().to_owned()))
    }

    /// The address of a symbol, or null.
    pub(super) fn symbol(&self, name: &CStr) -> *mut c_void {
        // SAFETY: the symbol is only taken as an address here.
        unsafe { self.0.get::<*mut c_void>(name.to_bytes_with_nul()) }.map_or(std::ptr::null_mut(), |symbol| *symbol)
    }
}

/// The entries a driver writes into a list with this much room. `fill` gives
/// the list to the driver, and says how many entries it wrote, or nothing when
/// it failed. Entries it did not write are left out.
pub(super) fn listed<T: Clone>(room: usize, empty: &T, fill: impl FnOnce(&mut [T]) -> Option<usize>) -> Vec<T> {
    let mut list = vec![empty.clone(); room];
    let written = fill(&mut list).unwrap_or(0);
    list.truncate(written);
    list
}

/// Declares a table of C functions. Each is looked up by the name beside it,
/// and the table loads only if all of them are found.
macro_rules! functions {
    ($(#[$meta:meta])* $table:ident { $( $name:ident = $symbol:literal ($($ty:ty),* $(,)?) $(-> $ret:ty)?; )* }) => {
        $(#[$meta])*
        pub(super) struct $table {
            $( pub(super) $name: unsafe extern "C" fn($($ty),*) $(-> $ret)?, )*
        }

        impl $table {
            pub(super) fn load(
                lookup: impl Fn(&std::ffi::CStr) -> *mut std::ffi::c_void,
            ) -> Result<Self, $crate::gpu::error::Error> {
                Ok($table {
                    $(
                        $name: {
                            let address = lookup($symbol);
                            if address.is_null() {
                                return Err($crate::gpu::error::Error::Missing($symbol.to_string_lossy().into_owned()));
                            }
                            // SAFETY: the symbol of this name has this C
                            // signature, as its header declares.
                            unsafe {
                                std::mem::transmute::<
                                    *mut std::ffi::c_void,
                                    unsafe extern "C" fn($($ty),*) $(-> $ret)?,
                                >(address)
                            }
                        },
                    )*
                })
            }
        }
    };
}

pub(super) use functions;

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn only_what_the_driver_wrote_is_in_the_list(
            room in 0..12_usize, wrote in 0..12_usize, claimed in 0..20_usize, failed in any::<bool>(),
        ) {
            let list = listed(room, &0, |list| {
                for entry in list.iter_mut().take(wrote) {
                    *entry = 7;
                }
                (!failed).then_some(claimed)
            });
            prop_assert_eq!(list.len(), if failed { 0 } else { claimed.min(room) });
            prop_assert!(list.iter().skip(wrote).all(|entry| *entry == 0));
        }
    }
}
