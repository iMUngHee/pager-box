//! The window: the list of mail, the open mail, and a way to answer it.

use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;

use crate::answer_bar::{Act, Offer, Preview, Situation, offer};
use crate::art::Art;
use crate::inbox::{Inbox, Progress};
use crate::pager::{INBOX_NAME, Origin};
use crate::rich_text::rich_text;
use crate::surface::Choice;
use crate::surface_view::{Pressed, SurfaceView, picture};
use crate::theme;
use crate::triage::{Kind, Mail, age};

actions!(
    mail,
    [
        /// Does what the main button of the open mail does.
        Submit,
        /// Closes the open notice.
        Acknowledge,
        OpenNext,
        OpenPrevious,
        /// Moves the keyboard to the field for the person's own words.
        Write,
        /// Closes the enlarged picture, or leaves the text field.
        Leave,
        /// Scrolls the open mail by a page.
        PageDown,
        PageUp,
        CloseWindow
    ]
);

const CONTEXT: &str = "Mail";
/// Below this the list and the margins shrink.
const NARROW: Pixels = px(1000.);
/// Room for the window's own buttons.
const TITLE_BAR: Pixels = px(46.);
/// The widest a message gets. The answer bar shares it, so both begin at the
/// same line.
const COLUMN: Pixels = px(720.);
/// As tall as the text field with one line.
const CONTROL: Pixels = px(36.);

/// Nobody can have read a mail that opened this recently.
const UNREAD: Duration = Duration::from_millis(400);
/// A held key repeats sooner than this.
const REPEAT: Duration = Duration::from_secs(1);

pub fn bind_keys(cx: &mut App) {
    // A letter is a command only while nothing is being written.
    let idle = Some("Mail && !Input && !PopupMenu");
    let writing = Some("Mail > Input");
    cx.bind_keys([
        KeyBinding::new("j", OpenNext, idle),
        KeyBinding::new("k", OpenPrevious, idle),
        KeyBinding::new("down", OpenNext, Some("MailList")),
        KeyBinding::new("up", OpenPrevious, Some("MailList")),
        KeyBinding::new("e", Acknowledge, idle),
        KeyBinding::new("r", Write, idle),
        KeyBinding::new("enter", Write, Some("MailList")),
        // Space presses the button or option that has the focus.
        KeyBinding::new("space", PageDown, Some("MailList")),
        KeyBinding::new("shift-space", PageUp, Some("MailList")),
        KeyBinding::new("pagedown", PageDown, idle),
        KeyBinding::new("pageup", PageUp, idle),
        KeyBinding::new("escape", Leave, idle),
        KeyBinding::new("escape", Leave, writing),
        KeyBinding::new("cmd-enter", Submit, Some(CONTEXT)),
        KeyBinding::new("cmd-enter", Submit, writing),
        KeyBinding::new("cmd-w", CloseWindow, Some(CONTEXT)),
    ]);
}

/// The mail on screen.
struct Open {
    origin: Origin,
    /// Its place in the list, for opening its neighbour once it is gone.
    place: usize,
    /// Its place among the children of the list, which include the headings.
    item: usize,
    /// Begins at the top for each mail.
    scroll: ScrollHandle,
    surface: Option<(Entity<SurfaceView>, [Subscription; 2])>,
}

pub struct MailWindow {
    inbox: Entity<Inbox>,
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
    _subscriptions: [Subscription; 3],
}

impl MailWindow {
    pub fn new(inbox: Entity<Inbox>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let reply = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 6));
        let subscriptions = [
            cx.observe_in(&inbox, window, |this, _, window, cx| {
                this.follow(window, cx);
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
            cx.observe_window_activation(window, |this, window, cx| this.see(window, cx)),
        ];
        let mut this = Self {
            inbox,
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

    /// The mail in the order of the list.
    fn order(&self, cx: &App) -> Vec<Origin> {
        let inbox = self.inbox.read(cx);
        inbox
            .of_kind(Kind::Question)
            .chain(inbox.of_kind(Kind::Notice))
            .map(|mail| mail.origin().clone())
            .collect()
    }

    /// The place of the mail at `place` among the children of the list.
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
        let order = self.order(cx);
        let open = self.open.as_ref();
        let place = open.and_then(|open| order.iter().position(|origin| *origin == open.origin));
        let item = place.map_or(0, |place| self.item(place, cx));
        if let (Some(open), Some(place)) = (&mut self.open, place) {
            open.place = place;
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
        let next = done.map_or(0, |open| open.place);
        // A question left above matters more than a notice below.
        let last = if questions > 0 {
            questions
        } else {
            order.len()
        };
        match order.get(next.min(last.saturating_sub(1))).cloned() {
            Some(origin) => self.show(&origin, window, cx),
            None => {
                self.reply
                    .update(cx, |reply, cx| reply.set_value("", window, cx));
                window.focus(&self.list_focus, cx);
            }
        }
        cx.notify();
    }

    /// Opens the mail a notification is about, once it is listed. It stays
    /// closed when it was answered meanwhile.
    pub fn request(&mut self, origin: &Origin, window: &mut Window, cx: &mut Context<Self>) {
        self.wanted = Some(origin.clone());
        self.follow(window, cx);
    }

    /// Opens a mail that is in the inbox.
    fn show(&mut self, origin: &Origin, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .open
            .as_ref()
            .is_some_and(|open| open.origin == *origin)
        {
            return;
        }
        let Some(place) = self.order(cx).iter().position(|listed| listed == origin) else {
            return;
        };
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
                // This window draws the main button and the enlarged picture.
                cx.observe(&view, |_, _, cx| cx.notify()),
            ];
            (view, subscriptions)
        });
        let with_surface = surface.is_some();
        let item = self.item(place, cx);
        self.copied = false;
        self.open = Some(Open {
            origin: origin.clone(),
            place,
            item,
            scroll,
            surface,
        });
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
        // A field of the mail before may have had the focus.
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    fn see(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(open) = &self.open
            && window.is_window_active()
        {
            let origin = open.origin.clone();
            self.inbox.update(cx, |inbox, cx| inbox.see(&origin, cx));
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
        let order = self.order(cx);
        let place = self.open.as_ref().map_or(0, |open| open.place);
        if let Some(origin) = place
            .checked_add_signed(by)
            .and_then(|place| order.get(place))
        {
            self.show(origin, window, cx);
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
            main_button: view.and_then(SurfaceView::main_button),
            has_buttons: view.is_some_and(SurfaceView::has_buttons),
            pointed: view.and_then(|view| view.pointed_choice(window)),
            failed: self.inbox.read(cx).problem(mail.origin()).is_some(),
        })
    }

    fn current_offer(&self, window: &Window, cx: &App) -> Option<Offer> {
        let mail = self.inbox.read(cx).mail(&self.open.as_ref()?.origin)?;
        Some(self.offer(mail, window, cx))
    }

    fn act(&mut self, origin: &Origin, act: Act, cx: &mut Context<Self>) {
        self.inbox.update(cx, |inbox, cx| match act {
            Act::Answer(choice) => inbox.answer(origin, choice.as_ref(), cx),
            Act::Acknowledge => inbox.acknowledge(origin, cx),
        });
    }

    fn act_on_open(&mut self, act: Act, cx: &mut Context<Self>) {
        if let Some(open) = &self.open {
            let origin = open.origin.clone();
            // A click that was meant for the mail before.
            if !self.just_opened(cx) {
                self.act(&origin, act, cx);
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

    /// Scrolls the open mail by `pages`, less a little to keep one's place.
    fn turn(&self, pages: f32, cx: &mut Context<Self>) {
        if let Some(open) = &self.open {
            let offset = open.scroll.offset();
            let by = open.scroll.bounds().size.height * 0.85 * pages;
            let lowest = -open.scroll.max_offset().y;
            let y = (offset.y - by).max(lowest).min(px(0.));
            open.scroll.set_offset(point(offset.x, y));
            cx.notify();
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(act) = self.current_offer(window, cx).and_then(|offer| offer.act) {
            self.act_on_open(act, cx);
        }
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.open.as_ref().and_then(|open| open.surface.as_ref());
        if let Some((view, _)) = view
            && view.read(cx).enlarged().is_some()
        {
            view.update(cx, |view, cx| view.close_enlarged(cx));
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
            let text = crate::surface::readable(choice, words);
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.copied = true;
            cx.notify();
        }
    }

    /// Whether something was written or chosen for `mail` and not sent.
    fn list(&self, narrow: bool, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let inbox = self.inbox.read(cx);
        let now = Timestamp::now();
        let zone = TimeZone::system();
        let reached = self.list_focus.is_focused(window) && window.last_input_was_keyboard();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (kind, name) in [(Kind::Question, "답할 메일"), (Kind::Notice, "알림")] {
            let count = inbox.of_kind(kind).count();
            if count == 0 {
                continue;
            }
            let heading = div()
                .flex()
                .gap_2()
                .px(px(18.))
                .pt(px(12.))
                .pb(px(5.))
                .text_size(theme::SMALL)
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(theme::MUTED))
                .child(name)
                .child(count.to_string());
            rows.push(heading.into_any_element());
            for mail in inbox.of_kind(kind) {
                let when = age(mail.message.created_at, now, &zone);
                rows.push(self.row(mail, inbox, when, reached, cx).into_any_element());
            }
        }
        let trouble = inbox.trouble().cloned();
        let status = inbox.status().clone();
        let empty = rows.is_empty();
        let foot = |color: u32, icon: Option<IconName>, text: SharedString| {
            div()
                .flex()
                .gap_2()
                .px(px(18.))
                .py(px(8.))
                .text_size(theme::SMALL)
                .text_color(rgb(color))
                .children(icon.map(|icon| Icon::new(icon).xsmall().mt(px(2.))))
                .child(div().flex_1().min_w_0().child(text))
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(if narrow { px(260.) } else { px(316.) })
            .child(drag_area(div().h(TITLE_BAR).flex_none()))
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
                    .children(rows),
            )
            // The panel says it while there is no mail to show.
            .children(trouble.filter(|_| !empty).map(|trouble| {
                foot(theme::WARNING, Some(IconName::TriangleAlert), trouble).id("trouble")
            }))
            .when(!status.is_empty(), |side| {
                side.child(foot(theme::MUTED, None, status).id("status"))
            })
            .when(!empty, |side| side.child(key_hints()))
    }

    fn row(
        &self,
        mail: &Mail,
        inbox: &Inbox,
        when: String,
        reached: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let origin = mail.origin().clone();
        let open = self.open.as_ref().is_some_and(|open| open.origin == origin);
        let new = !inbox.is_seen(&origin);
        let draft = self.inbox.read(cx).has_draft(mail);
        let sending = inbox.progress(&origin) != Progress::Open;
        let failed = !sending && inbox.problem(&origin).is_some();
        let note = if sending {
            Some(("보내는 중", theme::MUTED))
        } else if failed {
            Some(("처리하지 못함", theme::BAD))
        } else if draft {
            Some(("작성 중", theme::ACCENT_INK))
        } else {
            None
        };
        let label = format!(
            "{}{}, {}, {when}",
            if new { "새 메일 " } else { "" },
            mail.title,
            mail.sender()
        );
        div()
            .id(("mail", mail.message.id as u64))
            .role(accesskit::Role::ListBoxOption)
            .aria_label(label)
            .aria_selected(open)
            .flex_none()
            .flex()
            .gap(px(10.))
            .mx_2()
            .my(px(1.))
            .px(px(8.))
            .py(px(7.))
            .rounded(px(8.))
            .border_2()
            .border_color(if open && reached {
                rgb(theme::ACCENT_INK).into()
            } else {
                transparent_black()
            })
            .cursor_pointer()
            .when(open, |row| row.bg(rgb(theme::SELECTED)))
            .when(!open, |row| row.hover(|row| row.bg(rgb(theme::HOVER))))
            .child(theme::avatar(&mail.sender()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .line_clamp(2)
                                    .text_ellipsis()
                                    .font_weight(if new {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .child(mail.title.clone()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(theme::SMALL)
                                    .text_color(rgb(theme::MUTED))
                                    .child(when),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(theme::SMALL)
                            .text_color(rgb(theme::MUTED))
                            .child(div().flex_1().min_w_0().truncate().child(format!(
                                "{} · {}",
                                mail.sender(),
                                mail.machine()
                            )))
                            .children(note.map(|(text, color)| {
                                div().flex_none().text_color(rgb(color)).child(text)
                            }))
                            .when(new, |line| {
                                line.child(
                                    div()
                                        .flex_none()
                                        .size(px(6.))
                                        .rounded_full()
                                        .bg(rgb(theme::ACCENT_INK)),
                                )
                            }),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.show(&origin, window, cx);
                window.focus(&this.list_focus, cx);
            }))
    }

    fn header(&self, mail: &Mail, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let now = Timestamp::now();
        let when = age(mail.message.created_at, now, &TimeZone::system());
        let (icon, kind, color) = match mail.kind {
            Kind::Question => (
                "icons/message-circle-question-mark.svg",
                "질문",
                theme::ACCENT_INK,
            ),
            Kind::Notice => ("icons/bell.svg", "알림", theme::MUTED),
        };
        let body = mail.message.body.clone();
        let origin = mail.origin().clone();
        let this = cx.weak_entity();
        let skip = match (mail.kind, self.inbox.read(cx).has_draft(mail)) {
            (_, true) => "쓴 답을 버리고 넘기기",
            (Kind::Question, false) => "답하지 않고 넘기기",
            (Kind::Notice, false) => "확인",
        };
        let skippable = self.inbox.read(cx).progress(mail.origin()) == Progress::Open;
        let menu = Button::new("more")
            .ghost()
            .small()
            .icon(IconName::Ellipsis)
            .accessibility_label("더 보기")
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let (this, body, origin) = (this.clone(), body.clone(), origin.clone());
                menu.item(PopupMenuItem::new(skip).disabled(!skippable).on_click(
                    move |_, _, cx| {
                        // Fails only when the window closed meanwhile.
                        let _ = this.update(cx, |this, cx| {
                            this.act(&origin, Act::Acknowledge, cx);
                        });
                    },
                ))
                .item(PopupMenuItem::new("본문 복사").on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(body.clone()));
                }))
            });
        // Drawn here, outside the message, so that a message cannot pretend to
        // come from someone else.
        drag_area(div())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .h(TITLE_BAR)
            .pl(px(20.))
            .pr(px(12.))
            .border_b_1()
            .border_color(rgb(theme::LINE))
            .child(theme::avatar(&mail.sender()))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(mail.sender()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(theme::MUTED))
                    .child(format!("{}  {when}", mail.machine())),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .text_size(theme::SMALL)
                    .text_color(rgb(color))
                    .child(Icon::empty().path(icon).xsmall())
                    .child(kind),
            )
            .child(menu)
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
        let incomplete = mail
            .surface
            .as_ref()
            .is_some_and(|surface| surface.borrow().has_undrawn());
        let incomplete = (incomplete && idle).then(|| {
            small().text_color(rgb(theme::WARNING)).child(
                "이 메일에는 아직 보여 드리지 못하는 항목이 있습니다. 그 항목은 고칠 수 없습니다.",
            )
        });
        let as_written = offer.preview == Some(Preview::AsWritten);
        let as_written = as_written.then(|| {
            small()
                .truncate()
                .text_color(rgb(theme::MUTED))
                .child(format!("{to}에게 쓴 글 그대로 보냅니다"))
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
                                .max_h(px(76.))
                                .overflow_y_scroll()
                                .child(content.text),
                        )
                        // Below the text and not in it, so that a long text
                        // does not hide it.
                        .children(content.data.map(|data| {
                            div()
                                .id("data")
                                .max_h(px(38.))
                                .overflow_y_scroll()
                                .text_color(rgb(theme::MUTED))
                                .child(format!("함께 보내는 값: {data}"))
                        }))
                        .when(untouched, |preview| {
                            preview.child(
                                div()
                                    .text_color(rgb(theme::WARNING))
                                    .child("보낸 쪽이 미리 채운 값 그대로입니다"),
                            )
                        }),
                )
        });
        let hint = offer
            .hint
            .filter(|_| idle)
            .map(|hint| small().text_color(rgb(theme::MUTED)).child(hint));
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
                .child(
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
        });
        let words_alone = offer.words_alone.then(|| {
            Button::new("words-alone")
                .outline()
                .h(CONTROL)
                .label("글만 보내기")
                .disabled(!idle)
                .on_click(cx.listener(|this, _, _, cx| this.act_on_open(Act::Answer(None), cx)))
        });
        let main = Button::new("answer")
            .primary()
            .h(CONTROL)
            .label(match progress {
                Progress::Open => offer.label,
                Progress::Busy => "보내는 중".into(),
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
            .children(incomplete)
            .children(preview)
            .children(as_written)
            .children(hint)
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
        let enlarged = view.as_ref().and_then(|view| {
            let image = view.read(cx).enlarged()?;
            let view = view.clone();
            Some(
                div()
                    .id("enlarged")
                    .absolute()
                    .inset_0()
                    .overflow_hidden()
                    .occlude()
                    .bg(rgb(theme::WINDOW))
                    .cursor_pointer()
                    .role(accesskit::Role::Button)
                    .aria_label("사진 닫기")
                    .on_click(move |_, _, cx| view.update(cx, |view, cx| view.close_enlarged(cx)))
                    .child(div().absolute().inset_2().child(picture(&image))),
            )
        });
        let id = mail.message.id as u64;
        let unreadable = mail.unreadable.as_ref().map(|reason| {
            div()
                .flex()
                .gap_2()
                .px_3()
                .py(px(10.))
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(theme::LINE))
                .bg(rgb(theme::BLOCK))
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .xsmall()
                        .mt(px(3.))
                        .text_color(rgb(theme::WARNING)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child("이 메일의 화면을 그리지 못했습니다. 글로 답할 수 있습니다.")
                        .child(
                            div()
                                .text_size(theme::SMALL)
                                .text_color(rgb(theme::MUTED))
                                .line_clamp(3)
                                .child(format!("보낸 세션에 알려 줄 이유: {reason}")),
                        ),
                )
        });
        let content = div()
            .w_full()
            .max_w(COLUMN)
            .flex()
            .flex_col()
            .gap(px(18.))
            .children(mail.heading.clone().map(|heading| {
                div()
                    .text_size(theme::TITLE)
                    .line_height(relative(1.35))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(heading)
            }))
            .when(!mail.text.is_empty(), |content| {
                content.child(
                    div()
                        .text_size(theme::READING)
                        .line_height(relative(1.65))
                        .child(rich_text(("text", id), mail.text.clone())),
                )
            })
            .children(unreadable)
            .children(view);
        let side = side(narrow);
        vec![
            self.header(mail, cx).into_any_element(),
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id(("message", id))
                        .when_some(self.open.as_ref(), |message, open| {
                            message.track_scroll(&open.scroll)
                        })
                        .size_full()
                        .overflow_y_scroll()
                        .child(
                            div()
                                .flex()
                                .justify_center()
                                .px(side)
                                .pt(px(22.))
                                .pb(px(30.))
                                .child(content),
                        ),
                )
                .children(enlarged)
                .into_any_element(),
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
                    .max_w(px(420.))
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

/// The margin beside a message and the answer bar.
fn side(narrow: bool) -> Pixels {
    if narrow { px(20.) } else { px(34.) }
}

/// What the keys of the list do.
fn key_hints() -> impl IntoElement {
    let keys = [
        ("J", "다음"),
        ("K", "이전"),
        ("R", "답장"),
        ("Space", "내리기"),
    ];
    div()
        .flex()
        .flex_wrap()
        .gap_x(px(12.))
        .gap_y_1()
        .px(px(18.))
        .py(px(12.))
        .text_size(theme::SMALL)
        .text_color(rgb(theme::MUTED))
        .children(keys.map(|(key, does)| {
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .child(
                    div()
                        .px(px(5.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(rgb(theme::LINE))
                        .bg(rgb(theme::FIELD))
                        .child(key),
                )
                .child(does)
        }))
}

/// Whether any of the child at `item` was visible in the last frame.
fn in_sight(scroll: &ScrollHandle, item: usize) -> bool {
    scroll.bounds_for_item(item).is_some_and(|child| {
        // The bounds of a child do not include how far the view is scrolled.
        let shown = Bounds::new(child.origin + scroll.offset(), child.size);
        shown.intersects(&scroll.bounds())
    })
}

/// Lets the window be moved by `area`, which stands in for a title bar.
fn drag_area(area: Div) -> Stateful<Div> {
    area.id("title-bar")
        .on_mouse_down(MouseButton::Left, |event, window, _| {
            if event.click_count == 2 {
                window.titlebar_double_click();
            } else {
                window.start_window_move();
            }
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
            match mail {
                Some(mail) => self.mail(&mail, narrow, window, cx),
                None => self.blank(cx),
            }
        };
        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Submit, window, cx| {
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
            .on_action(cx.listener(|this, _: &Acknowledge, window, cx| {
                let offer = this.current_offer(window, cx);
                let is_notice = offer.is_some_and(|offer| offer.act == Some(Act::Acknowledge));
                if is_notice {
                    this.act_on_key(Act::Acknowledge, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenNext, window, cx| this.step(1, window, cx)))
            .on_action(cx.listener(|this, _: &OpenPrevious, window, cx| {
                this.step(-1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Write, window, cx| {
                let origin = this.open.as_ref().map(|open| &open.origin);
                let mail = origin.and_then(|origin| this.inbox.read(cx).mail(origin));
                // Without a name to answer the field is not drawn.
                if mail.is_some_and(|mail| mail.message.reply_to.is_some()) {
                    this.reply.update(cx, |reply, cx| reply.focus(window, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| this.turn(1., cx)))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| this.turn(-1., cx)))
            .on_action(cx.listener(|this, _: &Leave, window, cx| this.leave(window, cx)))
            .on_action(cx.listener(|_, _: &CloseWindow, window, _| window.remove_window()))
            .flex()
            .size_full()
            .bg(rgb(theme::WINDOW))
            .text_color(rgb(theme::INK))
            .text_size(theme::NORMAL)
            .line_height(relative(1.5))
            .child(self.list(narrow, window, cx))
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

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext, px};

    use super::{MailWindow, bind_keys, in_sight};
    use crate::inbox::tests::Fixture;
    use crate::inbox::{Inbox, Progress};
    use crate::surface::tests::COMPARE;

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
        let origin = |id| crate::pager::Origin {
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

    #[gpui_kit::test]
    fn a_question_is_not_closed_by_the_key_for_notices(cx: &mut TestAppContext) {
        let fixture = Fixture::new(1);
        let inbox = fixture.start(cx);
        cx.run_until_parked();
        let (mail, cx) = open(&inbox, cx);
        press("e", cx);
        assert_eq!(shown(&mail, cx), Some(1));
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
