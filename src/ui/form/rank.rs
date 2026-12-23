//! Puts options in order: by dragging a row, or with the buttons on it.

use std::rc::Rc;

use a2ui_runtime::NodeId;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Icon, IconName};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::ui::shared::theme;

type Move = Rc<dyn Fn(usize, usize, &mut Window, &mut App)>;

pub struct Entry {
    pub value: String,
    pub label: String,
}

/// The row on the pointer.
#[derive(Clone)]
struct Dragged {
    rank: NodeId,
    from: usize,
    label: SharedString,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py(px(7.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(theme::ACCENT_INK))
            .bg(rgb(theme::SELECTED))
            .text_size(theme::NORMAL)
            .text_color(rgb(theme::INK))
            .child(self.label.clone())
    }
}

/// `entries` first to last. `on_move` gets the places from and to which an
/// entry goes; without it the order is locked.
pub fn rank(rank: NodeId, name: &str, entries: Vec<Entry>, on_move: Option<Move>) -> Div {
    let last = entries.len().saturating_sub(1);
    let rows = entries.into_iter().enumerate().map(|(place, entry)| {
        let Entry { value, label } = entry;
        let row = div()
            .id(SharedString::from(format!("{name}:{value}")))
            .flex()
            .items_center()
            .gap(px(10.))
            .pl(px(10.))
            .pr(px(6.))
            .min_h(rems(2.5))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(theme::LINE))
            .bg(rgb(theme::BLOCK))
            .when(on_move.is_some(), |row| {
                row.cursor_grab().child(
                    Icon::empty()
                        .path("icons/grip-vertical.svg")
                        .size(rems(0.95))
                        .text_color(rgb(theme::EDGE)),
                )
            })
            .child(
                div()
                    .w(rems(1.2))
                    .flex_none()
                    .text_color(rgb(theme::MUTED))
                    .child(format!("{}", place + 1)),
            )
            .child(div().flex_1().min_w_0().py(px(6.)).child(label.clone()));
        let Some(on_move) = on_move.clone() else {
            return row.into_any_element();
        };
        let step = |way: &str, icon: IconName, to: Option<usize>| {
            let on_move = on_move.clone();
            Button::new(SharedString::from(format!("{name}:{value}:{way}")))
                .ghost()
                .size(rems(1.9))
                .icon(Icon::new(icon).size(rems(0.95)))
                .accessibility_label(match way {
                    "up" => format!("{label} 위로"),
                    _ => format!("{label} 아래로"),
                })
                // It stays pressable at the end, or the keyboard would lose
                // its place there.
                .when(to.is_none(), |button| button.opacity(0.35))
                .on_click(move |_, window, cx| {
                    if let Some(to) = to {
                        on_move(place, to, window, cx);
                    }
                })
        };
        let up = step("up", IconName::ChevronUp, place.checked_sub(1));
        let down = Some(place + 1).filter(|to| *to <= last);
        let down = step("down", IconName::ChevronDown, down);
        let dragged = Dragged {
            rank,
            from: place,
            label: label.into(),
        };
        let dropped = on_move.clone();
        row.child(div().flex().flex_none().child(up).child(down))
            .on_drag(dragged, |dragged, _, _, cx| {
                let dragged = dragged.clone();
                cx.new(|_| dragged)
            })
            .can_drop(move |dragged, _, _| {
                dragged
                    .downcast_ref::<Dragged>()
                    .is_some_and(|dragged| dragged.rank == rank)
            })
            .drag_over::<Dragged>(move |style, dragged, _, _| {
                if dragged.rank == rank {
                    style.border_color(rgb(theme::ACCENT_INK))
                } else {
                    style
                }
            })
            .on_drop(move |dragged: &Dragged, window, cx| {
                if dragged.from != place {
                    dropped(dragged.from, place, window, cx);
                }
            })
            .into_any_element()
    });
    div().flex().flex_col().gap(px(6.)).children(rows)
}
