use crate::commands::ago;
use crate::connection::{Connection, plain};
use crate::render::refused;
use crowbar_protocol::lever::{ClientRequest, Reply, ThreadOffer, ThreadRequest, thread_offers};
use std::io::{Result, Write, stderr};
use std::time::{SystemTime, UNIX_EPOCH};

const SHOWN: usize = 9;

pub(crate) enum Picked {
    Thread(String),
    None,
}

pub(crate) struct ThreadPicker {
    offers: Vec<ThreadOffer>,
    shown: Vec<usize>,
    reader: String,
}

impl ThreadPicker {
    pub(crate) fn open(lever: &mut Connection, thread: &str, request: Option<&ThreadRequest>) -> Result<Self> {
        let listed = lever.request(&ClientRequest::List {
            watch: false,
            archived: false,
        })?;
        let threads = match listed {
            Reply::List { threads } => threads,
            other => {
                refused(&other);
                Vec::new()
            }
        };
        let projects = match lever.request(&ClientRequest::Projects { watch: false })? {
            Reply::Projects { projects, hidden, .. } => [projects, hidden].concat(),
            _ => Vec::new(),
        };
        let name = |id: &str| projects.iter().find(|p| p.id == id).map(|p| p.name.clone());
        let offers = thread_offers(&threads, thread, name);
        let reader = threads
            .iter()
            .find(|t| t.thread == thread)
            .map_or_else(String::new, |t| {
                let names: Vec<_> = [&t.harness_name, &t.model]
                    .into_iter()
                    .flatten()
                    .map(|name| plain(name))
                    .collect();
                names.join(" · ")
            });
        let mut picker = Self {
            offers,
            shown: Vec::new(),
            reader,
        };
        let first = request.map_or_default(|request| request.first_search(&picker.offers).to_owned());
        picker.list(&first);
        Ok(picker)
    }

    fn list(&mut self, words: &str) {
        let found: Vec<_> = (0..self.offers.len())
            .filter(|&index| self.offers[index].matches(words))
            .collect();
        let (count, all) = (found.len(), self.offers.len());
        let more = count.saturating_sub(SHOWN);
        self.shown = found.into_iter().take(SHOWN).collect();
        if all == 0 {
            eprintln!("  You have no other thread to choose.");
        } else if count == 0 {
            eprintln!("  No thread matches {}. Press Enter to clear the search.", plain(words));
        } else if count < all {
            eprintln!(
                "  Search: {} · {count} of {all} threads. Press Enter to clear it.",
                plain(words)
            );
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |now| now.as_secs());
        let mut leaves = false;
        for (place, &index) in self.shown.iter().enumerate() {
            let offer = &self.offers[index];
            let mark = if offer.new_recipient { " *" } else { "" };
            leaves |= offer.new_recipient;
            eprintln!(
                "  {}. {} · {} · {}{mark}",
                place + 1,
                plain(&offer.choice.title),
                offer.choice.project.as_deref().map_or("No project".into(), plain),
                ago(now.saturating_sub(u64::try_from(offer.updated).unwrap_or(now))),
            );
        }
        if more > 0 {
            eprintln!("  {more} more. Type words from a title or project to find one.");
        }
        if leaves {
            let reader = if self.reader.is_empty() {
                "this thread's Model"
            } else {
                &self.reader
            };
            eprintln!("  * Written with another harness or Model. Its text goes to {reader}.");
        }
        self.prompt();
    }

    fn prompt(&self) {
        let choices = match self.shown.len() {
            0 if self.offers.is_empty() => "no".to_owned(),
            0 => "words to search / no".to_owned(),
            1 => "1 to allow / words to search / no".to_owned(),
            last => format!("1..{last} to allow / words to search / no"),
        };
        eprint!("Thread [{choices}]: ");
        let _ = stderr().flush();
    }

    pub(crate) fn accept(&mut self, line: &str) -> Option<Picked> {
        let typed = line.trim();
        if typed.eq_ignore_ascii_case("no") {
            return Some(Picked::None);
        }
        match typed.parse::<usize>() {
            Ok(place) if (1..=self.shown.len()).contains(&place) => {
                let offer = &self.offers[self.shown[place - 1]];
                return Some(Picked::Thread(offer.choice.thread.clone()));
            }
            _ => self.list(typed),
        }
        None
    }
}
