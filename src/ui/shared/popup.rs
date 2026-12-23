//! Keeps a popup beside its field, not over it.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::popover::Popover;
use gpui_kit::*;

/// Between the field and a popup next to it.
const GAP: Pixels = px(8.);
/// The library keeps a popup this far from the edge of the window.
const EDGE: Pixels = px(4.);
/// The padding that the library puts around the content, on both sides.
const FRAME: Rems = rems(1.5);

/// Where a field and its popup were drawn last.
#[derive(Clone, Default)]
pub struct Room {
    field: Rc<Cell<Option<Bounds<Pixels>>>>,
    popup: Rc<Cell<Option<Size<Pixels>>>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Side {
    Below,
    Above,
    Beside,
}

impl Room {
    /// `field`, watched for where it is.
    pub fn around(&self, field: Div) -> Div {
        let place = self.field.clone();
        field.relative().child(
            canvas(move |bounds, _, _| place.set(Some(bounds)), |_, _, _, _| {})
                .absolute()
                .size_full(),
        )
    }

    /// `content` of the popup, watched for its size.
    pub fn inside(&self, content: Div) -> Div {
        let popup = self.popup.clone();
        let measure = move |bounds: Bounds<Pixels>, window: &mut Window, _: &mut App| {
            let frame = FRAME.to_pixels(window.rem_size());
            let size = size(bounds.size.width + frame, bounds.size.height + frame);
            if popup.replace(Some(size)) != Some(size) {
                window.on_next_frame(|window, _| window.refresh());
            }
        };
        content.relative().child(
            canvas(measure, |_, _, _, _| {})
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
        )
    }

    /// Puts `popover` where it leaves the field in view.
    pub fn place(&self, popover: Popover, window: &Window) -> Popover {
        let Some(field) = self.field.get() else {
            return popover;
        };
        let rem = window.rem_size();
        // About what a calendar takes, until the popup was drawn once.
        let popup = self.popup.get().unwrap_or(size(rem * 17., rem * 24.));
        let view = window.viewport_size();
        match side(field, popup, view) {
            Side::Below => popover,
            Side::Above => popover.anchor(Anchor::BottomLeft),
            Side::Beside => {
                let left = field.right() + GAP;
                popover.boundary(Bounds::new(
                    point(left, px(0.)),
                    size(view.width - left, view.height),
                ))
            }
        }
    }
}

fn side(field: Bounds<Pixels>, popup: Size<Pixels>, view: Size<Pixels>) -> Side {
    let (above, below) = (field.top(), view.height - field.bottom());
    let height = popup.height + GAP;
    if below >= height {
        Side::Below
    } else if above >= height {
        Side::Above
    } else if view.width - field.right() >= popup.width + GAP + EDGE {
        Side::Beside
    } else if above > below {
        Side::Above
    } else {
        Side::Below
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: it would bring in GPUI's `test`, shadowing the built-in one.
    use gpui_kit::{Bounds, point, px, size};

    use super::{Side, side};

    #[test]
    fn a_popup_leaves_its_field_in_view() {
        let field = |top: f32| Bounds::new(point(px(300.), px(top)), size(px(200.), px(30.)));
        let popup = size(px(250.), px(300.));
        let wide = size(px(800.), px(600.));
        assert_eq!(side(field(100.), popup, wide), Side::Below);
        assert_eq!(side(field(262.), popup, wide), Side::Below, "just enough");
        assert_eq!(side(field(263.), popup, wide), Side::Beside);
        assert_eq!(side(field(308.), popup, wide), Side::Above, "just enough");
        assert_eq!(side(field(307.), popup, wide), Side::Beside);
        let slim = size(px(761.), px(600.));
        assert_eq!(side(field(263.), popup, slim), Side::Below);
        assert_eq!(side(field(300.), popup, slim), Side::Above);
        let enough = size(px(762.), px(600.));
        assert_eq!(side(field(300.), popup, enough), Side::Beside);
    }
}
