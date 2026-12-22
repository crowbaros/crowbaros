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
    /// pictures.
    fn known(&self, numbers: &str, node: &str, index: &str) -> Option<String> {
        let told = fs::read_to_string(self.udev.join("data").join(format!("c{numbers}"))).ok()?;
        let value = |name: &str| {
            told.lines()
                .find_map(|line| line.strip_prefix("E:")?.strip_prefix(name))
        };
        let gives = value("ID_V4L_CAPABILITIES=")?;
        gives.split(':').any(|word| word == "capture").then(|| {
            value("ID_PATH=")
                .filter(|path| !path.is_empty())
                .map_or_else(|| node.to_owned(), |path| format!("{path}-{index}"))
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
    pub(crate) fn camera(&self, id: &str) -> Option<Found> {
        self.cameras().into_iter().find(|found| found.camera.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn places(folder: &Path) -> Places {
        Places {
            devices: folder.join("dev"),
            system: folder.join("sys"),
            udev: folder.join("udev"),
        }
    }

    fn add(folder: &Path, number: u32, name: &str, index: u32, told: &str) {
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
                ("pci-usb-0:1:1.0-0".into(), "Integrated Camera".into(), dev("video2")),
                (
                    "pci-usb-0:1:1.2-0".into(),
                    "Integrated Camera: Integrated I".into(),
                    dev("video4")
                ),
                ("pci-usb-0:2:1.0-0".into(), "Desk Camera".into(), dev("video10")),
                ("video12".into(), "Desk Camera 2".into(), dev("video12")),
            ]
        );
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
