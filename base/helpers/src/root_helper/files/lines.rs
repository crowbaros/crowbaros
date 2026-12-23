//! Which lines a change to a file takes out and puts in, and how the ask
//! shows one. A line stands as it is unless something in it could not be
//! seen, and then it is quoted as a command's word is.

use crate::root_helper::quote::{misorders, quote_in_order};
use std::cmp::Ordering;

/// Most changed lines an ask shows, over all its files.
pub(super) const MAX_SHOWN: usize = 120;
/// How many characters of a line count as one line shown.
pub(super) const SHOWN_WIDTH: usize = 100;

/// One line that a change takes out of a file or puts into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ChangedLine<'a> {
    pub(super) added: bool,
    /// Where it stands, from 1: in the file as it was for a line taken out,
    /// and in the file as it becomes for one put in.
    pub(super) number: usize,
    pub(super) text: &'a str,
    /// Whether a line break ends it. Only a file's last line may have none.
    pub(super) ended: bool,
}

impl ChangedLine<'_> {
    /// The line as the ask shows it. No two are shown alike.
    pub(super) fn shown(&self) -> String {
        let line = self.text;
        if line.is_empty() || line.starts_with([' ', '\'', '$']) || line.ends_with(' ') || line.contains(misorders) {
            quote_in_order(line)
        } else {
            line.to_owned()
        }
    }

    /// How many of the lines an ask may show this one takes.
    pub(super) fn room(&self) -> usize {
        self.shown().chars().count().div_ceil(SHOWN_WIDTH).max(1)
    }
}

/// The lines that turn `before` into `after`, in order, or `None` when there
/// are more than `most` of them. With no such limit there is always an
/// answer. The other way round gives the same lines.
pub(super) fn changed<'a>(before: &'a str, after: &'a str, most: usize) -> Option<Vec<ChangedLine<'a>>> {
    let (old, new): (Vec<&str>, Vec<&str>) = (
        before.split_inclusive('\n').collect(),
        after.split_inclusive('\n').collect(),
    );
    let (removed, added) = if old.cmp(&new) == Ordering::Greater {
        let (added, removed) = shortest(&new, &old, most)?;
        (removed, added)
    } else {
        shortest(&old, &new, most)?
    };
    let line = |lines: &[&'a str], at: usize, added: bool| {
        let text = lines[at];
        ChangedLine {
            added,
            number: at + 1,
            text: text.strip_suffix('\n').unwrap_or(text),
            ended: text.ends_with('\n'),
        }
    };
    let mut lines = Vec::with_capacity(removed.len() + added.len());
    let (mut removed, mut added) = (removed.into_iter().peekable(), added.into_iter().peekable());
    let (mut at_old, mut at_new) = (0, 0);
    while removed.peek().is_some() || added.peek().is_some() {
        if removed.next_if_eq(&at_old).is_some() {
            lines.push(line(&old, at_old, false));
            at_old += 1;
        } else if added.next_if_eq(&at_new).is_some() {
            lines.push(line(&new, at_new, true));
            at_new += 1;
        } else {
            at_old += 1;
            at_new += 1;
        }
    }
    Some(lines)
}

type Places = (Vec<usize>, Vec<usize>);

/// The fewest places to take out of `old` and put into `new`, each in
/// order, by Myers' greedy search.
fn shortest(old: &[&str], new: &[&str], most: usize) -> Option<Places> {
    let start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let end = old[start..]
        .iter()
        .rev()
        .zip(new[start..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (a, b) = (&old[start..old.len() - end], &new[start..new.len() - end]);
    let most = most.min(a.len() + b.len());
    let middle = most + 1;
    let mut reached = vec![0_usize; 2 * middle + 1];
    let mut passed: Vec<Vec<usize>> = Vec::new();
    for steps in 0..=most {
        passed.push(reached[middle - steps - 1..=middle + steps + 1].to_vec());
        for diagonal in (middle - steps..=middle + steps).step_by(2) {
            let down = goes_down(&reached, diagonal, middle, steps);
            let mut x = if down {
                reached[diagonal + 1]
            } else {
                reached[diagonal - 1] + 1
            };
            let mut y = x + middle - diagonal;
            while x < a.len() && y < b.len() && a[x] == b[y] {
                x += 1;
                y += 1;
            }
            reached[diagonal] = x;
            if x >= a.len() && y >= b.len() {
                let (removed, added) = walk_back(&passed, (a.len(), b.len()));
                let from_start = |places: Vec<usize>| places.into_iter().rev().map(|at| at + start).collect();
                return Some((from_start(removed), from_start(added)));
            }
        }
    }
    None
}

fn goes_down(reached: &[usize], diagonal: usize, middle: usize, steps: usize) -> bool {
    diagonal == middle - steps || (diagonal != middle + steps && reached[diagonal - 1] < reached[diagonal + 1])
}

/// Goes back over `passed`, which holds for each step only the diagonals it
/// could look at, so that keeping them costs by the lines that change and not
/// by the length of the files.
fn walk_back(passed: &[Vec<usize>], (mut x, mut y): (usize, usize)) -> Places {
    let (mut removed, mut added) = (Vec::new(), Vec::new());
    for (steps, reached) in passed.iter().enumerate().skip(1).rev() {
        let middle = steps + 1;
        let diagonal = middle + x - y;
        if goes_down(reached, diagonal, middle, steps) {
            x = reached[diagonal + 1];
            y = x + middle - (diagonal + 1);
            added.push(y);
        } else {
            x = reached[diagonal - 1];
            y = x + middle - (diagonal - 1);
            removed.push(x);
        }
    }
    (removed, added)
}
