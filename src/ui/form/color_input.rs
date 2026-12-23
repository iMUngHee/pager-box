//! A colour, chosen from the offered ones, by its parts or by its code.
//!
//! The library's own picker also offers how far the colour can be seen
//! through, which `#rrggbb` cannot say, and does not show which of its colours
//! has the keyboard.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{Disableable as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::ui::shared::popup::Room;
use crate::ui::shared::theme;

/// The person chose this `#rrggbb`, or cleared the field.
pub struct Chosen(pub Option<String>);

/// Offered where the sender names none.
const COLORS: [&str; 12] = [
    "#e5484d", "#f76b15", "#f5a524", "#46a758", "#12a594", "#00a2c7", "#3e63dd", "#6e56cf",
    "#d6409f", "#8b8d98", "#111113", "#ffffff",
];

/// Where the sliders start while no colour is held. From black, no hue would
/// show.
const START: Hsla = Hsla {
    h: 0.,
    s: 1.,
    l: 0.5,
    a: 1.,
};

/// What the three sliders change, and where each ends.
const PARTS: [(&str, f32); 3] = [("색상", 360.), ("채도", 100.), ("밝기", 100.)];

pub struct ColorState {
    held: Option<String>,
    offered: Vec<String>,
    is_open: bool,
    room: Room,
    field: FocusHandle,
    first: FocusHandle,
    panel: FocusHandle,
    /// What had the keyboard in the open panel.
    inside: Option<FocusHandle>,
    code: Entity<InputState>,
    parts: [Entity<SliderState>; 3],
    _events: Vec<Subscription>,
}

impl EventEmitter<Chosen> for ColorState {}

impl Focusable for ColorState {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.field.clone()
    }
}

impl ColorState {
    pub fn new(
        offered: Vec<String>,
        held: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let code = cx.new(|cx| InputState::new(window, cx).placeholder("#rrggbb"));
        let parts = PARTS.map(|(_, end)| cx.new(|_| SliderState::new().min(0.).max(end).step(1.)));
        let mut events: Vec<Subscription> = parts
            .iter()
            .map(|part| {
                cx.subscribe_in(part, window, |this, _, event, window, cx| {
                    if matches!(event, SliderEvent::Change(_)) {
                        let mixed = hex(this.mixed(cx));
                        this.code
                            .update(cx, |code, cx| code.set_value(&mixed, window, cx));
                        this.hold(Some(mixed), cx);
                    }
                })
            })
            .collect();
        events.push(
            cx.subscribe_in(&code, window, |this, code, event, window, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                // A code that is only begun is no colour yet.
                let typed = code.read(cx).value();
                if let Some(color) = typed_color(&typed) {
                    this.place(color, window, cx);
                    this.hold(Some(hex(color)), cx);
                }
                cx.notify();
            }),
        );
        let offered = if offered.is_empty() {
            COLORS.map(str::to_owned).to_vec()
        } else {
            offered
        };
        let mut this = Self {
            held: None,
            offered,
            is_open: false,
            room: Room::default(),
            field: cx.focus_handle(),
            first: cx.focus_handle(),
            panel: cx.focus_handle(),
            inside: None,
            code,
            parts,
            _events: events,
        };
        this.set_held(held, window, cx);
        this
    }

    pub fn held(&self) -> Option<&str> {
        self.held.as_deref()
    }

    /// Shows `held` without telling anyone.
    pub fn set_held(&mut self, held: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let code = held.clone().unwrap_or_default();
        self.code
            .update(cx, |field, cx| field.set_value(code, window, cx));
        let color = held.as_deref().and_then(color_of);
        self.place(color.unwrap_or(START), window, cx);
        self.held = held;
        cx.notify();
    }

    #[cfg(test)]
    pub fn is_in_code(&self, window: &Window, cx: &App) -> bool {
        self.code.focus_handle(cx).is_focused(window)
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.is_open = false;
        cx.notify();
    }

    fn hold(&mut self, held: Option<String>, cx: &mut Context<Self>) {
        self.held.clone_from(&held);
        cx.emit(Chosen(held));
        cx.notify();
    }

    fn choose(&mut self, held: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.set_held(held.clone(), window, cx);
        self.hold(held, cx);
        self.close(cx);
    }

    /// Moves the sliders to `color`.
    fn place(&self, color: Hsla, window: &mut Window, cx: &mut Context<Self>) {
        for ((part, (_, end)), at) in self
            .parts
            .iter()
            .zip(PARTS)
            .zip([color.h, color.s, color.l])
        {
            part.update(cx, |part, cx| part.set_value(at * end, window, cx));
        }
    }

    /// The colour the sliders are at.
    fn mixed(&self, cx: &App) -> Hsla {
        let at = |part: usize| self.parts[part].read(cx).value().end() / PARTS[part].1;
        hsla(at(0), at(1), at(2), 1.)
    }
}

/// The colour that `text` names as `#rrggbb`.
pub fn color_of(text: &str) -> Option<Hsla> {
    let code = text.trim();
    let digits = code.strip_prefix('#')?;
    let is_code = digits.len() == 6 && digits.bytes().all(|digit| digit.is_ascii_hexdigit());
    let color = Rgba::try_from(code).ok().filter(|_| is_code)?;
    Some(color.into())
}

/// The colour that the person typed, also without the `#`.
fn typed_color(text: &str) -> Option<Hsla> {
    color_of(&format!("#{}", text.trim().trim_start_matches('#')))
}

fn hex(color: Hsla) -> String {
    let color = Rgba::from(color);
    let part = |part: f32| (part.clamp(0., 1.) * 255.).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        part(color.r),
        part(color.g),
        part(color.b)
    )
}

#[derive(IntoElement)]
pub struct ColorInput {
    state: Entity<ColorState>,
    label: SharedString,
}

impl ColorInput {
    pub fn new(state: &Entity<ColorState>, label: impl Into<SharedString>) -> Self {
        Self {
            state: state.clone(),
            label: label.into(),
        }
    }
}

impl RenderOnce for ColorInput {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focused = window.focused(cx);
        self.state.update(cx, |state, cx| {
            if state.is_open {
                if state.panel.contains_focused(window, cx) {
                    state.inside = focused;
                }
            } else if state
                .inside
                .take()
                .is_some_and(|last| focused == Some(last))
            {
                // The keys would go nowhere if the focus stayed in the panel.
                let field = state.field.clone();
                window.defer(cx, move |window, cx| window.focus(&field, cx));
            }
        });
        let state = self.state.read(cx);
        let id = self.state.entity_id();
        let is_open = state.is_open;
        let own = state.field.clone();
        let room = state.room.clone();
        let inside = room.clone();
        let said = match &state.held {
            Some(held) => format!("{}: {held}", self.label),
            None => self.label.to_string(),
        };
        let shown = match (&state.held, state.held().and_then(color_of)) {
            (Some(held), Some(color)) => div()
                .flex()
                .items_center()
                .gap_2()
                .child(swatch(color, px(16.)))
                .child(held.clone()),
            _ => div().text_color(rgb(theme::MUTED)).child("색 고르기"),
        };
        let field = Button::new(("color", id))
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
                    .child(shown)
                    .child(
                        Icon::new(IconName::ChevronDown)
                            .xsmall()
                            .text_color(rgb(theme::MUTED)),
                    ),
            );
        let first = state.first.clone();
        let (state, turned) = (self.state.clone(), self.state.clone());
        // A closed popup gives the focus back to what had it, which a click on
        // the field does not change by itself.
        let popover = Popover::new(("color-popup", id))
            .open(is_open)
            .on_open_change(move |is_open, window, cx| {
                turned.update(cx, |state, cx| {
                    state.is_open = *is_open;
                    // A code left half typed is not what the field holds.
                    state.set_held(state.held.clone(), window, cx);
                });
            })
            .track_focus(&first)
            .trigger(field)
            .trigger_style(StyleRefinement::default().w_full())
            .content(move |_, _, cx| inside.inside(popup(&state, cx)));
        room.around(div().w(rems(14.7)).max_w_full())
            .capture_any_mouse_down(move |_, window, cx| window.focus(&own, cx))
            .child(room.place(popover, window))
    }
}

fn popup(state: &Entity<ColorState>, cx: &App) -> Div {
    let entity = state;
    let state = entity.read(cx);
    let offered = state.offered.iter().enumerate().map(|(place, code)| {
        let is_held = state.held.as_ref() == Some(code);
        let (entity, chosen) = (entity.clone(), code.clone());
        let color = color_of(code).unwrap_or_else(transparent_black);
        // Black on a light colour, white on a dark one.
        let ink = if color.l > 0.6 { black() } else { white() };
        div()
            .id(("offered", place))
            .test_support()
            .map(|offer| match place {
                0 => offer.track_focus(&state.first),
                _ => offer.focusable(),
            })
            .tab_index(0)
            .role(Role::Button)
            .aria_label(code.clone())
            .p(px(2.))
            .rounded(px(8.))
            .border_2()
            .border_color(transparent_black())
            .focus(|offer| offer.border_color(rgb(theme::ACCENT_INK)))
            .cursor_pointer()
            .on_click(move |_, window, cx| {
                let chosen = Some(chosen.clone());
                entity.update(cx, |state, cx| state.choose(chosen, window, cx));
            })
            .child(
                swatch(color, px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(is_held, |swatch| {
                        swatch.child(Icon::new(IconName::Check).xsmall().text_color(ink))
                    }),
            )
    });
    let mixed = state.mixed(cx);
    let tracks = PARTS.iter().zip(&state.parts).enumerate();
    let tracks = tracks.map(|(place, ((name, _), part))| {
        const STEPS: usize = 48;
        let shades = (0..STEPS).map(|step| {
            let at = step as f32 / (STEPS - 1) as f32;
            let shade = match place {
                0 => hsla(at, 1., 0.5, 1.),
                1 => hsla(mixed.h, at, mixed.l, 1.),
                _ => hsla(mixed.h, mixed.s, at, 1.),
            };
            div().flex_1().h_full().bg(shade)
        });
        let shades = div()
            .absolute()
            .left_0()
            .right_0()
            .h(px(6.))
            .flex()
            .rounded(px(3.))
            .overflow_hidden()
            .children(shades);
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(rems(2.3))
                    .flex_none()
                    .text_size(theme::SMALL)
                    .text_color(rgb(theme::MUTED))
                    .child(*name),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .child(shades)
                    .child(
                        Slider::new(part)
                            .accessibility_label(*name)
                            .flex_1()
                            .bg(transparent_black()),
                    ),
            )
    });
    let typed = state.code.read(cx).value();
    let is_wrong = !typed.trim().is_empty() && typed_color(&typed).is_none();
    let cleared = entity.clone();
    let done = entity.clone();
    div()
        .track_focus(&state.panel)
        .w(rems(15.5))
        .flex()
        .flex_col()
        .gap_3()
        .child(div().flex().flex_wrap().gap(px(4.)).children(offered))
        .child(div().flex().flex_col().children(tracks))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new(&state.code)
                            .aria_label("색 코드")
                            .small()
                            .bg(rgb(theme::FIELD)),
                    ),
                )
                .when(state.held.is_some(), |row| {
                    row.child(
                        Button::new("clear")
                            .ghost()
                            .small()
                            .label("지우기")
                            .on_click(move |_, window, cx| {
                                cleared.update(cx, |state, cx| state.choose(None, window, cx));
                            }),
                    )
                })
                .child(
                    Button::new("done")
                        .outline()
                        .small()
                        .label("확인")
                        .disabled(is_wrong)
                        .on_click(move |_, _, cx| done.update(cx, ColorState::close)),
                ),
        )
        .when(is_wrong, |popup| {
            popup.child(
                div()
                    .text_size(theme::SMALL)
                    .text_color(rgb(theme::WARNING))
                    .child("#30a46c처럼 여섯 자리로 적어 주세요"),
            )
        })
}

pub fn swatch(color: Hsla, size: Pixels) -> Div {
    div()
        .size(size)
        .flex_none()
        .rounded(px(5.))
        .border_1()
        .border_color(rgb(theme::EDGE))
        .bg(color)
}

#[cfg(test)]
mod tests {
    use super::{color_of, hex, typed_color};

    #[test]
    fn a_code_is_the_same_after_it_was_a_colour() {
        for code in ["#e5484d", "#30a46c", "#000000", "#ffffff", "#8b8d98"] {
            assert_eq!(color_of(code).map(hex).as_deref(), Some(code));
        }
        assert_eq!(color_of(" #F5A524 ").map(hex).as_deref(), Some("#f5a524"));
        for text in ["", "#fff", "f5a524", "#f5a5244c", "#f5a52z", "red"] {
            assert_eq!(color_of(text), None, "{text}");
        }
        assert_eq!(typed_color("30A46C").map(hex).as_deref(), Some("#30a46c"));
        assert!(typed_color("#fff").is_none());
    }
}
