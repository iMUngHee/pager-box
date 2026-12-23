//! What the inputs of a surface hold: amounts, moments and orders.

use a2ui_runtime::Node;
use jiff::civil::{self, DateTime};
use jiff::{Timestamp, tz::TimeZone};
use serde_json::{Value, json};

use crate::domain::surface::{entries, field_text, kind, selected, text, value};

/// The number in property `name`.
pub fn number(node: &Node, name: &str) -> Option<f64> {
    value(node, name).and_then(Value::as_f64)
}

/// `amount` for the data: a whole one without a fraction.
pub fn number_value(amount: f64) -> Value {
    // Every whole number up to here is exact.
    const EXACT: f64 = 9_007_199_254_740_992.;
    if amount.fract() == 0. && amount.abs() <= EXACT {
        json!(amount as i64)
    } else {
        json!(amount)
    }
}

/// The ends of a Slider and how far apart its places are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Track {
    pub min: f64,
    pub max: f64,
    pub step: f64,
}

impl Track {
    pub fn of(slider: &Node) -> Self {
        let min = number(slider, "min").unwrap_or(0.);
        let max = number(slider, "max").filter(|max| *max > min);
        let max = max.unwrap_or(min + 1.);
        let step = match number(slider, "steps") {
            Some(steps) if steps >= 1. => (max - min) / steps,
            // Without steps every place counts, so whole numbers where they are enough.
            _ if min.fract() == 0. && max.fract() == 0. && max - min >= 10. => 1.,
            _ => (max - min) / 100.,
        };
        Self { min, max, step }
    }

    /// The place nearest to `at`, without the error of a widget that counts
    /// in single precision.
    pub fn place(&self, at: f32) -> f64 {
        let steps = ((f64::from(at) - self.min) / self.step).round();
        let place = (self.min + steps * self.step).clamp(self.min, self.max);
        // Nine digits hide the error of the sum, such as in 0.1 + 0.2.
        (place * 1e9).round() / 1e9
    }
}

/// A time nobody chose yet starts here, not at midnight.
pub const MORNING: civil::Time = civil::time(9, 0, 0, 0);

/// What a DateTimeInput asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asks {
    Date,
    Time,
    Both,
}

impl Asks {
    pub fn of(input: &Node) -> Self {
        let on = |name| value(input, name) == Some(&Value::Bool(true));
        match (on("enableDate"), on("enableTime")) {
            (true, true) => Self::Both,
            (false, true) => Self::Time,
            _ => Self::Date,
        }
    }

    /// Reads ISO 8601. A time zone in `text` is changed to `zone`, the
    /// person's own, and seconds are dropped, as the inputs show none. A time
    /// alone gets a day that only serves to compare it.
    fn read(self, text: &str, zone: &TimeZone) -> Option<DateTime> {
        let text = text.trim();
        let moment = match text.parse::<Timestamp>() {
            Ok(moment) => moment.to_zoned_datetime(zone.clone()).datetime(),
            Err(_) => match text.parse::<DateTime>() {
                Ok(moment) => moment,
                Err(_) => match format!("1970-01-01T{text}").parse::<Timestamp>() {
                    Ok(time) => time.to_zoned_datetime(of_today(zone)).datetime(),
                    Err(_) => on_no_day(text.parse().ok()?),
                },
            },
        };
        let time = civil::time(moment.hour(), moment.minute(), 0, 0);
        Some(match self {
            Self::Date => moment.date().at(0, 0, 0, 0),
            Self::Time => on_no_day(time),
            Self::Both => moment.date().to_datetime(time),
        })
    }

    /// ISO 8601. A day with a time carries the offset of `zone`: the reader
    /// can be a machine in another one.
    pub fn write(self, moment: DateTime, zone: &TimeZone) -> String {
        match self {
            Self::Date => moment.strftime("%Y-%m-%d").to_string(),
            Self::Time => moment.strftime("%H:%M").to_string(),
            Self::Both => match moment.to_zoned_datetime(zone.clone()) {
                Ok(moment) => moment.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string(),
                Err(_) => moment.to_string(),
            },
        }
    }

    /// How `moment` is shown.
    pub fn pattern(self) -> &'static str {
        match self {
            Self::Date => "%Y년 %-m월 %-d일",
            Self::Time => "%H:%M",
            Self::Both => "%Y년 %-m월 %-d일 %H:%M",
        }
    }
}

/// Adds the offset that the catalog asks for to the limits of the
/// DateTimeInputs in `message` that have a time without one. The answers of
/// the app hold no offset for a time alone, so senders write it that way too.
pub fn complete_limits(message: &mut Value) {
    match message {
        Value::Array(items) => items.iter_mut().for_each(complete_limits),
        Value::Object(fields) => {
            if fields.get("component") == Some(&json!("DateTimeInput")) {
                for name in ["min", "max"] {
                    if let Some(Value::String(limit)) = fields.get_mut(name)
                        && let Some(whole) = with_offset(limit, &TimeZone::system())
                    {
                        *limit = whole;
                    }
                }
            }
            fields.values_mut().for_each(complete_limits);
        }
        _ => {}
    }
}

fn with_offset(limit: &str, zone: &TimeZone) -> Option<String> {
    if !limit.contains(':') || limit.parse::<Timestamp>().is_ok() {
        return None;
    }
    // A time can be read out of a whole moment too, so that is tried first.
    if let Ok(moment) = limit.parse::<DateTime>() {
        return Some(Asks::Both.write(moment, zone));
    }
    let time = limit.parse::<civil::Time>().ok()?;
    let is_whole = limit.contains(['+', '-', 'Z', 'z']);
    let whole = on_no_day(time).to_zoned_datetime(of_today(zone)).ok()?;
    (!is_whole).then(|| whole.strftime("%H:%M:%S%:z").to_string())
}

/// `zone` with the offset it has today, for a time that has no day.
fn of_today(zone: &TimeZone) -> TimeZone {
    TimeZone::fixed(zone.to_offset(Timestamp::now()))
}

fn on_no_day(time: civil::Time) -> DateTime {
    civil::date(1970, 1, 1).to_datetime(time)
}

/// The moment in property `name` of a DateTimeInput.
pub fn moment(input: &Node, name: &str) -> Option<DateTime> {
    Asks::of(input).read(text(input, name), &TimeZone::system())
}

pub fn moment_value(input: &Node, moment: Option<DateTime>) -> Value {
    let asks = Asks::of(input);
    let written = moment.map(|moment| asks.write(moment, &TimeZone::system()));
    // The catalog asks for an empty string where nothing is chosen.
    json!(written.unwrap_or_default())
}

/// The time that a DateTimeInput starts with once the person asks for one: one
/// that can be sent.
pub fn first_time(input: &Node) -> Value {
    let morning = civil::date(1970, 1, 1).to_datetime(MORNING);
    let morning = moment(input, "max").map_or(morning, |last| morning.min(last));
    let first = moment(input, "min").map_or(morning, |first| morning.max(first));
    moment_value(input, Some(first))
}

/// The stars a Rating can have.
pub fn stars(rating: &Node) -> usize {
    number(rating, "max").map_or(5, |max| max as usize)
}

/// The values of a Rank's options in the order it holds. An option that the
/// order leaves out comes last.
pub fn order(rank: &Node) -> Vec<String> {
    let options = entries(rank, "options");
    let known = options.iter().map(|option| field_text(option, "value"));
    let known: Vec<&str> = known.collect();
    let held = value(rank, "value").and_then(Value::as_array);
    let held = held.into_iter().flatten().filter_map(Value::as_str);
    let mut order: Vec<String> = Vec::new();
    for value in held
        .filter(|value| known.contains(value))
        .chain(known.iter().copied())
    {
        if !order.iter().any(|before| before == value) {
            order.push(value.to_owned());
        }
    }
    order
}

/// `order` with the entry at `from` moved to the place `to`.
pub fn moved(mut order: Vec<String>, from: usize, to: usize) -> Vec<String> {
    if from < order.len() && to < order.len() {
        let entry = order.remove(from);
        order.insert(to, entry);
    }
    order
}

/// Why what `input` holds cannot be sent: it is outside the sender's limits.
pub fn refusal(input: &Node) -> Option<String> {
    let (low, high) = match kind(input)? {
        "Number" => {
            let held = number(input, "value")?;
            let end = |name| number(input, name);
            (
                end("min").map(|min| (held < min, min.to_string())),
                end("max").map(|max| (held > max, max.to_string())),
            )
        }
        "DateTimeInput" => {
            let held = moment(input, "value")?;
            let pattern = Asks::of(input).pattern();
            // A last day without a time is in it as a whole.
            let is_day =
                Asks::of(input) == Asks::Both && !text(input, "max").contains(['T', 't', ' ']);
            let end = |name| {
                let end = moment(input, name)?;
                let last = civil::time(23, 59, 0, 0);
                Some(if is_day && name == "max" {
                    end.date().to_datetime(last)
                } else {
                    end
                })
            };
            let shown = |end: DateTime| end.strftime(pattern).to_string();
            (
                end("min").map(|min| (held < min, shown(min))),
                end("max").map(|max| (held > max, shown(max))),
            )
        }
        _ => return None,
    };
    let is_outside = |end: &Option<(bool, String)>| end.as_ref().is_some_and(|(is, _)| *is);
    if !is_outside(&low) && !is_outside(&high) {
        return None;
    }
    let low = low.map(|(_, low)| format!("{low}부터"));
    let high = high.map(|(_, high)| format!("{high}까지"));
    let ends: Vec<String> = low.into_iter().chain(high).collect();
    Some(format!("{} 넣을 수 있습니다", ends.join(" ")))
}

/// What `input` has to hold instead, because it cannot show what it holds.
pub fn settled(input: &Node) -> Option<Value> {
    let kind = kind(input)?;
    if kind == "Rank" {
        return Some(json!(order(input))).filter(|order| value(input, "value") != Some(order));
    }
    let held = value(input, "value").filter(|held| !held.is_null())?;
    let shown = match kind {
        "Number" | "Slider" | "Rating" => match held {
            Value::Number(_) => return None,
            Value::String(text) => match text.trim().parse::<f64>() {
                Ok(amount) if amount.is_finite() => number_value(amount),
                _ => Value::Null,
            },
            _ => Value::Null,
        },
        "Switch" | "CheckBox" => json!(held == &json!(true) || held == &json!("true")),
        // Written as the app writes it, or the sender would read another
        // moment than the one that is shown.
        "DateTimeInput" => moment_value(input, moment(input, "value")),
        "ColorPicker" => json!(color(text(input, "value"))),
        "ChoicePicker" => {
            let options = entries(input, "options");
            let is_known = |held: &&str| {
                options
                    .iter()
                    .any(|option| field_text(option, "value") == *held)
            };
            let one = held.as_str().into_iter();
            let chosen: Vec<&str> = one.chain(selected(input)).filter(is_known).collect();
            json!(chosen)
        }
        _ => return None,
    };
    (held != &shown).then_some(shown)
}

/// `text` as `#rrggbb` in small letters, or nothing where it is no such colour.
fn color(text: &str) -> String {
    let digits = text.strip_prefix('#').unwrap_or_default();
    let is_hex = digits.bytes().all(|digit| digit.is_ascii_hexdigit());
    let code = match digits.len() {
        6 if is_hex => text,
        // Without how far it can be seen through, which the app does not show.
        8 if is_hex => &text[..7],
        _ => "",
    };
    code.to_ascii_lowercase()
}

/// What an input for text holds.
pub fn held_text(node: &Node) -> String {
    match value(node, "value") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

/// Whether nobody filled in `input`: neither the sender nor the person.
pub fn is_blank(input: &Node) -> bool {
    match kind(input) {
        Some("Switch" | "CheckBox") => value(input, "value") != Some(&Value::Bool(true)),
        _ => words(input).is_empty(),
    }
}

/// What `input` holds, in the words that its own look shows.
pub fn words(input: &Node) -> String {
    match kind(input) {
        Some("Number") => match (number(input, "value"), text(input, "unit")) {
            (None, _) => String::new(),
            (Some(held), "") => held.to_string(),
            (Some(held), unit) => format!("{held} {unit}"),
        },
        Some("DateTimeInput") => {
            let held = moment(input, "value");
            let pattern = Asks::of(input).pattern();
            held.map(|held| held.strftime(pattern).to_string())
                .unwrap_or_default()
        }
        Some("Switch" | "CheckBox") => {
            let is_on = value(input, "value") == Some(&Value::Bool(true));
            if is_on { "켬" } else { "끔" }.into()
        }
        Some("Rating") => number(input, "value")
            .map(|held| format!("{held} / {}", stars(input)))
            .unwrap_or_default(),
        Some("ChoicePicker") => {
            let chosen = selected(input);
            let options = entries(input, "options").into_iter();
            let options = options.filter(|option| chosen.contains(&field_text(option, "value")));
            let labels = options.map(|option| field_text(option, "label"));
            labels.collect::<Vec<_>>().join(", ")
        }
        Some("Rank") => {
            let options = entries(input, "options");
            let place = |value: &str| options.iter().find(|o| field_text(o, "value") == value);
            let order = order(input);
            let labels = order.iter().filter_map(|value| place(value));
            let labels = labels.map(|option| field_text(option, "label"));
            labels.collect::<Vec<_>>().join(" → ")
        }
        Some("TextField") if text(input, "variant") == "obscured" => {
            "•".repeat(held_text(input).chars().count())
        }
        _ => held_text(input),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::surface::Surface;

    /// One input with its value in the data.
    fn input(part: Value, held: Value) -> Surface {
        let mut part = part;
        part["id"] = json!("root");
        part["label"] = json!("이름");
        part["value"] = json!({"@path": "/v"});
        let block = json!({"version": "1.0", "createSurface": {
            "surfaceId": "s", "catalogId": crate::domain::parts::CATALOG_ID,
            "dataModel": {"v": held}, "components": [part]}});
        Surface::parse(&block.to_string()).unwrap()
    }

    fn root(surface: &Surface) -> &Node {
        surface.node(surface.root().unwrap()).unwrap()
    }

    #[test]
    fn whole_amounts_have_no_fraction() {
        assert_eq!(number_value(3.), json!(3));
        assert_eq!(number_value(-0.25), json!(-0.25));
        assert_eq!(number_value(1e300), json!(1e300));
    }

    #[test]
    fn what_cannot_be_shown_is_not_held() {
        // Reading the message settles what it holds.
        let settled = |part: Value, held| value(root(&input(part, held)), "value").cloned();
        let kind = |kind: &str| json!({ "component": kind });
        assert_eq!(settled(kind("Number"), json!("5")), Some(json!(5)));
        assert_eq!(settled(kind("Number"), json!("다섯")), Some(Value::Null));
        assert_eq!(settled(kind("Number"), json!("inf")), Some(Value::Null));
        assert_eq!(settled(kind("Rating"), json!([1])), Some(Value::Null));
        assert_eq!(settled(kind("Number"), json!(5)), Some(json!(5)));
        assert_eq!(settled(kind("Number"), json!(null)), Some(Value::Null));
        assert_eq!(settled(kind("Switch"), json!("true")), Some(json!(true)));
        assert_eq!(settled(kind("Switch"), json!("no")), Some(json!(false)));
        assert_eq!(settled(kind("Switch"), json!(false)), Some(json!(false)));
        assert_eq!(settled(kind("Switch"), json!([1])), Some(json!(false)));
        let day = json!({"component": "DateTimeInput", "enableDate": true});
        assert_eq!(settled(day.clone(), json!("내일")), Some(json!("")));
        assert_eq!(settled(day.clone(), json!("")), Some(json!("")));
        assert_eq!(settled(day, json!("2026-12-24")), Some(json!("2026-12-24")));
        let zone = TimeZone::system();
        let noon = civil::date(2026, 12, 24).at(12, 0, 0, 0);
        let noon = json!(Asks::Both.write(noon, &zone));
        let both = json!({"component": "DateTimeInput", "enableDate": true, "enableTime": true});
        assert_eq!(
            settled(both.clone(), json!("2026-12-24T12:00")),
            Some(noon.clone())
        );
        assert_eq!(settled(both, noon.clone()), Some(noon));
        let hour = json!({"component": "DateTimeInput", "enableTime": true});
        assert_eq!(settled(hour, json!("15:30:20")), Some(json!("15:30")));
        assert_eq!(settled(kind("ColorPicker"), json!("red")), Some(json!("")));
        assert_eq!(
            settled(kind("ColorPicker"), json!("#f5a52z")),
            Some(json!(""))
        );
        assert_eq!(
            settled(kind("ColorPicker"), json!("#f5a5248z")),
            Some(json!(""))
        );
        assert_eq!(
            settled(kind("ColorPicker"), json!("#f5a52480")),
            Some(json!("#f5a524"))
        );
        assert_eq!(
            settled(kind("ColorPicker"), json!("#F5A524")),
            Some(json!("#f5a524"))
        );
        let pick = json!({"component": "ChoicePicker",
            "options": [{"label": "가", "value": "a"}, {"label": "나", "value": "b"}]});
        assert_eq!(settled(pick.clone(), json!("a")), Some(json!(["a"])));
        assert_eq!(settled(pick.clone(), json!(["x", "b"])), Some(json!(["b"])));
        assert_eq!(settled(pick, json!(["b"])), Some(json!(["b"])));
        assert_eq!(settled(kind("TextField"), json!(5)), Some(json!("5")));
    }

    #[test]
    fn a_last_day_without_a_time_counts_to_its_end() {
        let refused = |max: &str, held: &str| {
            let part = json!({"component": "DateTimeInput", "enableDate": true,
                "enableTime": true, "max": max});
            refusal(root(&input(part, json!(held))))
        };
        assert_eq!(refused("2026-12-31", "2026-12-31T23:59"), None);
        assert!(refused("2026-12-31", "2027-01-01T00:00").is_some());
        let ten = civil::date(2026, 12, 31).at(10, 0, 0, 0);
        let ten = Asks::Both.write(ten, &TimeZone::system());
        assert_eq!(
            refused(&ten, "2026-12-31T10:01").as_deref(),
            Some("2026년 12월 31일 10:00까지 넣을 수 있습니다")
        );
    }

    #[test]
    fn what_is_held_is_told_as_the_input_shows_it() {
        let said = |part, held| words(root(&input(part, held)));
        let day = json!({"component": "DateTimeInput", "enableDate": true});
        assert_eq!(said(day.clone(), json!("2026-12-24")), "2026년 12월 24일");
        assert_eq!(said(day, json!("")), "");
        let amount = json!({"component": "Number", "unit": "건"});
        assert_eq!(said(amount.clone(), json!(5)), "5 건");
        assert_eq!(said(amount, json!(null)), "");
        assert_eq!(said(json!({"component": "Number"}), json!(1.5)), "1.5");
        let menu = json!({"component": "ChoicePicker", "variant": "multipleSelection",
            "options": [{"label": "서울", "value": "a"}, {"label": "도쿄", "value": "b"},
                {"label": "오리건", "value": "c"}]});
        assert_eq!(said(menu, json!(["c", "a"])), "서울, 오리건");
        let line = json!({"component": "TextField"});
        assert_eq!(said(line, json!("그대로")), "그대로");
        let secret = json!({"component": "TextField", "variant": "obscured"});
        assert_eq!(said(secret, json!("abc")), "•••");
        let color = json!({"component": "ColorPicker"});
        assert_eq!(said(color, json!("#f5a524")), "#f5a524");
        assert_eq!(said(json!({"component": "Switch"}), json!(true)), "켬");
        assert_eq!(said(json!({"component": "CheckBox"}), json!(null)), "끔");
        assert_eq!(said(json!({"component": "Rating"}), json!(4)), "4 / 5");
        assert_eq!(said(json!({"component": "Rating"}), json!(null)), "");
        let rank = json!({"component": "Rank", "options": [
            {"label": "느림", "value": "a"}, {"label": "끊김", "value": "b"}]});
        assert_eq!(said(rank, json!(["b", "a"])), "끊김 → 느림");
    }

    #[test]
    fn a_limit_can_leave_out_the_offset() {
        let refused = |part: Value, held: &str| refusal(root(&input(part, json!(held))));
        let hour = json!({"component": "DateTimeInput", "enableTime": true, "min": "10:00",
            "max": "18:00:00"});
        assert_eq!(refused(hour.clone(), "10:00"), None);
        let first = |part: &Value| first_time(root(&input(part.clone(), json!(""))));
        assert_eq!(first(&hour), "10:00");
        let early = json!({"component": "DateTimeInput", "enableTime": true, "max": "08:30"});
        assert_eq!(first(&early), "08:30");
        let any = json!({"component": "DateTimeInput", "enableTime": true});
        assert_eq!(first(&any), "09:00");
        assert_eq!(
            refused(hour, "09:59").as_deref(),
            Some("10:00부터 18:00까지 넣을 수 있습니다")
        );
        let day = json!({"component": "DateTimeInput", "enableDate": true, "enableTime": true,
            "min": "2026-12-24T10:00"});
        assert_eq!(refused(day.clone(), "2026-12-24T10:00"), None);
        assert!(refused(day, "2026-12-24T09:59").is_some());

        let zone = TimeZone::fixed(jiff::tz::offset(9));
        let whole = |limit| with_offset(limit, &zone);
        assert_eq!(
            whole("2026-12-24T10:00").as_deref(),
            Some("2026-12-24T10:00:00+09:00")
        );
        for kept in ["2026-12-24", "2026-12-24T10:00:00Z", "10:00:00+09:00", "곧"] {
            assert_eq!(whole(kept), None, "{kept}");
        }
    }

    #[test]
    fn a_track_divides_its_length() {
        let track = |part| Track::of(root(&input(part, json!(null))));
        let of = |min, max, step| Track { min, max, step };
        let slider = |more: Value| {
            let mut part = json!({"component": "Slider"});
            part.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            part
        };
        assert_eq!(track(slider(json!({"max": 100}))), of(0., 100., 1.));
        assert_eq!(track(slider(json!({"max": 10}))), of(0., 10., 1.));
        assert_eq!(track(slider(json!({"max": 9}))), of(0., 9., 0.09));
        assert_eq!(
            track(slider(json!({"min": 5, "max": 12}))),
            of(5., 12., 0.07)
        );
        assert_eq!(track(slider(json!({"max": 20.5}))).step, 0.205);
        assert_eq!(track(slider(json!({"min": 0.5, "max": 20}))).step, 0.195);
        assert_eq!(
            track(slider(json!({"min": 10, "max": 20, "steps": 4}))),
            of(10., 20., 2.5)
        );
        assert_eq!(track(slider(json!({"min": 5, "max": 5}))).max, 6.);
    }

    #[test]
    fn a_place_on_a_track_is_exact() {
        let track = Track {
            min: 0.,
            max: 1.,
            step: 0.1,
        };
        assert_eq!(track.place(0.3), 0.3);
        assert_eq!(track.place(0.34), 0.3);
        assert_eq!(track.place(7.), 1.);
        let track = Track {
            min: -5.,
            max: 5.,
            step: 2.5,
        };
        assert_eq!(track.place(-2.4), -2.5);
    }

    #[test]
    fn moments_are_read_and_written_for_the_zone_of_the_person() {
        let zone = TimeZone::fixed(jiff::tz::offset(9));
        let day = civil::date(2026, 12, 24);
        let both = |text| Asks::Both.read(text, &zone);
        assert_eq!(both("2026-12-24T06:30:00Z"), Some(day.at(15, 30, 0, 0)));
        assert_eq!(both("2026-12-24T15:30"), Some(day.at(15, 30, 0, 0)));
        assert_eq!(both("2026-12-24T15:30:59"), both("2026-12-24T15:30"));
        assert_eq!(both(""), None);
        assert_eq!(both("내일"), None);
        let date = |text| Asks::Date.read(text, &zone);
        assert_eq!(date("2026-12-24"), Some(day.at(0, 0, 0, 0)));
        assert_eq!(date("2026-12-23T20:00:00Z"), Some(day.at(0, 0, 0, 0)));
        let time = |text| Asks::Time.read(text, &zone);
        for text in ["06:30:00Z", "15:30:00+09:00", "02:30:00-04:00", "15:30"] {
            assert_eq!(time(text), time("2026-12-24T15:30"), "{text}");
        }

        let at = day.at(15, 30, 0, 0);
        assert_eq!(Asks::Both.write(at, &zone), "2026-12-24T15:30:00+09:00");
        assert_eq!(Asks::Date.write(at, &zone), "2026-12-24");
        assert_eq!(Asks::Time.write(at, &zone), "15:30");
    }

    #[test]
    fn a_date_input_asks_for_what_it_enables() {
        let asks = |date: bool, time: bool| {
            let part = json!({"component": "DateTimeInput", "enableDate": date,
                "enableTime": time});
            Asks::of(root(&input(part, json!(""))))
        };
        assert_eq!(asks(true, true), Asks::Both);
        assert_eq!(asks(false, true), Asks::Time);
        assert_eq!(asks(true, false), Asks::Date);
        assert_eq!(asks(false, false), Asks::Date);
    }

    #[test]
    fn an_order_names_every_option_once() {
        let rank = |held| {
            let option = |value: &str| json!({"label": value, "value": value});
            let part = json!({"component": "Rank",
                "options": [option("a"), option("b"), option("c")]});
            order(root(&input(part, held)))
        };
        assert_eq!(rank(json!(null)), ["a", "b", "c"]);
        assert_eq!(rank(json!(["c", "x", "c"])), ["c", "a", "b"]);
    }

    #[test]
    fn an_entry_moves_to_a_place() {
        let order = |text: &str| text.chars().map(String::from).collect::<Vec<_>>();
        assert_eq!(moved(order("abcd"), 0, 2), order("bcad"));
        assert_eq!(moved(order("abcd"), 3, 0), order("dabc"));
        assert_eq!(moved(order("ab"), 1, 2), order("ab"));
        assert_eq!(moved(order("ab"), 2, 0), order("ab"));
    }

    #[test]
    fn an_amount_outside_the_limits_is_refused() {
        let amount = |limits: Value, held| {
            let mut part = json!({"component": "Number"});
            part.as_object_mut()
                .unwrap()
                .extend(limits.as_object().unwrap().clone());
            refusal(root(&input(part, held)))
        };
        let both = json!({"min": 1, "max": 9.5});
        let said = Some("1부터 9.5까지 넣을 수 있습니다".to_owned());
        assert_eq!(amount(both.clone(), json!(0)), said);
        assert_eq!(amount(both.clone(), json!(9.6)), said);
        for held in [json!(1), json!(9.5), json!(null)] {
            assert_eq!(amount(both.clone(), held), None);
        }
        assert_eq!(
            amount(json!({"min": 1}), json!(0)).as_deref(),
            Some("1부터 넣을 수 있습니다")
        );
        assert_eq!(
            amount(json!({"max": 1}), json!(2)).as_deref(),
            Some("1까지 넣을 수 있습니다")
        );
        assert_eq!(amount(json!({}), json!(2)), None);
    }

    #[test]
    fn a_moment_outside_the_limits_is_refused() {
        let day = |held: &str| {
            let part = json!({"component": "DateTimeInput", "enableDate": true,
                "min": "2026-12-24", "max": "2026-12-31"});
            refusal(root(&input(part, json!(held))))
        };
        assert_eq!(day("2026-12-24"), None);
        assert_eq!(day("2026-12-31"), None);
        assert_eq!(day(""), None);
        let said = "2026년 12월 24일부터 2026년 12월 31일까지 넣을 수 있습니다";
        assert_eq!(day("2026-12-23").as_deref(), Some(said));
        assert_eq!(day("2027-01-01").as_deref(), Some(said));
    }
}
