// SPDX-License-Identifier: MIT
//! The cameras there are, as the kernel and udev tell of them. None is opened
//! to be listed.

use crowbar_protocol::recorder::Camera;
use std::fs;
use std::path::{Path, PathBuf};

/// The most cameras that are listed.
const MOST: usize = 16;
const LONGEST_NAME: usize = 64;

/// Where cameras are found.
#[derive(Clone, Debug)]
pub(crate) struct Places {
    /// Their nodes, as `/dev`.
    pub devices: PathBuf,
    /// What the kernel tells of each, as `/sys`.
    pub system: PathBuf,
    /// What udev knows of each, as `/run/udev`.
    pub udev: PathBuf,
}

/// A camera and its node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Found {
    pub camera: Camera,
    pub node: PathBuf,
}

/// The camera the person chose. Its node is looked up for each opening: one
/// that was unplugged meanwhile may have left its node to another.
#[derive(Clone, Debug)]
pub(crate) struct Chosen {
    places: Places,
    id: String,
}

impl Chosen {
    /// Its node, if the camera is there.
    pub(super) fn node(&self) -> Option<PathBuf> {
        self.places
            .cameras()
            .into_iter()
            .find(|found| found.camera.id == self.id)
            .map(|found| found.node)
    }
}

fn said(file: &Path) -> Option<String> {
    Some(fs::read_to_string(file).ok()?.trim().to_owned())
}

/// What a person calls a camera that the kernel calls this. The kernel says the
/// name of a USB camera twice, and cuts the second short.
fn called(name: &str) -> String {
    let clean: String = name.chars().filter(|letter| !letter.is_control()).collect();
    let name = match clean.split_once(": ") {
        Some((first, second)) if first.starts_with(second.trim_end()) => first,
        _ => &clean,
    };
    let name: String = name.trim().chars().take(LONGEST_NAME).collect();
    if name.is_empty() { "Camera".into() } else { name }
}

impl Places {
    /// Where there are no cameras.
    #[cfg(test)]
    pub(crate) fn nowhere() -> Self {
        let nowhere = PathBuf::from("/nonexistent");
        Self {
            devices: nowhere.clone(),
            system: nowhere.clone(),
            udev: nowhere,
        }
    }

    /// What udev says of a node with these numbers: its ID, unless it gives no
    /// pictures. The ID says where the camera is plugged in and which it is. Of
    /// one with no serial number it says when it was plugged in, since nothing
    /// else tells it from another of its kind.
    fn known(&self, numbers: &str, node: &str, index: &str) -> Option<String> {
        let told = fs::read_to_string(self.udev.join("data").join(format!("c{numbers}"))).ok()?;
        let value = |name: &str| {
            told.lines()
                .find_map(|line| line.strip_prefix("E:")?.strip_prefix(name))
        };
        let gives = value("ID_V4L_CAPABILITIES=")?;
        gives.split(':').any(|word| word == "capture").then(|| {
            let known = |name: &str| value(name).filter(|value| !value.is_empty());
            let place = known("ID_PATH=").map_or_else(|| node.to_owned(), |path| format!("{path}-{index}"));
            let of = known("ID_SERIAL=")
                .map(|serial| format!("{place}-{serial}"))
                .unwrap_or(place);
            let plugged_in = told.lines().find_map(|line| line.strip_prefix("I:"));
            match (known("ID_SERIAL_SHORT="), plugged_in) {
                (None, Some(at)) => format!("{of}@{at}"),
                _ => of,
            }
        })
    }

    /// Every camera, in the order the kernel found them.
    pub(crate) fn cameras(&self) -> Vec<Found> {
        let mut nodes: Vec<(u32, String)> = fs::read_dir(self.system.join("class/video4linux"))
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let name = entry.ok()?.file_name().into_string().ok()?;
                let number = name.strip_prefix("video")?.parse().ok()?;
                Some((number, name))
            })
            .collect();
        nodes.sort();
        let mut found: Vec<Found> = Vec::new();
        for (_, node) in nodes {
            let about = self.system.join("class/video4linux").join(&node);
            let camera = (|| {
                let numbers = said(&about.join("dev"))?;
                let index = said(&about.join("index")).unwrap_or_default();
                let id = self.known(&numbers, &node, &index)?;
                let name = called(&said(&about.join("name"))?);
                Some(Camera { id, name })
            })();
            let Some(mut camera) = camera else { continue };
            let alike = |name: &str| found.iter().any(|other| other.camera.name == name);
            if let Some(name) = alike(&camera.name)
                .then(|| {
                    (2..)
                        .map(|number| format!("{} {number}", camera.name))
                        .find(|name| !alike(name))
                })
                .flatten()
            {
                camera.name = name;
            }
            found.push(Found {
                camera,
                node: self.devices.join(node),
            });
            if found.len() == MOST {
                break;
            }
        }
        found
    }

    /// The camera with this ID, if it is still there.
    pub(crate) fn camera(&self, id: &str) -> Option<Chosen> {
        let chosen = Chosen {
            places: self.clone(),
            id: id.to_owned(),
        };
        chosen.node().is_some().then_some(chosen)
    }
}

/// Where there is one camera, all in `folder`.
#[cfg(test)]
pub(crate) fn with_a_camera(folder: &Path) -> Places {
    tests::add(folder, 0, "Desk Camera", 0, "E:ID_V4L_CAPABILITIES=:capture:\n");
    tests::places(folder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    pub(super) fn places(folder: &Path) -> Places {
        Places {
            devices: folder.join("dev"),
            system: folder.join("sys"),
            udev: folder.join("udev"),
        }
    }

    pub(super) fn add(folder: &Path, number: u32, name: &str, index: u32, told: &str) {
        let about = folder.join(format!("sys/class/video4linux/video{number}"));
        fs::create_dir_all(&about).unwrap();
        fs::create_dir_all(folder.join("udev/data")).unwrap();
        for (file, words) in [
            ("name", name.to_owned()),
            ("index", index.to_string()),
            ("dev", format!("81:{number}")),
        ] {
            fs::write(about.join(file), words + "\n").unwrap();
        }
        fs::write(folder.join(format!("udev/data/c81:{number}")), told).unwrap();
    }

    #[test]
    fn a_camera_is_listed_once_by_its_name_and_its_place() {
        let folder = tempfile::tempdir().unwrap();
        let usb = |port: &str, gives: &str| format!("I:1\nE:ID_PATH=pci-usb-0:{port}\nE:ID_V4L_CAPABILITIES={gives}\n");
        add(
            folder.path(),
            10,
            "Desk Camera: Desk Camera",
            0,
            &usb("2:1.0", ":capture:"),
        );
        add(folder.path(), 11, "Desk Camera: Desk Camera", 1, &usb("2:1.0", ":"));
        add(
            folder.path(),
            2,
            "Integrated Camera: Integrated C",
            0,
            &usb("1:1.0", ":capture:"),
        );
        add(
            folder.path(),
            4,
            "Integrated Camera: Integrated I",
            0,
            &usb("1:1.2", ":capture:"),
        );
        add(folder.path(), 12, "Desk Camera", 0, "E:ID_V4L_CAPABILITIES=:capture:\n");
        add(
            folder.path(),
            13,
            "A screen",
            0,
            "E:ID_V4L_CAPABILITIES=:video_output:\n",
        );
        let listed: Vec<_> = places(folder.path())
            .cameras()
            .into_iter()
            .map(|found| (found.camera.id, found.camera.name, found.node))
            .collect();
        let dev = |node: &str| folder.path().join("dev").join(node);
        assert_eq!(
            listed,
            [
                ("pci-usb-0:1:1.0-0@1".into(), "Integrated Camera".into(), dev("video2")),
                (
                    "pci-usb-0:1:1.2-0@1".into(),
                    "Integrated Camera: Integrated I".into(),
                    dev("video4")
                ),
                ("pci-usb-0:2:1.0-0@1".into(), "Desk Camera".into(), dev("video10")),
                ("video12".into(), "Desk Camera 2".into(), dev("video12")),
            ]
        );
    }

    #[test]
    fn a_chosen_camera_is_not_taken_for_another_that_got_its_node_or_its_port() {
        let folder = tempfile::tempdir().unwrap();
        let told = |port: &str, serial: &str| {
            format!("E:ID_PATH={port}\nE:ID_SERIAL={serial}\nE:ID_V4L_CAPABILITIES=:capture:\n")
        };
        add(folder.path(), 0, "Desk Camera", 0, &told("usb-1", "Maker_Desk_7"));
        let places = places(folder.path());
        let id = places.cameras()[0].camera.id.clone();
        let chosen = places.camera(&id).unwrap();
        let node = |number: u32| Some(folder.path().join(format!("dev/video{number}")));
        assert_eq!(chosen.node(), node(0));
        for (port, serial) in [("usb-2", "Maker_Desk_7"), ("usb-1", "Maker_Desk_8"), ("usb-1", "")] {
            add(folder.path(), 0, "Desk Camera", 0, &told(port, serial));
            assert_eq!(chosen.node(), None, "{port} {serial}");
        }
        assert!(places.camera(&id).is_none());
        add(folder.path(), 3, "Desk Camera", 0, &told("usb-1", "Maker_Desk_7"));
        assert_eq!(chosen.node(), node(3), "it is not found again at another node");
    }

    #[test]
    fn a_camera_with_no_serial_number_is_another_each_time_it_is_plugged_in() {
        let folder = tempfile::tempdir().unwrap();
        let places = places(folder.path());
        let told = |at: u32, more: &str| {
            format!("I:{at}\nE:ID_PATH=usb-1\nE:ID_SERIAL=Maker_Desk\n{more}E:ID_V4L_CAPABILITIES=:capture:\n")
        };
        for (more, stays) in [("", false), ("E:ID_SERIAL_SHORT=7\n", true)] {
            add(folder.path(), 0, "Desk Camera", 0, &told(100, more));
            let chosen = places.camera(&places.cameras()[0].camera.id).unwrap();
            assert!(chosen.node().is_some());
            add(folder.path(), 0, "Desk Camera", 0, &told(200, more));
            assert_eq!(chosen.node().is_some(), stays, "{more:?}");
        }
    }

    #[test]
    fn no_folder_is_no_camera() {
        assert_eq!(places(Path::new("/nonexistent")).cameras(), []);
    }

    proptest! {
        #[test]
        fn a_name_is_never_empty_and_fits(name in any::<String>()) {
            let called = called(&name);
            prop_assert!(!called.is_empty() && called.chars().count() <= LONGEST_NAME);
            prop_assert!(!called.chars().any(char::is_control));
        }
    }
}
