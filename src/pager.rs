//! The pager CLI, which is the app's only way to messages.

use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use serde::{Deserialize, Deserializer, Serialize};

/// The name sessions send to.
pub const INBOX_NAME: &str = "me";

/// pager waits up to 20 s for a busy database and 5 s to wake the recipient.
const TIME_LIMIT: Duration = Duration::from_secs(30);

/// What `pager send` exits with when `--expect-session` no longer holds the
/// name.
const HOLDER_CHANGED: i32 = 4;

/// Names one message in every store it passes through.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Origin {
    #[serde(rename = "origin_store")]
    pub store: String,
    #[serde(rename = "origin_id")]
    pub id: i64,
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
    pub event_kind: String,
    /// Where an answer goes, or `None` when nothing reaches the sender.
    pub reply_to: Option<String>,
    /// The session that sent the message, when an answer can reach it.
    pub reply_session: Option<String>,
    /// The machine the message came from, or `None` for this one.
    pub src_peer: Option<String>,
    pub body: String,
}

/// Names a session across machines.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Session {
    machine: Option<String>,
    name: String,
}

impl Message {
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
        Ok(Self {
            event,
            to,
            expect_session,
            body,
        })
    }
}

/// What became of an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sent {
    /// pager has it. The notes say when nothing will read it soon.
    Stored { notes: Vec<String> },
    /// Another session took over the sender's name, so nothing was stored.
    HolderChanged,
    /// pager stored nothing, for this reason.
    Refused(String),
    /// pager was stopped before it said.
    Unknown(String),
}

/// Runs pager as one person's inbox.
#[derive(Clone, Debug)]
pub struct Pager {
    program: PathBuf,
    session: String,
    time_limit: Duration,
}

struct Finished {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Pager {
    /// The pager this machine has, for the inbox session `PAGER_BOX_SESSION`
    /// names, `pager-box` by default.
    pub fn from_env() -> Self {
        // An app opened from Finder does not get the shell's PATH.
        let installed = std::env::home_dir()
            .map(|home| home.join(".local/bin/pager"))
            .filter(|path| path.is_file());
        Self {
            program: installed.unwrap_or_else(|| "pager".into()),
            session: std::env::var("PAGER_BOX_SESSION").unwrap_or_else(|_| "pager-box".into()),
            time_limit: TIME_LIMIT,
        }
    }

    /// The session whose inbox this is.
    pub fn session(&self) -> &str {
        &self.session
    }

    /// Makes this inbox the one [`INBOX_NAME`] reaches. Repeating it keeps
    /// the inbox among the sessions `pager who` lists.
    pub fn register(&self, root: &Path) -> Result<()> {
        let root = root.to_str().context("홈 폴더 경로를 읽을 수 없습니다")?;
        let session = &self.session;
        self.run(&[
            "attach",
            "--session",
            session,
            "--tool",
            "human",
            "--root",
            root,
        ])?;
        self.run(&["alias", INBOX_NAME, "--session", session])?;
        Ok(())
    }

    /// The messages in the inbox that are not read yet, oldest first.
    pub fn list(&self) -> Result<Vec<Message>> {
        self.listed(&["ls", "--waiting", "--json", "--session", &self.session])
    }

    /// Every message in the inbox, oldest first.
    pub fn list_all(&self) -> Result<Vec<Message>> {
        self.listed(&["ls", "--json", "--session", &self.session])
    }

    fn listed(&self, args: &[&str]) -> Result<Vec<Message>> {
        let output = self.run(args)?;
        serde_json::from_slice(&output).context("pager ls printed something unexpected")
    }

    /// Reading a message again changes nothing.
    pub fn mark_read(&self, ids: &[i64]) -> Result<()> {
        let ids: Vec<String> = ids.iter().map(ToString::to_string).collect();
        let mut args = vec!["read"];
        args.extend(ids.iter().map(String::as_str));
        args.extend(["--session", &self.session]);
        self.run(&args)?;
        Ok(())
    }

    pub fn send(&self, reply: &Reply) -> Sent {
        #[derive(Deserialize)]
        struct Stored {
            notes: Vec<String>,
        }

        let finished = match self.finish(&send_args(&self.session, reply)) {
            Ok(Some(finished)) => finished,
            Ok(None) => return Sent::Unknown(self.timed_out()),
            Err(error) => return Sent::Refused(format!("{error:#}")),
        };
        // pager prints the message once it is stored, even when it then fails.
        if let Ok(stored) = serde_json::from_slice::<Stored>(&finished.stdout) {
            return Sent::Stored {
                notes: stored.notes,
            };
        }
        let said = reason(&finished.stderr);
        match finished.status.code() {
            Some(HOLDER_CHANGED) => Sent::HolderChanged,
            Some(0) | None => Sent::Unknown(said),
            Some(_) => Sent::Refused(said),
        }
    }

    fn run(&self, args: &[&str]) -> Result<Vec<u8>> {
        let finished = self
            .finish(args)?
            .ok_or_else(|| anyhow!(self.timed_out()))?;
        if !finished.status.success() {
            bail!(reason(&finished.stderr));
        }
        Ok(finished.stdout)
    }

    fn timed_out(&self) -> String {
        format!(
            "pager가 {}초 안에 답하지 않았습니다",
            self.time_limit.as_secs()
        )
    }

    /// Runs pager to its end, or stops it at the time limit and returns `None`.
    fn finish(&self, args: &[&str]) -> Result<Option<Finished>> {
        let deadline = Instant::now() + self.time_limit;
        let mut child = Command::new(&self.program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| match error.kind() {
                ErrorKind::NotFound => {
                    anyhow!("pager를 찾을 수 없습니다. 설치한 뒤 앱을 다시 여세요")
                }
                _ => anyhow!("{} 실행 실패: {error}", self.program.display()),
            })?;
        // Read while it runs: a full pipe would keep it from ever ending.
        let stdout = drain(child.stdout.take());
        let stderr = drain(child.stderr.take());
        let left = || deadline.saturating_duration_since(Instant::now());
        // Not `wait` first: a process pager started may hold the pipes open.
        let output = stdout
            .recv_timeout(left())
            .and_then(|stdout| Ok((stdout, stderr.recv_timeout(left())?)));
        let status = loop {
            match child.try_wait()? {
                Some(status) => break Some(status),
                None if left().is_zero() => break None,
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        };
        match (output, status) {
            (Ok((stdout, stderr)), Some(status)) => Ok(Some(Finished {
                status,
                stdout,
                stderr,
            })),
            _ => {
                // Fails only when it ended meanwhile.
                let _ = child.kill();
                child.wait()?;
                Ok(None)
            }
        }
    }
}

/// Reads `pipe` to its end on a thread of its own.
fn drain(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut output = Vec::new();
        if let Some(mut pipe) = pipe {
            // What was read before an error is still what pager printed.
            let _ = pipe.read_to_end(&mut output);
        }
        // Fails only when nobody waits for the output any more.
        let _ = sender.send(output);
    });
    receiver
}

fn send_args<'a>(session: &'a str, reply: &'a Reply) -> Vec<&'a str> {
    let mut args = vec![
        "send",
        "--human",
        "--json",
        "--session",
        session,
        "--event",
        &reply.event,
    ];
    if let Some(holder) = &reply.expect_session {
        args.extend(["--expect-session", holder]);
    }
    // Whoever holds a name chose it, so it can look like an option too.
    args.extend(["--", &reply.to, &reply.body]);
    args
}

/// Why pager failed, from what it printed for a terminal.
fn reason(stderr: &[u8]) -> String {
    let said = String::from_utf8_lossy(stderr);
    let said = said.trim();
    // SQLite's words, which pager passes on.
    if said.contains("database is locked") {
        return "다른 프로그램이 pager 저장소를 쓰고 있습니다".into();
    }
    said.strip_prefix("pager: ").unwrap_or(said).to_owned()
}

#[cfg(test)]
pub mod tests {
    use std::os::unix::fs::PermissionsExt as _;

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
            event_kind: "update".into(),
            reply_to: Some("wede".into()),
            reply_session: Some("s1".into()),
            src_peer: None,
            body: body.into(),
        }
    }

    pub fn reply(body: &str) -> Reply {
        Reply::new(&message("q"), "e1".into(), body.into()).unwrap()
    }

    /// A pager whose program is `script`, kept in the returned folder.
    pub fn fake(script: &str) -> (tempfile::TempDir, Pager) {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("pager");
        std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let pager = Pager {
            program,
            session: "s".into(),
            time_limit: Duration::from_secs(10),
        };
        (dir, pager)
    }

    #[test]
    fn a_failure_is_told_in_the_words_of_the_app() {
        let locked = b"pager: store: database is locked (5) (SQLITE_BUSY)\n";
        assert_eq!(
            reason(locked),
            "다른 프로그램이 pager 저장소를 쓰고 있습니다"
        );
        assert_eq!(reason(b"pager: body is too long\n"), "body is too long");
        assert_eq!(reason(b"other\n"), "other");

        let missing = Pager {
            program: "/nonexistent/pager".into(),
            session: "s".into(),
            time_limit: TIME_LIMIT,
        };
        let error = missing.list().unwrap_err().to_string();
        assert!(error.contains("찾을 수 없습니다"), "{error}");
    }

    #[test]
    fn a_local_answer_checks_who_holds_the_name() {
        assert_eq!(
            send_args("me-session", &reply("--yes")),
            [
                "send",
                "--human",
                "--json",
                "--session",
                "me-session",
                "--event",
                "e1",
                "--expect-session",
                "s1",
                "--",
                "wede",
                "--yes",
            ]
        );
    }

    #[test]
    fn a_name_like_an_option_stays_a_name() {
        let odd = Message {
            reply_to: Some("--label=x".into()),
            ..message("q")
        };
        let reply = Reply::new(&odd, "e1".into(), "ok".into()).unwrap();
        assert!(send_args("s", &reply).ends_with(&["--", "--label=x", "ok"]));
    }

    #[test]
    fn a_remote_answer_leaves_the_check_to_the_other_machine() {
        let remote = Message {
            reply_to: Some("wede@vm".into()),
            src_peer: Some("vm".into()),
            ..message("q")
        };
        let reply = Reply::new(&remote, "e1".into(), "ok".into()).unwrap();
        assert!(!send_args("s", &reply).contains(&"--expect-session"));
    }

    #[test]
    fn a_sender_nothing_reaches_cannot_be_answered() {
        let deaf = Message {
            reply_to: None,
            ..message("q")
        };
        assert!(Reply::new(&deaf, "e1".into(), "ok".into()).is_err());
    }

    #[test]
    fn lists_only_what_is_not_read() {
        let (_dir, pager) = fake("echo \"$*\" >&2; exit 1");
        let asked = pager.list().unwrap_err().to_string();
        assert_eq!(asked, "ls --waiting --json --session s");
        let asked = pager.list_all().unwrap_err().to_string();
        assert_eq!(asked, "ls --json --session s");
        let asked = pager.mark_read(&[3, 5]).unwrap_err().to_string();
        assert_eq!(asked, "read 3 5 --session s");
    }

    #[test]
    fn tells_what_nobody_read_yet() {
        for (state, read) in [
            ("waiting", false),
            ("expired", false),
            ("seen", true),
            ("delivered", true),
        ] {
            let (_dir, pager) = fake(&format!(
                r#"echo '[{{"id":1,"origin_store":"o","origin_id":9,"sender_label":"a","created_at":"2026-12-23T06:48:31.413Z","state":"{state}","event_kind":"result","src_peer":null,"reply_to":null,"reply_session":null,"body":""}}]'"#
            ));
            assert_eq!(pager.list_all().unwrap()[0].read, read, "{state}");
        }
    }

    #[test]
    fn reads_a_listing_larger_than_a_pipe() {
        let (_dir, pager) = fake(
            r#"printf '[{"id":1,"origin_store":"o","origin_id":9,"alias":"me","sender_label":"a","created_at":"2026-12-23T06:48:31.413Z","state":"waiting","event_kind":"result","src_peer":null,"reply_to":null,"reply_session":null,"body":"'
head -c 1000000 /dev/zero | tr '\0' x
printf '"}]'"#,
        );
        let listed = pager.list().unwrap();
        assert_eq!(listed[0].body.len(), 1_000_000);
        assert_eq!(listed[0].origin.id, 9);
        assert_eq!(listed[0].event_kind, "result");
        assert_eq!(listed[0].created_at.to_string(), "2026-12-23T06:48:31.413Z");
    }

    #[test]
    fn an_answer_is_stored_once_pager_printed_it() {
        let gone = r#"echo '{"id":2,"to":"a","existing":false,"notes":["a is gone"]}'"#;
        let notes = vec!["a is gone".to_owned()];
        for script in [gone.to_owned(), format!("{gone}; exit 1")] {
            let (_dir, pager) = fake(&script);
            let notes = notes.clone();
            assert_eq!(pager.send(&reply("ok")), Sent::Stored { notes });
        }
    }

    #[test]
    fn an_answer_pager_did_not_store_says_why() {
        for (script, expected) in [
            ("exit 4", Sent::HolderChanged),
            (
                "echo too long >&2; exit 1",
                Sent::Refused("too long".into()),
            ),
            ("kill -9 $$", Sent::Unknown(String::new())),
            ("exit 0", Sent::Unknown(String::new())),
        ] {
            let (_dir, pager) = fake(script);
            assert_eq!(pager.send(&reply("ok")), expected, "{script}");
        }
        let missing = Pager {
            program: "/no/such/pager".into(),
            ..fake("").1
        };
        assert!(matches!(missing.send(&reply("ok")), Sent::Refused(_)));
    }

    #[test]
    fn stops_a_pager_that_hangs() {
        for script in [
            "exec sleep 60",
            "sleep 60 & exit 0",
            "exec >&- 2>&-; sleep 60",
        ] {
            let (_dir, mut pager) = fake(script);
            pager.time_limit = Duration::from_millis(300);
            let start = Instant::now();
            assert!(
                matches!(pager.send(&reply("ok")), Sent::Unknown(_)),
                "{script}"
            );
            assert!(pager.list().is_err(), "{script}");
            assert!(start.elapsed() < Duration::from_secs(5), "{script}");
        }
    }

    #[test]
    fn registers_the_name_for_this_session() {
        let (dir, pager) = fake(r#"echo "$*" >> "$(dirname "$0")/calls""#);
        pager.register(Path::new("/home")).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("calls")).unwrap(),
            "attach --session s --tool human --root /home\nalias me --session s\n"
        );
    }
}
