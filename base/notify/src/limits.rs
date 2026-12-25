//! How many notifications the service passes on. Each app's name has a
//! bucket of tokens, and so do all apps together: a notification takes one
//! from each, and they fill again with time. A flood from one app, or from
//! many processes that each send one, is bounded, and what is over is never
//! drawn.

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// One app may send this many at once, and then one a second.
pub(crate) const APP_BURST: u64 = 5;
const APP_PER_SECOND: u64 = 1;
/// All apps together may send this many at once, and then four a second.
const ALL_BURST: u64 = 20;
const ALL_PER_SECOND: u64 = 4;
/// The most apps' buckets kept. A full bucket holds nothing worth keeping,
/// so those go first when there are more.
const MAX_APPS: usize = 64;
/// A token, in the thousandths a bucket counts in, so it fills by whole
/// milliseconds and loses nothing to rounding.
const TOKEN: u64 = 1000;

/// Tokens that fill with time, up to a burst.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bucket {
    /// Thousandths of a token.
    held: u64,
    at: Instant,
}

impl Bucket {
    pub(crate) fn full(burst: u64, now: Instant) -> Self {
        Self {
            held: burst * TOKEN,
            at: now,
        }
    }

    /// Adds what the whole milliseconds since it last filled bring: at
    /// `per_second` tokens a second, `per_second` thousandths a millisecond.
    pub(crate) fn fill(&mut self, burst: u64, per_second: u64, now: Instant) {
        let ms = now
            .saturating_duration_since(self.at)
            .as_millis()
            .min(u128::from(u32::MAX)) as u64;
        self.held = (self.held + ms * per_second).min(burst * TOKEN);
        self.at += Duration::from_millis(ms);
    }

    pub(crate) fn ready(&self) -> bool {
        self.held >= TOKEN
    }

    pub(crate) fn take(&mut self) -> bool {
        if self.held < TOKEN {
            return false;
        }
        self.held -= TOKEN;
        true
    }
}

/// The buckets, of every app and of all.
#[derive(Debug)]
pub(crate) struct Limits {
    all: Bucket,
    apps: HashMap<String, Bucket>,
}

impl Limits {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            all: Bucket::full(ALL_BURST, now),
            apps: HashMap::new(),
        }
    }

    /// Whether `app` may send one more now. When it may, it is counted.
    pub(crate) fn allow(&mut self, app: &str, now: Instant) -> bool {
        self.all.fill(ALL_BURST, ALL_PER_SECOND, now);
        if !self.apps.contains_key(app) && self.apps.len() >= MAX_APPS {
            self.forget_full(now);
        }
        if !self.apps.contains_key(app) && self.apps.len() >= MAX_APPS {
            // Every bucket is in use: the app counts against all alone.
            return self.all.take();
        }
        let bucket = self.apps.entry(app.to_string()).or_insert(Bucket::full(APP_BURST, now));
        bucket.fill(APP_BURST, APP_PER_SECOND, now);
        if bucket.held < TOKEN || self.all.held < TOKEN {
            return false;
        }
        bucket.take() && self.all.take()
    }

    /// Drops the buckets that have filled again: they would start full.
    fn forget_full(&mut self, now: Instant) {
        self.apps.retain(|_, bucket| {
            bucket.fill(APP_BURST, APP_PER_SECOND, now);
            bucket.held < APP_BURST * TOKEN
        });
    }

    #[cfg(test)]
    fn apps(&self) -> usize {
        self.apps.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_app_gets_its_burst_then_one_a_second() {
        let start = Instant::now();
        let mut limits = Limits::new(start);
        let passed = (0..100).filter(|_| limits.allow("flood", start)).count();
        assert_eq!(passed, APP_BURST as usize);
        assert!(!limits.allow("flood", start + Duration::from_millis(500)));
        assert!(limits.allow("flood", start + Duration::from_millis(1000)));
        assert!(!limits.allow("flood", start + Duration::from_millis(1100)));
        assert!(limits.allow("other", start + Duration::from_millis(1100)));
    }

    #[test]
    fn a_flood_under_many_names_is_bounded_by_all() {
        let start = Instant::now();
        let mut limits = Limits::new(start);
        let passed = (0..1000).filter(|n| limits.allow(&format!("app-{n}"), start)).count();
        assert_eq!(passed, ALL_BURST as usize);
        let later = start + Duration::from_secs(1);
        let passed = (1000..2000)
            .filter(|n| limits.allow(&format!("app-{n}"), later))
            .count();
        assert_eq!(passed, ALL_PER_SECOND as usize);
        assert!(limits.apps() <= MAX_APPS);
    }

    #[test]
    fn over_ten_seconds_a_flood_passes_at_most_its_burst_and_rate() {
        let start = Instant::now();
        let mut limits = Limits::new(start);
        let passed = (0..=10_000)
            .filter(|n| limits.allow("flood", start + Duration::from_millis(*n)))
            .count();
        assert_eq!(passed, APP_BURST as usize + 10);
    }

    #[test]
    fn a_bucket_fills_no_more_than_its_burst() {
        let start = Instant::now();
        let later = start + Duration::from_secs(3600);
        let mut limits = Limits::new(start);
        for now in [start, later] {
            let passed = (0..100).filter(|_| limits.allow("app", now)).count();
            assert_eq!(passed, APP_BURST as usize);
        }
        let mut limits = Limits::new(start);
        for (names, now) in [(0..1000, start), (1000..2000, later)] {
            let passed = names.filter(|n| limits.allow(&format!("app-{n}"), now)).count();
            assert_eq!(passed, ALL_BURST as usize);
        }
    }
}
