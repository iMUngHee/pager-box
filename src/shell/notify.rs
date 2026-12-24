//! macOS notifications, and which mail each is about.

use gpui_kit::SystemNotification;

use crate::app::inbox::Announcement;
use crate::domain::message::Origin;

const TAG: &str = "mail";

/// The notification for `announcement`. macOS replaces one with the same tag,
/// so a mail has at most one.
pub fn notification(announcement: &Announcement) -> SystemNotification {
    let (tag, title, body) = match announcement {
        Announcement::Question {
            origin,
            from,
            title,
        } => (tag_of(origin), from.clone(), title.clone()),
        Announcement::Questions(count) => (
            TAG.to_owned(),
            "pager-box".to_owned(),
            format!("답할 메일 {count}개가 기다립니다"),
        ),
        Announcement::NotSent { origin, to, reason } => (
            tag_of(origin),
            format!("{to}에게 보내지 못했습니다"),
            reason.clone(),
        ),
        Announcement::NotAccepted { origin, to, reason } => (
            tag_of(origin),
            format!("{to}에게 보낸 결정이 인정되지 않았습니다"),
            reason.clone(),
        ),
    };
    SystemNotification {
        tag: tag.into(),
        title: title.into(),
        body: body.into(),
        actions: Vec::new(),
    }
}

pub fn tag_of(origin: &Origin) -> String {
    format!("{TAG}/{}/{}", origin.id, origin.store)
}

/// The mail the notification with `tag` is about, if it is about one.
pub fn origin_of(tag: &str) -> Option<Origin> {
    let (id, store) = tag.strip_prefix(TAG)?.strip_prefix('/')?.split_once('/')?;
    Some(Origin {
        store: store.to_owned(),
        id: id.parse().ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::message::tests::message;

    #[test]
    fn a_click_leads_back_to_the_mail() {
        let origin = message("q").origin;
        let question = notification(&Announcement::Question {
            origin: origin.clone(),
            from: "search".into(),
            title: "어느 쪽?".into(),
        });
        assert_eq!(origin_of(&question.tag), Some(origin.clone()));
        let failed = notification(&Announcement::NotSent {
            origin: origin.clone(),
            to: "search".into(),
            reason: "이유".into(),
        });
        assert_eq!(failed.tag, question.tag, "one notification for each mail");
        assert!(failed.title.contains("search"));
    }

    #[test]
    fn a_summary_is_about_no_single_mail() {
        let summary = notification(&Announcement::Questions(12));
        assert!(summary.body.contains("12개"));
        assert_eq!(origin_of(&summary.tag), None);
        assert_eq!(origin_of("other/1/a"), None);
    }
}
