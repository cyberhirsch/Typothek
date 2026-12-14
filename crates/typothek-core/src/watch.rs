//! Watches the source folders and reports when font files change.
//!
//! The watcher only says "something changed"; the incremental scan then
//! works out what, which keeps one code path for every kind of change.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;

use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use crate::scan::is_font_path;
use crate::Result;

pub struct SourceWatcher {
    // Dropping the watcher stops it.
    _watcher: RecommendedWatcher,
    rx: Receiver<PathBuf>,
    /// Folders that could not be watched (for example a missing drive).
    pub unwatched: Vec<PathBuf>,
}

impl SourceWatcher {
    pub fn new(folders: &[PathBuf]) -> Result<SourceWatcher> {
        let (tx, rx) = mpsc::channel();
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(event) = res else { return };
            if event.kind.is_access() {
                return;
            }
            for path in event.paths {
                // A folder event has no font extension but can move many
                // fonts at once, so it counts too.
                if is_font_path(&path) || path.extension().is_none() {
                    let _ = tx.send(path);
                }
            }
        })?;
        let mut unwatched = Vec::new();
        for folder in folders {
            if !folder.is_dir() || watcher.watch(folder, RecursiveMode::Recursive).is_err() {
                unwatched.push(folder.clone());
            }
        }
        Ok(SourceWatcher { _watcher: watcher, rx, unwatched })
    }

    /// Waits for a change, then until nothing more arrived for `quiet`, and
    /// returns the changed paths. `None` after `timeout` without a change.
    /// A copy of many files arrives as one batch.
    pub fn next_batch(&self, timeout: Duration, quiet: Duration) -> Option<Vec<PathBuf>> {
        let first = self.rx.recv_timeout(timeout).ok()?;
        let mut paths = vec![first];
        loop {
            match self.rx.recv_timeout(quiet) {
                Ok(p) => paths.push(p),
                Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        paths.sort();
        paths.dedup();
        Some(paths)
    }
}

/// True if `path` lies inside `folder`.
pub fn is_inside(path: &Path, folder: &Path) -> bool {
    path.starts_with(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_a_new_font_file() {
        let dir = tempfile::tempdir().unwrap();
        let w = SourceWatcher::new(&[dir.path().to_path_buf(), PathBuf::from(r"Q:\missing")])
            .unwrap();
        assert_eq!(w.unwatched.len(), 1);
        std::fs::write(dir.path().join("new.ttf"), b"x").unwrap();
        let batch = w
            .next_batch(Duration::from_secs(5), Duration::from_millis(200))
            .expect("change reported");
        assert!(batch.iter().any(|p| p.ends_with("new.ttf")));
    }
}
