// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! The diagnostic dump of the open aquarium window: one file, written at most once per app run.

use std::fs;
use std::io;
use std::path::PathBuf;

pub const FILE_NAME: &str = "aquarium_open.txt";

pub struct DumpFile {
    /// The folder the file goes to. None writes nothing.
    dir: Option<PathBuf>,
    written: bool,
}

impl DumpFile {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self { dir, written: false }
    }

    /// True until the file has been written. A run reads the window for a dump only then.
    pub fn wanted(&self) -> bool {
        self.dir.is_some() && !self.written
    }

    /// Writes `text` and returns the file's path. None when the file was written before or there is no folder.
    pub fn write(&mut self, text: &str) -> Option<io::Result<PathBuf>> {
        if !self.wanted() {
            return None;
        }
        let dir = self.dir.as_ref()?;
        self.written = true;
        let path = dir.join(FILE_NAME);
        Some(fs::create_dir_all(dir).and_then(|()| fs::write(&path, text)).map(|()| path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dump_is_written_once() {
        let dir = std::env::temp_dir().join(format!("fisch-macro-aquarium-dump-{}", std::process::id()));
        let mut file = DumpFile::new(Some(dir.clone()));
        assert!(file.wanted());
        let path = file.write("first").expect("a write").expect("a file");
        assert_eq!(path, dir.join(FILE_NAME));
        assert!(!file.wanted());
        assert!(file.write("second").is_none());
        assert_eq!(fs::read_to_string(&path).unwrap(), "first");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_folder_writes_nothing() {
        let mut file = DumpFile::new(None);
        assert!(!file.wanted());
        assert!(file.write("text").is_none());
    }
}
