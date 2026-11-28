//! What Claude wrote in each session, kept on disk so the search can look inside replies.
//!
//! Transcripts only grow, so each session keeps the byte offset read so far and a refresh reads
//! the added lines. The first build reads every transcript, in parallel.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::thread::{self, JoinHandle};
use std::{fs, io};

use memchr::memmem;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::core::growing::{FileId, Position};
use crate::core::paths::write_atomic;

/// The index's file name in the state folder.
pub const REPLIES: &str = "replies.json";

/// Bumped when the stored shape changes; a file of another version is dropped and rebuilt.
const VERSION: u32 = 1;

/// One session's replies and where the transcript reading stopped.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Entry {
    at: Option<Position>,
    text: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Stored {
    version: u32,
    sessions: HashMap<String, Entry>,
}

/// The raw text of Claude's replies, per session id.
#[derive(Debug, Default)]
pub struct Replies {
    sessions: HashMap<String, Entry>,
    /// Texts handed to the search, so a lookup does not copy; dropped when a session changes.
    shared: RefCell<HashMap<String, Rc<str>>>,
}

impl Replies {
    /// Loads the index kept in `dir`; a missing, corrupt or other version's file gives an
    /// empty one.
    pub fn load(dir: &Path) -> Replies {
        let stored = fs::read(dir.join(REPLIES))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Stored>(&bytes).ok())
            .filter(|stored| stored.version == VERSION);
        Replies {
            sessions: stored.map(|s| s.sessions).unwrap_or_default(),
            shared: RefCell::default(),
        }
    }

    /// Reads the bytes added to each session's transcript, `(id, path)` pairs, and forgets the
    /// sessions not listed. A transcript that shrank or was replaced is read again from the
    /// start; a line still being written waits for the next refresh.
    ///
    /// Returns whether the index changed.
    pub fn refresh(&mut self, sessions: &[(String, PathBuf)]) -> bool {
        let mut changed = false;
        let mut work: Vec<(&String, &Path, Entry, bool)> = sessions
            .iter()
            .map(|(id, path)| {
                let entry = self.sessions.remove(id).unwrap_or_default();
                (id, path.as_path(), entry, false)
            })
            .collect();
        // What is left was not listed
        changed |= !self.sessions.is_empty();
        self.sessions.clear();
        let threads = thread::available_parallelism().map_or(1, usize::from);
        let size = work.len().div_ceil(threads).max(1);
        thread::scope(|scope| {
            for chunk in work.chunks_mut(size) {
                scope.spawn(|| {
                    for (_, path, entry, grew) in chunk.iter_mut() {
                        *grew = catch_up(path, entry);
                    }
                });
            }
        });
        let shared = self.shared.get_mut();
        shared.retain(|id, _| sessions.iter().any(|(listed, _)| listed == id));
        for (id, _, entry, grew) in work {
            if grew {
                shared.remove(id);
                changed = true;
            }
            self.sessions.insert(id.clone(), entry);
        }
        changed
    }

    /// Writes the index to `dir`, atomically.
    ///
    /// # Errors
    ///
    /// Fails if the folder cannot be written.
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        let sessions = self.sessions.iter();
        let body = serde_json::json!({
            "version": VERSION,
            "sessions": sessions.collect::<HashMap<_, _>>(),
        });
        let bytes = serde_json::to_vec(&body).map_err(io::Error::other)?;
        write_atomic(&dir.join(REPLIES), &bytes, Some(0o600))
    }

    /// Returns the raw text of the session's replies, `None` when it has none indexed.
    pub fn text(&self, id: &str) -> Option<Rc<str>> {
        let entry = self.sessions.get(id)?;
        let mut shared = self.shared.borrow_mut();
        let text = shared
            .entry(id.to_string())
            .or_insert_with(|| Rc::from(entry.text.as_str()));
        Some(Rc::clone(text))
    }

    /// The raw text of every session's replies, by session id, moved out of the index.
    pub fn into_texts(self) -> impl Iterator<Item = (String, String)> {
        self.sessions
            .into_iter()
            .map(|(id, entry)| (id, entry.text))
    }
}

/// Loads the index, refreshes it and saves it when it changed, off the calling thread.
pub fn spawn_refresh(dir: PathBuf, sessions: Vec<(String, PathBuf)>) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut replies = Replies::load(&dir);
        if replies.refresh(&sessions) {
            // A failed save only means the next run reads again
            let _ = replies.save(&dir);
        }
    })
}

/// Reads what was added to the transcript at `path` into `entry`. Returns whether it changed.
fn catch_up(path: &Path, entry: &mut Entry) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let Ok(meta) = file.metadata() else {
        return false;
    };
    let id = FileId::of(path, &meta);
    let mut changed = false;
    let mut at = match entry.at.take() {
        Some(at) if at.continues(&mut file, &meta, &id) => at,
        old => {
            changed = old.is_some_and(|at| at.offset != 0);
            entry.text.clear();
            Position::start(id)
        }
    };
    if file.seek(SeekFrom::Start(at.offset)).is_err() {
        entry.at = Some(at);
        return changed;
    }
    // Line by line, so a long transcript is never held whole
    let mut lines = BufReader::new(file);
    let mut line = Vec::new();
    loop {
        line.clear();
        match lines.read_until(b'\n', &mut line) {
            Ok(_) if line.last() == Some(&b'\n') => {}
            _ => break,
        }
        push_reply(&line, &mut entry.text);
        at.advance(&line);
        // Even a line with no reply moves the offset, which is worth saving
        changed = true;
    }
    entry.at = Some(at);
    changed
}

/// Appends the text parts of an assistant line to `out`. Returns whether any was added.
fn push_reply(line: &[u8], out: &mut String) -> bool {
    // Most lines are not replies; skip them before parsing
    if memmem::find(line, b"\"assistant\"").is_none() || memmem::find(line, b"\"text\"").is_none() {
        return false;
    }
    let Ok(entry) = serde_json::from_slice::<Value>(line) else {
        return false;
    };
    if entry.get("type").and_then(Value::as_str) != Some("assistant")
        || entry.get("isMeta").and_then(Value::as_bool) == Some(true)
    {
        return false;
    }
    let content = &entry["message"]["content"];
    let mut added = false;
    let mut add = |text: &str| {
        if !text.is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(text);
            added = true;
        }
    };
    match content {
        Value::String(text) => add(text),
        Value::Array(parts) => {
            for part in parts {
                if part.get("type").and_then(Value::as_str) == Some("text") {
                    add(part.get("text").and_then(Value::as_str).unwrap_or(""));
                }
            }
        }
        _ => {}
    }
    added
}

#[cfg(test)]
mod tests {
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::time::Instant;

    use serde_json::json;
    use tempfile::TempDir;

    use super::*;

    fn assistant(text: &str) -> String {
        let msg = json!({"type": "assistant", "message": {"content": [
            {"type": "text", "text": text}]}});
        format!("{msg}\n")
    }

    fn one(dir: &TempDir) -> Vec<(String, PathBuf)> {
        vec![("a".to_string(), dir.path().join("a.jsonl"))]
    }

    fn append(path: &Path, data: &str) {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        file.write_all(data.as_bytes()).unwrap();
    }

    #[test]
    fn only_assistant_text_is_kept() {
        let tmp = TempDir::new().unwrap();
        let lines = [
            json!({"type": "user", "message": {"content": "user text"}}),
            json!({"type": "assistant", "message": {"content": [
                {"type": "text", "text": "kept one"},
                {"type": "tool_use", "name": "text", "input": {"text": "tool"}},
                {"type": "thinking", "thinking": "secret", "text": "hmm"},
                {"type": "text", "text": "kept two"}]}}),
            json!({"type": "assistant", "isMeta": true, "message": {"content": [
                {"type": "text", "text": "meta"}]}}),
        ];
        let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
        fs::write(tmp.path().join("a.jsonl"), body).unwrap();
        let mut replies = Replies::default();
        assert!(replies.refresh(&one(&tmp)));
        assert_eq!(&*replies.text("a").unwrap(), "kept one\nkept two");
        assert!(replies.text("b").is_none());
    }

    #[test]
    fn a_refresh_reads_only_new_bytes() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("a.jsonl");
        fs::write(&path, assistant("first")).unwrap();
        let mut replies = Replies::default();
        assert!(replies.refresh(&one(&tmp)));
        assert!(!replies.refresh(&one(&tmp)));
        append(&path, &assistant("second"));
        // A half-written line waits
        append(&path, "{\"type\":\"assistant\",\"mess");
        assert!(replies.refresh(&one(&tmp)));
        assert_eq!(&*replies.text("a").unwrap(), "first\nsecond");
        assert!(!replies.refresh(&one(&tmp)));
        append(
            &path,
            "age\":{\"content\":[{\"type\":\"text\",\"text\":\"third\"}]}}\n",
        );
        assert!(replies.refresh(&one(&tmp)));
        assert_eq!(&*replies.text("a").unwrap(), "first\nsecond\nthird");
    }

    #[test]
    fn a_shorter_or_replaced_transcript_is_read_again() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("a.jsonl");
        fs::write(
            &path,
            assistant("a long first reply") + &assistant("another"),
        )
        .unwrap();
        let mut replies = Replies::default();
        replies.refresh(&one(&tmp));
        fs::write(&path, assistant("new")).unwrap();
        assert!(replies.refresh(&one(&tmp)));
        assert_eq!(&*replies.text("a").unwrap(), "new");
        // Replaced by a file of another inode, even when longer
        fs::remove_file(&path).unwrap();
        fs::write(&path, assistant("replaced one") + &assistant("and more")).unwrap();
        assert!(replies.refresh(&one(&tmp)));
        assert_eq!(&*replies.text("a").unwrap(), "replaced one\nand more");
    }

    #[test]
    fn a_missing_or_corrupt_index_starts_empty() {
        let tmp = TempDir::new().unwrap();
        assert!(Replies::load(tmp.path()).text("a").is_none());
        fs::write(tmp.path().join(REPLIES), "{not json").unwrap();
        let mut replies = Replies::load(tmp.path());
        assert!(replies.text("a").is_none());
        let state = TempDir::new().unwrap();
        fs::write(state.path().join("a.jsonl"), assistant("hello")).unwrap();
        assert!(replies.refresh(&one(&state)));
        replies.save(tmp.path()).unwrap();
        assert_eq!(&*Replies::load(tmp.path()).text("a").unwrap(), "hello");
        // Another version's file is dropped
        fs::write(tmp.path().join(REPLIES), r#"{"version":0,"sessions":{}}"#).unwrap();
        assert!(Replies::load(tmp.path()).text("a").is_none());
    }

    #[test]
    fn a_saved_index_continues_where_it_stopped() {
        let tmp = TempDir::new().unwrap();
        let state = TempDir::new().unwrap();
        let path = tmp.path().join("a.jsonl");
        fs::write(&path, assistant("one")).unwrap();
        let mut replies = Replies::default();
        replies.refresh(&one(&tmp));
        replies.save(state.path()).unwrap();
        let mut loaded = Replies::load(state.path());
        assert!(!loaded.refresh(&one(&tmp)));
        append(&path, &assistant("two"));
        assert!(loaded.refresh(&one(&tmp)));
        assert_eq!(&*loaded.text("a").unwrap(), "one\ntwo");
        // A session no longer listed is forgotten
        assert!(loaded.refresh(&[]));
        assert!(loaded.text("a").is_none());
    }

    #[test]
    fn a_huge_line_is_read() {
        let tmp = TempDir::new().unwrap();
        let big = "x".repeat(5 * 1024 * 1024);
        fs::write(tmp.path().join("a.jsonl"), assistant(&big)).unwrap();
        let start = Instant::now();
        let mut replies = Replies::default();
        assert!(replies.refresh(&one(&tmp)));
        assert_eq!(replies.text("a").unwrap().len(), big.len());
        assert!(start.elapsed().as_secs_f64() < 2.0);
    }
}
