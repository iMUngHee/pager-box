//! One app for each inbox. Two would write the same files, and macOS starts a
//! second one when a notification is pressed and it finds another copy.

use std::ffi::OsString;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, ensure};

use super::files::PRIVATE;

/// Held while the app runs. The system lets go of it however the app ends.
pub struct Instance {
    _lock: File,
}

pub enum Claim {
    First(Instance),
    /// This program runs already.
    Taken(PathBuf),
}

/// Claims the inbox whose lock is `file` for `program`.
pub fn claim(file: &Path, program: &Path) -> Result<Claim> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).with_context(|| format!("create {}", folder.display()))?;
    }
    let mut lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(PRIVATE)
        .open(file)
        .with_context(|| format!("open {}", file.display()))?;
    match lock.try_lock() {
        Ok(()) => {
            lock.set_len(0)?;
            lock.seek(SeekFrom::Start(0))?;
            lock.write_all(program.as_os_str().as_bytes())?;
            Ok(Claim::First(Instance { _lock: lock }))
        }
        Err(TryLockError::WouldBlock) => {
            let mut running = Vec::new();
            lock.read_to_end(&mut running)
                .with_context(|| format!("read {}", file.display()))?;
            Ok(Claim::Taken(OsString::from_vec(running).into()))
        }
        Err(TryLockError::Error(error)) => Err(error).context("lock the inbox"),
    }
}

/// Brings the window of the app that runs as `program` forward.
pub fn show(program: &Path) -> Result<()> {
    let bundle = bundle_of(program).context("the running app is not a bundle")?;
    let opened = Command::new("/usr/bin/open")
        .arg(bundle)
        .status()
        .context("run open")?;
    ensure!(opened.success(), "cannot open {}", bundle.display());
    Ok(())
}

fn bundle_of(program: &Path) -> Option<&Path> {
    program
        .ancestors()
        .find(|folder| folder.extension().is_some_and(|kind| kind == "app"))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[test]
    fn a_second_app_learns_which_one_runs() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("new folder").join("lock");
        let (long, short) = (Path::new("/a/long/path/to/first"), Path::new("/second"));
        let Claim::First(first) = claim(&file, long).unwrap() else {
            panic!("nothing runs yet");
        };
        let Claim::Taken(running) = claim(&file, short).unwrap() else {
            panic!("the first one runs");
        };
        assert_eq!(running, long);
        drop(first);
        let Claim::First(_second) = claim(&file, short).unwrap() else {
            panic!("the first one ended");
        };
        let Claim::Taken(running) = claim(&file, long).unwrap() else {
            panic!("the second one runs");
        };
        assert_eq!(running, short);
    }

    #[test]
    fn a_path_can_hold_any_bytes_and_only_its_owner_reads_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lock");
        let program = PathBuf::from(OsString::from_vec(b"/a/\xff.app/x".to_vec()));
        let _first = claim(&file, &program).unwrap();
        let Claim::Taken(running) = claim(&file, Path::new("/b")).unwrap() else {
            panic!("the first one runs");
        };
        assert_eq!(running, program);
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, PRIVATE);
    }

    #[test]
    fn finds_the_bundle_of_a_program() {
        let inside = Path::new("/x/pager-box.app/Contents/MacOS/pager-box");
        assert_eq!(bundle_of(inside), Some(Path::new("/x/pager-box.app")));
        assert_eq!(bundle_of(Path::new("/x/target/debug/pager-box")), None);
    }
}
