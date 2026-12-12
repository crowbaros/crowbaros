// SPDX-License-Identifier: MIT

use super::{
    BUNDLE_SCHEMA_VERSION, MAX_ITEMS, Parent, Result, ValidationError, ValidationReport, appearance,
    files::Bundle,
    json::{Field, check_slug},
    palette,
};
use crowbar_fs::ReadError;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

struct Checked {
    report: ValidationReport,
    variants: BTreeMap<String, Value>,
    wallpapers: BTreeSet<String>,
}

pub(super) fn validate(bundle: &Bundle<'_>, root: &Field<'_>, parent: Option<&Path>) -> Result<ValidationReport> {
    let parent = if let Some(path) = parent {
        let Some(extends) = root.get("extends") else {
            return Err(ValidationError::invalid("parent", "the theme declares no parent"));
        };
        let supplied = match Bundle::open(path, "parent") {
            Err(ValidationError::Read {
                source: ReadError::NotFound(_),
                ..
            }) => {
                return Err(extends.invalid(format!("missing local parent {}", dependency(&extends)?)));
            }
            result => result?,
        };
        let manifest = Field::new("parent", &supplied.manifest);
        manifest.object()?;
        if manifest.require("schema_version")?.value != BUNDLE_SCHEMA_VERSION {
            return Err(ValidationError::invalid(
                "parent.schema_version",
                "expected a v2 parent",
            ));
        }
        if manifest.get("extends").is_some() {
            return Err(ValidationError::invalid("parent.extends", "supply a standalone parent"));
        }
        Some(check(&supplied, &manifest, None)?)
    } else {
        None
    };
    Ok(check(bundle, root, parent.as_ref())?.report)
}

fn check(bundle: &Bundle<'_>, root: &Field<'_>, parent: Option<&Checked>) -> Result<Checked> {
    root.only(&[
        "schema_version",
        "id",
        "name",
        "version",
        "author",
        "license",
        "credits",
        "extends",
        "default_variant",
        "variants",
        "wallpapers",
        "previews",
    ])?;
    let id = root.require("id")?.slug()?.to_owned();
    label(&root.require("name")?)?;
    let version = release(&root.require("version")?)?;
    let default = root.require("default_variant")?;
    let default_variant = default.slug()?.to_owned();
    let declarations = root.require("variants")?;
    let items = named_items(&declarations)?;
    if !items.contains_key(&default_variant) {
        return Err(default.invalid("expected a declared variant"));
    }

    let extends = root.get("extends").map(|field| dependency(&field)).transpose()?;
    if extends
        .as_ref()
        .is_some_and(|pin| pin.id == id && pin.version == version)
    {
        return Err(ValidationError::invalid("extends", "a release cannot extend itself"));
    }
    let inherited = extends.as_ref().map(|pin| selected_parent(pin, parent)).transpose()?;
    let mut export_restrictions = parent.map_or_else(Vec::new, |p| p.report.export_restrictions.clone());
    rights(root, &mut export_restrictions)?;
    let mut wallpapers = parent.map_or_else(BTreeSet::new, |p| p.wallpapers.clone());
    wallpapers.extend(artwork(bundle, root, "wallpapers", &mut export_restrictions)?);
    artwork(bundle, root, "previews", &mut export_restrictions)?;

    let mut variants = BTreeMap::new();
    let mut warnings = Vec::new();
    let mut files = BTreeSet::new();
    for (name, value) in items {
        let path = declarations.child(name);
        let entry = Field::new(&path, value);
        let mut value = if let Some(file) = entry.get("file") {
            entry.only(&["file"])?;
            if !files.insert(file.text()?) {
                return Err(file.invalid("duplicate variant file"));
            }
            bundle.variant(&file, &path)?
        } else {
            value.clone()
        };
        if let Some(base) = inherited {
            inherit(&mut value, base);
        }
        let variant = Field::new(&path, &value);
        variant.only(&["appearance", "colors", "wallpapers", "default_wallpaper"])?;
        appearance(&variant.require("appearance")?)?;
        palette::check(&variant.require("colors")?, false, &mut warnings)?;
        selection(&variant, &wallpapers)?;
        variants.insert(name.clone(), value);
    }
    let report = ValidationReport {
        schema_version: BUNDLE_SCHEMA_VERSION,
        id,
        version: Some(version),
        default_variant,
        variants: variants.keys().cloned().collect(),
        extends,
        warnings,
        export_restrictions,
    };
    Ok(Checked {
        report,
        variants,
        wallpapers,
    })
}

fn named_items<'a>(field: &Field<'a>) -> Result<&'a serde_json::Map<String, Value>> {
    let items = field.object()?;
    if items.len() > MAX_ITEMS {
        return Err(field.invalid("expected at most 16 entries"));
    }
    for name in items.keys() {
        check_slug(name, &field.child(name))?;
    }
    Ok(items)
}

fn label(field: &Field<'_>) -> Result<()> {
    let label = field.text()?;
    if label.trim().is_empty() || label.chars().count() > 128 || label.contains(char::is_control) {
        return Err(field.invalid("expected a nonblank label of at most 128 characters without controls"));
    }
    Ok(())
}

fn release(field: &Field<'_>) -> Result<String> {
    let version = field.text()?;
    if version.len() > 128 || semver::Version::parse(version).is_err() {
        return Err(field.invalid("expected an exact semantic version such as 1.0.0"));
    }
    Ok(version.to_owned())
}

fn dependency(field: &Field<'_>) -> Result<Parent> {
    field.only(&["id", "version", "variant"])?;
    Ok(Parent {
        id: field.require("id")?.slug()?.to_owned(),
        version: release(&field.require("version")?)?,
        variant: field.require("variant")?.slug()?.to_owned(),
    })
}

fn selected_parent<'a>(pin: &Parent, parent: Option<&'a Checked>) -> Result<&'a Value> {
    let Some(parent) = parent else {
        return Err(ValidationError::invalid(
            "extends",
            format!("supply the local parent {pin}"),
        ));
    };
    if pin.id != parent.report.id {
        return Err(ValidationError::invalid("extends.id", format!("expected parent {pin}")));
    }
    if parent.report.version.as_ref() != Some(&pin.version) {
        return Err(ValidationError::invalid(
            "extends.version",
            format!("expected parent {pin}"),
        ));
    }
    parent
        .variants
        .get(&pin.variant)
        .ok_or_else(|| ValidationError::invalid("extends.variant", format!("expected parent {pin}")))
}

fn inherit(child: &mut Value, parent: &Value) {
    if let (Value::Object(child), Value::Object(parent)) = (child, parent) {
        for (key, value) in parent {
            if let Some(patch) = child.get_mut(key) {
                inherit(patch, value);
            } else {
                child.insert(key.clone(), value.clone());
            }
        }
    }
}

fn rights(field: &Field<'_>, restrictions: &mut Vec<String>) -> Result<()> {
    for name in ["author", "credits", "license"] {
        if let Some(value) = field.get(name) {
            label(&value)?;
        }
    }
    let source = if field.path.is_empty() { "theme" } else { &field.path };
    if field.get("author").is_none() && field.get("credits").is_none() {
        restrictions.push(format!("Supply attribution for {source} before sharing."));
    }
    if field.get("license").is_none() {
        restrictions.push(format!("Supply redistribution terms for {source} before sharing."));
    }
    Ok(())
}

fn artwork(
    bundle: &Bundle<'_>,
    root: &Field<'_>,
    folder: &str,
    restrictions: &mut Vec<String>,
) -> Result<BTreeSet<String>> {
    let Some(group) = root.get(folder) else {
        return Ok(BTreeSet::new());
    };
    let items = named_items(&group)?;
    let mut files = BTreeSet::new();
    for (name, item) in items {
        let asset = Field::new(&group.child(name), item);
        asset.only(&["file", "author", "credits", "license"])?;
        rights(&asset, restrictions)?;
        let file = asset.require("file")?;
        if !files.insert(file.text()?) {
            return Err(file.invalid("duplicate image file"));
        }
        bundle.image(folder, &file)?;
    }
    Ok(items.keys().cloned().collect())
}

fn selection(variant: &Field<'_>, wallpapers: &BTreeSet<String>) -> Result<()> {
    let mut selected = BTreeSet::new();
    if let Some(list) = variant.get("wallpapers") {
        let items = list.array()?;
        if items.len() > MAX_ITEMS {
            return Err(list.invalid("expected at most 16 wallpapers"));
        }
        for (index, item) in items.iter().enumerate() {
            let entry = Field::new(&format!("{}[{index}]", list.path), item);
            let id = entry.slug()?;
            if !wallpapers.contains(id) {
                return Err(entry.invalid("undeclared wallpaper"));
            }
            if !selected.insert(id) {
                return Err(entry.invalid("duplicate wallpaper"));
            }
        }
    }
    if let Some(default) = variant.get("default_wallpaper")
        && !selected.contains(default.slug()?)
    {
        return Err(default.invalid("expected a wallpaper from this variant's list"));
    }
    Ok(())
}
