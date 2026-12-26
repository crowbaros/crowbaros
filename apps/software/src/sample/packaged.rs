// SPDX-License-Identifier: MIT

use crowbar_actions::vendor_apps::catalog::void_apps::PackagedApp;
use std::path::Path;

type Row = (&'static str, &'static str, &'static str, &'static str, &'static str);

const APPS: [Row; 21] = [
    (
        "budgie-desktop",
        "org.buddiesofbudgie.BudgieScreenshot",
        "budgie-desktop",
        "Budgie Screenshot",
        "Budgie screenshot app",
    ),
    (
        "calibre",
        "calibre-gui",
        "calibre--calibre-gui",
        "Calibre",
        "E-book library management: Convert, view, share, catalogue all your e-books",
    ),
    (
        "calibre",
        "calibre-ebook-edit",
        "calibre",
        "E-book editor",
        "Edit E-books in various formats",
    ),
    (
        "calibre",
        "calibre-ebook-viewer",
        "calibre--calibre-ebook-viewer",
        "E-book viewer",
        "Viewer for E-books in all the major formats",
    ),
    (
        "calibre",
        "calibre-lrfviewer",
        "calibre--calibre-lrfviewer",
        "LRF viewer",
        "Viewer for LRF files (SONY ebook format files)",
    ),
    ("chromium", "chromium", "chromium", "Chromium", "Access the Internet"),
    ("cups", "cups", "cups", "Manage Printing", "CUPS Web Interface"),
    ("krita", "org.kde.krita", "krita", "Krita", "Digital Painting"),
    (
        "nvidia",
        "nvidia-settings",
        "nvidia",
        "NVIDIA X Server Settings",
        "Configure NVIDIA X Server Settings",
    ),
    (
        "puzzles",
        "puzzles-bridges",
        "puzzles--puzzles-bridges",
        "Bridges",
        "Bridge-placing puzzle",
    ),
    (
        "puzzles",
        "puzzles-cube",
        "puzzles--puzzles-cube",
        "Cube",
        "Rolling cube puzzle",
    ),
    (
        "puzzles",
        "puzzles-dominosa",
        "puzzles--puzzles-dominosa",
        "Dominosa",
        "Domino tiling puzzle",
    ),
    (
        "puzzles",
        "puzzles-fifteen",
        "puzzles--puzzles-fifteen",
        "Fifteen",
        "Sliding block puzzle",
    ),
    (
        "puzzles",
        "puzzles-filling",
        "puzzles--puzzles-filling",
        "Filling",
        "Polyomino puzzle",
    ),
    (
        "puzzles",
        "puzzles-flip",
        "puzzles--puzzles-flip",
        "Flip",
        "Tile inversion puzzle",
    ),
    (
        "puzzles",
        "puzzles-flood",
        "puzzles--puzzles-flood",
        "Flood",
        "Flood-filling puzzle",
    ),
    (
        "puzzles",
        "puzzles-galaxies",
        "puzzles--puzzles-galaxies",
        "Galaxies",
        "Symmetric polyomino puzzle",
    ),
    (
        "puzzles",
        "puzzles-guess",
        "puzzles--puzzles-guess",
        "Guess",
        "Combination-guessing puzzle",
    ),
    (
        "puzzles",
        "puzzles-mines",
        "puzzles--puzzles-mines",
        "Mines",
        "Mine-finding puzzle",
    ),
    (
        "puzzles",
        "puzzles-tents",
        "puzzles--puzzles-tents",
        "Tents",
        "Tent-placing puzzle",
    ),
    (
        "puzzles",
        "puzzles-blackbox",
        "puzzles",
        "Black Box",
        "Ball-finding puzzle",
    ),
];

const COLLECTION: &str = "puzzles";

pub(super) fn apps_of(package: &str, icons: &Path) -> (Option<Box<PackagedApp>>, Vec<PackagedApp>) {
    let app = |(_, entry, icon, name, line): &Row| PackagedApp {
        entry: format!("{entry}.desktop"),
        name: (*name).into(),
        line: (*line).into(),
        categories: Vec::new(),
        icon: Some(icons.join(format!("{icon}.png"))).filter(|file| file.is_file()),
    };
    let mut apps: Vec<PackagedApp> = APPS.iter().filter(|(of, ..)| *of == package).map(app).collect();
    if apps.is_empty() || package == COLLECTION {
        return (None, apps);
    }
    let known_by = apps.remove(0);
    (Some(Box::new(known_by)), apps)
}
