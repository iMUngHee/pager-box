//! The pager CLI, which is the app's only way to messages.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, bail};
use serde::Deserialize;

/// One message as `pager ls --json` prints it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Message {
    pub id: i64,
    pub sender_label: String,
    /// Where an answer goes, or `None` when nothing reaches the sender.
    pub reply_to: Option<String>,
    /// The session that sent the message, when an answer can reach it.
    pub reply_session: Option<String>,
    /// The machine the message came from, or `None` for this one.
    pub src_peer: Option<String>,
    pub body: String,
}

/// Runs pager as one person's inbox.
#[derive(Clone, Debug)]
pub struct Pager {
    program: PathBuf,
    session: String,
}

impl Pager {
    /// The pager this machine has, for the inbox session `PAGER_BOX_SESSION`
    /// names, `pager-box` by default.
    pub fn from_env() -> Self {
        // An app opened from Finder does not get the shell's PATH.
        let installed = std::env::var_os("HOME")
            .map(|home| Path::new(&home).join(".local/bin/pager"))
            .filter(|path| path.is_file());
        Self {
            program: installed.unwrap_or_else(|| "pager".into()),
            session: std::env::var("PAGER_BOX_SESSION").unwrap_or_else(|_| "pager-box".into()),
        }
    }

    /// The messages in the inbox that are not read yet, oldest first.
    pub fn list(&self) -> Result<Vec<Message>> {
        let output = self.run(&["ls", "--waiting", "--json", "--session", &self.session])?;
        serde_json::from_str(&output).context("pager ls printed something unexpected")
    }

    pub fn mark_read(&self, id: i64) -> Result<()> {
        self.run(&["read", &id.to_string(), "--session", &self.session])?;
        Ok(())
    }

    /// Answers `message`. A retry with the same `event` stores nothing new.
    pub fn reply(&self, message: &Message, event: &str, body: &str) -> Result<()> {
        self.run(&reply_args(&self.session, message, event, body)?)?;
        Ok(())
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        let output = Command::new(&self.program)
            .args(args)
            .output()
            .with_context(|| format!("cannot run {}", self.program.display()))?;
        if !output.status.success() {
            bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
        }
        String::from_utf8(output.stdout).context("pager printed invalid UTF-8")
    }
}

fn reply_args<'a>(
    session: &'a str,
    message: &'a Message,
    event: &'a str,
    body: &'a str,
) -> Result<Vec<&'a str>> {
    let to = message
        .reply_to
        .as_deref()
        .context("nothing reaches the sender")?;
    let mut args = vec![
        "send",
        "--human",
        "--json",
        "--session",
        session,
        "--event",
        event,
    ];
    // Only the other machine knows who holds a name there, so pager refuses
    // the check for a remote address.
    if message.src_peer.is_none()
        && let Some(holder) = &message.reply_session
    {
        args.extend(["--expect-session", holder]);
    }
    args.extend([to, "--", body]);
    Ok(args)
}

#[cfg(test)]
pub mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    pub fn message(body: &str) -> Message {
        Message {
            id: 7,
            sender_label: "wede".into(),
            reply_to: Some("wede".into()),
            reply_session: Some("s1".into()),
            src_peer: None,
            body: body.into(),
        }
    }

    /// A pager whose program is `script`, kept in the returned folder.
    pub fn fake(script: &str) -> (tempfile::TempDir, Pager) {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("pager");
        std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let session = "s".into();
        (dir, Pager { program, session })
    }

    #[test]
    fn a_local_answer_checks_who_holds_the_name() {
        assert_eq!(
            reply_args("me-session", &message("q"), "e1", "--yes").unwrap(),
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
                "wede",
                "--",
                "--yes",
            ]
        );
    }

    #[test]
    fn a_remote_answer_leaves_the_check_to_the_other_machine() {
        let remote = Message {
            reply_to: Some("wede@vm".into()),
            src_peer: Some("vm".into()),
            ..message("q")
        };
        assert!(
            !reply_args("s", &remote, "e1", "ok")
                .unwrap()
                .contains(&"--expect-session")
        );
    }

    #[test]
    fn a_sender_nothing_reaches_cannot_be_answered() {
        let deaf = Message {
            reply_to: None,
            ..message("q")
        };
        assert!(reply_args("s", &deaf, "e1", "ok").is_err());
    }

    #[test]
    fn lists_only_what_is_not_read() {
        let (_dir, pager) = fake("echo \"$*\" >&2; exit 1");
        let asked = pager.list().unwrap_err().to_string();
        assert_eq!(asked, "ls --waiting --json --session s");
    }

    #[test]
    fn a_failing_pager_reports_what_it_printed() {
        let pager = Pager {
            program: "/bin/ls".into(),
            session: "s".into(),
        };
        let error = pager.run(&["/no/such/file"]).unwrap_err().to_string();
        assert!(error.contains("/no/such/file"), "{error}");
    }
}
