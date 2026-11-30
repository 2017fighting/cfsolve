//! Per-request debug artifacts on disk, and the ring that keeps only the last few.
//!
//! A request with `debug: true` gets one of these as its [`Options::sink`], writing into
//! `<DEBUG_ARTIFACTS_DIR>/<request_id>/`. Without it the service's sink stays `None`: 02 chose
//! that default because a sink is not only 7.6 MiB of disk per solve but also one more failure
//! mode (`Error::Sink`). This module only runs when a caller asks for it, and the artifacts
//! deliberately keep tokens and `cf_clearance` unfiltered — they are the point of a local
//! debugging capture. What does **not** change is 07a's rule: a token or a clearance value
//! never reaches a log line, and this module writes none of the artifact content to the log.
//!
//! # Keeping the last `keep` requests, safely
//!
//! Each directory is marked finished with an empty-by-convention [`DONE`] file holding the
//! completion time in milliseconds. **Only marked directories are in the retention set**, so a
//! request that is still writing is never a candidate for deletion — its files cannot be pulled
//! out from under it by a request that happens to finish first. Pruning sorts the marked
//! directories by their completion time and removes the oldest beyond `keep`, which is why the
//! order is by completion and not by creation: a slow request that started first must survive a
//! fast one that started after it.
//!
//! [`Options::sink`]: crate::Options

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};

use crate::Sink;

/// The completion marker's name. Its content is the completion time in milliseconds since the
/// Unix epoch, so the order is the order requests ended in, not the order the filesystem
/// happened to stamp their directories in.
pub(crate) const DONE: &str = ".done";

/// Writes one request's artifacts under its own directory.
#[derive(Debug)]
pub(crate) struct Artifacts {
    /// `DEBUG_ARTIFACTS_DIR`: the directory the retention ring spans. Every request's
    /// directory is one entry of it.
    root: PathBuf,
    /// `<root>/<request_id>`.
    directory: PathBuf,
    /// How many finished requests stay: `DEBUG_ARTIFACTS_KEEP`.
    keep: usize,
}

impl Artifacts {
    /// A sink for one request. Nothing is created until the solver writes its first artifact: a
    /// request that fails before then leaves no empty directory behind.
    #[must_use]
    pub(crate) fn new(root: PathBuf, request_id: &str, keep: usize) -> Self {
        Self {
            directory: root.join(directory_name(request_id)),
            root,
            keep: keep.max(1),
        }
    }

    /// Where this request's artifacts go.
    #[cfg(test)]
    pub(crate) fn directory(&self) -> &std::path::Path {
        &self.directory
    }

    /// Writes the completion marker and prunes the ring. Called once, from [`Drop`], when the
    /// last handle to the sink goes — that is, when the request that owned it is over.
    fn finish(&self) -> Result<()> {
        // A request that wrote nothing has no directory, and nothing to keep or prune.
        if !self.directory.is_dir() {
            return Ok(());
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_millis());
        let marker = self.directory.join(DONE);
        std::fs::write(&marker, now.to_string())
            .with_context(|| format!("marking {} finished", self.directory.display()))?;
        self.prune()
    }

    /// Removes the finished directories beyond `keep`, oldest completion first.
    fn prune(&self) -> Result<()> {
        let entries = match std::fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(error).context(format!("reading {}", self.root.display()));
            }
        };
        let mut finished: Vec<(u128, PathBuf)> = Vec::new();
        for entry in entries {
            let path = entry
                .with_context(|| format!("listing {}", self.root.display()))?
                .path();
            if !path.is_dir() {
                continue;
            }
            // No marker means a request is still writing there; it is not in the set.
            let Ok(marker) = std::fs::read_to_string(path.join(DONE)) else {
                continue;
            };
            let at = marker.trim().parse::<u128>().unwrap_or(0);
            finished.push((at, path));
        }
        // Oldest first. Two requests that finished in the same millisecond are ordered by their
        // directory name, so the choice is at least deterministic.
        finished.sort();
        let excess = finished.len().saturating_sub(self.keep);
        for (_, path) in finished.into_iter().take(excess) {
            std::fs::remove_dir_all(&path)
                .with_context(|| format!("removing {}", path.display()))?;
        }
        Ok(())
    }
}

impl Sink for Artifacts {
    fn artifact(&self, name: &str, contents: &[u8]) -> Result<()> {
        std::fs::create_dir_all(&self.directory)
            .with_context(|| format!("creating {}", self.directory.display()))?;
        let path = self.directory.join(file_name(name));
        std::fs::write(&path, contents).with_context(|| format!("writing {}", path.display()))
    }

    fn progress(&self, _: &str) {
        // Deliberately dropped. Progress text is the library's own narrative and can quote page
        // content; 07a keeps tokens and clearance values out of the log, and the artifacts on
        // disk are where that material belongs.
    }
}

impl Drop for Artifacts {
    fn drop(&mut self) {
        if let Err(error) = self.finish() {
            // A failed marker or prune costs retention, not the solve: say so and carry on.
            tracing::warn!(
                directory = %self.directory.display(),
                error = %format!("{error:#}"),
                "could not finish the debug artifacts"
            );
        }
    }
}

/// The directory name for a request id.
///
/// A caller's request id is printable ASCII up to 128 characters, which includes `/` and `.`;
/// joined raw it could name a directory outside `DEBUG_ARTIFACTS_DIR`. Everything outside
/// `[A-Za-z0-9._-]` becomes `_`, and `.`/`..` are made harmless.
fn directory_name(request_id: &str) -> String {
    let mut name: String = request_id
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
                character
            } else {
                '_'
            }
        })
        .collect();
    if name.is_empty() {
        name.push_str("request");
    } else if name == "." || name == ".." {
        name.push('_');
    }
    name
}

/// An artifact's file name. The solver's names are plain (`page.html`, `payload.json`); a name
/// that carries a separator is flattened so it still lands inside the request's directory.
fn file_name(name: &str) -> String {
    name.replace(['/', '\\'], "_")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A fresh root per test, removed at the end.
    fn root() -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        std::env::temp_dir().join(format!(
            "cfsolve-artifacts-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
    }

    fn exists(root: &Path, request_id: &str) -> bool {
        root.join(directory_name(request_id)).is_dir()
    }

    /// The sink writes into its own directory, and only marks it finished when it is dropped —
    /// the marker is the retention set's membership test.
    #[test]
    fn artifacts_land_in_the_request_directory() {
        let root = root();
        let sink = Artifacts::new(root.clone(), "abc-123", 20);
        // Nothing exists before the first write.
        assert!(!sink.directory().exists());
        sink.artifact("page.html", b"<html></html>").unwrap();
        sink.artifact("payload.json", b"{}").unwrap();
        let directory = sink.directory().to_path_buf();
        assert!(!directory.join(DONE).exists(), "still writing");
        assert_eq!(
            std::fs::read(directory.join("page.html")).unwrap(),
            b"<html></html>"
        );
        assert!(directory.join("payload.json").is_file());
        drop(sink);
        assert!(directory.join(DONE).is_file(), "marked finished");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A request that never wrote leaves no directory, so the ring has nothing to count.
    #[test]
    fn a_request_that_wrote_nothing_leaves_nothing() {
        let root = root();
        std::fs::create_dir_all(&root).unwrap();
        drop(Artifacts::new(root.clone(), "empty", 1));
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The ring keeps the newest `keep` finished requests and removes the rest.
    #[test]
    fn the_ring_keeps_the_newest() {
        let root = root();
        for request in ["first", "second", "third"] {
            let sink = Artifacts::new(root.clone(), request, 2);
            sink.artifact("page.html", b"x").unwrap();
            drop(sink);
            // The marker carries milliseconds; a distinct finish time per request keeps the
            // order unambiguous.
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(!exists(&root, "first"), "the oldest is gone");
        assert!(exists(&root, "second"));
        assert!(exists(&root, "third"));
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Order is by completion, not by creation: a slow request that started first survives a
    /// fast one that started after it.
    #[test]
    fn the_ring_orders_by_completion() {
        let root = root();
        let slow = Artifacts::new(root.clone(), "slow", 1);
        slow.artifact("page.html", b"x").unwrap();
        let fast = Artifacts::new(root.clone(), "fast", 1);
        fast.artifact("page.html", b"x").unwrap();
        // The one that started later finishes first.
        std::thread::sleep(std::time::Duration::from_millis(2));
        drop(fast);
        assert!(exists(&root, "fast"));
        std::thread::sleep(std::time::Duration::from_millis(2));
        drop(slow);
        assert!(exists(&root, "slow"), "the later completion is kept");
        assert!(!exists(&root, "fast"), "the earlier one makes room");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Two requests writing at once cannot delete each other: the one still open carries no
    /// marker, so it is not in the retention set at all.
    #[test]
    fn a_request_still_writing_is_never_pruned() {
        let root = root();
        let writing = Artifacts::new(root.clone(), "writing", 1);
        writing.artifact("page.html", b"first half").unwrap();
        // A second request finishes while the first is still open, with `keep = 1`.
        let finished = Artifacts::new(root.clone(), "finished", 1);
        finished.artifact("page.html", b"whole").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        drop(finished);
        assert!(exists(&root, "writing"), "the open request was not pruned");
        assert!(exists(&root, "finished"));
        // The open one finishes, and now the ring applies to it too.
        writing.artifact("payload.json", b"second half").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        drop(writing);
        assert!(exists(&root, "writing"));
        assert!(
            root.join(directory_name("writing"))
                .join("payload.json")
                .is_file(),
            "its own files are intact"
        );
        assert!(!exists(&root, "finished"), "the older completion made room");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A caller's request id cannot name a directory outside the root, and `.` or `..` cannot
    /// climb out of it.
    #[test]
    fn request_ids_cannot_escape_the_root() {
        let root = root();
        std::fs::create_dir_all(&root).unwrap();
        for id in ["../../etc/passwd", "..", ".", "a/b", "with space"] {
            let sink = Artifacts::new(root.clone(), id, 20);
            sink.artifact("page.html", b"x").unwrap();
            let directory = sink.directory().to_path_buf();
            assert!(
                directory.parent() == Some(root.as_path()),
                "{id} stays one level under the root"
            );
            drop(sink);
        }
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 5);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// An artifact name with a separator is flattened into the request's own directory.
    #[test]
    fn artifact_names_stay_in_the_request_directory() {
        assert_eq!(file_name("page.html"), "page.html");
        assert_eq!(file_name("../../escape"), ".._.._escape");
        let root = root();
        let sink = Artifacts::new(root.clone(), "names", 1);
        sink.artifact("a/b", b"x").unwrap();
        let directory = sink.directory().to_path_buf();
        assert!(directory.join("a_b").is_file());
        drop(sink);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
