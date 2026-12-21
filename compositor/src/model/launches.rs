use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use crate::model::ids::SurfaceId;

/// How long a launch's token may bring a window forward.
pub(crate) const LAUNCH_AGE: Duration = Duration::from_secs(60);

/// The most launches Fulcrum waits on. The oldest goes first.
const MAX_LAUNCHES: usize = 16;

/// The person's launches that no window has answered yet.
#[derive(Default)]
pub(crate) struct Launches {
    /// Each launch's token and when the shell announced it, oldest first.
    tokens: Vec<(String, Instant)>,
    /// Windows that answered a launch before they had anything to show.
    opening: HashMap<SurfaceId, Instant>,
    /// Windows not mapped yet that the person opened from one of the same
    /// app's, and when.
    following: HashMap<SurfaceId, Instant>,
}

impl Launches {
    /// The person launched an app, which holds `token`.
    pub(crate) fn announce(&mut self, token: String, now: Instant) {
        self.tokens.retain(|(_, at)| fresh(*at, now));
        self.opening.retain(|_, at| fresh(*at, now));
        if self.tokens.len() == MAX_LAUNCHES {
            self.tokens.remove(0);
        }
        self.tokens.push((token, now));
    }

    /// Takes the launch `token` stands for, and says when it was announced.
    /// A token answers once.
    pub(crate) fn answer(&mut self, token: &str, now: Instant) -> Option<Instant> {
        let at = self.tokens.iter().position(|(held, _)| held == token)?;
        let (_, announced) = self.tokens.remove(at);
        fresh(announced, now).then_some(announced)
    }

    /// A window that is not mapped yet answered a launch.
    pub(crate) fn open_with(&mut self, surface: SurfaceId, announced: Instant) {
        self.opening.insert(surface, announced);
    }

    /// The person opened a window that is not mapped yet from another.
    pub(crate) fn follow(&mut self, surface: SurfaceId, now: Instant) {
        self.following.retain(|_, at| fresh(*at, now));
        self.following.insert(surface, now);
    }

    /// Whether the person opened a window that is not mapped yet from another.
    pub(crate) fn is_following(&self, surface: SurfaceId, now: Instant) -> bool {
        self.following.get(&surface).is_some_and(|at| fresh(*at, now))
    }

    /// Whether a window that is not mapped yet answered a launch.
    pub(crate) fn is_opening(&self, surface: SurfaceId, now: Instant) -> bool {
        self.opening.get(&surface).is_some_and(|at| fresh(*at, now))
    }

    /// The window mapped or went away.
    pub(crate) fn forget(&mut self, surface: SurfaceId) {
        self.opening.remove(&surface);
        self.following.remove(&surface);
    }
}

fn fresh(announced: Instant, now: Instant) -> bool {
    now.saturating_duration_since(announced) <= LAUNCH_AGE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launch_is_answered_once_and_only_while_it_is_fresh() {
        let start = Instant::now();
        for age in 0..=2 * LAUNCH_AGE.as_secs() {
            let now = start + Duration::from_secs(age);
            let mut launches = Launches::default();
            launches.announce("a".into(), start);
            assert_eq!(launches.answer("b", now), None);
            assert_eq!(launches.answer("a", now).is_some(), age <= LAUNCH_AGE.as_secs());
            assert_eq!(launches.answer("a", now), None);
        }
    }

    #[test]
    fn a_window_opens_for_the_person_only_while_its_launch_is_fresh() {
        let start = Instant::now();
        for age in 0..=2 * LAUNCH_AGE.as_secs() {
            let now = start + Duration::from_secs(age);
            let mut launches = Launches::default();
            launches.open_with(7, start);
            assert!(!launches.is_opening(8, now));
            assert_eq!(launches.is_opening(7, now), age <= LAUNCH_AGE.as_secs());
            launches.follow(9, start);
            assert!(!launches.is_following(7, now));
            assert_eq!(launches.is_following(9, now), age <= LAUNCH_AGE.as_secs());
            launches.forget(9);
            assert!(!launches.is_following(9, now));
            launches.forget(7);
            assert!(!launches.is_opening(7, now));
        }
    }

    #[test]
    fn the_newest_launches_are_kept() {
        let now = Instant::now();
        for count in 0..3 * MAX_LAUNCHES {
            let mut launches = Launches::default();
            for launch in 0..count {
                launches.announce(launch.to_string(), now);
            }
            for launch in 0..count {
                let kept = launch + MAX_LAUNCHES >= count;
                assert_eq!(launches.answer(&launch.to_string(), now).is_some(), kept);
            }
        }
    }
}
