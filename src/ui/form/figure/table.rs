//! A table whose headers sort it.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::domain::figure::{Kind, Sort, Table};
use crate::ui::form::figure::{even_digits, frame, head, text_width};
use crate::ui::shared::reveal::reveal;
use crate::ui::shared::theme;

/// The rows a long table shows at first.
const FIRST: usize = 20;
/// What a column keeps where there is little room, in rems.
const WIDEST: f32 = 11.;
/// Around the text of a header.
const BESIDE: Rems = rems(0.35);

pub struct TableView {
    table: Table,
    /// The text of every cell, by column.
    shown: Vec<Vec<SharedString>>,
    /// The part of the width each column takes, in rems where there is little.
    widths: Vec<f32>,
    sort: Option<Sort>,
    is_whole: bool,
    /// Whether it stands alone, with its own name and frame.
    is_framed: bool,
    scroll: ScrollHandle,
}

impl TableView {
    pub fn new(table: Table, scroll: ScrollHandle) -> Self {
        let columns = 0..table.columns.len();
        let shown: Vec<Vec<SharedString>> = columns
            .map(|column| table.shown(column).into_iter().map(Into::into).collect())
            .collect();
        let headers = table.columns.iter().zip(&shown);
        let widths = headers.map(|(column, cells)| {
            let wider = if column.kind == Kind::Code { 1.12 } else { 1. };
            let cells = cells.iter().map(|cell| width(cell) * wider);
            // The header keeps room for the sign of its order.
            let widest = cells.fold(width(&column.label) + 1.1, f32::max);
            (widest + 1.7).clamp(3.5, 24.)
        });
        Self {
            widths: widths.collect(),
            table,
            shown,
            sort: None,
            is_whole: false,
            is_framed: true,
            scroll,
        }
    }

    /// Leaves the name and the frame to what it is part of.
    pub fn bare(self) -> Self {
        Self {
            is_framed: false,
            ..self
        }
    }

    fn sort_by(&mut self, column: usize, cx: &mut Context<Self>) {
        self.sort = self.table.next_sort(self.sort, column);
        cx.notify();
    }

    fn cell(&self, column: usize) -> Div {
        let width = self.widths[column];
        let is_number = self.table.columns[column].kind.is_number();
        div()
            .flex_grow(width)
            .flex_shrink_1()
            .flex_basis(relative(0.))
            .min_w(rems(width.min(WIDEST)))
            .px(rems(0.8))
            .when(is_number, |cell| {
                cell.text_right().font_features(even_digits())
            })
    }

    fn header(&self, column: usize, cx: &mut Context<Self>) -> Div {
        let Self { table, sort, .. } = self;
        let label = &table.columns[column].label;
        let is_number = table.columns[column].kind.is_number();
        let sort = sort.filter(|sort| sort.column == column);
        let sign = sort.map(|sort| {
            let sign = if sort.is_falling { "down" } else { "up" };
            let sign = Icon::empty().path(format!("icons/arrow-{sign}.svg"));
            sign.size(rems(0.8)).flex_none()
        });
        let order = match sort {
            Some(sort) if sort.is_falling => ", 내림차순",
            Some(_) => ", 오름차순",
            None => "",
        };
        let content = div()
            .flex()
            .min_w_0()
            .items_center()
            .gap_1()
            .text_size(theme::SMALL)
            .text_color(rgb(if sort.is_some() {
                theme::INK
            } else {
                theme::MUTED
            }))
            .child(div().min_w_0().truncate().child(label.clone()))
            .children(sign);
        let button = Button::new(("sort", column))
            .ghost()
            .small()
            .px(BESIDE)
            .max_w_full()
            .accessibility_label(format!("{label} 정렬{order}"))
            .child(content)
            .on_click(cx.listener(move |this, _, _, cx| this.sort_by(column, cx)));
        let named = !label.is_empty();
        self.cell(column)
            .py(rems(0.2))
            .flex()
            .when(is_number, |cell| cell.justify_end())
            // The text is in line with the cells, not the edge of the button.
            .children(named.then(|| div().min_w_0().mx(-BESIDE).child(button)))
    }

    fn row(&self, place: usize, is_first: bool, cx: &App) -> Div {
        let code = &cx.theme().mono_font_family;
        let cells = self.table.columns.iter().enumerate().map(|(column, held)| {
            let text = self.shown[column][place].clone();
            self.cell(column)
                .py(rems(0.45))
                .when(held.kind == Kind::Code, |cell| {
                    cell.font_family(code.clone()).text_size(theme::SMALL)
                })
                .child(text)
        });
        div()
            .flex()
            .items_center()
            .when(!is_first, |row| {
                row.border_t_1().border_color(rgb(theme::LINE))
            })
            .hover(|row| row.bg(rgb(theme::SELECTED)))
            .children(cells)
    }
}

/// About how wide `text` is, in rems.
fn width(text: &str) -> f32 {
    text_width(text, 0.5, 0.85)
}

impl Render for TableView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let columns = 0..self.table.columns.len();
        let headers: Vec<Div> = columns.map(|column| self.header(column, cx)).collect();
        let header = div()
            .flex()
            .items_center()
            .border_b_1()
            .border_color(rgb(theme::LINE))
            .children(headers);
        let order = self.table.order(self.sort);
        let hidden = if self.is_whole {
            0
        } else {
            order.len().saturating_sub(FIRST)
        };
        let shown = &order[..order.len() - hidden];
        let rows = shown.iter().enumerate();
        let rows = rows.map(|(line, place)| self.row(*place, line == 0, cx));
        let empty = order.is_empty().then(|| {
            div()
                .p_3()
                .text_color(rgb(theme::MUTED))
                .child("줄이 없습니다")
        });
        let more = (hidden > 0).then(|| {
            let more = Button::new("more")
                .ghost()
                .w_full()
                .label(format!("나머지 {hidden}줄 보기"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.is_whole = true;
                    cx.notify();
                }));
            let more = reveal("more-place", &self.scroll, more);
            div()
                .border_t_1()
                .border_color(rgb(theme::LINE))
                .child(more)
        });
        let least = self
            .widths
            .iter()
            .map(|width| width.min(WIDEST))
            .sum::<f32>();
        let table = div()
            .id("table")
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .text_size(theme::NORMAL)
            .child(
                div()
                    .min_w(rems(least))
                    .child(reveal("headers", &self.scroll, header))
                    .children(rows)
                    .children(empty),
            );
        if self.is_framed {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(head(&self.table.label))
                .child(frame().child(table).children(more))
        } else {
            div().child(table).children(more)
        }
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: it would bring in GPUI's `test`, shadowing the built-in one.
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{ScrollHandle, TestAppContext};

    use super::{FIRST, TableView};
    use crate::domain::figure::{Cell, Column, Kind, Sort, Table};

    #[gpui_kit::test]
    fn a_header_sorts_and_a_long_table_opens(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let table = Table {
            label: "표".into(),
            columns: vec![Column {
                label: "수".into(),
                kind: Kind::Number,
            }],
            rows: (0..=FIRST)
                .map(|row| vec![Cell::Number(row as f64)])
                .collect(),
        };
        let (view, cx) = cx.add_window_view(|_, _| TableView::new(table, ScrollHandle::new()));
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click(("sort", 0_usize), cx);
            window.render_frame(cx);
            window.click("more", cx);
            window.render_frame(cx);
            assert!(window.try_find("more").is_none());
        });
        view.read_with(cx, |view, _| {
            let falling = Sort {
                column: 0,
                is_falling: true,
            };
            assert_eq!(view.sort, Some(falling));
            assert!(view.is_whole);
        });
    }
}
