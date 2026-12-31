//! The pager CLI, which is the app's only way to messages.

use std::borrow::Cow;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use serde::Deserialize;

use crate::domain::approval::Verdict;
use crate::domain::message::{INBOX_NAME, Message, Origin, Reply};

/// pager waits up to 20 s for a busy database and 5 s to wake the recipient.
const TIME_LIMIT: Duration = Duration::from_secs(30);

/// How long one wait for new mail lasts. Each listing after it also shows what
/// is not new mail, such as mail that was read elsewhere.
const WAIT: Duration = Duration::from_secs(60);

/// What `pager send` exits with when `--expect-session` no longer holds the
/// name.
const HOLDER_CHANGED: i32 = 4;

/// What became of an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sent {
    /// pager has it. The notes say when nothing will read it soon.
    Stored {
        notes: Vec<String>,
        /// What a signed answer is worth.
        verdict: Option<Verdict>,
    },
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

/// What ended a wait for new mail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waited {
    NewMail,
    /// Nothing came for a minute.
    Nothing,
    /// This pager cannot wait, or it stopped early.
    Unable,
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

    /// Makes messages unread again. pager 0.11 and later can.
    pub fn mark_unread(&self, ids: &[i64]) -> Result<()> {
        let ids: Vec<String> = ids.iter().map(ToString::to_string).collect();
        let mut args = vec!["read", "--undo"];
        args.extend(ids.iter().map(String::as_str));
        args.extend(["--session", &self.session]);
        self.run(&args)?;
        Ok(())
    }

    /// Blocks until unread mail with an id above `after` is there. pager 0.12
    /// and later can.
    pub fn wait_for_mail(&self, after: i64) -> Waited {
        let (after, seconds) = (after.to_string(), format!("{}s", WAIT.as_secs()));
        let args = [
            "wait",
            "--after",
            &after,
            "--timeout",
            &seconds,
            "--session",
            &self.session,
        ];
        // pager stops when its input closes, so it never outlives the app.
        let finished = self.finish(&args, Stdio::piped(), WAIT + self.time_limit);
        match finished {
            Ok(Some(finished)) if finished.status.success() => match &*finished.stdout {
                b"ready\n" => Waited::NewMail,
                b"timeout\n" => Waited::Nothing,
                _ => Waited::Unable,
            },
            _ => Waited::Unable,
        }
    }

    /// What pager says about the keys whose approvals count on this machine.
    /// Fails when there are none. pager 0.14 and later can.
    pub fn approval_keys(&self) -> Result<String> {
        let output = self.run(&["approval"])?;
        Ok(String::from_utf8_lossy(&output).into_owned())
    }

    pub fn send(&self, reply: &Reply) -> Sent {
        #[derive(Deserialize)]
        struct Stored {
            notes: Vec<String>,
            approval: Option<String>,
            approval_reason: Option<String>,
        }

        let args = send_args(&self.session, reply);
        let args: Vec<&str> = args.iter().map(AsRef::as_ref).collect();
        let finished = match self.finish(&args, Stdio::null(), self.time_limit) {
            Ok(Some(finished)) => finished,
            Ok(None) => return Sent::Unknown(self.timed_out()),
            Err(error) => return Sent::Refused(format!("{error:#}")),
        };
        // pager prints the message once it is stored, even when it then fails.
        if let Ok(stored) = serde_json::from_slice::<Stored>(&finished.stdout) {
            let (state, reason) = (stored.approval, stored.approval_reason);
            let verdict = || Verdict::read(state.as_deref(), reason.as_deref());
            return Sent::Stored {
                notes: stored.notes,
                verdict: reply.signed.as_ref().map(|_| verdict()),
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
            .finish(args, Stdio::null(), self.time_limit)?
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

    /// Runs pager to its end, or stops it at `limit` and returns `None`.
    fn finish(&self, args: &[&str], input: Stdio, limit: Duration) -> Result<Option<Finished>> {
        let deadline = Instant::now() + limit;
        let mut child = Command::new(&self.program)
            .args(args)
            .stdin(input)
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

fn send_args<'a>(session: &'a str, reply: &'a Reply) -> Vec<Cow<'a, str>> {
    let mut args: Vec<Cow<str>> = [
        "send",
        "--human",
        "--json",
        "--session",
        session,
        "--event",
        &reply.event,
    ]
    .map(Cow::from)
    .to_vec();
    if let Some(holder) = &reply.expect_session {
        args.extend(["--expect-session", holder].map(Cow::from));
    }
    if let Some(Origin { store, id }) = &reply.question {
        args.extend(["--in-reply-to".into(), format!("{store}/{id}").into()]);
    }
    if let Some(signed) = &reply.signed {
        args.extend(["--decision", signed.decision.word()].map(Cow::from));
        args.extend(["--signed-at".into(), signed.signed_at_ms.to_string().into()]);
        args.extend(["--signature", &signed.signature].map(Cow::from));
    }
    // Whoever holds a name chose it, so it can look like an option too.
    args.extend(["--", &reply.to, &reply.body].map(Cow::from));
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
    use crate::domain::approval::{Decision, Signed};
    use crate::domain::message::tests::{message, reply};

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
        assert!(send_args("s", &reply).ends_with(&["--", "--label=x", "ok"].map(Cow::from)));
    }

    #[test]
    fn a_remote_answer_leaves_the_check_to_the_other_machine() {
        let remote = Message {
            reply_to: Some("wede@vm".into()),
            src_peer: Some("vm".into()),
            ..message("q")
        };
        let reply = Reply::new(&remote, "e1".into(), "ok".into()).unwrap();
        assert!(!send_args("s", &reply).contains(&Cow::from("--expect-session")));
    }

    #[test]
    fn a_decision_goes_with_its_signature() {
        let asks = Message {
            approval_wanted: true,
            ..message("q")
        };
        let mut reply = Reply::new(&asks, "e1".into(), "네\r\n좋아요".into()).unwrap();
        let ends = |reply: &Reply, end: &str| send_args("s", reply).join(" ").ends_with(end);
        assert!(ends(&reply, " s1 --in-reply-to here/7 -- wede 네\n좋아요"));
        reply.signed = Some(Signed {
            decision: Decision::Decline,
            signed_at_ms: 5,
            signature: "c2ln".into(),
        });
        let end = "--decision decline --signed-at 5 --signature c2ln -- wede 네\n좋아요";
        assert!(ends(&reply, end));

        let printed = r#"echo '{"id":2,"notes":[],"approval":"approved","approval_reason":null}'"#;
        let (_dir, pager) = fake(printed);
        let verdict = |sent| match sent {
            Sent::Stored { verdict, .. } => verdict,
            other => panic!("{other:?}"),
        };
        assert_eq!(verdict(pager.send(&reply)), Some(Verdict::Counts));
        reply.signed = None;
        assert_eq!(verdict(pager.send(&reply)), None, "nobody decided");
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
        let asked = pager.mark_unread(&[3, 5]).unwrap_err().to_string();
        assert_eq!(asked, "read --undo 3 5 --session s");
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
        assert_eq!(listed[0].event_kind, crate::domain::message::Event::Result);
        assert_eq!(listed[0].created_at.to_string(), "2026-12-23T06:48:31.413Z");
    }

    #[test]
    fn an_answer_is_stored_once_pager_printed_it() {
        let gone = r#"echo '{"id":2,"to":"a","existing":false,"notes":["a is gone"]}'"#;
        let notes = vec!["a is gone".to_owned()];
        for script in [gone.to_owned(), format!("{gone}; exit 1")] {
            let (_dir, pager) = fake(&script);
            let notes = notes.clone();
            assert_eq!(
                pager.send(&reply("ok")),
                Sent::Stored {
                    notes,
                    verdict: None
                }
            );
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
    fn a_wait_ends_with_one_of_two_words() {
        for (script, waited) in [
            ("echo ready", Waited::NewMail),
            ("echo timeout", Waited::Nothing),
            // Its input closed, or it is too old to know the command.
            ("exit 0", Waited::Unable),
            ("echo ready; exit 1", Waited::Unable),
        ] {
            let (_dir, pager) = fake(script);
            assert_eq!(pager.wait_for_mail(7), waited, "{script}");
        }
        // The input stays open for as long as pager waits.
        let (dir, pager) = fake(
            r#"echo "$*" > "$(dirname "$0")/asked"
exec 3<&0
(cat <&3; touch "$(dirname "$0")/closed") >/dev/null 2>&1 &
sleep 0.3; [ -e "$(dirname "$0")/closed" ] || echo ready"#,
        );
        assert_eq!(pager.wait_for_mail(7), Waited::NewMail);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("asked")).unwrap(),
            "wait --after 7 --timeout 60s --session s\n"
        );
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
