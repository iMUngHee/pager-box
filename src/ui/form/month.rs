//! The calendar of a month, with its title as Korean writes it.

use gpui_kit::base::{Calendar, CalendarItem, CalendarItemKind as Kind, CalendarState};
use gpui_kit::component::{Icon, IconName};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::ui::shared::theme;

const DAY: Rems = rems(2.1);

/// What a part of the calendar with `value` says.
fn label(kind: Kind, value: i32) -> String {
    match kind {
        Kind::Previous => "이전".into(),
        Kind::Next => "다음".into(),
        Kind::YearToggle => format!("{value}년"),
        Kind::MonthToggle | Kind::Month => format!("{value}월"),
        Kind::Weekday => {
            let day = usize::try_from(value).ok();
            let day = day.and_then(|day| ["일", "월", "화", "수", "목", "금", "토"].get(day));
            day.copied().unwrap_or_default().into()
        }
        Kind::Day | Kind::Year => value.to_string(),
    }
}

fn title(item: CalendarItem) -> CalendarItem {
    item.px(rems(0.3)).font_weight(FontWeight::MEDIUM)
}

pub fn month(state: &Entity<CalendarState>) -> impl IntoElement + use<> {
    Calendar::new(("calendar", state.entity_id()), state)
        .year_first(true)
        .label(|kind, value| label(kind, value).into())
        .item(|item, state, _, _| {
            let kind = state.kind();
            let sign = match kind {
                Kind::Previous => Some(IconName::ChevronLeft),
                Kind::Next => Some(IconName::ChevronRight),
                _ => None,
            };
            let item = match sign {
                Some(sign) => item
                    .clear_children()
                    .child(Icon::new(sign).size(rems(1.05))),
                None => item,
            };
            let item = item
                .h(DAY)
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(theme::NORMAL);
            let item = match kind {
                Kind::Month | Kind::Year => item.w_full().my_1(),
                // Next to each other in the middle of the title.
                Kind::YearToggle => title(item).ml_auto(),
                Kind::MonthToggle => title(item).mr_auto(),
                Kind::Weekday => item.w(DAY).text_size(theme::SMALL),
                _ => item.w(DAY),
            };
            item.when(state.is_muted(), |item| {
                item.text_color(rgb(theme::MUTED))
                    .when(state.is_disabled() && kind != Kind::Weekday, |item| {
                        item.opacity(0.5)
                    })
            })
            .when(state.is_today() && !state.is_active(), |item| {
                item.bg(rgb(theme::SELECTED))
            })
            .when(state.is_active(), |item| {
                item.bg(rgb(theme::ACCENT)).text_color(white())
            })
            .when(
                !state.is_active() && !state.is_disabled() && kind != Kind::Weekday,
                |item| item.hover(|item| item.bg(rgb(theme::SELECTED))),
            )
            .into_any_element()
        })
        .p_1()
        .w(DAY * 7. + rems(0.5))
}

#[cfg(test)]
mod tests {
    use super::{Kind, label};

    #[test]
    fn the_title_is_written_as_in_korean() {
        let title = [label(Kind::YearToggle, 2026), label(Kind::MonthToggle, 12)];
        assert_eq!(title.join(" "), "2026년 12월");
        assert_eq!(label(Kind::Weekday, 0), "일");
        assert_eq!(label(Kind::Weekday, 6), "토");
        assert_eq!(label(Kind::Day, 24), "24");
    }
}
