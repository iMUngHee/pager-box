//! Answers on their way out, kept on disk so that each arrives exactly once.

use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::domain::message::{Origin, Reply};
use crate::store::files;

/// An answer that is not finished: pager may or may not have it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outgoing {
    pub origin: Origin,
    /// The answered message's ID in this machine's store.
    pub message: i64,
    pub reply: Reply,
    /// What the message's surface held when a button of it answered.
    #[serde(default)]
    pub data: Option<Value>,
    /// Whether pager has the answer, so that only marking the message as read
    /// is left.
    pub stored: bool,
}

pub struct Outbox {
    path: PathBuf,
    outgoing: Vec<Outgoing>,
}

impl Outbox {
    /// Reads the outbox at `path`. One that cannot be read is moved aside, and
    /// the returned text says so.
    pub fn open(path: PathBuf) -> (Self, Option<String>) {
        let read = match fs::read(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error.to_string()),
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| files::MALFORMED.to_owned()),
        };
        let (outgoing, problem) = match read {
            Ok(outgoing) => (outgoing, None),
            Err(error) => {
                let kept = files::move_aside(&path);
                let problem = format!("보내던 답 기록을 읽지 못했습니다({error}). {kept}.");
                (Vec::new(), Some(problem))
            }
        };
        (Self { path, outgoing }, problem)
    }

    pub fn outgoing(&self) -> &[Outgoing] {
        &self.outgoing
    }

    pub fn get(&self, origin: &Origin) -> Option<&Outgoing> {
        self.outgoing.iter().find(|out| out.origin == *origin)
    }

    /// Records an answer. It must not be sent when this fails.
    pub fn add(&mut self, outgoing: Outgoing) -> Result<()> {
        self.outgoing.push(outgoing);
        self.save().inspect_err(|_| {
            self.outgoing.pop();
        })
    }

    /// Records that pager has the answer to `origin`. When this fails, a
    /// restart sends the same answer again, which pager stores once.
    pub fn stored(&mut self, origin: &Origin) -> Result<()> {
        for out in &mut self.outgoing {
            out.stored |= out.origin == *origin;
        }
        self.save()
    }

    pub fn remove(&mut self, origin: &Origin) -> Result<()> {
        self.outgoing.retain(|out| out.origin != *origin);
        self.save()
    }

    fn save(&self) -> Result<()> {
        files::replace(&self.path, &serde_json::to_vec(&self.outgoing)?)
            .with_context(|| format!("{}에 쓰지 못했습니다", self.path.display()))
    }
}

#[cfg(test)]
pub mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;
    use crate::domain::message::tests::{message, reply};

    pub fn outgoing(stored: bool) -> Outgoing {
        Outgoing {
            origin: message("q").origin,
            message: 7,
            reply: reply("네"),
            data: None,
            stored,
        }
    }

    #[test]
    fn a_restart_finds_what_was_not_finished() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new/outbox.json");
        let read = || {
            let (outbox, problem) = Outbox::open(path.clone());
            assert_eq!(problem, None);
            outbox.outgoing
        };
        let (mut outbox, _) = Outbox::open(path.clone());
        outbox.add(outgoing(false)).unwrap();
        assert_eq!(read(), [outgoing(false)]);
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        let mut other = outgoing(false);
        other.origin.id = 8;
        outbox.add(other.clone()).unwrap();
        outbox.stored(&message("q").origin).unwrap();
        assert_eq!(read(), [outgoing(true), other.clone()]);
        outbox.remove(&message("q").origin).unwrap();
        assert_eq!(read(), [other]);
    }

    #[test]
    fn reads_an_answer_an_earlier_version_left() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("outbox.json");
        let mut left = serde_json::to_value([outgoing(true)]).unwrap();
        left[0].as_object_mut().unwrap().remove("data");
        fs::write(&path, left.to_string()).unwrap();
        assert_eq!(Outbox::open(path).0.outgoing(), [outgoing(true)]);
    }

    #[test]
    fn an_answer_that_cannot_be_recorded_is_not_kept() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("file"), "").unwrap();
        let (mut outbox, _) = Outbox::open(dir.path().join("file/outbox.json"));
        assert!(outbox.add(outgoing(false)).is_err());
        assert_eq!(outbox.get(&message("q").origin), None);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_taken_for_an_empty_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("outbox.json");
        fs::create_dir(&path).unwrap();
        assert!(Outbox::open(path).1.is_some());
    }

    #[test]
    fn a_damaged_file_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("outbox.json");
        fs::write(&path, "half").unwrap();
        let (outbox, problem) = Outbox::open(path.clone());
        assert!(outbox.outgoing().is_empty());
        assert!(problem.unwrap().contains("outbox.damaged.json"));
        assert!(!path.exists());
        let aside = dir.path().join("outbox.damaged.json");
        assert_eq!(fs::read_to_string(aside).unwrap(), "half");
    }
}
