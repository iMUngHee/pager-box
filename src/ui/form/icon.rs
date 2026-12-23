//! The icons a sender can name.

use std::sync::Arc;

use a2ui_runtime::{Node, Prop};
use gpui_kit::component::Icon;
use gpui_kit::{AnyElement, Image, ImageFormat, IntoElement as _, Pixels, Styled as _, img, px};

use serde_json::Value;

use crate::domain::surface::{Surface, field_text, value};
use crate::ui::shared::theme;

const SIZE: Pixels = px(18.);
/// A drawing larger than this is not an icon.
const LONGEST_PATH: usize = 8 * 1024;

/// The drawing of the library for `name` of the basic catalog.
fn file(name: &str) -> Option<&'static str> {
    Some(match name {
        "accountCircle" => "circle-user-round",
        "add" => "plus",
        "arrowBack" => "arrow-left",
        "arrowForward" => "arrow-right",
        "attachFile" => "paperclip",
        "calendarToday" => "calendar",
        "call" | "phone" => "phone",
        "camera" => "camera",
        "check" => "check",
        "close" => "x",
        "delete" => "trash",
        "download" => "download",
        "edit" => "pencil",
        "event" => "calendar-days",
        "error" => "circle-alert",
        "fastForward" => "fast-forward",
        "favorite" => "heart",
        "favoriteOff" => "heart-off",
        "folder" => "folder",
        "help" => "circle-question-mark",
        "home" => "house",
        "info" => "info",
        "locationOn" => "map-pin",
        "lock" => "lock",
        "lockOpen" => "lock-open",
        "mail" => "mail",
        "menu" => "menu",
        "moreVert" => "ellipsis-vertical",
        "moreHoriz" => "ellipsis",
        "notificationsOff" => "bell-off",
        "notifications" => "bell",
        "pause" => "pause",
        "payment" => "credit-card",
        "person" => "user",
        "photo" => "image",
        "play" => "play",
        "print" => "printer",
        "refresh" => "refresh-cw",
        "rewind" => "rewind",
        "search" => "search",
        "send" => "send",
        "settings" => "settings",
        "share" => "share-2",
        "shoppingCart" => "shopping-cart",
        "skipNext" => "skip-forward",
        "skipPrevious" => "skip-back",
        "star" => "star",
        "starHalf" => "star-half",
        "starOff" => "star-off",
        "stop" => "square",
        "upload" => "upload",
        "visibility" => "eye",
        "visibilityOff" => "eye-off",
        "volumeDown" => "volume-1",
        "volumeMute" => "volume",
        "volumeOff" => "volume-x",
        "volumeUp" => "volume-2",
        "warning" => "triangle-alert",
        _ => return None,
    })
}

/// The icon that `node` names, unless the sender drew one.
pub fn named(surface: &Surface, node: &Node) -> Option<Icon> {
    let file = file(asked(surface, node)?.as_str()?)?;
    Some(Icon::empty().path(format!("icons/{file}.svg")))
}

/// The icon of `node`, or nothing where it cannot be drawn.
pub fn draw(surface: &Surface, node: &Node) -> Option<AnyElement> {
    if let Some(icon) = named(surface, node) {
        return Some(icon.size(SIZE).into_any_element());
    }
    let path = match node.prop("name")? {
        Prop::Object(fields) if !field_text(fields, "svgPath").is_empty() => {
            field_text(fields, "svgPath")
        }
        _ => asked(surface, node)?["svgPath"].as_str()?,
    };
    let drawing = Image::from_bytes(ImageFormat::Svg, svg(path)?.into_bytes());
    Some(img(Arc::new(drawing)).size(SIZE).into_any_element())
}

/// What `node` asks for, written out or in the data. The runtime hands over a
/// path here as it was sent, because the catalog also allows an object.
fn asked<'a>(surface: &'a Surface, node: &'a Node) -> Option<&'a Value> {
    match node.prop("name")? {
        Prop::Object(fields) => surface.read(field_text(fields, "@path"), node),
        _ => value(node, "name"),
    }
}

/// A drawing of `path` on the 24 units that Material icons use. A path is
/// numbers and commands; anything else could close the attribute it is in.
fn svg(path: &str) -> Option<String> {
    let is_path = |letter: char| {
        letter.is_ascii_digit()
            || letter.is_ascii_whitespace()
            || "MmLlHhVvCcSsQqTtAaZzEe,.+-".contains(letter)
    };
    if path.trim().is_empty() || path.len() > LONGEST_PATH || !path.chars().all(is_path) {
        return None;
    }
    let ink = theme::INK;
    Some(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24"><path fill="#{ink:06x}" d="{path}"/></svg>"##
    ))
}

#[cfg(test)]
mod tests {
    // Not `super::*`: it would bring in GPUI's `test`, shadowing the built-in one.
    use gpui_kit::AssetSource as _;

    use serde_json::{Value, json};

    use super::{LONGEST_PATH, draw, file, named, svg};
    use crate::domain::surface::Surface;
    use crate::ui::shared::art::Assets;

    #[test]
    fn every_name_of_the_basic_catalog_has_a_drawing() {
        let catalog = a2ui_catalog_basic::catalog().unwrap();
        let schema = catalog.component("Icon").unwrap().schema();
        let names = &schema["properties"]["name"]["oneOf"][0]["enum"];
        let names = names.as_array().unwrap();
        assert!(names.len() > 50);
        for name in names {
            let name = name.as_str().unwrap();
            let file = file(name).unwrap_or_else(|| panic!("no drawing for {name}"));
            let drawing = Assets.load(&format!("icons/{file}.svg")).unwrap();
            assert!(drawing.is_some(), "{file}");
        }
    }

    #[gpui_kit::test]
    fn an_icon_is_named_or_drawn_by_the_sender(cx: &mut gpui_kit::TestAppContext) {
        let cx = cx.add_empty_window();
        let mut looks = |name: Value| {
            let block = json!({"version": "1.0", "createSurface": {
                "surfaceId": "s", "catalogId": crate::domain::parts::CATALOG_ID,
                "dataModel": {"icon": {"svgPath": "M1 1h2"}, "state": "check"},
                "components": [{"id": "root", "component": "Icon", "name": name}]}});
            let surface = Surface::parse(&block.to_string()).unwrap();
            let node = surface.node(surface.root().unwrap()).unwrap();
            cx.update(|_, _| {
                (
                    named(&surface, node).is_some(),
                    draw(&surface, node).is_some(),
                )
            })
        };
        assert_eq!(looks(json!("check")), (true, true));
        assert_eq!(looks(json!({"svgPath": "M1 1h2"})), (false, true));
        assert_eq!(looks(json!({"@path": "/icon"})), (false, true));
        for path in ["/state", "state"] {
            assert_eq!(looks(json!({ "@path": path })), (true, true), "{path}");
        }
        assert_eq!(looks(json!({"@path": "/none"})), (false, false));
        assert_eq!(looks(json!({"svgPath": "<"})), (false, false));
    }

    #[test]
    fn each_row_of_a_list_reads_its_own_icon() {
        let block = json!({"version": "1.0", "createSurface": {
            "surfaceId": "s", "catalogId": crate::domain::parts::CATALOG_ID,
            "dataModel": {"rows": [{"icon": "check"}, {"icon": "none"}, {"icon": "close"}]},
            "components": [
                {"id": "root", "component": "List",
                    "children": {"componentId": "row", "path": "/rows"}},
                {"id": "row", "component": "Icon", "name": {"@path": "icon"}}]}});
        let surface = Surface::parse(&block.to_string()).unwrap();
        let rows = surface.nodes().into_iter();
        let rows = rows.filter(|node| crate::domain::surface::kind(node) == Some("Icon"));
        let drawn: Vec<bool> = rows.map(|row| named(&surface, row).is_some()).collect();
        assert_eq!(drawn, [true, false, true]);
    }

    #[test]
    fn only_a_path_is_drawn() {
        assert!(
            svg("M12 2l3.1 6.3e1,-4z")
                .unwrap()
                .contains(r#"d="M12 2l3.1 6.3e1,-4z""#)
        );
        let long = "M1 1".repeat(LONGEST_PATH);
        for other in ["", " ", r#"M1"/><image href="x"#, "M1<", long.as_str()] {
            assert_eq!(svg(other), None);
        }
    }
}
