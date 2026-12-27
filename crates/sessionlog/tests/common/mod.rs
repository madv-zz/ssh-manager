// Each test file uses its own part of these.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

use sessionlog::{LogKey, Reader, State};

/// An empty directory that goes away again.
pub struct Dir(pub PathBuf);

impl Dir {
    pub fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("sessionlog-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("directory");
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn key() -> LogKey {
    LogKey::generate().expect("key")
}

/// All output and how the log ends.
pub fn read(path: &Path, key: &LogKey) -> (Vec<u8>, State) {
    let mut reader = Reader::open(path, key).expect("open");
    let mut out = Vec::new();
    while let Some((_, piece)) = reader.next_output().expect("read") {
        out.extend_from_slice(&piece);
    }
    (out, reader.state().expect("state"))
}
