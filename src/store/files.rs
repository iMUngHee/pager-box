//! Files that hold what the person wrote.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::time::SystemTime;

/// Only the person's own account may read these files.
pub const PRIVATE: u32 = 0o600;

/// Why a file with content the app does not understand cannot be used.
pub const MALFORMED: &str = "형식이 맞지 않음";

/// Puts `bytes` in the file at `path`. A crash leaves the old content or the
/// new one.
pub fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let draft = path.with_extension("tmp");
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(PRIVATE)
        .open(&draft)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&draft, path)
}

/// Where [`move_aside`] puts the file at `path`.
pub fn aside(path: &Path) -> std::path::PathBuf {
    let extension = path.extension().and_then(OsStr::to_str).unwrap_or_default();
    path.with_extension(format!("damaged.{extension}"))
}

/// Keeps a file that cannot be read out of the way, and says under which name.
pub fn move_aside(path: &Path) -> String {
    let aside = aside(path);
    match fs::rename(path, &aside) {
        Ok(()) => {
            // How long it is kept counts from now. Without the new time it is
            // only deleted sooner.
            let _ = File::open(&aside).and_then(|file| file.set_modified(SystemTime::now()));
            let name = aside.file_name().unwrap_or_default().display();
            format!("원본은 {name} 파일로 남겨 두었습니다")
        }
        Err(error) => format!("원본을 따로 남기지 못했습니다: {error}"),
    }
}
