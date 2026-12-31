//! How a mail looks in a list and in the panel, whether it is new or past.

use gpui_kit::component::{Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;

use crate::app::inbox::{Inbox, Progress};
use crate::domain::outcome::{Entry, Outcome};
use crate::domain::surface::split_body;
use crate::domain::triage::{Kind, Mail, age};
use crate::ui::form::surface_view::SurfaceView;
use crate::ui::shared::rich_text::rich_text;
use crate::ui::shared::theme;

/// Room for the window's own buttons.
pub const TITLE_BAR: Pixels = px(46.);
/// The widest a message gets. What is around it shares it, so all begin at the
/// same line.
pub const COLUMN: Rems = rems(46.);

/// One row of a list.
pub struct Line {
    /// Whose initials are shown.
    pub sender: String,
    pub title: String,
    pub event: &'static str,
    /// The sender and the machine.
    pub from: String,
    pub when: String,
    /// Whether it is the one in the panel.
    pub open: bool,
    /// Whether the keyboard is on it.
    pub reached: bool,
    pub new: bool,
    /// What else is worth knowing, with its colour.
    pub notes: Vec<(SharedString, u32)>,
    /// Whether it stands below the row of its session, which names the sender.
    pub inside: bool,
    /// Whether the lines it stands for are shown, when it stands for some.
    pub unfolded: Option<bool>,
}

impl Line {
    /// Draws the line. The caller says what a click does.
    pub fn draw(self, id: impl Into<ElementId>) -> Stateful<Div> {
        let label = format!(
            "{}{}, {}, {}, {}",
            if self.new { "새 메일 " } else { "" },
            self.event,
            self.title,
            self.from,
            self.when
        );
        let (open, new) = (self.open, self.new);
        div()
            .id(id)
            .role(accesskit::Role::ListBoxOption)
            .aria_label(label)
            .aria_selected(open)
            .flex_none()
            .flex()
            .gap(px(10.))
            .mx_2()
            .my(px(1.))
            .px(px(8.))
            .py(px(7.))
            .rounded(px(8.))
            .border_2()
            .border_color(if self.reached {
                rgb(theme::ACCENT_INK).into()
            } else {
                transparent_black()
            })
            .cursor_pointer()
            .when(open, |row| row.bg(rgb(theme::SELECTED)))
            .when(!open, |row| row.hover(|row| row.bg(rgb(theme::HOVER))))
            .when(!self.inside, |row| row.child(theme::avatar(&self.sender)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .line_clamp(2)
                                    .text_ellipsis()
                                    .font_weight(if new {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .child(self.title),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(theme::SMALL)
                                    .text_color(rgb(theme::MUTED))
                                    .child(if self.inside {
                                        format!("{} · {}", self.event, self.when)
                                    } else {
                                        self.when
                                    }),
                            ),
                    )
                    .children((!self.inside).then(|| {
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(theme::SMALL)
                            .text_color(rgb(theme::MUTED))
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(rgb(theme::INK))
                                    .child(self.event),
                            )
                            .child(div().flex_1().min_w_0().truncate().child(self.from))
                            .children(self.notes.into_iter().map(|(text, color)| {
                                div().flex_none().text_color(rgb(color)).child(text)
                            }))
                            .children(self.unfolded.map(|unfolded| {
                                Icon::new(if unfolded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .xsmall()
                            }))
                            .when(new, |line| {
                                line.child(
                                    div()
                                        .flex_none()
                                        .size(px(6.))
                                        .rounded_full()
                                        .bg(rgb(theme::ACCENT_INK)),
                                )
                            })
                    })),
            )
    }
}

/// What is going on with a mail of the inbox, with its colour.
pub fn state(inbox: &Inbox, mail: &Mail) -> Option<(SharedString, u32)> {
    if inbox.progress(mail.origin()) != Progress::Open {
        Some(("보내는 중".into(), theme::MUTED))
    } else if inbox.problem(mail.origin()).is_some() {
        Some(("처리하지 못함".into(), theme::BAD))
    } else if inbox.has_draft(mail) {
        Some(("작성 중".into(), theme::ACCENT_INK))
    } else {
        None
    }
}

/// The answers among `entries`, as they were sent.
pub fn answers(entries: &[Entry]) -> Vec<Div> {
    let (now, zone) = (Timestamp::now(), TimeZone::system());
    let answers = entries.iter().filter_map(|entry| match &entry.outcome {
        Outcome::Answered { body, decision, .. } => Some((entry.at, body, decision)),
        _ => None,
    });
    answers
        .map(|(at, body, decision)| {
            let sent = match decision {
                Some(decision) => format!("서명해 보낸 {}", decision.label()),
                None => "보낸 답".into(),
            };
            div()
                .flex()
                .flex_col()
                .gap_1()
                .px_3()
                .py(px(10.))
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(theme::LINE))
                .bg(rgb(theme::SELECTED))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_size(theme::SMALL)
                        .text_color(rgb(theme::MUTED))
                        .child(Icon::empty().path("icons/reply.svg").xsmall())
                        .child(format!("{sent} · {}", age(at, now, &zone))),
                )
                .child(
                    div()
                        .text_size(theme::READING)
                        .line_height(relative(1.65))
                        .child(split_body(body).0),
                )
        })
        .collect()
}

pub fn from(sender: &str, machine: &str) -> String {
    format!("{sender} · {machine}")
}

/// The name of a group in a list, and how many it holds.
pub fn heading(name: &'static str, count: usize) -> Div {
    div()
        .flex()
        .flex_none()
        .gap_2()
        .px(px(18.))
        .pt(px(12.))
        .pb(px(5.))
        .text_size(theme::SMALL)
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(theme::MUTED))
        .child(name)
        .child(count.to_string())
}

/// Who sent `mail`, above the message. It is drawn outside the message, so
/// that a message cannot pretend to come from someone else. `count` tells how
/// many mails are shown together.
pub fn header(mail: &Mail, count: usize, controls: impl IntoElement) -> impl IntoElement {
    let when = age(
        mail.message.created_at,
        Timestamp::now(),
        &TimeZone::system(),
    );
    let (icon, kind, color) = match mail.kind {
        Kind::Question if mail.message.approval_wanted => {
            ("icons/shield-check.svg", "승인 요청".into(), theme::WARNING)
        }
        Kind::Question => (
            "icons/message-circle-question-mark.svg",
            format!("{} · 질문", mail.message.label()),
            theme::ACCENT_INK,
        ),
        Kind::Notice if count > 1 => (
            "icons/bell.svg",
            format!("{} 외 {}개", mail.message.label(), count - 1),
            theme::MUTED,
        ),
        Kind::Notice => (
            "icons/bell.svg",
            mail.message.label().to_owned(),
            theme::MUTED,
        ),
    };
    drag_area(div())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(10.))
        .h(TITLE_BAR)
        .pl(px(20.))
        .pr(px(12.))
        .border_b_1()
        .border_color(rgb(theme::LINE))
        .child(theme::avatar(&mail.sender()))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(mail.sender()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(rgb(theme::MUTED))
                .child(format!("{}  {when}", mail.machine())),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .text_size(theme::SMALL)
                .text_color(rgb(color))
                .child(Icon::empty().path(icon).xsmall())
                .child(kind),
        )
        .child(held(controls))
}

/// What the person signs, as it was sent: without Markdown, which could make it
/// look like something else.
fn as_sent(text: &str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_size(theme::SMALL)
                .text_color(rgb(theme::MUTED))
                .child("승인하거나 거절할 내용. 보낸 그대로 보입니다"),
        )
        .child(
            div()
                .px(px(18.))
                .py(px(14.))
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(theme::LINE))
                .bg(rgb(theme::BLOCK))
                .text_size(theme::READING)
                .line_height(relative(1.65))
                .child(text.to_owned()),
        )
}

/// The message itself.
pub fn content(mail: &Mail, view: Option<Entity<SurfaceView>>) -> Div {
    let unreadable = mail.unreadable.as_ref().map(|reason| {
        div()
            .flex()
            .gap_2()
            .px_3()
            .py(px(10.))
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(theme::LINE))
            .bg(rgb(theme::BLOCK))
            .child(
                Icon::new(IconName::TriangleAlert)
                    .xsmall()
                    .mt(px(3.))
                    .text_color(rgb(theme::WARNING)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child("이 메일의 화면을 그리지 못했습니다. 글로 답할 수 있습니다.")
                    .child(
                        div()
                            .text_size(theme::SMALL)
                            .text_color(rgb(theme::MUTED))
                            .line_clamp(3)
                            .child(format!("보낸 세션에 알려 줄 이유: {reason}")),
                    ),
            )
    });
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(18.))
        .children(mail.heading.clone().map(|heading| {
            div()
                .text_size(theme::TITLE)
                .line_height(relative(1.35))
                .font_weight(FontWeight::SEMIBOLD)
                .child(heading)
        }))
        .when(mail.message.approval_wanted, |content| {
            content.child(as_sent(&mail.text))
        })
        .when(
            !mail.text.is_empty() && !mail.message.approval_wanted,
            |content| {
                content.child(
                    div()
                        .text_size(theme::READING)
                        .line_height(relative(1.65))
                        .child(rich_text(
                            ("text", mail.message.id as u64),
                            mail.text.clone(),
                        )),
                )
            },
        )
        .children(unreadable)
        .children(view)
}

/// The part of the panel that scrolls, with `parts` one below the other and
/// `over` on top: an open dialog or an enlarged picture.
pub fn scrolled(
    id: i64,
    scroll: &ScrollHandle,
    narrow: bool,
    parts: Vec<Div>,
    over: Option<AnyElement>,
) -> impl IntoElement + use<> {
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .child(
            div()
                .id(("message", id as u64))
                .track_scroll(scroll)
                .size_full()
                .overflow_y_scroll()
                .child(
                    div()
                        .flex()
                        .justify_center()
                        .px(side(narrow))
                        .pt(px(22.))
                        .pb(px(30.))
                        .child(
                            div()
                                .w_full()
                                .max_w(COLUMN)
                                .flex()
                                .flex_col()
                                .gap(px(22.))
                                .children(parts),
                        ),
                ),
        )
        .children(over)
}

/// Scrolls by `pages`, less a little to keep one's place.
pub fn turn(scroll: &ScrollHandle, pages: f32) {
    let offset = scroll.offset();
    let by = scroll.bounds().size.height * 0.85 * pages;
    let lowest = -scroll.max_offset().y;
    let y = (offset.y - by).max(lowest).min(px(0.));
    scroll.set_offset(point(offset.x, y));
}

/// The margin beside a message and the answer bar.
pub fn side(narrow: bool) -> Pixels {
    if narrow { px(20.) } else { px(34.) }
}

/// What keys do, below a list.
pub fn key_hints(keys: impl IntoIterator<Item = (&'static str, &'static str)>) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .gap_x(px(12.))
        .gap_y_1()
        .px(px(18.))
        .py(px(12.))
        .text_size(theme::SMALL)
        .text_color(rgb(theme::MUTED))
        .children(keys.into_iter().map(|(key, does)| {
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .child(
                    div()
                        .px(px(5.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(rgb(theme::LINE))
                        .bg(rgb(theme::FIELD))
                        .child(key),
                )
                .child(does)
        }))
}

/// Keeps a press on `controls` in a [`drag_area`] from moving the window.
pub fn held(controls: impl IntoElement) -> Div {
    div()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(controls)
}

/// Lets the window be moved by `area`, which stands in for a title bar.
pub fn drag_area(area: Div) -> Stateful<Div> {
    area.id("title-bar")
        .on_mouse_down(MouseButton::Left, |event, window, _| {
            if event.click_count == 2 {
                window.titlebar_double_click();
            } else {
                window.start_window_move();
            }
        })
}
