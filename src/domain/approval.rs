//! What the person signs when a session asks for their approval.
//!
//! pager defines the signed bytes ("Signed approvals" in its reference) and
//! judges the signature. Everything here has to match it to the byte.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::domain::message::{INBOX_NAME, Origin};

/// Keeps a signature made for anything else from counting as an approval.
const DOMAIN: &str = "pager approval v1";
/// Where pager looks for the keys that count.
const KEY_FILE: &str = "/etc/pager/approval-keys";
/// What pager takes for the end of a line besides `\n`. It refuses them, since
/// two texts that differ in them only look the same.
const LINE_BREAKS: [&str; 7] = [
    "\r\n", "\r", "\u{2028}", "\u{2029}", "\u{85}", "\u{b}", "\u{c}",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Approve,
    Decline,
}

impl Decision {
    /// The word pager knows it by.
    pub fn word(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Decline => "decline",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Approve => "승인",
            Self::Decline => "거절",
        }
    }

    pub fn sentence(self) -> &'static str {
        match self {
            Self::Approve => "승인합니다",
            Self::Decline => "거절합니다",
        }
    }

    /// What macOS shows while it asks who the person is. The decision comes
    /// first, where no title can pretend to be it.
    pub fn reason(self, title: &str) -> String {
        const LONGEST: usize = 60;
        let mut shown: String = title.chars().take(LONGEST).collect();
        if shown.len() < title.len() {
            shown.push('…');
        }
        format!("{}: {shown}", self.label())
    }

    /// The answer that holds the decision and the person's `words`.
    pub fn answer(self, words: &str) -> String {
        match plain(words.trim()) {
            words if words.is_empty() => self.sentence().to_owned(),
            words => format!("{}\n\n{words}", self.sentence()),
        }
    }

    /// The person's words in what [`Self::answer`] made.
    pub fn words(self, answer: &str) -> &str {
        let rest = answer.strip_prefix(self.sentence());
        rest.map_or(answer, str::trim_start)
    }
}

/// A decision with the signature over it. It is kept as it was made, since
/// pager stores a repeated answer once only while nothing in it changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signed {
    pub decision: Decision,
    pub signed_at_ms: i64,
    /// DER in base64.
    pub signature: String,
}

/// What one signature covers. An approval can therefore not be moved to
/// another question, reworded, or passed off as recent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statement {
    pub question: Origin,
    /// The whole body of the question.
    pub asked: String,
    pub decision: Decision,
    /// The whole body of the answer.
    pub answer: String,
    pub signed_at_ms: i64,
}

impl Statement {
    pub fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        push_text(&mut out, DOMAIN);
        push_text(&mut out, &self.question.store);
        out.extend(self.question.id.to_be_bytes());
        out.extend(Sha256::digest(self.asked.as_bytes()));
        push_text(&mut out, self.decision.word());
        push_text(&mut out, &self.answer);
        out.extend(self.signed_at_ms.to_be_bytes());
        out
    }

    pub fn signed(&self, signature: &[u8]) -> Signed {
        Signed {
            decision: self.decision,
            signed_at_ms: self.signed_at_ms,
            signature: STANDARD.encode(signature),
        }
    }
}

/// The length comes first, so that moving a letter from one text to the next
/// never yields the same bytes.
fn push_text(out: &mut Vec<u8>, text: &str) {
    out.extend((text.len() as u64).to_be_bytes());
    out.extend(text.as_bytes());
}

/// `text` with `\n` as its only line break.
pub fn plain(text: &str) -> String {
    let mut text = text.to_owned();
    for other in LINE_BREAKS {
        text = text.replace(other, "\n");
    }
    text
}

/// `text` with everything written out that would hide or reorder part of it,
/// because the person approves what they see.
pub fn visible(text: &str) -> String {
    const MOST_BLANK: usize = 2;
    let mut lines = Vec::new();
    let mut blank = 0;
    for line in text.split('\n') {
        if line.trim().is_empty() {
            blank += 1;
            if blank <= MOST_BLANK {
                lines.push(String::new());
            }
            continue;
        }
        if blank > MOST_BLANK {
            // They would push what follows out of sight.
            lines.push(format!("‹빈 줄 {}개 더›", blank - MOST_BLANK));
        }
        blank = 0;
        lines.push(line.chars().map(visible_letter).collect());
    }
    lines.join("\n")
}

fn visible_letter(letter: char) -> String {
    let hides = matches!(letter,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
        | '\u{180b}'..='\u{180f}' | '\u{2000}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
        | '\u{205f}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}'
        | '\u{fff0}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}');
    if hides || letter.is_control() && letter != '\t' {
        format!("‹U+{:04X}›", u32::from(letter))
    } else {
        letter.to_string()
    }
}

/// The public half of the key that signs: an uncompressed P-256 point.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicKey(pub Vec<u8>);

impl PublicKey {
    /// A short form to compare with the one `pager approval` prints.
    pub fn fingerprint(&self) -> String {
        let sum = Sha256::digest(&self.0);
        format!("SHA256:{}", STANDARD_NO_PAD.encode(sum))
    }

    /// The commands that make this key count on a machine, beside those that
    /// count there already. The app does not run them: only an administrator
    /// may say whose approval counts.
    pub fn commands(&self) -> String {
        let encoded = STANDARD.encode(&self.0);
        // pager refuses a file that names two keys the same.
        let sum = Sha256::digest(&self.0);
        let name: String = sum
            .iter()
            .take(4)
            .map(|byte| format!("{byte:02x}"))
            .collect();
        format!(
            "sudo install -d -m 755 /etc/pager\n\
             grep -qsF \"{encoded}\" {KEY_FILE} || \
             echo \"{INBOX_NAME}-{name} {encoded}\" | sudo tee -a {KEY_FILE}\n\
             sudo chmod 644 {KEY_FILE}\n\
             pager approval\n"
        )
    }
}

/// What pager made of a signed answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Counts,
    /// Another machine judges it when it gets there.
    Later,
    /// The answer is stored, but the session is told that it approves nothing.
    Worthless(String),
}

impl Verdict {
    /// Reads what `pager send` printed about it.
    pub fn read(state: Option<&str>, reason: Option<&str>) -> Self {
        let why = match state {
            Some("approved" | "declined") => return Self::Counts,
            None => return Self::Later,
            Some("late") => "서명한 지 한 시간이 넘었습니다. 다시 결정해 주세요",
            Some("repeated") => {
                "이미 결정한 질문이라 먼저 한 결정이 그대로 유효합니다. 이 메일은 넘기면 됩니다"
            }
            Some("not_yours") => "질문한 세션이 아닌 곳에 도착했습니다",
            Some("invalid") => {
                "등록된 키로 한 서명이 아니거나 질문이 그사이 바뀌었습니다. 앱을 다시 열어 확인하세요"
            }
            Some(other) => {
                let reason = reason.filter(|reason| !reason.is_empty());
                let reason = reason.unwrap_or(other);
                return Self::Worthless(format!("pager가 서명을 확인하지 못했습니다({reason})"));
            }
        };
        Self::Worthless(why.to_owned())
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// The example that pager keeps for every program that signs, from
    /// `internal/approval/testdata/vector.json` of pager 0.14.
    pub fn example() -> Statement {
        Statement {
            question: Origin {
                store: "0123456789abcdef0123456789abcdef".into(),
                id: 12,
            },
            asked: "Deploy 1.4.2 to production?\nIt restarts the API.".into(),
            decision: Decision::Approve,
            answer: "네, 18시 이후에요.".into(),
            signed_at_ms: 1_798_092_000_123,
        }
    }
    pub const PUBLIC_KEY: &str =
        "BAPMmK47n1AOaY/0b8AOabiraF06WqxBpvq53j7dSnxwWvpkrMnxthvOK3uEwOiwCrZ6vChjmzWF0fM/3VSEmCI=";
    pub const SIGNATURE: &str = "MEQCIFO6jrc+pW1q5kUZDHh/58o2ieOoTk/Kgx/Q8fSoZmOpAiA9Lo/4iU0iTrXITLMeroDgHPyD3pH6BdGFTN0rB7O2jA==";
    const BYTES: &str = "0000000000000011706167657220617070726f76616c2076310000000000000020303132333435363738396162636465663031323334353637383961626364656\
        6000000000000000c63275fce218022f7afcfcf375f9aee9c32449cc1714f09654fd7edbe9765172d0000000000000007617070726f76650000000000000018\
        eb84a42c203138ec8b9c20ec9db4ed9b84ec9790ec9a942e000001a2a6a28b7b";

    pub fn decoded(text: &str) -> Vec<u8> {
        STANDARD.decode(text).unwrap()
    }

    #[test]
    fn the_signed_bytes_are_those_of_pager() {
        let bytes: String = example()
            .bytes()
            .iter()
            .map(|it| format!("{it:02x}"))
            .collect();
        assert_eq!(bytes, BYTES);
    }

    #[test]
    fn the_key_is_named_as_pager_names_it() {
        let key = PublicKey(decoded(PUBLIC_KEY));
        assert_eq!(
            key.fingerprint(),
            "SHA256:U3NIfPUwlL2nSkIWHi0inGDrT4ahbJAesai9YXEr2GQ"
        );
        assert!(
            key.commands()
                .contains(&format!("{PUBLIC_KEY}\" | sudo tee -a"))
        );
    }

    #[test]
    fn an_answer_holds_the_decision_and_the_words() {
        let decision = Decision::Decline;
        assert_eq!(decision.answer(" \n"), "거절합니다");
        let answer = decision.answer("내일\r\n다시\u{2028}봐요 ");
        assert_eq!(answer, "거절합니다\n\n내일\n다시\n봐요");
        assert_eq!(decision.words(&answer), "내일\n다시\n봐요");
        assert_eq!(decision.words("거절합니다"), "");
    }

    #[test]
    fn the_system_prompt_begins_with_the_decision() {
        assert_eq!(Decision::Approve.reason("지울까요?"), "승인: 지울까요?");
        let long = Decision::Decline.reason(&"가".repeat(80));
        assert!(long.starts_with("거절: 가") && long.ends_with("가…"));
    }

    #[test]
    fn nothing_in_a_question_is_hidden() {
        assert_eq!(visible("가\n\t나 👍"), "가\n\t나 👍");
        assert_eq!(
            visible("a\u{202e}b\u{200b}\u{7}"),
            "a‹U+202E›b‹U+200B›‹U+0007›"
        );
        assert_eq!(visible("가\n\n\n나"), "가\n\n\n나");
        let far = format!("가{}\n나", "\n ".repeat(40));
        assert_eq!(visible(&far), "가\n\n\n‹빈 줄 38개 더›\n나");
    }

    #[test]
    fn only_two_words_of_pager_count() {
        for state in ["approved", "declined"] {
            assert_eq!(Verdict::read(Some(state), None), Verdict::Counts);
        }
        assert_eq!(Verdict::read(None, None), Verdict::Later);
        for state in [
            "unsigned",
            "invalid",
            "late",
            "repeated",
            "not_yours",
            "new",
        ] {
            let verdict = Verdict::read(Some(state), Some(""));
            assert!(matches!(verdict, Verdict::Worthless(why) if !why.is_empty()));
        }
        let unchecked = Verdict::read(Some("unchecked"), Some("no key file"));
        assert!(matches!(unchecked, Verdict::Worthless(why) if why.contains("no key file")));
    }
}
