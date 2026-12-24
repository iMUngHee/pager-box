//! Bars and lines.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::domain::figure::{Chart, Shape, decimals, number, ticks};
use crate::ui::form::figure::table::TableView;
use crate::ui::form::figure::{even_digits, frame, head, text_width};
use crate::ui::shared::reveal::reveal;
use crate::ui::shared::theme;

/// The height of the drawing of lines, without the names below it.
const HEIGHT: f32 = 10.;
/// The part of the width the longest bar takes. Its amount stands after it.
const LONGEST: f32 = 0.8;
/// About the width of the drawing of lines where the window is small, in rems.
const NARROW: f32 = 26.;

pub struct ChartView {
    chart: Chart,
    /// The same values, for the person who wants them exactly.
    table: Entity<TableView>,
    is_table: bool,
    /// The place under the pointer or the keyboard.
    pointed: Option<usize>,
    /// Where the lines were drawn.
    plot: Rc<Cell<Bounds<Pixels>>>,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

impl ChartView {
    pub fn new(chart: Chart, scroll: ScrollHandle, cx: &mut Context<Self>) -> Self {
        let table = chart.table();
        let inside = scroll.clone();
        Self {
            chart,
            table: cx.new(|_| TableView::new(table, inside).bare()),
            is_table: false,
            pointed: None,
            plot: Rc::default(),
            focus: cx.focus_handle(),
            scroll,
        }
    }

    fn point_to(&mut self, place: Option<usize>, cx: &mut Context<Self>) {
        if self.pointed != place {
            self.pointed = place;
            cx.notify();
        }
    }

    /// Moves to another place by `key`, and tells whether it is one that does.
    fn press(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let last = self.chart.labels.len() - 1;
        let next = match (key, self.pointed) {
            ("left", Some(place)) => place.saturating_sub(1),
            ("right", Some(place)) => (place + 1).min(last),
            ("left" | "right" | "end", _) => last,
            ("home", _) => 0,
            _ => return false,
        };
        self.point_to(Some(next), cx);
        true
    }

    fn legend(&self, name: &str, series: usize) -> Div {
        div()
            .flex()
            .items_center()
            .gap(rems(0.35))
            .text_size(theme::SMALL)
            .text_color(rgb(theme::MUTED))
            .child(swatch(series))
            .child(name.to_owned())
    }

    fn bars(&self) -> Div {
        let (least, greatest) = self.chart.range();
        let share = |amount: f64| (amount / (greatest - least)) as f32 * LONGEST;
        let zero = share(-least);
        let names = self.chart.labels.iter().map(|label| wide(label));
        let names = rems(names.fold(2., f32::max).min(11.));
        let groups = self.chart.labels.iter().enumerate().map(|(place, label)| {
            let bars = self.chart.series.iter().enumerate();
            let bars = bars.map(|(at, series)| {
                let amount = series.values.get(place).copied().flatten();
                let length = amount.map_or(0., share);
                let bar = div()
                    .absolute()
                    .left(relative(zero + length.min(0.)))
                    .top(rems(0.12))
                    .w(relative(length.abs()))
                    .min_w(px(1.))
                    .h(rems(0.8))
                    .bg(rgb(theme::SERIES[at]))
                    .map(|bar| match length < 0. {
                        true => bar.rounded_l(px(4.)),
                        false => bar.rounded_r(px(4.)),
                    });
                let is_missing = amount.is_none();
                let said = amount.map_or("없음".to_owned(), |amount| self.chart.said(amount));
                let said = div()
                    .absolute()
                    .left(relative(zero + length.max(0.)))
                    .ml(rems(0.5))
                    .line_height(rems(1.05))
                    .whitespace_nowrap()
                    .text_size(theme::SMALL)
                    .font_features(even_digits())
                    .when(is_missing, |said| said.text_color(rgb(theme::MUTED)))
                    .child(said);
                div()
                    .relative()
                    .h(rems(1.05))
                    .children((!is_missing).then_some(bar))
                    .child(said)
            });
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(div().w(names).flex_none().child(label.clone()))
                .child(div().flex_1().min_w_0().flex().flex_col().children(bars))
        });
        div()
            .flex()
            .flex_col()
            .gap(rems(0.8))
            .p(rems(0.95))
            .children(groups)
    }

    /// Where the place `place` lies between the left and the right end.
    fn across(&self, place: usize) -> f32 {
        match self.chart.labels.len() {
            1 => 0.5,
            count => place as f32 / (count - 1) as f32,
        }
    }

    /// The marks of the height, and the height of an amount from 0 to 1.
    fn scale(&self) -> (Vec<f64>, impl Fn(f64) -> f32 + Copy + use<>) {
        let (least, greatest) = self.chart.range();
        let ticks = ticks(least, greatest);
        let (bottom, top) = (ticks[0], ticks[ticks.len() - 1]);
        let up = move |amount: f64| ((amount - bottom) / (top - bottom)) as f32;
        (ticks, up)
    }

    fn lines(&self, cx: &mut Context<Self>) -> Div {
        let (ticks, up) = self.scale();
        let digits = decimals(ticks.windows(2).map(|pair| pair[1] - pair[0]));
        let marks: Vec<String> = ticks.iter().map(|tick| number(*tick, digits)).collect();
        let left = marks.iter().map(|mark| wide(mark)).fold(1., f32::max) + 1.1;
        let named = self.names_at_ends();
        let right = if named.is_empty() {
            1.3
        } else {
            let names = self.chart.series.iter().map(|series| wide(&series.name));
            names.fold(0., f32::max) + 1.7
        };

        let grid = ticks.iter().zip(marks).map(|(tick, mark)| {
            let line = div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(relative(up(*tick)))
                .h(px(1.))
                .bg(rgb(theme::LINE));
            line.child(
                div()
                    .absolute()
                    .left(rems(-left))
                    .w(rems(left - 0.5))
                    .top(rems(-0.6))
                    .line_height(rems(1.2))
                    .text_right()
                    .child(mark),
            )
        });
        let labels = &self.chart.labels;
        let widest = labels.iter().map(|label| wide(label)).fold(1., f32::max) + 0.9;
        let room = (NARROW / widest).max(1.) as usize;
        let each = labels.len().div_ceil(room).max(1);
        let last = labels.len() - 1;
        // Counted from the end, as the latest matters most.
        let below = labels.iter().enumerate();
        let below = below.filter(|(place, _)| (last - place).is_multiple_of(each));
        let below = below.map(|(place, label)| {
            div()
                .absolute()
                .left(relative(self.across(place)))
                .top(relative(1.))
                .ml(rems(-widest / 2.))
                .mt(rems(0.4))
                .w(rems(widest))
                .text_center()
                .truncate()
                .child(label.clone())
        });
        let names = named.into_iter().map(|(series, height)| {
            div()
                .absolute()
                .left(relative(1.))
                .ml(rems(0.75))
                .bottom(relative(height))
                .mb(rems(-0.6))
                .line_height(rems(1.2))
                .whitespace_nowrap()
                .text_color(rgb(theme::INK))
                .child(self.chart.series[series].name.clone())
        });

        let plot = self.plot.clone();
        let series: Vec<Vec<Option<Point<f32>>>> = self
            .chart
            .series
            .iter()
            .map(|series| {
                let amounts = series.values.iter().enumerate();
                amounts
                    .map(|(place, amount)| {
                        amount.map(|amount| point(self.across(place), up(amount)))
                    })
                    .collect()
            })
            .collect();
        let pointed = self.pointed;
        let across = pointed.map(|place| self.across(place));
        let drawing = canvas(
            move |bounds, _, _| plot.set(bounds),
            move |bounds, (), window, _| {
                let on = |at: Point<f32>| {
                    point(
                        bounds.left() + bounds.size.width * at.x,
                        bounds.bottom() - bounds.size.height * at.y,
                    )
                };
                if let Some(across) = across {
                    let top = on(point(across, 1.));
                    let line = Bounds::new(top, size(px(1.), bounds.size.height));
                    window.paint_quad(fill(line, rgb(theme::EDGE)));
                }
                for (at, points) in series.iter().enumerate() {
                    paint_line(points, theme::SERIES[at], pointed, on, window);
                }
            },
        );
        let view = cx.weak_entity();
        let keys = view.clone();
        let area = div()
            .id("plot")
            .test_support()
            .role(accesskit::Role::Group)
            .aria_label(format!(
                "{} 그래프. 좌우 화살표로 값을 봅니다",
                self.chart.label
            ))
            .track_focus(&self.focus)
            .tab_index(0)
            .rounded(px(7.))
            .border_1()
            .border_color(transparent_black())
            .focus_visible(|area| area.border_color(rgb(theme::ACCENT_INK)))
            .pl(rems(left + 0.6))
            .pr(rems(right))
            .pt(rems(1.1))
            .pb(rems(2.2))
            .text_size(theme::SMALL)
            .text_color(rgb(theme::MUTED))
            .font_features(even_digits())
            .on_key_down(move |event, _, cx| {
                let Keystroke { key, modifiers, .. } = &event.keystroke;
                let moved = !modifiers.modified()
                    && keys
                        .update(cx, |this, cx| this.press(key, cx))
                        .unwrap_or(false);
                if moved {
                    cx.stop_propagation();
                }
            })
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.point_to(Some(this.nearest(event.position.x)), cx);
            }))
            .on_hover(cx.listener(|this, is_over: &bool, _, cx| {
                if !is_over {
                    this.point_to(None, cx);
                }
            }))
            .child(
                div()
                    .relative()
                    .h(rems(HEIGHT))
                    .children(grid)
                    .children(below)
                    .child(drawing.absolute().size_full())
                    .children(names)
                    .children(self.tip()),
            );
        div().child(reveal("plot-place", &self.scroll, area))
    }

    fn nearest(&self, x: Pixels) -> usize {
        let plot = self.plot.get();
        let last = self.chart.labels.len() - 1;
        let share = (x - plot.left()) / plot.size.width.max(px(1.));
        (share.clamp(0., 1.) * last as f32).round() as usize
    }

    /// The series whose names stand at the ends of their lines, and how high.
    /// There are none when two lines end too close for that.
    fn names_at_ends(&self) -> Vec<(usize, f32)> {
        let (_, up) = self.scale();
        if self.chart.series.len() < 2 {
            return Vec::new();
        }
        let ends = self.chart.series.iter().map(|series| {
            let last = series.values.last().copied().flatten();
            last.map(up)
        });
        let Some(ends) = ends.collect::<Option<Vec<f32>>>() else {
            return Vec::new();
        };
        let apart = 1.2 / HEIGHT;
        let is_close = |(at, end): (usize, &f32)| {
            let others = &ends[at + 1..];
            others.iter().any(|other| (end - other).abs() < apart)
        };
        let longest = self.chart.series.iter().map(|series| wide(&series.name));
        if ends.iter().enumerate().any(is_close) || longest.fold(0., f32::max) > 7. {
            return Vec::new();
        }
        ends.into_iter().enumerate().collect()
    }

    /// The values of the place the person points to.
    fn tip(&self) -> Option<Div> {
        let place = self.pointed?;
        let rows = self.chart.series.iter().enumerate().map(|(at, series)| {
            let amount = series.values.get(place).copied().flatten();
            let said = amount.map_or("없음".to_owned(), |amount| self.chart.said(amount));
            div()
                .flex()
                .items_center()
                .gap(rems(0.4))
                .child(swatch(at))
                .child(series.name.clone())
                .child(div().flex_1().min_w(rems(0.4)))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(said))
        });
        let across = self.across(place);
        let tip = div()
            .absolute()
            .top(rems(0.2))
            .map(|tip| match across > 0.5 {
                true => tip.right(relative(1. - across)).mr(rems(0.7)),
                false => tip.left(relative(across)).ml(rems(0.7)),
            })
            .px(rems(0.6))
            .py(rems(0.35))
            .rounded(px(7.))
            .border_1()
            .border_color(rgb(theme::EDGE))
            .bg(rgb(theme::SELECTED))
            .shadow_md()
            .whitespace_nowrap()
            .text_color(rgb(theme::INK))
            .child(self.chart.labels[place].clone())
            .children(rows);
        Some(tip)
    }
}

/// About how wide `text` is, in rems, at the small size.
fn wide(text: &str) -> f32 {
    text_width(text, 0.46, 0.76)
}

fn swatch(series: usize) -> Div {
    div()
        .size(rems(0.6))
        .flex_none()
        .rounded(px(3.))
        .bg(rgb(theme::SERIES[series]))
}

/// A line through `points`, broken where one is missing, with a dot at its
/// end, at the place `pointed`, and where a point stands alone.
fn paint_line(
    points: &[Option<Point<f32>>],
    color: u32,
    pointed: Option<usize>,
    on: impl Fn(Point<f32>) -> Point<Pixels>,
    window: &mut Window,
) {
    let mut line = PathBuilder::stroke(px(2.));
    let at = |place: usize| points.get(place).copied().flatten();
    for (place, here) in points.iter().enumerate() {
        let Some(here) = here else { continue };
        match place.checked_sub(1).and_then(at) {
            Some(_) => line.line_to(on(*here)),
            None => line.move_to(on(*here)),
        }
    }
    if let Ok(line) = line.build() {
        window.paint_path(line, rgb(color));
    }
    for (place, here) in points.iter().enumerate() {
        let Some(here) = here else { continue };
        let before = place.checked_sub(1).and_then(at);
        let is_alone = before.is_none() && at(place + 1).is_none();
        if is_alone || place + 1 == points.len() || pointed == Some(place) {
            let dot = Bounds::centered_at(on(*here), size(px(11.), px(11.)));
            let ring = quad(
                dot,
                px(5.5),
                rgb(color),
                px(2.),
                rgb(theme::BLOCK),
                BorderStyle::Solid,
            );
            window.paint_quad(ring);
        }
    }
}

impl Render for ChartView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_line = self.chart.shape == Shape::Line;
        let series = &self.chart.series;
        let has_legend =
            !self.is_table && series.len() > 1 && !(is_line && !self.names_at_ends().is_empty());
        let legend = has_legend.then(|| {
            let names = series.iter().enumerate();
            let names = names.map(|(at, series)| self.legend(&series.name, at));
            div().flex().flex_wrap().gap_x_3().children(names)
        });
        let turn = is_line.then(|| {
            let label = if self.is_table {
                "그래프로 보기"
            } else {
                "표로 보기"
            };
            let turn = Button::new("turn").ghost().small().label(label);
            let turn = turn.on_click(cx.listener(|this, _, _, cx| {
                this.is_table = !this.is_table;
                this.pointed = None;
                cx.notify();
            }));
            reveal("turn-place", &self.scroll, turn)
        });
        let content = if self.is_table {
            self.table.clone().into_any_element()
        } else if is_line {
            self.lines(cx).into_any_element()
        } else {
            self.bars().into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                head(&self.chart.label)
                    .children(legend)
                    .child(div().flex_1())
                    .children(turn),
            )
            .child(frame().child(content))
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: it would bring in GPUI's `test`, shadowing the built-in one.
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{ScrollHandle, TestAppContext, VisualTestContext};
    use serde_json::json;

    use super::ChartView;
    use crate::domain::figure::{Chart, Figure};

    fn chart(first: &[Option<f64>], second: &[Option<f64>]) -> Chart {
        let sent = json!({"id": "c", "component": "Chart", "variant": "line", "label": "그래프",
            "labels": vec!["이름"; first.len()],
            "series": [{"name": "가", "values": first}, {"name": "나", "values": second}]});
        match Figure::read(&sent) {
            Some(Ok(Figure::Chart(chart))) => chart,
            other => panic!("{other:?}"),
        }
    }

    #[gpui_kit::test]
    fn the_arrows_walk_along_a_line_and_the_table_shows_the_same(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let sent = chart(&[Some(1.), None, Some(9.)], &[Some(3.), Some(2.), Some(1.)]);
        let (view, cx) = cx.add_window_view(|_, cx| ChartView::new(sent, ScrollHandle::new(), cx));
        cx.update(|window, cx| {
            window.render_frame(cx);
            let focus = view.read(cx).focus.clone();
            window.focus(&focus, cx);
            window.render_frame(cx);
        });
        let press = |keys: &str, cx: &mut VisualTestContext| {
            cx.simulate_keystrokes(keys);
            view.read_with(cx, |view, _| view.pointed)
        };
        assert_eq!(press("left", cx), Some(2), "from the latest");
        assert_eq!(press("left", cx), Some(1));
        assert_eq!(press("home", cx), Some(0));
        assert_eq!(press("left", cx), Some(0));
        cx.update(|window, cx| {
            window.click("turn", cx);
            window.render_frame(cx);
            assert!(window.try_find("plot").is_none());
            assert!(window.try_find(("sort", 1_usize)).is_some());
        });
    }

    #[gpui_kit::test]
    fn names_stand_at_the_ends_only_where_they_do_not_meet(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let ends = |second: Option<f64>, cx: &mut TestAppContext| {
            let sent = chart(&[Some(0.), Some(10.)], &[Some(0.), second]);
            let view = cx.update(|cx| {
                use gpui_kit::AppContext as _;
                cx.new(|cx| ChartView::new(sent, ScrollHandle::new(), cx))
            });
            view.read_with(cx, |view, _| view.names_at_ends().len())
        };
        assert_eq!(ends(Some(2.), cx), 2);
        assert_eq!(ends(Some(9.8), cx), 0);
        assert_eq!(ends(None, cx), 0, "nothing to stand beside");
    }
}
