//! What a message shows to be read: tables, charts and structures.
//!
//! The catalog decides the form of each part. What it cannot say, such as a
//! link that names no part, is checked here, once, when the message is read.

use std::cmp::Ordering;
use std::collections::HashMap;

use anyhow::{Context as _, Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;

/// More bars than this are a long list, not a picture.
const MAX_BARS: usize = 40;
/// Digits after the point that are shown at most, and those of amounts that
/// all lie close to zero.
const MAX_DECIMALS: usize = 3;
const MOST_DECIMALS: usize = 12;
/// Beyond this a number no longer holds every whole amount.
const MAX_AMOUNT: f64 = 1e15;

#[derive(Clone, Debug, PartialEq)]
pub enum Figure {
    Table(Table),
    Chart(Chart),
    Structure(Structure),
}

impl Figure {
    /// Reads the part `sent` if it is a figure.
    pub fn read(sent: &Value) -> Option<Result<Self>> {
        let read = match sent["component"].as_str()? {
            "Table" => Table::read(sent).map(Self::Table),
            "Chart" => Chart::read(sent).map(Self::Chart),
            "Structure" => Structure::read(sent).map(Self::Structure),
            _ => return None,
        };
        let id = sent["id"].as_str().unwrap_or_default();
        Some(read.with_context(|| format!("‘{id}’ 항목을 그릴 수 없습니다")))
    }

    /// Every text in it except its label, for finding the message.
    pub fn texts(&self) -> Vec<&str> {
        match self {
            Self::Table(table) => {
                let headers = table.columns.iter().map(|column| column.label.as_str());
                let cells = table.rows.iter().flatten().filter_map(|cell| match cell {
                    Cell::Text(text) => Some(text.as_str()),
                    Cell::Number(_) | Cell::Empty => None,
                });
                headers.chain(cells).collect()
            }
            Self::Chart(chart) => {
                let names = chart.series.iter().map(|series| series.name.as_str());
                names
                    .chain(chart.labels.iter().map(String::as_str))
                    .chain([chart.unit.as_str()])
                    .collect()
            }
            Self::Structure(structure) => {
                let parts = structure.parts.iter();
                parts
                    .flat_map(|part| [&part.name, &part.note, &part.file])
                    .chain(&structure.layers)
                    .chain(structure.links.iter().map(|link| &link.label))
                    .map(String::as_str)
                    .collect()
            }
        }
    }
}

fn check_amount(amount: f64) -> Result<()> {
    ensure!(
        amount.abs() <= MAX_AMOUNT,
        "{amount:e}은 너무 큽니다. 숫자 대신 글로 보내세요"
    );
    Ok(())
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Table {
    pub label: String,
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Cell>>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Column {
    pub label: String,
    #[serde(default)]
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Text,
    Code,
    Number,
    /// A number with its sign.
    Change,
}

impl Kind {
    pub fn is_number(self) -> bool {
        matches!(self, Self::Number | Self::Change)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum Cell {
    Number(f64),
    Text(String),
    Empty,
}

/// The column that orders a table, and whether the largest comes first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sort {
    pub column: usize,
    pub is_falling: bool,
}

impl Table {
    fn read(sent: &Value) -> Result<Self> {
        let table = Self::deserialize(sent)?;
        let width = table.columns.len();
        for (place, row) in table.rows.iter().enumerate() {
            ensure!(
                row.len() == width,
                "{}번째 줄의 값은 {}개인데 열은 {width}개입니다",
                place + 1,
                row.len()
            );
            for cell in row {
                if let Cell::Number(amount) = cell {
                    check_amount(*amount)?;
                }
            }
        }
        Ok(table)
    }

    /// What a press on the header of `column` makes of `sort`: numbers from
    /// the largest and words from the first, then the other way round, then as
    /// the sender ordered them.
    pub fn next_sort(&self, sort: Option<Sort>, column: usize) -> Option<Sort> {
        let first = self.columns.get(column)?.kind.is_number();
        match sort.filter(|sort| sort.column == column) {
            None => Some(Sort {
                column,
                is_falling: first,
            }),
            Some(sort) if sort.is_falling == first => Some(Sort {
                column,
                is_falling: !first,
            }),
            Some(_) => None,
        }
    }

    /// The places of the rows in the order of `sort`. Empty cells come last
    /// both ways.
    pub fn order(&self, sort: Option<Sort>) -> Vec<usize> {
        let mut places: Vec<usize> = (0..self.rows.len()).collect();
        let Some(Sort { column, is_falling }) = sort else {
            return places;
        };
        let cell = |place: &usize| self.rows[*place].get(column).unwrap_or(&Cell::Empty);
        places.sort_by(|one, other| match (cell(one), cell(other)) {
            (Cell::Empty, Cell::Empty) => Ordering::Equal,
            (Cell::Empty, _) => Ordering::Greater,
            (_, Cell::Empty) => Ordering::Less,
            (one, other) if is_falling => compare(other, one),
            (one, other) => compare(one, other),
        });
        places
    }

    /// The text of each cell of `column`, its numbers with as many digits as
    /// the longest of them has.
    pub fn shown(&self, column: usize) -> Vec<String> {
        let kind = self
            .columns
            .get(column)
            .map_or(Kind::Text, |column| column.kind);
        let cells = || self.rows.iter().filter_map(|row| row.get(column));
        let digits = decimals(cells().filter_map(|cell| match cell {
            Cell::Number(amount) => Some(*amount),
            Cell::Text(_) | Cell::Empty => None,
        }));
        cells()
            .map(|cell| match cell {
                Cell::Text(text) => text.clone(),
                Cell::Number(amount) if kind == Kind::Change && *amount > 0. => {
                    format!("+{}", number(*amount, digits))
                }
                Cell::Number(amount) => number(*amount, digits),
                Cell::Empty => String::new(),
            })
            .collect()
    }
}

fn compare(one: &Cell, other: &Cell) -> Ordering {
    match (one, other) {
        (Cell::Number(one), Cell::Number(other)) => one.total_cmp(other),
        (Cell::Text(one), Cell::Text(other)) => one.to_lowercase().cmp(&other.to_lowercase()),
        (Cell::Number(_), _) => Ordering::Less,
        _ => Ordering::Greater,
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    #[default]
    Bar,
    Line,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Chart {
    pub label: String,
    #[serde(default, rename = "variant")]
    pub shape: Shape,
    pub labels: Vec<String>,
    pub series: Vec<Series>,
    #[serde(default)]
    pub unit: String,
    /// The digits after the point that its values need.
    #[serde(skip)]
    digits: usize,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Series {
    pub name: String,
    /// One for each label.
    pub values: Vec<Option<f64>>,
}

impl Chart {
    fn read(sent: &Value) -> Result<Self> {
        let mut chart = Self::deserialize(sent)?;
        let count = chart.labels.len();
        for series in &chart.series {
            ensure!(
                series.values.len() == count,
                "‘{}’의 값은 {}개인데 이름은 {count}개입니다",
                series.name,
                series.values.len()
            );
        }
        ensure!(chart.values().next().is_some(), "그릴 값이 없습니다");
        if chart.shape == Shape::Bar {
            ensure!(count <= MAX_BARS, "막대는 {MAX_BARS}묶음까지 그립니다");
        }
        chart.values().try_for_each(check_amount)?;
        chart.digits = decimals(chart.values());
        Ok(chart)
    }

    pub fn values(&self) -> impl Iterator<Item = f64> {
        let values = self.series.iter().flat_map(|series| &series.values);
        values.copied().flatten()
    }

    /// `amount` as it is written beside its mark.
    pub fn said(&self, amount: f64) -> String {
        format!("{}{}", number(amount, self.digits), self.unit)
    }

    /// The least and the greatest amount the drawing reaches. Bars begin at
    /// zero, because their length is what is compared. A line leaves zero out
    /// when all of it lies far above.
    pub fn range(&self) -> (f64, f64) {
        let least = self.values().fold(f64::INFINITY, f64::min);
        let greatest = self.values().fold(f64::NEG_INFINITY, f64::max);
        let is_far = self.shape == Shape::Line && least > greatest / 2.;
        let least = if is_far { least } else { least.min(0.) };
        let greatest = greatest.max(0.);
        // Marks this close together would be the same number.
        let closest = greatest.abs().max(least.abs()) * 1e-9;
        if greatest - least > closest {
            (least, greatest)
        } else {
            (least, least + closest.max(1.))
        }
    }

    /// The same values, a row for each label.
    pub fn table(&self) -> Table {
        let column = |label: &str, kind| Column {
            label: label.to_owned(),
            kind,
        };
        let amounts = self.series.iter().map(|series| {
            let label = match self.unit.trim() {
                "" => series.name.clone(),
                unit => format!("{} ({unit})", series.name),
            };
            column(&label, Kind::Number)
        });
        let rows = self.labels.iter().enumerate().map(|(place, label)| {
            let amounts = self.series.iter().map(|series| {
                let amount = series.values.get(place).copied().flatten();
                amount.map_or(Cell::Empty, Cell::Number)
            });
            std::iter::once(Cell::Text(label.clone()))
                .chain(amounts)
                .collect()
        });
        Table {
            label: self.label.clone(),
            columns: std::iter::once(column("", Kind::Text))
                .chain(amounts)
                .collect(),
            rows: rows.collect(),
        }
    }
}

/// Round amounts from `least` to `greatest` and beyond, about four of them.
pub fn ticks(least: f64, greatest: f64) -> Vec<f64> {
    let rough = (greatest - least) / 3.;
    let size = 10_f64.powf(rough.log10().floor());
    let steps = [1., 2., 5., 10.].into_iter().map(|step| step * size);
    let step = steps.into_iter().find(|step| *step >= rough * 0.999);
    let Some(step) = step.filter(|step| step.is_normal()) else {
        return vec![least, greatest];
    };
    let (first, last) = ((least / step).floor(), (greatest / step).ceil());
    let count = (last - first).clamp(1., 10.) as usize;
    (0..=count)
        .map(|place| (first + place as f64) * step)
        .collect()
}

/// The digits after the point that `amounts` need.
pub fn decimals(amounts: impl Iterator<Item = f64>) -> usize {
    let amounts: Vec<f64> = amounts.collect();
    let greatest = amounts.iter().fold(0_f64, |most, it| most.max(it.abs()));
    let zeros = (-greatest.log10().floor() - 1.).clamp(0., MOST_DECIMALS as f64);
    let most = (MAX_DECIMALS + zeros as usize).min(MOST_DECIMALS);
    let digits = amounts.iter().map(|amount| {
        let written = format!("{amount:.most$}");
        let written = written.trim_end_matches('0');
        written.split_once('.').map_or(0, |(_, rest)| rest.len())
    });
    digits.max().unwrap_or(0)
}

/// `amount` with `digits` after the point and its thousands apart.
pub fn number(amount: f64, digits: usize) -> String {
    let written = format!("{:.digits$}", amount.abs());
    let (whole, rest) = match written.split_once('.') {
        Some((whole, rest)) => (whole, format!(".{rest}")),
        None => (written.as_str(), String::new()),
    };
    let mut grouped = String::new();
    for (place, digit) in whole.chars().enumerate() {
        if place > 0 && (whole.len() - place).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    let is_zero = written.chars().all(|digit| "0.".contains(digit));
    let sign = if amount < 0. && !is_zero { "−" } else { "" };
    format!("{sign}{grouped}{rest}")
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Change {
    #[default]
    #[serde(skip)]
    Same,
    Added,
    Changed,
    Removed,
}

/// Which side of a change is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Side {
    Before,
    #[default]
    Both,
    After,
}

impl Side {
    pub fn shows(self, change: Change) -> bool {
        !matches!(
            (self, change),
            (Self::Before, Change::Added) | (Self::After, Change::Removed)
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Structure {
    pub label: String,
    /// The name of each layer, from the one that uses to the one that is used.
    pub layers: Vec<String>,
    /// In the order of the layers.
    pub parts: Vec<Part>,
    pub links: Vec<Link>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub layer: usize,
    pub name: String,
    pub icon: String,
    pub change: Change,
    pub note: String,
    pub file: String,
}

/// The places of the two parts, and what is on the line between them.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub from: usize,
    pub to: usize,
    pub label: String,
    pub change: Change,
}

#[derive(Deserialize)]
struct SentStructure {
    label: String,
    layers: Vec<SentLayer>,
    #[serde(default)]
    links: Vec<SentLink>,
}

#[derive(Deserialize)]
struct SentLayer {
    name: String,
    parts: Vec<SentPart>,
}

#[derive(Deserialize)]
struct SentPart {
    id: String,
    name: String,
    #[serde(default)]
    icon: String,
    #[serde(default)]
    change: Change,
    #[serde(default)]
    note: String,
    #[serde(default)]
    file: String,
}

#[derive(Deserialize)]
struct SentLink {
    from: String,
    to: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    change: Change,
}

impl Structure {
    fn read(sent: &Value) -> Result<Self> {
        let sent = SentStructure::deserialize(sent)?;
        let mut places = HashMap::new();
        let (mut layers, mut parts) = (Vec::new(), Vec::new());
        for (layer, SentLayer { name, parts: held }) in sent.layers.into_iter().enumerate() {
            layers.push(name);
            for part in held {
                let again = places.insert(part.id.clone(), parts.len());
                ensure!(again.is_none(), "‘{}’가 두 번 나옵니다", part.id);
                parts.push(Part {
                    layer,
                    name: part.name,
                    icon: part.icon,
                    change: part.change,
                    note: part.note,
                    file: part.file,
                });
            }
        }
        let place = |id: &str| {
            let place = places.get(id).copied();
            place.with_context(|| format!("선이 가리키는 ‘{id}’가 없습니다"))
        };
        let mut links = Vec::new();
        for link in sent.links {
            let (from, to) = (place(&link.from)?, place(&link.to)?);
            ensure!(from != to, "‘{}’를 자기 자신과 이었습니다", link.from);
            // A line cannot be there without the parts at its ends.
            let change = match (parts[from].change, parts[to].change) {
                (Change::Added, Change::Removed) | (Change::Removed, Change::Added) => bail!(
                    "‘{}’와 ‘{}’는 하나가 생길 때 하나가 없어져 이을 수 없습니다",
                    link.from,
                    link.to
                ),
                (Change::Added, _) | (_, Change::Added) => Change::Added,
                (Change::Removed, _) | (_, Change::Removed) => Change::Removed,
                _ => link.change,
            };
            links.push(Link {
                from,
                to,
                label: link.label,
                change,
            });
        }
        Ok(Self {
            label: sent.label,
            layers,
            parts,
            links,
        })
    }

    /// How many parts and links `change`.
    pub fn count(&self, change: Change) -> usize {
        let parts = self.parts.iter().map(|part| part.change);
        let links = self.links.iter().map(|link| link.change);
        parts.chain(links).filter(|held| *held == change).count()
    }

    pub fn has_changes(&self) -> bool {
        self.count(Change::Same) < self.parts.len() + self.links.len()
    }

    /// Whether a line on `side` joins the parts at `one` and `other`, or they
    /// are the same.
    pub fn is_near(&self, one: usize, other: usize, side: Side) -> bool {
        let joins = |link: &Link| {
            side.shows(link.change) && [(one, other), (other, one)].contains(&(link.from, link.to))
        };
        one == other || self.links.iter().any(joins)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::json;

    fn read(sent: &Value) -> Result<Figure> {
        Figure::read(sent).expect("a figure")
    }

    fn table(columns: &Value, rows: &Value) -> Table {
        match read(&json!({"id": "t", "component": "Table", "label": "표",
            "columns": columns, "rows": rows}))
        .unwrap()
        {
            Figure::Table(table) => table,
            other => panic!("{other:?}"),
        }
    }

    fn chart(variant: &str, values: &Value) -> Result<Chart> {
        let labels: Vec<String> = (0..values.as_array().unwrap().len())
            .map(|place| place.to_string())
            .collect();
        match read(
            &json!({"id": "c", "component": "Chart", "label": "그래프", "variant": variant,
            "labels": labels, "unit": "초", "series": [{"name": "가", "values": values}]}),
        )? {
            Figure::Chart(chart) => Ok(chart),
            other => panic!("{other:?}"),
        }
    }

    pub fn structure(layers: &Value, links: &Value) -> Result<Structure> {
        match read(
            &json!({"id": "s", "component": "Structure", "label": "구조",
            "layers": layers, "links": links}),
        )? {
            Figure::Structure(structure) => Ok(structure),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn other_parts_are_not_figures() {
        assert!(Figure::read(&json!({"id": "a", "component": "Text"})).is_none());
    }

    #[test]
    fn a_header_sorts_both_ways_and_then_lets_go() {
        let table = table(
            &json!([{"label": "이름"}, {"label": "수", "kind": "number"}]),
            &json!([["b", 2], ["A", null], ["c", 10], ["a", -1]]),
        );
        let first = table.next_sort(None, 1);
        assert_eq!(table.order(first), [2, 0, 3, 1], "the largest first");
        let second = table.next_sort(first, 1);
        assert_eq!(table.order(second), [3, 0, 2, 1], "empty stays last");
        assert_eq!(table.next_sort(second, 1), None);
        assert_eq!(table.order(None), [0, 1, 2, 3]);
        let words = table.next_sort(second, 0);
        assert_eq!(table.order(words), [1, 3, 0, 2], "whatever the case");
    }

    #[test]
    fn numbers_of_a_column_line_up() {
        let table = table(
            &json!([{"label": "수", "kind": "number"}, {"label": "차이", "kind": "change"}]),
            &json!([[1234567.5, 3], [0.25, -12], [null, 0]]),
        );
        assert_eq!(table.shown(0), ["1,234,567.50", "0.25", ""]);
        assert_eq!(table.shown(1), ["+3", "−12", "0"]);
        assert_eq!(number(-0.001, 2), "0.00", "no sign without an amount");
        assert_eq!(decimals([1. / 3.].into_iter()), MAX_DECIMALS);
        assert_eq!(decimals([0.0004, 0.].into_iter()), 4, "not all zero");
        assert_eq!(decimals([0.].into_iter()), 0);
    }

    #[test]
    fn a_row_or_a_series_of_another_length_is_refused() {
        let sent = json!({"id": "t", "component": "Table", "label": "표",
            "columns": [{"label": "하나"}], "rows": [["a"], ["a", "b"]]});
        let error = format!("{:#}", read(&sent).unwrap_err());
        assert!(
            error.contains("‘t’") && error.contains("2번째 줄"),
            "{error}"
        );

        let sent = json!({"id": "c", "component": "Chart", "label": "그래프",
            "labels": ["a", "b"], "series": [{"name": "가", "values": [1]}]});
        let error = format!("{:#}", read(&sent).unwrap_err());
        assert!(error.contains("‘가’의 값은 1개"), "{error}");
        assert!(
            chart("bar", &json!([null, null])).is_err(),
            "nothing to draw"
        );
        assert!(chart("bar", &json!(vec![1; MAX_BARS + 1])).is_err());
        assert!(chart("line", &json!(vec![1; MAX_BARS + 1])).is_ok());
    }

    #[test]
    fn bars_begin_at_zero_and_a_high_line_does_not() {
        let range = |variant, values: Value| chart(variant, &values).unwrap().range();
        assert_eq!(range("bar", json!([90, 100])), (0., 100.));
        assert_eq!(range("line", json!([90, 100])), (90., 100.));
        assert_eq!(range("line", json!([10, 100])), (0., 100.));
        assert_eq!(range("bar", json!([-5, -2])), (-5., 0.));
        assert_eq!(range("bar", json!([0, 0])), (0., 1.));
        assert_eq!(range("line", json!([7, 7])), (7., 8.));
    }

    #[test]
    fn every_height_can_be_drawn() {
        for values in [
            json!([1e15, 1e15]),
            json!([1e15, 999_999_999_999_999.9]),
            json!([-1e15, 1e15]),
            json!([0.1, 0.1 + 1e-16]),
            json!([0, 1e-320]),
        ] {
            let (least, greatest) = chart("line", &values).unwrap().range();
            let ticks = ticks(least, greatest);
            assert!(ticks.is_sorted_by(|one, other| one < other), "{ticks:?}");
            assert!(ticks[ticks.len() - 1] - ticks[0] < 1e16, "{ticks:?}");
        }
        assert!(chart("line", &json!([0, 1e16])).is_err());
        let sent = json!({"id": "t", "component": "Table", "label": "표",
            "columns": [{"label": "수", "kind": "number"}], "rows": [[-1e300]]});
        assert!(read(&sent).is_err());
    }

    #[test]
    fn ticks_are_round_and_cover_the_amounts() {
        assert_eq!(ticks(0., 118.), [0., 50., 100., 150.]);
        assert_eq!(ticks(90., 100.), [90., 95., 100.]);
        assert_eq!(ticks(-3., 5.), [-5., 0., 5.]);
        for (least, greatest) in [(0., 0.003), (0., 1e300), (-1e-300, 0.), (3., 4.)] {
            let ticks = ticks(least, greatest);
            assert!((2..=11).contains(&ticks.len()), "{ticks:?}");
            assert!(ticks.iter().all(|tick| tick.is_finite()), "{ticks:?}");
        }
    }

    #[test]
    fn a_chart_can_be_read_as_a_table() {
        let table = chart("line", &json!([1.5, null])).unwrap().table();
        assert_eq!(table.columns[1].label, "가 (초)");
        assert_eq!(table.rows[1], [Cell::Text("1".into()), Cell::Empty]);
        assert_eq!(table.shown(1), ["1.5", ""]);
    }

    fn layers() -> Value {
        json!([
            {"name": "위", "parts": [{"id": "a", "name": "가"}, {"id": "b", "name": "나", "change": "removed"}]},
            {"name": "아래", "parts": [{"id": "c", "name": "다", "change": "added"}, {"id": "d", "name": "라"}]}
        ])
    }

    #[test]
    fn a_line_comes_and_goes_with_the_parts_at_its_ends() {
        let links = json!([{"from": "a", "to": "c"}, {"from": "b", "to": "d"},
            {"from": "d", "to": "a", "change": "changed"}]);
        let drawn = structure(&layers(), &links).unwrap();
        let changes: Vec<Change> = drawn.links.iter().map(|link| link.change).collect();
        assert_eq!(changes, [Change::Added, Change::Removed, Change::Changed]);
        assert_eq!(drawn.count(Change::Added), 2, "a part and its line");
        assert!(drawn.has_changes());
        assert!(drawn.is_near(2, 0, Side::Both));
        assert!(!drawn.is_near(2, 0, Side::Before), "not there yet");
        assert!(!Side::After.shows(Change::Removed));
    }

    #[test]
    fn links_name_two_parts_that_can_be_there_together() {
        for (from, to, why) in [
            ("a", "x", "‘x’가 없습니다"),
            ("a", "a", "자기 자신"),
            ("b", "c", "이을 수 없습니다"),
        ] {
            let error = structure(&layers(), &json!([{"from": from, "to": to}])).unwrap_err();
            assert!(format!("{error:#}").contains(why), "{error:#}");
        }
        let twice = json!([{"name": "위", "parts": [{"id": "a", "name": "가"}, {"id": "a", "name": "나"}]}]);
        assert!(structure(&twice, &json!([])).is_err());
    }
}
