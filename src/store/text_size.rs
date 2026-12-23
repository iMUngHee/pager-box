//! The size of the text that the person chose, in pixels.

use std::fs;
use std::path::Path;

use anyhow::{Context as _, Result};

/// The size in `file`, or `None` when there is none to use.
pub fn read(file: &Path) -> Option<f32> {
    fs::read_to_string(file).ok()?.trim().parse().ok()
}

pub fn write(file: &Path, size: f32) -> Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(file, size.to_string()).context("cannot keep the size of the text")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restart_finds_the_size() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("new folder").join("text-size");
        assert_eq!(read(&file), None);
        write(&file, 19.).unwrap();
        assert_eq!(read(&file), Some(19.));
        fs::write(&file, "19\n").unwrap();
        assert_eq!(read(&file), Some(19.));
        for unusable in ["", "크게"] {
            fs::write(&file, unusable).unwrap();
            assert_eq!(read(&file), None, "{unusable}");
        }
    }
}
