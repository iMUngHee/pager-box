//! Finding mail: the search field, past mail by session, and a past mail with
//! the answer that was sent.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;

use crate::art::Art;
use crate::inbox::Inbox;
use crate::message_view::{self, Line, TITLE_BAR, drag_area, from, heading, held, key_hints};
use crate::pager::{Origin, Session};
use crate::past::{self, Past, Query};
use crate::record::{Entry, Outcome};
use crate::surface_view::SurfaceView;
use crate::theme;
use crate::triage::{Kind, Mail, age};

/// How many rows a group shows until more are asked for.
const FIRST: usize = 100;

/// What the window has to do.
pub enum Browsed {
    /// Show this mail, which is in the inbox.
    Open(Origin),
    /// The inbox is shown again.
    Closed,
    /// The person went back to the inbox, and the keyboard goes along.
    Left,
}

impl EventEmitter<Browsed> for Browse {}

/// A row the keyboard can reach.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    Session(Session),
    Inbox(Origin),
    Past(Origin),
    /// Asks for more rows.
    More,
}

enum Row {
    Heading(&'static str, usize),
    Session {
        session: Session,
        newest: Arc<Past>,
        count: usize,
        unfolded: bool,
    },
    Inbox(Arc<Past>),
    Past {
        past: Arc<Past>,
        /// Whether its session is in the row above.
        inside: bool,
    },
    More(usize),
}

impl Row {
    fn place(&self) -> Option<Place> {
        match self {
            Self::Heading(..) => None,
            Self::Session { session, .. } => Some(Place::Session(session.clone())),
            Self::Inbox(mail) => Some(Place::Inbox(mail.origin().clone())),
            Self::Past { past, .. } => Some(Place::Past(past.origin().clone())),
            Self::More(_) => Some(Place::More),
        }
    }
}

/// A past mail on screen.
struct Shown {
    mail: Mail,
    /// The surface as it was answered. Nothing in it can be changed.
    view: Option<(Entity<SurfaceView>, Subscription)>,
    scroll: ScrollHandle,
}

enum Panel {
    /// The open mail of the inbox.
    Inbox,
    Nothing,
    Past(Box<Shown>),
}

pub struct Browse {
    inbox: Entity<Inbox>,
    search: Entity<InputState>,
    query: Query,
    /// Whether past mail is listed when nothing is searched.
    past_open: bool,
    /// All mail pager keeps that is shown, newest first.
    past: Vec<Arc<Past>>,
    is_loaded: bool,
    problem: Option<SharedString>,
    _loading: Task<()>,
    /// The mail in the inbox when it last changed.
    held: HashSet<Origin>,
    unfolded: HashSet<Session>,
    rows: Vec<Row>,
    cursor: Option<Place>,
    most: usize,
    panel: Panel,
    focus: FocusHandle,
    scroll: ScrollHandle,
    _subscriptions: [Subscription; 2],
}

impl Browse {
    pub fn new(inbox: Entity<Inbox>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("검색"));
        let subscriptions = [
            cx.subscribe_in(
                &search,
                window,
                |this, search, event, window, cx| match event {
                    InputEvent::Change => {
                        let typed = search.read(cx).value();
                        this.look_for(&typed, cx);
                    }
                    InputEvent::PressEnter { .. } => this.enter_list(window, cx),
                    _ => {}
                },
            ),
            cx.observe(&inbox, |this, _, cx| this.follow(cx)),
        ];
        Self {
            inbox,
            search,
            query: Query::default(),
            past_open: false,
            past: Vec::new(),
            is_loaded: false,
            problem: None,
            _loading: Task::ready(()),
            held: HashSet::new(),
            unfolded: HashSet::new(),
            rows: Vec::new(),
            cursor: None,
            most: FIRST,
            panel: Panel::Inbox,
            focus: cx.focus_handle().tab_stop(true),
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    /// Whether this stands in for the list of the inbox.
    pub fn is_active(&self) -> bool {
        self.past_open || !self.query.is_empty()
    }

    /// Whether this stands in for the open mail of the inbox.
    pub fn covers_mail(&self) -> bool {
        self.is_active() && !matches!(self.panel, Panel::Inbox)
    }

    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.is_focused(window) || self.is_typing(window, cx)
    }

    /// Whether the search field has the keyboard.
    pub fn is_typing(&self, window: &Window, cx: &App) -> bool {
        self.search.read(cx).focus_handle(cx).is_focused(window)
    }

    pub fn focus_list(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |search, cx| search.focus(window, cx));
    }

    pub fn open_past(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.past_open = true;
        self.panel = Panel::Nothing;
        self.cursor = None;
        self.most = FIRST;
        self.load(cx);
        self.arrange(cx);
        self.focus_list(window, cx);
    }

    fn look_for(&mut self, typed: &str, cx: &mut Context<Self>) {
        let query = Query::new(typed);
        if query == self.query {
            return;
        }
        let was_active = self.is_active();
        self.query = query;
        self.cursor = None;
        self.most = FIRST;
        self.scroll.set_offset(point(px(0.), px(0.)));
        if !self.is_active() {
            self.close(cx);
            return;
        }
        // A mail of the inbox is not among past mail.
        if self.query.is_empty() && matches!(self.panel, Panel::Inbox) {
            self.panel = Panel::Nothing;
        }
        if !was_active {
            self.load(cx);
        }
        self.arrange(cx);
    }

    /// Leaves the picture, the search, and then past mail.
    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_top(window, cx) {
            return;
        }
        if self.query.is_empty() {
            self.close(cx);
            cx.emit(Browsed::Left);
            return;
        }
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        self.look_for("", cx);
        if self.is_active() {
            self.focus_list(window, cx);
        } else {
            cx.emit(Browsed::Left);
        }
    }

    fn close_top(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match self.shown().and_then(|shown| shown.view.as_ref()) {
            Some((view, _)) => view.update(cx, |view, cx| view.close_top(window, cx)),
            None => false,
        }
    }

    /// Shows the inbox again, without a search.
    pub fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        self.query = Query::default();
        self.close(cx);
        cx.emit(Browsed::Left);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.past_open = false;
        self.panel = Panel::Inbox;
        self.cursor = None;
        self.rows.clear();
        cx.emit(Browsed::Closed);
        cx.notify();
    }

    /// Lists again when mail left the inbox, which makes it past mail.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let held: HashSet<Origin> = {
            let inbox = self.inbox.read(cx);
            let mails = Kind::ALL.into_iter().flat_map(|kind| inbox.of_kind(kind));
            mails.map(|mail| mail.origin().clone()).collect()
        };
        let before = std::mem::replace(&mut self.held, held);
        if !self.is_active() || before == self.held {
            return;
        }
        if !before.is_subset(&self.held) {
            self.load(cx);
        }
        self.arrange(cx);
    }

    /// The next mail of the inbox among the results, now that the open one is
    /// gone. The panel is empty when there is none.
    pub fn next_waiting(&mut self, cx: &mut Context<Self>) -> Option<Origin> {
        self.follow(cx);
        if let Some(Place::Inbox(origin)) = &self.cursor {
            return Some(origin.clone());
        }
        self.panel = Panel::Nothing;
        cx.notify();
        None
    }

    /// Reads all mail. What was read before stays on screen meanwhile.
    fn load(&mut self, cx: &mut Context<Self>) {
        let inbox = self.inbox.read(cx);
        let pager = inbox.pager().clone();
        let recorded = inbox.record().origins();
        let known: HashMap<Origin, Arc<Past>> = self
            .past
            .iter()
            .map(|past| (past.origin().clone(), past.clone()))
            .collect();
        let read = cx
            .background_executor()
            .spawn(async move { past::read(&pager, &recorded, &known, Timestamp::now()) });
        self._loading = cx.spawn(async move |this, cx| {
            let read = read.await;
            // Fails only when the window closed meanwhile.
            let _ = this.update(cx, |this, cx| {
                this.is_loaded = true;
                match read {
                    Ok(past) => {
                        this.problem = None;
                        this.past = past;
                    }
                    Err(error) => {
                        let problem = format!("지난 메일을 읽지 못했습니다: {error:#}");
                        this.problem = Some(problem.into());
                    }
                }
                this.arrange(cx);
            });
        });
    }

    /// Lays out the rows anew. The keyboard goes from mail that left the inbox
    /// to the next result there.
    fn arrange(&mut self, cx: &mut Context<Self>) {
        let waiting = |rows: &[Row]| -> Vec<Place> {
            let places = rows.iter().filter_map(Row::place);
            places
                .filter(|place| matches!(place, Place::Inbox(_)))
                .collect()
        };
        let before = waiting(&self.rows);
        let at = before
            .iter()
            .position(|place| Some(place) == self.cursor.as_ref());
        let inbox = self.inbox.read(cx);
        let is_done = |past: &&Arc<Past>| {
            let origin = past.origin();
            !self.held.contains(origin) && (past.message.read || inbox.is_finished(origin))
        };
        let done = self.past.iter().filter(is_done);
        self.rows = if self.query.is_empty() {
            let done: Vec<Arc<Past>> = done.cloned().collect();
            by_session(&done, &self.unfolded, self.most)
        } else {
            let mails = Kind::ALL.into_iter().flat_map(|kind| inbox.of_kind(kind));
            let waiting = mails
                .filter(|mail| self.query.finds_mail(mail))
                .map(|mail| Arc::new(Past::new(mail.message.clone())));
            let done = done.filter(|past| self.query.finds(past));
            found(waiting.collect(), done.cloned().collect(), self.most)
        };
        let is_listed = |place: &Place| {
            self.rows
                .iter()
                .any(|row| row.place().as_ref() == Some(place))
        };
        self.cursor = self.cursor.take().filter(is_listed).or_else(|| {
            let mut after = waiting(&self.rows);
            let next = at?.min(after.len().checked_sub(1)?);
            Some(after.swap_remove(next))
        });
        cx.notify();
    }

    /// Goes from the search field to the results.
    pub fn enter_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_active() || self.rows.is_empty() {
            return;
        }
        self.focus_list(window, cx);
        if self.cursor.is_none() {
            self.step(1, window, cx);
        }
    }

    pub fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let places: Vec<(usize, Place)> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(item, row)| Some((item, row.place()?)))
            .collect();
        let at = places
            .iter()
            .position(|(_, place)| Some(place) == self.cursor.as_ref());
        let next = match at {
            Some(at) => at.checked_add_signed(by),
            None => Some(0),
        };
        if let Some((item, place)) = next.and_then(|next| places.get(next).cloned()) {
            self.scroll.scroll_to_item(item);
            self.reach(place, window, cx);
        }
    }

    /// Moves the keyboard to `place`, and shows the mail there.
    fn reach(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        self.cursor = Some(place.clone());
        match place {
            Place::Inbox(origin) => {
                self.panel = Panel::Inbox;
                cx.emit(Browsed::Open(origin));
            }
            Place::Past(origin) => self.show(&origin, window, cx),
            Place::Session(_) => self.panel = Panel::Nothing,
            Place::More => {}
        }
        cx.notify();
    }

    /// Does what the row under the keyboard is for besides showing a mail.
    pub fn activate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.cursor.clone() {
            Some(Place::Session(session)) => self.fold(session, cx),
            Some(Place::More) => {
                let place = |row: Option<&Row>| row.and_then(Row::place);
                let more = |row: &Row| matches!(row, Row::More(_));
                let last = self.rows.iter().position(more);
                let last = last.and_then(|more| place(self.rows.get(more.checked_sub(1)?)));
                self.most += FIRST;
                self.arrange(cx);
                // Goes on with the first of those that were added.
                self.cursor = last;
                self.step(1, window, cx);
            }
            _ => {}
        }
    }

    fn fold(&mut self, session: Session, cx: &mut Context<Self>) {
        if !self.unfolded.remove(&session) {
            self.unfolded.insert(session);
        }
        self.arrange(cx);
    }

    fn show(&mut self, origin: &Origin, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .shown()
            .is_some_and(|shown| shown.mail.origin() == origin)
        {
            return;
        }
        let Some(past) = self.past.iter().find(|past| past.origin() == origin) else {
            return;
        };
        let mail = Mail::new(past.message.clone());
        let chosen = chosen(self.inbox.read(cx).record().of(origin));
        if let (Some(surface), Some(chosen)) = (&mail.surface, chosen)
            && let Err(error) = surface.borrow_mut().restore(chosen)
        {
            self.problem = Some(format!("고른 값을 되살리지 못했습니다: {error:#}").into());
        }
        let scroll = ScrollHandle::new();
        let view = mail.surface.clone().map(|surface: Rc<RefCell<_>>| {
            let (local, scroll) = (mail.message.src_peer.is_none(), scroll.clone());
            let view = cx.new(|cx| {
                let mut view = SurfaceView::new(surface, local, scroll, window, cx);
                view.set_disabled(true, cx);
                view.unfold();
                view
            });
            // The window draws what lies over the mail.
            let changes = cx.observe(&view, |_, _, cx| cx.notify());
            (view, changes)
        });
        self.panel = Panel::Past(Box::new(Shown { mail, view, scroll }));
        cx.notify();
    }

    fn shown(&self) -> Option<&Shown> {
        match &self.panel {
            Panel::Past(shown) => Some(shown),
            Panel::Inbox | Panel::Nothing => None,
        }
    }

    #[cfg(test)]
    pub fn shown_id(&self) -> Option<i64> {
        self.shown().map(|shown| shown.mail.message.id)
    }

    /// The options chosen in the picker `component` of the mail on screen.
    #[cfg(test)]
    pub fn selected(&self, component: &str) -> Vec<String> {
        let surface = self
            .shown()
            .unwrap()
            .mail
            .surface
            .as_ref()
            .unwrap()
            .borrow();
        let id = crate::surface::tests::find(&surface, component);
        let chosen = crate::surface::selected(surface.node(id).unwrap());
        chosen.into_iter().map(str::to_owned).collect()
    }

    pub fn turn(&self, pages: f32, cx: &mut Context<Self>) {
        if let Some(shown) = self.shown() {
            message_view::turn(&shown.scroll, pages);
            cx.notify();
        }
    }

    /// Puts the mail on screen back into the inbox.
    fn reopen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.shown() else { return };
        let message = shown.mail.message.clone();
        let origin = message.origin.clone();
        if self.inbox.update(cx, |inbox, cx| inbox.reopen(message, cx)) {
            self.leave(window, cx);
            cx.emit(Browsed::Open(origin));
        }
    }

    /// The top of the list column: room for the window's buttons, and the
    /// search field.
    pub fn draw_search(&self) -> impl IntoElement + use<> {
        drag_area(div().h(TITLE_BAR).flex_none())
            .flex()
            .items_center()
            .pl(px(86.))
            .pr(px(10.))
            .child(
                div()
                    .id("search")
                    .key_context("MailSearch")
                    .flex_1()
                    .min_w_0()
                    .child(held(
                        Input::new(&self.search)
                            .small()
                            .aria_label("메일 검색")
                            .prefix(
                                Icon::new(IconName::Search)
                                    .xsmall()
                                    .text_color(rgb(theme::MUTED)),
                            )
                            .cleanable(true)
                            .bg(rgb(theme::FIELD)),
                    )),
            )
    }

    /// The list, in place of the inbox.
    /// `foot` is what the window says below any list.
    pub fn draw_list(
        &self,
        foot: Vec<AnyElement>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let reached = self.focus.is_focused(window) && window.last_input_was_keyboard();
        let now = Timestamp::now();
        let zone = TimeZone::system();
        let rows: Vec<AnyElement> = self
            .rows
            .iter()
            .map(|row| self.draw_row(row, reached, now, &zone, cx))
            .collect();
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .px(px(10.))
            .child(
                Button::new("back")
                    .ghost()
                    .small()
                    .icon(IconName::ArrowLeft)
                    .label("받은 메일")
                    .on_click(cx.listener(|this, _, window, cx| this.leave(window, cx))),
            )
            .child(div().flex_1())
            .when(self.query.is_empty(), |bar| {
                bar.child(
                    div()
                        .pr(px(8.))
                        .text_size(theme::SMALL)
                        .text_color(rgb(theme::MUTED))
                        .child("지난 30일"),
                )
            });
        let nothing = rows.is_empty().then(|| self.draw_nothing(cx));
        let problem = self.problem.clone().filter(|_| !rows.is_empty());
        let list = div()
            .id("past")
            .key_context("PastList")
            .track_focus(&self.focus)
            .track_scroll(&self.scroll)
            .role(accesskit::Role::ListBox)
            .aria_label(if self.query.is_empty() {
                "지난 메일"
            } else {
                "검색 결과"
            })
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .children(rows)
            .children(nothing);
        let problem = problem.map(|problem| {
            div()
                .flex_none()
                .px(px(18.))
                .py(px(8.))
                .text_size(theme::SMALL)
                .text_color(rgb(theme::WARNING))
                .child(problem)
        });
        let mut keys = Vec::new();
        if self.is_typing(window, cx) {
            if !self.rows.is_empty() {
                keys.push(("↓", "결과로 가기"));
            }
            keys.push(("Esc", "검색 끝내기"));
        } else {
            keys.extend([("J", "다음"), ("K", "이전")]);
            match &self.cursor {
                Some(Place::Session(session)) if self.unfolded.contains(session) => {
                    keys.push(("↩", "접기"));
                }
                Some(Place::Session(_)) => keys.push(("↩", "펼치기")),
                Some(Place::More) => keys.push(("↩", "더 보기")),
                _ => {}
            }
            keys.push(("Esc", "나가기"));
        }
        let keys = key_hints(keys);
        let mut parts = vec![bar.into_any_element(), list.into_any_element()];
        parts.extend(problem.map(IntoElement::into_any_element));
        parts.extend(foot);
        parts.push(keys.into_any_element());
        parts
    }

    /// Why there are no rows.
    fn draw_nothing(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let text = match &self.problem {
            Some(problem) => problem.to_string(),
            None if !self.is_loaded => "메일을 읽는 중".into(),
            None if self.query.is_empty() => "지난 30일 동안 끝낸 메일이 없습니다".into(),
            None => {
                let typed = self.search.read(cx).value();
                format!("‘{}’ 검색 결과가 없습니다", typed.trim())
            }
        };
        let clear = (self.is_loaded && !self.query.is_empty()).then(|| {
            Button::new("clear-search")
                .outline()
                .small()
                .label("검색어 지우기")
                .on_click(cx.listener(|this, _, window, cx| this.back(window, cx)))
        });
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_3()
            .px(px(18.))
            .pt(px(14.))
            .text_color(rgb(theme::MUTED))
            .child(text)
            .children(clear)
    }

    fn draw_row(
        &self,
        row: &Row,
        reached: bool,
        now: Timestamp,
        zone: &TimeZone,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let place = row.place();
        let is_here = place.is_some() && place == self.cursor;
        let reached = reached && is_here;
        let line = |past: &Past| Line {
            sender: past.sender.clone(),
            title: past.title.clone(),
            from: from(&past.sender, &past.machine),
            when: age(past.message.created_at, now, zone),
            open: is_here,
            reached,
            new: false,
            notes: Vec::new(),
            inside: false,
            unfolded: None,
        };
        let go = |place: Option<Place>| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| {
                if let Some(place) = place.clone() {
                    this.focus_list(window, cx);
                    this.reach(place, window, cx);
                    this.activate(window, cx);
                }
            })
        };
        match row {
            Row::Heading(name, count) => heading(name, *count).into_any_element(),
            Row::Session {
                newest,
                count,
                unfolded,
                ..
            } => {
                let mut line = line(newest);
                line.notes = vec![(format!("{count}개").into(), theme::MUTED)];
                line.unfolded = Some(*unfolded);
                line.draw(("session", newest.message.id as u64))
                    .aria_expanded(*unfolded)
                    .on_click(go(place))
                    .into_any_element()
            }
            Row::Inbox(past) => {
                let mut line = line(past);
                let inbox = self.inbox.read(cx);
                let mail = inbox.mail(past.origin());
                line.notes = mail
                    .and_then(|mail| message_view::state(inbox, mail))
                    .into_iter()
                    .collect();
                line.draw(("found", past.message.id as u64))
                    .on_click(go(place))
                    .into_any_element()
            }
            Row::Past { past, inside } => {
                let mut line = line(past);
                let last = self.inbox.read(cx).record().of(past.origin()).last();
                let note = last.and_then(noted);
                if *inside {
                    // It has no second line.
                    if let Some(note) = note {
                        line.when = format!("{note} · {}", line.when);
                    }
                    line.inside = true;
                } else {
                    line.notes = note
                        .map(|note| (note.into(), theme::MUTED))
                        .into_iter()
                        .collect();
                }
                line.draw(("past", past.message.id as u64))
                    .when(*inside, |row| row.ml(px(26.)))
                    .on_click(go(place))
                    .into_any_element()
            }
            Row::More(left) => div()
                .id("more-mail")
                .role(accesskit::Role::ListBoxOption)
                .flex_none()
                .mx_2()
                .my(px(1.))
                .px(px(8.))
                .py(px(7.))
                .rounded(px(8.))
                .border_2()
                .border_color(if reached {
                    rgb(theme::ACCENT_INK).into()
                } else {
                    transparent_black()
                })
                .cursor_pointer()
                .text_color(rgb(theme::ACCENT_INK))
                .hover(|row| row.bg(rgb(theme::HOVER)))
                .child(format!("{left}개 더 있습니다. 더 보기"))
                .on_click(go(place))
                .into_any_element(),
        }
    }

    /// What the panel shows in place of the open mail of the inbox.
    pub fn draw_panel(&self, narrow: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(Shown { mail, view, scroll }) = self.shown() else {
            return self.draw_guide();
        };
        let body = mail.message.body.clone();
        let controls = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .child(
                Button::new("copy-body")
                    .ghost()
                    .small()
                    .icon(IconName::Copy)
                    .tooltip("본문 복사")
                    .accessibility_label("본문 복사")
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(body.clone()));
                    }),
            )
            .child(
                Button::new("reopen")
                    .outline()
                    .small()
                    .icon(Icon::empty().path("icons/undo-2.svg"))
                    .label("다시 받은 메일로")
                    .on_click(cx.listener(|this, _, window, cx| this.reopen(window, cx))),
            );
        let entries = self.inbox.read(cx).record().of(mail.origin());
        let mut parts = draw_outcome(mail, entries);
        let view = view.as_ref().map(|(view, _)| view);
        parts.push(message_view::content(mail, view.cloned()));
        let id = mail.message.id;
        let over = view.and_then(|view| view.update(cx, |view, cx| view.over(cx)));
        vec![
            message_view::header(mail, 1, controls).into_any_element(),
            message_view::scrolled(id, scroll, narrow, parts, over).into_any_element(),
        ]
    }

    /// What the panel says until a mail is chosen.
    fn draw_guide(&self) -> Vec<AnyElement> {
        let (title, text) = if self.query.is_empty() {
            ("지난 메일", "메일을 고르면 보낸 답과 함께 보여 드립니다")
        } else {
            ("검색 결과", "메일을 고르면 여기에 보여 드립니다")
        };
        let guide = div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .px(px(34.))
            .child(Art::Reading.draw())
            .child(
                div()
                    .text_size(theme::READING)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .max_w(rems(28.))
                    .text_center()
                    .text_color(rgb(theme::MUTED))
                    .child(text),
            );
        vec![
            drag_area(div().h(TITLE_BAR).flex_none()).into_any_element(),
            guide.into_any_element(),
        ]
    }
}

/// Rows of past mail, one for each session: its only mail, or a row that
/// unfolds to its mail, up to `most`.
fn by_session(done: &[Arc<Past>], unfolded: &HashSet<Session>, most: usize) -> Vec<Row> {
    let mut rows = Vec::new();
    for (session, mails) in past::by_session(done) {
        if let [only] = &mails[..] {
            let past = only.clone();
            rows.push(Row::Past {
                past,
                inside: false,
            });
            continue;
        }
        let is_unfolded = unfolded.contains(&session);
        let count = mails.len();
        rows.push(Row::Session {
            session,
            newest: mails[0].clone(),
            count,
            unfolded: is_unfolded,
        });
        if is_unfolded {
            let shown = mails.into_iter().take(most);
            rows.extend(shown.map(|past| Row::Past { past, inside: true }));
            if count > most {
                rows.push(Row::More(count - most));
            }
        }
    }
    rows
}

/// Rows of what a search found, in the inbox and then in past mail.
fn found(waiting: Vec<Arc<Past>>, done: Vec<Arc<Past>>, most: usize) -> Vec<Row> {
    let mut rows = Vec::new();
    if !waiting.is_empty() {
        rows.push(Row::Heading("받은 메일", waiting.len()));
        rows.extend(waiting.into_iter().map(Row::Inbox));
    }
    let count = done.len();
    if count > 0 {
        rows.push(Row::Heading("지난 메일", count));
        let shown = done.into_iter().take(most);
        rows.extend(shown.map(|past| Row::Past {
            past,
            inside: false,
        }));
    }
    if count > most {
        rows.push(Row::More(count - most));
    }
    rows
}

/// What the surface held when it was last answered, if the answer was more
/// than words.
fn chosen(entries: &[Entry]) -> Option<&serde_json::Value> {
    let mut answers = entries
        .iter()
        .rev()
        .filter_map(|entry| match &entry.outcome {
            Outcome::Answered { data, .. } => Some(data.as_ref()),
            _ => None,
        });
    answers.next().flatten()
}

/// What a line of the list says about how a mail ended.
fn noted(entry: &Entry) -> Option<&'static str> {
    match entry.outcome {
        Outcome::Answered { .. } => Some("답함"),
        _ => None,
    }
}

/// What became of `mail`: the answers as they were sent, or how it ended
/// without one.
fn draw_outcome(mail: &Mail, entries: &[Entry]) -> Vec<Div> {
    let (now, zone) = (Timestamp::now(), TimeZone::system());
    let small = || div().text_size(theme::SMALL).text_color(rgb(theme::MUTED));
    let mut parts = message_view::answers(entries);
    if let Some(entry) = entries.last().filter(|_| parts.is_empty()) {
        let done = match mail.kind {
            Kind::Question => "답하지 않고 넘겼습니다",
            Kind::Notice => "확인했습니다",
        };
        parts.push(small().child(format!("{done} · {}", age(entry.at, now, &zone))));
    } else if parts.is_empty() && mail.kind == Kind::Question {
        parts.push(small().child("보낸 답 기록 없음"));
    }
    parts
}

#[cfg(test)]
mod tests {
    // Not `super::*`: it would bring in GPUI's `test`, shadowing the built-in one.
    use jiff::Timestamp;
    use serde_json::json;

    use super::chosen;
    use crate::pager::Origin;
    use crate::record::{Entry, Outcome};

    #[test]
    fn choices_are_those_of_the_last_answer() {
        let entry = |data: Option<serde_json::Value>| Entry {
            origin: Origin {
                store: "o".into(),
                id: 1,
            },
            at: Timestamp::UNIX_EPOCH,
            outcome: Outcome::Answered {
                event: "e".into(),
                body: "b".into(),
                data,
            },
        };
        let chose = entry(Some(json!({"pick": ["b"]})));
        assert!(chosen(std::slice::from_ref(&chose)).is_some());
        assert_eq!(chosen(&[chose, entry(None)]), None);
    }
}
