//! The folders Claude ran in, read from its history, for the Alt+n panel and the landing page.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::thread::JoinHandle;

use crate::claude::history::HistorySession;
use crate::claude::replies::{spawn_refresh, Replies, REPLIES};
use crate::claude::transcript::{transcript_path_in, Titles};
use crate::core::paths;
use crate::ui::fold::{fold, Joiners};
use crate::ui::picker::{Folder, Session};
use crate::ui::search::Searchable;

/// The sessions worth listing, with their title and folder, kept for one history generation.
///
/// Finding titles stats every transcript; the landing page asks every second, so the scan is
/// kept until the history reader's generation changes. The titles found go to disk, for the
/// next process to start from, when `titles` is stored.
pub struct Scan {
    titles: Titles,
    config: Option<PathBuf>,
    generation: Option<u64>,
    searchable: Vec<Searchable>,
    /// Every session of the history with its transcript's path, listed or not.
    transcripts: Vec<(String, PathBuf)>,
}

impl Scan {
    /// Scans with `titles`, finding transcripts in Claude Code's config folder.
    pub fn new(titles: Titles) -> Self {
        Self {
            titles,
            config: None,
            generation: None,
            searchable: Vec::new(),
            transcripts: Vec::new(),
        }
    }

    /// Like [`Scan::new`], finding transcripts under the config folder `config`.
    pub fn in_dir(titles: Titles, config: PathBuf) -> Self {
        Self {
            config: Some(config),
            ..Self::new(titles)
        }
    }

    /// Returns the folders that still exist, last used first, with their latest sessions.
    ///
    /// # Arguments
    /// * `history`: the sessions of the history reader, newest first.
    /// * `generation`: the history reader's generation; the same one is not scanned again.
    /// * `costs`: each session's spend over the last 7 days, by id.
    /// * `opened`: the ids of the sessions open now; they count, but are not offered to resume.
    pub fn load(
        &mut self,
        history: &[HistorySession],
        generation: u64,
        costs: &HashMap<String, f64>,
        opened: &HashSet<String>,
    ) -> Vec<Folder> {
        if self.generation != Some(generation) {
            self.searchable = self.scan(history);
            self.generation = Some(generation);
        }
        // By path, in the order first seen, so folders used at the same time keep that order
        let mut index: HashMap<&str, usize> = HashMap::new();
        let mut folders: Vec<Folder> = Vec::new();
        for s in self.searchable.iter().filter(|s| !s.gone) {
            let at = *index.entry(&s.path).or_insert_with(|| {
                folders.push(Folder {
                    path: s.path.clone(),
                    name: s.name.clone(),
                    last: s.last,
                    count: 0,
                    spend: 0.0,
                    sessions: Vec::new(),
                });
                folders.len() - 1
            });
            let folder = &mut folders[at];
            let cost = costs.get(&s.id).copied();
            folder.last = folder.last.max(s.last);
            folder.count += 1;
            folder.spend += cost.unwrap_or(0.0);
            if !opened.contains(&s.id) {
                folder.sessions.push(Session {
                    id: s.id.clone(),
                    title: s.title.clone(),
                    last: s.last,
                    cost,
                });
            }
        }
        for folder in &mut folders {
            folder.sessions.sort_by(|a, b| b.last.total_cmp(&a.last));
        }
        folders.sort_by(|a, b| b.last.total_cmp(&a.last));
        folders
    }

    /// The sessions of the last [`Scan::load`], open ones left out, in the scan's order, with
    /// Claude's replies as `replies` holds them.
    pub fn searchable(&self, opened: &HashSet<String>, replies: &ReplyIndex) -> Vec<Searchable> {
        let open = |s: &&Searchable| !opened.contains(&s.id);
        let with_replies = |s: &Searchable| match replies.texts.get(&s.id) {
            Some((raw, folded, joiners)) => {
                let (raw, folded) = (Rc::clone(raw), Rc::clone(folded));
                s.clone().with_replies(raw, folded, joiners.clone())
            }
            None => s.clone(),
        };
        self.searchable
            .iter()
            .filter(open)
            .map(with_replies)
            .collect()
    }

    /// Every session of the last [`Scan::load`] with its transcript's path: those not listed
    /// too, as the replies' index forgets the sessions it is not given.
    pub fn transcripts(&self) -> &[(String, PathBuf)] {
        &self.transcripts
    }

    /// The sessions with a title, its own or its first prompt, and what can be searched in them.
    fn scan(&mut self, history: &[HistorySession]) -> Vec<Searchable> {
        let config = self.config.clone().unwrap_or_else(paths::config_dir);
        let mut searchable = Vec::new();
        self.transcripts.clear();
        for s in history {
            let transcript = transcript_path_in(&config, &s.id, &s.cwd);
            let mut title = self.titles.get(&s.id, &transcript);
            self.transcripts.push((s.id.clone(), transcript));
            let own_title = !title.is_empty();
            if !own_title {
                title.clone_from(&s.first_prompt);
            }
            // Only commands were typed: nothing to come back to
            if title.is_empty() {
                continue;
            }
            let path = s.cwd.trim_end_matches('/');
            let path = if path.is_empty() { "/" } else { path }.to_owned();
            let gone = !Path::new(&s.cwd).is_dir();
            searchable.push(Searchable::new(
                s.id.clone(),
                title,
                path,
                s.last,
                gone,
                own_title,
                &s.prompts,
                None,
            ));
        }
        self.titles.save();
        searchable
    }
}

/// Claude's replies as the search looks in them, read from the index in the state folder, and
/// the background refresh that keeps that index up to date.
///
/// The index holds megabytes: it is read again only when its file changed, and only the
/// sessions whose replies changed are folded again.
#[derive(Debug, Default)]
pub struct ReplyIndex {
    /// The state folder; `None` reads and builds nothing.
    dir: Option<PathBuf>,
    /// The index file's identity, size and time when last read; `None` until one is read.
    stamp: Option<(u64, u64, u64, i64, i64)>,
    /// Whether the file may have changed since it was last read.
    stale: bool,
    /// By session id, the raw replies, their folded copy and its joiners.
    texts: HashMap<String, (Rc<str>, Rc<str>, Joiners)>,
    /// The refresh running in the background, if any.
    build: Option<JoinHandle<()>>,
}

impl ReplyIndex {
    /// An index kept in the state folder `dir`, not read yet.
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir: Some(dir),
            stale: true,
            ..Self::default()
        }
    }

    /// The state folder holding the index, to watch.
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Whether no index was read yet: the first build is running, or has not started.
    pub fn indexing(&self) -> bool {
        self.stamp.is_none()
    }

    /// Takes a change at `path` on disk; returns whether it may be the index's.
    ///
    /// The folder itself stands for all it holds: its events overflowed, or it was deleted.
    pub fn changed(&mut self, path: &Path) -> bool {
        let Some(dir) = &self.dir else {
            return false;
        };
        let ours = path == dir || (path.parent() == Some(dir) && path.ends_with(REPLIES));
        self.stale |= ours;
        ours
    }

    /// Marks the index as possibly changed, as when its folder was not watched for a while.
    pub fn missed(&mut self) {
        self.stale = true;
    }

    /// Reads the index again if its file changed since it was last read. Returns whether any
    /// session's replies changed.
    pub fn read(&mut self) -> bool {
        if !std::mem::take(&mut self.stale) {
            return false;
        }
        let Some(dir) = &self.dir else {
            return false;
        };
        let Ok(meta) = fs::metadata(dir.join(REPLIES)) else {
            // Not built yet: the build writes it, and its folder's watch tells
            return false;
        };
        let stamp = (
            meta.dev(),
            meta.ino(),
            meta.len(),
            meta.mtime(),
            meta.mtime_nsec(),
        );
        if self.stamp == Some(stamp) {
            return false;
        }
        self.stamp = Some(stamp);
        let mut changed = false;
        let mut texts = HashMap::new();
        for (id, text) in Replies::load(dir).into_texts() {
            if text.is_empty() {
                continue;
            }
            let kept = self.texts.remove(&id).filter(|(raw, _, _)| **raw == *text);
            let entry = kept.unwrap_or_else(|| {
                changed = true;
                let folded = fold(&text);
                let joiners = Joiners::new(&folded);
                (Rc::from(text), Rc::from(folded), joiners)
            });
            texts.insert(id, entry);
        }
        changed |= !self.texts.is_empty();
        self.texts = texts;
        changed
    }

    /// Starts a background refresh of the index over `transcripts`, every session's id and
    /// transcript path. Returns whether it started: not while another runs, nor with no
    /// sessions, which would empty the index.
    pub fn refresh(&mut self, transcripts: &[(String, PathBuf)]) -> bool {
        let Some(dir) = &self.dir else {
            return false;
        };
        let running = self.build.as_ref().is_some_and(|b| !b.is_finished());
        if running || transcripts.is_empty() {
            return false;
        }
        self.build = Some(spawn_refresh(dir.clone(), transcripts.to_vec()));
        true
    }

    /// Waits for the background refresh to end.
    #[cfg(test)]
    pub fn wait(&mut self) {
        if let Some(build) = self.build.take() {
            build.join().unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    use tempfile::TempDir;

    use crate::claude::history::HistorySession;
    use crate::claude::replies::{Replies, REPLIES};
    use crate::claude::transcript::{transcript_path_in, Titles};
    use crate::ui::folders::{ReplyIndex, Scan};
    use crate::ui::search;

    fn session(id: &str, cwd: &Path, last: f64, prompt: &str) -> HistorySession {
        HistorySession {
            id: id.into(),
            cwd: cwd.to_string_lossy().into_owned(),
            last,
            first_prompt: prompt.into(),
            prompts: Vec::new(),
        }
    }

    /// A scan reading transcripts from `tmp/config`, and two folders `a` and `b` in `tmp`.
    fn setup() -> (TempDir, Scan) {
        let tmp = TempDir::new().unwrap();
        fs::create_dir(tmp.path().join("a")).unwrap();
        fs::create_dir(tmp.path().join("b")).unwrap();
        let titles = Titles::in_dir(false, tmp.path().join("state"));
        let scan = Scan::in_dir(titles, tmp.path().join("config"));
        (tmp, scan)
    }

    fn no_costs() -> HashMap<String, f64> {
        HashMap::new()
    }

    #[test]
    fn load_orders_folders_by_last_use_and_skips_gone_folders() {
        let (tmp, mut scan) = setup();
        let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
        let history = [
            session("1", &a, 400.0, "one"),
            session("2", &b, 300.0, "two"),
            session("3", &b, 200.0, "three"),
            session("4", &tmp.path().join("gone"), 900.0, "lost"),
            // Only commands were typed: nothing to come back to
            session("5", &a, 50.0, ""),
        ];
        let folders = scan.load(&history, 1, &no_costs(), &HashSet::new());
        let names: Vec<_> = folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["a", "b"]);
        let titles: Vec<_> = folders[1]
            .sessions
            .iter()
            .map(|s| s.title.as_str())
            .collect();
        assert_eq!(titles, ["two", "three"]);
        assert_eq!((folders[0].count, folders[1].count), (1, 2));
    }

    #[test]
    fn load_lists_a_folders_sessions_newest_first() {
        let (tmp, mut scan) = setup();
        let a = tmp.path().join("a");
        let history = [
            session("1", &a, 100.0, "old"),
            session("2", &a, 300.0, "new"),
        ];
        let folders = scan.load(&history, 1, &no_costs(), &HashSet::new());
        assert_eq!(folders.len(), 1);
        let titles: Vec<_> = folders[0]
            .sessions
            .iter()
            .map(|s| s.title.as_str())
            .collect();
        assert_eq!(titles, ["new", "old"]);
        assert_eq!(folders[0].last, 300.0);
    }

    #[test]
    fn the_folder_scan_is_kept_until_the_history_changes() {
        let (tmp, mut scan) = setup();
        let a = tmp.path().join("a");
        let history = [session("1", &a, 100.0, "one")];
        scan.load(&history, 1, &no_costs(), &HashSet::new());
        fs::remove_dir(&a).unwrap();
        // The same generation is not scanned again, but the costs are new
        let costs = HashMap::from([("1".to_owned(), 2.0)]);
        let folders = scan.load(&history, 1, &costs, &HashSet::new());
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].spend, 2.0);
        assert_eq!(folders[0].sessions[0].cost, Some(2.0));
        assert!(scan.load(&history, 2, &costs, &HashSet::new()).is_empty());
    }

    #[test]
    fn open_sessions_count_but_are_not_offered() {
        let (tmp, mut scan) = setup();
        let a = tmp.path().join("a");
        let history = [
            session("1", &a, 300.0, "open"),
            session("2", &a, 100.0, "old"),
        ];
        let costs = HashMap::from([("1".to_owned(), 1.5), ("2".to_owned(), 0.5)]);
        let opened = HashSet::from(["1".to_owned()]);
        let folders = scan.load(&history, 1, &costs, &opened);
        assert_eq!((folders[0].count, folders[0].spend), (2, 2.0));
        let ids: Vec<_> = folders[0].sessions.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["2"]);
        assert_eq!(folders[0].last, 300.0);
    }

    #[test]
    fn a_transcript_title_wins_over_the_first_prompt() {
        let (tmp, mut scan) = setup();
        let a = tmp.path().join("a");
        let cwd = a.to_string_lossy().into_owned();
        let path = transcript_path_in(&tmp.path().join("config"), "1", &cwd);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{\"type\":\"x\",\"customTitle\":\"named\"}\n").unwrap();
        let history = [session("1", &a, 100.0, "prompt")];
        let folders = scan.load(&history, 1, &no_costs(), &HashSet::new());
        assert_eq!(folders[0].sessions[0].title, "named");
    }

    #[test]
    fn a_trailing_slash_is_dropped_and_the_root_keeps_its_path_as_name() {
        let (tmp, mut scan) = setup();
        let a = format!("{}/", tmp.path().join("a").display());
        let history = [
            session("1", Path::new(&a), 200.0, "here"),
            session("2", Path::new("/"), 100.0, "root"),
        ];
        let folders = scan.load(&history, 1, &no_costs(), &HashSet::new());
        assert_eq!(folders[0].path, a.trim_end_matches('/'));
        assert_eq!(folders[0].name, "a");
        assert_eq!(
            (folders[1].path.as_str(), folders[1].name.as_str()),
            ("/", "/")
        );
    }

    #[test]
    fn a_session_of_a_deleted_folder_is_searchable_but_not_listed() {
        let (tmp, mut scan) = setup();
        let (a, gone) = (tmp.path().join("a"), tmp.path().join("gone"));
        let history = [
            session("1", &a, 100.0, "here"),
            session("2", &gone, 200.0, "lost"),
        ];
        let folders = scan.load(&history, 1, &no_costs(), &HashSet::new());
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].count, 1);
        let found = scan.searchable(&HashSet::new(), &ReplyIndex::default());
        let flags: Vec<_> = found.iter().map(|s| (s.id.as_str(), s.gone)).collect();
        assert_eq!(flags, [("1", false), ("2", true)]);
        assert_eq!(found[1].name, "gone");
    }

    #[test]
    fn an_open_session_is_not_searchable() {
        let (tmp, mut scan) = setup();
        let a = tmp.path().join("a");
        let history = [
            session("1", &a, 200.0, "open"),
            session("2", &a, 100.0, "old"),
        ];
        scan.load(&history, 1, &no_costs(), &HashSet::new());
        let found = scan.searchable(&HashSet::from(["1".to_owned()]), &ReplyIndex::default());
        let ids: Vec<_> = found.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["2"]);
    }

    /// Loads a session whose only `LinkedIn` is in its second prompt; the transcript names it
    /// when `named`.
    fn linkedin_hits(named: bool) -> Vec<search::Hit> {
        let (tmp, mut scan) = setup();
        let a = tmp.path().join("a");
        if named {
            let cwd = a.to_string_lossy().into_owned();
            let path = transcript_path_in(&tmp.path().join("config"), "1", &cwd);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "{\"type\":\"x\",\"customTitle\":\"named\"}\n").unwrap();
        }
        let mut one = session("1", &a, 100.0, "first");
        one.prompts = vec!["first".into(), "see LinkedIn, em Inglês".into()];
        scan.load(&[one], 1, &no_costs(), &HashSet::new());
        let found = scan.searchable(&HashSet::new(), &ReplyIndex::default());
        assert_eq!(search::hits(&found, "inglês").hits.len(), 1);
        search::hits(&found, "linkedin").hits
    }

    #[test]
    fn a_later_prompt_is_searched_with_a_title_from_the_transcript() {
        let hits = linkedin_hits(true);
        let sources: Vec<_> = hits.iter().map(|h| h.sources).collect();
        assert_eq!(sources, [[false, true, false]]);
    }

    #[test]
    fn a_later_prompt_is_searched_with_a_title_from_the_first_prompt() {
        let hits = linkedin_hits(false);
        let sources: Vec<_> = hits.iter().map(|h| h.sources).collect();
        assert_eq!(sources, [[false, true, false]]);
    }

    fn reply(text: &str) -> String {
        let msg = serde_json::json!({"type": "assistant", "message": {"content": [
            {"type": "text", "text": text}]}});
        format!("{msg}\n")
    }

    /// Indexes the transcripts `pairs` into `state`, as the background refresh does.
    fn index(pairs: &[(String, PathBuf)], state: &Path) {
        let mut replies = Replies::default();
        replies.refresh(pairs);
        replies.save(state).unwrap();
    }

    #[test]
    fn the_reply_index_folds_again_only_the_replies_that_changed() {
        let tmp = TempDir::new().unwrap();
        let (a, b) = (tmp.path().join("a.jsonl"), tmp.path().join("b.jsonl"));
        fs::write(&a, reply("Ação one")).unwrap();
        fs::write(&b, reply("two")).unwrap();
        let pairs = [("a".to_owned(), a), ("b".to_owned(), b.clone())];
        let mut replies = ReplyIndex::new(tmp.path().to_path_buf());
        // Not built yet
        assert!(!replies.read());
        assert!(replies.indexing());
        replies.missed();
        index(&pairs, tmp.path());
        assert!(replies.read());
        assert!(!replies.indexing());
        assert_eq!(&*replies.texts["a"].1, "acao one");
        let a_folded = Rc::clone(&replies.texts["a"].1);
        let mut more = OpenOptions::new().append(true).open(&b).unwrap();
        more.write_all(reply("three").as_bytes()).unwrap();
        index(&pairs, tmp.path());
        // Read only once told of a change to the index file
        assert!(!replies.read());
        assert!(!replies.changed(&tmp.path().join("titles.json")));
        assert!(replies.changed(&tmp.path().join(REPLIES)));
        assert!(replies.read());
        assert_eq!(&*replies.texts["b"].0, "two\nthree");
        assert!(Rc::ptr_eq(&a_folded, &replies.texts["a"].1));
        // Told again with the file the same: nothing changed
        replies.missed();
        assert!(!replies.read());
    }
}
