//! The mail and the answers on their way, which outlive any window.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui_kit::*;

use crate::outbox::{Outbox, Outgoing};
use crate::pager::{INBOX_NAME, Origin, Pager, Reply, Sent};
use crate::surface::{self, Choice};
use crate::triage::{Kind, Mail};

const POLL_EVERY: Duration = Duration::from_secs(3);
/// `pager who` leaves out a session not seen for 12 hours.
const REGISTER_EVERY: Duration = Duration::from_secs(60 * 60);
/// More questions than this at once are announced together.
const MAX_ANNOUNCED: usize = 3;

/// Something a person who is not looking at the window should hear.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Announcement {
    Question {
        origin: Origin,
        from: String,
        title: String,
    },
    Questions(usize),
    NotSent {
        origin: Origin,
        to: String,
        reason: String,
    },
}

impl EventEmitter<Announcement> for Inbox {}

/// What the person sees about one mail besides its content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// It can be answered or acknowledged.
    Open,
    Busy,
    /// pager did not say whether it has the answer. It is asked again with the
    /// same answer, so another cannot be written meanwhile.
    Unknown,
}

pub struct Inbox {
    pager: Pager,
    root: PathBuf,
    outbox: Outbox,
    /// The unread mail, newest first.
    mails: Vec<Mail>,
    /// What the person wrote below each mail and did not send yet.
    words: HashMap<Origin, String>,
    /// Why the last attempt on a mail failed.
    problems: HashMap<Origin, SharedString>,
    /// The mail a pager command is running for.
    running: HashSet<Origin>,
    /// Mail that is finished here. A listing begun earlier still names it.
    finished: HashSet<Origin>,
    /// The mail the person has opened.
    seen: HashSet<Origin>,
    listed_once: bool,
    /// Why the inbox cannot be read or registered, until it can.
    list_problem: Option<SharedString>,
    register_problem: Option<SharedString>,
    outbox_problem: Option<SharedString>,
    /// What was lost before the app started.
    damaged: Option<SharedString>,
    registered_at: Option<Instant>,
    /// The result of the last action.
    status: SharedString,
    answered: usize,
    _polling: Task<()>,
}

impl Inbox {
    pub fn new(pager: Pager, root: PathBuf, outbox: PathBuf, cx: &mut Context<Self>) -> Self {
        let (outbox, damaged) = Outbox::open(outbox);
        // The drafts of an earlier run of the app are gone, except for these.
        let written = outbox.outgoing().iter().map(|out| {
            let (words, _) = surface::split_body(&out.reply.body);
            (out.origin.clone(), words)
        });
        let words = written.collect();
        let polling = cx.spawn(async move |this, cx| {
            // Waits for each listing, so a pager that hangs is not started again.
            while let Ok(refreshed) = this.update(cx, |this, cx| this.refresh(cx)) {
                refreshed.await;
                cx.background_executor().timer(POLL_EVERY).await;
            }
        });
        Self {
            pager,
            root,
            outbox,
            mails: Vec::new(),
            words,
            problems: HashMap::new(),
            running: HashSet::new(),
            finished: HashSet::new(),
            seen: HashSet::new(),
            listed_once: false,
            list_problem: None,
            register_problem: None,
            outbox_problem: None,
            damaged: damaged.map(Into::into),
            registered_at: None,
            status: "".into(),
            answered: 0,
            _polling: polling,
        }
    }

    #[cfg(test)]
    pub fn mails(&self) -> &[Mail] {
        &self.mails
    }

    pub fn mail(&self, origin: &Origin) -> Option<&Mail> {
        self.mails.iter().find(|mail| mail.origin() == origin)
    }

    pub fn of_kind(&self, kind: Kind) -> impl Iterator<Item = &Mail> {
        self.mails.iter().filter(move |mail| mail.kind == kind)
    }

    pub fn progress(&self, origin: &Origin) -> Progress {
        if self.running.contains(origin) {
            Progress::Busy
        } else if self.outbox.get(origin).is_some() {
            Progress::Unknown
        } else {
            Progress::Open
        }
    }

    pub fn problem(&self, origin: &Origin) -> Option<&SharedString> {
        self.problems.get(origin)
    }

    /// Why the app as a whole does not work, most serious first.
    pub fn trouble(&self) -> Option<&SharedString> {
        self.list_problem
            .as_ref()
            .or(self.register_problem.as_ref())
            .or(self.outbox_problem.as_ref())
            .or(self.damaged.as_ref())
    }

    pub fn is_loading(&self) -> bool {
        !self.listed_once
    }

    pub fn status(&self) -> &SharedString {
        &self.status
    }

    /// How many questions were answered since the app started.
    pub fn answered(&self) -> usize {
        self.answered
    }

    pub fn is_seen(&self, origin: &Origin) -> bool {
        self.seen.contains(origin)
    }

    pub fn see(&mut self, origin: &Origin, cx: &mut Context<Self>) {
        if self.seen.insert(origin.clone()) {
            cx.notify();
        }
    }

    pub fn words(&self, origin: &Origin) -> &str {
        self.words.get(origin).map_or("", String::as_str)
    }

    /// Whether the person wrote or chose something for `mail`.
    pub fn has_draft(&self, mail: &Mail) -> bool {
        let surface = mail.surface.as_ref();
        surface.is_some_and(|surface| surface.borrow().is_touched())
            || !self.words(mail.origin()).trim().is_empty()
    }

    /// Whether quitting would lose a draft. An answer on its way is on disk.
    pub fn has_unsent_drafts(&self) -> bool {
        Kind::ALL
            .into_iter()
            .flat_map(|kind| self.of_kind(kind))
            .any(|mail| self.progress(mail.origin()) == Progress::Open && self.has_draft(mail))
    }

    pub fn write(&mut self, origin: &Origin, words: String, cx: &mut Context<Self>) {
        if words.is_empty() {
            self.words.remove(origin);
        } else {
            self.words.insert(origin.clone(), words);
        }
        cx.notify();
    }

    /// Answers a mail with `choice`, the person's words, or both. Returns
    /// whether it is on its way.
    pub fn answer(
        &mut self,
        origin: &Origin,
        choice: Option<&Choice>,
        cx: &mut Context<Self>,
    ) -> bool {
        let body = surface::answer(choice, self.words(origin));
        if body.is_empty() || self.progress(origin) != Progress::Open {
            return false;
        }
        let Some(mail) = self.mail(origin) else {
            return false;
        };
        let message = &mail.message;
        let outgoing = Reply::new(message, new_event(message.id), body).map(|reply| Outgoing {
            origin: origin.clone(),
            message: message.id,
            reply,
            stored: false,
        });
        let recorded = outgoing.and_then(|outgoing| {
            self.outbox.add(outgoing.clone())?;
            Ok(outgoing)
        });
        match recorded {
            Ok(outgoing) => {
                self.problems.remove(origin);
                self.deliver(outgoing, true, cx);
                true
            }
            Err(error) => {
                self.fail(origin, format!("보내지 않았습니다: {error:#}"), cx);
                false
            }
        }
    }

    /// Stops asking pager about an answer it may have, and gives the draft
    /// back. Another answer can then arrive besides the first.
    pub fn give_up(&mut self, origin: &Origin, cx: &mut Context<Self>) {
        if self.progress(origin) == Progress::Unknown {
            self.problems.remove(origin);
            self.take_back(origin);
            cx.notify();
        }
    }

    /// Takes an answer that is not sent out of the outbox, and leaves its
    /// draft.
    fn take_back(&mut self, origin: &Origin) {
        if let Err(error) = self.outbox.remove(origin) {
            self.outbox_problem = Some(format!("{error:#}").into());
        }
    }

    /// Closes a mail without an answer.
    pub fn acknowledge(&mut self, origin: &Origin, cx: &mut Context<Self>) -> bool {
        if self.progress(origin) != Progress::Open {
            return false;
        }
        let Some(mail) = self.mail(origin) else {
            return false;
        };
        let id = mail.message.id;
        let done = match mail.kind {
            Kind::Question => "답하지 않고 넘겼습니다",
            Kind::Notice => "확인했습니다",
        };
        self.problems.remove(origin);
        self.running.insert(origin.clone());
        cx.notify();
        let pager = self.pager.clone();
        let marked = cx
            .background_executor()
            .spawn(async move { pager.mark_read(id) });
        let origin = origin.clone();
        cx.spawn(async move |this, cx| {
            let marked = marked.await;
            // Fails only when the app is shutting down.
            let _ = this.update(cx, |this, cx| {
                this.running.remove(&origin);
                match marked {
                    Ok(()) => {
                        this.status = done.into();
                        this.finish(&origin, cx);
                    }
                    Err(error) => {
                        let problem = format!("확인하지 못했습니다: {error:#}");
                        this.problems.insert(origin.clone(), problem.into());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        true
    }

    /// Reads the inbox, and carries on with the answers that are not finished.
    pub fn refresh(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let unfinished: Vec<Outgoing> = self.outbox.outgoing().to_vec();
        for outgoing in unfinished {
            if !self.running.contains(&outgoing.origin) {
                self.deliver(outgoing, false, cx);
            }
        }
        let due = self
            .registered_at
            .is_none_or(|at| at.elapsed() >= REGISTER_EVERY);
        let (pager, root) = (self.pager.clone(), self.root.clone());
        let listed = cx.background_executor().spawn(async move {
            let registered = due.then(|| pager.register(&root));
            (registered, pager.list())
        });
        cx.spawn(async move |this, cx| {
            let (registered, listed) = listed.await;
            // Fails only when the app is shutting down.
            let _ = this.update(cx, |this, cx| {
                match registered {
                    Some(Ok(())) => {
                        this.registered_at = Some(Instant::now());
                        this.register_problem = None;
                    }
                    Some(Err(error)) => {
                        this.register_problem =
                            Some(register_problem(&error, this.pager.session()).into());
                    }
                    None => {}
                }
                match listed {
                    Ok(messages) => {
                        this.list_problem = None;
                        this.receive(messages, cx);
                    }
                    Err(error) => {
                        let problem = format!("메일을 읽지 못했습니다: {error:#}");
                        this.list_problem = Some(problem.into());
                    }
                }
                cx.notify();
            });
        })
    }

    /// Takes a listing, oldest first.
    fn receive(&mut self, messages: Vec<crate::pager::Message>, cx: &mut Context<Self>) {
        let mut known: HashMap<Origin, Mail> = self
            .mails
            .drain(..)
            .map(|mail| (mail.origin().clone(), mail))
            .collect();
        let mut new = Vec::new();
        for message in messages.into_iter().rev() {
            // pager has the answer already, and only the read mark is missing.
            let answered = self
                .outbox
                .get(&message.origin)
                .is_some_and(|out| out.stored);
            if answered || self.finished.contains(&message.origin) {
                continue;
            }
            if let Some(mut mail) = known.remove(&message.origin) {
                // Where an answer goes changes with the sender's name.
                mail.message = message;
                self.mails.push(mail);
                continue;
            }
            let mail = {
                let mail = Mail::new(message);
                if mail.kind == Kind::Question {
                    new.push(Announcement::Question {
                        origin: mail.origin().clone(),
                        from: mail.sender(),
                        title: mail.title.clone(),
                    });
                }
                mail
            };
            self.mails.push(mail);
        }
        for gone in known.keys() {
            self.forget(gone);
        }
        let first = !std::mem::replace(&mut self.listed_once, true);
        for announcement in announce(new, first) {
            cx.emit(announcement);
        }
    }

    /// Sends an answer, or only marks its mail as read when pager has it.
    /// `first` tells that pager cannot have it from an earlier attempt.
    fn deliver(&mut self, outgoing: Outgoing, first: bool, cx: &mut Context<Self>) {
        self.running.insert(outgoing.origin.clone());
        cx.notify();
        let pager = self.pager.clone();
        cx.spawn(async move |this, cx| {
            let Outgoing {
                origin,
                message,
                reply,
                stored,
            } = outgoing;
            if !stored {
                let to = reply.to.clone();
                let sending = pager.clone();
                let sent = cx
                    .background_executor()
                    .spawn(async move { sending.send(&reply) })
                    .await;
                let stored = this.update(cx, |this, cx| this.sent(&origin, &to, sent, first, cx));
                if !matches!(stored, Ok(true)) {
                    return;
                }
            }
            let marked = cx
                .background_executor()
                .spawn(async move { pager.mark_read(message) })
                .await;
            // Fails only when the app is shutting down.
            let _ = this.update(cx, |this, cx| {
                this.running.remove(&origin);
                let done = marked.and_then(|()| this.outbox.remove(&origin));
                // The next poll tries again. The person is done with the mail
                // either way.
                this.outbox_problem = done.err().map(|error| {
                    format!("답은 보냈지만 읽음으로 표시하지 못했습니다: {error:#}").into()
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Takes what became of the answer to `origin`, and returns whether pager
    /// has it.
    fn sent(
        &mut self,
        origin: &Origin,
        to: &str,
        sent: Sent,
        first: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        // An earlier attempt may have been stored, and a pager that fails now
        // does not say. Only the holder check looks for the answer first.
        let sent = match sent {
            Sent::Refused(reason) if !first => Sent::Unknown(reason),
            sent => sent,
        };
        let reason = match sent {
            Sent::Stored { notes } => {
                self.status = stored_status(to, &notes).into();
                self.answered += 1;
                if let Err(error) = self.outbox.stored(origin) {
                    self.outbox_problem = Some(format!("{error:#}").into());
                }
                self.finish(origin, cx);
                return true;
            }
            Sent::Unknown(reason) => {
                self.running.remove(origin);
                let problem = format!("보냈는지 확인하지 못해 다시 확인합니다: {reason}");
                self.problems.insert(origin.clone(), problem.into());
                cx.notify();
                return false;
            }
            Sent::HolderChanged => {
                "보내지 않았습니다: 이 이름을 이제 다른 세션이 쓰고 있습니다".into()
            }
            Sent::Refused(reason) => format!("보내지 못했습니다: {reason}"),
        };
        self.running.remove(origin);
        self.take_back(origin);
        self.fail(origin, reason, cx);
        false
    }

    fn fail(&mut self, origin: &Origin, reason: String, cx: &mut Context<Self>) {
        let to = self
            .mail(origin)
            .map_or_else(|| "보낸 세션".into(), Mail::sender);
        self.problems.insert(origin.clone(), reason.clone().into());
        cx.emit(Announcement::NotSent {
            origin: origin.clone(),
            to,
            reason,
        });
        cx.notify();
    }

    /// Takes a mail that needs nothing more out of the inbox.
    fn finish(&mut self, origin: &Origin, cx: &mut Context<Self>) {
        self.finished.insert(origin.clone());
        self.mails.retain(|mail| mail.origin() != origin);
        self.forget(origin);
        cx.notify();
    }

    fn forget(&mut self, origin: &Origin) {
        self.words.remove(origin);
        self.problems.remove(origin);
        self.seen.remove(origin);
    }
}

/// What to announce of the `new` questions, newest first. Those that waited
/// before the app started are not news one by one.
fn announce(new: Vec<Announcement>, first: bool) -> Vec<Announcement> {
    match new.len() {
        0 | 1 => new,
        many if first || many > MAX_ANNOUNCED => vec![Announcement::Questions(many)],
        _ => new,
    }
}

fn register_problem(error: &anyhow::Error, session: &str) -> String {
    let error = format!("{error:#}");
    // pager's words for a name that another session holds.
    if error.contains("belongs to another session") {
        format!(
            "{INBOX_NAME} 이름을 다른 세션이 쓰고 있어 메일을 받지 못합니다. 그 세션이 끝났다면 \
             터미널에서 pager claim {INBOX_NAME} --session {session} 을 실행하세요."
        )
    } else {
        format!("{INBOX_NAME} 이름을 등록하지 못했습니다: {error}")
    }
}

fn stored_status(to: &str, notes: &[String]) -> String {
    // pager's words for a recipient whose session ended or never was.
    let unread = |note: &String| note.contains("session is gone") || note.contains("nothing holds");
    if notes.iter().any(unread) {
        format!("{to}에게 남겼지만, 지금은 읽을 세션이 없습니다")
    } else if notes.is_empty() {
        format!("{to}에게 보냈습니다")
    } else {
        format!("{to}에게 보냈습니다 ({})", notes.join(" "))
    }
}

fn new_event(message: i64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!("pager-box-{message}-{now}")
}

#[cfg(test)]
pub mod tests {
    // Not `super::*`: it would bring in GPUI's `test`, shadowing the built-in one.
    use std::cell::RefCell;
    use std::path::Path;
    use std::rc::Rc;
    use std::time::Duration;

    use gpui_kit::{AppContext as _, Entity, TestAppContext};

    use super::{
        Announcement, Inbox, Progress, announce, new_event, register_problem, stored_status,
    };
    use crate::outbox::{Outbox, Outgoing};
    use crate::pager::tests::fake;
    use crate::pager::{Origin, Pager, Reply};
    use crate::triage::Kind;

    /// Lists messages 1 to `count` until each is read, and logs every answer.
    /// Files named after a failure switch it on.
    const PAGER: &str = r#"
dir=$(dirname "$0")
case $1 in
ls) [ -e "$dir/unlistable" ] && { echo "pager: database is locked (5)" >&2; exit 1; }
    sep=''; printf '['
    for id in $(seq 1 $(cat "$dir/count")); do
      [ -e "$dir/read-$id" ] && continue
      kind=update; [ -e "$dir/notice-$id" ] && kind=result
      to='"a"'; [ -e "$dir/deaf" ] && to=null
      body="\"mail $id\""; [ -e "$dir/body-$id" ] && body=$(cat "$dir/body-$id")
      printf '%s{"id":%s,"origin_store":"o","origin_id":%s,"sender_label":"a","created_at":"2026-12-23T06:48:31.413Z","event_kind":"%s","reply_to":%s,"reply_session":"s","src_peer":null,"body":%s}' "$sep" $id $id $kind "$to" "$body"
      sep=','
    done; printf ']' ;;
read) [ -e "$dir/unreadable" ] && { echo busy >&2; exit 1; }; touch "$dir/read-$2" ;;
send) echo "$*" >> "$dir/sent"
    [ -e "$dir/killed" ] && kill -9 $$
    [ -e "$dir/taken" ] && exit 4
    [ -e "$dir/refused" ] && { echo "pager: too long" >&2; exit 1; }
    echo '{"id":9,"to":"a","existing":false,"notes":[]}' ;;
esac"#;

    pub struct Fixture {
        dir: tempfile::TempDir,
        pager: Pager,
        heard: Rc<RefCell<Vec<Announcement>>>,
    }

    impl Fixture {
        pub fn new(count: usize) -> Self {
            let (dir, pager) = fake(PAGER);
            let fixture = Self {
                dir,
                pager,
                heard: Rc::default(),
            };
            fixture.count(count);
            fixture
        }

        pub fn count(&self, count: usize) {
            std::fs::write(self.path("count"), count.to_string()).unwrap();
        }

        /// Makes `body` the text of message `id`.
        pub fn body(&self, id: usize, body: &str) {
            let body = serde_json::to_string(body).unwrap();
            std::fs::write(self.path(&format!("body-{id}")), body).unwrap();
        }

        pub fn path(&self, name: &str) -> std::path::PathBuf {
            self.dir.path().join(name)
        }

        pub fn on(&self, failure: &str) {
            std::fs::write(self.path(failure), "").unwrap();
        }

        pub fn off(&self, failure: &str) {
            std::fs::remove_file(self.path(failure)).unwrap();
        }

        pub fn sent(&self) -> Vec<String> {
            let sent = std::fs::read_to_string(self.path("sent")).unwrap_or_default();
            sent.lines().map(str::to_owned).collect()
        }

        pub fn start(&self, cx: &mut TestAppContext) -> Entity<Inbox> {
            let inbox = self.start_unlisted(cx);
            cx.run_until_parked();
            inbox
        }

        /// The inbox before pager listed anything.
        pub fn start_unlisted(&self, cx: &mut TestAppContext) -> Entity<Inbox> {
            let inbox = cx.new(|cx| {
                let outbox = self.path("outbox.json");
                Inbox::new(self.pager.clone(), Path::new("/").into(), outbox, cx)
            });
            let heard = self.heard.clone();
            cx.update(|cx| {
                cx.subscribe(&inbox, move |_, announcement, _| {
                    heard.borrow_mut().push(announcement.clone());
                })
                .detach();
            });
            inbox
        }
    }

    fn origin(id: i64) -> Origin {
        Origin {
            store: "o".into(),
            id,
        }
    }

    fn poll(cx: &mut TestAppContext) {
        cx.executor().advance_clock(Duration::from_secs(4));
        cx.run_until_parked();
    }

    fn reply(inbox: &Entity<Inbox>, id: i64, words: &str, cx: &mut TestAppContext) -> bool {
        let sent = inbox.update(cx, |inbox, cx| {
            inbox.write(&origin(id), words.into(), cx);
            inbox.answer(&origin(id), None, cx)
        });
        cx.run_until_parked();
        sent
    }

    fn ids(inbox: &Entity<Inbox>, cx: &mut TestAppContext) -> Vec<i64> {
        inbox.read_with(cx, |inbox, _| {
            inbox.mails().iter().map(|mail| mail.message.id).collect()
        })
    }

    #[gpui_kit::test]
    fn an_answered_mail_leaves_the_inbox(cx: &mut TestAppContext) {
        let fixture = Fixture::new(2);
        let inbox = fixture.start(cx);
        assert_eq!(ids(&inbox, cx), [2, 1], "newest first");
        assert!(reply(&inbox, 2, " 네\n", cx));
        assert_eq!(ids(&inbox, cx), [1]);
        assert!(fixture.sent()[0].ends_with("--expect-session s -- a 네"));
        assert!(fixture.path("read-2").exists());
        inbox.read_with(cx, |inbox, _| {
            assert_eq!(inbox.status().as_ref(), "a에게 보냈습니다");
            assert_eq!(inbox.answered(), 1);
            assert!(inbox.outbox.outgoing().is_empty());
        });
        assert!(!reply(&inbox, 2, "네", cx), "it is gone");
        assert!(!reply(&inbox, 1, " \n", cx), "nothing to say");
        poll(cx);
        assert_eq!(fixture.sent().len(), 1);
    }

    #[gpui_kit::test]
    fn a_second_press_while_sending_does_nothing(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        let inbox = fixture.start(cx);
        inbox.update(cx, |inbox, cx| {
            inbox.write(&origin(1), "네".into(), cx);
            assert!(inbox.answer(&origin(1), None, cx));
            assert_eq!(inbox.progress(&origin(1)), Progress::Busy);
            assert!(!inbox.has_unsent_drafts(), "it is on disk");
            assert!(!inbox.answer(&origin(1), None, cx));
            assert!(!inbox.acknowledge(&origin(1), cx));
        });
        cx.run_until_parked();
        assert_eq!(fixture.sent().len(), 1);
    }

    #[gpui_kit::test]
    fn a_refused_answer_keeps_the_draft(cx: &mut TestAppContext) {
        for (failure, reason) in [
            ("refused", "too long"),
            ("taken", "이 이름을 이제 다른 세션이 쓰고 있습니다"),
        ] {
            let fixture = Fixture::new(1);
            let inbox = fixture.start(cx);
            fixture.on(failure);
            assert!(reply(&inbox, 1, "네", cx));
            poll(cx);
            assert_eq!(fixture.sent().len(), 1, "nothing is stored to retry");
            inbox.read_with(cx, |inbox, _| {
                assert_eq!(inbox.words(&origin(1)), "네");
                assert_eq!(inbox.progress(&origin(1)), Progress::Open);
                let problem = inbox.problem(&origin(1)).unwrap();
                assert!(problem.contains(reason) && !problem.contains("pager:"));
            });
            assert!(
                matches!(fixture.heard.borrow().last(), Some(Announcement::NotSent { reason: said, .. }) if said.contains(reason))
            );
            fixture.off(failure);
            assert!(reply(&inbox, 1, "아니요", cx));
            assert_eq!(ids(&inbox, cx), [0; 0]);
        }
    }

    #[gpui_kit::test]
    fn an_answer_pager_did_not_confirm_is_sent_again_unchanged(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        let inbox = fixture.start(cx);
        fixture.on("killed");
        reply(&inbox, 1, "네", cx);
        inbox.read_with(cx, |inbox, _| {
            assert_eq!(inbox.progress(&origin(1)), Progress::Unknown);
        });
        assert!(
            !reply(&inbox, 1, "아니요", cx),
            "the first may have arrived"
        );
        fixture.off("killed");
        poll(cx);
        let sent = fixture.sent();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0], sent[1]);
        assert_eq!(ids(&inbox, cx), [0; 0]);
    }

    #[gpui_kit::test]
    fn a_failed_read_mark_does_not_send_the_answer_again(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        let inbox = fixture.start(cx);
        fixture.on("unreadable");
        reply(&inbox, 1, "네", cx);
        poll(cx);
        assert_eq!(ids(&inbox, cx), [0; 0], "pager still lists it");
        let trouble = |inbox: &Inbox| inbox.trouble().map(ToString::to_string);
        assert!(
            inbox
                .read_with(cx, |inbox, _| trouble(inbox))
                .unwrap()
                .contains("busy")
        );
        fixture.off("unreadable");
        poll(cx);
        assert_eq!(fixture.sent().len(), 1);
        assert!(fixture.path("read-1").exists());
        assert_eq!(inbox.read_with(cx, |inbox, _| trouble(inbox)), None);
    }

    #[gpui_kit::test]
    fn a_restart_finishes_what_was_on_its_way(cx: &mut TestAppContext) {
        for stored in [false, true] {
            let fixture = Fixture::new(1);
            let (mut outbox, _) = Outbox::open(fixture.path("outbox.json"));
            let reply = Reply {
                event: "before".into(),
                to: "a".into(),
                expect_session: None,
                body: "네".into(),
            };
            let outgoing = Outgoing {
                origin: origin(1),
                message: 1,
                reply,
                stored,
            };
            outbox.add(outgoing).unwrap();
            let inbox = fixture.start(cx);
            poll(cx);
            assert_eq!(ids(&inbox, cx), [0; 0]);
            assert_eq!(fixture.sent().len(), usize::from(!stored));
            assert!(
                fixture
                    .sent()
                    .iter()
                    .all(|sent| sent.contains("--event before"))
            );
            assert!(fixture.path("read-1").exists());
        }
    }

    #[gpui_kit::test]
    fn an_answer_that_cannot_be_recorded_is_not_sent(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        let inbox = fixture.start(cx);
        std::fs::create_dir(fixture.path("outbox.tmp")).unwrap();
        assert!(!reply(&inbox, 1, "네", cx));
        assert!(fixture.sent().is_empty());
        inbox.read_with(cx, |inbox, _| {
            assert!(inbox.problem(&origin(1)).is_some());
            assert_eq!(inbox.words(&origin(1)), "네");
        });
    }

    #[gpui_kit::test]
    fn a_retry_that_fails_does_not_free_the_answer(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        fixture.on("killed");
        let inbox = fixture.start(cx);
        reply(&inbox, 1, "네", cx);
        fixture.off("killed");
        fixture.on("refused");
        poll(cx);
        assert_eq!(fixture.sent().len(), 2);
        // The first attempt may have been stored, so a new answer could be a
        // second one.
        assert!(!reply(&inbox, 1, "아니요", cx));
        inbox.read_with(cx, |inbox, _| {
            assert_eq!(inbox.progress(&origin(1)), Progress::Unknown);
        });
        assert!(
            fixture
                .heard
                .borrow()
                .iter()
                .all(|heard| { !matches!(heard, Announcement::NotSent { .. }) })
        );

        inbox.update(cx, |inbox, cx| inbox.give_up(&origin(1), cx));
        fixture.off("refused");
        poll(cx);
        assert_eq!(fixture.sent().len(), 2, "nobody asked to send it again");
        assert!(reply(&inbox, 1, "네", cx));
    }

    #[gpui_kit::test]
    fn an_answer_refused_after_a_restart_becomes_a_draft_again(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        let (mut outbox, _) = Outbox::open(fixture.path("outbox.json"));
        let body = "B 선택\n\n여백 때문에\n\n```a2ui\n{}\n```";
        let mut out = crate::outbox::tests::outgoing(false);
        out.origin = origin(1);
        out.reply.body = body.into();
        outbox.add(out).unwrap();
        fixture.on("taken");
        let inbox = fixture.start(cx);
        poll(cx);
        inbox.read_with(cx, |inbox, _| {
            assert_eq!(inbox.progress(&origin(1)), Progress::Open);
            assert_eq!(inbox.words(&origin(1)), "B 선택\n\n여백 때문에");
        });
    }

    #[gpui_kit::test]
    fn an_answer_goes_where_pager_says_now(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        fixture.on("deaf");
        let inbox = fixture.start(cx);
        assert!(!reply(&inbox, 1, "네", cx));
        fixture.off("deaf");
        poll(cx);
        assert!(reply(&inbox, 1, "네", cx));
        assert_eq!(fixture.sent().len(), 1);
    }

    #[test]
    fn a_taken_name_says_how_to_get_it_back() {
        let taken = anyhow::anyhow!(r#"pager: "me" belongs to another session; take it over"#);
        let problem = register_problem(&taken, "box");
        assert!(
            problem.contains("pager claim me --session box"),
            "{problem}"
        );
        let other = register_problem(&anyhow::anyhow!("disk full"), "box");
        assert!(other.contains("disk full") && !other.contains("claim"));
    }

    #[gpui_kit::test]
    fn a_notice_is_only_read(cx: &mut TestAppContext) {
        let fixture = Fixture::new(2);
        fixture.on("notice-2");
        let inbox = fixture.start(cx);
        inbox.read_with(cx, |inbox, _| {
            assert_eq!(inbox.of_kind(Kind::Notice).count(), 1);
        });
        fixture.on("unreadable");
        inbox.update(cx, |inbox, cx| assert!(inbox.acknowledge(&origin(2), cx)));
        cx.run_until_parked();
        inbox.read_with(cx, |inbox, _| {
            assert!(inbox.problem(&origin(2)).unwrap().contains("busy"));
        });
        fixture.off("unreadable");
        inbox.update(cx, |inbox, cx| inbox.acknowledge(&origin(2), cx));
        cx.run_until_parked();
        assert_eq!(ids(&inbox, cx), [1]);
        inbox.read_with(cx, |inbox, _| assert_eq!(inbox.status(), "확인했습니다"));
        inbox.update(cx, |inbox, cx| inbox.acknowledge(&origin(1), cx));
        cx.run_until_parked();
        inbox.read_with(cx, |inbox, _| {
            assert_eq!(inbox.status(), "답하지 않고 넘겼습니다");
        });
        assert!(fixture.sent().is_empty());
        inbox.read_with(cx, |inbox, _| assert_eq!(inbox.answered(), 0));
    }

    #[gpui_kit::test]
    fn a_listing_begun_before_does_not_bring_a_mail_back(cx: &mut TestAppContext) {
        let fixture = Fixture::new(2);
        let inbox = fixture.start(cx);
        inbox.update(cx, |inbox, cx| inbox.acknowledge(&origin(2), cx));
        cx.run_until_parked();
        fixture.off("read-2");
        poll(cx);
        assert_eq!(ids(&inbox, cx), [1]);
    }

    #[test]
    fn each_answer_is_a_new_event() {
        let one = new_event(7);
        // More than the clock's smallest step.
        std::thread::sleep(Duration::from_millis(1));
        let other = new_event(7);
        assert_ne!(one, other, "pager would take the second for the first");
        assert!(one.contains("-7-"));
    }

    #[gpui_kit::test]
    fn a_draft_survives_polls_and_a_failing_pager(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        let inbox = fixture.start(cx);
        inbox.update(cx, |inbox, cx| {
            inbox.write(&origin(1), "쓰던 답".into(), cx);
            inbox.see(&origin(1), cx);
        });
        fixture.on("unlistable");
        poll(cx);
        inbox.read_with(cx, |inbox, _| {
            assert!(inbox.trouble().unwrap().contains("쓰고 있습니다"));
            assert_eq!(inbox.mails().len(), 1);
        });
        fixture.off("unlistable");
        fixture.count(2);
        poll(cx);
        inbox.read_with(cx, |inbox, _| {
            assert_eq!(inbox.trouble(), None);
            assert_eq!(inbox.words(&origin(1)), "쓰던 답");
            assert!(inbox.has_unsent_drafts());
            assert!(inbox.is_seen(&origin(1)) && !inbox.is_seen(&origin(2)));
        });
        // Read by something else.
        fixture.on("read-1");
        poll(cx);
        inbox.read_with(cx, |inbox, _| {
            assert_eq!(inbox.words(&origin(1)), "");
            assert!(!inbox.has_unsent_drafts());
        });
    }

    #[gpui_kit::test]
    fn only_new_questions_are_announced(cx: &mut TestAppContext) {
        let fixture = Fixture::new(2);
        fixture.on("notice-3");
        let _inbox = fixture.start(cx);
        assert_eq!(*fixture.heard.borrow(), [Announcement::Questions(2)]);
        fixture.count(4);
        poll(cx);
        poll(cx);
        let question = Announcement::Question {
            origin: origin(4),
            from: "a".into(),
            title: "mail 4".into(),
        };
        assert_eq!(fixture.heard.borrow()[1..], [question]);
    }

    #[test]
    fn many_questions_are_announced_together() {
        let new = |count: i64| -> Vec<Announcement> {
            let question = |id| Announcement::Question {
                origin: origin(id),
                from: "a".into(),
                title: "q".into(),
            };
            (0..count).map(question).collect()
        };
        assert_eq!(announce(new(1), true), new(1));
        assert_eq!(announce(new(2), true), [Announcement::Questions(2)]);
        assert_eq!(announce(new(3), false), new(3));
        assert_eq!(announce(new(4), false), [Announcement::Questions(4)]);
    }

    #[test]
    fn says_when_nothing_will_read_the_answer() {
        let status = |note: &str| stored_status("a", &[note.to_owned()]);
        assert!(status("note: a's session is gone — the message waits").contains("읽을 세션이 없"));
        assert!(status("note: nothing holds a — the message waits").contains("읽을 세션이 없"));
        assert_eq!(status("wake paused"), "a에게 보냈습니다 (wake paused)");
    }
}
