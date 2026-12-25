use std::sync::{Mutex, PoisonError};

const AT_ONCE: usize = 4;

/// What `each` makes of every item, in the items' order, a few at a time, so
/// that one vendor that is slow to answer costs its own time alone.
pub(super) fn side_by_side<T: Send, R: Send>(items: Vec<T>, each: impl Fn(T) -> R + Sync) -> Vec<R> {
    let workers = items.len().min(AT_ONCE);
    let waiting = Mutex::new(items.into_iter().enumerate());
    let next = || waiting.lock().unwrap_or_else(PoisonError::into_inner).next();
    let done = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while let Some((at, item)) = next() {
                    let made = each(item);
                    done.lock().unwrap_or_else(PoisonError::into_inner).push((at, made));
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap_or_else(PoisonError::into_inner);
    done.sort_by_key(|(at, _)| *at);
    done.into_iter().map(|(_, made)| made).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn a_few_run_at_once() {
        let together = Barrier::new(AT_ONCE);
        let waited = side_by_side(vec![(); AT_ONCE * 2], |()| together.wait().is_leader());
        assert_eq!(waited.iter().filter(|led| **led).count(), 2);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(32))]

        #[test]
        fn every_item_is_made_once_in_its_place_and_never_more_than_a_few_at_once(items in prop::collection::vec(any::<u8>(), 0..20)) {
            let (now, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
            let made = side_by_side(items.clone(), |item| {
                most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                std::thread::yield_now();
                now.fetch_sub(1, Ordering::SeqCst);
                u32::from(item) + 1
            });
            prop_assert_eq!(made, items.iter().map(|item| u32::from(*item) + 1).collect::<Vec<_>>());
            prop_assert!(most.into_inner() <= AT_ONCE);
        }
    }
}
