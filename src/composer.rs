//! The test window: a reply field and buttons for each system feature the
//! app depends on.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _};
use gpui_kit::*;

use crate::approval::{Approval, Signer, verify};

/// Starts the tag of every test notification. The time follows, because macOS
/// updates a notification whose tag it already shows without a new banner.
pub const NOTIFICATION_TAG_PREFIX: &str = "pager-box-test-";

/// One line of the window's history.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Entry {
    Sent(SharedString),
    Signed(SharedString),
    NotSigned(SharedString),
}

pub struct Composer {
    input: Entity<TextareaState>,
    history: Vec<Entry>,
    status: SharedString,
    signing: bool,
    _input_events: Subscription,
}

impl Composer {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 8)
                .submit_on_enter(true)
                .placeholder("한글을 빠르게 입력해 보세요. Enter 전송, Shift+Enter 줄바꿈")
        });
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if let InputEvent::PressEnter { shift: false, .. } = event {
                this.send(window, cx);
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        Self {
            input,
            history: Vec::new(),
            status: "준비됨".into(),
            signing: false,
            _input_events: events,
        }
    }

    pub fn set_status(&mut self, status: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.status = status.into();
        cx.notify();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value();
        if text.trim().is_empty() {
            return;
        }
        self.history.push(Entry::Sent(text));
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    fn notify_system(&mut self, cx: &mut Context<Self>) {
        let posted_at = now_ms();
        cx.show_system_notification(SystemNotification {
            tag: format!("{NOTIFICATION_TAG_PREFIX}{posted_at}").into(),
            title: "pager-box".into(),
            body: "알림을 클릭하면 창에 기록됩니다.".into(),
            actions: Vec::new(),
        });
        self.set_status("알림을 요청했습니다", cx);
    }

    fn approve(&mut self, cx: &mut Context<Self>) {
        let body = self.input.read(cx).value().to_string();
        self.signing = true;
        self.set_status("Touch ID를 기다리는 중", cx);
        let signed = cx
            .background_executor()
            .spawn(async move { sign_and_check(body) });
        cx.spawn(async move |this, cx| {
            let entry = match signed.await {
                Ok(result) => Entry::Signed(result.into()),
                Err(error) => Entry::NotSigned(format!("서명 안 됨: {error:#}").into()),
            };
            // Fails only when the window closed while waiting.
            let _ = this.update(cx, |this, cx| {
                this.signing = false;
                this.history.push(entry);
                this.set_status("준비됨", cx);
                // The system's prompt takes the focus, so take it back.
                cx.activate(true);
            });
        })
        .detach();
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// Signs `body`, then confirms that the signature covers that text only.
fn sign_and_check(body: String) -> Result<String> {
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    let dir = PathBuf::from(home).join("Library/Application Support/pager-box");
    let signer = Signer::open(&dir)?;
    let approval = Approval {
        recipient_session: "test-session".into(),
        question_id: 1,
        body,
        signed_at_ms: now_ms(),
    };
    let signature = signer.sign(
        &approval,
        "이 답장을 직접 승인했다는 서명을 만들려고 합니다",
    )?;

    let mut altered = approval;
    altered.body.push('!');
    let tamper = match verify(&altered, signer.public_key(), &signature) {
        Ok(()) => "변조된 본문이 통과함 (실패)",
        Err(_) => "변조된 본문은 거부됨",
    };
    Ok(format!("서명 확인됨 ({}바이트), {tamper}", signature.len()))
}

impl Render for Composer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let history = self.history.iter().map(|entry| {
            let (text, background, foreground) = match entry {
                Entry::Sent(text) => (text, theme.secondary, theme.secondary_foreground),
                Entry::Signed(text) => (text, theme.success, theme.success_foreground),
                Entry::NotSigned(text) => (text, theme.danger, theme.danger_foreground),
            };
            div()
                .p_2()
                .rounded_md()
                .bg(background)
                .text_color(foreground)
                .child(text.clone())
        });
        div()
            .flex()
            .flex_col()
            .size_full()
            .gap_3()
            .p_4()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                div()
                    .id("history")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .gap_2()
                    .overflow_y_scroll()
                    .children(history),
            )
            .child(Textarea::new(&self.input))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("send")
                            .primary()
                            .label("보내기")
                            .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
                    )
                    .child(
                        Button::new("notify")
                            .label("알림 테스트")
                            .on_click(cx.listener(|this, _, _, cx| this.notify_system(cx))),
                    )
                    .child(
                        Button::new("approve")
                            .label("Touch ID 서명 테스트")
                            .disabled(self.signing)
                            .on_click(cx.listener(|this, _, _, cx| this.approve(cx))),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.status.clone()),
            )
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: it would bring in GPUI's `test`, shadowing the built-in one.
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;

    use super::{Composer, Entry};

    #[gpui_kit::test]
    fn enter_sends_and_shift_enter_breaks_the_line(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (composer, cx) = cx.add_window_view(Composer::new);

        cx.update(|window, cx| {
            window.render_frame(cx);
            window.press("enter", cx);
        });
        composer.read_with(cx, |this, _| assert!(this.history.is_empty()));

        cx.update(|window, cx| {
            window.input("첫 줄", cx);
            window.press("shift-enter", cx);
            window.input("둘째 줄", cx);
        });
        composer.read_with(cx, |this, _| assert!(this.history.is_empty()));

        cx.update(|window, cx| window.press("enter", cx));
        composer.read_with(cx, |this, cx| {
            assert_eq!(this.history, [Entry::Sent("첫 줄\n둘째 줄".into())]);
            assert_eq!(this.input.read(cx).value(), "");
        });
    }
}
