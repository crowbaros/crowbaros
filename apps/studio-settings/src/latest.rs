// SPDX-License-Identifier: MIT
//! Orders readings of the machine that reach a page from several threads, so
//! a slow one never replaces a newer one.

use std::time::Instant;

/// A reading with the moment it began. A change made since may be missing.
#[derive(Debug, Clone)]
pub(crate) struct Begun<T> {
    pub(crate) at: Instant,
    pub(crate) value: T,
}

impl<T> Begun<T> {
    pub(crate) fn read(read: impl FnOnce() -> T) -> Self {
        Self {
            at: Instant::now(),
            value: read(),
        }
    }
}

/// When the newest reading a page has taken began.
#[derive(Debug, Default)]
pub(crate) struct Latest(Option<Instant>);

impl Latest {
    /// Takes a reading begun `at` this moment, and returns false for one the
    /// page must not show, since it has taken a newer one.
    pub(crate) fn take(&mut self, at: Instant) -> bool {
        let newest = self.0.is_none_or(|latest| at >= latest);
        if newest {
            self.0 = Some(at);
        }
        newest
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn only_a_reading_begun_no_earlier_than_the_newest_is_taken() {
        let start = Instant::now();
        let mut latest = Latest::default();
        let mut newest = None;
        for step in [3, 1, 3, 2, 5, 4, 0, 6] {
            let taken = latest.take(start + Duration::from_secs(step));
            assert_eq!(taken, newest.is_none_or(|newest| step >= newest), "{step}");
            newest = newest.max(Some(step));
        }
    }

    #[test]
    fn a_reading_is_dated_from_before_it_was_read() {
        let mut during = None;
        let reading = Begun::read(|| during = Some(Instant::now()));
        assert!(reading.at <= during.unwrap());
    }
}
