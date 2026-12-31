//! Past mail: what pager keeps after the person is done with it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use jiff::Timestamp;

use crate::domain::message::{Message, Origin, Session};
use crate::domain::outcome::KEPT;
use crate::domain::triage::Mail;

/// A message as the list and the search need it. Unlike [`Mail`] it can be
/// built away from the main thread.
#[derive(Debug)]
pub struct Past {
    pub message: Message,
    pub title: String,
    pub sender: String,
    pub machine: String,
    /// What a search looks through.
    haystack: String,
}

impl Past {
    pub fn new(message: Message) -> Self {
        let mail = Mail::new(message);
        Self {
            sender: mail.sender(),
            machine: mail.machine().to_owned(),
            haystack: haystack(&mail),
            title: mail.title,
            message: mail.message,
        }
    }

    pub fn origin(&self) -> &Origin {
        &self.message.origin
    }
}

/// What to show of `listed`, which is oldest first: newest first, and without
/// what is older than [`KEPT`] and not `recorded`. Mail in `known` that is
/// still the same is not taken apart again.
pub fn recent(
    listed: Vec<Message>,
    recorded: &HashSet<Origin>,
    known: &HashMap<Origin, Arc<Past>>,
    now: Timestamp,
) -> Vec<Arc<Past>> {
    let shown =
        |message: &Message| message.created_at >= now - KEPT || recorded.contains(&message.origin);
    let messages = listed.into_iter().rev().filter(shown);
    messages
        .map(|message| match known.get(&message.origin) {
            Some(past) if past.message == message => past.clone(),
            _ => Arc::new(Past::new(message)),
        })
        .collect()
}

/// Puts the mail of each session together. `past` and each session are newest
/// first.
pub fn by_session(past: &[Arc<Past>]) -> Vec<(Session, Vec<Arc<Past>>)> {
    let mut places: HashMap<Session, usize> = HashMap::new();
    let mut sessions: Vec<(Session, Vec<Arc<Past>>)> = Vec::new();
    for mail in past {
        let session = mail.message.session();
        let place = *places.entry(session.clone()).or_insert_with(|| {
            sessions.push((session, Vec::new()));
            sessions.len() - 1
        });
        sessions[place].1.push(mail.clone());
    }
    sessions
}

/// What the person typed to find mail.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query(Vec<String>);

impl Query {
    pub fn new(typed: &str) -> Self {
        Self(
            typed
                .to_lowercase()
                .split_whitespace()
                .map(Into::into)
                .collect(),
        )
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn finds(&self, past: &Past) -> bool {
        self.is_in(&past.haystack)
    }

    pub fn finds_mail(&self, mail: &Mail) -> bool {
        self.is_in(&haystack(mail))
    }

    /// Whether every word is somewhere in `haystack`.
    fn is_in(&self, haystack: &str) -> bool {
        self.0.iter().all(|word| haystack.contains(word))
    }
}

/// The sender, the title and all text a person can read in `mail`.
fn haystack(mail: &Mail) -> String {
    let surface = mail.surface.as_ref();
    let texts = surface.map(|surface| surface.borrow().texts());
    let mut parts = vec![
        mail.message.label().to_owned(),
        mail.sender(),
        mail.title.clone(),
        mail.text.clone(),
    ];
    parts.extend(texts.unwrap_or_default());
    parts.join("\n").to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::message::tests::message;
    use crate::domain::surface::tests::COMPARE;

    fn past(id: i64, session: Option<&str>, body: &str) -> Arc<Past> {
        let mut message = message(body);
        message.id = id;
        message.origin.id = id;
        message.reply_session = session.map(Into::into);
        Arc::new(Past::new(message))
    }

    #[test]
    fn a_session_keeps_its_mail_together() {
        let mut remote = message("q");
        remote.src_peer = Some("vm".into());
        let listed = [
            past(5, Some("a"), "5"),
            past(4, Some("b"), "4"),
            past(3, Some("a"), "3"),
            Arc::new(Past::new(Message {
                reply_session: Some("a".into()),
                ..remote
            })),
            past(1, None, "1"),
        ];
        let sessions: Vec<Vec<String>> = by_session(&listed)
            .iter()
            .map(|(_, mails)| mails.iter().map(|mail| mail.title.clone()).collect())
            .collect();
        assert_eq!(sessions, [vec!["5", "3"], vec!["4"], vec!["q"], vec!["1"]]);
    }

    #[test]
    fn a_kind_is_searchable_before_and_after_answering() {
        for (kind, label) in [
            ("update", "진행"),
            ("failure", "실패"),
            ("result", "결과"),
            ("release", "반납"),
        ] {
            let mut item = message("#42 빌드");
            item.event_kind = serde_json::from_value(kind.into()).unwrap();
            let query = Query::new(&format!("{label} #42"));
            assert!(query.finds_mail(&Mail::new(item.clone())), "{kind}");
            assert!(query.finds(&Past::new(item)), "{kind}");
        }
    }

    #[test]
    fn finds_every_word_in_sender_title_text_or_parts() {
        let body = format!("배포할까요?\n\nStaging에서 확인했습니다.\n```a2ui\n{COMPARE}\n```");
        let mail = past(1, Some("a"), &body);
        for typed in ["WEDE", "배포", "staging 배포", "여백을 늘린", "시안 a", " "] {
            assert!(Query::new(typed).finds(&mail), "{typed}");
        }
        for typed in ["배포 취소", "a2ui", "surfaceId"] {
            assert!(!Query::new(typed).finds(&mail), "{typed}");
        }
        assert!(Query::new(" \n").is_empty());
    }

    #[test]
    fn leaves_out_old_mail_unless_it_was_finished_lately() {
        let now: Timestamp = "2026-12-23T06:00:00Z".parse().unwrap();
        let sent = |id, at: &str| {
            let mut message = past(id, None, "m").message.clone();
            message.read = true;
            message.created_at = at.parse().unwrap();
            message
        };
        let listed = [
            sent(1, "2026-11-01T00:00:00Z"),
            sent(2, "2026-11-02T00:00:00Z"),
            sent(3, "2026-11-24T00:00:00Z"),
        ];
        let recorded = HashSet::from([listed[0].origin.clone()]);
        let first = recent(listed.to_vec(), &recorded, &HashMap::new(), now);
        let ids: Vec<i64> = first.iter().map(|past| past.message.id).collect();
        assert_eq!(ids, [3, 1], "newest first");
        // The second was read since it was listed before.
        let mut unread = first[1].message.clone();
        unread.read = false;
        let known = [first[0].clone(), Arc::new(Past::new(unread))]
            .map(|past| (past.origin().clone(), past));
        let again = recent(listed.to_vec(), &recorded, &HashMap::from(known), now);
        assert!(Arc::ptr_eq(&first[0], &again[0]));
        assert!(again[1].message.read);
    }
}
