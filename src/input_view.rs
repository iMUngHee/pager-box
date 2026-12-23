//! The inputs that keep a state of their own while they are drawn: what is
//! typed, dragged or open.

use a2ui_runtime::Node;
use gpui_kit::base::actions::Confirm;
use gpui_kit::component::combobox::{Combobox, ComboboxEvent, ComboboxState};
use gpui_kit::component::input::{
    Input, InputEvent, InputState, NumberInput, Textarea, TextareaState,
};
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState, SliderValue};
use gpui_kit::component::time_field::{TimeField, TimeFieldEvent, TimeFieldState, TimePrecision};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::civil;
use serde_json::{Value, json};

use crate::color_input::{self, ColorInput, ColorState, color_of};
use crate::day_input::{Chosen, DayInput, DayState};
use crate::surface::{self, entries, field_text, kind, selected, text};
use crate::theme;
use crate::values::{self, Asks, MORNING, Track, moment, moment_value, number, number_value};

/// Hands on what the person entered.
pub type Enter = Box<dyn Fn(Value, &mut Window, &mut App)>;

#[derive(Clone, PartialEq)]
pub struct MenuOption {
    label: SharedString,
    value: SharedString,
}

impl SearchableListItem for MenuOption {
    type Value = SharedString;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &SharedString {
        &self.value
    }
}

type Menu = ComboboxState<SearchableVec<MenuOption>>;

#[derive(Clone)]
pub enum Field {
    Line(Entity<InputState>),
    Lines(Entity<TextareaState>),
    Number(Entity<InputState>),
    Slider(Entity<SliderState>),
    Moment(Entity<DayState>),
    Time(Entity<TimeFieldState>),
    Color(Entity<ColorState>),
    Menu(Entity<Menu>, Vec<MenuOption>),
}

impl Field {
    /// The state for `node`, when it is an input that needs one. `enter` hears
    /// of every change by the person.
    pub fn new(
        node: &Node,
        enter: Enter,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<(Self, Subscription)> {
        Some(match kind(node)? {
            "TextField" if text(node, "variant") == "longText" => lines(node, enter, window, cx),
            "TextField" => line(node, enter, window, cx),
            "Number" => amount(node, enter, window, cx),
            "Slider" => slider(node, enter, window, cx),
            "DateTimeInput" if Asks::of(node) == Asks::Time => time(node, enter, window, cx),
            "DateTimeInput" => date(node, enter, window, cx),
            "ColorPicker" => color(node, enter, window, cx),
            "ChoicePicker" if is_menu(node) => menu(node, enter, window, cx),
            _ => return None,
        })
    }

    /// Shows what `node` holds. What is shown already is left alone: setting
    /// it again would end a Hangul composition, close a calendar, or change a
    /// number that is half typed.
    pub fn show(&mut self, node: &Node, window: &mut Window, cx: &mut App) {
        match self {
            Self::Line(state) => {
                let held = values::held_text(node);
                if state.read(cx).value() != held {
                    state.update(cx, |state, cx| state.set_value(held, window, cx));
                }
            }
            Self::Lines(state) => {
                let held = values::held_text(node);
                if state.read(cx).value() != held {
                    state.update(cx, |state, cx| state.set_value(held, window, cx));
                }
            }
            Self::Number(state) => {
                let held = number(node, "value");
                if typed_number(state.read(cx)) != held {
                    state.update(cx, |state, cx| {
                        state.set_value(amount_text(held), window, cx);
                    });
                }
            }
            Self::Slider(state) => {
                let track = Track::of(node);
                let held = number(node, "value").unwrap_or(track.min) as f32;
                let shown = state.read(cx).value().end();
                if (shown - held).abs() > track.step as f32 / 100. {
                    state.update(cx, |state, cx| state.set_value(held, window, cx));
                }
            }
            Self::Moment(state) => {
                let held = moment(node, "value");
                if state.read(cx).held() != held {
                    state.update(cx, |state, cx| state.set_held(held, window, cx));
                }
            }
            Self::Time(state) => {
                let held = moment(node, "value").map_or(MORNING, |held| held.time());
                state.update(cx, |state, cx| state.set_time(held, window, cx));
            }
            Self::Color(state) => {
                let held = held_code(node);
                if state.read(cx).held() != held.as_deref() {
                    state.update(cx, |state, cx| state.set_held(held, window, cx));
                }
            }
            Self::Menu(state, options) => {
                let now = menu_options(node);
                if *options != now {
                    options.clone_from(&now);
                    state.update(cx, |state, cx| {
                        state.set_items(SearchableVec::new(now), window, cx);
                    });
                }
                let held = held_options(node);
                if state.read(cx).selected_values() != held {
                    state.update(cx, |state, cx| {
                        state.set_selected_values(&held, window, cx);
                    });
                }
            }
        }
    }

    /// Closes what lies open over the message.
    pub fn close(&self, cx: &mut App) {
        match self {
            Self::Moment(state) => state.update(cx, DayState::close),
            Self::Color(state) => state.update(cx, ColorState::close),
            _ => {}
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let focus = match self {
            Self::Line(state) | Self::Number(state) => state.focus_handle(cx),
            Self::Lines(state) => state.focus_handle(cx),
            Self::Moment(state) => state.focus_handle(cx),
            Self::Time(state) => state.focus_handle(cx),
            Self::Color(state) => state.focus_handle(cx),
            Self::Menu(state, _) => state.focus_handle(cx),
            // It keeps its focus to itself.
            Self::Slider(_) => return,
        };
        window.focus(&focus, cx);
    }

    pub fn draw(&self, node: &Node, disabled: bool) -> AnyElement {
        let label = text(node, "label").to_owned();
        if disabled {
            return locked(node);
        }
        match self {
            Self::Line(state) => Input::new(state)
                .aria_label(label)
                .bg(rgb(theme::FIELD))
                .into_any_element(),
            Self::Lines(state) => Textarea::new(state)
                .aria_label(label)
                .bg(rgb(theme::FIELD))
                .into_any_element(),
            Self::Number(state) => {
                let unit = text(node, "unit").to_owned();
                let unit = div()
                    .pr_2()
                    .text_color(rgb(theme::MUTED))
                    .child(unit.clone())
                    .into_any_element();
                div()
                    .w(rems(14.7))
                    .child(
                        NumberInput::new(state)
                            .accessibility_label(label)
                            .when(!text(node, "unit").is_empty(), |input| input.suffix(unit))
                            .bg(rgb(theme::FIELD)),
                    )
                    .into_any_element()
            }
            Self::Slider(state) => {
                let track = Track::of(node);
                let end = |at: f64| {
                    div()
                        .flex_none()
                        .text_size(theme::SMALL)
                        .text_color(rgb(theme::MUTED))
                        .child(at.to_string())
                };
                div()
                    .key_context("PartSlider")
                    .flex()
                    .items_center()
                    .gap_3()
                    .h(rems(1.9))
                    .child(end(track.min))
                    .child(
                        div()
                            .flex_1()
                            .child(Slider::new(state).accessibility_label(label)),
                    )
                    .child(end(track.max))
                    .into_any_element()
            }
            Self::Moment(state) => DayInput::new(state, label).into_any_element(),
            Self::Time(state) => div()
                .id("time")
                .role(Role::Group)
                .aria_label(label)
                .flex()
                .child(TimeField::new(state).bg(rgb(theme::FIELD)))
                .into_any_element(),
            Self::Color(state) => ColorInput::new(state, label).into_any_element(),
            Self::Menu(state, _) => {
                let menu = Combobox::new(state)
                    .placeholder("고르기")
                    .search_placeholder("찾기")
                    .menu_max_h(rems(14.))
                    .highlight_matches(true)
                    .bg(rgb(theme::FIELD))
                    .empty(|_, _| {
                        div()
                            .p_3()
                            .text_color(rgb(theme::MUTED))
                            .child("맞는 항목이 없습니다")
                    });
                let field = state.clone();
                div()
                    .id("menu")
                    .role(Role::Group)
                    .aria_label(label)
                    // The library opens it with Enter alone, unlike every
                    // other control.
                    .on_key_down(move |event, window, cx| {
                        let Keystroke { key, modifiers, .. } = &event.keystroke;
                        let is_space = key == "space" && !modifiers.modified();
                        if is_space && field.focus_handle(cx).is_focused(window) {
                            cx.stop_propagation();
                            let open = Box::new(Confirm { secondary: false });
                            window.dispatch_action(open, cx);
                        }
                    })
                    .child(menu)
                    .into_any_element()
            }
        }
    }
}

/// What an input holds that can no longer be changed: text to read, not a
/// faint control.
pub fn locked(node: &Node) -> AnyElement {
    let swatch = color_of(text(node, "value")).filter(|_| kind(node) == Some("ColorPicker"));
    let held = values::words(node);
    div()
        .flex()
        .child(
            div()
                .min_w(rems(8.))
                .flex()
                .items_center()
                .gap_2()
                .px(px(10.))
                .py(px(6.))
                .rounded(px(6.))
                .border_1()
                .border_color(rgb(theme::LINE))
                .bg(rgb(theme::BLOCK))
                .children(swatch.map(|color| color_input::swatch(color, px(16.))))
                .when(held.is_empty(), |held| {
                    held.text_color(rgb(theme::MUTED)).child("비어 있음")
                })
                .child(div().min_w_0().child(held)),
        )
        .into_any_element()
}

/// Whether the options of a ChoicePicker are in a menu with a search field.
pub fn is_menu(picker: &Node) -> bool {
    surface::value(picker, "filterable") == Some(&Value::Bool(true))
}

/// Whether `node` asks for a time and nobody gave one yet.
pub fn waits_for_time(node: &Node) -> bool {
    kind(node) == Some("DateTimeInput")
        && Asks::of(node) == Asks::Time
        && moment(node, "value").is_none()
}

/// The time that a DateTimeInput starts with once the person asks for one: one
/// that can be sent.
pub fn first_time(input: &Node) -> Value {
    let morning = civil::date(1970, 1, 1).to_datetime(MORNING);
    let morning = moment(input, "max").map_or(morning, |last| morning.min(last));
    let first = moment(input, "min").map_or(morning, |first| morning.max(first));
    moment_value(input, Some(first))
}

fn line(node: &Node, enter: Enter, window: &mut Window, cx: &mut App) -> (Field, Subscription) {
    let masked = text(node, "variant") == "obscured";
    let (held, placeholder) = (
        values::held_text(node),
        text(node, "placeholder").to_owned(),
    );
    let state = cx.new(|cx| {
        InputState::new(window, cx)
            .masked(masked)
            .placeholder(placeholder)
            .default_value(held)
    });
    let events = window.subscribe(&state, cx, move |state, event, window, cx| {
        if matches!(event, InputEvent::Change) {
            let text = state.read(cx).value();
            enter(json!(text.as_ref()), window, cx);
        }
    });
    (Field::Line(state), events)
}

fn lines(node: &Node, enter: Enter, window: &mut Window, cx: &mut App) -> (Field, Subscription) {
    let (held, placeholder) = (
        values::held_text(node),
        text(node, "placeholder").to_owned(),
    );
    let state = cx.new(|cx| {
        TextareaState::new(window, cx)
            .auto_grow(2, 6)
            .placeholder(placeholder)
            .default_value(held)
    });
    let events = window.subscribe(&state, cx, move |state, event, window, cx| {
        if matches!(event, InputEvent::Change) {
            let text = state.read(cx).value();
            enter(json!(text.as_ref()), window, cx);
        }
    });
    (Field::Lines(state), events)
}

fn amount_text(amount: Option<f64>) -> String {
    amount.map(|amount| amount.to_string()).unwrap_or_default()
}

/// The number in the field, unless it is only begun, such as `-`.
fn typed_number(state: &InputState) -> Option<f64> {
    let typed = state.unmask_value().trim().parse::<f64>().ok();
    typed.filter(|typed| typed.is_finite())
}

fn amount(node: &Node, enter: Enter, window: &mut Window, cx: &mut App) -> (Field, Subscription) {
    let held = amount_text(number(node, "value"));
    let step = number(node, "step").unwrap_or(1.);
    // The library would change a number outside the limits without a word, so
    // it is not told of them; the answer bar names them.
    let state = cx.new(|cx| InputState::new(window, cx).step(step).default_value(held));
    let events = window.subscribe(&state, cx, move |state, event, window, cx| {
        if matches!(event, InputEvent::Change) {
            let typed = typed_number(state.read(cx));
            enter(typed.map_or(Value::Null, number_value), window, cx);
        }
    });
    (Field::Number(state), events)
}

fn slider(node: &Node, enter: Enter, window: &mut Window, cx: &mut App) -> (Field, Subscription) {
    let track = Track::of(node);
    let held = number(node, "value").unwrap_or(track.min) as f32;
    let state = cx.new(|_| {
        SliderState::new()
            .min(track.min as f32)
            .max(track.max as f32)
            .step(track.step as f32)
            .default_value(held)
    });
    let events = window.subscribe(&state, cx, move |_, event, window, cx| {
        // The place that is shown while nothing is chosen can be chosen too,
        // and only letting go of it tells.
        let (SliderEvent::Change(at) | SliderEvent::Release(at)) = event;
        let SliderValue::Single(at) = at else { return };
        enter(number_value(track.place(*at)), window, cx);
    });
    (Field::Slider(state), events)
}

fn date(node: &Node, enter: Enter, window: &mut Window, cx: &mut App) -> (Field, Subscription) {
    let asks = Asks::of(node);
    let held = moment(node, "value");
    let day = |name| moment(node, name).map(|end| end.date());
    let limits = (day("min"), day("max"));
    let state = cx.new(|cx| DayState::new(asks, limits, held, window, cx));
    let zone = jiff::tz::TimeZone::system();
    let events = window.subscribe(&state, cx, move |_, Chosen(moment), window, cx| {
        let written = moment.map(|moment| asks.write(moment, &zone));
        enter(json!(written.unwrap_or_default()), window, cx);
    });
    (Field::Moment(state), events)
}

fn time(node: &Node, enter: Enter, window: &mut Window, cx: &mut App) -> (Field, Subscription) {
    let held = moment(node, "value").map_or(MORNING, |held| held.time());
    let state = cx.new(|cx| {
        let mut state = TimeFieldState::new(window, cx).precision(TimePrecision::Minute);
        state.set_time(held, window, cx);
        state
    });
    let zone = jiff::tz::TimeZone::system();
    let events = window.subscribe(&state, cx, move |_, event, window, cx| {
        let TimeFieldEvent::Change(time) = event;
        let moment = civil::date(1970, 1, 1).to_datetime(*time);
        enter(json!(Asks::Time.write(moment, &zone)), window, cx);
    });
    (Field::Time(state), events)
}

/// The `#rrggbb` that `node` holds, as every colour is written here.
fn held_code(node: &Node) -> Option<String> {
    let held = text(node, "value").to_ascii_lowercase();
    color_of(&held).map(|_| held)
}

fn color(node: &Node, enter: Enter, window: &mut Window, cx: &mut App) -> (Field, Subscription) {
    let offered = surface::value(node, "swatches").and_then(Value::as_array);
    let offered = offered.into_iter().flatten().filter_map(Value::as_str);
    let offered = offered.map(str::to_ascii_lowercase).collect();
    let held = held_code(node);
    let state = cx.new(|cx| ColorState::new(offered, held, window, cx));
    let events = window.subscribe(&state, cx, move |_, chosen, window, cx| {
        let color_input::Chosen(code) = chosen;
        enter(json!(code.as_deref().unwrap_or_default()), window, cx);
    });
    (Field::Color(state), events)
}

fn menu_options(node: &Node) -> Vec<MenuOption> {
    let options = entries(node, "options").into_iter();
    let options = options.map(|option| MenuOption {
        label: field_text(option, "label").to_owned().into(),
        value: field_text(option, "value").to_owned().into(),
    });
    options.collect()
}

fn held_options(node: &Node) -> Vec<SharedString> {
    let held = selected(node).into_iter();
    held.map(|value| value.to_owned().into()).collect()
}

fn menu(node: &Node, enter: Enter, window: &mut Window, cx: &mut App) -> (Field, Subscription) {
    let options = menu_options(node);
    let many = text(node, "variant") == "multipleSelection";
    let (items, held) = (SearchableVec::new(options.clone()), held_options(node));
    let state = cx.new(|cx| {
        let mut state = ComboboxState::new(items, Vec::new(), window, cx)
            .multiple(many)
            .searchable(true);
        state.set_selected_values(&held, window, cx);
        state
    });
    let events = window.subscribe(&state, cx, move |_, event, window, cx| {
        if let ComboboxEvent::Change(values) = event {
            let values: Vec<&str> = values.iter().map(AsRef::as_ref).collect();
            enter(json!(values), window, cx);
        }
    });
    (Field::Menu(state, options), events)
}

/// The amount or the state beside the label of an input that does not say it
/// itself.
pub fn beside_label(node: &Node) -> Option<String> {
    match kind(node)? {
        "Slider" => Some(match number(node, "value") {
            Some(held) => held.to_string(),
            None => "아직 고르지 않음".into(),
        }),
        "Rating" => Some(match number(node, "value") {
            Some(held) => format!("{held} / {}", values::stars(node)),
            None => "아직 고르지 않음".into(),
        }),
        _ => None,
    }
}
