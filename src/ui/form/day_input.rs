//! A day, or a day and a time, chosen in a calendar that opens below it.
//!
//! The library's own date field cannot be used here: its calendar and its time
//! are out of reach of the keyboard. Its calendar alone does not show which day
//! the arrow keys are on, so here they move the chosen day itself.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::calendar::{CalendarEvent, CalendarState, Date, Matcher};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::time_field::{TimeField, TimeFieldEvent, TimeFieldState, TimePrecision};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::civil::{self, DateTime};

use crate::domain::values::{Asks, MORNING};
use crate::ui::form::month::month;
use crate::ui::shared::popup::Room;
use crate::ui::shared::theme;

/// The person chose this, or cleared the field.
pub struct Chosen(pub Option<DateTime>);

type Limits = (Option<civil::Date>, Option<civil::Date>);

pub struct DayState {
    asks: Asks,
    held: Option<DateTime>,
    /// The first and the last day that can be chosen.
    limits: Limits,
    is_open: bool,
    room: Room,
    field: FocusHandle,
    days: FocusHandle,
    calendar: Entity<CalendarState>,
    time: Entity<TimeFieldState>,
    _events: [Subscription; 2],
}

impl EventEmitter<Chosen> for DayState {}

impl Focusable for DayState {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.field.clone()
    }
}

impl DayState {
    pub fn new(
        asks: Asks,
        limits: Limits,
        held: Option<DateTime>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let matcher = Matcher::interval(limits.0, limits.1);
        let calendar = cx.new(|cx| CalendarState::new(window, cx).disabled_matcher(matcher));
        let time = cx.new(|cx| TimeFieldState::new(window, cx).precision(TimePrecision::Minute));
        let events = [
            cx.subscribe_in(&calendar, window, |this, _, event, window, cx| {
                let CalendarEvent::Selected(Date::Single(Some(day))) = event else {
                    return;
                };
                this.choose(*day, window, cx);
            }),
            cx.subscribe_in(&time, window, |this, _, event, _, cx| {
                let TimeFieldEvent::Change(time) = event;
                if let Some(held) = this.held {
                    this.hold(Some(held.date().to_datetime(*time)), cx);
                }
            }),
        ];
        let mut this = Self {
            asks,
            held: None,
            limits,
            is_open: false,
            room: Room::default(),
            field: cx.focus_handle(),
            days: cx.focus_handle().tab_stop(true),
            calendar,
            time,
            _events: events,
        };
        this.set_held(held, window, cx);
        this
    }

    pub fn held(&self) -> Option<DateTime> {
        self.held
    }

    /// Shows `held` without telling anyone.
    pub fn set_held(
        &mut self,
        held: Option<DateTime>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.held = held;
        self.calendar.update(cx, |calendar, cx| {
            calendar.set_date(Date::Single(held.map(|held| held.date())), window, cx);
        });
        let time = held.map_or(MORNING, |held| held.time());
        self.time
            .update(cx, |field, cx| field.set_time(time, window, cx));
        cx.notify();
    }

    fn hold(&mut self, held: Option<DateTime>, cx: &mut Context<Self>) {
        self.held = held;
        cx.emit(Chosen(held));
        cx.notify();
    }

    /// The keys of the calendar. Whether `key` is one of them.
    fn press(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if key == "enter" || key == "space" {
            let day = match self.held {
                Some(held) => held.date(),
                None => within(self.calendar.read(cx).today(), self.limits),
            };
            self.choose(day, window, cx);
            return true;
        }
        let from = self.held.map(|held| held.date());
        let from = from.unwrap_or_else(|| self.calendar.read(cx).today());
        let Some(day) = reached(from, key) else {
            return false;
        };
        let day = within(day, self.limits);
        let held = day.to_datetime(self.time_of_day(cx));
        self.set_held(Some(held), window, cx);
        self.hold(Some(held), cx);
        true
    }

    fn time_of_day(&self, cx: &App) -> civil::Time {
        match self.asks {
            Asks::Both => self.time.read(cx).time(),
            Asks::Date | Asks::Time => civil::Time::midnight(),
        }
    }

    fn choose(&mut self, day: civil::Date, window: &mut Window, cx: &mut Context<Self>) {
        self.hold(Some(day.to_datetime(self.time_of_day(cx))), cx);
        if self.asks == Asks::Both {
            self.time.read(cx).focus_handle(cx).focus(window, cx);
        } else {
            self.set_open(false, cx);
        }
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.set_open(false, cx);
    }

    fn set_open(&mut self, is_open: bool, cx: &mut Context<Self>) {
        self.is_open = is_open;
        cx.notify();
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_held(None, window, cx);
        self.hold(None, cx);
        self.set_open(false, cx);
    }
}

#[derive(IntoElement)]
pub struct DayInput {
    state: Entity<DayState>,
    label: SharedString,
}

impl DayInput {
    pub fn new(state: &Entity<DayState>, label: impl Into<SharedString>) -> Self {
        Self {
            state: state.clone(),
            label: label.into(),
        }
    }
}

impl RenderOnce for DayInput {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = self.state.read(cx);
        let time_focus = state.time.read(cx).focus_handle(cx);
        // Sending closes the calendar while the field is not drawn. The keys
        // would go nowhere if the focus stayed in it.
        if !state.is_open && (state.days.is_focused(window) || time_focus.is_focused(window)) {
            let field = state.field.clone();
            window.defer(cx, move |window, cx| window.focus(&field, cx));
        }
        let state = self.state.read(cx);
        let id = self.state.entity_id();
        let shown = state.held.map(|held| held.strftime(state.asks.pattern()));
        let shown = shown.map(|shown| shown.to_string());
        let said = match &shown {
            Some(shown) => format!("{}: {shown}", self.label),
            None => self.label.to_string(),
        };
        let days = state.days.clone();
        let is_open = state.is_open;
        let own = state.field.clone();
        let room = state.room.clone();
        let inside = room.clone();
        let field = Button::new(("day", id))
            .outline()
            .track_focus(&state.field)
            .accessibility_label(said)
            .bg(rgb(theme::FIELD))
            .w_full()
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .when(shown.is_none(), |text| text.text_color(rgb(theme::MUTED)))
                            .child(shown.unwrap_or_else(|| "날짜 고르기".into())),
                    )
                    .child(
                        Icon::empty()
                            .path("icons/calendar.svg")
                            .xsmall()
                            .text_color(rgb(theme::MUTED)),
                    ),
            );
        let (state, turned) = (self.state.clone(), self.state.clone());
        // A closed popup gives the focus back to what had it, which a click on
        // the field does not change by itself.
        let popover = Popover::new(("day-popup", id))
            .open(is_open)
            .on_open_change(move |is_open, _, cx| {
                turned.update(cx, |state, cx| state.set_open(*is_open, cx));
            })
            .track_focus(&days)
            .trigger(field)
            .trigger_style(StyleRefinement::default().w_full())
            .content(move |_, _, cx| inside.inside(popup(&state, cx)));
        room.around(div().w(rems(17.3)).max_w_full())
            .capture_any_mouse_down(move |_, window, cx| window.focus(&own, cx))
            .child(room.place(popover, window))
    }
}

fn popup(state: &Entity<DayState>, cx: &App) -> Div {
    let DayState {
        asks,
        held,
        days,
        calendar,
        time,
        ..
    } = state.read(cx);
    let close = |state: &Entity<DayState>| {
        let state = state.clone();
        move |cx: &mut App| state.update(cx, |state, cx| state.set_open(false, cx))
    };
    let (done, entered) = (close(state), close(state));
    let (cleared, pressed) = (state.clone(), state.clone());
    let asks_time = *asks == Asks::Both;
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .id("days")
                .test_support()
                .track_focus(days)
                .role(Role::Group)
                .aria_label("날짜")
                .rounded(px(6.))
                .border_1()
                .border_color(transparent_black())
                .focus_visible(|days| days.border_color(rgb(theme::ACCENT_INK)))
                // Before the calendar, which has keys of its own once it was clicked.
                .capture_key_down(move |event, window, cx| {
                    let Keystroke { key, modifiers, .. } = &event.keystroke;
                    if !modifiers.modified()
                        && pressed.update(cx, |state, cx| state.press(key, window, cx))
                    {
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                })
                .child(month(calendar)),
        )
        .when(asks_time || held.is_some(), |popup| {
            popup.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(asks_time, |row| {
                        row.child(
                            div()
                                .on_key_down(move |event, _, cx| {
                                    let Keystroke { key, modifiers, .. } = &event.keystroke;
                                    if key == "enter" && !modifiers.modified() {
                                        entered(cx);
                                        cx.stop_propagation();
                                    }
                                })
                                .id("time")
                                .role(Role::Group)
                                .aria_label("시각")
                                .child(TimeField::new(time).bg(rgb(theme::FIELD))),
                        )
                    })
                    .child(div().flex_1())
                    .when(held.is_some(), |row| {
                        row.child(
                            Button::new("clear")
                                .ghost()
                                .small()
                                .label("지우기")
                                .on_click(move |_, window, cx| {
                                    cleared.update(cx, |state, cx| state.clear(window, cx));
                                }),
                        )
                    })
                    .when(asks_time, |row| {
                        row.child(
                            Button::new("done")
                                .outline()
                                .small()
                                .label("확인")
                                .on_click(move |_, _, cx| done(cx)),
                        )
                    }),
            )
        })
}

/// The day that `key` leads to from `day`.
fn reached(day: civil::Date, key: &str) -> Option<civil::Date> {
    let days = |days: i64| day.checked_add(jiff::Span::new().days(days));
    let months = |months: i64| day.checked_add(jiff::Span::new().months(months));
    let reached = match key {
        "left" => days(-1),
        "right" => days(1),
        "up" => days(-7),
        "down" => days(7),
        "pageup" => months(-1),
        "pagedown" => months(1),
        _ => return None,
    };
    reached.ok()
}

fn within(day: civil::Date, (min, max): Limits) -> civil::Date {
    let day = min.map_or(day, |min| day.max(min));
    max.map_or(day, |max| day.min(max))
}

#[cfg(test)]
mod tests {
    use super::{reached, within};
    use jiff::civil::date;

    #[test]
    fn the_keys_move_by_a_day_a_week_and_a_month() {
        let day = date(2026, 1, 31);
        for (key, expected) in [
            ("left", date(2026, 1, 30)),
            ("right", date(2026, 2, 1)),
            ("up", date(2026, 1, 24)),
            ("down", date(2026, 2, 7)),
            ("pageup", date(2025, 12, 31)),
            // There is no 31st of February.
            ("pagedown", date(2026, 2, 28)),
        ] {
            assert_eq!(reached(day, key), Some(expected), "{key}");
        }
        assert_eq!(reached(day, "a"), None);
    }

    #[test]
    fn the_keys_stop_at_the_limits() {
        let limits = (Some(date(2026, 1, 10)), Some(date(2026, 1, 20)));
        assert_eq!(within(date(2026, 1, 9), limits), date(2026, 1, 10));
        assert_eq!(within(date(2026, 1, 15), limits), date(2026, 1, 15));
        assert_eq!(within(date(2026, 1, 21), limits), date(2026, 1, 20));
        assert_eq!(within(date(2026, 1, 21), (None, None)), date(2026, 1, 21));
    }
}
