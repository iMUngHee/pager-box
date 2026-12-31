//! The window: the list of mail, the open mail, and a way to answer it.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;

use crate::app::inbox::{Inbox, Progress};
use crate::domain::approval::Decision;
use crate::domain::message::{INBOX_NAME, Origin};
use crate::domain::offer::{Act, Offer, Preview, Situation, offer};
use crate::domain::stack::stack;
use crate::domain::surface::Choice;
use crate::domain::triage::{Kind, Mail, age};
use crate::ui::form::surface_view::{Pressed, SurfaceView};
use crate::ui::shared::art::Art;
use crate::ui::shared::reveal::bring_into_view;
use crate::ui::shared::theme;
use crate::ui::window::browse::{Browse, Browsed};
use crate::ui::window::message_view::{
    self, COLUMN, Line, TITLE_BAR, drag_area, from, heading, key_hints, side,
};

actions!(
    mail,
    [
        /// Does what the main button of the open mail does.
        Submit,
        /// Closes the open mail without an answer.
        Acknowledge,
        OpenNext,
        OpenPrevious,
        ReplyNext,
        ReplyPrevious,
        /// Moves the keyboard to the field for the person's own words.
        Write,
        /// Closes the dialog or the picture over the mail, or leaves the text field.
        Leave,
        /// Scrolls the open mail by a page.
        PageDown,
        PageUp,
        /// Moves the keyboard to the search field.
        Search,
        /// Moves the keyboard from the search field to what it found.
        EnterResults,
        /// Unfolds or folds the session the keyboard is on.
        Unfold,
        CloseWindow
    ]
);

const CONTEXT: &str = "Mail";
/// Below this the list and the margins shrink.
const NARROW: Pixels = px(1000.);
/// As tall as the text field with one line.
const CONTROL: Rems = rems(2.4);

/// Nobody can have read a mail that opened this recently.
const UNREAD: Duration = Duration::from_millis(400);
/// A held key repeats sooner than this.
const REPEAT: Duration = Duration::from_secs(1);

pub fn bind_keys(cx: &mut App) {
    // A letter is a command only while nothing is being written.
    let idle = Some("Mail && !Input && !PopupMenu && !PopoverContent");
    // A dialog is about the open mail, which stays until it is closed.
    let free = Some("Mail && !Input && !PopupMenu && !PopoverContent && !PartDialog");
    // A slider moves by these keys itself.
    let paging = Some("Mail && !Input && !PopupMenu && !PopoverContent && !PartSlider");
    let writing = Some("Mail > Input");
    // In a menu or a calendar, Escape closes that.
    let leaving = Some("(Mail > Input) && !Combobox && !PopoverContent");
    cx.bind_keys([
        KeyBinding::new("j", OpenNext, free),
        KeyBinding::new("k", OpenPrevious, free),
        KeyBinding::new("shift-j", ReplyNext, Some("MailList")),
        KeyBinding::new("shift-k", ReplyPrevious, Some("MailList")),
        KeyBinding::new("down", OpenNext, Some("MailList")),
        KeyBinding::new("up", OpenPrevious, Some("MailList")),
        KeyBinding::new("e", Acknowledge, free),
        KeyBinding::new("r", Write, free),
        KeyBinding::new("enter", Write, Some("MailList")),
        // Space presses the button or option that has the focus.
        KeyBinding::new("space", PageDown, Some("MailList")),
        KeyBinding::new("shift-space", PageUp, Some("MailList")),
        KeyBinding::new("pagedown", PageDown, paging),
        KeyBinding::new("pageup", PageUp, paging),
        KeyBinding::new("escape", Leave, idle),
        KeyBinding::new("escape", Leave, leaving),
        KeyBinding::new("cmd-enter", Submit, Some(CONTEXT)),
        KeyBinding::new("cmd-enter", Submit, writing),
        KeyBinding::new("cmd-enter", Submit, Some("Mail > Combobox")),
        KeyBinding::new("cmd-f", Search, Some(CONTEXT)),
        KeyBinding::new("cmd-f", Search, writing),
        KeyBinding::new("down", EnterResults, Some("MailSearch > Input")),
        KeyBinding::new("shift-j", ReplyNext, Some("MailList")),
        KeyBinding::new("shift-k", ReplyPrevious, Some("MailList")),
        KeyBinding::new("down", OpenNext, Some("PastList")),
        KeyBinding::new("up", OpenPrevious, Some("PastList")),
        KeyBinding::new("enter", Unfold, Some("PastList")),
        KeyBinding::new("space", PageDown, Some("PastList")),
        KeyBinding::new("shift-space", PageUp, Some("PastList")),
        KeyBinding::new("cmd-w", CloseWindow, Some(CONTEXT)),
    ]);
}

/// The mail on screen.
struct Open {
    /// The newest of the row, which an answer goes to.
    origin: Origin,
    /// All mail of the row, newest first. More than one only for notices.
    row: Vec<Origin>,
    /// Its place in the list, for opening its neighbour once it is gone.
    place: usize,
    /// Its place among the children of the list, which include the headings.
    item: usize,
    /// Begins at the top for each mail.
    scroll: ScrollHandle,
    surface: Option<(Entity<SurfaceView>, [Subscription; 2])>,
    /// The mail of the row that a search found.
    found: Option<Found>,
}

struct Found {
    origin: Origin,
    /// Whether the panel still has to scroll to it.
    is_due: Rc<Cell<bool>>,
}

pub struct MailWindow {
    inbox: Entity<Inbox>,
    browse: Entity<Browse>,
    open: Option<Open>,
    reply: Entity<TextareaState>,
    focus: FocusHandle,
    list_focus: FocusHandle,
    list_scroll: ScrollHandle,
    /// The mail a notification asked for before it was listed.
    wanted: Option<Origin>,
    /// When a mail opened by itself after the one before it was done.
    advanced_at: Option<Instant>,
    /// When a key last finished a mail, until that key is released.
    finishing_key: Option<Instant>,
    /// Whether the answer on screen was just copied.
    copied: bool,
    _subscriptions: [Subscription; 5],
}

impl MailWindow {
    pub fn new(inbox: Entity<Inbox>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let reply = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 6));
        let browse = cx.new(|cx| Browse::new(inbox.clone(), window, cx));
        let subscriptions = [
            cx.observe_in(&inbox, window, |this, _, window, cx| {
                this.follow(window, cx);
            }),
            cx.observe(&browse, |_, _, cx| cx.notify()),
            cx.subscribe_in(&browse, window, |this, _, event, window, cx| match event {
                Browsed::Open(origin) => {
                    this.show(origin, window, cx);
                    this.point_out(origin);
                    this.see(window, cx);
                }
                Browsed::Closed => {
                    if let Some(open) = &mut this.open {
                        open.found = None;
                    }
                    this.see(window, cx);
                }
                Browsed::Left => window.focus(&this.list_focus, cx),
            }),
            cx.subscribe(&reply, |this, reply, event, cx| {
                if let (InputEvent::Change, Some(open)) = (event, &this.open) {
                    let words = reply.read(cx).value().to_string();
                    let origin = open.origin.clone();
                    this.copied = false;
                    this.inbox
                        .update(cx, |inbox, cx| inbox.write(&origin, words, cx));
                }
            }),
            // Mail that arrived behind other windows counts as new until then.
            cx.observe_window_activation(window, |this, window, cx| {
                this.see(window, cx);
                // The person may come back from registering the key.
                this.check_key(cx);
            }),
        ];
        let mut this = Self {
            inbox,
            browse,
            open: None,
            reply,
            focus: cx.focus_handle(),
            list_focus: cx.focus_handle().tab_stop(true),
            list_scroll: ScrollHandle::new(),
            wanted: None,
            advanced_at: None,
            finishing_key: None,
            copied: false,
            _subscriptions: subscriptions,
        };
        this.follow(window, cx);
        window.focus(&this.list_focus, cx);
        this
    }

    /// The rows of the list, each with its mail, newest first.
    fn rows(&self, cx: &App) -> Vec<Vec<Origin>> {
        let inbox = self.inbox.read(cx);
        let open = self.open.as_ref().map_or(&[][..], |open| &open.row);
        // What was written goes to one notice, and stays with it.
        let is_alone = |mail: &Mail| mail.surface.is_some() || inbox.has_draft(mail);
        let notices = stack(inbox.of_kind(Kind::Notice), open, is_alone);
        let questions = inbox.of_kind(Kind::Question).map(|mail| vec![mail]);
        questions
            .chain(notices)
            .map(|row| row.iter().map(|mail| mail.origin().clone()).collect())
            .collect()
    }

    /// The place of the row at `place` among the children of the list.
    fn item(&self, place: usize, cx: &App) -> usize {
        let questions = self.inbox.read(cx).of_kind(Kind::Question).count();
        place + usize::from(questions > 0) + usize::from(place >= questions)
    }

    /// Keeps the open mail while it is in the inbox, and then opens the next.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.inbox.read(cx).is_loading()
            && let Some(wanted) = self.wanted.take()
        {
            self.show(&wanted, window, cx);
        }
        let rows = self.rows(cx);
        let open = self.open.as_ref();
        let place = open.and_then(|open| rows.iter().position(|row| row.contains(&open.origin)));
        let item = place.map_or(0, |place| self.item(place, cx));
        if let (Some(open), Some(place)) = (&mut self.open, place) {
            open.place = place;
            open.row = rows[place].clone();
            let before = std::mem::replace(&mut open.item, item);
            // Mail that arrives above does not push the open one out of sight.
            // A list the person scrolled away from it stays there.
            if before != item && in_sight(&self.list_scroll, before) {
                self.list_scroll.scroll_to_item(item);
            }
            self.update_surface(cx);
            cx.notify();
            return;
        }
        let questions = self.inbox.read(cx).of_kind(Kind::Question).count();
        let done = self.open.take();
        self.advanced_at = done.as_ref().map(|_| cx.background_executor().now());
        let browse = self.browse.read(cx);
        if done.is_some() && browse.is_active() && !browse.covers_mail() {
            // The person goes through the results, not through the inbox.
            let next = self.browse.update(cx, |browse, cx| browse.next_waiting(cx));
            if let Some(next) = next {
                self.show(&next, window, cx);
                self.point_out(&next);
                return;
            }
        }
        let next = done.map_or(0, |open| open.place);
        // A question left above matters more than a notice below.
        let last = if questions > 0 { questions } else { rows.len() };
        // One that is being sent or closed is about to leave.
        let inbox = self.inbox.read(cx);
        let is_leaving =
            |origin: &Origin| matches!(inbox.progress(origin), Progress::Busy | Progress::Signing);
        let is_free = |row: &&Vec<Origin>| !is_leaving(&row[0]);
        let (above, below) = rows.split_at(next.min(last.saturating_sub(1)));
        let next = below.iter().chain(above.iter().rev()).find(is_free);
        match next.map(|row| row[0].clone()) {
            Some(origin) => self.show(&origin, window, cx),
            None => {
                self.reply
                    .update(cx, |reply, cx| reply.set_value("", window, cx));
                self.focus_list(window, cx);
            }
        }
        cx.notify();
    }

    /// Opens the mail a notification is about, once it is listed. It stays
    /// closed when it was answered meanwhile.
    pub fn request(&mut self, origin: &Origin, window: &mut Window, cx: &mut Context<Self>) {
        self.browse
            .update(cx, |browse, cx| browse.leave(window, cx));
        self.wanted = Some(origin.clone());
        self.follow(window, cx);
    }

    /// Opens a mail that is in the inbox.
    fn show(&mut self, origin: &Origin, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .open
            .as_ref()
            .is_some_and(|open| open.row.contains(origin))
        {
            return;
        }
        let rows = self.rows(cx);
        let Some(row) = rows.into_iter().find(|row| row.contains(origin)) else {
            return;
        };
        let origin = &row[0].clone();
        let inbox = self.inbox.read(cx);
        let Some(mail) = inbox.mail(origin) else {
            return;
        };
        let words = inbox.words(origin).to_owned();
        let local = mail.message.src_peer.is_none();
        let scroll = ScrollHandle::new();
        let surface = mail.surface.clone().map(|surface| {
            let scroll = scroll.clone();
            let view = cx.new(|cx| SurfaceView::new(surface, local, scroll, window, cx));
            let subscriptions = [
                cx.subscribe_in(&view, window, |this, _, Pressed(choice), _, cx| {
                    this.act_on_open(Act::Answer(Some(choice.clone())), cx);
                }),
                // This window draws the main button and what lies over the mail.
                cx.observe(&view, |_, _, cx| cx.notify()),
            ];
            (view, subscriptions)
        });
        let with_surface = surface.is_some();
        self.copied = false;
        self.open = Some(Open {
            origin: origin.clone(),
            row,
            place: 0,
            item: 0,
            scroll,
            surface,
            found: None,
        });
        // The row that was open may join others now.
        let rows = self.rows(cx);
        let place = rows.iter().position(|row| row.contains(origin));
        let place = place.unwrap_or_default();
        let item = self.item(place, cx);
        if let Some(open) = &mut self.open {
            (open.place, open.item) = (place, item);
        }
        let placeholder = if with_surface {
            "덧붙일 말"
        } else {
            "답장 쓰기"
        };
        self.reply.update(cx, |reply, cx| {
            reply.set_placeholder(placeholder, window, cx);
            reply.set_value(words, window, cx);
        });
        self.list_scroll.scroll_to_item(item);
        self.update_surface(cx);
        self.see(window, cx);
        self.check_key(cx);
        // A field of the mail before may have had the focus.
        self.focus_list(window, cx);
        cx.notify();
    }

    /// Marks `origin` in the open row, and scrolls to it. A mail that is alone
    /// needs neither.
    fn point_out(&mut self, origin: &Origin) {
        if let Some(open) = &mut self.open
            && open.row.len() > 1
            && open.row.contains(origin)
        {
            open.found = Some(Found {
                origin: origin.clone(),
                is_due: Rc::new(Cell::new(true)),
            });
        }
    }

    /// Moves the keyboard to the list on screen, unless the person is
    /// searching or reads past mail.
    fn focus_list(&self, window: &mut Window, cx: &mut Context<Self>) {
        let browse = self.browse.read(cx);
        if browse.is_typing(window, cx) || browse.covers_mail() {
            return;
        }
        if browse.is_active() {
            self.browse
                .update(cx, |browse, cx| browse.focus_list(window, cx));
        } else {
            window.focus(&self.list_focus, cx);
        }
    }

    /// The open mail, unless past mail is shown in its place.
    fn on_screen(&self, cx: &App) -> Option<&Open> {
        let is_covered = self.browse.read(cx).covers_mail();
        self.open.as_ref().filter(|_| !is_covered)
    }

    fn see(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(open) = self.on_screen(cx)
            && window.is_window_active()
        {
            let row = open.row.clone();
            self.inbox.update(cx, |inbox, cx| {
                for origin in &row {
                    inbox.see(origin, cx);
                }
            });
        }
    }

    /// Finds out whether the person can approve, when the open mail asks for it.
    fn check_key(&self, cx: &mut Context<Self>) {
        let inbox = self.inbox.read(cx);
        let mail = self.open.as_ref().and_then(|open| inbox.mail(&open.origin));
        if mail.is_some_and(|mail| mail.message.approval_wanted) {
            self.inbox.update(cx, |inbox, cx| inbox.check_key(cx));
        }
    }

    fn update_surface(&self, cx: &mut Context<Self>) {
        let Some(Open {
            origin,
            surface: Some((view, _)),
            ..
        }) = &self.open
        else {
            return;
        };
        let inbox = self.inbox.read(cx);
        let reachable = inbox
            .mail(origin)
            .is_some_and(|mail| mail.message.reply_to.is_some());
        let disabled = !reachable || inbox.progress(origin) != Progress::Open;
        view.update(cx, |view, cx| view.set_disabled(disabled, cx));
    }

    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.browse.read(cx).is_active() {
            self.browse
                .update(cx, |browse, cx| browse.step(by, window, cx));
            return;
        }
        let rows = self.rows(cx);
        let place = self.open.as_ref().map_or(0, |open| open.place);
        let next = place.checked_add_signed(by);
        if let Some(row) = next.and_then(|place| rows.get(place)) {
            self.show(&row[0], window, cx);
        }
    }

    fn write(&self, window: &mut Window, cx: &mut Context<Self>) {
        let origin = self.on_screen(cx).map(|open| &open.origin);
        let mail = origin.and_then(|origin| self.inbox.read(cx).mail(origin));
        if mail.is_some_and(|mail| mail.message.reply_to.is_some()) {
            self.reply.update(cx, |reply, cx| reply.focus(window, cx));
        }
    }

    fn reply_at(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.open.as_ref().map(|open| open.origin.clone());
        self.step(by, window, cx);
        if self
            .on_screen(cx)
            .is_some_and(|open| Some(&open.origin) != before.as_ref())
        {
            self.write(window, cx);
        }
    }

    /// What the bar offers for `mail` now.
    fn offer(&self, mail: &Mail, window: &Window, cx: &App) -> Offer {
        let open = self.open.as_ref();
        let view = open
            .and_then(|open| open.surface.as_ref())
            .map(|(view, _)| view.read(cx));
        offer(Situation {
            kind: mail.kind,
            can_answer: mail.message.reply_to.is_some(),
            words: self.inbox.read(cx).words(mail.origin()),
            wants_approval: mail.message.approval_wanted,
            can_sign: self.inbox.read(cx).can_sign(mail),
            main_button: view.and_then(SurfaceView::main_button),
            has_buttons: view.is_some_and(SurfaceView::has_buttons),
            pointed: view.and_then(|view| view.pointed_choice(window)),
            failed: self.inbox.read(cx).problem(mail.origin()).is_some(),
        })
    }

    fn current_offer(&self, window: &Window, cx: &App) -> Option<Offer> {
        let mail = self.inbox.read(cx).mail(&self.on_screen(cx)?.origin)?;
        Some(self.offer(mail, window, cx))
    }

    /// Does `act` for the mail of one row, newest first. All of it was on
    /// screen, so an answer to the newest closes the rest.
    fn act(&mut self, row: &[Origin], act: Act, cx: &mut Context<Self>) {
        self.inbox.update(cx, |inbox, cx| match act {
            Act::Answer(choice) => {
                inbox.answer(row, choice.as_ref(), cx);
            }
            Act::Decide(decision) => {
                // A question stands alone in its row.
                if let [origin, ..] = row {
                    inbox.decide(origin, decision, cx);
                }
            }
            Act::Acknowledge => {
                inbox.acknowledge(row, cx);
            }
        });
    }

    fn act_on_open(&mut self, act: Act, cx: &mut Context<Self>) {
        if let Some(open) = self.on_screen(cx) {
            let row = open.row.clone();
            // A click that was meant for the mail before.
            if !self.just_opened(cx) {
                self.act(&row, act, cx);
            }
        }
    }

    fn just_opened(&self, cx: &App) -> bool {
        let now = cx.background_executor().now();
        self.advanced_at.is_some_and(|at| now - at < UNREAD)
    }

    /// Does `act` for a key, unless the key is still held from the mail before
    /// or was pressed again before this one could be read.
    fn act_on_key(&mut self, act: Act, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let before = self.finishing_key.replace(now);
        if before.is_none_or(|at| now - at >= REPEAT) {
            self.act_on_open(act, cx);
        }
    }

    /// Closes the mail on screen without an answer. Past mail can bring it
    /// back, but not what was written, so a draft that can be sent stays.
    fn pass(&mut self, window: &Window, cx: &mut Context<Self>) {
        let origin = self.on_screen(cx).map(|open| &open.origin);
        let inbox = self.inbox.read(cx);
        let Some(mail) = origin.and_then(|origin| inbox.mail(origin)) else {
            return;
        };
        if inbox.progress(mail.origin()) != Progress::Open {
            return;
        }
        let is_main = self.offer(mail, window, cx).act == Some(Act::Acknowledge);
        if inbox.has_draft(mail) && !is_main {
            self.inbox.update(cx, |inbox, cx| {
                inbox.say(
                    "쓴 답이 있어 넘기지 않았습니다. 버리고 넘기려면 ⋯ 메뉴를 쓰세요",
                    cx,
                );
            });
            return;
        }
        self.act_on_key(Act::Acknowledge, cx);
    }

    /// Scrolls the mail on screen by `pages`.
    fn turn(&self, pages: f32, cx: &mut Context<Self>) {
        match self.on_screen(cx) {
            Some(open) => {
                let view = open.surface.as_ref().map(|(view, _)| view.read(cx));
                let dialog = view.and_then(SurfaceView::dialog_scroll);
                message_view::turn(dialog.unwrap_or(&open.scroll), pages);
            }
            None => self.browse.update(cx, |browse, cx| browse.turn(pages, cx)),
        }
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(act) = self.current_offer(window, cx).and_then(|offer| offer.act) {
            self.act_on_open(act, cx);
        }
    }

    /// Closes the dialog or the picture over the open mail. Whether there was
    /// one.
    fn close_top(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let open = self.on_screen(cx);
        let view = open.and_then(|open| open.surface.as_ref());
        view.is_some_and(|(view, _)| view.update(cx, |view, cx| view.close_top(window, cx)))
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_top(window, cx) {
            return;
        }
        let browse = self.browse.read(cx);
        // The first press leaves a field of the mail, and the next the search.
        if browse.is_active() && (browse.covers_mail() || browse.has_focus(window, cx)) {
            self.browse.update(cx, |browse, cx| browse.back(window, cx));
        } else if browse.is_active() {
            self.focus_list(window, cx);
        } else {
            window.focus(&self.list_focus, cx);
        }
    }

    fn give_up(&mut self, cx: &mut Context<Self>) {
        if let Some(open) = &self.open {
            let origin = open.origin.clone();
            self.inbox
                .update(cx, |inbox, cx| inbox.give_up(&origin, cx));
        }
    }

    fn copy(&mut self, choice: Option<&Choice>, cx: &mut Context<Self>) {
        if let Some(open) = &self.open {
            let words = self.inbox.read(cx).words(&open.origin);
            let text = crate::domain::surface::readable(choice, words);
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.copied = true;
            cx.notify();
        }
    }

    fn list(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let inbox = self.inbox.read(cx);
        let now = Timestamp::now();
        let zone = TimeZone::system();
        let reached = self.list_focus.is_focused(window) && window.last_input_was_keyboard();
        let rows = self.rows(cx);
        let mut groups: Vec<AnyElement> = Vec::new();
        for (kind, name) in [(Kind::Question, "답할 메일"), (Kind::Notice, "알림")] {
            let count = inbox.of_kind(kind).count();
            if count == 0 {
                continue;
            }
            groups.push(heading(name, count).into_any_element());
            let shown = rows.iter().filter_map(|row| {
                let mails = row.iter().filter_map(|origin| inbox.mail(origin));
                let mails: Vec<&Mail> = mails.collect();
                (mails.first()?.kind == kind).then_some(mails)
            });
            for row in shown {
                let when = age(row[0].message.created_at, now, &zone);
                groups.push(self.row(&row, inbox, when, reached, cx).into_any_element());
            }
        }
        let empty = groups.is_empty();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("list")
                    .key_context("MailList")
                    .track_focus(&self.list_focus)
                    .track_scroll(&self.list_scroll)
                    .role(accesskit::Role::ListBox)
                    .aria_label("받은 메일")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(groups),
            )
            .children(self.foot(cx))
            .child(past_entry(cx))
            .when(!empty, |side| {
                side.child(key_hints([
                    ("J", "다음"),
                    ("K", "이전"),
                    ("R", "답장"),
                    ("⇧ J/K", "이동해 답장"),
                    ("E", "넘기기"),
                    ("Space", "내리기"),
                ]))
            })
    }

    /// What is said below the list on screen: what does not work, and the
    /// result of the last action.
    fn foot(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let inbox = self.inbox.read(cx);
        // The empty panel says it instead.
        let is_said = self.open.is_none() && !self.browse.read(cx).covers_mail();
        let trouble = inbox.trouble().filter(|_| !is_said).cloned();
        let damaged = inbox.damaged().cloned();
        let status = Some(inbox.status().clone()).filter(|status| !status.is_empty());
        let foot = |color: u32, icon: Option<IconName>, text: SharedString| {
            div()
                .flex()
                .flex_none()
                .gap_2()
                .px(px(18.))
                .py(px(8.))
                .text_size(theme::SMALL)
                .text_color(rgb(color))
                .children(icon.map(|icon| Icon::new(icon).xsmall().mt(px(2.))))
                .child(div().flex_1().min_w_0().child(text))
        };
        let trouble = trouble
            .map(|text| foot(theme::WARNING, Some(IconName::TriangleAlert), text).id("trouble"));
        let damaged = damaged.map(|text| {
            let close = Button::new("dismiss-damaged")
                .ghost()
                .xsmall()
                .icon(IconName::Close)
                .tooltip("안내 닫기")
                .accessibility_label("안내 닫기")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.inbox.update(cx, |inbox, cx| inbox.dismiss_damaged(cx));
                }));
            foot(theme::WARNING, Some(IconName::TriangleAlert), text)
                .id("damaged")
                .child(close)
        });
        let status = status.map(|text| foot(theme::MUTED, None, text).id("status"));
        [trouble, damaged, status]
            .into_iter()
            .flatten()
            .map(IntoElement::into_any_element)
            .collect()
    }

    fn row(
        &self,
        row: &[&Mail],
        inbox: &Inbox,
        when: String,
        reached: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let mail = row[0];
        let origin = mail.origin().clone();
        let open = self.open.as_ref().is_some_and(|open| open.origin == origin);
        let mut notes: Vec<(SharedString, u32)> = Vec::new();
        if row.len() > 1 {
            notes.push((format!("외 {}개", row.len() - 1).into(), theme::INK));
        }
        notes.extend(message_view::state(inbox, mail));
        let line = Line {
            sender: mail.sender(),
            title: mail.title.clone(),
            event: mail.message.label(),
            from: from(&mail.sender(), mail.machine()),
            when,
            open,
            reached: open && reached,
            new: row.iter().any(|mail| !inbox.is_seen(mail.origin())),
            notes,
            inside: false,
            unfolded: None,
        };
        line.draw(("mail", mail.message.id as u64))
            .test_support()
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.show(&origin, window, cx);
                window.focus(&this.list_focus, cx);
                if event.click_count() == 2
                    && this.on_screen(cx).is_some_and(|open| open.origin == origin)
                {
                    this.write(window, cx);
                }
            }))
    }

    /// The menu of the open mail.
    fn menu(&self, mail: &Mail, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let body = mail.message.body.clone();
        let row = self.open.as_ref().map(|open| open.row.clone());
        let row = row.unwrap_or_default();
        let this = cx.weak_entity();
        let skip = match (mail.kind, self.inbox.read(cx).has_draft(mail)) {
            (_, true) => "쓴 답을 버리고 넘기기",
            (Kind::Question, false) => "답하지 않고 넘기기",
            (Kind::Notice, false) => "확인",
        };
        let skippable = self.inbox.read(cx).progress(mail.origin()) == Progress::Open;
        Button::new("more")
            .ghost()
            .small()
            .icon(IconName::Ellipsis)
            .accessibility_label("더 보기")
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let (this, body, row) = (this.clone(), body.clone(), row.clone());
                menu.item(PopupMenuItem::new(skip).disabled(!skippable).on_click(
                    move |_, _, cx| {
                        // Fails only when the window closed meanwhile.
                        let _ = this.update(cx, |this, cx| {
                            this.act(&row, Act::Acknowledge, cx);
                        });
                    },
                ))
                .item(PopupMenuItem::new("본문 복사").on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(body.clone()));
                }))
            })
    }

    /// Why the person cannot approve `mail` yet, or what its machine needs for
    /// that, with the commands that help.
    fn key_line(&self, mail: &Mail, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let line = |color| {
            div()
                .id("key")
                .text_size(theme::SMALL)
                .text_color(rgb(color))
        };
        let own = match self.inbox.read(cx).own_key()? {
            Ok(own) => own,
            Err(problem) => {
                let problem = format!("승인에 쓸 키를 준비하지 못했습니다: {problem}");
                return Some(line(theme::BAD).child(problem));
            }
        };
        let is_remote = mail.message.src_peer.is_some();
        if own.is_registered && !is_remote {
            return None;
        }
        let (color, text) = if is_remote {
            let machine = mail.machine();
            let text = format!("{machine}에 이 Mac의 승인 키가 등록되어 있어야 인정됩니다.");
            (theme::MUTED, text)
        } else {
            let text = "이 Mac에 승인 키를 등록해야 승인할 수 있습니다. 명령을 복사해 터미널에서 한 번 실행하고 돌아오세요.";
            (theme::WARNING, text.to_owned())
        };
        let commands = own.public.commands();
        let copy = Button::new("copy-commands")
            .ghost()
            .small()
            .label("등록 명령 복사")
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(commands.clone()));
                this.inbox.update(cx, |inbox, cx| {
                    inbox.say("등록 명령을 복사했습니다", cx);
                });
            }));
        let fingerprint = div()
            .text_color(rgb(theme::MUTED))
            .child(format!("키 지문 {}", own.public.fingerprint()));
        let text = div().flex_1().min_w_0().child(text).child(fingerprint);
        Some(
            line(color)
                .flex()
                .items_center()
                .gap_2()
                .child(text)
                .child(copy),
        )
    }

    fn bar(
        &self,
        mail: &Mail,
        narrow: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let inbox = self.inbox.read(cx);
        let progress = inbox.progress(mail.origin());
        let problem = inbox.problem(mail.origin()).cloned();
        let idle = progress == Progress::Open;
        let offer = self.offer(mail, window, cx);
        // An answer nobody touched holds what the sender filled in.
        let untouched = matches!(offer.act, Some(Act::Answer(Some(_))))
            && mail.surface.as_ref().is_some_and(|surface| {
                let surface = surface.borrow();
                surface.has_inputs() && !surface.is_touched()
            });
        let is_touched = mail.surface.as_ref();
        let is_touched = is_touched.is_some_and(|surface| surface.borrow().is_touched());
        let filled_in = mail.surface.as_ref();
        let filled_in = filled_in.is_some_and(|surface| !surface.borrow().is_blank());
        let choice = match &offer.act {
            Some(Act::Answer(choice)) => choice.clone(),
            _ => None,
        };
        let key = match offer.act {
            Some(Act::Acknowledge) => "E",
            _ => "⌘↩",
        };
        let small = || div().text_size(theme::SMALL);
        let to = mail.message.reply_to.as_deref().unwrap_or_default();
        let together = self.open.as_ref().map_or(1, |open| open.row.len());
        let as_written = offer.preview == Some(Preview::AsWritten);
        let as_written = as_written.then(|| {
            small()
                .id(if is_touched { "left-out" } else { "as-written" })
                .test_support()
                .truncate()
                .text_color(rgb(theme::MUTED))
                .child(if is_touched {
                    format!("{to}에게 쓴 글만 보냅니다. 고른 값은 보내지 않습니다")
                } else if together > 1 {
                    format!("{to}에게 쓴 글 그대로 보내고, 알림 {together}개를 모두 확인합니다")
                } else {
                    format!("{to}에게 쓴 글 그대로 보냅니다")
                })
        });
        let preview = match offer.preview {
            Some(Preview::Choice(content)) => Some((format!("{to}에게 보낼 내용"), content)),
            Some(Preview::Pointed(content)) => Some(("이 버튼을 누르면 보낼 내용".into(), content)),
            Some(Preview::AsWritten) | None => None,
        };
        let preview = preview.map(|(label, content)| {
            small()
                .flex()
                .gap(px(9.))
                .child(
                    div()
                        .flex_none()
                        .max_w(relative(0.4))
                        .truncate()
                        .text_color(rgb(theme::MUTED))
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .id("preview")
                                // Half a line more than four, which shows
                                // that the text goes on.
                                .max_h(rems(5.2))
                                .overflow_y_scroll()
                                .child(content.text),
                        )
                        // Below the text and not in it, so that a long text
                        // does not hide it.
                        .children(content.data.map(|data| {
                            div()
                                .id("data")
                                .max_h(rems(2.45))
                                .overflow_y_scroll()
                                .text_color(rgb(theme::MUTED))
                                .child(format!("함께 보내는 값: {data}"))
                        }))
                        .when(untouched, |preview| {
                            preview.child(div().text_color(rgb(theme::WARNING)).child(
                                if filled_in {
                                    "보낸 쪽이 미리 채운 값 그대로입니다"
                                } else {
                                    "아직 채운 항목이 없습니다"
                                },
                            ))
                        }),
                )
        });
        let view = self.open.as_ref().and_then(|open| open.surface.as_ref());
        let awaited = view.and_then(|(view, _)| Some((view.clone(), view.read(cx).awaited()?)));
        let hint = offer.hint.filter(|_| idle).map(|hint| match awaited {
            Some((view, part)) => div().flex().child(
                // A button of the library keeps its text in one line.
                small()
                    .id("missing")
                    .test_support()
                    .focusable()
                    .tab_index(0)
                    .role(accesskit::Role::Button)
                    .aria_label(hint.clone())
                    .min_w_0()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(transparent_black())
                    .focus_visible(|link| link.border_color(rgb(theme::ACCENT_INK)))
                    .text_color(rgb(theme::ACCENT_INK))
                    .underline()
                    .cursor_pointer()
                    .child(hint)
                    .on_click(move |_, window, cx| {
                        view.update(cx, |view, cx| view.lead_to(part, window, cx));
                    }),
            ),
            None => small().text_color(rgb(theme::MUTED)).child(hint),
        });
        let problem = problem.map(|problem| {
            let color = if idle { theme::BAD } else { theme::WARNING };
            let choice = choice.clone();
            small()
                .id("problem")
                .flex()
                .items_center()
                .gap_2()
                .text_color(rgb(color))
                .child(div().flex_1().min_w_0().child(problem))
                .when(progress == Progress::Unknown, |line| {
                    line.child(
                        Button::new("give-up")
                            .ghost()
                            .small()
                            .label("그만 확인하고 고치기")
                            .tooltip("이미 갔을 수 있어, 다시 보내면 두 통이 될 수 있습니다")
                            .on_click(cx.listener(|this, _, _, cx| this.give_up(cx))),
                    )
                })
                .when(!mail.message.approval_wanted, |line| {
                    line.child(
                        Button::new("copy-answer")
                            .ghost()
                            .small()
                            .label(if self.copied {
                                "복사했습니다"
                            } else {
                                "답 복사"
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy(choice.as_ref(), cx);
                            })),
                    )
                })
        });
        let left_out = (offer.words_alone && is_touched).then(|| {
            small()
                .id("left-out")
                .test_support()
                .text_color(rgb(theme::MUTED))
                .child("‘글만 보내기’를 누르면 고른 값은 보내지 않습니다")
        });
        let words_alone = offer.words_alone.then(|| {
            Button::new("words-alone")
                .outline()
                .h(CONTROL)
                .label("글만 보내기")
                .disabled(!idle)
                .on_click(cx.listener(|this, _, _, cx| this.act_on_open(Act::Answer(None), cx)))
        });
        let decline = offer.decline.then(|| {
            Button::new("decline")
                .outline()
                .h(CONTROL)
                .label(Decision::Decline.label())
                .disabled(!idle)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.act_on_open(Act::Decide(Decision::Decline), cx);
                }))
        });
        let approval = mail
            .message
            .approval_wanted
            .then(|| self.key_line(mail, cx));
        let main = Button::new("answer")
            .primary()
            .h(CONTROL)
            .label(match progress {
                Progress::Open => offer.label,
                Progress::Busy => "보내는 중".into(),
                Progress::Signing => "본인 확인 중".into(),
                Progress::Unknown => "확인하는 중".into(),
            })
            .loading(!idle)
            .disabled(!idle || offer.act.is_none())
            .when(idle, |button| {
                button.child(div().text_size(theme::SMALL).child(key))
            })
            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)));
        let bar = div()
            .w_full()
            .max_w(COLUMN)
            .flex()
            .flex_col()
            .gap_2()
            .children(problem)
            .children(approval.flatten())
            .children(preview)
            .children(as_written)
            .children(hint)
            .children(left_out)
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap_2()
                    .when(mail.message.reply_to.is_some(), |line| {
                        line.child(
                            div().flex_1().min_w_0().child(
                                Textarea::new(&self.reply)
                                    .aria_label("답장에 쓸 말")
                                    .disabled(!idle)
                                    .bg(rgb(theme::FIELD)),
                            ),
                        )
                    })
                    .when(mail.message.reply_to.is_none(), |line| {
                        line.child(div().flex_1())
                    })
                    .children(words_alone)
                    .children(decline)
                    .child(main),
            );
        div()
            .flex_none()
            .flex()
            .justify_center()
            .px(side(narrow))
            .pt(px(10.))
            .pb(px(14.))
            .border_t_1()
            .border_color(rgb(theme::LINE))
            .child(bar)
    }

    fn mail(
        &self,
        mail: &Mail,
        narrow: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let view = self
            .open
            .as_ref()
            .and_then(|open| open.surface.as_ref())
            .map(|(view, _)| view.clone());
        let Some(open) = &self.open else {
            return Vec::new();
        };
        let inbox = self.inbox.read(cx);
        // Taken back, a mail is answered again beside what was sent before.
        let mut parts = message_view::answers(inbox.outcomes(mail.origin()));
        let newest = message_view::content(mail, view.clone());
        parts.push(pointed_out(newest, mail.origin(), open));
        let (now, zone) = (Timestamp::now(), TimeZone::system());
        for mail in open.row[1..].iter().filter_map(|origin| inbox.mail(origin)) {
            let when = age(mail.message.created_at, now, &zone);
            let older = div()
                .flex()
                .flex_col()
                .gap_1()
                .pt(px(18.))
                .border_t_1()
                .border_color(rgb(theme::LINE))
                .child(
                    div()
                        .text_size(theme::SMALL)
                        .text_color(rgb(theme::MUTED))
                        .child(format!("{} · {when}", mail.message.label())),
                )
                .child(message_view::content(mail, None).gap(px(10.)));
            parts.push(pointed_out(older, mail.origin(), open));
        }
        let (id, count) = (mail.message.id, open.row.len());
        let over = view.and_then(|view| view.update(cx, |view, cx| view.over(cx)));
        let body = message_view::scrolled(id, &open.scroll, narrow, parts, over);
        let menu = self.menu(mail, cx);
        vec![
            message_view::header(mail, count, menu).into_any_element(),
            body.into_any_element(),
            self.bar(mail, narrow, window, cx).into_any_element(),
        ]
    }

    /// What the panel shows while no mail is open.
    fn blank(&self, cx: &App) -> Vec<AnyElement> {
        let inbox = self.inbox.read(cx);
        let trouble = inbox.trouble();
        let (art, title, text) = if let Some(trouble) = trouble {
            (
                Art::Trouble,
                "문제가 있습니다".into(),
                Some(trouble.to_string()),
            )
        } else if inbox.is_loading() {
            (Art::Reading, "메일을 읽는 중".to_owned(), None)
        } else if inbox.answered() > 0 {
            let text = format!("이번에 답한 메일 {}개", inbox.answered());
            (Art::Done, "모두 답했습니다".into(), Some(text))
        } else {
            let text = "세션이 보낸 질문이 여기에 나타납니다. 터미널에서 시험해 볼 수 있습니다.";
            (Art::Empty, "받은 메일이 없습니다".into(), Some(text.into()))
        };
        let command = (trouble.is_none() && !inbox.is_loading() && inbox.answered() == 0)
            .then(|| format!("pager send {INBOX_NAME} \"안녕하세요\" --human"));
        let body = div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .px(px(34.))
            .child(art.draw())
            .child(
                div()
                    .text_size(theme::READING)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .children(text.map(|text| {
                div()
                    .max_w(rems(28.))
                    .text_center()
                    .text_color(rgb(theme::MUTED))
                    .child(text)
            }))
            .children(command.map(|command| {
                let copied = command.clone();
                Button::new("copy-command")
                    .outline()
                    .icon(IconName::Copy)
                    .label(command)
                    .tooltip("명령 복사")
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                    })
            }));
        vec![
            drag_area(div().h(TITLE_BAR).flex_none()).into_any_element(),
            body.into_any_element(),
        ]
    }
}

/// Marks `part` when it is the mail of the row that a search found, and scrolls
/// to it once.
fn pointed_out(part: Div, origin: &Origin, open: &Open) -> Div {
    let found = open.found.as_ref().filter(|found| found.origin == *origin);
    let Some(Found { is_due, .. }) = found else {
        return part;
    };
    let (is_due, scroll) = (is_due.clone(), open.scroll.clone());
    div()
        .relative()
        .on_children_prepainted(move |bounds, window, _| {
            if let Some(part) = bounds.first()
                && is_due.take()
            {
                bring_into_view(*part, &scroll, window);
            }
        })
        .child(part)
        .child(
            div()
                .absolute()
                .left(px(-12.))
                .top_0()
                .bottom_0()
                .w(px(2.))
                .rounded_full()
                .bg(rgb(theme::ACCENT_INK)),
        )
}

/// Leads from the inbox to past mail.
fn past_entry(cx: &Context<MailWindow>) -> impl IntoElement + use<> {
    div().flex().flex_none().px(px(10.)).py(px(4.)).child(
        Button::new("open-past")
            .ghost()
            .small()
            .icon(Icon::empty().path("icons/rotate-ccw-clock.svg"))
            .label("지난 메일")
            .on_click(cx.listener(|this, _, window, cx| {
                this.browse
                    .update(cx, |browse, cx| browse.open_past(window, cx));
            })),
    )
}

/// Whether any of the child at `item` was visible in the last frame.
fn in_sight(scroll: &ScrollHandle, item: usize) -> bool {
    scroll.bounds_for_item(item).is_some_and(|child| {
        // The bounds of a child do not include how far the view is scrolled.
        let shown = Bounds::new(child.origin + scroll.offset(), child.size);
        shown.intersects(&scroll.bounds())
    })
}

impl Render for MailWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = window.viewport_size().width < NARROW;
        let inbox = self.inbox.clone();
        // Taken out of the entity so that drawing can borrow the context.
        let panel = {
            let origin = self.open.as_ref().map(|open| open.origin.clone());
            let mail = origin.and_then(|origin| inbox.read(cx).mail(&origin).cloned());
            if self.browse.read(cx).covers_mail() {
                self.browse
                    .update(cx, |browse, cx| browse.draw_panel(narrow, cx))
            } else {
                match mail {
                    Some(mail) => self.mail(&mail, narrow, window, cx),
                    None => self.blank(cx),
                }
            }
        };
        let list = if self.browse.read(cx).is_active() {
            let foot = self.foot(cx);
            self.browse
                .update(cx, |browse, cx| browse.draw_list(foot, window, cx))
        } else {
            vec![self.list(window, cx).into_any_element()]
        };
        // The keys of an open dialog count wherever the focus is.
        let open = self.on_screen(cx).and_then(|open| open.surface.as_ref());
        let in_dialog = open.is_some_and(|(view, _)| view.read(cx).dialog_scroll().is_some());
        div()
            .key_context(if in_dialog {
                "Mail PartDialog"
            } else {
                CONTEXT
            })
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Submit, window, cx| {
                // What would be sent is read in the bar, which a dialog hides.
                if this.close_top(window, cx) {
                    // Held on, the key does not go on to send.
                    this.finishing_key = Some(cx.background_executor().now());
                    return;
                }
                if let Some(act) = this.current_offer(window, cx).and_then(|offer| offer.act) {
                    this.act_on_key(act, cx);
                }
            }))
            // Releasing a letter while Command is down is not reported.
            .capture_key_up(cx.listener(|this, _, _, _| this.finishing_key = None))
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, _| {
                if !event.modifiers.platform {
                    this.finishing_key = None;
                }
            }))
            .on_action(cx.listener(|this, _: &Acknowledge, window, cx| this.pass(window, cx)))
            .on_action(cx.listener(|this, _: &OpenNext, window, cx| this.step(1, window, cx)))
            .on_action(cx.listener(|this, _: &OpenPrevious, window, cx| {
                this.step(-1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Write, window, cx| this.write(window, cx)))
            .on_action(cx.listener(|this, _: &ReplyNext, window, cx| this.reply_at(1, window, cx)))
            .on_action(
                cx.listener(|this, _: &ReplyPrevious, window, cx| this.reply_at(-1, window, cx)),
            )
            .on_action(cx.listener(|this, _: &PageDown, _, cx| this.turn(1., cx)))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| this.turn(-1., cx)))
            .on_action(cx.listener(|this, _: &Leave, window, cx| this.leave(window, cx)))
            .on_action(cx.listener(|this, _: &Search, window, cx| {
                this.browse
                    .update(cx, |browse, cx| browse.focus_search(window, cx));
            }))
            .on_action(cx.listener(|this, _: &EnterResults, window, cx| {
                this.browse
                    .update(cx, |browse, cx| browse.enter_list(window, cx));
            }))
            .on_action(cx.listener(|this, _: &Unfold, window, cx| {
                this.browse
                    .update(cx, |browse, cx| browse.activate(window, cx));
            }))
            .on_action(cx.listener(|_, _: &CloseWindow, window, _| window.remove_window()))
            .flex()
            .size_full()
            .bg(rgb(theme::WINDOW))
            .text_color(rgb(theme::INK))
            .text_size(theme::NORMAL)
            .line_height(relative(1.5))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(if narrow { px(280.) } else { px(340.) })
                    .child(self.browse.read(cx).draw_search())
                    .children(list),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .my_2()
                    .mr_2()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(theme::LINE))
                    .bg(rgb(theme::PANEL))
                    .children(panel),
            )
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: it would bring in GPUI's `test`, shadowing the built-in one.
    use std::time::Duration;

    use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext, px};

    use super::{MailWindow, bind_keys, in_sight};
    use crate::app::inbox::tests::Fixture;
    use crate::app::inbox::{Inbox, Progress};
    use crate::domain::outcome::Outcome;
    use crate::domain::surface::tests::COMPARE;

    /// Opens a window on `inbox`.
    fn open<'a>(
        inbox: &Entity<Inbox>,
        cx: &'a mut TestAppContext,
    ) -> (Entity<MailWindow>, &'a mut VisualTestContext) {
        cx.update(|cx| {
            if !cx.has_global::<gpui_kit::component::theme::Theme>() {
                gpui_kit::init(cx);
                bind_keys(cx);
            }
        });
        let inbox = inbox.clone();
        let (mail, cx) = cx.add_window_view(|window, cx| MailWindow::new(inbox, window, cx));
        cx.update(|window, cx| window.render_frame(cx));
        (mail, cx)
    }

    fn shown(mail: &Entity<MailWindow>, cx: &mut VisualTestContext) -> Option<i64> {
        mail.read_with(cx, |mail, _| mail.open.as_ref().map(|open| open.origin.id))
    }

    fn click(id: &'static str, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
        });
        cx.run_until_parked();
    }

    fn press(key: &str, cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.render_frame(cx));
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
    }

    /// Lets the mail that opened by itself be read.
    fn pause(cx: &mut VisualTestContext) {
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
    }

    fn write(text: &str, cx: &mut VisualTestContext) {
        press("r", cx);
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.input(text, cx);
            window.render_frame(cx);
        });
    }

    #[gpui_kit::test]
    fn an_answer_goes_out_and_the_next_question_opens(cx: &mut TestAppContext) {
        let fixture = Fixture::new(3);
        fixture.on("notice-3");
        let inbox = fixture.start(cx);
        cx.run_until_parked();
        let (mail, cx) = open(&inbox, cx);
        assert_eq!(shown(&mail, cx), Some(2), "the newest question");

        click("answer", cx);
        press("cmd-enter", cx);
        assert!(fixture.sent().is_empty(), "nothing was written");

        write("좋아요", cx);
        press("cmd-enter", cx);
        assert!(fixture.sent()[0].ends_with(" -- a 좋아요"));
        assert_eq!(shown(&mail, cx), Some(1));
        pause(cx);
        write("네", cx);
        click("answer", cx);
        assert_eq!(fixture.sent().len(), 2);

        // The notice comes last, and closes without an answer.
        assert_eq!(shown(&mail, cx), Some(3));
        pause(cx);
        press("e", cx);
        assert_eq!(shown(&mail, cx), None);
        assert_eq!(fixture.sent().len(), 2);
    }

    #[gpui_kit::test]
    fn an_approval_waits_for_the_key_and_then_for_the_person(cx: &mut TestAppContext) {
        let fixture = Fixture::new(2);
        fixture.on("asks");
        let inbox = fixture.start(cx);
        let (mail, cx) = open(&inbox, cx);
        cx.run_until_parked();
        assert_eq!(shown(&mail, cx), Some(2));
        assert!(is_drawn("copy-commands", cx) && !is_drawn("decline", cx));
        press("cmd-enter", cx);
        assert!(fixture.sent().is_empty(), "it would count for nothing");
        click("copy-commands", cx);
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert!(copied.is_some_and(|text| text.contains("/etc/pager/approval-keys")));

        // The person registers it in a terminal and comes back.
        fixture.on("registered");
        cx.deactivate_window();
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert!(!is_drawn("copy-commands", cx));
        click("decline", cx);
        assert!(fixture.sent()[0].contains("--decision decline"));
        pause(cx);
        assert_eq!(shown(&mail, cx), Some(1));
        press("cmd-enter", cx);
        let sent = fixture.sent().join(" ");
        assert!(
            sent.contains("--in-reply-to o/1 --decision approve"),
            "{sent}"
        );
    }

    #[gpui_kit::test]
    fn the_word_about_a_damaged_file_can_be_closed(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        std::fs::write(fixture.path("record.jsonl"), "half").unwrap();
        let inbox = fixture.start(cx);
        cx.run_until_parked();
        let (_, cx) = open(&inbox, cx);
        click("dismiss-damaged", cx);
        inbox.read_with(cx, |inbox, _| assert_eq!(inbox.damaged(), None));
        assert!(!is_drawn("dismiss-damaged", cx));
    }

    #[gpui_kit::test]
    fn a_question_above_comes_before_a_notice_below(cx: &mut TestAppContext) {
        let fixture = Fixture::new(3);
        fixture.on("notice-3");
        let inbox = fixture.start(cx);
        cx.run_until_parked();
        let (mail, cx) = open(&inbox, cx);
        // Each heading takes a place in the list.
        let items = |cx: &mut VisualTestContext| {
            mail.read_with(cx, |mail, cx| [0, 1, 2].map(|place| mail.item(place, cx)))
        };
        assert_eq!(items(cx), [1, 2, 4]);
        press("j", cx);
        assert_eq!(shown(&mail, cx), Some(1), "the last question");
        write("네", cx);
        press("cmd-enter", cx);
        assert_eq!(shown(&mail, cx), Some(2));
        pause(cx);
        write("네", cx);
        press("cmd-enter", cx);
        assert_eq!(shown(&mail, cx), Some(3));
        assert_eq!(items(cx)[0], 1, "only the notices have a heading");
    }

    #[gpui_kit::test]
    fn the_neighbour_of_a_closed_notice_opens(cx: &mut TestAppContext) {
        let fixture = Fixture::new(3);
        fixture.on("apart");
        for id in 1..=3 {
            fixture.on(&format!("notice-{id}"));
        }
        let inbox = fixture.start(cx);
        cx.run_until_parked();
        let (mail, cx) = open(&inbox, cx);
        press("j", cx);
        press("e", cx);
        assert_eq!(shown(&mail, cx), Some(1));
    }

    #[gpui_kit::test]
    fn an_answer_pager_is_silent_about_can_be_taken_back(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        fixture.on("killed");
        fixture.body(1, &format!("비교\n```a2ui\n{COMPARE}\n```"));
        let inbox = fixture.start(cx);
        cx.run_until_parked();
        let (mail, cx) = open(&inbox, cx);
        let origin = inbox.read_with(cx, |inbox, _| inbox.mails()[0].origin().clone());
        let picked = |cx: &mut VisualTestContext| {
            mail.read_with(cx, |mail, cx| {
                let mail_view = mail.open.as_ref().unwrap().surface.as_ref().unwrap();
                mail_view.0.read(cx).main_button().unwrap().choice.is_ok()
            })
        };
        write("글로만", cx);
        press("cmd-enter", cx);
        assert_eq!(shown(&mail, cx), Some(1));
        inbox.read_with(cx, |inbox, _| {
            assert_eq!(inbox.progress(&origin), Progress::Unknown);
        });
        click("pick:b", cx);
        assert!(!picked(cx), "locked while pager is asked again");
        click("give-up", cx);
        inbox.read_with(cx, |inbox, _| {
            assert_eq!(inbox.progress(&origin), Progress::Open);
            assert_eq!(inbox.words(&origin), "글로만");
        });
        click("pick:b", cx);
        assert!(picked(cx));
    }

    #[gpui_kit::test]
    fn skipping_knows_of_a_draft(cx: &mut TestAppContext) {
        let fixture = Fixture::new(2);
        fixture.body(2, &format!("비교\n```a2ui\n{COMPARE}\n```"));
        let inbox = fixture.start(cx);
        cx.run_until_parked();
        let (mail, cx) = open(&inbox, cx);
        let has_draft = |cx: &mut VisualTestContext| {
            mail.read_with(cx, |mail, cx| {
                let origin = &mail.open.as_ref().unwrap().origin;
                {
                    let inbox = mail.inbox.read(cx);
                    inbox.has_draft(inbox.mail(origin).unwrap())
                }
            })
        };
        assert!(!has_draft(cx));
        click("pick:b", cx);
        assert!(has_draft(cx), "chosen");
        press("j", cx);
        assert!(!has_draft(cx));
        write("네", cx);
        assert!(has_draft(cx), "written");
    }

    #[gpui_kit::test]
    fn a_held_key_finishes_only_one_mail(cx: &mut TestAppContext) {
        let fixture = Fixture::new(3);
        fixture.on("apart");
        for id in 1..=3 {
            fixture.on(&format!("notice-{id}"));
        }
        let inbox = fixture.start(cx);
        cx.run_until_parked();
        let (mail, cx) = open(&inbox, cx);
        press("e", cx);
        assert_eq!(shown(&mail, cx), Some(2));
        for _ in 0..10 {
            cx.executor().advance_clock(Duration::from_millis(500));
            press("e", cx);
        }
        assert_eq!(shown(&mail, cx), Some(2), "the key was never released");
        pause(cx);
        press("e", cx);
        assert_eq!(shown(&mail, cx), Some(1));
        // Released and pressed again at once: the next one was not read yet.
        mail.update(cx, |mail, _| mail.finishing_key = None);
        press("e", cx);
        assert_eq!(shown(&mail, cx), Some(1));
    }

    #[gpui_kit::test]
    fn a_notification_opens_its_mail_once_it_is_listed(cx: &mut TestAppContext) {
        let fixture = Fixture::new(3);
        cx.update(gpui_kit::init);
        let cx = cx.add_empty_window();
        let inbox = fixture.start_unlisted(cx);
        let mail = cx.update(|window, cx| cx.new(|cx| MailWindow::new(inbox, window, cx)));
        let origin = |id| crate::domain::message::Origin {
            store: "o".into(),
            id,
        };
        mail.update_in(cx, |mail, window, cx| mail.request(&origin(1), window, cx));
        assert_eq!(shown(&mail, cx), None);
        cx.run_until_parked();
        assert_eq!(shown(&mail, cx), Some(1), "not the newest");
        // One that is gone leaves the open mail alone.
        mail.update_in(cx, |mail, window, cx| mail.request(&origin(9), window, cx));
        assert_eq!(shown(&mail, cx), Some(1));
    }

    #[gpui_kit::test]
    fn the_open_mail_stays_in_the_list_and_scrolls_by_page(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        fixture.body(1, &"긴 설명\n\n".repeat(100));
        let inbox = fixture.start(cx);
        cx.run_until_parked();
        let (mail, cx) = open(&inbox, cx);
        let depth = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| window.render_frame(cx));
            mail.read_with(cx, |mail, _| {
                f32::from(mail.open.as_ref().unwrap().scroll.offset().y)
            })
        };
        press("space", cx);
        let page = depth(cx);
        assert!(page < -100., "{page}");
        press("pagedown", cx);
        assert!(depth(cx) < page * 1.5);
        press("shift-space", cx);
        press("pageup", cx);
        assert_eq!(depth(cx), 0.);
        for _ in 0..100 {
            press("space", cx);
        }
        let end = depth(cx);
        press("pageup", cx);
        assert!(depth(cx) > end + 100., "it stopped at the end");

        let is_listed = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                window.render_frame(cx);
                window.render_frame(cx);
            });
            mail.read_with(cx, |mail, _| {
                in_sight(&mail.list_scroll, mail.open.as_ref().unwrap().item)
            })
        };
        assert!(is_listed(cx));
        fixture.count(40);
        inbox.update(cx, |inbox, cx| inbox.refresh(cx)).detach();
        cx.run_until_parked();
        assert_eq!(shown(&mail, cx), Some(1));
        assert!(is_listed(cx));
        // A list that was scrolled elsewhere stays there.
        mail.update(cx, |mail, _| {
            mail.list_scroll.set_offset(gpui_kit::point(px(0.), px(0.)));
        });
        assert!(!is_listed(cx));
        fixture.count(41);
        inbox.update(cx, |inbox, cx| inbox.refresh(cx)).detach();
        cx.run_until_parked();
        assert!(!is_listed(cx));
    }

    /// Makes the first five mails notices of one session.
    fn notices(fixture: &Fixture) {
        for id in 1..=5 {
            fixture.on(&format!("notice-{id}"));
        }
    }

    fn row(mail: &Entity<MailWindow>, cx: &mut VisualTestContext) -> Vec<i64> {
        mail.read_with(cx, |mail, _| {
            let row = mail.open.as_ref().map(|open| open.row.clone());
            row.unwrap_or_default()
                .iter()
                .map(|origin| origin.id)
                .collect()
        })
    }

    fn refresh(inbox: &Entity<Inbox>, cx: &mut VisualTestContext) {
        inbox.update(cx, |inbox, cx| inbox.refresh(cx)).detach();
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn closing_a_row_closes_only_the_notices_that_were_shown(cx: &mut TestAppContext) {
        let fixture = Fixture::new(3);
        notices(&fixture);
        let inbox = fixture.start(cx);
        let (mail, cx) = open(&inbox, cx);
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert_eq!(row(&mail, cx), [3, 2, 1]);
        inbox.read_with(cx, |inbox, _| {
            assert!(
                inbox
                    .mails()
                    .iter()
                    .all(|mail| inbox.is_seen(mail.origin()))
            );
        });
        fixture.count(4);
        refresh(&inbox, cx);
        assert_eq!(row(&mail, cx), [3, 2, 1], "the new one is not on screen");
        press("e", cx);
        assert_eq!(fixture.lines("reads"), ["read 3 2 1 --session s"]);
        assert_eq!(row(&mail, cx), [4]);

        // Once another row was opened, what waited is merged.
        fixture.on("notice-6");
        fixture.count(5);
        refresh(&inbox, cx);
        assert_eq!(row(&mail, cx), [4]);
        press("k", cx);
        assert_eq!(row(&mail, cx), [5]);
        fixture.count(6);
        refresh(&inbox, cx);
        press("k", cx);
        assert_eq!(row(&mail, cx), [6, 4]);
    }

    #[gpui_kit::test]
    fn an_answer_to_a_row_goes_to_the_newest_and_closes_the_rest(cx: &mut TestAppContext) {
        let fixture = Fixture::new(3);
        notices(&fixture);
        let inbox = fixture.start(cx);
        let (mail, cx) = open(&inbox, cx);
        write("고마워요", cx);
        press("cmd-enter", cx);
        assert_eq!(fixture.sent().len(), 1);
        assert_eq!(shown(&mail, cx), None);
        inbox.read_with(cx, |inbox, _| {
            assert!(inbox.mails().is_empty());
            let entries = |id| {
                let origin = crate::domain::message::Origin {
                    store: "o".into(),
                    id,
                };
                inbox.outcomes(&origin)[0].outcome.clone()
            };
            assert!(matches!(entries(3), Outcome::Answered { .. }));
            assert_eq!(entries(1), Outcome::Acknowledged);
        });
    }

    #[gpui_kit::test]
    fn a_notice_with_a_draft_is_not_merged(cx: &mut TestAppContext) {
        let fixture = Fixture::new(3);
        notices(&fixture);
        fixture.on("apart");
        let inbox = fixture.start(cx);
        let (mail, cx) = open(&inbox, cx);
        write("쓰는 중", cx);
        press("escape", cx);
        // From now on all are of one session.
        fixture.off("apart");
        refresh(&inbox, cx);
        press("j", cx);
        assert_eq!(row(&mail, cx), [2, 1]);
        press("k", cx);
        assert_eq!(row(&mail, cx), [3]);
    }

    /// What the panel of past mail shows, or `None` for the inbox.
    fn past(mail: &Entity<MailWindow>, cx: &mut VisualTestContext) -> Option<i64> {
        mail.read_with(cx, |mail, cx| mail.browse.read(cx).shown_id())
    }

    fn look_for(text: &str, cx: &mut VisualTestContext) {
        press("cmd-f", cx);
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.input(text, cx);
        });
        cx.run_until_parked();
    }

    fn is_drawn(id: &'static str, cx: &mut VisualTestContext) -> bool {
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
    }

    #[gpui_kit::test]
    fn an_answered_mail_is_found_as_it_was_answered(cx: &mut TestAppContext) {
        let fixture = Fixture::new(2);
        fixture.body(2, &format!("비교\n```a2ui\n{COMPARE}\n```"));
        let inbox = fixture.start(cx);
        let (mail, cx) = open(&inbox, cx);
        // An answer with a choice has several lines.
        let answers = || {
            let sent = fixture.sent();
            sent.iter().filter(|line| line.starts_with("send ")).count()
        };
        click("pick:b", cx);
        click("answer", cx);
        assert_eq!(shown(&mail, cx), Some(1));

        click("open-past", cx);
        assert!(is_drawn("back", cx) && !is_drawn("answer", cx));
        press("down", cx);
        assert_eq!(past(&mail, cx), Some(2), "the only mail of its session");
        let picked = |cx: &mut VisualTestContext| {
            mail.read_with(cx, |mail, cx| mail.browse.read(cx).selected("pick"))
        };
        assert_eq!(picked(cx), ["b"]);
        click("pick:a", cx);
        assert_eq!(picked(cx), ["b"], "nothing in it changes");
        // The keys of the inbox do not reach the mail behind.
        for key in ["e", "r", "cmd-enter"] {
            press(key, cx);
        }
        assert_eq!(answers(), 1);
        inbox.read_with(cx, |inbox, _| assert_eq!(inbox.mails().len(), 1));

        click("reopen", cx);
        assert_eq!((past(&mail, cx), shown(&mail, cx)), (None, Some(2)));
        assert!(is_drawn("answer", cx) && !is_drawn("back", cx));
        pause(cx);
        write("다시", cx);
        press("cmd-enter", cx);
        assert_eq!(answers(), 2);
    }

    #[gpui_kit::test]
    fn escape_closes_a_dialog_before_past_mail(cx: &mut TestAppContext) {
        let fixture = Fixture::new(2);
        fixture.on("read-2");
        fixture.body(2, &form());
        let inbox = fixture.start(cx);
        let (mail, cx) = open(&inbox, cx);
        click("open-past", cx);
        press("down", cx);
        assert_eq!(past(&mail, cx), Some(2));
        click("dialog:open", cx);
        assert!(is_drawn("close-dialog", cx));
        press("escape", cx);
        assert!(!is_drawn("close-dialog", cx));
        assert_eq!(past(&mail, cx), Some(2));
        press("escape", cx);
        assert_eq!(past(&mail, cx), None);
    }

    #[gpui_kit::test]
    fn a_search_finds_the_inbox_first_and_then_past_mail(cx: &mut TestAppContext) {
        let fixture = Fixture::new(3);
        fixture.on("read-1");
        fixture.on("read-3");
        fixture.body(2, "배포할까요?");
        fixture.body(3, "배포가 끝났습니다");
        let inbox = fixture.start(cx);
        let (mail, cx) = open(&inbox, cx);
        look_for("배포", cx);
        press("down", cx);
        assert_eq!((past(&mail, cx), shown(&mail, cx)), (None, Some(2)));
        assert!(is_drawn("answer", cx), "it can be answered from the search");
        press("j", cx);
        assert_eq!(past(&mail, cx), Some(3));
        press("j", cx);
        assert_eq!(past(&mail, cx), Some(3), "the other does not match");
        press("escape", cx);
        assert_eq!(past(&mail, cx), None);
        assert!(!is_drawn("back", cx));
        assert!(is_drawn("open-past", cx));
        press("j", cx);
        assert_eq!(shown(&mail, cx), Some(2), "the list has the keyboard");

        look_for("없는 말", cx);
        assert!(is_drawn("clear-search", cx));
        click("clear-search", cx);
        assert!(is_drawn("open-past", cx));
    }

    #[gpui_kit::test]
    fn mail_answered_from_a_search_becomes_past_mail(cx: &mut TestAppContext) {
        let fixture = Fixture::new(3);
        let inbox = fixture.start(cx);
        let (mail, cx) = open(&inbox, cx);
        look_for("mail", cx);
        press("down", cx);
        press("j", cx);
        assert_eq!(shown(&mail, cx), Some(2));
        write("네", cx);
        press("cmd-enter", cx);
        assert_eq!(shown(&mail, cx), Some(1));
        // The list still has the keyboard: two in the inbox, then the past.
        press("j", cx);
        press("j", cx);
        press("j", cx);
        assert_eq!(past(&mail, cx), Some(2));
        press("escape", cx);
        assert!(is_drawn("open-past", cx));
    }

    #[gpui_kit::test]
    fn typing_another_search_is_not_a_command(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        fixture.on("notice-1");
        let inbox = fixture.start(cx);
        let (mail, cx) = open(&inbox, cx);
        look_for("a", cx);
        assert!(is_drawn("back", cx));
        press("backspace", cx);
        assert!(!is_drawn("back", cx));
        press("e", cx);
        assert_eq!(shown(&mail, cx), Some(1), "the notice is not closed");
        press("escape", cx);
        press("escape", cx);
        press("e", cx);
        assert_eq!(shown(&mail, cx), None, "the list has the keyboard again");
    }

    #[gpui_kit::test]
    fn what_follows_a_finished_result_is_a_result(cx: &mut TestAppContext) {
        let fixture = Fixture::new(4);
        for id in 1..=4 {
            fixture.on(&format!("notice-{id}"));
        }
        fixture.on("apart");
        fixture.body(1, "배포 하나");
        fixture.body(3, "배포 둘");
        let inbox = fixture.start(cx);
        let (mail, cx) = open(&inbox, cx);
        look_for("배포", cx);
        press("down", cx);
        assert_eq!(shown(&mail, cx), Some(3));
        press("e", cx);
        assert_eq!(shown(&mail, cx), Some(1));
        pause(cx);
        press("e", cx);
        assert!(!is_drawn("answer", cx), "no other mail takes its place");
        pause(cx);
        press("e", cx);
        press("cmd-enter", cx);
        inbox.read_with(cx, |inbox, _| assert_eq!(inbox.mails().len(), 2));
    }

    #[gpui_kit::test]
    fn a_result_in_a_merged_row_is_scrolled_to(cx: &mut TestAppContext) {
        let fixture = Fixture::new(5);
        for id in 1..=5 {
            fixture.on(&format!("notice-{id}"));
            fixture.body(id, &format!("{id}번\n\n{}", "긴 설명\n\n".repeat(30)));
        }
        let inbox = fixture.start(cx);
        let (mail, cx) = open(&inbox, cx);
        let offset = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| window.render_frame(cx));
            mail.read_with(cx, |mail, _| mail.open.as_ref().unwrap().scroll.offset().y)
        };
        assert_eq!(offset(cx), px(0.));
        look_for("번", cx);
        press("down", cx);
        let first = offset(cx);
        press("j", cx);
        let second = offset(cx);
        press("j", cx);
        assert!(
            offset(cx) < second && second < first,
            "{first:?} {second:?}"
        );
        assert_eq!(shown(&mail, cx), Some(5), "all in one row");
        // It stays where the person scrolls it.
        press("shift-space", cx);
        let scrolled = offset(cx);
        assert_eq!(offset(cx), scrolled);
    }

    #[gpui_kit::test]
    fn more_rows_go_on_where_the_list_ended(cx: &mut TestAppContext) {
        let fixture = Fixture::new(103);
        for id in 1..=103 {
            fixture.on(&format!("read-{id}"));
        }
        let inbox = fixture.start(cx);
        let (mail, cx) = open(&inbox, cx);
        click("open-past", cx);
        press("down", cx);
        press("enter", cx);
        for _ in 0..101 {
            press("j", cx);
        }
        assert_eq!(past(&mail, cx), Some(4), "the last before the rest");
        press("enter", cx);
        assert_eq!(past(&mail, cx), Some(3));
        press("j", cx);
        assert_eq!(past(&mail, cx), Some(2));
    }

    #[gpui_kit::test]
    fn an_answer_that_fails_closes_no_other_notice(cx: &mut TestAppContext) {
        let fixture = Fixture::new(3);
        for id in 1..=3 {
            fixture.on(&format!("notice-{id}"));
        }
        fixture.on("refused");
        let inbox = fixture.start(cx);
        let (_mail, cx) = open(&inbox, cx);
        write("고마워요", cx);
        press("cmd-enter", cx);
        inbox.read_with(cx, |inbox, _| assert_eq!(inbox.mails().len(), 3));
        fixture.off("refused");
        press("cmd-enter", cx);
        pause(cx);
        press("cmd-enter", cx);
        inbox.read_with(cx, |inbox, _| {
            assert!(inbox.mails().is_empty());
            assert!(inbox.status().contains("보냈습니다"), "{}", inbox.status());
        });
    }

    #[gpui_kit::test]
    fn a_session_with_more_mail_unfolds(cx: &mut TestAppContext) {
        let fixture = Fixture::new(3);
        fixture.on("read-1");
        fixture.on("read-3");
        let inbox = fixture.start(cx);
        let (mail, cx) = open(&inbox, cx);
        click("open-past", cx);
        press("down", cx);
        assert_eq!(past(&mail, cx), None);
        press("j", cx);
        assert_eq!(past(&mail, cx), None, "it is folded");
        press("enter", cx);
        press("j", cx);
        assert_eq!(past(&mail, cx), Some(3));
        press("j", cx);
        assert_eq!(past(&mail, cx), Some(1));
        press("k", cx);
        press("k", cx);
        press("enter", cx);
        press("j", cx);
        assert_eq!(past(&mail, cx), None, "folded again");
    }

    #[gpui_kit::test]
    fn a_notification_leaves_past_mail(cx: &mut TestAppContext) {
        let fixture = Fixture::new(2);
        let inbox = fixture.start(cx);
        let (mail, cx) = open(&inbox, cx);
        click("open-past", cx);
        let origin = inbox.read_with(cx, |inbox, _| inbox.mails()[1].origin().clone());
        mail.update_in(cx, |mail, window, cx| mail.request(&origin, window, cx));
        cx.run_until_parked();
        assert_eq!(shown(&mail, cx), Some(1));
        assert!(is_drawn("answer", cx));
        assert!(is_drawn("open-past", cx));
    }

    #[gpui_kit::test]
    fn mail_behind_past_mail_is_not_seen(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        let inbox = fixture.start(cx);
        let (_mail, cx) = open(&inbox, cx);
        cx.update(|window, _| window.activate_window());
        click("open-past", cx);
        fixture.on("read-1");
        fixture.count(2);
        refresh(&inbox, cx);
        let is_seen = |cx: &mut VisualTestContext| {
            inbox.read_with(cx, |inbox, _| inbox.is_seen(inbox.mails()[0].origin()))
        };
        assert!(!is_seen(cx));
        press("escape", cx);
        assert!(is_seen(cx));
    }

    #[gpui_kit::test]
    fn a_question_is_passed_over_unless_an_answer_was_begun(cx: &mut TestAppContext) {
        let fixture = Fixture::new(2);
        fixture.body(1, &format!("비교\n```a2ui\n{COMPARE}\n```"));
        let inbox = fixture.start(cx);
        cx.run_until_parked();
        let (mail, cx) = open(&inbox, cx);
        press("e", cx);
        assert_eq!(shown(&mail, cx), Some(1));
        assert!(fixture.sent().is_empty());
        pause(cx);
        click("pick:b", cx);
        press("e", cx);
        assert_eq!(shown(&mail, cx), Some(1), "the choice is not thrown away");
        inbox.read_with(cx, |inbox, _| {
            assert!(inbox.status().contains("쓴 답이 있어"));
        });
    }

    #[gpui_kit::test]
    fn a_choice_that_cannot_be_sent_does_not_hold_a_notice(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        fixture.on("notice-1");
        // Without its button.
        let mut block: serde_json::Value = serde_json::from_str(COMPARE).unwrap();
        let parts = block.pointer_mut("/0/createSurface/components").unwrap();
        let parts = parts.as_array_mut().unwrap();
        parts.retain(|part| part["id"] != "send" && part["id"] != "send_label");
        let shown_parts = parts[0]["children"].as_array_mut().unwrap();
        shown_parts.retain(|id| id != "send");
        fixture.body(1, &format!("비교\n```a2ui\n{block}\n```"));
        let inbox = fixture.start(cx);
        let (mail, cx) = open(&inbox, cx);
        click("pick:b", cx);
        press("e", cx);
        assert_eq!(shown(&mail, cx), None);
    }

    #[gpui_kit::test]
    fn a_notice_with_words_becomes_an_answer(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        fixture.on("notice-1");
        let inbox = fixture.start(cx);
        cx.run_until_parked();
        let (mail, cx) = open(&inbox, cx);
        write("고마워요", cx);
        press("escape", cx);
        press("e", cx);
        assert_eq!(shown(&mail, cx), Some(1), "the words are not thrown away");
        press("cmd-enter", cx);
        assert!(fixture.sent()[0].ends_with(" -- a 고마워요"));
    }

    #[gpui_kit::test]
    fn moving_to_reply_only_edits_the_chosen_mail(cx: &mut TestAppContext) {
        let fixture = Fixture::new(2);
        let inbox = fixture.start(cx);
        cx.run_until_parked();
        let (mail, cx) = open(&inbox, cx);

        press("shift-j", cx);
        assert_eq!(shown(&mail, cx), Some(1));
        cx.update(|window, cx| window.input("가", cx));
        press("escape", cx);
        press("shift-k", cx);
        assert_eq!(shown(&mail, cx), Some(2));
        cx.update(|window, cx| window.input("나", cx));
        press("escape", cx);
        let words = |cx: &mut VisualTestContext| {
            mail.read_with(cx, |mail, cx| mail.reply.read(cx).value().to_string())
        };
        assert_eq!(words(cx), "나");

        // At the edge the next letter must still be a list command.
        press("shift-k", cx);
        press("j", cx);
        assert_eq!(shown(&mail, cx), Some(1));
        assert_eq!(words(cx), "가");
        assert!(fixture.sent().is_empty());
    }

    #[gpui_kit::test]
    fn a_double_click_opens_the_reply_field_without_sending(cx: &mut TestAppContext) {
        let fixture = Fixture::new(2);
        let inbox = fixture.start(cx);
        cx.run_until_parked();
        let (mail, cx) = open(&inbox, cx);
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.double_click(("mail", 1_u64), cx);
        });
        cx.run_until_parked();
        assert_eq!(shown(&mail, cx), Some(1));
        cx.update(|window, cx| window.input("답장", cx));
        assert_eq!(
            mail.read_with(cx, |mail, cx| mail.reply.read(cx).value().to_string()),
            "답장"
        );
        assert!(fixture.sent().is_empty());
    }

    #[gpui_kit::test]
    fn each_mail_keeps_its_own_words(cx: &mut TestAppContext) {
        let fixture = Fixture::new(2);
        let inbox = fixture.start(cx);
        cx.run_until_parked();
        let (mail, cx) = open(&inbox, cx);
        write("jek", cx);
        assert_eq!(shown(&mail, cx), Some(2), "letters are text while writing");
        press("escape", cx);
        press("j", cx);
        assert_eq!(shown(&mail, cx), Some(1));
        let words = |cx: &mut VisualTestContext| {
            mail.read_with(cx, |mail, cx| mail.reply.read(cx).value().to_string())
        };
        assert_eq!(words(cx), "");
        press("k", cx);
        assert_eq!(words(cx), "jek");
        press("up", cx);
        assert_eq!(shown(&mail, cx), Some(2), "the list ends here");

        // Another window begins with the same words.
        let (again, cx) = open(&inbox, cx);
        let words = again.read_with(cx, |mail, cx| mail.reply.read(cx).value().to_string());
        assert_eq!(words, "jek");
    }

    #[gpui_kit::test]
    fn new_mail_does_not_replace_the_open_one(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        let inbox = fixture.start(cx);
        cx.run_until_parked();
        let (mail, cx) = open(&inbox, cx);
        write("쓰는 중", cx);
        fixture.count(2);
        inbox.update(cx, |inbox, cx| inbox.refresh(cx)).detach();
        cx.run_until_parked();
        assert_eq!(shown(&mail, cx), Some(1));
        mail.read_with(cx, |mail, cx| {
            assert_eq!(mail.open.as_ref().unwrap().place, 1, "new mail is above");
            assert_eq!(mail.reply.read(cx).value(), "쓰는 중");
        });
        inbox.read_with(cx, |inbox, _| {
            assert_eq!(inbox.mails().len(), 2);
            assert!(!inbox.is_seen(inbox.mails()[0].origin()));
        });
    }

    #[gpui_kit::test]
    fn the_button_of_a_message_answers_from_the_bar(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        fixture.body(1, &format!("비교\n```a2ui\n{COMPARE}\n```"));
        let inbox = fixture.start(cx);
        cx.run_until_parked();
        let (_mail, cx) = open(&inbox, cx);
        click("answer", cx);
        assert!(fixture.sent().is_empty(), "nothing is chosen");
        click("pick:b", cx);
        write("이걸로 가요", cx);
        click("answer", cx);
        let sent = fixture.sent().join("\n");
        assert!(sent.contains("시안 b 선택. 메모:\n\n이걸로 가요"), "{sent}");
        assert!(sent.contains("```a2ui"), "{sent}");
    }

    #[gpui_kit::test]
    fn the_hint_leads_to_the_part_that_is_missing(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        let long = "긴 설명\n\n".repeat(60);
        // The part is on a tab that is closed.
        let block = COMPARE
            .replace(r#""tabs", "pick", "note""#, r#""tabs", "diff", "note""#)
            .replace(r#""child": "diff""#, r#""child": "pick""#);
        fixture.body(1, &format!("{long}```a2ui\n{block}\n```"));
        let inbox = fixture.start(cx);
        let (_mail, cx) = open(&inbox, cx);
        inbox.read_with(cx, |inbox, _| assert_eq!(inbox.mails()[0].unreadable, None));
        assert!(!is_drawn("pick:b", cx));
        click("missing", cx);
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            let bounds = window.find("pick:b").bounds();
            assert!(bounds.top() > px(0.));
            assert!(
                bounds.bottom() < window.viewport_size().height,
                "{bounds:?}"
            );
        });
        click("pick:b", cx);
        assert!(!is_drawn("missing", cx));
        click("answer", cx);
        assert!(fixture.sent()[0].contains("시안 b 선택"));
    }

    /// A menu, a day, a time and a dialog, and a button that waits for the time.
    fn form() -> String {
        let bound = |path: &str| serde_json::json!({ "@path": path });
        let options = serde_json::json!([
            {"label": "하나", "value": "one"}, {"label": "둘", "value": "two"}]);
        let menu = |id: &str| {
            serde_json::json!({"id": id, "component": "ChoicePicker", "label": id,
                "filterable": true, "options": options, "value": bound(&format!("/{id}"))})
        };
        let text =
            |id: &str, text: &str| serde_json::json!({"id": id, "component": "Text", "text": text});
        let names = ["menu", "day", "clock", "name", "other"];
        let held = names.map(|name| (name.to_owned(), bound(&format!("/{name}"))));
        let held: serde_json::Map<String, serde_json::Value> = held.into_iter().collect();
        let block = serde_json::json!({"version": "1.0", "createSurface": {
            "surfaceId": "s", "catalogId": crate::domain::parts::CATALOG_ID,
            "dataModel": {"menu": [], "day": "2026-12-24", "clock": "", "name": "", "other": []},
            "components": [
                {"id": "root", "component": "Column",
                    "children": ["menu", "day", "clock", "dialog", "send"]},
                menu("menu"),
                {"id": "day", "component": "DateTimeInput", "label": "날", "enableDate": true,
                    "value": bound("/day")},
                {"id": "clock", "component": "DateTimeInput", "label": "시각",
                    "enableTime": true, "value": bound("/clock")},
                {"id": "dialog", "component": "Modal", "trigger": "ask", "content": "inside"},
                {"id": "ask", "component": "Button", "child": "ask_text",
                    "action": {"event": {"name": "ask"}}},
                text("ask_text", "더 묻기"),
                {"id": "inside", "component": "Column", "children": ["name", "other"]},
                {"id": "name", "component": "TextField", "label": "이름", "value": bound("/name")},
                menu("other"),
                {"id": "send", "component": "Button", "child": "send_text",
                    "checks": [{"message": "시각을 골라 주세요", "condition":
                        {"@call": "required", "args": {"value": bound("/clock")}}}],
                    "action": {"event": {"name": "sent", "context": held}}},
                text("send_text", "보내기")]}});
        format!("물음\n\n```a2ui\n{block}\n```")
    }

    /// Moves the focus on like Tab, which the window around the mail handles,
    /// until it is on a control of this kind and name.
    fn tab_to(role: gpui_kit::Role, label: &str, cx: &mut VisualTestContext) {
        for _ in 0..30 {
            let is_there = cx.update(|window, cx| {
                window.focus_next(cx);
                window.render_frame(cx);
                window.find_all_by_role(role).iter().any(|control| {
                    control.focused() == Some(true)
                        && control.label().unwrap_or_default().starts_with(label)
                })
            });
            cx.run_until_parked();
            if is_there {
                return;
            }
        }
        panic!("the focus never came to {role:?} {label:?}");
    }

    fn enter(text: &str, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.input(text, cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn escape_closes_only_the_topmost_thing(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        fixture.body(1, &form());
        let inbox = fixture.start(cx);
        let (_mail, cx) = open(&inbox, cx);
        inbox.read_with(cx, |inbox, _| assert_eq!(inbox.mails()[0].unreadable, None));
        click("dialog:open", cx);
        // It starts in the first input.
        enter("가", cx);
        tab_to(gpui_kit::Role::ComboBox, "", cx);
        press("enter", cx);
        press("escape", cx);
        assert!(is_drawn("close-dialog", cx), "only the menu closes");
        // The menu has the focus again.
        press("enter", cx);
        press("down", cx);
        press("enter", cx);
        press("escape", cx);
        assert!(!is_drawn("close-dialog", cx));

        // The hint reaches the time that nobody asked for yet.
        click("missing", cx);
        // A button waits for the key to be let go.
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.press("enter", cx);
        });
        press("cmd-enter", cx);
        let sent = fixture.sent().join("\n");
        assert!(sent.contains(r#""name":"가""#), "{sent}");
        assert!(sent.contains(r#""clock":"09:00""#), "{sent}");
        assert!(!sent.contains(r#""other":[]"#), "{sent}");
    }

    #[gpui_kit::test]
    fn words_alone_say_that_they_leave_out_what_was_chosen(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        fixture.body(1, &format!("비교\n```a2ui\n{COMPARE}\n```"));
        let inbox = fixture.start(cx);
        let (_mail, cx) = open(&inbox, cx);
        write("네", cx);
        assert!(!is_drawn("left-out", cx), "nothing was chosen");
        click("pick:b", cx);
        assert!(is_drawn("words-alone", cx) && is_drawn("left-out", cx));

        // The main button sends the words alone while the time is missing.
        let fixture = Fixture::new(1);
        fixture.body(1, &form());
        let inbox = fixture.start(cx);
        let (_mail, cx) = open(&inbox, cx);
        click("dialog:open", cx);
        enter("가", cx);
        press("escape", cx);
        assert!(!is_drawn("left-out", cx), "no words yet");
        write("네", cx);
        assert!(!is_drawn("words-alone", cx) && is_drawn("left-out", cx));
    }

    #[gpui_kit::test]
    fn sending_is_not_done_behind_a_dialog(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        fixture.body(1, &form().replace(r#""clock":"""#, r#""clock":"10:00""#));
        let inbox = fixture.start(cx);
        let (mail, cx) = open(&inbox, cx);
        click("dialog:open", cx);
        enter("가", cx);
        press("cmd-enter", cx);
        assert!(!is_drawn("close-dialog", cx));
        // The key is still held.
        press("cmd-enter", cx);
        assert!(fixture.sent().is_empty());
        mail.update(cx, |mail, _| mail.finishing_key = None);
        press("cmd-enter", cx);
        assert!(fixture.sent().join("").contains(r#""name":"가""#));
    }

    #[gpui_kit::test]
    fn a_dialog_starts_in_its_first_control_and_closes_what_is_open_in_it(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        // A switch has no field of its own that could be asked for the focus.
        let form = form()
            .replace(
                r#""children":["name","other"]"#,
                r#""children":["on","day2","name","other"]"#,
            )
            .replace(
                r#"{"id":"day","#,
                r#"{"id":"on","component":"Switch","label":"켜기","value":{"@path":"/on"}},
                {"id":"day2","component":"DateTimeInput","label":"다른 날","enableDate":true,
                    "value":{"@path":"/day2"}},
                {"id":"day","#,
            );
        fixture.body(1, &form);
        let inbox = fixture.start(cx);
        let (_mail, cx) = open(&inbox, cx);
        inbox.read_with(cx, |inbox, _| assert_eq!(inbox.mails()[0].unreadable, None));
        click("dialog:open", cx);
        let is_on = |label: &str, cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                window.render_frame(cx);
                let named = window.find_all_by_label(label);
                named.iter().any(|control| control.focused() == Some(true))
            })
        };
        assert!(is_on("켜기", cx));
        tab_to(gpui_kit::Role::Button, "다른 날", cx);
        cx.update(|window, cx| window.press("enter", cx));
        cx.run_until_parked();
        assert!(is_drawn("days", cx));
        press("cmd-enter", cx);
        assert!(!is_drawn("close-dialog", cx));
        click("dialog:open", cx);
        assert!(!is_drawn("days", cx), "it lies closed again");
    }

    #[gpui_kit::test]
    fn space_opens_a_menu(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        fixture.body(1, &form().replace(r#""clock":"""#, r#""clock":"10:00""#));
        let inbox = fixture.start(cx);
        let (_mail, cx) = open(&inbox, cx);
        tab_to(gpui_kit::Role::ComboBox, "", cx);
        press("space", cx);
        enter("둘", cx);
        press("enter", cx);
        press("cmd-enter", cx);
        let sent = fixture.sent().join("\n");
        assert!(sent.contains(r#""menu":["two"]"#), "{sent}");
    }

    #[gpui_kit::test]
    fn a_menu_that_was_used_does_not_hold_the_answer(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        fixture.body(1, &form().replace(r#""clock":"""#, r#""clock":"10:00""#));
        let inbox = fixture.start(cx);
        let (_mail, cx) = open(&inbox, cx);
        tab_to(gpui_kit::Role::ComboBox, "", cx);
        press("enter", cx);
        enter("둘", cx);
        press("enter", cx);
        press("cmd-enter", cx);
        let sent = fixture.sent().join("\n");
        assert!(sent.contains(r#""menu":["two"]"#), "{sent}");
    }

    #[gpui_kit::test]
    fn the_keys_of_an_open_calendar_are_its_own(cx: &mut TestAppContext) {
        let fixture = Fixture::new(2);
        fixture.body(2, &form().replace(r#""clock":"""#, r#""clock":"10:00""#));
        let inbox = fixture.start(cx);
        let (mail, cx) = open(&inbox, cx);
        tab_to(gpui_kit::Role::Button, "날:", cx);
        press("enter", cx);
        for key in ["e", "j", "k", "r"] {
            press(key, cx);
        }
        assert_eq!(shown(&mail, cx), Some(2));
        inbox.read_with(cx, |inbox, _| assert_eq!(inbox.mails().len(), 2));
        press("pagedown", cx);
        press("cmd-enter", cx);
        let sent = fixture.sent().join("\n");
        assert!(sent.contains(r#""day":"2027-01-24""#), "{sent}");
    }

    #[gpui_kit::test]
    fn the_keyboard_scrolls_to_what_it_reaches(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        let long = "긴 설명\n\n".repeat(60);
        fixture.body(1, &format!("{long}```a2ui\n{COMPARE}\n```"));
        let inbox = fixture.start(cx);
        cx.run_until_parked();
        let (_mail, cx) = open(&inbox, cx);
        let is_shown = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                window.render_frame(cx);
                let bounds = window.find("pick:b").bounds();
                bounds.bottom() < window.viewport_size().height
            })
        };
        assert!(!is_shown(cx));
        for _ in 0..20 {
            press("tab", cx);
            // The app's root does this for the key.
            cx.update(|window, cx| {
                window.focus_next(cx);
                window.render_frame(cx);
            });
            if is_shown(cx) {
                return;
            }
        }
        panic!("the options never came into view");
    }

    #[gpui_kit::test]
    fn a_refused_answer_stays_open_with_its_reason(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        fixture.on("refused");
        let inbox = fixture.start(cx);
        cx.run_until_parked();
        let (mail, cx) = open(&inbox, cx);
        write("네", cx);
        press("cmd-enter", cx);
        assert_eq!(shown(&mail, cx), Some(1));
        click("copy-answer", cx);
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("네"));
        fixture.off("refused");
        pause(cx);
        click("answer", cx);
        assert_eq!(shown(&mail, cx), None);
    }

    #[gpui_kit::test]
    fn a_sender_without_a_name_can_only_be_acknowledged(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        fixture.on("deaf");
        fixture.body(1, &format!("```a2ui\n{COMPARE}\n```"));
        let inbox = fixture.start(cx);
        cx.run_until_parked();
        let (mail, cx) = open(&inbox, cx);
        click("pick:b", cx);
        inbox.read_with(cx, |inbox, _| {
            let surface = inbox.mails()[0].surface.as_ref().unwrap();
            assert!(
                !surface.borrow().is_touched(),
                "there is nobody to choose for"
            );
        });
        click("answer", cx);
        assert_eq!(shown(&mail, cx), None);
        assert!(fixture.sent().is_empty());
    }
}
