//! The parts this app adds to the basic catalog of A2UI.

use a2ui_runtime::{Catalog, Derivation, DeriveEntry, FunctionRegistry};
use anyhow::{Context as _, Result};
use serde_json::Value;

/// Read by senders too, so it is a file of its own.
const PARTS: &str = include_str!("../../catalog/parts.json");

/// Names the basic catalog with this app's parts.
pub const CATALOG_ID: &str = "https://github.com/iMUngHee/pager-box/blob/main/catalog/parts.json";

/// The basic catalog with this app's parts.
pub fn catalog() -> Result<Catalog> {
    let mut file: Value = serde_json::from_str(PARTS)?;
    let Value::Object(added) = file["components"].take() else {
        anyhow::bail!("the catalog has no components");
    };
    let basic = a2ui_catalog_basic::catalog()?;
    let kept = basic.components().map(|part| part.name().to_owned());
    let entries = kept.map(DeriveEntry::Keep).chain(
        added
            .into_iter()
            .map(|(name, part)| DeriveEntry::Define(name, part)),
    );
    basic
        .derive(&Derivation::new(CATALOG_ID).components(entries.collect()))
        .context("cannot extend the basic catalog")
}

/// Lets `catalog` run the functions that `functions` holds for the basic one:
/// they are bound to the catalog that a message names.
pub fn bind_functions(catalog: &Catalog, functions: &mut FunctionRegistry) -> Result<()> {
    for function in catalog.functions() {
        let name = function.name();
        let basic = functions.implementation(a2ui_catalog_basic::CATALOG_ID, name);
        let basic = basic
            .with_context(|| format!("no function {name}"))?
            .clone();
        functions.register(catalog, name, move |args, context| basic(args, context))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_its_parts_to_the_basic_ones() {
        let file: Value = serde_json::from_str(PARTS).unwrap();
        assert_eq!(file["catalogId"], CATALOG_ID);
        assert_eq!(file["extends"], a2ui_catalog_basic::CATALOG_ID);
        let catalog = catalog().unwrap();
        for part in ["Text", "Slider", "Switch", "Rank"] {
            assert!(catalog.component(part).is_some(), "{part}");
        }
    }
}
