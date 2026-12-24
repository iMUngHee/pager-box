//! Draws what a message shows to be read. Each figure keeps how the person
//! looks at it: what is chosen, sorted or turned over.

mod chart;
mod layout;
mod structure;
mod table;

use gpui_kit::*;

use crate::domain::figure::Figure;
use crate::ui::form::figure::chart::ChartView;
use crate::ui::form::figure::structure::StructureView;
use crate::ui::form::figure::table::TableView;
use crate::ui::shared::theme;

/// The view of `figure`, inside a message that `scroll` scrolls.
pub fn view(figure: &Figure, scroll: &ScrollHandle, cx: &mut App) -> AnyView {
    let scroll = scroll.clone();
    match figure {
        Figure::Table(table) => {
            let table = table.clone();
            cx.new(|_| TableView::new(table, scroll)).into()
        }
        Figure::Chart(chart) => {
            let chart = chart.clone();
            cx.new(|cx| ChartView::new(chart, scroll, cx)).into()
        }
        Figure::Structure(structure) => {
            let structure = structure.clone();
            cx.new(|cx| StructureView::new(structure, scroll, cx))
                .into()
        }
    }
}

/// The name of a figure, with what belongs beside it.
fn head(label: &str) -> Div {
    let label = div()
        .min_w_0()
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.to_owned());
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x_3()
        .gap_y_1()
        .min_h(rems(1.75))
        .child(label)
}

/// A small text beside the name.
fn aside(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(theme::SMALL)
        .text_color(rgb(theme::MUTED))
        .child(text.into())
}

fn frame() -> Div {
    div()
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(theme::LINE))
        .bg(rgb(theme::BLOCK))
        .overflow_hidden()
}

/// Digits of one width, so that amounts below each other line up.
fn even_digits() -> FontFeatures {
    FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)]))
}

/// About how wide `text` is when a letter of ASCII takes `narrow` and any
/// other takes `wide`.
fn text_width(text: &str, narrow: f32, wide: f32) -> f32 {
    let letters = text.chars().map(|letter| match letter {
        ' '..='~' => narrow,
        _ => wide,
    });
    letters.sum()
}
