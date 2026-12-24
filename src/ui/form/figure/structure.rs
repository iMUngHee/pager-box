//! A structure and how it changes: layers from left to right, boxes in them
//! and lines between.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::domain::figure::{Change, Part, Side, Structure};
use crate::ui::form::figure::layout::{Area, Layout, Line, layout};
use crate::ui::form::figure::{aside, frame, head};
use crate::ui::shared::reveal::reveal;
use crate::ui::shared::theme;

/// The size of text that the layout counts in.
const USUAL: f32 = 17.;
const CHANGES: [Change; 3] = [Change::Added, Change::Changed, Change::Removed];
const SIDES: [(Side, &str); 3] = [
    (Side::Before, "전"),
    (Side::Both, "변경"),
    (Side::After, "후"),
];
/// What is not linked to the chosen box.
const FAINT: f32 = 0.22;
const ARROW: f32 = 8.;
const CORNER: f32 = 8.;
const DOTS: f32 = 18.;

/// A line as it is painted.
struct Stroke {
    points: Vec<(f32, f32)>,
    change: Change,
    is_faint: bool,
}

pub struct StructureView {
    structure: Structure,
    layout: Layout,
    side: Side,
    chosen: Option<usize>,
    focus: FocusHandle,
    /// Scrolls the drawing sideways.
    across: ScrollHandle,
    scroll: ScrollHandle,
}

/// How a change looks: its colour, its sign and its word.
fn look(change: Change) -> Option<(u32, &'static str, &'static str)> {
    match change {
        Change::Same => None,
        Change::Added => Some((theme::GOOD, "plus", "추가")),
        Change::Changed => Some((theme::WARNING, "pencil", "바뀜")),
        Change::Removed => Some((theme::BAD, "minus", "삭제")),
    }
}

/// The drawing of the library for an icon of the catalog.
fn icon(name: &str) -> &'static str {
    match name {
        "app" => "layout-dashboard",
        "window" => "app-window",
        "form" => "sliders-horizontal",
        "list" => "list",
        "inbox" => "inbox",
        "send" => "send",
        "timer" => "timer",
        "link" => "plug",
        "terminal" => "terminal",
        "file" => "file-text",
        "folder" => "folder",
        "book" => "book-open",
        "database" => "database",
        "server" => "server",
        "cloud" => "cloud",
        "web" => "globe",
        "code" => "code-xml",
        "queue" => "layers",
        "key" => "key-round",
        "lock" => "lock",
        "user" => "user",
        "agent" => "bot",
        "gauge" => "gauge",
        "settings" => "settings",
        "search" => "search",
        "bell" => "bell",
        "image" => "image",
        "test" => "flask-conical",
        _ => "package",
    }
}

fn lucide(name: &str) -> Icon {
    Icon::empty().path(format!("icons/{name}.svg"))
}

fn units(amount: f32) -> Rems {
    rems(amount / USUAL)
}

impl StructureView {
    pub fn new(structure: Structure, scroll: ScrollHandle, cx: &mut Context<Self>) -> Self {
        Self {
            layout: layout(&structure),
            structure,
            side: Side::default(),
            chosen: None,
            focus: cx.focus_handle(),
            across: ScrollHandle::new(),
            scroll,
        }
    }

    fn look_at(&mut self, side: Side, cx: &mut Context<Self>) {
        self.side = side;
        let is_shown = |part: &usize| side.shows(self.structure.parts[*part].change);
        self.chosen = self.chosen.filter(is_shown);
        cx.notify();
    }

    fn choose(&mut self, part: usize, cx: &mut Context<Self>) {
        self.chosen = (self.chosen != Some(part)).then_some(part);
        cx.notify();
    }

    /// Moves to another box by `key`, and tells whether it is one that does.
    fn press(&mut self, key: &str, window: &Window, cx: &mut Context<Self>) -> bool {
        let next = match (key, self.chosen) {
            ("enter" | "space", Some(_)) => None,
            ("left" | "right" | "up" | "down", Some(part)) => self.beside(part, key).or(Some(part)),
            ("left" | "right" | "up" | "down" | "enter" | "space", None) => {
                let mut parts = self.structure.parts.iter();
                parts.position(|part| self.side.shows(part.change))
            }
            _ => return false,
        };
        self.chosen = next;
        if let Some(part) = next {
            self.show(part, window);
        }
        cx.notify();
        true
    }

    /// The nearest box that is shown in the direction of `key`.
    fn beside(&self, part: usize, key: &str) -> Option<usize> {
        let Structure { parts, .. } = &self.structure;
        let layer = parts[part].layer;
        let away = |other: usize| {
            let across = parts[other].layer.abs_diff(layer) as f32;
            let down = (self.layout.boxes[other].y - self.layout.boxes[part].y).abs();
            across * 10_000. + down
        };
        let lies_there = |other: &usize| {
            let held = &parts[*other];
            self.side.shows(held.change)
                && match key {
                    "left" => held.layer < layer,
                    "right" => held.layer > layer,
                    "up" => held.layer == layer && *other < part,
                    _ => held.layer == layer && *other > part,
                }
        };
        let others = (0..parts.len()).filter(lies_there);
        others.min_by(|one, other| away(*one).total_cmp(&away(*other)))
    }

    /// Scrolls sideways until the box of `part` can be seen.
    fn show(&self, part: usize, window: &Window) {
        let unit = window.rem_size() / USUAL;
        let area = self.layout.boxes[part];
        let margin = unit * 12.;
        let (left, right) = (
            unit * area.x - margin,
            unit * (area.x + area.width) + margin,
        );
        let view = self.across.bounds().size.width;
        let offset = self.across.offset();
        let hidden = -offset.x;
        let next = if left < hidden {
            left
        } else if right > hidden + view {
            right - view
        } else {
            return;
        };
        self.across.set_offset(point(-next.max(px(0.)), offset.y));
    }

    fn is_faint(&self, part: usize) -> bool {
        let chosen = self.chosen;
        chosen.is_some_and(|chosen| !self.structure.is_near(chosen, part, self.side))
    }

    /// The change that is marked: a single side has none.
    fn marked(&self, change: Change) -> Change {
        match self.side {
            Side::Both => change,
            Side::Before | Side::After => Change::Same,
        }
    }

    fn draw_box(&self, place: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let part = &self.structure.parts[place];
        let Area {
            x,
            y,
            width,
            height,
        } = self.layout.boxes[place];
        let change = self.marked(part.change);
        let mark = look(change);
        let block: Hsla = rgb(theme::SELECTED).into();
        let (from, to, edge) = match mark {
            None => (block, rgb(theme::BLOCK).into(), rgb(theme::EDGE).into()),
            Some((color, ..)) => {
                let color: Hsla = rgb(color).into();
                let block: Hsla = rgb(theme::BLOCK).into();
                (
                    block.blend(color.opacity(0.14)),
                    block.blend(color.opacity(0.07)),
                    color.opacity(if change == Change::Changed { 0.7 } else { 1. }),
                )
            }
        };
        let is_removed = change == Change::Removed;
        let ink = mark.map_or(theme::MUTED, |(color, ..)| color);
        let is_chosen = self.chosen == Some(place);
        let said = [mark.map_or("", |(_, _, word)| word), &part.note];
        let said = said.into_iter().filter(|said| !said.is_empty());
        let said: Vec<&str> = std::iter::once(part.name.as_str()).chain(said).collect();
        div()
            .id(("part", place))
            .test_support()
            .role(accesskit::Role::Button)
            .aria_label(said.join(", "))
            .aria_selected(is_chosen)
            .absolute()
            .left(units(x))
            .top(units(y))
            .w(units(width))
            .h(units(height))
            .flex()
            .items_center()
            .gap(units(9.))
            .px(units(10.))
            .rounded(px(9.))
            .border_1()
            .border_color(edge)
            .when(is_removed, |part| part.border_dashed())
            .bg(linear_gradient(
                180.,
                linear_color_stop(from, 0.),
                linear_color_stop(to, 1.),
            ))
            .when(!is_removed, |part| part.shadow_md())
            .when(self.is_faint(place), |part| part.opacity(FAINT))
            .cursor_pointer()
            .hover(|part| part.border_color(rgb(theme::INK)))
            .on_click(cx.listener(move |this, _, _, cx| this.choose(place, cx)))
            .when(is_chosen, |part| {
                part.child(
                    div()
                        .absolute()
                        .inset(px(-4.))
                        .rounded(px(12.))
                        .border_2()
                        .border_color(rgb(theme::ACCENT_INK)),
                )
            })
            .child(
                div()
                    .size(units(26.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(7.))
                    .bg(white().opacity(0.05))
                    .child(
                        lucide(icon(&part.icon))
                            .size(units(16.))
                            .text_color(rgb(ink)),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(units(14.))
                    .line_height(units(18.))
                    .font_weight(FontWeight::MEDIUM)
                    .line_clamp(2)
                    .text_ellipsis()
                    .when(is_removed, |name| {
                        name.line_through().text_color(rgb(theme::BAD))
                    })
                    .child(part.name.clone()),
            )
            .children(mark.map(|_| {
                // Over the corner, where no line arrives.
                div()
                    .absolute()
                    .top(units(-11.))
                    .left(units(-7.))
                    .children(sign(change))
            }))
    }

    fn draw_label(&self, line: &Line, label: &str, change: Change, faint: bool) -> Option<Div> {
        let Area {
            x,
            y,
            width,
            height,
        } = line.label?;
        let color = look(change).map(|(color, ..)| color);
        Some(
            div()
                .absolute()
                .left(units(x))
                .top(units(y))
                .w(units(width))
                .h(units(height))
                .flex()
                .items_center()
                .justify_center()
                .px(units(4.))
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(color.unwrap_or(theme::EDGE)))
                .bg(rgb(theme::WINDOW))
                .text_size(units(12.))
                .text_color(rgb(color.unwrap_or(theme::MUTED)))
                .when(faint, |label| label.opacity(FAINT))
                .child(div().min_w_0().truncate().child(label.to_owned())),
        )
    }

    fn draw(&self, cx: &mut Context<Self>) -> Div {
        let Layout {
            width,
            height,
            columns,
            lines,
            ..
        } = &self.layout;
        let layers = columns.iter().zip(&self.structure.layers);
        let layers = layers.map(|((x, width), name)| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(units(x - 12.))
                .w(units(width + 24.))
                .border_x_1()
                .border_color(white().opacity(0.05))
                .bg(white().opacity(0.022))
                .pt(units(9.))
                .px_1()
                .text_center()
                .truncate()
                .text_size(theme::SMALL)
                .text_color(rgb(theme::MUTED))
                .child(name.clone())
        });
        let shown = self.structure.links.iter().zip(lines);
        let shown = shown.filter(|(link, _)| self.side.shows(link.change));
        let shown: Vec<_> = shown
            .map(|(link, line)| {
                let faint = self
                    .chosen
                    .is_some_and(|chosen| link.from != chosen && link.to != chosen);
                (link, line, self.marked(link.change), faint)
            })
            .collect();
        let labels = shown.iter().filter_map(|(link, line, change, faint)| {
            self.draw_label(line, &link.label, *change, *faint)
        });
        let labels: Vec<Div> = labels.collect();
        let strokes = shown.iter().map(|(_, line, change, faint)| Stroke {
            points: line.points.clone(),
            change: *change,
            is_faint: *faint,
        });
        let strokes: Vec<Stroke> = strokes.collect();
        let drawing = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let unit = window.rem_size() / USUAL;
                paint_dots(bounds, unit, window);
                for stroke in &strokes {
                    paint_link(stroke, bounds.origin, unit, window);
                }
            },
        );
        let parts = self.structure.parts.iter().enumerate();
        let parts = parts.filter(|(_, part)| self.side.shows(part.change));
        let parts: Vec<AnyElement> = parts
            .map(|(place, _)| self.draw_box(place, cx).into_any_element())
            .collect();
        div()
            .relative()
            .flex_none()
            .mx_auto()
            .w(units(*width))
            .h(units(*height))
            .children(layers)
            .child(drawing.absolute().size_full())
            .children(parts)
            .children(labels)
    }

    /// What the chosen box says about itself.
    fn detail(&self, cx: &App) -> Div {
        let line = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(rems(0.6))
            .gap_y_1()
            .min_h(rems(2.7))
            .px(rems(0.85))
            .py(rems(0.5))
            .border_t_1()
            .border_color(rgb(theme::LINE))
            .text_size(units(14.));
        let Some(part) = self.chosen.map(|part| &self.structure.parts[part]) else {
            return line.child(aside("상자를 누르면 설명과 이어진 곳을 보여 줍니다"));
        };
        let Part {
            name,
            change,
            note,
            file,
            ..
        } = part;
        let file = (!file.is_empty()).then(|| {
            div()
                .min_w_0()
                .font_family(cx.theme().mono_font_family.clone())
                .text_size(theme::SMALL)
                .text_color(rgb(theme::MUTED))
                .child(file.clone())
        });
        let is_plain = note.is_empty() && self.structure.has_changes() && *change == Change::Same;
        let note = if is_plain {
            "바뀐 점이 없습니다"
        } else {
            note
        };
        line.children(sign(*change))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(name.clone()))
            .child(div().min_w_0().child(note.to_owned()))
            .child(div().flex_1())
            .children(file)
    }
}

/// The word of `change` on its colour, with its sign.
fn sign(change: Change) -> Option<Div> {
    let (color, sign, word) = look(change)?;
    let ink = rgb(theme::WINDOW);
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(units(3.))
            .h(units(19.))
            .pl(units(5.))
            .pr(units(7.))
            .rounded_full()
            .bg(rgb(color))
            .text_size(units(12.))
            .line_height(units(19.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(ink)
            .whitespace_nowrap()
            .child(lucide(sign).size(units(11.)).text_color(ink))
            .child(word),
    )
}

fn paint_dots(bounds: Bounds<Pixels>, unit: Pixels, window: &mut Window) {
    let step = unit * DOTS;
    let ink = white().opacity(0.05);
    let mut y = bounds.top() + step / 2.;
    while y < bounds.bottom() {
        let mut x = bounds.left() + step / 2.;
        while x < bounds.right() {
            let dot = Bounds::new(point(x, y), size(px(1.), px(1.)));
            window.paint_quad(fill(dot, ink));
            x += step;
        }
        y += step;
    }
}

/// Draws a line with round corners and an arrow at its end.
fn paint_link(stroke: &Stroke, origin: Point<Pixels>, unit: Pixels, window: &mut Window) {
    let Stroke {
        points,
        change,
        is_faint,
    } = stroke;
    let [.., before, end] = points.as_slice() else {
        return;
    };
    let on = |(x, y): (f32, f32)| origin + point(unit * x, unit * y);
    let towards = |from: (f32, f32), to: (f32, f32), far: f32| {
        let length = (to.0 - from.0).abs() + (to.1 - from.1).abs();
        let share = if length > 0. { far / length } else { 0. };
        (
            from.0 + (to.0 - from.0) * share,
            from.1 + (to.1 - from.1) * share,
        )
    };
    let color: Hsla = match look(*change) {
        Some((color, ..)) => rgb(color).into(),
        None => Hsla::from(rgb(theme::MUTED)).opacity(0.75),
    };
    let color = if *is_faint {
        color.opacity(FAINT)
    } else {
        color
    };
    let width = if *change == Change::Added { 2. } else { 1.5 };
    let mut line = PathBuilder::stroke(unit * width);
    if *change == Change::Removed {
        line = line.dash_array(&[unit * 5., unit * 4.]);
    }
    line.move_to(on(points[0]));
    for corner in points.windows(3) {
        let [from, turn, to] = *corner else { continue };
        let length = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() + (a.1 - b.1).abs();
        let round = CORNER
            .min(length(from, turn) / 2.)
            .min(length(turn, to) / 2.);
        line.line_to(on(towards(turn, from, round)));
        line.curve_to(on(towards(turn, to, round)), on(turn));
    }
    line.line_to(on(towards(*end, *before, ARROW - 1.)));
    if let Ok(line) = line.build() {
        window.paint_path(line, color);
    }
    let back = towards(*end, *before, ARROW);
    let mut arrow = PathBuilder::fill();
    arrow.move_to(on(*end));
    arrow.line_to(on((back.0, back.1 - ARROW / 2.)));
    arrow.line_to(on((back.0, back.1 + ARROW / 2.)));
    arrow.close();
    if let Ok(arrow) = arrow.build() {
        window.paint_path(arrow, color);
    }
}

impl Render for StructureView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let counts = CHANGES.into_iter().filter_map(|change| {
            let (color, sign, word) = look(change)?;
            let count = self.structure.count(change);
            (count > 0).then(|| {
                aside(format!("{word} {count}"))
                    .flex()
                    .flex_row_reverse()
                    .items_center()
                    .gap(rems(0.3))
                    .child(lucide(sign).size(rems(0.75)).text_color(rgb(color)))
            })
        });
        let counts: Vec<Div> = counts.collect();
        let sides = self.structure.has_changes().then(|| {
            let sides = SIDES.map(|(side, name)| {
                let is_shown = side == self.side;
                Button::new(name)
                    .ghost()
                    .small()
                    .label(name)
                    .toggled(is_shown)
                    .map(|button| match is_shown {
                        true => button.bg(rgb(theme::RAISED)).text_color(rgb(theme::INK)),
                        false => button.text_color(rgb(theme::MUTED)),
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.look_at(side, cx)))
            });
            let sides = div()
                .flex()
                .gap(px(2.))
                .p(px(2.))
                .rounded(px(8.))
                .bg(rgb(theme::FIELD))
                .children(sides);
            reveal("sides-place", &self.scroll, sides)
        });
        let view = cx.weak_entity();
        let drawing = div()
            .id("structure")
            .test_support()
            .role(accesskit::Role::Group)
            .aria_label(format!(
                "{} 구조. 화살표로 상자를 고릅니다",
                self.structure.label
            ))
            .track_focus(&self.focus)
            .tab_index(0)
            .rounded_t(px(7.))
            .border_1()
            .border_color(transparent_black())
            .focus_visible(|area| area.border_color(rgb(theme::ACCENT_INK)))
            .on_key_down(move |event, window, cx| {
                let Keystroke { key, modifiers, .. } = &event.keystroke;
                let moved = !modifiers.modified()
                    && view
                        .update(cx, |this, cx| this.press(key, window, cx))
                        .unwrap_or(false);
                if moved {
                    cx.stop_propagation();
                }
            })
            .child(
                div()
                    .id("across")
                    .flex()
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.across)
                    .horizontal_scrollbar(&self.across)
                    .bg(rgb(theme::WINDOW))
                    .child(self.draw(cx)),
            );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                head(&self.structure.label)
                    .children(counts)
                    .child(div().flex_1())
                    .children(sides),
            )
            .child(
                frame()
                    .child(reveal("structure-place", &self.scroll, drawing))
                    .child(self.detail(cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: it would bring in GPUI's `test`, shadowing the built-in one.
    use gpui_kit::AssetSource as _;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{ScrollHandle, TestAppContext};
    use serde_json::json;

    use super::{StructureView, icon};
    use crate::domain::figure::Side;
    use crate::domain::figure::tests::structure;
    use crate::ui::shared::art::Assets;

    #[test]
    fn every_icon_of_the_catalog_has_a_drawing() {
        let catalog = crate::domain::parts::catalog().unwrap();
        let schema = catalog.component("Structure").unwrap().schema();
        let part = &schema["properties"]["layers"]["items"]["properties"]["parts"]["items"];
        let names = part["properties"]["icon"]["enum"].as_array().unwrap();
        assert!(names.len() > 20);
        for name in names {
            let name = name.as_str().unwrap();
            assert!(name == "package" || icon(name) != "package", "{name}");
            let drawing = Assets.load(&format!("icons/{}.svg", icon(name))).unwrap();
            assert!(drawing.is_some(), "{name}");
        }
    }

    #[gpui_kit::test]
    fn a_box_is_chosen_by_click_and_by_arrows_among_those_shown(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let sent = structure(
            &json!([
                {"name": "위", "parts": [{"id": "a", "name": "가"}, {"id": "b", "name": "나", "change": "added"}]},
                {"name": "아래", "parts": [{"id": "c", "name": "다"}]}
            ]),
            &json!([{"from": "a", "to": "c"}, {"from": "b", "to": "c"}]),
        );
        let sent = sent.unwrap();
        let (view, cx) =
            cx.add_window_view(|_, cx| StructureView::new(sent, ScrollHandle::new(), cx));
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click(("part", 1_usize), cx);
        });
        view.read_with(cx, |view, _| {
            assert_eq!(view.chosen, Some(1));
            assert!(view.is_faint(0) && !view.is_faint(2));
        });
        let press = |keys: &str, cx: &mut gpui_kit::VisualTestContext| {
            cx.simulate_keystrokes(keys);
            view.read_with(cx, |view, _| view.chosen)
        };
        assert_eq!(press("up", cx), Some(0));
        assert_eq!(press("up", cx), Some(0), "nothing above");
        assert_eq!(press("right", cx), Some(2));
        assert_eq!(press("enter", cx), None);
        view.update(cx, |view, cx| {
            view.choose(1, cx);
            view.look_at(Side::Before, cx);
            assert_eq!(view.chosen, None, "it was not there before");
        });
        assert_eq!(press("down", cx), Some(0));
        assert_eq!(press("down", cx), Some(0), "the other one is hidden");
    }
}
