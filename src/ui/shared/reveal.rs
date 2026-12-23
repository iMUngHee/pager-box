//! Keeps what the keyboard reaches in view.

use gpui_kit::*;

/// Space left between a revealed element and the edge of the view.
const MARGIN: Pixels = px(12.);

/// Holds `child`, and scrolls `scroll` to it when the keyboard moves the focus
/// into it.
#[derive(IntoElement)]
pub struct Reveal {
    id: ElementId,
    scroll: ScrollHandle,
    child: AnyElement,
}

pub fn reveal(id: impl Into<ElementId>, scroll: &ScrollHandle, child: impl IntoElement) -> Reveal {
    Reveal {
        id: id.into(),
        scroll: scroll.clone(),
        child: child.into_any_element(),
    }
}

struct Watched {
    focus: FocusHandle,
    was_focused: bool,
}

impl RenderOnce for Reveal {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let watched = window.use_keyed_state(self.id, cx, |_, cx| Watched {
            focus: cx.focus_handle(),
            was_focused: false,
        });
        let focus = watched.read(cx).focus.clone();
        let scroll = self.scroll;
        div()
            .min_w_0()
            .track_focus(&focus)
            .on_children_prepainted(move |bounds, window, cx| {
                let focused = focus.contains_focused(window, cx);
                let before = watched.update(cx, |watched, _| {
                    std::mem::replace(&mut watched.was_focused, focused)
                });
                if !focused || before || !window.last_input_was_keyboard() {
                    return;
                }
                let Some(child) = bounds.first() else { return };
                bring_into_view(*child, &scroll, window);
            })
            .child(self.child)
    }
}

/// Scrolls `scroll` so that `child`, as it was just laid out, can be seen.
pub fn bring_into_view(child: Bounds<Pixels>, scroll: &ScrollHandle, window: &mut Window) {
    let by = distance(child, scroll.bounds());
    if by != px(0.) {
        let offset = scroll.offset();
        scroll.set_offset(point(offset.x, offset.y + by));
        window.request_animation_frame();
    }
}

/// How far the content moves down so that `child` lies inside `view`. The top
/// wins when both edges cannot be shown.
fn distance(child: Bounds<Pixels>, view: Bounds<Pixels>) -> Pixels {
    let above = view.top() + MARGIN - child.top();
    let below = view.bottom() - MARGIN - child.bottom();
    if above > px(0.) {
        above
    } else if below < px(0.) {
        below.max(above)
    } else {
        px(0.)
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: it would bring in GPUI's `test`, shadowing the built-in one.
    use gpui_kit::{Bounds, point, px, size};

    use super::distance;

    #[test]
    fn moves_only_as_far_as_needed() {
        let at =
            |top: f32, height: f32| Bounds::new(point(px(0.), px(top)), size(px(10.), px(height)));
        let view = at(100., 200.);
        assert_eq!(distance(at(150., 50.), view), px(0.));
        assert_eq!(distance(at(290., 50.), view), px(-52.));
        assert_eq!(distance(at(90., 50.), view), px(22.));
        assert_eq!(
            distance(at(200., 500.), view),
            px(-88.),
            "taller than the view"
        );
    }
}
