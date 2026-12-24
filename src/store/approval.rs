//! The key that signs approvals. It never leaves the Secure Enclave of this Mac.
//!
//! Anything running as the same user can write mail that claims to be from the
//! person, so an approval carries a signature that is made only after Touch ID
//! or the login password. It does not show that they read the question: any
//! process of this user can start the helper, and the system prompt shows only
//! the reason that process gave.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

use anyhow::{Context as _, Result, bail, ensure};
use p256::ecdsa::signature::Verifier as _;
use p256::ecdsa::{Signature, VerifyingKey};

use crate::domain::approval::{PublicKey, Signed, Statement};

const HELPER: &str = "pager-box-sign";

/// Held while the key is made.
static MAKING: Mutex<()> = Mutex::new(());

/// Checks a DER signature against an uncompressed P-256 public key.
fn verify(statement: &Statement, key: &PublicKey, signature: &[u8]) -> Result<()> {
    let verifier = VerifyingKey::from_sec1_bytes(&key.0).context("read the public key")?;
    let signature = Signature::from_der(signature).context("read the signature")?;
    verifier
        .verify(&statement.bytes(), &signature)
        .context("the signature does not match")
}

/// The Secure Enclave key of this Mac, reached through the bundled helper.
#[derive(Clone, Debug)]
pub struct Signer {
    helper: PathBuf,
    blob: PathBuf,
}

impl Signer {
    /// The signer kept in `folder`. Nothing is made until it is needed.
    pub fn new(folder: &Path) -> Result<Self> {
        Ok(Self::with_helper(
            std::env::current_exe()?.with_file_name(HELPER),
            folder,
        ))
    }

    fn with_helper(helper: PathBuf, folder: &Path) -> Self {
        Self {
            helper,
            blob: folder.join("approval-signer"),
        }
    }

    /// The public half of the key, which is made the first time.
    pub fn public_key(&self) -> Result<PublicKey> {
        ensure!(
            self.helper.is_file(),
            "서명 프로그램 {HELPER}이 앱 안에 없습니다"
        );
        // Two callers would each make one, and the first would show a key that
        // never signs.
        let making = MAKING.lock();
        if !self.blob.exists() {
            if let Some(folder) = self.blob.parent() {
                fs::create_dir_all(folder)
                    .with_context(|| format!("{} 폴더를 만들지 못했습니다", folder.display()))?;
            }
            self.run("create").context("승인 키를 만들지 못했습니다")?;
        }
        drop(making);
        let key = self.run("public");
        Ok(PublicKey(key.context("승인 키를 읽지 못했습니다")?))
    }

    /// What the helper prints for `command`, which asks nobody.
    fn run(&self, command: &str) -> Result<Vec<u8>> {
        let ended = Command::new(&self.helper)
            .arg(command)
            .arg(&self.blob)
            .output()?;
        let said = String::from_utf8_lossy(&ended.stderr);
        ensure!(ended.status.success(), "{}", said.trim());
        Ok(ended.stdout)
    }

    /// Asks the person to authenticate for `reason`, and signs. Blocks until
    /// they answer.
    pub fn sign(&self, statement: &Statement, reason: &str) -> Result<Signed> {
        let key = self.public_key()?;
        let mut child = Command::new(&self.helper)
            .arg("sign")
            .arg(&self.blob)
            .arg(reason)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("서명 프로그램을 실행하지 못했습니다")?;
        // Checked after the exit status: a helper that failed early closes its
        // input, and its own message says more than the broken pipe does.
        let written = child
            .stdin
            .take()
            .context("서명 프로그램에 쓰지 못했습니다")?
            .write_all(&statement.bytes());
        let out = child.wait_with_output()?;
        if !out.status.success() {
            bail!("{}", String::from_utf8_lossy(&out.stderr).trim().to_owned());
        }
        written.context("서명 프로그램에 쓰지 못했습니다")?;
        verify(statement, &key, &out.stdout).context("서명이 이 Mac의 키와 맞지 않습니다")?;
        Ok(statement.signed(&out.stdout))
    }
}

#[cfg(test)]
pub mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;
    use crate::domain::approval::Decision;
    use crate::domain::approval::tests::{PUBLIC_KEY, SIGNATURE, decoded, example};

    /// Signs like the helper of the app, with a key in a file and without
    /// asking anybody. A file named `refuse` beside it is the person who
    /// cancels.
    const HELPER: &str = r#"#!/bin/sh
case $1 in
create) openssl ecparam -name prime256v1 -genkey -noout -out "$2" ;;
public) openssl ec -in "$2" -pubout -outform DER 2>/dev/null | tail -c 65 ;;
sign) [ -e "$(dirname "$0")/refuse" ] && { cat > /dev/null; echo "취소됨" >&2; exit 1; }
    echo "$3" >> "$(dirname "$0")/reasons"
    openssl dgst -sha256 -sign "$2" ;;
esac
"#;

    /// A signer whose files are in `folder`.
    pub fn fake(folder: &Path) -> Signer {
        let helper = folder.join("sign");
        fs::write(&helper, HELPER).unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();
        Signer::with_helper(helper, folder)
    }

    #[test]
    fn takes_the_signature_of_pager_and_nothing_else() {
        let (key, signature) = (PublicKey(decoded(PUBLIC_KEY)), decoded(SIGNATURE));
        verify(&example(), &key, &signature).unwrap();
        let mut others = [(); 5].map(|()| example());
        others[0].question.id += 1;
        others[1].asked.push(' ');
        others[2].decision = Decision::Decline;
        others[3].answer.push('.');
        others[4].signed_at_ms += 1;
        for other in others {
            assert!(verify(&other, &key, &signature).is_err(), "{other:?}");
        }
    }

    #[test]
    fn signs_with_the_key_it_shows() {
        let folder = tempfile::tempdir().unwrap();
        let signer = fake(folder.path());
        let other = signer.clone();
        let meanwhile = std::thread::spawn(move || other.public_key().unwrap());
        let key = signer.public_key().unwrap();
        assert_eq!(meanwhile.join().unwrap(), key, "made once");
        let signed = signer.sign(&example(), "이유").unwrap();
        verify(&example(), &key, &decoded(&signed.signature)).unwrap();
        assert_eq!(signed.signed_at_ms, example().signed_at_ms);

        fs::write(folder.path().join("refuse"), "").unwrap();
        let refused = signer.sign(&example(), "이유").unwrap_err();
        assert_eq!(refused.to_string(), "취소됨");
    }
}
