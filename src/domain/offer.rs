//! What the bar below an open mail offers to do.

use crate::domain::approval::Decision;
use crate::domain::surface::{self, Choice};
use crate::domain::triage::Kind;

/// The one button that answers. It is drawn below the message, next to the
/// person's own words, instead of inside the surface.
pub struct MainButton {
    pub label: String,
    /// What it answers now, or what is still missing.
    pub choice: Result<Choice, String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// Sends a choice, the person's words, or both.
    Answer(Option<Choice>),
    /// Signs a decision and sends it with the person's words.
    Decide(Decision),
    /// Closes the mail without an answer.
    Acknowledge,
}

/// The mail as the bar needs to know it.
pub struct Situation<'a> {
    pub kind: Kind,
    /// Whether the sender has a name an answer can go to.
    pub can_answer: bool,
    pub words: &'a str,
    /// Whether a signature of the person is asked for.
    pub wants_approval: bool,
    /// Whether a signature made now can count.
    pub can_sign: bool,
    pub main_button: Option<MainButton>,
    /// Whether buttons inside the message answer.
    pub has_buttons: bool,
    /// What the button under the pointer or the focus answers.
    pub pointed: Option<Choice>,
    /// Whether an attempt to send failed.
    pub failed: bool,
}

#[derive(Debug, PartialEq)]
pub enum Preview {
    /// The main button sends what the text field shows, and nothing else.
    AsWritten,
    /// The main button sends this.
    Choice(Content),
    /// The button of the message that is pointed at sends this. The main
    /// button does not.
    Pointed(Content),
}

/// An answer that holds a choice.
#[derive(Debug, PartialEq)]
pub struct Content {
    pub text: String,
    /// The part for a program, when it says something else than the text.
    pub data: Option<String>,
}

impl Content {
    fn new(choice: &Choice, words: &str) -> Self {
        Self {
            text: surface::readable(Some(choice), words),
            data: choice.data.clone(),
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Offer {
    pub label: String,
    /// What the main button does, unless something is missing.
    pub act: Option<Act>,
    /// The text the recipient would read.
    pub preview: Option<Preview>,
    /// Why the main button does nothing or does less than expected.
    pub hint: Option<String>,
    /// Whether the person's words can also go without the choice.
    pub words_alone: bool,
    /// Whether the person can also decline.
    pub decline: bool,
}

pub fn offer(situation: Situation) -> Offer {
    let Situation {
        kind,
        can_answer,
        words,
        wants_approval,
        can_sign,
        main_button,
        has_buttons,
        pointed,
        failed,
    } = situation;
    let send = |label: String| {
        if failed {
            "다시 보내기".into()
        } else {
            label
        }
    };
    let has_words = !words.trim().is_empty();
    let acknowledge = |hint: Option<&str>| Offer {
        label: "확인".into(),
        act: Some(Act::Acknowledge),
        preview: None,
        hint: hint.map(Into::into),
        words_alone: false,
        decline: false,
    };
    if !can_answer {
        return acknowledge(Some("보낸 세션에 이름이 없어 답장할 수 없습니다"));
    }
    if wants_approval {
        let hint = "‘승인합니다’나 ‘거절합니다’에 쓴 글을 붙여, 본인 확인 뒤에 서명해 보냅니다";
        return Offer {
            label: Decision::Approve.label().into(),
            act: can_sign.then_some(Act::Decide(Decision::Approve)),
            preview: None,
            hint: can_sign.then(|| hint.into()),
            words_alone: has_words,
            decline: can_sign,
        };
    }
    if let Some(MainButton { label, choice }) = main_button {
        return match choice {
            Ok(choice) => Offer {
                label: send(label),
                preview: Some(Preview::Choice(Content::new(&choice, words))),
                act: Some(Act::Answer(Some(choice))),
                hint: None,
                words_alone: has_words,
                decline: false,
            },
            Err(missing) if has_words => Offer {
                label: "글만 보내기".into(),
                act: Some(Act::Answer(None)),
                preview: Some(Preview::AsWritten),
                hint: Some(missing),
                words_alone: false,
                decline: false,
            },
            Err(missing) => Offer {
                label,
                act: None,
                preview: None,
                hint: Some(missing),
                words_alone: false,
                decline: false,
            },
        };
    }
    if kind == Kind::Notice && !has_words {
        return acknowledge(None);
    }
    let press = if has_words {
        "메일 안의 버튼을 누르면 쓴 글도 함께 보냅니다"
    } else {
        "메일 안의 버튼을 누르면 바로 보냅니다"
    };
    let hint = (has_buttons && pointed.is_none()).then(|| press.into());
    Offer {
        label: if has_buttons {
            "글만 보내기".into()
        } else {
            send("답장 보내기".into())
        },
        act: has_words.then_some(Act::Answer(None)),
        preview: match pointed {
            Some(choice) => Some(Preview::Pointed(Content::new(&choice, words))),
            None => has_words.then_some(Preview::AsWritten),
        },
        hint,
        words_alone: false,
        decline: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::surface::tests::chosen;

    fn asked<'a>(words: &'a str) -> Situation<'a> {
        Situation {
            kind: Kind::Question,
            can_answer: true,
            words,
            wants_approval: false,
            can_sign: false,
            main_button: None,
            has_buttons: false,
            pointed: None,
            failed: false,
        }
    }

    #[test]
    fn a_question_for_approval_is_decided_or_answered_in_words() {
        let asks = |words, can_sign| Situation {
            wants_approval: true,
            can_sign,
            ..asked(words)
        };
        let ready = offer(asks("", true));
        assert_eq!(ready.act, Some(Act::Decide(Decision::Approve)));
        assert!(ready.decline && !ready.words_alone);
        let unknown = offer(asks("왜요?", false));
        assert_eq!(unknown.act, None, "it would count for nothing");
        assert!(!unknown.decline && unknown.words_alone);
    }

    fn button(choice: Result<Choice, String>) -> Option<MainButton> {
        Some(MainButton {
            label: "결정".into(),
            choice,
        })
    }

    #[test]
    fn a_question_waits_for_words() {
        assert_eq!(offer(asked(" \n")).act, None);
        let written = offer(asked("네"));
        assert_eq!(written.act, Some(Act::Answer(None)));
        assert_eq!(written.preview, Some(Preview::AsWritten));
    }

    #[test]
    fn a_notice_is_acknowledged_until_something_is_written() {
        let notice = |words| Situation {
            kind: Kind::Notice,
            ..asked(words)
        };
        assert_eq!(offer(notice("")).act, Some(Act::Acknowledge));
        let written = offer(notice("고마워요"));
        assert_eq!(written.act, Some(Act::Answer(None)));
        assert_eq!(written.label, "답장 보내기");
        assert_eq!(written.preview, Some(Preview::AsWritten));
    }

    #[test]
    fn the_main_button_sends_the_choice_with_the_words() {
        let choice = chosen("B 선택");
        let ready = offer(Situation {
            main_button: button(Ok(choice.clone())),
            ..asked("여백 때문에")
        });
        assert_eq!(ready.label, "결정");
        assert_eq!(ready.act, Some(Act::Answer(Some(choice))));
        let content = Content {
            text: "B 선택\n\n여백 때문에".into(),
            data: Some("[test]".into()),
        };
        assert_eq!(ready.preview, Some(Preview::Choice(content)));
        assert!(ready.words_alone);
    }

    #[test]
    fn words_can_go_while_the_choice_is_incomplete() {
        let blocked = |words| {
            offer(Situation {
                main_button: button(Err("고르지 않음".into())),
                ..asked(words)
            })
        };
        assert_eq!(blocked("").act, None);
        let written = blocked("둘 다 싫어요");
        assert_eq!(written.act, Some(Act::Answer(None)));
        assert_eq!(written.label, "글만 보내기");
        assert_eq!(written.hint.as_deref(), Some("고르지 않음"));
    }

    #[test]
    fn a_pointed_button_shows_what_it_sends() {
        let over = offer(Situation {
            has_buttons: true,
            pointed: Some(chosen("승인")),
            ..asked("금요일에")
        });
        let content = Content {
            text: "승인\n\n금요일에".into(),
            data: Some("[test]".into()),
        };
        assert_eq!(over.preview, Some(Preview::Pointed(content)));
        assert_eq!(over.hint, None);
        // The main button still sends the words alone, and says so.
        assert_eq!(over.act, Some(Act::Answer(None)));
        assert_eq!(over.label, "글만 보내기");
        let away = offer(Situation {
            has_buttons: true,
            ..asked("")
        });
        assert_eq!((away.act, away.preview), (None, None));
        assert!(away.hint.is_some());
    }

    #[test]
    fn a_failed_answer_is_offered_again() {
        let failed = |main_button, has_buttons| {
            let situation = Situation {
                main_button,
                has_buttons,
                failed: true,
                ..asked("네")
            };
            offer(situation).label
        };
        assert_eq!(failed(None, false), "다시 보내기");
        assert_eq!(failed(button(Ok(chosen("B"))), false), "다시 보내기");
        // What failed may have been one of the buttons.
        assert_eq!(failed(None, true), "글만 보내기");
    }

    #[test]
    fn a_sender_without_a_name_is_only_acknowledged() {
        let deaf = offer(Situation {
            can_answer: false,
            main_button: button(Ok(chosen("B"))),
            ..asked("네")
        });
        assert_eq!(deaf.act, Some(Act::Acknowledge));
        assert!(deaf.hint.is_some());
    }
}
