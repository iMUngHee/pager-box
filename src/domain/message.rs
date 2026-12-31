//! A message as pager hands it over, and an answer to it.

use anyhow::{Context as _, Result};
use serde::{Deserialize, Deserializer, Serialize};

use crate::domain::approval::{self, Signed};

/// The name sessions send to.
pub const INBOX_NAME: &str = "me";

/// Names one message in every store it passes through.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Origin {
    #[serde(rename = "origin_store")]
    pub store: String,
    #[serde(rename = "origin_id")]
    pub id: i64,
}

/// The sender's label, independent of whether this inbox expects an answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Event {
    Update,
    Result,
    Failure,
    Release,
    #[default]
    #[serde(other)]
    Other,
}

impl Event {
    pub fn label(self) -> &'static str {
        match self {
            Self::Update => "진행",
            Self::Result => "결과",
            Self::Failure => "실패",
            Self::Release => "반납",
            Self::Other => "기타",
        }
    }
}

/// One message as `pager ls --json` prints it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Message {
    pub id: i64,
    #[serde(flatten)]
    pub origin: Origin,
    pub sender_label: String,
    pub created_at: jiff::Timestamp,
    /// Whether someone is done with it.
    #[serde(rename = "state", deserialize_with = "is_read")]
    pub read: bool,
    /// What the sender says this is: `update` unless it chose another.
    #[serde(default)]
    pub event_kind: Event,
    /// Where an answer goes, or `None` when nothing reaches the sender.
    pub reply_to: Option<String>,
    /// The session that sent the message, when an answer can reach it.
    pub reply_session: Option<String>,
    /// The machine the message came from, or `None` for this one.
    pub src_peer: Option<String>,
    /// Whether the sender asks for a signed answer. A pager older than 0.14
    /// does not say.
    #[serde(default)]
    pub approval_wanted: bool,
    pub body: String,
}

/// Names a session across machines.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Session {
    machine: Option<String>,
    name: String,
}

impl Message {
    /// A request for a signature takes precedence over the sender's label.
    pub fn label(&self) -> &'static str {
        if self.approval_wanted {
            "승인 요청"
        } else {
            self.event_kind.label()
        }
    }

    /// The session that sent it. One no answer can reach is told apart by what
    /// it called itself.
    pub fn session(&self) -> Session {
        let name = self.reply_session.as_ref();
        Session {
            machine: self.src_peer.clone(),
            name: name.unwrap_or(&self.sender_label).clone(),
        }
    }
}

/// pager also has words for a message nobody read: `waiting` and `expired`.
fn is_read<'de, D: Deserializer<'de>>(state: D) -> Result<bool, D::Error> {
    let state = String::deserialize(state)?;
    Ok(matches!(state.as_str(), "seen" | "delivered"))
}

/// An answer with everything pager needs to store it. pager stores a repeated
/// one once, as long as nothing in it changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    pub event: String,
    pub to: String,
    pub expect_session: Option<String>,
    pub body: String,
    /// The question that asked for approval, when this answers one.
    #[serde(default)]
    pub question: Option<Origin>,
    /// The person's decision on it, unless they only wrote something.
    #[serde(default)]
    pub signed: Option<Signed>,
}

impl Reply {
    pub fn new(message: &Message, event: String, body: String) -> Result<Self> {
        let to = message
            .reply_to
            .clone()
            .context("답장이 닿을 곳이 없습니다")?;
        // Only the other machine knows who holds a name there, so pager
        // refuses the check for a remote address.
        let expect_session = match message.src_peer {
            None => message.reply_session.clone(),
            Some(_) => None,
        };
        let question = message.approval_wanted.then(|| message.origin.clone());
        Ok(Self {
            event,
            to,
            expect_session,
            body: match question {
                Some(_) => approval::plain(&body),
                None => body,
            },
            question,
            signed: None,
        })
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn message(body: &str) -> Message {
        Message {
            id: 7,
            origin: Origin {
                store: "here".into(),
                id: 7,
            },
            sender_label: "wede".into(),
            created_at: jiff::Timestamp::UNIX_EPOCH,
            read: false,
            event_kind: Event::Update,
            reply_to: Some("wede".into()),
            reply_session: Some("s1".into()),
            src_peer: None,
            approval_wanted: false,
            body: body.into(),
        }
    }

    #[test]
    fn an_unfamiliar_or_missing_event_keeps_the_message_readable() {
        let mut row = serde_json::json!({
            "id": 1, "origin_store": "local", "origin_id": 1, "sender_label": "build",
            "created_at": "2026-01-01T00:00:00Z", "state": "waiting", "body": "Hello"
        });
        for kind in [None, Some("future"), Some("result")] {
            if let Some(kind) = kind {
                row["event_kind"] = kind.into();
            }
            let item: Message = serde_json::from_value(row.clone()).unwrap();
            assert_eq!(item.body, "Hello");
            assert_eq!(
                item.label(),
                if kind == Some("result") {
                    "결과"
                } else {
                    "기타"
                }
            );
        }
    }

    pub fn reply(body: &str) -> Reply {
        Reply::new(&message("q"), "e1".into(), body.into()).unwrap()
    }
}
