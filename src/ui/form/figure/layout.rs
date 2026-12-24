//! Finds the places of the boxes and lines of a structure.
//!
//! Layers are columns, from left to right. Lines run in the gaps between them,
//! each in a lane of its own, and pass a layer only between its boxes.
//! Everything is in pixels at the usual size of text.

use crate::domain::figure::Structure;
use crate::ui::form::figure::text_width;

pub const BOX_HEIGHT: f32 = 62.;
const BOX_WIDTH: f32 = 146.;
const WIDEST_BOX: f32 = 190.;
const NARROWEST_BOX: f32 = 126.;
/// Between two boxes of a layer.
const ROW_GAP: f32 = 26.;
/// Between two layers.
const LAYER_GAP: f32 = 55.;
const WIDEST_GAP: f32 = 110.;
const SIDE: f32 = 14.;
/// Above the boxes, for the name of the layer and the signs on the boxes.
const HEAD: f32 = 50.;
const FOOT: f32 = 18.;
/// The width inside the frame. A structure grows or shrinks a little to fit.
const FULL: f32 = 776.;
/// Between two lines that run side by side.
const LANE: f32 = 9.;
/// Between a lane and the boxes, with room for an arrow.
const MARGIN: f32 = 15.;
/// Between a line that passes a layer and its boxes.
const CLEAR: f32 = 7.;
pub const LABEL_HEIGHT: f32 = 21.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Area {
    fn right(&self) -> f32 {
        self.x + self.width
    }

    fn bottom(&self) -> f32 {
        self.y + self.height
    }

    fn meets(&self, other: &Self) -> bool {
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }
}

/// A line of straight pieces, from the part that uses to the one that is used.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub points: Vec<(f32, f32)>,
    pub label: Option<Area>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub width: f32,
    pub height: f32,
    /// One for each part.
    pub boxes: Vec<Area>,
    /// The left edge and the width of each layer.
    pub columns: Vec<(f32, f32)>,
    /// One for each link.
    pub lines: Vec<Line>,
}

/// A line within one gap: from the layer on its left at `enters` to where it
/// leaves. A returning one goes back to the layer it came from.
struct Hop {
    link: usize,
    gap: usize,
    enters: f32,
    leaves: f32,
    returns: bool,
    lane: f32,
}

impl Hop {
    fn is_straight(&self) -> bool {
        !self.returns && self.enters == self.leaves
    }
}

/// The ends of a link as they are drawn: the left one first.
fn ends(structure: &Structure, link: usize) -> (usize, usize) {
    let link = &structure.links[link];
    let layer = |part: usize| structure.parts[part].layer;
    if layer(link.from) > layer(link.to) {
        (link.to, link.from)
    } else {
        (link.from, link.to)
    }
}

pub fn layout(structure: &Structure) -> Layout {
    let count = structure.layers.len();
    let layer = |part: usize| structure.parts[part].layer;
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); count];
    for (place, part) in structure.parts.iter().enumerate() {
        members[part.layer].push(place);
    }
    let tall = |boxes: usize| boxes as f32 * (BOX_HEIGHT + ROW_GAP) - ROW_GAP;
    let tallest = members.iter().map(|held| tall(held.len()));
    let tallest = tallest.fold(BOX_HEIGHT, f32::max);
    let mut tops = vec![0.; structure.parts.len()];
    for held in &members {
        let first = HEAD + (tallest - tall(held.len())) / 2.;
        for (row, part) in held.iter().enumerate() {
            tops[*part] = first + row as f32 * (BOX_HEIGHT + ROW_GAP);
        }
    }

    let ports = ports(structure, &tops);
    let mut hops = Vec::new();
    let mut passing: Vec<Vec<f32>> = vec![Vec::new(); count];
    for (link, (enters, leaves)) in ports.into_iter().enumerate() {
        let (left, right) = ends(structure, link);
        let mut hop = |gap, enters, leaves, returns| {
            hops.push(Hop {
                link,
                gap,
                enters,
                leaves,
                returns,
                lane: 0.,
            });
        };
        if layer(left) == layer(right) {
            hop(layer(left), enters, leaves, true);
            continue;
        }
        let mut at = enters;
        for passed in layer(left) + 1..layer(right) {
            let rows: Vec<f32> = members[passed].iter().map(|part| tops[*part]).collect();
            let next = way_through(&rows, &passing[passed], at, leaves);
            passing[passed].push(next);
            hop(passed - 1, at, next, false);
            at = next;
        }
        hop(layer(right) - 1, at, leaves, false);
    }

    let mut gaps = vec![0_f32; count];
    for (gap, width) in gaps.iter_mut().enumerate() {
        *width = set_lanes(structure, &mut hops, gap, gap + 1 == count);
    }
    let (mut columns, mut x) = (Vec::new(), SIDE);
    let missing = FULL - 2. * SIDE - count as f32 * BOX_WIDTH - gaps.iter().sum::<f32>();
    let wider = missing / count as f32;
    let wider = wider.clamp(NARROWEST_BOX - BOX_WIDTH, WIDEST_BOX - BOX_WIDTH);
    let missing = missing - wider * count as f32;
    let between = count.saturating_sub(1).max(1) as f32;
    let apart = (missing.max(0.) / between).min(WIDEST_GAP - LAYER_GAP);
    for (place, gap) in gaps.iter_mut().enumerate() {
        columns.push((x, BOX_WIDTH + wider));
        if place + 1 < count {
            // The lanes stay in the middle of what was added.
            for hop in hops.iter_mut().filter(|hop| hop.gap == place) {
                hop.lane += apart / 2.;
            }
            *gap += apart;
        }
        x += BOX_WIDTH + wider + *gap;
    }

    let boxes = structure.parts.iter().zip(&tops).map(|(part, top)| Area {
        x: columns[part.layer].0,
        y: *top,
        width: columns[part.layer].1,
        height: BOX_HEIGHT,
    });
    let mut layout = Layout {
        width: x + SIDE,
        height: HEAD + tallest + FOOT,
        boxes: boxes.collect(),
        columns,
        lines: vec![Line::default(); structure.links.len()],
    };
    layout.draw(structure, &hops);
    layout
}

impl Layout {
    fn draw(&mut self, structure: &Structure, hops: &[Hop]) {
        let end_of = |columns: &[(f32, f32)], layer: usize| columns[layer].0 + columns[layer].1;
        for hop in hops {
            let line = &mut self.lines[hop.link].points;
            let start = end_of(&self.columns, hop.gap);
            let end = if hop.returns {
                start
            } else {
                self.columns[hop.gap + 1].0
            };
            line.push((start, hop.enters));
            if !hop.is_straight() {
                let lane = start + hop.lane;
                line.extend([(lane, hop.enters), (lane, hop.leaves)]);
            }
            line.push((end, hop.leaves));
        }
        for (link, line) in structure.links.iter().zip(&mut self.lines) {
            let points = &mut line.points;
            points.dedup();
            if structure.parts[link.from].layer > structure.parts[link.to].layer {
                points.reverse();
            }
            let lowest = points.iter().map(|point| point.1).fold(0., f32::max);
            self.height = self.height.max(lowest + FOOT);
        }
        let mut labels: Vec<Area> = Vec::new();
        for (place, link) in structure.links.iter().enumerate() {
            if !link.label.is_empty() {
                let label = self.place_label(place, label_width(&link.label), &labels);
                labels.push(label);
                self.lines[place].label = Some(label);
            }
        }
    }

    /// The place on the line `link` where its label covers least: no box and
    /// no other label where that can be, and few arrows and other lines.
    fn place_label(&self, link: usize, width: f32, labels: &[Area]) -> Area {
        // Beside the middle of the line rather than over the edge of a box.
        let around = |(x, y): (f32, f32)| {
            let ends = self.columns.iter().map(|(left, width)| left + width);
            let start = ends.filter(|end| *end <= x).fold(0., f32::max);
            let starts = self.columns.iter().map(|(left, _)| *left);
            let end = starts.filter(|left| *left >= x).fold(self.width, f32::min);
            let last = (end - width - 2.).max(start + 2.);
            Area {
                x: (x - width / 2.).clamp(start + 2., last),
                y: y - LABEL_HEIGHT / 2.,
                width,
                height: LABEL_HEIGHT,
            }
        };
        let places = pieces(&self.lines[link]).flat_map(|(from, to)| {
            // A label lies better on an upright piece, with the line above and below.
            let shares: &[f32] = if from.0 == to.0 {
                &[0.5, 0.4, 0.6, 0.3, 0.7, 0.2, 0.8]
            } else {
                &[0.5]
            };
            let middle = |share: &f32| {
                let at = (
                    from.0 + (to.0 - from.0) * share,
                    from.1 + (to.1 - from.1) * share,
                );
                (
                    around(at),
                    (share - 0.5).abs() + if from.0 == to.0 { 0. } else { 1. },
                )
            };
            shares.iter().map(middle).collect::<Vec<_>>()
        });
        let others = || {
            let lines = self.lines.iter().enumerate();
            let lines = lines.filter(move |(place, _)| *place != link);
            lines.flat_map(|(_, line)| pieces(line)).map(around_piece)
        };
        let cost = |(place, detour): &(Area, f32)| {
            let solid = labels.iter().chain(&self.boxes);
            let hidden = solid.filter(|other| other.meets(place)).count();
            let crossed = others().filter(|other| other.meets(place)).count();
            let arrows = self.lines.iter().filter_map(arrow);
            let blunted = arrows.filter(|arrow| arrow.meets(place)).count();
            (hidden * 100 + blunted * 10 + crossed * 2) as f32 + detour
        };
        let best = places.min_by(|one, other| cost(one).total_cmp(&cost(other)));
        best.map_or(around((0., 0.)), |(place, _)| place)
    }
}

type Piece = ((f32, f32), (f32, f32));

fn pieces(line: &Line) -> impl Iterator<Item = Piece> {
    let points = &line.points;
    points.iter().copied().zip(points.iter().skip(1).copied())
}

/// What the arrow at the end of `line` covers.
fn arrow(line: &Line) -> Option<Area> {
    let (x, y) = line.points.last()?;
    Some(Area {
        x: x - MARGIN / 2.,
        y: y - 2.,
        width: MARGIN,
        height: 4.,
    })
}

fn around_piece((from, to): Piece) -> Area {
    Area {
        x: from.0.min(to.0),
        y: from.1.min(to.1),
        width: (from.0 - to.0).abs(),
        height: (from.1 - to.1).abs(),
    }
}

/// The room a label takes, a little more than its text needs.
pub fn label_width(label: &str) -> f32 {
    (text_width(label, 7.4, 12.) + 14.).min(WIDEST_GAP)
}

/// Where each link leaves its left box and where it arrives at the other.
fn ports(structure: &Structure, tops: &[f32]) -> Vec<(f32, f32)> {
    let middle = |part: usize| tops[part] + BOX_HEIGHT / 2.;
    let layer = |part: usize| structure.parts[part].layer;
    // The links at each side of each box, in the order of their other ends.
    let mut left = vec![Vec::new(); tops.len()];
    let mut right = left.clone();
    for link in 0..structure.links.len() {
        let (from, to) = ends(structure, link);
        right[from].push((link, to));
        if layer(from) == layer(to) {
            right[to].push((link, from));
        } else {
            left[to].push((link, from));
        }
    }
    let port = |sides: &mut [Vec<(usize, usize)>], part: usize, link: usize| {
        let side = &mut sides[part];
        side.sort_by(|one, other| {
            let one = (middle(one.1), one.0);
            let other = (middle(other.1), other.0);
            one.0.total_cmp(&other.0).then(one.1.cmp(&other.1))
        });
        let place = side.iter().position(|held| held.0 == link).unwrap_or(0) as f32;
        let step = ((BOX_HEIGHT - 20.) / side.len() as f32).min(ROW_GAP);
        middle(part) + (place - (side.len() as f32 - 1.) / 2.) * step
    };
    let links = 0..structure.links.len();
    links
        .map(|link| {
            let (from, to) = ends(structure, link);
            let enters = port(&mut right, from, link);
            if layer(from) == layer(to) {
                return (enters, port(&mut right, to, link));
            }
            let leaves = port(&mut left, to, link);
            // A line that is alone at one end can be straight.
            let reach = BOX_HEIGHT / 2. - 10.;
            if left[to].len() == 1 && (enters - middle(to)).abs() <= reach {
                (enters, enters)
            } else if right[from].len() == 1 && (leaves - middle(from)).abs() <= reach {
                (leaves, leaves)
            } else {
                (enters, leaves)
            }
        })
        .collect()
}

/// The height at which a line from `at` to `target` passes a layer whose boxes
/// begin at `rows`, away from the lines that pass it already.
fn way_through(rows: &[f32], taken: &[f32], at: f32, target: f32) -> f32 {
    let is_free = |y: f32| {
        let is_clear = |top: &f32| y <= top - CLEAR || y >= top + BOX_HEIGHT + CLEAR;
        y >= HEAD - CLEAR
            && rows.iter().all(is_clear)
            && taken.iter().all(|other| (y - other).abs() >= 5.)
    };
    let last = rows.last().map_or(HEAD, |top| top + BOX_HEIGHT);
    let between = rows.iter().flat_map(|top| {
        let middle = top - ROW_GAP / 2.;
        [middle, middle - 5., middle + 5.]
    });
    // There is always room below.
    let below = (0..=taken.len()).map(|line| last + ROW_GAP / 2. + line as f32 * 6.);
    let ways = [at, target].into_iter().chain(between).chain(below);
    let length = |y: f32| (y - at).abs() + (y - target).abs();
    ways.filter(|y| is_free(*y))
        .min_by(|one, other| length(*one).total_cmp(&length(*other)))
        .unwrap_or(last + ROW_GAP)
}

/// Moves the end of `hop` on its box to where no other line of the gap is, and
/// returns whether there was such a place.
fn step_aside(structure: &Structure, hops: &mut [Hop], hop: usize) -> bool {
    let Hop {
        link, gap, leaves, ..
    } = hops[hop];
    let (_, right) = ends(structure, link);
    if !hops[hop].returns && structure.parts[right].layer != gap + 1 {
        return false;
    }
    let others = hops.iter().enumerate();
    let others = others.filter(|(place, other)| *place != hop && other.gap == gap);
    let taken: Vec<f32> = others
        .flat_map(|(_, other)| [other.enters, other.leaves])
        .collect();
    let is_free = |y: &f32| taken.iter().all(|other| (y - other).abs() >= 3.);
    let place = [5., -5., 8., -8.].map(|by| leaves + by);
    let place = place.into_iter().find(is_free);
    if let Some(place) = place {
        hops[hop].leaves = place;
    }
    place.is_some()
}

/// Gives each bent line in `gap` its lane, and returns how wide the gap is.
fn set_lanes(structure: &Structure, hops: &mut [Hop], gap: usize, is_last: bool) -> f32 {
    let here = || (0..hops.len()).filter(|hop| hops[*hop].gap == gap);
    let label = |hop: usize| match structure.links[hops[hop].link].label.as_str() {
        "" => 0.,
        label => label_width(label) + 8.,
    };
    let widest = here().map(label).fold(0., f32::max);
    let mut waiting: Vec<usize> = here().filter(|hop| !hops[*hop].is_straight()).collect();
    // Lines that go up turn first where they begin high, and those that go
    // down where they begin low, so that they do not cross each other.
    waiting.sort_by(|one, other| {
        let key = |hop: &Hop| {
            let goes_down = hop.leaves > hop.enters;
            let turn = if goes_down { -hop.enters } else { hop.enters };
            (!hop.returns, goes_down, turn)
        };
        let (one, other) = (key(&hops[*one]), key(&hops[*other]));
        (one.0, one.1)
            .cmp(&(other.0, other.1))
            .then(one.2.total_cmp(&other.2))
    });
    // One that leaves at the height where another enters turns after it, or
    // the two would lie on each other.
    let mut lanes = Vec::new();
    while !waiting.is_empty() {
        let is_first = |hop: &usize| {
            let meets = |other: &usize| (hops[*hop].leaves - hops[*other].enters).abs() < 3.;
            !waiting.iter().any(|other| other != hop && meets(other))
        };
        let next = waiting.iter().position(is_first);
        let next = next.or_else(|| {
            // Each waits for another. One that arrives a little lower or
            // higher on its box is free of them.
            waiting
                .iter()
                .position(|hop| step_aside(structure, hops, *hop))
        });
        lanes.push(waiting.remove(next.unwrap_or(0)));
    }
    let least = if !is_last {
        LAYER_GAP
    } else if lanes.is_empty() {
        return 0.;
    } else {
        0.
    };
    let lines = lanes.len().saturating_sub(1) as f32;
    let width = least.max(2. * MARGIN + lines * LANE).max(widest);
    let step = (width - 2. * MARGIN) / (lanes.len() as f32 + 1.);
    let step = if lanes.len() > 1 {
        step.max(LANE)
    } else {
        step
    };
    let first = (width - step * lines) / 2.;
    for (lane, hop) in lanes.into_iter().enumerate() {
        hops[hop].lane = first + lane as f32 * step;
    }
    width
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::domain::figure::tests::structure;

    /// Checks what must hold of every drawing.
    fn check(structure: &Structure) -> Layout {
        let drawn = layout(structure);
        for (line, link) in drawn.lines.iter().zip(&structure.links) {
            let (from, to) = (&drawn.boxes[link.from], &drawn.boxes[link.to]);
            for (end, part) in [(line.points.first(), from), (line.points.last(), to)] {
                let (x, y) = end.copied().unwrap();
                assert!(x == part.x || x == part.right(), "ends at the side");
                assert!(y > part.y && y < part.bottom(), "ends on its box");
            }
            for ((x, y), (to_x, to_y)) in pieces(line) {
                assert!(x == to_x || y == to_y, "{line:?} is not square");
                assert!(x.max(to_x) <= drawn.width && y.max(to_y) <= drawn.height);
                let piece = Area {
                    x: x.min(to_x) + 0.1,
                    y: y.min(to_y),
                    width: (x - to_x).abs() - 0.2,
                    height: (y - to_y).abs(),
                };
                let crossed = drawn.boxes.iter().find(|part| part.meets(&piece));
                assert_eq!(crossed, None, "{line:?}");
            }
        }
        for (place, one) in drawn.lines.iter().enumerate() {
            for other in &drawn.lines[place + 1..] {
                for ((x, y), (to_x, to_y)) in pieces(one) {
                    for ((a, b), (to_a, to_b)) in pieces(other) {
                        let upright = x == to_x && a == to_a && (x - a).abs() < 3.;
                        let shared = y.max(to_y).min(b.max(to_b)) - y.min(to_y).max(b.min(to_b));
                        assert!(!upright || shared <= 0., "{one:?} lies on {other:?}");
                    }
                }
            }
        }
        assert!(shared(&drawn) <= 1., "{:?}", drawn.lines);
        drawn
    }

    /// How far lines lie on each other on their way across.
    fn shared(drawn: &Layout) -> f32 {
        let mut most = 0_f32;
        for (place, one) in drawn.lines.iter().enumerate() {
            for other in &drawn.lines[place + 1..] {
                for ((x, y), (to_x, to_y)) in pieces(one) {
                    for ((a, b), (to_a, to_b)) in pieces(other) {
                        if y == to_y && b == to_b && (y - b).abs() < 1. {
                            most = most
                                .max(x.max(to_x).min(a.max(to_a)) - x.min(to_x).max(a.min(to_a)));
                        }
                    }
                }
            }
        }
        most
    }

    fn sent(counts: &[usize], links: &[(usize, usize)], label: &str) -> Structure {
        let mut next = 0;
        let layers = counts.iter().map(|count| {
            let parts: Vec<Value> = (next..next + count)
                .map(|part| json!({"id": part.to_string(), "name": "상자"}))
                .collect();
            next += count;
            json!({"name": "층", "parts": parts})
        });
        let layers: Vec<Value> = layers.collect();
        let links = links.iter().map(
            |(from, to)| json!({"from": from.to_string(), "to": to.to_string(), "label": label}),
        );
        structure(&json!(layers), &links.collect()).unwrap()
    }

    #[test]
    fn four_layers_fit_the_message() {
        let drawn = check(&sent(&[3, 2, 4, 2], &[(0, 3), (3, 5), (5, 9)], ""));
        assert!(drawn.width <= FULL, "{}", drawn.width);
        assert!(drawn.columns.is_sorted_by(|one, other| one.0 < other.0));
    }

    #[test]
    fn a_line_alone_at_one_end_is_straight() {
        let drawn = check(&sent(&[1, 1], &[(0, 1)], ""));
        assert_eq!(drawn.lines[0].points.len(), 2);
    }

    #[test]
    fn a_line_passes_a_layer_between_its_boxes() {
        let drawn = check(&sent(&[1, 3, 1], &[(0, 4), (0, 4), (0, 2)], ""));
        assert!(drawn.lines[0].points.len() > 2, "around the middle box");
    }

    #[test]
    fn a_line_goes_back_and_stays_in_a_layer() {
        let drawn = check(&sent(&[2, 1], &[(2, 0), (0, 1), (0, 2)], ""));
        let back = &drawn.lines[0].points;
        assert!(back[0].0 > back[back.len() - 1].0, "ends on the left");
        let inside = &drawn.lines[1].points;
        assert_eq!(inside[0].0, inside[inside.len() - 1].0);
        let alone = check(&sent(&[2], &[(0, 1)], ""));
        assert!(
            alone.width > SIDE * 2. + alone.boxes[0].width,
            "room to turn"
        );
    }

    #[test]
    fn lines_that_swap_their_heights_stay_apart() {
        check(&sent(&[2, 2], &[(0, 3), (1, 2)], ""));
    }

    #[test]
    fn labels_lie_beside_each_other_in_the_gaps() {
        let drawn = check(&sent(&[2, 2], &[(0, 2), (0, 3), (1, 2), (1, 3)], "보내기"));
        let labels: Vec<Area> = drawn.lines.iter().filter_map(|line| line.label).collect();
        assert_eq!(labels.len(), 4);
        for (place, label) in labels.iter().enumerate() {
            assert!(!labels[place + 1..].iter().any(|other| other.meets(label)));
            assert!(!drawn.boxes.iter().any(|part| part.meets(label)));
            let mut arrows = drawn.lines.iter().filter_map(arrow);
            assert!(!arrows.any(|arrow| arrow.meets(label)));
        }
    }

    #[test]
    fn no_line_crosses_a_box_whatever_is_linked() {
        // The same numbers in every run.
        let mut state = 7_u64;
        let mut next = |below: usize| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as usize % below
        };
        for round in 0..310 {
            // The last ones are as large as the catalog lets them be.
            let (parts, links) = if round < 300 { (6, 30) } else { (12, 81) };
            let layers = 1 + next(8);
            let counts: Vec<usize> = (0..layers).map(|_| 1 + next(parts)).collect();
            let parts: usize = counts.iter().sum();
            let links = (0..next(links)).map(|_| (next(parts), next(parts)));
            let links: Vec<(usize, usize)> = links.collect::<Vec<_>>();
            let links: Vec<_> = links.into_iter().filter(|(from, to)| from != to).collect();
            check(&sent(&counts, &links, ""));
        }
    }
}
