//! Evidence that the person at this Mac authenticated to approve a reply.
//!
//! It does not show that they read the reply: the system prompt displays only
//! the caller's reason, and any process of this user can run the helper.
//!
//! Anything running as the same user can write mail that claims to be from the
//! human, so an approval carries a signature that only the Secure Enclave can
//! make, and only after Touch ID or the login password.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context as _, Result, bail, ensure};
use p256::ecdsa::signature::Verifier as _;
use p256::ecdsa::{Signature, VerifyingKey};

const HELPER: &str = "pager-box-sign";
const DOMAIN: &[u8] = b"pager-box approval v1";

/// What one approval covers. Every field is signed, so an approval cannot be
/// moved to another session or question, reworded, or passed off as recent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approval {
    pub recipient_session: String,
    pub question_id: u64,
    pub body: String,
    pub signed_at_ms: u64,
}

impl Approval {
    /// The signed bytes. Text is length-prefixed so that moving a character
    /// from one field to the next never yields the same bytes.
    fn signed_bytes(&self) -> Vec<u8> {
        let mut out = DOMAIN.to_vec();
        for text in [&self.recipient_session, &self.body] {
            out.extend((text.len() as u64).to_be_bytes());
            out.extend(text.as_bytes());
        }
        out.extend(self.question_id.to_be_bytes());
        out.extend(self.signed_at_ms.to_be_bytes());
        out
    }
}

/// Checks a DER signature against an uncompressed P-256 public key.
pub fn verify(approval: &Approval, public_key: &[u8], signature: &[u8]) -> Result<()> {
    let verifier =
        VerifyingKey::from_sec1_bytes(public_key).context("read the approval public key")?;
    let signature = Signature::from_der(signature).context("read the approval signature")?;
    verifier
        .verify(&approval.signed_bytes(), &signature)
        .context("the signature does not match this approval")
}

/// The Secure Enclave key of this Mac, reached through the bundled helper.
pub struct Signer {
    helper: PathBuf,
    blob: PathBuf,
    public_key: Vec<u8>,
}

impl Signer {
    /// Opens the signer kept in `dir`, creating it the first time.
    pub fn open(dir: &Path) -> Result<Self> {
        let helper = std::env::current_exe()?.with_file_name(HELPER);
        ensure!(
            helper.is_file(),
            "{HELPER} is missing: run the app that scripts/bundle.sh builds"
        );
        let (blob, public) = (dir.join("approval-signer"), dir.join("approval-signer.pub"));
        if !blob.exists() {
            fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
            let made = Command::new(&helper)
                .arg("create")
                .args([&blob, &public])
                .output()
                .context("run the signing helper")?;
            ensure!(
                made.status.success(),
                "create the approval signer: {}",
                String::from_utf8_lossy(&made.stderr).trim()
            );
        }
        let public_key = fs::read(&public).with_context(|| format!("read {}", public.display()))?;
        Ok(Self {
            helper,
            blob,
            public_key,
        })
    }

    /// Asks the person to authenticate and returns a verified signature.
    /// Blocks until they answer.
    pub fn sign(&self, approval: &Approval, reason: &str) -> Result<Vec<u8>> {
        let mut child = Command::new(&self.helper)
            .arg("sign")
            .arg(&self.blob)
            .arg(reason)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("run the signing helper")?;
        // Checked after the exit status: a helper that failed early closes its
        // input, and its own message says more than the broken pipe does.
        let written = child
            .stdin
            .take()
            .context("open the signing helper's input")?
            .write_all(&approval.signed_bytes());
        let out = child.wait_with_output()?;
        if !out.status.success() {
            bail!("{}", String::from_utf8_lossy(&out.stderr).trim().to_owned());
        }
        written.context("send the approval to the signing helper")?;
        verify(approval, &self.public_key, &out.stdout)?;
        Ok(out.stdout)
    }

    pub fn public_key(&self) -> &[u8] {
        &self.public_key
    }
}

#[cfg(test)]
mod tests {
    use p256::ecdsa::SigningKey;
    use p256::ecdsa::signature::Signer as _;

    use super::*;

    fn approval() -> Approval {
        Approval {
            recipient_session: "session-1".into(),
            question_id: 12,
            body: "네, 배포하세요".into(),
            signed_at_ms: 1_000,
        }
    }

    fn signed(approval: &Approval) -> (Vec<u8>, Vec<u8>) {
        let signer = SigningKey::from_slice(&[7; 32]).unwrap();
        let signature: Signature = signer.sign(&approval.signed_bytes());
        let public = signer.verifying_key().to_encoded_point(false);
        (
            public.as_bytes().to_vec(),
            signature.to_der().as_bytes().to_vec(),
        )
    }

    #[test]
    fn accepts_the_approval_that_was_signed() {
        let (public, signature) = signed(&approval());
        verify(&approval(), &public, &signature).unwrap();
    }

    #[test]
    fn rejects_an_approval_with_any_field_changed() {
        let (public, signature) = signed(&approval());
        let changed = [
            Approval {
                recipient_session: "session-2".into(),
                ..approval()
            },
            Approval {
                question_id: 13,
                ..approval()
            },
            Approval {
                body: "네, 삭제하세요".into(),
                ..approval()
            },
            Approval {
                signed_at_ms: 2_000,
                ..approval()
            },
        ];
        for other in changed {
            assert!(verify(&other, &public, &signature).is_err(), "{other:?}");
        }
    }

    #[test]
    fn rejects_text_moved_between_fields() {
        let (public, signature) = signed(&approval());
        let moved = Approval {
            recipient_session: "session-1네".into(),
            body: ", 배포하세요".into(),
            ..approval()
        };
        assert!(verify(&moved, &public, &signature).is_err());
    }

    #[test]
    fn rejects_another_signer() {
        let (_, signature) = signed(&approval());
        let other = SigningKey::from_slice(&[9; 32]).unwrap();
        let public = other.verifying_key().to_encoded_point(false);
        assert!(verify(&approval(), public.as_bytes(), &signature).is_err());
    }
}
