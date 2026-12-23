//! The window: the oldest unread message, and a way to answer it.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _};
use gpui_kit::*;

use crate::composer::Composer;
use crate::pager::{Message, Pager};
use crate::surface::{Answer, Surface, split_body};
use crate::surface_view::{Answered, SurfaceView, picture};

const POLL_EVERY: Duration = Duration::from_secs(3);

/// A message on screen.
struct Open {
    message: Message,
    text: SharedString,
    surface: Option<(Entity<SurfaceView>, Subscription)>,
    /// Why the message's surface is not shown.
    problem: Option<SharedString>,
    /// The last answer tried and its event ID. A retry that means the same
    /// sends both again, so pager stores it once.
    tried: Option<(Answer, String)>,
    /// Whether pager stored an answer, though the message is still unread.
    answered: bool,
}

pub struct MailWindow {
    pager: Pager,
    open: Option<Open>,
    reply: Entity<TextareaState>,
    /// Shown while there is no mail.
    composer: Entity<Composer>,
    status: SharedString,
    /// Why the inbox could not be read, until it can.
    read_problem: Option<SharedString>,
    busy: bool,
    /// How many messages were closed. A listing begun before the last one was
    /// closed still names it as unread.
    closed: usize,
    _polling: Task<()>,
}

impl MailWindow {
    pub fn new(pager: Pager, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| Composer::new(window, cx));
        let reply = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 5)
                .placeholder("글로 답장하기")
        });
        let polling = cx.spawn_in(window, async move |this, cx| {
            // Waits for each listing, so a pager that hangs is not started again.
            while let Ok(refreshed) =
                this.update_in(cx, |this, window, cx| this.refresh(window, cx))
            {
                refreshed.await;
                cx.background_executor().timer(POLL_EVERY).await;
            }
        });
        Self {
            pager,
            open: None,
            reply,
            composer,
            status: "".into(),
            read_problem: None,
            busy: false,
            closed: 0,
            _polling: polling,
        }
    }

    pub fn composer(&self) -> WeakEntity<Composer> {
        self.composer.downgrade()
    }

    /// Reads the inbox in the background, and opens the oldest message.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        let pager = self.pager.clone();
        let closed = self.closed;
        let listed = cx.background_executor().spawn(async move { pager.list() });
        cx.spawn_in(window, async move |this, cx| {
            let listed = listed.await;
            // Fails only when the window closed meanwhile.
            let _ = this.update_in(cx, |this, window, cx| {
                this.listed(closed, listed, window, cx);
            });
        })
    }

    /// Takes the result of a listing begun when `closed` messages were closed.
    fn listed(
        &mut self,
        closed: usize,
        listed: anyhow::Result<Vec<Message>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.read_problem = listed
            .as_ref()
            .err()
            .map(|error| format!("메일을 읽지 못했습니다: {error:#}").into());
        cx.notify();
        match listed {
            Ok(_) if self.closed != closed => {}
            Ok(messages) => self.receive(messages, window, cx),
            Err(_) => {}
        }
    }

    /// Opens the oldest message unless one is already on screen.
    fn receive(&mut self, messages: Vec<Message>, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.is_some() || self.busy {
            return;
        }
        let Some(message) = messages.into_iter().next() else {
            return;
        };
        let (text, block) = split_body(&message.body);
        let local = message.src_peer.is_none();
        let (surface, problem) = match block.map(|block| Surface::parse(&block)) {
            Some(Ok(surface)) => {
                let view = cx.new(|cx| SurfaceView::new(surface, local, window, cx));
                let answers =
                    cx.subscribe_in(&view, window, |this, _, Answered(answer), window, cx| {
                        this.send(answer.clone(), window, cx);
                    });
                // Shows or hides the enlarged picture, which this window draws.
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                (Some((view, answers)), None)
            }
            Some(Err(error)) => {
                let problem = format!("화면을 그리지 못해 글만 보여줍니다: {error:#}");
                (None, Some(problem.into()))
            }
            None => (None, None),
        };
        self.open = Some(Open {
            message,
            text: text.into(),
            surface,
            problem,
            tried: None,
            answered: false,
        });
        self.update_surface(cx);
        self.reply
            .update(cx, |reply, cx| reply.set_value("", window, cx));
        cx.notify();
    }

    fn send_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let body = self.reply.read(cx).value().to_string();
        if !body.trim().is_empty() {
            let meaning = body.clone();
            self.send(Answer { body, meaning }, window, cx);
        }
    }

    fn send(&mut self, answer: Answer, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_answer() {
            return;
        }
        let Some(open) = &mut self.open else { return };
        let (answer, event) = match open.tried.take() {
            Some((tried, event)) if tried.meaning == answer.meaning => (tried, event),
            _ => (answer, new_event(open.message.id)),
        };
        open.tried = Some((answer.clone(), event.clone()));
        let message = open.message.clone();
        let first_line = answer.body.lines().next().unwrap_or_default().to_owned();
        let work = self.run(cx, move |pager| {
            pager.reply(&message, &event, &answer.body)?;
            Ok(pager.mark_read(message.id))
        });
        cx.spawn_in(window, async move |this, cx| {
            let sent = work.await;
            // Fails only when the window closed meanwhile.
            let _ = this.update_in(cx, |this, window, cx| match sent {
                Ok(Ok(())) => this.close(format!("보냈습니다: {first_line}"), window, cx),
                Ok(Err(error)) => {
                    if let Some(open) = &mut this.open {
                        open.answered = true;
                    }
                    this.settle(
                        format!("답장은 보냈지만 읽음으로 표시하지 못했습니다: {error:#}"),
                        cx,
                    );
                }
                Err(error) => this.settle(format!("보내지 못했습니다: {error:#}"), cx),
            });
        })
        .detach();
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.open else { return };
        if self.busy {
            return;
        }
        let id = open.message.id;
        let work = self.run(cx, move |pager| pager.mark_read(id));
        cx.spawn_in(window, async move |this, cx| {
            let marked = work.await;
            // Fails only when the window closed meanwhile.
            let _ = this.update_in(cx, |this, window, cx| match marked {
                Ok(()) => this.close("읽음으로 표시했습니다".into(), window, cx),
                Err(error) => {
                    this.settle(format!("읽음으로 표시하지 못했습니다: {error:#}"), cx);
                }
            });
        })
        .detach();
    }

    /// Runs `work` in the background. Nothing else can start until
    /// [`Self::settle`].
    fn run<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Pager) -> anyhow::Result<T> + Send + 'static,
    ) -> Task<anyhow::Result<T>> {
        self.busy = true;
        self.update_surface(cx);
        cx.notify();
        let pager = self.pager.clone();
        cx.background_executor().spawn(async move { work(&pager) })
    }

    fn settle(&mut self, status: String, cx: &mut Context<Self>) {
        self.busy = false;
        self.status = status.into();
        self.update_surface(cx);
        cx.notify();
    }

    /// Closes the message, and opens the next one.
    fn close(&mut self, status: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open = None;
        self.closed += 1;
        self.settle(status, cx);
        self.refresh(window, cx).detach();
    }

    fn can_answer(&self) -> bool {
        !self.busy
            && self
                .open
                .as_ref()
                .is_some_and(|open| open.message.reply_to.is_some() && !open.answered)
    }

    fn update_surface(&mut self, cx: &mut Context<Self>) {
        let disabled = !self.can_answer();
        if let Some((view, _)) = self.open.as_ref().and_then(|open| open.surface.as_ref()) {
            view.update(cx, |view, cx| view.set_disabled(disabled, cx));
        }
    }
}

fn new_event(message: i64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!("pager-box-{message}-{now}")
}

impl Render for MailWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let window = div()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground);
        let status = div().px_4().pb_2().text_sm().text_color(muted).child(
            self.read_problem
                .clone()
                .unwrap_or_else(|| self.status.clone()),
        );
        let Some(open) = &self.open else {
            return window
                .child(div().flex_1().min_h_0().child(self.composer.clone()))
                .child(status);
        };

        // The sender is drawn here, outside the surface, so that the surface
        // cannot pretend to come from someone else.
        let from = match &open.message.src_peer {
            Some(peer) => format!("{} ({peer})", open.message.sender_label),
            None => open.message.sender_label.clone(),
        };
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(border)
            .child(div().font_weight(FontWeight::SEMIBOLD).child(from))
            .child(
                Button::new("read")
                    .ghost()
                    .label("읽음")
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.dismiss(window, cx))),
            );
        let problem = open
            .problem
            .clone()
            .map(|problem| div().text_sm().text_color(cx.theme().danger).child(problem));
        let surface = open.surface.as_ref().map(|(view, _)| view);
        let enlarged = surface.and_then(|view| {
            let image = view.read(cx).enlarged()?;
            let view = view.clone();
            Some(
                div()
                    .id("enlarged")
                    .absolute()
                    .inset_0()
                    .p_2()
                    .occlude()
                    .bg(cx.theme().background)
                    .cursor_pointer()
                    .role(accesskit::Role::Button)
                    .aria_label("사진 닫기")
                    .on_click(move |_, _, cx| view.update(cx, |view, cx| view.close_enlarged(cx)))
                    .child(picture(&image)),
            )
        });
        let can_answer = self.can_answer();
        window
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        // A new ID for each message starts it at the top.
                        div()
                            .id(("message", open.message.id as u64))
                            .flex()
                            .flex_col()
                            .size_full()
                            .overflow_y_scroll()
                            .gap_3()
                            .p_4()
                            .child(open.text.clone())
                            .children(problem)
                            .children(surface.cloned()),
                    )
                    .children(enlarged),
            )
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap_2()
                    .p_4()
                    .border_t_1()
                    .border_color(border)
                    .child(div().flex_1().child(Textarea::new(&self.reply)))
                    .child(
                        Button::new("reply")
                            .label("답장")
                            .disabled(!can_answer)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.send_reply(window, cx)),
                            ),
                    ),
            )
            .child(status)
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: it would bring in GPUI's `test`, shadowing the built-in one.
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{PlatformInput, ScrollDelta, ScrollEvent, TestAppContext, point, px};

    use super::MailWindow;
    use crate::pager::Message;
    use crate::pager::tests::{fake, message};
    use crate::surface::Answer;
    use crate::surface::tests::COMPARE;

    /// Lists messages 1 and 2 until each is read, and logs every other call.
    const INBOX: &str = r#"
dir=$(dirname "$0")
case $1 in
ls) sep=''; printf '['
    for id in 1 2; do
      [ -e "$dir/read-$id" ] && continue
      printf '%s{"id":%s,"sender_label":"a","reply_to":"a","reply_session":"s","src_peer":null,"body":"mail %s"}' "$sep" $id $id
      sep=','
    done; printf ']' ;;
read) [ ! -e "$dir/unreadable" ] && touch "$dir/read-$2" ;;
send) echo "$*" >> "$dir/sent"; [ ! -e "$dir/broken" ] ;;
esac"#;

    fn plain(text: &str) -> Answer {
        Answer {
            body: text.into(),
            meaning: text.into(),
        }
    }

    fn shown(window: &MailWindow) -> Option<i64> {
        window.open.as_ref().map(|open| open.message.id)
    }

    #[gpui_kit::test]
    fn an_answer_opens_the_next_message_at_once(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (dir, pager) = fake(INBOX);
        let (mail, cx) = cx.add_window_view(|window, cx| MailWindow::new(pager, window, cx));
        cx.run_until_parked();
        mail.read_with(cx, |mail, _| assert_eq!(shown(mail), Some(1)));

        mail.update_in(cx, |mail, window, cx| {
            mail.send(plain("네"), window, cx);
        });
        cx.run_until_parked();
        mail.read_with(cx, |mail, _| {
            assert_eq!(shown(mail), Some(2));
            assert_eq!(mail.status, "보냈습니다: 네");
        });
        let sent = std::fs::read_to_string(dir.path().join("sent")).unwrap();
        assert!(sent.ends_with(" a -- 네\n"), "{sent}");
    }

    #[gpui_kit::test]
    fn a_listing_begun_before_an_answer_does_not_reopen_the_message(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (_dir, pager) = fake("echo '[]'");
        let (mail, cx) = cx.add_window_view(|window, cx| MailWindow::new(pager, window, cx));
        cx.run_until_parked();
        mail.update_in(cx, |mail, window, cx| {
            mail.listed(0, Ok(vec![message("q")]), window, cx);
            mail.send(plain("네"), window, cx);
        });
        cx.run_until_parked();
        for (begun_at, open) in [(0, None), (1, Some(7))] {
            mail.update_in(cx, |mail, window, cx| {
                mail.listed(begun_at, Ok(vec![message("q")]), window, cx);
            });
            mail.read_with(cx, |mail, _| assert_eq!(shown(mail), open));
        }
    }

    #[gpui_kit::test]
    fn a_failed_answer_stays_open_and_retries_with_the_same_event(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (dir, pager) = fake(INBOX);
        std::fs::write(dir.path().join("broken"), "").unwrap();
        let (mail, cx) = cx.add_window_view(|window, cx| MailWindow::new(pager, window, cx));
        cx.run_until_parked();
        for body in ["네", "네", "아니요"] {
            mail.update_in(cx, |mail, window, cx| mail.send(plain(body), window, cx));
            cx.run_until_parked();
            mail.read_with(cx, |mail, _| assert_eq!(shown(mail), Some(1)));
        }
        let sent = std::fs::read_to_string(dir.path().join("sent")).unwrap();
        let events: Vec<&str> = sent
            .lines()
            .map(|line| line.split(' ').nth(6).unwrap())
            .collect();
        assert_eq!(events[0], events[1]);
        assert_ne!(events[1], events[2]);
    }

    #[gpui_kit::test]
    fn an_answer_whose_message_stays_unread_is_not_sent_twice(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (dir, pager) = fake(INBOX);
        std::fs::write(dir.path().join("unreadable"), "").unwrap();
        let (mail, cx) = cx.add_window_view(|window, cx| MailWindow::new(pager, window, cx));
        cx.run_until_parked();
        for body in ["네", "아니요"] {
            mail.update_in(cx, |mail, window, cx| mail.send(plain(body), window, cx));
            cx.run_until_parked();
        }
        let sent = std::fs::read_to_string(dir.path().join("sent")).unwrap();
        assert_eq!(sent.lines().count(), 1, "{sent}");

        std::fs::remove_file(dir.path().join("unreadable")).unwrap();
        mail.update_in(cx, |mail, window, cx| mail.dismiss(window, cx));
        cx.run_until_parked();
        mail.read_with(cx, |mail, _| assert_eq!(shown(mail), Some(2)));
    }

    #[gpui_kit::test]
    fn a_long_message_scrolls_to_its_buttons(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (_dir, pager) = fake("echo '[]'");
        let (mail, cx) = cx.add_window_view(|window, cx| MailWindow::new(pager, window, cx));
        let body = format!("{}```a2ui\n{COMPARE}\n```", "긴 설명\n".repeat(40));
        mail.update_in(cx, |mail, window, cx| {
            mail.receive(vec![message(&body)], window, cx);
        });
        cx.update(|window, cx| {
            window.render_frame(cx);
            let height = window.viewport_size().height;
            assert!(window.find("send:button").bounds().origin.y > height);
            let down = ScrollDelta::Pixels(point(px(0.), px(-5000.)));
            let wheel = ScrollEvent {
                position: point(px(20.), height / 2.),
                delta: down,
                ..Default::default()
            };
            window.dispatch_event(PlatformInput::Scroll(wheel), cx);
            window.render_frame(cx);
            let button = window.find("send:button").bounds();
            assert!(button.origin.y + button.size.height < height);
        });
    }

    #[gpui_kit::test]
    fn a_surface_that_cannot_be_drawn_leaves_the_text_and_a_reason(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (_dir, pager) = fake("echo '[]'");
        let (mail, cx) = cx.add_window_view(|window, cx| MailWindow::new(pager, window, cx));
        mail.update_in(cx, |mail, window, cx| {
            mail.receive(vec![message("글\n```a2ui\n{}\n```")], window, cx);
            let open = mail.open.as_ref().unwrap();
            assert_eq!(open.text, "글");
            assert!(open.problem.is_some() && open.surface.is_none());
            assert!(mail.can_answer());
        });
    }

    #[gpui_kit::test]
    fn a_read_error_goes_away_once_the_inbox_can_be_read(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (_dir, pager) = fake("echo '[]'");
        let (mail, cx) = cx.add_window_view(|window, cx| MailWindow::new(pager, window, cx));
        mail.update_in(cx, |mail, window, cx| {
            mail.listed(0, Err(anyhow::anyhow!("locked")), window, cx);
            assert!(mail.read_problem.is_some());
            mail.listed(0, Ok(Vec::new()), window, cx);
            assert!(mail.read_problem.is_none());
        });
    }

    #[gpui_kit::test]
    fn a_sender_nothing_reaches_cannot_be_answered(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (_dir, pager) = fake("echo '[]'");
        let (mail, cx) = cx.add_window_view(|window, cx| MailWindow::new(pager, window, cx));
        let mut deaf = message("q");
        deaf.reply_to = None;
        mail.update_in(cx, |mail, window, cx| {
            mail.receive(vec![deaf], window, cx);
            assert!(!mail.can_answer());
        });
    }

    #[gpui_kit::test]
    fn a_typed_reply_is_sent_and_an_empty_one_is_not(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (dir, pager) = fake(INBOX);
        let (mail, cx) = cx.add_window_view(|window, cx| MailWindow::new(pager, window, cx));
        cx.run_until_parked();
        let click = |window: &mut gpui_kit::Window, cx: &mut gpui_kit::App| {
            window.render_frame(cx);
            window.click("reply", cx);
        };
        cx.update(click);
        cx.run_until_parked();
        assert!(!dir.path().join("sent").exists());

        mail.update_in(cx, |mail, window, cx| {
            mail.reply.update(cx, |reply, cx| reply.focus(window, cx));
        });
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.input("좋아요", cx);
        });
        cx.update(click);
        cx.run_until_parked();
        let sent = std::fs::read_to_string(dir.path().join("sent")).unwrap();
        assert!(sent.ends_with(" -- 좋아요\n"), "{sent}");
    }

    #[gpui_kit::test]
    fn a_surface_answers_only_a_sender_that_can_be_reached(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let button = serde_json::json!({"version": "1.0", "createSurface": {
            "surfaceId": "s", "catalogId": a2ui_catalog_basic::CATALOG_ID,
            "components": [
                {"id": "root", "component": "Button", "child": "label",
                 "action": {"event": {"name": "go", "userMessage": "가자"}}},
                {"id": "label", "component": "Text", "text": "가기"}]}});
        for (reply_to, answers) in [(None, 0), (Some("a".to_owned()), 1)] {
            let (dir, pager) =
                fake(r#"[ "$1" = ls ] && echo '[]' || echo "$*" >> "$(dirname "$0")/calls""#);
            let (mail, cx) = cx.add_window_view(|window, cx| MailWindow::new(pager, window, cx));
            let mut asked = message(&format!("```a2ui\n{button}\n```"));
            asked.reply_to = reply_to;
            mail.update_in(cx, |mail, window, cx| {
                mail.receive(vec![asked], window, cx);
            });
            cx.update(|window, cx| {
                window.render_frame(cx);
                window.click("root:button", cx);
            });
            cx.run_until_parked();
            let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap_or_default();
            assert_eq!(calls.matches("-- 가자").count(), answers, "{calls}");
        }
    }

    #[gpui_kit::test]
    fn new_mail_does_not_replace_the_open_message(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (_dir, pager) = fake("echo '[]'");
        let (mail, cx) = cx.add_window_view(|window, cx| MailWindow::new(pager, window, cx));
        mail.update_in(cx, |mail, window, cx| {
            for id in [1, 2] {
                let next = Message { id, ..message("q") };
                mail.receive(vec![next], window, cx);
                assert_eq!(shown(mail), Some(1));
            }
        });
    }
}
