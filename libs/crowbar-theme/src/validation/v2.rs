// SPDX-License-Identifier: MIT

use super::{
    Artwork, Attribution, BUNDLE_SCHEMA_VERSION, Budget, MAX_ITEMS, Parent, Parents, ResolvedBundle, ResolvedVariant,
    Result, ValidationError, ValidationReport, appearance,
    files::Bundle,
    json::{Field, check_slug},
    palette,
};
use crowbar_fs::ReadError;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

pub(super) fn resolve(
    bundle: &Bundle<'_>,
    root: &Field<'_>,
    parents: &Parents<'_>,
    budget: &mut Budget,
) -> Result<ResolvedBundle> {
    check(bundle, root, parents, budget, &mut BTreeSet::new())
}

fn check(
    bundle: &Bundle<'_>,
    root: &Field<'_>,
    parents: &Parents<'_>,
    budget: &mut Budget,
    visited: &mut BTreeSet<(String, String)>,
) -> Result<ResolvedBundle> {
    root.only(&[
        "schema_version",
        "id",
        "name",
        "version",
        "author",
        "license",
        "credits",
        "extends",
        "defaults",
        "default_variant",
        "variants",
        "wallpapers",
        "previews",
    ])?;
    let id = root.require("id")?.slug()?.to_owned();
    let name = root.require("name")?;
    label(&name)?;
    let version = release(&root.require("version")?)?;
    let default = root.require("default_variant")?;
    let default_variant = default.slug()?.to_owned();
    let declarations = root.require("variants")?;
    let items = named_items(&declarations)?;
    budget.charge(&declarations)?;
    if !items.contains_key(&default_variant) {
        return Err(default.invalid("expected a declared variant"));
    }

    visited.insert((id.clone(), version.clone()));
    let mut ancestors = Vec::new();
    let mut previews = Vec::new();
    let mut export_restrictions = Vec::new();
    let mut wallpapers = BTreeMap::new();
    let mut base = root
        .get("defaults")
        .map_or_else(|| Value::Object(Default::default()), |v| v.value.clone());
    let extends = root.get("extends").map(|field| dependency(&field)).transpose()?;
    if let Some(pin) = &extends {
        let field = root.require("extends")?;
        let parent = resolve_parent(root, pin, parents, budget, visited)?;
        let selected = parent
            .variants
            .get(&pin.variant)
            .ok_or_else(|| ValidationError::invalid(&field.child("variant"), format!("expected parent {pin}")))?;
        inherit(
            &mut base,
            &serde_json::to_value(selected).map_err(|error| field.invalid(error))?,
        );
        export_restrictions = parent.report.export_restrictions;
        wallpapers = parent.wallpapers;
        previews = parent.previews;
        ancestors = parent.ancestors;
        ancestors.push((pin.clone(), parent.attribution));
    } else if root.path.is_empty() && matches!(parents, Parents::Standalone(Some(_))) {
        return Err(ValidationError::invalid("parent", "the theme declares no parent"));
    }

    let attribution = rights(root, &mut export_restrictions)?;
    wallpapers.extend(artwork(bundle, root, "wallpapers", &mut export_restrictions, budget)?);
    previews.extend(
        artwork(bundle, root, "previews", &mut export_restrictions, budget)?
            .into_keys()
            .map(|name| format!("{id}@{version} preview {name}")),
    );
    if let Some(defaults) = root.get("defaults") {
        defaults.only(VARIANT_FIELDS)?;
        if let Some(tone) = defaults.get("appearance") {
            appearance(&tone)?;
        }
        if let Some(colors) = defaults.get("colors") {
            palette::fields(&colors, false)?;
        }
        selection(&defaults, &wallpapers, true)?;
    }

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
        inherit(&mut value, &base);
        let variant = Field::new(&path, &value);
        variant.only(VARIANT_FIELDS)?;
        let appearance = appearance(&variant.require("appearance")?)?;
        let colors = palette::check(&variant.require("colors")?, false, &mut warnings)?;
        let (wallpapers, default_wallpaper) = selection(&variant, &wallpapers, false)?;
        variants.insert(
            name.clone(),
            ResolvedVariant {
                appearance,
                colors,
                wallpapers,
                default_wallpaper,
            },
        );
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
    Ok(ResolvedBundle {
        report,
        name: name.text()?.to_owned(),
        attribution,
        ancestors,
        previews,
        variants,
        wallpapers,
    })
}

fn resolve_parent(
    root: &Field<'_>,
    pin: &Parent,
    parents: &Parents<'_>,
    budget: &mut Budget,
    visited: &mut BTreeSet<(String, String)>,
) -> Result<ResolvedBundle> {
    let field = root.require("extends")?;
    let key = (pin.id.clone(), pin.version.clone());
    if visited.contains(&key) {
        return Err(field.invalid(format!("dependency cycle through {pin}")));
    }
    if visited.len() >= 8 {
        return Err(field.invalid("maximum theme depth is 8 releases"));
    }
    let prefix = root.child("parent");
    let open = |path| Bundle::open(path, &prefix);
    let source = match parents {
        Parents::Standalone(path) => path.map(open),
        Parents::Catalog(catalog) => catalog.get(&key).map(PathBuf::as_path).map(open),
        Parents::Chain(paths) => paths.get(visited.len() - 1).map(PathBuf::as_path).map(open),
        Parents::Packages(files) => files.get(visited.len() - 1).map(Bundle::package),
    }
    .ok_or_else(|| field.invalid(format!("supply the local parent {pin}")))?;
    let supplied = match source {
        Err(ValidationError::Read {
            source: ReadError::NotFound(_),
            ..
        }) => {
            return Err(field.invalid(format!("missing local parent {pin}")));
        }
        result => result?,
    };
    let manifest = Field::new(&prefix, &supplied.manifest);
    manifest.object()?;
    if manifest.require("schema_version")?.value != BUNDLE_SCHEMA_VERSION {
        return Err(ValidationError::invalid(
            &manifest.child("schema_version"),
            "expected a v2 parent",
        ));
    }
    if matches!(parents, Parents::Standalone(_)) && manifest.get("extends").is_some() {
        return Err(ValidationError::invalid(
            &manifest.child("extends"),
            "supply a standalone parent",
        ));
    }
    for (name, expected) in [("id", &pin.id), ("version", &pin.version)] {
        if manifest.require(name)?.value != expected {
            return Err(ValidationError::invalid(
                &field.child(name),
                format!("expected parent {pin}"),
            ));
        }
    }
    check(&supplied, &manifest, parents, budget, visited)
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
    crate::validate_label(field.text()?).map_err(|reason| field.invalid(reason))
}

fn release(field: &Field<'_>) -> Result<String> {
    let version = field.text()?;
    if version.len() > 128 || semver::Version::parse(version).is_err() {
        return Err(field.invalid("expected an exact semantic version such as 1.0.0"));
    }
    Ok(version.to_owned())
}

pub(super) fn dependency(field: &Field<'_>) -> Result<Parent> {
    field.only(&["id", "version", "variant"])?;
    Ok(Parent {
        id: field.require("id")?.slug()?.to_owned(),
        version: release(&field.require("version")?)?,
        variant: field.require("variant")?.slug()?.to_owned(),
    })
}

const VARIANT_FIELDS: &[&str] = &["appearance", "colors", "wallpapers", "default_wallpaper"];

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

fn rights(field: &Field<'_>, restrictions: &mut Vec<String>) -> Result<Attribution> {
    for name in ["author", "license"] {
        if let Some(value) = field.get(name) {
            label(&value)?;
        }
    }
    if let Some(credits) = field.get("credits") {
        crate::validate_credits(credits.text()?).map_err(|reason| credits.invalid(reason))?;
    }
    let source = if field.path.is_empty() { "theme" } else { &field.path };
    if field.get("author").is_none() && field.get("credits").is_none() {
        restrictions.push(format!("Supply attribution for {source} before sharing."));
    }
    if field.get("license").is_none() {
        restrictions.push(format!("Supply redistribution terms for {source} before sharing."));
    }
    Attribution::from_field(field)
}

fn artwork(
    bundle: &Bundle<'_>,
    root: &Field<'_>,
    folder: &str,
    restrictions: &mut Vec<String>,
    budget: &mut Budget,
) -> Result<BTreeMap<String, Artwork>> {
    let Some(group) = root.get(folder) else {
        return Ok(BTreeMap::new());
    };
    let items = named_items(&group)?;
    budget.charge(&group)?;
    let mut artwork = BTreeMap::new();
    let mut files = BTreeSet::new();
    for (name, item) in items {
        let asset = Field::new(&group.child(name), item);
        asset.only(&["file", "author", "credits", "license"])?;
        let attribution = rights(&asset, restrictions)?;
        let file = asset.require("file")?;
        if !files.insert(file.text()?) {
            return Err(file.invalid("duplicate image file"));
        }
        let bytes = budget.image(bundle, folder, &file)?;
        artwork.insert(
            name.clone(),
            Artwork {
                file: file.text()?.to_owned(),
                attribution,
                bytes,
            },
        );
    }
    Ok(artwork)
}

fn selection(
    variant: &Field<'_>,
    wallpapers: &BTreeMap<String, Artwork>,
    partial: bool,
) -> Result<(Vec<String>, Option<String>)> {
    let mut order = Vec::new();

    if let Some(list) = variant.get("wallpapers") {
        let items = list.array()?;
        if items.len() > MAX_ITEMS {
            return Err(list.invalid("expected at most 16 wallpapers"));
        }
        for (index, item) in items.iter().enumerate() {
            let entry = Field::new(&format!("{}[{index}]", list.path), item);
            let id = entry.slug()?;
            if !wallpapers.contains_key(id) {
                return Err(entry.invalid("undeclared wallpaper"));
            }
            if order.iter().any(|item| item == id) {
                return Err(entry.invalid("duplicate wallpaper"));
            }
            order.push(id.to_owned());
        }
    }
    let default = if let Some(default) = variant.get("default_wallpaper") {
        let id = default.slug()?;
        if !wallpapers.contains_key(id) || (!partial && !order.iter().any(|item| item == id)) {
            return Err(default.invalid("expected a wallpaper from this variant's list"));
        }
        Some(id.to_owned())
    } else {
        None
    };
    Ok((order, default))
}
