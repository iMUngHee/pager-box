//! What became of each finished mail, kept on disk while past mail is shown.
//!
//! pager keeps the mail and the answers, but not which answer belongs to which
//! mail, nor what was chosen in a message.

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context as _, Result};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::files;
use crate::pager::Origin;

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
    },
    /// Closed without an answer.
    Acknowledged,
    /// Back in the inbox, although pager lists it as read.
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

pub struct Record {
    path: PathBuf,
    /// The entries of each mail, oldest first.
    entries: HashMap<Origin, Vec<Entry>>,
}

impl Record {
    /// Reads the record at `path`. When part of it cannot be read, the file is
    /// moved aside, the rest is kept, and the returned text says so.
    pub fn open(path: PathBuf, now: Timestamp) -> (Self, Option<String>) {
        let mut this = Self {
            path,
            entries: HashMap::new(),
        };
        let lost = match fs::read(&this.path) {
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => Some(error.to_string()),
            Ok(bytes) => this.read(&bytes),
        };
        let problem = lost.map(|lost| {
            let kept = files::move_aside(&this.path);
            // The next change writes the whole record again.
            let rewritten = this.rewrite().err();
            let failed = rewritten.map(|error| format!(" {error:#}"));
            format!(
                "지난 메일의 답 기록을 일부 읽지 못했습니다({lost}). {kept}.{}",
                failed.unwrap_or_default()
            )
        });
        let pruned = this.prune(now).err().map(|error| format!("{error:#}"));
        (this, problem.or(pruned))
    }

    /// Takes the lines it can read, and returns why it could not read others.
    fn read(&mut self, bytes: &[u8]) -> Option<String> {
        let mut lost = None;
        for line in bytes.split(|byte| *byte == b'\n') {
            if line.is_empty() {
                continue;
            }
            match serde_json::from_slice::<Entry>(line) {
                Ok(entry) => self.keep(entry),
                Err(_) => lost = Some(files::MALFORMED.to_owned()),
            }
        }
        lost
    }

    fn keep(&mut self, entry: Entry) {
        let entries = self.entries.entry(entry.origin.clone()).or_default();
        entries.push(entry);
    }

    /// What became of the mail `origin`, oldest first.
    pub fn of(&self, origin: &Origin) -> &[Entry] {
        self.entries.get(origin).map_or(&[], Vec::as_slice)
    }

    /// Every mail with an entry.
    pub fn origins(&self) -> HashSet<Origin> {
        self.entries.keys().cloned().collect()
    }

    pub fn is_taken_back(&self, origin: &Origin) -> bool {
        is_open(self.of(origin))
    }

    pub fn has_taken_back(&self) -> bool {
        self.entries.values().any(|entries| is_open(entries))
    }

    /// Adds `entries` in one write. They count until the app ends even when
    /// this fails.
    pub fn add(&mut self, entries: impl IntoIterator<Item = Entry>) -> Result<()> {
        // A line break comes before each line, so that one cut short by a crash
        // does not damage the one after it.
        let mut lines = Vec::new();
        for entry in entries {
            if let Outcome::Answered { event, .. } = &entry.outcome
                && self.has_answer(&entry.origin, event)
            {
                continue;
            }
            lines.push(b'\n');
            serde_json::to_writer(&mut lines, &entry)?;
            self.keep(entry);
        }
        if lines.is_empty() {
            return Ok(());
        }
        let append = || -> std::io::Result<()> {
            if let Some(folder) = self.path.parent() {
                fs::create_dir_all(folder)?;
            }
            let mut file = OpenOptions::new()
                .append(true)
                .create(true)
                .mode(files::PRIVATE)
                .open(&self.path)?;
            file.write_all(&lines)?;
            file.sync_all()
        };
        append().with_context(|| format!("{}에 쓰지 못했습니다", self.path.display()))
    }

    fn has_answer(&self, origin: &Origin, event: &str) -> bool {
        let named = |entry: &Entry| matches!(&entry.outcome, Outcome::Answered { event: other, .. } if other == event);
        self.of(origin).iter().any(named)
    }

    /// Deletes what is older than [`KEPT`], except for mail that is open again.
    pub fn prune(&mut self, now: Timestamp) -> Result<()> {
        let is_old = |at: Timestamp| now.duration_since(at).unsigned_abs() > KEPT && at < now;
        let count = |entries: &HashMap<Origin, Vec<Entry>>| -> usize {
            entries.values().map(Vec::len).sum()
        };
        let before = count(&self.entries);
        self.entries.retain(|_, entries| {
            if !is_open(entries) {
                entries.retain(|entry| !is_old(entry.at));
            }
            !entries.is_empty()
        });
        // The copy of a damaged file holds answers too.
        let aside = files::aside(&self.path);
        let written = fs::metadata(&aside).and_then(|file| file.modified());
        if let Ok(written) = written
            && Timestamp::try_from(written).is_ok_and(is_old)
        {
            fs::remove_file(&aside)
                .with_context(|| format!("{}을 지우지 못했습니다", aside.display()))?;
        }
        if count(&self.entries) == before {
            return Ok(());
        }
        self.rewrite()
    }

    fn rewrite(&self) -> Result<()> {
        let mut bytes = Vec::new();
        for entry in self.entries.values().flatten() {
            bytes.push(b'\n');
            serde_json::to_writer(&mut bytes, entry)?;
        }
        files::replace(&self.path, &bytes)
            .with_context(|| format!("{}에 쓰지 못했습니다", self.path.display()))
    }
}

fn is_open(entries: &[Entry]) -> bool {
    entries
        .last()
        .is_some_and(|entry| entry.outcome == Outcome::TakenBack)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use serde_json::json;

    use super::*;

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    fn now() -> Timestamp {
        "2026-12-23T06:00:00Z".parse().unwrap()
    }

    fn entry(id: i64, days: u32, outcome: Outcome) -> Entry {
        Entry {
            origin: Origin {
                store: "o".into(),
                id,
            },
            at: now() - DAY * days,
            outcome,
        }
    }

    fn answered(event: &str) -> Outcome {
        Outcome::Answered {
            event: event.into(),
            body: "B 선택\n\n여백 때문에".into(),
            data: Some(json!({"pick": ["b"]})),
        }
    }

    fn open(path: &std::path::Path) -> Record {
        let (record, problem) = Record::open(path.into(), now());
        assert_eq!(problem, None);
        record
    }

    #[test]
    fn a_restart_finds_what_became_of_a_mail() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new/record.jsonl");
        let mut record = open(&path);
        let (sent, done) = (
            entry(1, 0, answered("e")),
            entry(2, 0, Outcome::Acknowledged),
        );
        record.add([sent.clone()]).unwrap();
        record.add([sent.clone()]).unwrap();
        record.add([done.clone()]).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        let read = open(&path);
        assert_eq!(read.of(&sent.origin), [sent], "recorded once");
        assert_eq!(read.of(&done.origin), [done]);
        assert!(!read.has_taken_back());
    }

    #[test]
    fn the_last_entry_tells_whether_a_mail_is_open_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("record.jsonl");
        let mut record = open(&path);
        let origin = entry(1, 0, Outcome::TakenBack).origin;
        for (outcome, is_open) in [
            (answered("one"), false),
            (Outcome::TakenBack, true),
            (answered("two"), false),
        ] {
            record.add([entry(1, 0, outcome)]).unwrap();
            assert_eq!(record.is_taken_back(&origin), is_open);
            assert_eq!(open(&path).has_taken_back(), is_open);
        }
        assert_eq!(open(&path).of(&origin).len(), 3, "both answers are kept");
    }

    #[test]
    fn deletes_what_is_old_unless_the_mail_is_open_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("record.jsonl");
        let mut record = open(&path);
        record.add([entry(1, 31, answered("old"))]).unwrap();
        record.add([entry(2, 29, answered("kept"))]).unwrap();
        record.add([entry(3, 40, answered("again"))]).unwrap();
        record.add([entry(3, 39, Outcome::TakenBack)]).unwrap();
        let aside = dir.path().join("record.damaged.jsonl");
        fs::write(&aside, "half").unwrap();
        fs::File::open(&aside)
            .unwrap()
            .set_modified((now() - DAY * 31).try_into().unwrap())
            .unwrap();

        let read = open(&path);
        let count = |id| read.of(&entry(id, 0, Outcome::TakenBack).origin).len();
        assert_eq!([count(1), count(2), count(3)], [0, 1, 2]);
        let kept = [2, 3].map(|id| entry(id, 0, Outcome::TakenBack).origin);
        assert_eq!(read.origins(), HashSet::from(kept));
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("old") && text.contains("kept"));
        assert!(!aside.exists());
    }

    #[test]
    fn says_when_it_cannot_be_read_at_all() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("record.jsonl");
        assert_eq!(
            Record::open(path.clone(), now()).1,
            None,
            "there is none yet"
        );
        fs::create_dir(&path).unwrap();
        assert!(Record::open(path, now()).1.is_some());
    }

    #[test]
    fn a_damaged_line_costs_only_itself() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("record.jsonl");
        open(&path).add([entry(1, 0, answered("a"))]).unwrap();
        let whole = fs::read_to_string(&path).unwrap();
        // A crash cut the second line short, and the app then went on.
        fs::write(&path, format!("{whole}\n{{\"origin_st")).unwrap();
        let mut record = Record {
            path: path.clone(),
            entries: HashMap::new(),
        };
        record.add([entry(2, 0, answered("b"))]).unwrap();
        // The copy is kept from now on, however old the record is.
        fs::File::open(&path)
            .unwrap()
            .set_modified((now() - DAY * 31).try_into().unwrap())
            .unwrap();

        let (read, problem) = Record::open(path.clone(), now());
        assert!(problem.unwrap().contains("record.damaged.jsonl"));
        for id in [1, 2] {
            assert_eq!(read.of(&entry(id, 0, Outcome::TakenBack).origin).len(), 1);
        }
        assert!(dir.path().join("record.damaged.jsonl").exists());
        assert_eq!(Record::open(path, now()).1, None, "it is whole again");
    }

    #[test]
    fn a_file_that_cannot_be_written_says_so_and_still_counts() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("file"), "").unwrap();
        let (mut record, _) = Record::open(dir.path().join("file/record.jsonl"), now());
        let sent = entry(1, 0, answered("e"));
        assert!(record.add([sent.clone()]).is_err());
        assert_eq!(record.of(&sent.origin), std::slice::from_ref(&sent));
    }
}
