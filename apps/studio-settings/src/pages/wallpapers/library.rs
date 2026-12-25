// SPDX-License-Identifier: MIT
//! Which of the wallpapers the page shows.

use crate::pages::appearance::state::{Choice, Listed, title};
use crowbar_theme::wallpaper::Plain;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Filter {
    #[default]
    All,
    Theme,
    Generated,
    Added,
}

impl Filter {
    pub(super) const ALL: [Self; 4] = [Self::All, Self::Theme, Self::Generated, Self::Added];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Theme => "Current theme",
            Self::Generated => "Generated",
            Self::Added => "My images",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Item {
    Plain(Plain),
    Picture(usize),
}

#[derive(Default)]
pub(super) struct Library {
    pub(super) filter: Filter,
    pub(super) query: String,
    theme: String,
    results: Vec<Item>,
    elsewhere: bool,
}

fn matches(text: &str, query: &str) -> bool {
    let text = text.to_lowercase();
    query.split_whitespace().all(|word| text.contains(word))
}

impl Library {
    pub(super) fn theme(&self) -> &str {
        &self.theme
    }

    pub(super) fn results(&self) -> &[Item] {
        &self.results
    }

    pub(super) fn matches_elsewhere(&self) -> bool {
        self.elsewhere
    }

    pub(super) fn read(&mut self, listed: &[Listed], theme: &str) {
        theme.clone_into(&mut self.theme);
        self.results = self.found(self.filter, listed);
        let all = self.filter == Filter::All;
        self.elsewhere = !all && self.results.is_empty() && !self.found(Filter::All, listed).is_empty();
    }

    pub(super) fn position(&self, choice: &Choice, listed: &[Listed]) -> Option<usize> {
        self.results.iter().position(|item| match (item, choice) {
            (Item::Plain(kind), Choice::Plain(chosen)) => kind == chosen,
            (Item::Picture(index), Choice::Picture(source)) => listed
                .get(*index)
                .is_some_and(|listed| listed.file.places.contains(source)),
            _ => false,
        })
    }

    fn found(&self, filter: Filter, listed: &[Listed]) -> Vec<Item> {
        let query = self.query.to_lowercase();
        let with_plain = matches!(filter, Filter::All | Filter::Theme);
        let plain = Plain::ALL
            .into_iter()
            .filter(|kind| with_plain && matches(&format!("{} color", kind.label()), &query));
        let pictures = listed.iter().enumerate().filter(|(_, Listed { file, .. })| {
            let shown = match filter {
                Filter::All => true,
                Filter::Theme => file.in_theme(&self.theme),
                Filter::Generated => file.is_generated(),
                Filter::Added => file.is_added(),
            };
            let words = || format!("{} {} {}", title(file.source()), file.source(), file.themes.join(" "));
            shown && (query.is_empty() || matches(&words(), &query))
        });
        let pictures = pictures.map(|(index, _)| Item::Picture(index));
        plain.map(Item::Plain).chain(pictures).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::appearance::state::PictureFile;
    use crowbar_actions::appearance::WallpaperFile;

    fn listed(places: &[&str], themes: &[&str]) -> Listed {
        let file = WallpaperFile {
            places: places.iter().map(|place| place.parse().unwrap()).collect(),
            themes: themes.iter().map(|&name| name.into()).collect(),
            file: places[0].into(),
        };
        Listed {
            picture: PictureFile::read(file.file.clone()),
            file,
        }
    }

    fn library() -> Vec<Listed> {
        vec![
            listed(&["nord/fjord.webp", "coast/fjord.webp"], &["Nord", "Coast"]),
            listed(&["@generated/misty-coast.png"], &[]),
            listed(&["@added/IMG_2031.jpg"], &[]),
            listed(&["dusk/rain-delay.webp", "@added/rain.webp"], &["Dusk"]),
        ]
    }

    fn shown(filter: Filter, query: &str) -> (Vec<String>, bool) {
        let listed = library();
        let mut library = Library {
            filter,
            query: query.into(),
            ..Library::default()
        };
        library.read(&listed, "nord");
        let name = |item: &Item| match item {
            Item::Plain(kind) => kind.label().to_owned(),
            Item::Picture(index) => listed[*index].file.source().to_string(),
        };
        (
            library.results().iter().map(name).collect(),
            library.matches_elsewhere(),
        )
    }

    #[test]
    fn filters_and_search_agree_on_what_a_picture_is() {
        assert_eq!(shown(Filter::All, "").0.len(), 6);
        for (filter, query, expected) in [
            (Filter::Theme, "", vec!["Solid", "Gradient", "nord/fjord.webp"]),
            (Filter::Generated, "", vec!["@generated/misty-coast.png"]),
            (Filter::Added, "", vec!["@added/IMG_2031.jpg", "dusk/rain-delay.webp"]),
            (
                Filter::All,
                "  COAST ",
                vec!["nord/fjord.webp", "@generated/misty-coast.png"],
            ),
            (Filter::All, "rain dusk", vec!["dusk/rain-delay.webp"]),
            (Filter::All, "grad", vec!["Gradient"]),
        ] {
            let expected: Vec<_> = expected.into_iter().map(str::to_owned).collect();
            assert_eq!(shown(filter, query), (expected, false), "{filter:?} {query}");
        }
        assert_eq!(shown(Filter::All, "nothing here"), (Vec::new(), false));
        assert_eq!(shown(Filter::Generated, "nothing here"), (Vec::new(), false));
        assert_eq!(shown(Filter::Generated, "fjord"), (Vec::new(), true));
    }

    #[test]
    fn a_shared_picture_is_marked_wherever_the_desktop_took_it_from() {
        let listed = library();
        let mut library = Library::default();
        library.read(&listed, "nord");
        for place in ["nord/fjord.webp", "coast/fjord.webp"] {
            let choice = Choice::Picture(place.parse().unwrap());
            assert_eq!(library.position(&choice, &listed), Some(2), "{place}");
        }
        let gone = Choice::Picture("nord/lake.webp".parse().unwrap());
        assert_eq!(library.position(&gone, &listed), None);
    }
}
