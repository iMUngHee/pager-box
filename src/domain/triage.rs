//! What a message is about, and whether it waits for an answer.

use std::cell::RefCell;
use std::rc::Rc;

use jiff::Timestamp;
use jiff::tz::TimeZone;

use crate::domain::approval;
use crate::domain::message::{Event, Message, Origin};
use crate::domain::surface::{Surface, split_body};

/// A longer first line is a paragraph, not a title.
const MAX_HEADING: usize = 80;
/// More than the list can show. A line can be as long as a whole message.
const MAX_TITLE: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The sender may be waiting for an answer.
    Question,
    /// The sender reports something and does not wait.
    Notice,
}

impl Kind {
    /// In the order of the list.
    pub const ALL: [Self; 2] = [Self::Question, Self::Notice];
}

/// A message, taken apart for reading and answering. A clone shares the
/// surface.
#[derive(Clone)]
pub struct Mail {
    pub message: Message,
    pub kind: Kind,
    /// One line for the list.
    pub title: String,
    /// The title above the message, unless the text begins with a paragraph.
    pub heading: Option<String>,
    /// The text below the heading.
    pub text: String,
    /// Shared with the view that draws it, which ends with its window.
    pub surface: Option<Rc<RefCell<Surface>>>,
    /// Why the message's surface is not shown.
    pub unreadable: Option<String>,
}

impl Mail {
    pub fn new(message: Message) -> Self {
        // What the person signs is the body as it was sent, so nothing of it is
        // drawn as something else.
        let (text, block) = match message.approval_wanted {
            true => (approval::visible(&message.body), None),
            false => split_body(&message.body),
        };
        let (surface, unreadable) = match block.map(|block| Surface::parse(&block)) {
            Some(Ok(surface)) => (Some(surface), None),
            Some(Err(error)) => (None, Some(format!("{error:#}"))),
            None => (None, None),
        };
        // Only the sender knows whether it waits. A question missed among the
        // notices costs more than a notice among the questions, so everything
        // it does not mark as a report is a question.
        let reports = matches!(message.event_kind, Event::Result | Event::Release);
        let asks = message.approval_wanted
            || unreadable.is_some()
            || surface
                .as_ref()
                .is_some_and(|surface| !surface.answering_buttons().is_empty());
        let kind = if reports && !asks {
            Kind::Notice
        } else {
            Kind::Question
        };

        let start = if message.approval_wanted {
            text.trim_start()
        } else {
            &text
        };
        let (first, rest) = start.split_once('\n').unwrap_or((start, ""));
        let first = without_marks(heading_text(first));
        let short =
            !message.approval_wanted && !first.is_empty() && first.chars().count() <= MAX_HEADING;
        let title = Some(first.clone())
            .filter(|first| !first.is_empty())
            .or_else(|| surface.as_ref()?.first_text())
            .unwrap_or_else(|| "제목 없는 메일".into())
            .chars()
            .take(MAX_TITLE)
            .collect();
        Self {
            kind,
            title,
            heading: short.then_some(first),
            text: if short { rest.trim().to_owned() } else { text },
            surface: surface.map(|surface| Rc::new(RefCell::new(surface))),
            unreadable,
            message,
        }
    }

    pub fn origin(&self) -> &Origin {
        &self.message.origin
    }

    /// Who sent it. A sender can call itself anything, so a label that is not
    /// the name an answer goes to is only quoted beside that name.
    pub fn sender(&self) -> String {
        let label = &self.message.sender_label;
        match &self.message.reply_to {
            Some(name) if name.split('@').next() == Some(label) => label.clone(),
            Some(name) => format!("{name} (“{label}”)"),
            None => format!("“{label}”"),
        }
    }

    /// The machine the mail came from.
    pub fn machine(&self) -> &str {
        self.message.src_peer.as_deref().unwrap_or("이 Mac")
    }
}

/// A Markdown heading needs a separator. Keep a reference such as a hashtag.
fn heading_text(line: &str) -> &str {
    let line = line.trim();
    let rest = line.trim_start_matches('#');
    if (1..=6).contains(&(line.len() - rest.len())) && rest.starts_with([' ', '\t']) {
        rest.trim_start()
    } else {
        line
    }
}

/// `line` without the Markdown marks that a title does not draw.
fn without_marks(line: &str) -> String {
    let mut line = line.to_owned();
    for mark in ["**", "`"] {
        // One left alone is part of the text, as in a file pattern.
        if line.matches(mark).count() % 2 == 0 {
            line = line.replace(mark, "");
        }
    }
    line
}

/// How long ago `then` was, or its date once that is easier to place.
pub fn age(then: Timestamp, now: Timestamp, zone: &TimeZone) -> String {
    let minutes = (now - then).as_mins();
    let date = then.to_zoned_datetime(zone.clone());
    match minutes {
        ..1 => "방금".into(),
        1..60 => format!("{minutes}분"),
        60..1440 => format!("{}시간", minutes / 60),
        1440..10080 => format!("{}일", minutes / 1440),
        _ => format!("{}월 {}일", date.month(), date.day()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::message::tests::message;
    use crate::domain::surface::tests::COMPARE;

    fn mail(event_kind: &str, body: &str) -> Mail {
        Mail::new(Message {
            event_kind: serde_json::from_value(event_kind.into()).unwrap(),
            ..message(body)
        })
    }

    #[test]
    fn what_is_approved_is_shown_as_it_was_sent() {
        let body = "# **지울까요?**\u{202e}\n```a2ui\n[]\n```";
        let mail = Mail::new(Message {
            approval_wanted: true,
            event_kind: Event::Result,
            ..message(body)
        });
        assert_eq!(mail.kind, Kind::Question);
        assert_eq!(mail.message.label(), "승인 요청");
        assert_eq!(mail.text, body.replace('\u{202e}', "‹U+202E›"));
        assert!(mail.heading.is_none() && mail.surface.is_none());
        assert_eq!(mail.title, "지울까요?‹U+202E›");
    }

    #[test]
    fn only_a_report_that_asks_nothing_is_a_notice() {
        let surface = format!("골라 주세요\n```a2ui\n{COMPARE}\n```");
        let broken = "끝\n```a2ui\n{}\n```";
        for (event_kind, body, kind) in [
            ("update", "기간을 정해 주세요", Kind::Question),
            ("failure", "배포가 실패했습니다", Kind::Question),
            ("result", "배포가 끝났습니다", Kind::Notice),
            ("release", "1.2.0을 냈습니다", Kind::Notice),
            ("result", &surface, Kind::Question),
            ("result", broken, Kind::Question),
        ] {
            assert_eq!(mail(event_kind, body).kind, kind, "{event_kind} {body}");
        }
    }

    #[test]
    fn a_reference_is_part_of_the_title_even_after_heading_marks() {
        for line in ["#42 확인해 주세요", "#배포", "####### 제목", "##", "#"] {
            let item = mail("update", line);
            assert_eq!(item.title, line);
            assert_eq!(item.heading.as_deref(), Some(line));
        }
        let item = mail("update", "## #42 확인해 주세요\r\n근거");
        assert_eq!(item.title, "#42 확인해 주세요");
        assert_eq!(item.text, "근거");
    }

    #[test]
    fn the_first_line_is_the_title() {
        let mail = mail("update", "## 배포할까요?\n\n테스트는 통과했습니다.");
        assert_eq!(mail.title, "배포할까요?");
        assert_eq!(mail.heading.as_deref(), Some("배포할까요?"));
        assert_eq!(mail.text, "테스트는 통과했습니다.");
    }

    #[test]
    fn a_title_leaves_out_marks_it_does_not_draw() {
        let title = |line: &str| mail("update", line).title;
        assert_eq!(title("**배포** `v1.2`를 할까요?"), "배포 v1.2를 할까요?");
        assert_eq!(title("src/**/*.rs를 고칠까요?"), "src/**/*.rs를 고칠까요?");
    }

    #[test]
    fn a_long_first_line_stays_in_the_text() {
        let longest = "가".repeat(MAX_HEADING);
        assert_eq!(mail("update", &longest).heading, Some(longest));
        let line = "가".repeat(MAX_HEADING + 1);
        let mail = mail("update", &line);
        assert_eq!(mail.heading, None);
        assert_eq!((mail.title, mail.text), (line.clone(), line));
    }

    #[test]
    fn a_message_without_text_is_named_after_its_surface() {
        let named = mail("update", &format!("```a2ui\n{COMPARE}\n```"));
        assert_eq!(named.title, "사진을 누르면 크게 볼 수 있습니다.");
        assert_eq!(named.heading, None);
        assert_eq!(mail("update", " ").title, "제목 없는 메일");
    }

    #[test]
    fn a_surface_that_cannot_be_read_says_why() {
        let mail = mail("update", "글\n```a2ui\n{}\n```");
        assert!(mail.unreadable.is_some() && mail.surface.is_none());
        assert_eq!(mail.title, "글");
    }

    #[test]
    fn tells_how_long_ago() {
        let then: Timestamp = "2026-12-16T15:30:00Z".parse().unwrap();
        let zone = TimeZone::fixed(jiff::tz::offset(9));
        for (seconds, expected) in [
            (-5, "방금"),
            (59, "방금"),
            (60, "1분"),
            (3_599, "59분"),
            (3_600, "1시간"),
            (86_399, "23시간"),
            (86_400, "1일"),
            (604_799, "6일"),
            (604_800, "12월 17일"),
        ] {
            let now = then + jiff::SignedDuration::from_secs(seconds);
            assert_eq!(age(then, now, &zone), expected, "{seconds}");
        }
    }

    #[test]
    fn a_borrowed_name_does_not_hide_where_an_answer_goes() {
        let sender = |label: &str, reply_to: Option<&str>| {
            Mail::new(Message {
                sender_label: label.into(),
                reply_to: reply_to.map(Into::into),
                ..message("q")
            })
            .sender()
        };
        assert_eq!(sender("search", Some("search")), "search");
        assert_eq!(mail("update", "q").machine(), "이 Mac");
        assert_eq!(sender("search", Some("search@vm")), "search");
        assert_eq!(sender("pager-box", Some("search")), "search (“pager-box”)");
        assert_eq!(sender("search", None), "“search”");
    }

    #[test]
    fn a_huge_line_does_not_become_a_huge_title() {
        let mail = Mail::new(message(&"가".repeat(5000)));
        assert_eq!(mail.title.chars().count(), 200);
        assert_eq!(mail.text.chars().count(), 5000);
    }
}
