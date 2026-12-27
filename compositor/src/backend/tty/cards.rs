use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::log;

struct Card {
    node: PathBuf,
    device: Option<PathBuf>,
    boot: bool,
}

impl Card {
    fn probe(entry: fs::DirEntry) -> Option<Self> {
        let name = entry.file_name();
        let number = name.to_str()?.strip_prefix("card")?;
        if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let device = Path::new("/sys/class/drm").join(name).join("device");
        Some(Self {
            node: entry.path(),
            boot: fs::read_to_string(device.join("boot_vga")).is_ok_and(|value| value.trim() == "1"),
            device: device.canonicalize().ok(),
        })
    }

    fn priority(&self) -> (bool, bool, Option<&Path>, &Path) {
        (!self.boot, self.device.is_none(), self.device.as_deref(), &self.node)
    }
}

fn preferred(cards: &[Card], name: &str, resolve: impl FnOnce(&Path) -> Option<PathBuf>) -> Option<usize> {
    let path = Path::new(name);
    if path.parent() == Some(Path::new("/dev/dri/by-path")) && name.ends_with("-card") {
        let node = resolve(path)?;
        return cards.iter().position(|card| card.node == node);
    }
    cards.iter().position(|card| {
        name.contains(':') && card.device.as_deref().and_then(Path::file_name) == Some(path.as_os_str())
    })
}

fn ordered(mut cards: Vec<Card>, preference: Option<&str>) -> Vec<PathBuf> {
    cards.sort_unstable_by(|a, b| a.priority().cmp(&b.priority()));
    if let Some(name) = preference.map(str::trim).filter(|name| !name.is_empty()) {
        if let Some(index) = preferred(&cards, name, |path| path.canonicalize().ok()) {
            cards[..=index].rotate_right(1);
        } else {
            log::warning!("FULCRUM_PRIMARY_DRM matches no card, using the default order");
        }
    }
    cards.into_iter().map(|card| card.node).collect()
}

pub(super) fn cards() -> Vec<PathBuf> {
    let entries = fs::read_dir("/dev/dri")
        .map_or_default(|entries| entries.filter_map(|entry| Card::probe(entry.ok()?)).collect());
    ordered(entries, std::env::var("FULCRUM_PRIMARY_DRM").ok().as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(number: u8, address: &str, boot: bool) -> Card {
        Card {
            node: format!("/dev/dri/card{number}").into(),
            device: Some(Path::new("/sys/devices/pci0000:00").join(address)),
            boot,
        }
    }

    #[test]
    fn neither_device_numbers_nor_discovery_order_choose_the_main_card() {
        for [a, b, c] in [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
            for (preference, order) in [(None, [b, a, c]), (Some("0000:03:00.0"), [c, b, a])] {
                for first in 0..3 {
                    let mut cards = vec![
                        card(a, "0000:01:00.0", false),
                        card(b, "0000:02:00.0", true),
                        card(c, "0000:03:00.0", false),
                    ];
                    cards.rotate_left(first);
                    assert_eq!(
                        ordered(cards, preference),
                        order.map(|number| PathBuf::from(format!("/dev/dri/card{number}")))
                    );
                }
            }
        }
    }

    #[test]
    fn a_stable_link_selects_the_node_it_resolves_to_this_boot() {
        let link = "/dev/dri/by-path/pci-0000:03:00.0-card";
        for n in [0, 1, 10] {
            let cards = [card(2, "0000:01:00.0", true), card(n, "0000:03:00.0", false)];
            let resolve = |path: &Path| (path == Path::new(link)).then(|| cards[1].node.clone());
            assert_eq!(preferred(&cards, link, resolve), Some(1));
            assert_eq!(preferred(&cards, link, |_| None), None);
            assert_eq!(
                preferred(&cards, "/dev/dri/card2", |_| Some(cards[0].node.clone())),
                None
            );
        }
    }

    #[test]
    fn without_a_boot_card_an_unknown_or_transient_choice_leaves_the_bus_order() {
        for preference in [None, Some("card0"), Some("/dev/dri/card0"), Some("0000:ff:00.0")] {
            let cards = vec![card(0, "0000:02:00.0", false), card(1, "0000:01:00.0", false)];
            assert_eq!(ordered(cards, preference)[0], Path::new("/dev/dri/card1"));
        }
    }
}
