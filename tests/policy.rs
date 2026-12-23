//! The rules of ARCHITECTURE.md and CONVENTIONS.md that a machine can decide.
//!
//! Each check is a function from text to complaints, so that the tests at the
//! end can show that it finds a violation and lets its neighbour through.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens as _;
use syn::visit_mut::{self, VisitMut};
use syn::{Attribute, File, ImplItem, Item, ItemImpl, ItemMod, Visibility};

/// A folder of `src`, what it may use of the others, and what it must not
/// touch outside the crate.
struct Layer {
    name: &'static str,
    uses: &'static [&'static str],
    never: &'static [&'static str],
}

/// The policy. `main.rs` is not in it: it puts the layers together.
const LAYERS: &[Layer] = &[
    Layer {
        name: "domain",
        uses: &[],
        never: &[
            "gpui_kit",
            "std::fs",
            "std::process",
            "std::net",
            "std::os::unix::net",
            "image::open",
            "image::ImageReader",
        ],
    },
    Layer {
        name: "store",
        uses: &["domain"],
        never: &[
            "gpui_kit",
            "std::net",
            "std::os::unix::net",
            "image::open",
            "image::ImageReader",
        ],
    },
    Layer {
        name: "media",
        uses: &[],
        never: &["std::process", "std::net", "std::os::unix::net"],
    },
    Layer {
        name: "app",
        uses: &["domain", "store"],
        never: &[
            "std::fs",
            "std::process",
            "std::net",
            "std::os::unix::net",
            "image::open",
            "image::ImageReader",
        ],
    },
    Layer {
        name: "ui::shared",
        uses: &[],
        never: &[
            "std::fs",
            "std::process",
            "std::net",
            "std::os::unix::net",
            "image::open",
            "image::ImageReader",
        ],
    },
    Layer {
        name: "ui::form",
        uses: &["domain", "media", "ui::shared"],
        never: &[
            "std::fs",
            "std::process",
            "std::net",
            "std::os::unix::net",
            "image::open",
            "image::ImageReader",
        ],
    },
    Layer {
        name: "ui::window",
        uses: &["domain", "app", "ui::form", "ui::shared"],
        never: &[
            "std::fs",
            "std::process",
            "std::net",
            "std::os::unix::net",
            "image::open",
            "image::ImageReader",
        ],
    },
    Layer {
        name: "shell",
        uses: &["domain", "app"],
        never: &["std::fs", "std::process", "std::net", "std::os::unix::net"],
    },
];

#[test]
fn layers() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    list(&root, &mut files);
    let mut wrong = Vec::new();
    let mut checked = BTreeSet::new();
    for file in &files {
        let name = file.strip_prefix(&root).unwrap().to_str().unwrap();
        if name == "main.rs" {
            continue;
        }
        let Some(layer) = layer_of(&module_of(name)) else {
            if !is_index(name) {
                wrong.push(format!(
                    "src/{name} is in no layer: move it into one, or add a layer to LAYERS in \
                     tests/policy.rs and to ARCHITECTURE.md"
                ));
            } else if !only_lists_modules(&fs::read_to_string(file).unwrap()) {
                wrong.push(format!(
                    "src/{name} belongs to no layer, so it may only list modules: move the rest \
                     into one of them"
                ));
            }
            continue;
        };
        checked.insert(layer.name);
        let found = crossings(layer, &module_of(name), &fs::read_to_string(file).unwrap());
        wrong.extend(found.into_iter().map(|what| format!("src/{name} {what}")));
    }
    assert!(wrong.is_empty(), "\n{}\n", wrong.join("\n"));
    assert_eq!(
        checked.len(),
        LAYERS.len(),
        "a layer has no file: {checked:?}"
    );
}

#[test]
fn layers_are_documented() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ARCHITECTURE.md");
    let wrong = undocumented(&fs::read_to_string(path).unwrap());
    assert!(wrong.is_empty(), "\n{}\n", wrong.join("\n"));
}

#[test]
fn conventions() {
    let read = |name: &str| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(name);
        fs::read_to_string(path).unwrap()
    };
    let wrong = untagged(
        &read("CONVENTIONS.md"),
        &read("Cargo.toml"),
        &read("tests/policy.rs"),
    );
    assert!(wrong.is_empty(), "\n{}\n", wrong.join("\n"));
}

fn list(folder: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            list(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
    files.sort();
}

/// `ui/form/icon.rs` is `ui::form::icon`.
fn module_of(file: &str) -> String {
    let file = file.trim_end_matches(".rs");
    file.trim_end_matches("/mod").replace('/', "::")
}

/// Whether `file` only lists layers, as `ui/mod.rs` does.
fn is_index(file: &str) -> bool {
    let inside = format!("{}::", module_of(file));
    file.ends_with("mod.rs") && LAYERS.iter().any(|layer| layer.name.starts_with(&inside))
}

fn layer_of(module: &str) -> Option<&'static Layer> {
    LAYERS.iter().find(|layer| is_inside(module, layer.name))
}

fn is_inside(path: &str, module: &str) -> bool {
    path.strip_prefix(module)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
}

fn only_lists_modules(source: &str) -> bool {
    let file: File = syn::parse_str(source).expect("a source file that Rust can read");
    (file.items.iter()).all(|item| matches!(item, Item::Mod(module) if module.content.is_none()))
}

/// Layers whose row in the table of ARCHITECTURE.md is missing or tells
/// something else than [`LAYERS`].
fn undocumented(architecture: &str) -> Vec<String> {
    let expected = |layer: &Layer| {
        let name = match layer.name {
            "media" => "src/media.rs".to_owned(),
            name => format!("src/{}", name.replace("::", "/")),
        };
        let uses = layer.uses.iter().map(|used| used.replace("::", "/"));
        let uses: BTreeSet<String> = uses.collect();
        (name, uses)
    };
    let quoted = |cell: &str| -> BTreeSet<String> {
        cell.split('`').skip(1).step_by(2).map(Into::into).collect()
    };
    let is_documented = |(name, uses): &(String, BTreeSet<String>)| {
        architecture.lines().any(|line| {
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            matches!(cells[..], ["", first, _, last, ""]
                if first == format!("`{name}`") && quoted(last) == *uses)
        })
    };
    let wrong = LAYERS
        .iter()
        .map(expected)
        .filter(|row| !is_documented(row));
    wrong
        .map(|(name, uses)| {
            format!("ARCHITECTURE.md, \"Layers\", needs a row for `{name}` that may use {uses:?}")
        })
        .collect()
}

/// What the file of `module`, in `layer`, uses and must not. Test code may use
/// everything.
fn crossings(layer: &Layer, module: &str, source: &str) -> Vec<String> {
    let mut file: File = syn::parse_str(source).expect("a source file that Rust can read");
    let mut code = Code::default();
    code.visit_file_mut(&mut file);
    let mut paths = BTreeSet::new();
    collect(file.to_token_stream(), &mut paths);
    let paths: BTreeSet<String> = paths.iter().map(|path| absolute(module, path)).collect();
    let wrong = paths.iter().filter_map(|path| complaint(layer, path));
    wrong.chain(code.exported).collect()
}

/// `path` as seen from the crate, when it starts at a parent of `module`.
fn absolute(module: &str, path: &str) -> String {
    let mut place = format!("crate::{module}");
    let mut rest = path;
    while let Some(after) = rest.strip_prefix("super") {
        if !after.is_empty() && !after.starts_with("::") {
            break;
        }
        place.truncate(place.rfind("::").unwrap_or(place.len()));
        rest = after.trim_start_matches("::");
    }
    match (rest == path, rest.is_empty()) {
        (true, _) => path.to_owned(),
        (_, true) => place,
        _ => format!("{place}::{rest}"),
    }
}

fn complaint(layer: &Layer, path: &str) -> Option<String> {
    let (name, never) = (layer.name, layer.never);
    if path == "crate" || path == "std" || path == "crate::ui" {
        return Some(format!(
            "imports a group from `{path}`: write one `use` for each module, which this check can \
             read"
        ));
    }
    if let Some(banned) = never.iter().find(|banned| is_inside(path, banned)) {
        return Some(format!(
            "uses `{banned}`, which `{name}` must not: see \"Layers\" in ARCHITECTURE.md for the \
             layer that does it"
        ));
    }
    let module = path.strip_prefix("crate::")?;
    let is_allowed =
        is_inside(module, name) || (layer.uses.iter()).any(|used| is_inside(module, used));
    (!is_allowed).then(|| {
        let allowed = match layer.uses {
            [] => "no other layer".to_owned(),
            uses => uses.join(", "),
        };
        format!(
            "uses `{path}`, but `{name}` may use {allowed}: move the code to the layer that owns \
             it, or hand the value in from above (ARCHITECTURE.md, \"Layers\")"
        )
    })
}

/// Takes out test code and visibilities, and notes what is exported again.
#[derive(Default)]
struct Code {
    exported: Vec<String>,
}

impl VisitMut for Code {
    fn visit_item_use_mut(&mut self, item: &mut syn::ItemUse) {
        if !matches!(item.vis, Visibility::Inherited) {
            self.exported.push(format!(
                "exports `{}` again, which would let others reach it past this layer: let them \
                 name its own module",
                item.tree.to_token_stream()
            ));
        }
        visit_mut::visit_item_use_mut(self, item);
    }

    fn visit_visibility_mut(&mut self, visibility: &mut Visibility) {
        // `pub(crate)` would read as a path.
        *visibility = Visibility::Inherited;
    }

    fn visit_file_mut(&mut self, file: &mut File) {
        file.items.retain(|item| !is_test(attributes(item)));
        visit_mut::visit_file_mut(self, file);
    }

    fn visit_item_mod_mut(&mut self, module: &mut ItemMod) {
        if let Some((_, items)) = &mut module.content {
            items.retain(|item| !is_test(attributes(item)));
        }
        visit_mut::visit_item_mod_mut(self, module);
    }

    fn visit_item_impl_mut(&mut self, block: &mut ItemImpl) {
        block.items.retain(|item| match item {
            ImplItem::Fn(function) => !is_test(&function.attrs),
            _ => true,
        });
        visit_mut::visit_item_impl_mut(self, block);
    }
}

fn attributes(item: &Item) -> &[Attribute] {
    match item {
        Item::Const(item) => &item.attrs,
        Item::Enum(item) => &item.attrs,
        Item::Fn(item) => &item.attrs,
        Item::Impl(item) => &item.attrs,
        Item::Mod(item) => &item.attrs,
        Item::Static(item) => &item.attrs,
        Item::Struct(item) => &item.attrs,
        Item::Trait(item) => &item.attrs,
        Item::Type(item) => &item.attrs,
        Item::Use(item) => &item.attrs,
        _ => &[],
    }
}

fn is_test(attributes: &[Attribute]) -> bool {
    let cfg_test = |attribute: &Attribute| {
        attribute.path().is_ident("cfg")
            && attribute
                .meta
                .to_token_stream()
                .to_string()
                .replace(' ', "")
                == "cfg(test)"
    };
    attributes.iter().any(cfg_test)
}

/// Every `a::b::c` in `tokens`, also inside macros. A path that goes on with a
/// group ends before it.
fn collect(tokens: TokenStream, paths: &mut BTreeSet<String>) {
    let mut path = String::new();
    let mut colons = 0;
    for token in tokens {
        match token {
            TokenTree::Punct(punct) if punct.as_char() == ':' => {
                colons += 1;
                continue;
            }
            TokenTree::Ident(ident) if colons == 2 && !path.is_empty() => {
                path = format!("{path}::{ident}");
            }
            TokenTree::Ident(ident) => {
                keep(&mut path, paths);
                path = ident.to_string();
            }
            TokenTree::Group(group) => {
                keep(&mut path, paths);
                collect(group.stream(), paths);
            }
            _ => keep(&mut path, paths),
        }
        colons = 0;
    }
    keep(&mut path, paths);
}

fn keep(path: &mut String, paths: &mut BTreeSet<String>) {
    if !path.is_empty() {
        paths.insert(std::mem::take(path));
    }
}

/// Rules in CONVENTIONS.md that do not end by telling how they are kept.
///
/// A rule is a list item below "## Rules". It ends in `[check: name]`, where
/// the name is a lint of Cargo.toml, a test of this file, or `rustfmt`, or in
/// `[review: why no check decides it]`.
fn untagged(conventions: &str, manifest: &str, tests: &str) -> Vec<String> {
    let rules = conventions
        .split_once("\n## Rules\n")
        .map_or("", |(_, rest)| rest);
    let rules = rules.split("\n## ").next().unwrap_or_default();
    let mut items: Vec<String> = Vec::new();
    for line in rules.lines() {
        if let Some(item) = line.strip_prefix("- ").or(line.strip_prefix("* ")) {
            items.push(item.to_owned());
        } else if let (Some(item), Some(more)) = (items.last_mut(), line.strip_prefix("  ")) {
            item.push(' ');
            item.push_str(more);
        }
    }
    if items.is_empty() {
        return vec!["CONVENTIONS.md has no rule below \"## Rules\"".to_owned()];
    }
    let is_check = |name: &str| match name.strip_prefix("clippy::") {
        Some(lint) => manifest
            .lines()
            .any(|line| line.starts_with(&format!("{lint} = ")) && !line.contains("\"allow\"")),
        None => name == "rustfmt" || tests.contains(&format!("#[test]\nfn {name}()")),
    };
    let complaint = |item: String| {
        let tag = item
            .rsplit_once('[')
            .and_then(|(_, tag)| tag.strip_suffix(']'));
        let wrong = match tag.and_then(|tag| tag.split_once(": ")) {
            Some(("check", names)) => names
                .split(", ")
                .find(|name| !is_check(name))
                .map(|name| format!("names the check `{name}`, which does not exist"))?,
            Some(("review", why)) if !why.trim().is_empty() => return None,
            _ => "must end in `[check: name]` or `[review: reason]`".to_owned(),
        };
        Some(format!("CONVENTIONS.md: \"{item}\" {wrong}"))
    };
    items.into_iter().filter_map(complaint).collect()
}

fn found(layer: &str, source: &str) -> Vec<String> {
    crossings(layer_of(layer).unwrap(), &format!("{layer}::file"), source)
}

#[test]
fn a_wrong_direction_is_found_wherever_it_is_written() {
    for source in [
        "use crate::store::pager::Pager;",
        "use crate::ui::form::icon;",
        "fn f() { crate::app::inbox::g() }",
        "fn f() -> String { format!(\"{}\", crate::app::inbox::g()) }",
        "impl A { fn f(&self) { crate::store::g() } }",
        "use gpui_kit::*;",
        "use std::fs;",
        "use std::fs::{self, File};",
        "use std::{fs, io};",
        "use crate::{store};",
        "use super::super::store;",
        "use std::os::unix::net::UnixStream;",
        "fn f() { image::open(\"a\"); }",
        "pub use super::message::Origin;",
    ] {
        assert_eq!(found("domain", source).len(), 1, "{source}");
    }
    let from_media = |source| crossings(layer_of("media").unwrap(), "media", source).len();
    assert_eq!(from_media("use super::store::pager::Pager;"), 1);
    let form = layer_of("ui::form").unwrap();
    assert_eq!(
        crossings(form, "ui::form", "use super::window::mail;").len(),
        1
    );
    assert!(!only_lists_modules("pub mod a;\nfn f() {}"));
    assert_eq!(
        found("ui::form", "use crate::ui::{shared, window};").len(),
        1
    );
    assert_eq!(
        found("ui::form", "use crate::ui::window::mail::MailWindow;").len(),
        1
    );
    assert_eq!(
        found("ui::shared", "use crate::domain::triage::Kind;").len(),
        1
    );
}

#[test]
fn what_a_layer_may_use_is_let_through() {
    for (layer, source) in [
        (
            "domain",
            "use crate::domain::message::Origin;\nuse std::sync::Arc;",
        ),
        ("domain", "use super::message::Origin;"),
        ("domain", "pub(crate) fn f() {}"),
        ("domain", "#[cfg(test)]\nconst A: usize = crate::store::B;"),
        ("ui::form", "use super::super::shared::theme;"),
        (
            "domain",
            "// crate::store is what keeps this.\nconst A: &str = \"std::fs\";",
        ),
        (
            "domain",
            "#[cfg(test)]\nmod tests { use crate::store::pager::tests::fake; }",
        ),
        (
            "ui::window",
            "impl A { #[cfg(test)] fn f() { std::fs::read(\"a\"); } }",
        ),
        ("store", "use std::fs;\nuse crate::domain::outcome::Entry;"),
        (
            "ui::form",
            "use crate::media;\nuse crate::ui::shared::theme;",
        ),
        ("ui::form", "use crate::ui::form::{icon, rank};"),
        ("shell", "use crate::app::inbox::Inbox;"),
    ] {
        assert_eq!(found(layer, source), [""; 0], "{source}");
    }
}

#[test]
fn a_layer_must_be_documented_as_it_is() {
    let row = |uses| format!("| `src/store` | Files | {uses} |");
    let is_wrong = |table: String| {
        undocumented(&table)
            .iter()
            .any(|row| row.contains("src/store"))
    };
    assert!(!is_wrong(row("`domain`")));
    assert!(is_wrong(row("`domain`, `app`")));
    assert!(is_wrong(row("nothing here")));
    assert!(is_wrong(String::new()));
}

#[test]
fn a_rule_must_tell_how_it_is_kept() {
    let manifest = "[lints.clippy]\nunwrap_used = \"warn\"\npanic = \"allow\"\n";
    let tests = "#[test]\nfn layers() {}";
    let wrong =
        |rule: &str| untagged(&format!("# C\n\n## Rules\n\n{rule}\n"), manifest, tests).len();
    for rule in [
        "- No panic. [check: clippy::unwrap_used]",
        "- Layers point\n  down. [check: layers]",
        "- Names are plain. [review: taste]",
    ] {
        assert_eq!(wrong(rule), 0, "{rule}");
    }
    for rule in [
        "",
        "- No panic.",
        "* No panic.",
        "- No panic. [check: clippy::gone]",
        "- No panic. [check: clippy::panic]",
        "- Layers. [check: missing]",
        "- Names. [review: ]",
    ] {
        assert_eq!(wrong(rule), 1, "{rule}");
    }
}
