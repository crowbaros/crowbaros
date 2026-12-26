// SPDX-License-Identifier: MIT
//! What XBPS keeps of the installed packages in its property lists.

use std::collections::BTreeMap;

/// What the package database says of one package.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Kept {
    pub(super) bytes: Option<u64>,
    pub(super) needs: Vec<String>,
    pub(super) provides: Vec<String>,
}

/// Each package of the database, by name.
pub(super) fn packages(database: &str) -> Result<BTreeMap<String, Kept>, String> {
    let xml = parse(database)?;
    let entries = values(dictionary(&xml)?).filter(|(_, value)| value.has_tag_name("dict"));
    Ok(entries.map(|(name, value)| (name.to_owned(), kept(value))).collect())
}

fn kept(package: roxmltree::Node<'_, '_>) -> Kept {
    let mut kept = Kept::default();
    for (key, value) in values(package) {
        match key {
            "installed_size" => kept.bytes = value.text().and_then(|bytes| bytes.parse().ok()),
            "run_depends" => kept.needs = strings(value),
            "provides" => kept.provides = strings(value),
            _ => {}
        }
    }
    kept
}

/// The files in `folder`, or below it, that a package's own list names.
pub(super) fn files_in(folder: &str, list: &str) -> Result<Vec<String>, String> {
    let xml = parse(list)?;
    let paths = xml.descendants().filter(|node| node.has_tag_name("string"));
    let paths = paths.filter_map(|node| node.text()?.strip_prefix(folder));
    Ok(paths.map(str::to_owned).collect())
}

fn parse(list: &str) -> Result<roxmltree::Document<'_>, String> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    roxmltree::Document::parse_with_options(list, options).map_err(|error| error.to_string())
}

fn dictionary<'a, 'input>(xml: &'a roxmltree::Document<'input>) -> Result<roxmltree::Node<'a, 'input>, String> {
    let first = xml.root_element().first_element_child();
    first
        .filter(|node| node.has_tag_name("dict"))
        .ok_or_else(|| "it holds no dictionary".into())
}

fn values<'a, 'input: 'a>(
    dictionary: roxmltree::Node<'a, 'input>,
) -> impl Iterator<Item = (&'a str, roxmltree::Node<'a, 'input>)> {
    let keys = dictionary.children().filter(|node| node.has_tag_name("key"));
    keys.filter_map(|key| Some((key.text()?, key.next_sibling_element()?)))
}

fn strings(array: roxmltree::Node<'_, '_>) -> Vec<String> {
    let strings = array.children().filter(|node| node.has_tag_name("string"));
    strings.filter_map(|node| node.text().map(str::to_owned)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple Computer//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
"#;

    #[test]
    fn each_package_has_its_size_what_it_needs_and_what_it_stands_in_for() {
        let database = format!(
            "{HEAD}<dict>
	<key>_XBPS_ALTERNATIVES_</key>
	<dict><key>awk</key><array><string>gawk</string></array></dict>
	<key>foot</key>
	<dict>
		<key>automatic-install</key>
		<true/>
		<key>installed_size</key>
		<integer>1000652</integer>
		<key>provides</key>
		<array><string>cmd:foot-1.29.0_1</string></array>
		<key>run_depends</key>
		<array>
			<string>glibc&gt;=2.41_1</string>
			<string>foot-terminfo&gt;=0</string>
		</array>
	</dict>
	<key>meta</key>
	<dict><key>pkgver</key><string>meta-1_1</string></dict>
</dict></plist>"
        );
        let mut packages = packages(&database).unwrap();
        assert_eq!(
            packages.remove("foot"),
            Some(Kept {
                bytes: Some(1_000_652),
                needs: vec!["glibc>=2.41_1".into(), "foot-terminfo>=0".into()],
                provides: vec!["cmd:foot-1.29.0_1".into()],
            })
        );
        assert_eq!(packages.remove("meta"), Some(Kept::default()));
        for unreadable in ["", "not xml", "<plist/>", "<plist><array/></plist>"] {
            assert!(super::packages(unreadable).is_err(), "{unreadable:?}");
        }
    }

    #[test]
    fn a_package_s_launcher_entries_are_found_in_its_list_of_files() {
        let list = format!(
            "{HEAD}<dict><key>files</key><array>
	<dict><key>file</key><string>/usr/bin/krita</string></dict>
	<dict><key>file</key><string>/usr/share/applications/org.kde.krita.desktop</string></dict>
	<dict><key>file</key><string>/usr/share/applications/kde4/old.desktop</string></dict>
</array></dict></plist>"
        );
        let found = files_in("/usr/share/applications/", &list).unwrap();
        assert_eq!(found, ["org.kde.krita.desktop", "kde4/old.desktop"]);
    }
}
