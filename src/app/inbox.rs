//! The mail and the answers on their way, which outlive any window.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use gpui_kit::*;
use jiff::Timestamp;

use crate::domain::approval::{Decision, PublicKey, Statement, Verdict};
use crate::domain::message::{INBOX_NAME, Message, Origin, Reply};
use crate::domain::outcome::{Entry, Outcome};
use crate::domain::past::{self, Past};
use crate::domain::surface::{self, Choice};
use crate::domain::triage::{Kind, Mail};
use crate::store::approval::Signer;
use crate::store::outbox::{Outbox, Outgoing};
use crate::store::pager::{Pager, Sent, Waited};
use crate::store::record::Record;

/// How often mail is asked for while pager cannot tell when some comes, and how
/// often an unfinished answer is tried again.
const POLL_EVERY: Duration = Duration::from_secs(3);
/// How long an ability that pager lacks is not asked for again. A newer pager
/// may be installed while the app runs.
const ASK_AGAIN: Duration = Duration::from_secs(60);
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
    /// The answer went, but the session was told that it decides nothing.
    NotAccepted {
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
    /// The person is asked who they are, to sign a decision.
    Signing,
    /// pager did not say whether it has the answer. It is asked again with the
    /// same answer, so another cannot be written meanwhile.
    Unknown,
}

/// The key that signs, and whether its approvals count on this Mac.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnKey {
    pub public: PublicKey,
    pub is_registered: bool,
}

/// Where the inbox keeps what must outlive the app.
pub struct Files {
    pub outbox: PathBuf,
    pub record: PathBuf,
}

pub struct Inbox {
    pager: Pager,
    root: PathBuf,
    signer: Signer,
    /// Unknown until a question for approval is opened.
    own_key: Option<Result<OwnKey, SharedString>>,
    outbox: Outbox,
    record: Record,
    /// The unread mail and what was taken back, newest first.
    mails: Vec<Mail>,
    /// What the person wrote below each mail and did not send yet.
    words: HashMap<Origin, String>,
    /// Why the last attempt on a mail failed.
    problems: HashMap<Origin, SharedString>,
    /// What an answer on its way closes besides its own mail.
    closed_with: HashMap<Origin, Vec<Origin>>,
    /// The mail a pager command is running for.
    running: HashSet<Origin>,
    /// The mail whose decision is being signed. It is in `running` too.
    signing: HashSet<Origin>,
    /// Mail that is finished here. A listing begun earlier still names it.
    finished: HashSet<Origin>,
    /// The mail the person has opened.
    seen: HashSet<Origin>,
    listed_once: bool,
    /// Why the inbox cannot be read or registered, until it can.
    list_problem: Option<SharedString>,
    register_problem: Option<SharedString>,
    outbox_problem: Option<SharedString>,
    record_problem: Option<SharedString>,
    /// What was lost before the app started.
    damaged: Option<SharedString>,
    registered_at: Option<Instant>,
    /// The highest id that pager listed, above which mail is new.
    newest: i64,
    /// When mail was taken back, and since when it is unread in pager too. A
    /// listing that began before either does not know.
    reopened: HashMap<Origin, Instant>,
    undone: HashMap<Origin, Instant>,
    /// When this pager could not wait, or not make mail unread.
    unable_to_wait: Option<Instant>,
    unable_to_undo: Option<Instant>,
    /// The result of the last action.
    status: SharedString,
    answered: usize,
    _polling: Task<()>,
    _retrying: Task<()>,
}

impl Inbox {
    pub fn new(
        pager: Pager,
        root: PathBuf,
        signer: Signer,
        files: Files,
        cx: &mut Context<Self>,
    ) -> Self {
        let (outbox, unsent) = Outbox::open(files.outbox);
        let (record, forgotten) = Record::open(files.record, Timestamp::now());
        let damaged: Vec<String> = unsent.into_iter().chain(forgotten).collect();
        // The drafts of an earlier run of the app are gone, except for these.
        let written = outbox.outgoing().iter().map(|out| {
            let body = &out.reply.body;
            let words = match &out.reply.signed {
                Some(signed) => signed.decision.words(body).to_owned(),
                None => surface::split_body(body).0,
            };
            (out.origin.clone(), words)
        });
        let words = written.collect();
        let polling = cx.spawn(async move |this, cx| {
            // What pager called new, and the listing after it did not hold.
            let mut missed = None;
            // Waits for each listing, so a pager that hangs is not started again.
            while let Ok(refreshed) = this.update(cx, |this, cx| this.refresh(cx)) {
                refreshed.await;
                let after = this.read_with(cx, |this, _| this.can_wait().then_some(this.newest));
                let waited = match after {
                    Ok(Some(after)) if missed != Some(after) => {
                        let waited = this.read_with(cx, |this, cx| {
                            let pager = this.pager.clone();
                            cx.background_executor()
                                .spawn(async move { pager.wait_for_mail(after) })
                        });
                        let Ok(waited) = waited else { break };
                        let waited = waited.await;
                        missed = (waited == Waited::NewMail).then_some(after);
                        waited
                    }
                    Ok(_) => {
                        missed = None;
                        cx.background_executor().timer(POLL_EVERY).await;
                        continue;
                    }
                    Err(_) => break,
                };
                if waited == Waited::Unable {
                    // Fails only when the app is shutting down.
                    let _ = this.update(cx, |this, _| this.unable_to_wait = Some(Instant::now()));
                    cx.background_executor().timer(POLL_EVERY).await;
                }
            }
        });
        let retrying = cx.spawn(async move |this, cx| {
            while this.update(cx, |this, cx| this.retry(cx)).is_ok() {
                cx.background_executor().timer(POLL_EVERY).await;
            }
        });
        Self {
            pager,
            root,
            signer,
            own_key: None,
            outbox,
            record,
            mails: Vec::new(),
            words,
            problems: HashMap::new(),
            closed_with: HashMap::new(),
            running: HashSet::new(),
            signing: HashSet::new(),
            finished: HashSet::new(),
            seen: HashSet::new(),
            listed_once: false,
            list_problem: None,
            register_problem: None,
            outbox_problem: None,
            record_problem: None,
            damaged: (!damaged.is_empty()).then(|| damaged.join(" ").into()),
            registered_at: None,
            newest: 0,
            reopened: HashMap::new(),
            undone: HashMap::new(),
            unable_to_wait: None,
            unable_to_undo: None,
            status: "".into(),
            answered: 0,
            _polling: polling,
            _retrying: retrying,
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
        if self.signing.contains(origin) {
            Progress::Signing
        } else if self.running.contains(origin) {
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
            .or(self.record_problem.as_ref())
    }

    /// What was lost before the app started, until the person has read it.
    pub fn damaged(&self) -> Option<&SharedString> {
        self.damaged.as_ref()
    }

    pub fn dismiss_damaged(&mut self, cx: &mut Context<Self>) {
        self.damaged = None;
        cx.notify();
    }

    /// What became of the mail `origin`, oldest first.
    pub fn outcomes(&self, origin: &Origin) -> &[Entry] {
        self.record.of(origin)
    }

    /// Reads all mail for the list of past mail. `known` is what an earlier
    /// read returned.
    pub fn read_past(
        &self,
        known: HashMap<Origin, Arc<Past>>,
        cx: &App,
    ) -> Task<Result<Vec<Arc<Past>>>> {
        let (pager, recorded) = (self.pager.clone(), self.record.origins());
        cx.background_executor().spawn(async move {
            let listed = pager.list_all()?;
            Ok(past::recent(listed, &recorded, &known, Timestamp::now()))
        })
    }

    /// Whether the person is done with a mail that pager may still list as
    /// unread.
    pub fn is_finished(&self, origin: &Origin) -> bool {
        self.finished.contains(origin)
    }

    pub fn is_loading(&self) -> bool {
        !self.listed_once
    }

    pub fn status(&self) -> &SharedString {
        &self.status
    }

    /// Tells the person `text` below the list.
    pub fn say(&mut self, text: &'static str, cx: &mut Context<Self>) {
        self.status = text.into();
        cx.notify();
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
            .any(|mail| {
                // A decision is on disk only once it is signed.
                let progress = self.progress(mail.origin());
                matches!(progress, Progress::Open | Progress::Signing) && self.has_draft(mail)
            })
    }

    pub fn write(&mut self, origin: &Origin, words: String, cx: &mut Context<Self>) {
        if words.is_empty() {
            self.words.remove(origin);
        } else {
            self.words.insert(origin.clone(), words);
        }
        cx.notify();
    }

    /// Answers the first mail of `row` with `choice`, the person's words, or
    /// both. Once pager has the answer, the rest of the row is closed too.
    /// Returns whether it is on its way.
    pub fn answer(
        &mut self,
        row: &[Origin],
        choice: Option<&Choice>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((origin, rest)) = row.split_first() else {
            return false;
        };
        let body = surface::answer(choice, self.words(origin));
        if body.is_empty() || self.progress(origin) != Progress::Open {
            return false;
        }
        let Some(mail) = self.mail(origin) else {
            return false;
        };
        let message = &mail.message;
        // Words alone say nothing about the parts of the message.
        let surface = choice.and(mail.surface.as_ref());
        let data = surface.and_then(|surface| surface.borrow().data());
        let outgoing = Reply::new(message, new_event(message.id), body).map(|reply| Outgoing {
            origin: origin.clone(),
            message: message.id,
            reply,
            data,
            stored: false,
        });
        let is_sent = self.dispatch(origin, outgoing, cx);
        if is_sent && !rest.is_empty() {
            self.closed_with.insert(origin.clone(), rest.to_vec());
        }
        is_sent
    }

    /// Records an answer to `origin` and sends it. Returns whether it is on its
    /// way.
    fn dispatch(
        &mut self,
        origin: &Origin,
        outgoing: Result<Outgoing>,
        cx: &mut Context<Self>,
    ) -> bool {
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

    /// The key that signs, once [`Self::check_key`] found it, or why it cannot
    /// be used.
    pub fn own_key(&self) -> Option<&Result<OwnKey, SharedString>> {
        self.own_key.as_ref()
    }

    /// Whether a decision on `mail` can count. Only the machine it came from
    /// knows for mail of another one.
    pub fn can_sign(&self, mail: &Mail) -> bool {
        let is_remote = mail.message.src_peer.is_some();
        matches!(&self.own_key, Some(Ok(known)) if known.is_registered || is_remote)
    }

    /// Finds the key and whether pager takes it. The person registers it
    /// outside the app, so this is asked again whenever it may have changed.
    pub fn check_key(&self, cx: &mut Context<Self>) {
        let (signer, pager) = (self.signer.clone(), self.pager.clone());
        let checked = cx.background_executor().spawn(async move {
            let public = signer.public_key()?;
            // Without a key file pager fails, and nothing counts.
            let keys = pager.approval_keys().unwrap_or_default();
            let fingerprint = public.fingerprint();
            Ok::<_, anyhow::Error>(OwnKey {
                is_registered: keys.split_whitespace().any(|word| word == fingerprint),
                public,
            })
        });
        cx.spawn(async move |this, cx| {
            let checked = checked.await;
            // Fails only when the app is shutting down.
            let _ = this.update(cx, |this, cx| {
                this.own_key = Some(checked.map_err(|error| format!("{error:#}").into()));
                cx.notify();
            });
        })
        .detach();
    }

    /// Has the person sign `decision` on the mail `origin`, and sends it with
    /// what they wrote. Returns whether they are being asked.
    pub fn decide(&mut self, origin: &Origin, decision: Decision, cx: &mut Context<Self>) -> bool {
        let Some(mail) = self.mail(origin) else {
            return false;
        };
        let message = &mail.message;
        if !message.approval_wanted
            || !self.can_sign(mail)
            || self.progress(origin) != Progress::Open
        {
            return false;
        }
        let answer = decision.answer(self.words(origin));
        let mut reply = match Reply::new(message, new_event(message.id), answer) {
            Ok(reply) => reply,
            Err(error) => {
                self.fail(origin, format!("보내지 않았습니다: {error:#}"), cx);
                return false;
            }
        };
        let statement = Statement {
            question: origin.clone(),
            asked: message.body.clone(),
            decision,
            answer: reply.body.clone(),
            signed_at_ms: Timestamp::now().as_millisecond(),
        };
        let (id, origin) = (message.id, origin.clone());
        let reason = decision.reason(&mail.title);
        self.problems.remove(&origin);
        self.running.insert(origin.clone());
        self.signing.insert(origin.clone());
        cx.notify();
        let signer = self.signer.clone();
        let signed = cx
            .background_executor()
            .spawn(async move { signer.sign(&statement, &reason) });
        cx.spawn(async move |this, cx| {
            let signed = signed.await;
            // Fails only when the app is shutting down.
            let _ = this.update(cx, |this, cx| {
                this.running.remove(&origin);
                this.signing.remove(&origin);
                match signed {
                    Ok(signed) => {
                        reply.signed = Some(signed);
                        let outgoing = Outgoing {
                            origin: origin.clone(),
                            message: id,
                            reply,
                            data: None,
                            stored: false,
                        };
                        this.dispatch(&origin, Ok(outgoing), cx);
                    }
                    // The person is at the window, and may have cancelled.
                    Err(error) => {
                        let problem = format!("서명하지 않아 보내지 않았습니다: {error:#}");
                        this.problems.insert(origin, problem.into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        true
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
        self.closed_with.remove(origin);
        if let Err(error) = self.outbox.remove(origin) {
            self.outbox_problem = Some(format!("{error:#}").into());
        }
    }

    /// Closes mail without an answer. Returns whether there was any to close.
    pub fn acknowledge(&mut self, origins: &[Origin], cx: &mut Context<Self>) -> bool {
        let open = |mail: &&Mail| {
            origins.contains(mail.origin()) && self.progress(mail.origin()) == Progress::Open
        };
        let mails: Vec<&Mail> = self.mails.iter().filter(open).collect();
        let done = match mails[..] {
            [] => return false,
            [mail] if mail.kind == Kind::Question => "답하지 않고 넘겼습니다".into(),
            [_] => "확인했습니다".into(),
            _ => format!("{}개를 확인했습니다", mails.len()),
        };
        let mails = mails
            .iter()
            .map(|mail| (mail.message.id, mail.origin().clone()));
        self.close(mails.collect(), Some(done), cx);
        true
    }

    /// Marks `mails` as read, and takes them out of the inbox when that worked.
    /// Then `done` becomes the status.
    fn close(&mut self, mails: Vec<(i64, Origin)>, done: Option<String>, cx: &mut Context<Self>) {
        let (ids, origins): (Vec<i64>, Vec<Origin>) = mails.into_iter().unzip();
        for origin in &origins {
            self.problems.remove(origin);
            self.running.insert(origin.clone());
        }
        cx.notify();
        let pager = self.pager.clone();
        let marked = cx
            .background_executor()
            .spawn(async move { pager.mark_read(&ids) });
        cx.spawn(async move |this, cx| {
            let marked = marked.await;
            // Fails only when the app is shutting down.
            let _ = this.update(cx, |this, cx| {
                let problem = marked
                    .err()
                    .map(|error| SharedString::from(format!("확인하지 못했습니다: {error:#}")));
                for origin in &origins {
                    this.running.remove(origin);
                }
                if let Some(problem) = problem {
                    let failed = origins.into_iter().map(|origin| (origin, problem.clone()));
                    this.problems.extend(failed);
                } else {
                    if let Some(done) = done {
                        this.status = done.into();
                    }
                    this.note(&origins, &Outcome::Acknowledged);
                    for origin in &origins {
                        this.finish(origin, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Puts a finished mail back into the inbox, to be answered again. Returns
    /// whether it is there.
    pub fn reopen(&mut self, message: Message, cx: &mut Context<Self>) -> bool {
        let origin = message.origin.clone();
        // The read mark of an answer may still be on its way.
        if self.progress(&origin) != Progress::Open {
            self.status = "보낸 답을 아직 정리하고 있습니다. 잠시 뒤에 다시 눌러 주세요".into();
            cx.notify();
            return false;
        }
        if self.mail(&origin).is_none() {
            self.note(std::slice::from_ref(&origin), &Outcome::TakenBack);
            self.finished.remove(&origin);
            self.undone.remove(&origin);
            self.reopened.insert(origin.clone(), Instant::now());
            self.seen.insert(origin.clone());
            let id = message.id;
            self.mails.push(Mail::new(message));
            self.sort();
            self.status = "받은 메일로 되돌렸습니다".into();
            self.undo(vec![(id, origin)], cx);
            cx.notify();
        }
        true
    }

    /// Makes mail that was taken back unread in pager. Until pager can, all mail
    /// is listed to find it.
    fn undo(&mut self, mails: Vec<(i64, Origin)>, cx: &mut Context<Self>) {
        if mails.is_empty() || is_recent(self.unable_to_undo) {
            return;
        }
        let (ids, origins): (Vec<i64>, Vec<Origin>) = mails.into_iter().unzip();
        // An answer meanwhile would be marked as read first, and then undone.
        self.running.extend(origins.iter().cloned());
        let pager = self.pager.clone();
        let undone = cx
            .background_executor()
            .spawn(async move { pager.mark_unread(&ids) });
        cx.spawn(async move |this, cx| {
            let undone = undone.await;
            // Fails only when the app is shutting down.
            let _ = this.update(cx, |this, cx| {
                for origin in &origins {
                    this.running.remove(origin);
                }
                match undone {
                    Ok(()) => {
                        let now = Instant::now();
                        this.undone
                            .extend(origins.into_iter().map(|origin| (origin, now)));
                    }
                    Err(_) => this.unable_to_undo = Some(Instant::now()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Whether pager lists some mail as read that is in the inbox here.
    fn needs_everything(&self) -> bool {
        self.record
            .taken_back()
            .any(|origin| !self.undone.contains_key(origin))
    }

    fn can_wait(&self) -> bool {
        self.list_problem.is_none()
            && self.register_problem.is_none()
            && !self.needs_everything()
            && !is_recent(self.unable_to_wait)
    }

    fn sort(&mut self) {
        self.mails
            .sort_by_key(|mail| std::cmp::Reverse(mail.message.id));
    }

    /// Records what became of `origins`.
    fn note(&mut self, origins: &[Origin], outcome: &Outcome) {
        let at = Timestamp::now();
        let entries = origins.iter().map(|origin| Entry {
            origin: origin.clone(),
            at,
            outcome: outcome.clone(),
        });
        let failed = self.record.add(entries).err();
        self.record_problem =
            failed.map(|error| format!("지난 메일의 기록을 남기지 못했습니다: {error:#}").into());
    }

    /// Carries on with the answers that are not finished.
    fn retry(&mut self, cx: &mut Context<Self>) {
        let unfinished: Vec<Outgoing> = self.outbox.outgoing().to_vec();
        for outgoing in unfinished {
            if !self.running.contains(&outgoing.origin) {
                self.deliver(outgoing, false, cx);
            }
        }
    }

    /// Reads the inbox.
    pub fn refresh(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let due = self
            .registered_at
            .is_none_or(|at| at.elapsed() >= REGISTER_EVERY);
        if due && let Err(error) = self.record.prune(Timestamp::now()) {
            self.record_problem = Some(format!("{error:#}").into());
        }
        let (pager, root) = (self.pager.clone(), self.root.clone());
        let everything = self.needs_everything();
        let began = Instant::now();
        let listed = cx.background_executor().spawn(async move {
            let registered = due.then(|| pager.register(&root));
            let listed = if everything {
                pager.list_all()
            } else {
                pager.list()
            };
            (registered, listed)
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
                        this.receive(messages, everything, began, cx);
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

    /// Takes a listing, oldest first. It is of the unread mail unless it holds
    /// `everything`, and it `began` before pager was asked.
    fn receive(
        &mut self,
        messages: Vec<Message>,
        everything: bool,
        began: Instant,
        cx: &mut Context<Self>,
    ) {
        let ids = messages.iter().map(|message| message.id);
        self.newest = ids.max().unwrap_or(0).max(self.newest);
        if everything {
            let is_read = |message: &&Message| {
                message.read
                    && self.record.is_taken_back(&message.origin)
                    && !self.running.contains(&message.origin)
            };
            let read: Vec<(i64, Origin)> = messages
                .iter()
                .filter(is_read)
                .map(|message| (message.id, message.origin.clone()))
                .collect();
            // The rest is unread, or gone from pager.
            let waiting = self.record.taken_back().filter(|origin| {
                !self.running.contains(origin)
                    && self.reopened.get(origin).is_none_or(|at| *at < began)
                    && read.iter().all(|(_, other)| other != *origin)
            });
            let waiting = waiting.map(|origin| (origin.clone(), began));
            self.undone.extend(waiting.collect::<Vec<_>>());
            self.undo(read, cx);
        }
        let mut known: HashMap<Origin, Mail> = self
            .mails
            .drain(..)
            .map(|mail| (mail.origin().clone(), mail))
            .collect();
        let mut new = Vec::new();
        for message in messages.into_iter().rev() {
            if message.read && !self.record.is_taken_back(&message.origin) {
                continue;
            }
            // pager has the answer already, and only the read mark is missing.
            let answered = self
                .outbox
                .get(&message.origin)
                .is_some_and(|out| out.stored);
            if answered || self.finished.contains(&message.origin) {
                continue;
            }
            if let Some(mut mail) = known.remove(&message.origin) {
                // Where an answer goes changes with the sender's name. The text
                // stays the one on screen, because that is what gets signed.
                let shown = std::mem::replace(&mut mail.message, message);
                mail.message.body = shown.body;
                mail.message.approval_wanted = shown.approval_wanted;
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
        for (origin, mail) in known {
            // The listing began before the mail was taken back.
            let is_unread = self.undone.get(&origin).is_some_and(|at| *at <= began);
            let is_taken_back = self.record.is_taken_back(&origin);
            if !everything && is_taken_back && !is_unread {
                self.mails.push(mail);
                self.sort();
            } else {
                if !everything && is_taken_back {
                    // It was read elsewhere. Without this a restart would take
                    // it back again.
                    self.note(std::slice::from_ref(&origin), &Outcome::Acknowledged);
                }
                self.forget(&origin);
            }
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
                ..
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
                .spawn(async move { pager.mark_read(&[message]) })
                .await;
            // Fails only when the app is shutting down.
            let _ = this.update(cx, |this, cx| {
                this.running.remove(&origin);
                let done = marked.and_then(|()| this.outbox.remove(&origin));
                // The next retry marks it. The person is done with the mail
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
            Sent::Stored {
                verdict: Some(Verdict::Worthless(why)),
                ..
            } => {
                // The session waits for a decision that counts.
                self.running.remove(origin);
                self.take_back(origin);
                let problem = format!("답은 갔지만 승인이나 거절로 인정되지 않았습니다: {why}");
                self.problems.insert(origin.clone(), problem.into());
                cx.emit(Announcement::NotAccepted {
                    origin: origin.clone(),
                    to: to.to_owned(),
                    reason: why,
                });
                self.check_key(cx);
                cx.notify();
                return false;
            }
            Sent::Stored { notes, verdict } => {
                let asked = |out: &Outgoing| out.reply.question.is_some();
                let mut status = stored_status(to, &notes);
                status.push_str(match verdict {
                    None if self.outbox.get(origin).is_some_and(asked) => {
                        ". 서명하지 않아 승인이나 거절로 인정되지 않습니다"
                    }
                    Some(Verdict::Counts) => ". pager가 서명을 확인했습니다",
                    Some(Verdict::Later) => ". 서명은 받는 기기가 확인합니다",
                    Some(Verdict::Worthless(_)) | None => "",
                });
                self.status = status.into();
                self.answered += 1;
                // Before the outbox forgets the answer, so that a crash in
                // between only records it again.
                if let Some(out) = self.outbox.get(origin).cloned() {
                    let outcome = Outcome::Answered {
                        event: out.reply.event,
                        body: out.reply.body,
                        data: out.data,
                        decision: out.reply.signed.map(|signed| signed.decision),
                    };
                    self.note(std::slice::from_ref(origin), &outcome);
                }
                if let Err(error) = self.outbox.stored(origin) {
                    self.outbox_problem = Some(format!("{error:#}").into());
                }
                self.finish(origin, cx);
                let rest = self.closed_with.remove(origin).unwrap_or_default();
                // What the person began to write meanwhile is kept.
                let is_closed = |mail: &&Mail| {
                    rest.contains(mail.origin())
                        && self.progress(mail.origin()) == Progress::Open
                        && !self.has_draft(mail)
                };
                let rest = self.mails.iter().filter(is_closed);
                let rest: Vec<_> = rest
                    .map(|mail| (mail.message.id, mail.origin().clone()))
                    .collect();
                if !rest.is_empty() {
                    self.close(rest, None, cx);
                }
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
                // Finds out where an answer goes now.
                self.refresh(cx).detach();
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

fn is_recent(at: Option<Instant>) -> bool {
    at.is_some_and(|at| at.elapsed() < ASK_AGAIN)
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
    // The caller says it in the words of the app.
    let is_verdict = |note: &&String| note.contains("judged on arrival");
    let notes: Vec<&String> = notes.iter().filter(|note| !is_verdict(note)).collect();
    // pager's words for a recipient whose session ended or never was.
    let unread =
        |note: &&String| note.contains("session is gone") || note.contains("nothing holds");
    if notes.iter().any(unread) {
        format!("{to}에게 남겼지만, 지금은 읽을 세션이 없습니다")
    } else if notes.is_empty() {
        format!("{to}에게 보냈습니다")
    } else {
        format!(
            "{to}에게 보냈습니다 ({})",
            notes
                .into_iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(" ")
        )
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
        Announcement, Files, Inbox, Progress, announce, new_event, register_problem, stored_status,
    };
    use crate::domain::approval::Decision;
    use crate::domain::message::{Origin, Reply};
    use crate::domain::outcome::{Entry, Outcome};
    use crate::domain::surface::tests::{COMPARE, find};
    use crate::domain::triage::Kind;
    use crate::store::approval::tests::fake as fake_signer;
    use crate::store::outbox::{Outbox, Outgoing};
    use crate::store::pager::Pager;
    use crate::store::pager::tests::fake;

    /// Lists messages 1 to `count` until each is read, and logs every answer.
    /// Files named after a failure switch it on.
    const PAGER: &str = r#"
dir=$(dirname "$0")
case $1 in
alias) [ -e "$dir/nameless" ] && { echo "pager: busy" >&2; exit 1; }; exit 0 ;;
ls) echo "$*" >> "$dir/listed"
    [ -e "$dir/unlistable" ] && { echo "pager: database is locked (5)" >&2; exit 1; }
    sep=''; printf '['
    for id in $(seq 1 $(cat "$dir/count")); do
      state=waiting
      if [ -e "$dir/read-$id" ]; then [ "$2" = --waiting ] && continue; state=seen; fi
      kind=update; [ -e "$dir/notice-$id" ] && kind=result
      session=s; [ -e "$dir/apart" ] && session=s$id
      to='"a"'; [ -e "$dir/deaf" ] && to=null
      body="\"mail $id\""; [ -e "$dir/body-$id" ] && body=$(cat "$dir/body-$id")
      asks=false; [ -e "$dir/asks" ] && asks=true
      printf '%s{"approval_wanted":%s,"id":%s,"origin_store":"o","origin_id":%s,"sender_label":"a","created_at":"2026-12-23T06:48:31.413Z","state":"%s","event_kind":"%s","reply_to":%s,"reply_session":"%s","src_peer":null,"body":%s}' "$sep" $asks $id $id $state $kind "$to" $session "$body"
      sep=','
    done; printf ']'
    [ -e "$dir/more" ] && { rm "$dir/more"; echo $(($(cat "$dir/count") + 1)) > "$dir/count"; }; exit 0 ;;
approval) [ -e "$dir/registered" ] || { echo "pager: no key" >&2; exit 1; }
    echo "file: x"; echo "key:  SHA256:$("$dir/sign" public "$dir/approval-signer" | openssl dgst -sha256 -binary | openssl base64 | tr -d =) me" ;;
wait) echo "$3" >> "$dir/waits"
    [ -e "$dir/old" ] && exit 1
    [ -e "$dir/quiet" ] && { rm "$dir/quiet"; echo timeout; exit 0; }
    [ -e "$dir/wrong" ] && { echo ready; exit 0; }
    [ $(cat "$dir/count") -gt $3 ] && echo ready; exit 0 ;;
read) if [ "$2" = --undo ]; then
      echo "$*" >> "$dir/undone"
      [ -e "$dir/old" ] && { echo "pager: flag provided but not defined: -undo" >&2; exit 1; }
      for id in "$@"; do [ "$id" = --session ] && break; rm -f -- "$dir/read-$id"; done; exit 0
    fi
    [ -e "$dir/unreadable" ] && { echo busy >&2; exit 1; }
    echo "$*" >> "$dir/reads"
    for id in "$@"; do [ "$id" = --session ] && break; touch "$dir/read-$id"; done ;;
send) echo "$*" >> "$dir/sent"
    [ -e "$dir/killed" ] && kill -9 $$
    [ -e "$dir/taken" ] && exit 4
    [ -e "$dir/refused" ] && { echo "pager: too long" >&2; exit 1; }
    verdict=null; judged=''
    [ -e "$dir/verdict" ] && { verdict="\"$(cat "$dir/verdict")\""; judged='"note: this answer was judged on arrival"'; }
    echo '{"id":9,"to":"a","existing":false,"notes":['"$judged"'],"approval":'"$verdict"'}' ;;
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
            self.lines("sent")
        }

        /// What was logged in the file `name`.
        pub fn lines(&self, name: &str) -> Vec<String> {
            let text = std::fs::read_to_string(self.path(name)).unwrap_or_default();
            text.lines().map(str::to_owned).collect()
        }

        pub fn start(&self, cx: &mut TestAppContext) -> Entity<Inbox> {
            let inbox = self.start_unlisted(cx);
            cx.run_until_parked();
            inbox
        }

        /// The inbox before pager listed anything.
        pub fn start_unlisted(&self, cx: &mut TestAppContext) -> Entity<Inbox> {
            let inbox = cx.new(|cx| {
                let files = Files {
                    outbox: self.path("outbox.json"),
                    record: self.path("record.jsonl"),
                };
                let signer = fake_signer(self.dir.path());
                Inbox::new(self.pager.clone(), Path::new("/").into(), signer, files, cx)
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
            inbox.answer(&[origin(id)], None, cx)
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
    fn an_answer_closes_the_rest_of_its_row_except_for_drafts(cx: &mut TestAppContext) {
        let fixture = Fixture::new(3);
        let inbox = fixture.start(cx);
        inbox.update(cx, |inbox, cx| {
            inbox.write(&origin(3), "네".into(), cx);
            assert!(inbox.answer(&[origin(3), origin(2), origin(1)], None, cx));
            inbox.write(&origin(1), "쓰는 중".into(), cx);
        });
        cx.run_until_parked();
        assert_eq!(ids(&inbox, cx), [1]);
    }

    /// An inbox with one question for approval, whose key pager knows.
    fn asked_for_approval(fixture: &Fixture, cx: &mut TestAppContext) -> Entity<Inbox> {
        fixture.on("asks");
        fixture.on("registered");
        let inbox = fixture.start(cx);
        inbox.update(cx, |inbox, cx| inbox.check_key(cx));
        cx.run_until_parked();
        inbox
    }

    fn decide(inbox: &Entity<Inbox>, decision: Decision, cx: &mut TestAppContext) -> bool {
        let asked = inbox.update(cx, |inbox, cx| inbox.decide(&origin(1), decision, cx));
        cx.run_until_parked();
        asked
    }

    #[gpui_kit::test]
    fn a_decision_is_signed_and_sent(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        let inbox = asked_for_approval(&fixture, cx);
        std::fs::write(fixture.path("verdict"), "approved").unwrap();
        inbox.update(cx, |inbox, cx| {
            inbox.write(&origin(1), "18시 이후에".into(), cx);
            assert!(inbox.decide(&origin(1), Decision::Approve, cx));
            assert_eq!(inbox.progress(&origin(1)), Progress::Signing);
            assert!(inbox.has_unsent_drafts(), "it is not on disk yet");
            assert!(
                !inbox.decide(&origin(1), Decision::Decline, cx),
                "one at a time"
            );
        });
        cx.run_until_parked();
        assert_eq!(ids(&inbox, cx), [0; 0]);
        inbox.read_with(cx, |inbox, _| {
            let status = inbox.status().as_ref();
            assert_eq!(status, "a에게 보냈습니다. pager가 서명을 확인했습니다");
        });
        let sent = fixture.sent().join("\n");
        assert!(sent.contains("--in-reply-to o/1 --decision approve --signed-at 1"));
        assert!(sent.ends_with("-- a 승인합니다\n\n18시 이후에"), "{sent}");
        assert!(fixture.lines("reasons")[0].contains("mail 1"));
    }

    #[gpui_kit::test]
    fn a_decision_that_does_not_count_leaves_the_question(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        let inbox = asked_for_approval(&fixture, cx);
        inbox.update(cx, |inbox, cx| inbox.write(&origin(1), "네".into(), cx));
        for (word, said) in [("late", "한 시간"), ("repeated", "이미 결정한")] {
            std::fs::write(fixture.path("verdict"), word).unwrap();
            assert!(decide(&inbox, Decision::Decline, cx));
            poll(cx);
            inbox.read_with(cx, |inbox, _| {
                assert!(inbox.problem(&origin(1)).unwrap().contains(said));
                assert_eq!(inbox.progress(&origin(1)), Progress::Open);
                assert_eq!(inbox.words(&origin(1)), "네");
                assert!(inbox.outcomes(&origin(1)).is_empty());
            });
        }
        assert!(!fixture.path("read-1").exists());
        let heard = fixture.heard.borrow();
        assert!(matches!(
            heard.last(),
            Some(Announcement::NotAccepted { .. })
        ));
    }

    #[gpui_kit::test]
    fn what_is_signed_is_what_is_on_screen(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        fixture.body(1, "빌드 폴더를 비울까요?");
        let inbox = asked_for_approval(&fixture, cx);
        // Any process of the person can write into the store of pager.
        fixture.body(1, "운영 테이블을 지울까요?");
        inbox.update(cx, |inbox, cx| inbox.refresh(cx)).detach();
        cx.run_until_parked();
        inbox.read_with(cx, |inbox, _| {
            let mail = &inbox.mails()[0];
            assert_eq!(mail.message.body, "빌드 폴더를 비울까요?");
            assert_eq!(mail.message.body, mail.text);
        });
    }

    #[gpui_kit::test]
    fn nothing_goes_without_a_signature(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        let inbox = asked_for_approval(&fixture, cx);
        fixture.on("refuse");
        assert!(decide(&inbox, Decision::Approve, cx));
        inbox.read_with(cx, |inbox, _| {
            assert!(inbox.problem(&origin(1)).unwrap().contains("취소됨"));
            assert_eq!(inbox.progress(&origin(1)), Progress::Open);
        });
        fixture.off("refuse");
        fixture.off("registered");
        inbox.update(cx, |inbox, cx| inbox.check_key(cx));
        cx.run_until_parked();
        assert!(!decide(&inbox, Decision::Approve, cx), "it would not count");
        assert!(fixture.sent().is_empty());
        assert!(reply(&inbox, 1, "왜요?", cx), "words need no signature");
        assert!(fixture.sent()[0].ends_with("--in-reply-to o/1 -- a 왜요?"));
        inbox.read_with(cx, |inbox, _| {
            assert!(inbox.status().contains("서명하지 않아"));
        });
    }

    #[gpui_kit::test]
    fn a_decision_goes_again_with_the_same_signature(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        let inbox = asked_for_approval(&fixture, cx);
        fixture.on("killed");
        inbox.update(cx, |inbox, cx| inbox.write(&origin(1), "네".into(), cx));
        assert!(decide(&inbox, Decision::Approve, cx));
        drop(inbox);
        let inbox = fixture.start(cx);
        inbox.read_with(cx, |inbox, _| assert_eq!(inbox.words(&origin(1)), "네"));
        fixture.off("killed");
        poll(cx);
        let sent = fixture.sent().join("\n");
        let sent: Vec<&str> = sent.split("send ").filter(|it| !it.is_empty()).collect();
        assert!(sent.len() >= 2);
        assert!(
            sent.iter().all(|it| it.trim() == sent[0].trim()),
            "{sent:?}"
        );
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
            assert!(inbox.answer(&[origin(1)], None, cx));
            assert_eq!(inbox.progress(&origin(1)), Progress::Busy);
            assert!(!inbox.has_unsent_drafts(), "it is on disk");
            assert!(!inbox.answer(&[origin(1)], None, cx));
            assert!(!inbox.acknowledge(&[origin(1)], cx));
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
                question: None,
                signed: None,
            };
            let outgoing = Outgoing {
                origin: origin(1),
                message: 1,
                reply,
                data: None,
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
        let mut out = crate::store::outbox::tests::outgoing(false);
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
        inbox.update(cx, |inbox, cx| assert!(inbox.acknowledge(&[origin(2)], cx)));
        cx.run_until_parked();
        inbox.read_with(cx, |inbox, _| {
            assert!(inbox.problem(&origin(2)).unwrap().contains("busy"));
        });
        fixture.off("unreadable");
        inbox.update(cx, |inbox, cx| inbox.acknowledge(&[origin(2)], cx));
        cx.run_until_parked();
        assert_eq!(ids(&inbox, cx), [1]);
        inbox.read_with(cx, |inbox, _| assert_eq!(inbox.status(), "확인했습니다"));
        inbox.update(cx, |inbox, cx| inbox.acknowledge(&[origin(1)], cx));
        cx.run_until_parked();
        inbox.read_with(cx, |inbox, _| {
            assert_eq!(inbox.status(), "답하지 않고 넘겼습니다");
        });
        assert!(fixture.sent().is_empty());
        inbox.read_with(cx, |inbox, _| assert_eq!(inbox.answered(), 0));
    }

    #[gpui_kit::test]
    fn several_notices_are_acknowledged_with_one_command(cx: &mut TestAppContext) {
        let fixture = Fixture::new(3);
        let inbox = fixture.start(cx);
        fixture.on("unreadable");
        let both = [origin(1), origin(3)];
        inbox.update(cx, |inbox, cx| assert!(inbox.acknowledge(&both, cx)));
        cx.run_until_parked();
        inbox.read_with(cx, |inbox, _| {
            assert!(both.iter().all(|origin| inbox.problem(origin).is_some()));
            assert!(inbox.outcomes(&origin(1)).is_empty());
        });
        fixture.off("unreadable");
        inbox.update(cx, |inbox, cx| inbox.acknowledge(&both, cx));
        cx.run_until_parked();
        assert_eq!(ids(&inbox, cx), [2]);
        assert_eq!(fixture.lines("reads"), ["read 3 1 --session s"]);
        inbox.read_with(cx, |inbox, _| {
            assert_eq!(inbox.status(), "2개를 확인했습니다");
            for origin in &both {
                let entries = inbox.outcomes(origin);
                assert_eq!(entries.last().unwrap().outcome, Outcome::Acknowledged);
            }
        });
    }

    #[gpui_kit::test]
    fn records_the_answer_and_what_was_chosen(cx: &mut TestAppContext) {
        let fixture = Fixture::new(2);
        fixture.body(1, &format!("비교\n```a2ui\n{COMPARE}\n```"));
        fixture.body(2, &format!("비교\n```a2ui\n{COMPARE}\n```"));
        let inbox = fixture.start(cx);
        inbox.update(cx, |inbox, cx| {
            for id in [1, 2] {
                let surface = inbox.mail(&origin(id)).unwrap().surface.clone().unwrap();
                let mut surface = surface.borrow_mut();
                let (pick, send) = (find(&surface, "pick"), find(&surface, "send"));
                surface.enter(pick, serde_json::json!(["b"])).unwrap();
                let choice = surface.choice(send).unwrap();
                drop(surface);
                inbox.write(&origin(id), "여백 때문에".into(), cx);
                // The second goes without the choice.
                assert!(inbox.answer(&[origin(id)], (id == 1).then_some(&choice), cx));
            }
        });
        cx.run_until_parked();
        // A restart reads the same.
        for inbox in [inbox, fixture.start(cx)] {
            inbox.read_with(cx, |inbox, _| {
                let kept = |id| match inbox.outcomes(&origin(id)) {
                    [
                        Entry {
                            outcome: Outcome::Answered { body, data, .. },
                            ..
                        },
                    ] => (body.clone(), data.clone()),
                    other => panic!("{other:?}"),
                };
                let (body, data) = kept(1);
                assert!(body.starts_with("시안 b 선택. 메모:\n\n여백 때문에\n\n```a2ui"));
                assert_eq!(data.unwrap()["pick"], serde_json::json!(["b"]));
                assert_eq!(kept(2), ("여백 때문에".into(), None));
            });
        }
    }

    #[gpui_kit::test]
    fn a_finished_mail_can_be_answered_again(cx: &mut TestAppContext) {
        let fixture = Fixture::new(3);
        let inbox = fixture.start(cx);
        let message = inbox.read_with(cx, |inbox, _| inbox.mails()[1].message.clone());
        assert!(reply(&inbox, 2, "네", cx));
        inbox.update(cx, |inbox, cx| {
            assert!(inbox.reopen(message, cx));
            assert_eq!(inbox.progress(&origin(2)), Progress::Busy, "being undone");
        });
        assert_eq!(ids(&inbox, cx), [3, 2, 1], "at its old place");
        cx.run_until_parked();
        assert_eq!(fixture.lines("undone"), ["read --undo 2 --session s"]);
        poll(cx);
        assert_eq!(ids(&inbox, cx), [3, 2, 1]);
        assert!(reply(&inbox, 2, "아니요", cx));
        poll(cx);
        assert_eq!(ids(&inbox, cx), [3, 1]);
        let listed = fixture.lines("listed");
        assert!(listed.iter().all(|asked| asked.contains("--waiting")));
    }

    #[gpui_kit::test]
    fn mail_taken_back_before_an_update_is_undone_once(cx: &mut TestAppContext) {
        let fixture = Fixture::new(2);
        fixture.on("old");
        let inbox = fixture.start(cx);
        let message = inbox.read_with(cx, |inbox, _| inbox.mails()[1].message.clone());
        assert!(reply(&inbox, 1, "네", cx));
        inbox.update(cx, |inbox, cx| assert!(inbox.reopen(message, cx)));
        cx.run_until_parked();
        poll(cx);
        assert_eq!(
            fixture.lines("undone").len(),
            1,
            "not again within a minute"
        );
        drop(inbox);

        fixture.off("old");
        let inbox = fixture.start(cx);
        poll(cx);
        poll(cx);
        assert_eq!(fixture.lines("undone").len(), 2);
        assert_eq!(ids(&inbox, cx), [2, 1]);
        assert!(fixture.lines("listed").pop().unwrap().contains("--waiting"));
    }

    #[gpui_kit::test]
    fn mail_taken_back_and_then_read_elsewhere_leaves(cx: &mut TestAppContext) {
        let fixture = Fixture::new(2);
        let inbox = fixture.start(cx);
        let message = inbox.read_with(cx, |inbox, _| inbox.mails()[1].message.clone());
        assert!(reply(&inbox, 1, "네", cx));
        inbox.update(cx, |inbox, cx| assert!(inbox.reopen(message, cx)));
        cx.run_until_parked();
        fixture.on("read-1");
        poll(cx);
        assert_eq!(ids(&inbox, cx), [2]);
        let inbox = fixture.start(cx);
        assert_eq!(ids(&inbox, cx), [2], "nor does a restart bring it back");
    }

    #[gpui_kit::test]
    fn new_mail_is_there_without_waiting_for_the_next_poll(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        // The second comes right after the first listing.
        fixture.on("more");
        let inbox = fixture.start(cx);
        assert_eq!(ids(&inbox, cx), [2, 1]);
        assert_eq!(fixture.lines("waits"), ["1", "2"]);
        // This wait ended early, so for a while mail is only polled.
        fixture.count(3);
        poll(cx);
        assert_eq!(ids(&inbox, cx), [3, 2, 1]);
        assert_eq!(fixture.lines("waits").len(), 2);
    }

    #[gpui_kit::test]
    fn a_quiet_minute_is_followed_by_the_next_wait(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        fixture.on("quiet");
        fixture.start(cx);
        assert_eq!(fixture.lines("waits"), ["1", "1"]);
        assert_eq!(fixture.lines("listed").len(), 2);
    }

    #[gpui_kit::test]
    fn new_mail_that_is_not_listed_is_not_asked_for_without_end(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        fixture.on("wrong");
        let _inbox = fixture.start(cx);
        assert_eq!(fixture.lines("waits").len(), 1);
        poll(cx);
        assert_eq!(fixture.lines("waits").len(), 2);
    }

    #[gpui_kit::test]
    fn a_name_that_is_not_registered_is_tried_again_soon(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        fixture.on("nameless");
        let inbox = fixture.start(cx);
        assert_eq!(fixture.lines("waits"), [""; 0]);
        fixture.off("nameless");
        poll(cx);
        inbox.read_with(cx, |inbox, _| assert_eq!(inbox.trouble(), None));
    }

    #[gpui_kit::test]
    fn a_listing_from_before_does_not_hide_mail_taken_back_twice(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        let inbox = fixture.start(cx);
        let message = inbox.read_with(cx, |inbox, _| inbox.mails()[0].message.clone());
        reply(&inbox, 1, "네", cx);
        inbox.update(cx, |inbox, cx| assert!(inbox.reopen(message.clone(), cx)));
        cx.run_until_parked();
        reply(&inbox, 1, "아니요", cx);
        inbox.update(cx, |inbox, cx| {
            let began = std::time::Instant::now();
            assert!(inbox.reopen(message, cx));
            inbox.receive(Vec::new(), false, began, cx);
            assert_eq!(inbox.mails().len(), 1);
        });
    }

    #[gpui_kit::test]
    fn mail_that_cannot_be_listed_is_not_waited_for(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        fixture.on("unlistable");
        let inbox = fixture.start(cx);
        assert_eq!(fixture.lines("waits"), [""; 0]);
        fixture.off("unlistable");
        poll(cx);
        assert_eq!(ids(&inbox, cx), [1]);
        assert_eq!(fixture.lines("waits"), ["1"]);
    }

    #[gpui_kit::test]
    fn a_pager_that_cannot_undo_lists_all_mail(cx: &mut TestAppContext) {
        let fixture = Fixture::new(3);
        fixture.on("old");
        let inbox = fixture.start(cx);
        let message = inbox.read_with(cx, |inbox, _| inbox.mails()[1].message.clone());
        assert!(reply(&inbox, 2, "네", cx));
        assert_eq!(ids(&inbox, cx), [3, 1]);
        inbox.update(cx, |inbox, cx| assert!(inbox.reopen(message, cx)));
        assert_eq!(ids(&inbox, cx), [3, 2, 1], "at its old place");
        poll(cx);
        assert_eq!(ids(&inbox, cx), [3, 2, 1]);

        // After a restart pager still lists it as read.
        let inbox = fixture.start(cx);
        assert_eq!(ids(&inbox, cx), [3, 2, 1]);
        assert!(reply(&inbox, 2, "아니요", cx));
        poll(cx);
        assert_eq!(ids(&inbox, cx), [3, 1]);
        assert_eq!(fixture.sent().len(), 2);
        inbox.read_with(cx, |inbox, _| {
            assert_eq!(inbox.outcomes(&origin(2)).len(), 3);
        });
        let last = fixture.lines("listed").pop().unwrap();
        assert!(
            last.contains("--waiting"),
            "all mail is listed only while needed"
        );
    }

    #[gpui_kit::test]
    fn a_listing_from_before_does_not_take_back_mail_away(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        let inbox = fixture.start(cx);
        let message = inbox.read_with(cx, |inbox, _| inbox.mails()[0].message.clone());
        reply(&inbox, 1, "네", cx);
        let listing = inbox.update(cx, |inbox, cx| {
            // It asks for unread mail only.
            let listing = inbox.refresh(cx);
            assert!(inbox.reopen(message, cx));
            listing
        });
        listing.detach();
        cx.run_until_parked();
        assert_eq!(ids(&inbox, cx), [1]);
    }

    #[gpui_kit::test]
    fn an_answer_that_is_not_finished_keeps_its_mail_away(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        let inbox = fixture.start(cx);
        let message = inbox.read_with(cx, |inbox, _| inbox.mails()[0].message.clone());
        fixture.on("unreadable");
        reply(&inbox, 1, "네", cx);
        inbox.update(cx, |inbox, cx| assert!(!inbox.reopen(message, cx)));
        inbox.read_with(cx, |inbox, _| assert!(inbox.status().contains("잠시 뒤")));
        assert_eq!(ids(&inbox, cx), [0; 0]);
    }

    #[gpui_kit::test]
    fn a_damaged_record_does_not_stop_the_inbox(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        std::fs::write(fixture.path("record.jsonl"), "half").unwrap();
        let inbox = fixture.start(cx);
        assert_eq!(ids(&inbox, cx), [1]);
        inbox.read_with(cx, |inbox, _| {
            assert_eq!(inbox.trouble(), None, "the app works");
            let damaged = inbox.damaged().unwrap();
            assert!(damaged.contains(" record.damaged.jsonl "), "{damaged}");
        });
        assert!(reply(&inbox, 1, "네", cx));
        inbox.read_with(cx, |inbox, _| {
            assert_eq!(inbox.outcomes(&origin(1)).len(), 1);
        });
    }

    #[gpui_kit::test]
    fn a_listing_begun_before_does_not_bring_a_mail_back(cx: &mut TestAppContext) {
        let fixture = Fixture::new(2);
        let inbox = fixture.start(cx);
        inbox.update(cx, |inbox, cx| inbox.acknowledge(&[origin(2)], cx));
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
