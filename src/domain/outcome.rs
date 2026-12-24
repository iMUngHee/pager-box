//! What became of a mail the person is done with.

use std::time::Duration;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::domain::approval::Decision;
use crate::domain::message::Origin;

/// How long past mail is shown.
pub const KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Outcome {
    Answered {
        /// Names the answer, so that recording it again changes nothing.
        event: String,
        /// The answer as it was sent.
        body: String,
        /// What the message's surface held when a button of it answered.
        data: Option<Value>,
        /// The decision, when the person signed one.
        #[serde(default)]
        decision: Option<Decision>,
    },
    /// Closed without an answer.
    Acknowledged,
    /// Back in the inbox. A pager older than 0.11 lists it as read all the same.
    TakenBack,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(flatten)]
    pub origin: Origin,
    pub at: Timestamp,
    #[serde(flatten)]
    pub outcome: Outcome,
}
