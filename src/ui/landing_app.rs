//! The landing page, `cst landing`: what `cst` opens with, and what it returns to when no
//! session is left.
//!
//! It runs in the first window, which stays for the life of the server. Like the sidebar it
//! learns from tmux when it comes on screen (F12) and leaves it (F11), and while shown it reads
//! again what inotify reports changed in the records, the journal and Claude Code's history.

use std::collections::HashSet;

use anyhow::Context;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::widgets::Paragraph;

use crate::claude::hook;
use crate::claude::spend::ModelSpend;
use crate::claude::transcript::Titles;
use crate::core::paths;
use crate::core::state::{unix_now, Record};
use crate::term::tmux::{Cli, Runner};
use crate::ui::folders::{ReplyIndex, Scan};
use crate::ui::landing;
use crate::ui::pane::{self, own_window, resets, App, Shell, Step, WINDOW_PAUSE};
use crate::ui::picker::keys::{open, picker_key};
use crate::ui::picker::{self, Picker, Root, Row};
use crate::ui::runtime::{signal, Msg, Runtime, Schedule, Screen, Signal};
use crate::ui::stats::Stats;
use crate::ui::usage::Reader;

/// Runs the landing page in the tmux pane this process runs in, until its terminal goes away.
///
/// # Errors
///
/// Fails when the terminal or the event loop cannot be set up.
pub fn main_landing() -> anyhow::Result<()> {
    let tmux = Cli::default();
    let pane = std::env::var("TMUX_PANE").ok();
    // Out of sight in a window that is not current, as when `cst` restarts it after an
    // update; on screen when tmux cannot tell
    let current = own_window(&tmux, pane.as_deref(), WINDOW_PAUSE).map_or(true, |w| w.current);
    let mut runtime = Runtime::start().context("cannot start the event loop")?;
    let mut screen = Screen::enter().context("cannot set the terminal up")?;
    let mut app = Landing::new(Box::new(tmux), Picker::default());
    app.index = ReplyIndex::new(paths::state_dir());
    // Only this page shows the spend by model, which reads the transcripts
    app.shell.usage = Reader::new().split_models(ModelSpend::new());
    if current {
        app.shell.show();
    }
    app.update(unix_now(), &mut runtime, &mut screen);
    pane::run(&mut app, &mut runtime, &mut screen);
    Ok(())
}

/// How many sessions are open, and the ids not to offer to resume.
///
/// A running `claude -p` is no session to resume either, though it is not counted open.
fn open_sessions(records: &[Record]) -> (usize, HashSet<String>) {
    let opened = records.iter().filter(|r| !r.headless).count();
    (opened, records.iter().map(|r| r.id.clone()).collect())
}

/// The start times of what changes by the minute: every whole minute for the date and today's
/// figures, and the quota resets. The ages wake on their own (see [`ages`]).
fn labels(stats: &Stats) -> Vec<f64> {
    // From the epoch, a label changes on every whole minute
    let minutes = std::iter::once(0.0);
    minutes.chain(resets(stats)).collect()
}

/// The times the page shows as ages: when each folder and each of its sessions was last used,
/// and each session found or listed under the recent entry that is on show.
///
/// Most are days or weeks old; waking every minute after each of them, as a label does, woke
/// the page about 15 times a second with a long history.
fn ages(picker: &mut Picker) -> Vec<f64> {
    let folders = picker
        .folders
        .iter()
        .flat_map(|f| std::iter::once(f.last).chain(f.sessions.iter().map(|s| s.last)));
    let mut out: Vec<f64> = folders.collect();
    let hits = picker.shown().into_iter().filter_map(|r| match r {
        Row::Hit { hit, .. } => picker.sessions().get(hit.index),
        Row::Recent { index, .. } => picker.sessions().get(index),
        _ => None,
    });
    out.extend(hits.map(|s| s.last));
    out
}

/// The landing page between two wake-ups: what it last read and when it must wake up.
struct Landing {
    /// The server the page runs in.
    tmux: Box<dyn Runner>,
    shell: Shell,
    /// The folder list and what the user did in it.
    picker: Picker,
    /// Whether the user is typing a search.
    searching: bool,
    /// How many sessions are open.
    opened: usize,
    /// The sessions running now, not offered to resume.
    live: HashSet<String>,
    scan: Scan,
    /// Claude's replies, for the search; reads and builds nothing until given a folder.
    index: ReplyIndex,
    /// The history generation the replies' index was last refreshed for.
    refreshed: Option<u64>,
    /// Reads the session records at a time; the tests give their own.
    records: Box<dyn Fn(f64) -> Vec<Record>>,
}

impl Landing {
    /// A page that runs tmux commands with `tmux`, its folders listed in `picker`; history and
    /// titles are kept on disk for the next process.
    fn new(tmux: Box<dyn Runner>, picker: Picker) -> Self {
        Landing {
            tmux,
            shell: Shell::new("landing", true),
            picker,
            searching: false,
            opened: 0,
            live: HashSet::new(),
            scan: Scan::new(Titles::new(true)),
            index: ReplyIndex::default(),
            refreshed: None,
            records: Box::new(hook::live_sessions),
        }
    }

    /// Takes a message while on screen.
    fn take(&mut self, msg: Msg, now: f64) -> Step {
        match msg {
            Msg::Key(key) => match signal(&key) {
                // A window closed or opened: the open sessions may have changed
                Some(Signal::Layout) => {
                    self.shell.stale.records = true;
                    Step::Draw
                }
                Some(_) => Step::Wait,
                None if self.key(&key) => {
                    // Typing keeps the cursor lit, as a terminal does; it blinks only while
                    // searching
                    self.shell.schedule.blink = self.searching.then_some(now);
                    Step::Draw
                }
                None => Step::Wait,
            },
            Msg::Mouse(_) => Step::Wait,
            Msg::Resize => {
                self.shell.schedule.dirty = true;
                Step::Wait
            }
            Msg::Changed(path) => {
                if self.index.changed(&path) {
                    self.shell.schedule.dirty = true;
                }
                // No transcript is watched: the page shows no session's status
                self.shell.changed(&path, &[], now);
                Step::Wait
            }
        }
    }

    /// Takes a key the user typed; returns whether the page may have changed.
    ///
    /// Searching, Esc ends the search and clears it, and keys other than Enter go to the folder
    /// list. Enter opens a disk folder of Open another folder or a create row at once, as the
    /// Alt+n panel does; on a folder of New folder it picks the parent and the search goes on,
    /// its text cleared for the name; on an entry it closes it (the recent entry, it opens or
    /// closes) and the search goes on; elsewhere it ends the search. Ctrl+r ends the search and
    /// opens the recent entry.
    /// Otherwise `/` starts a search, `n`, `o` and `r` open or close New folder, Open another
    /// folder and the recent entry, `q` ends the server, Esc clears the search, Backspace with
    /// nothing typed does in a tree or the recent entry what ← does, and the arrows, Enter and
    /// the entries' Ctrl keys go to the list, Enter opening a window.
    fn key(&mut self, key: &KeyEvent) -> bool {
        if key.code == KeyCode::Esc {
            self.end_search();
            return true;
        }
        if self.searching {
            if key.code == KeyCode::Enter {
                self.enter_searching();
            } else if picker_key(key) == Some(picker::Key::Recent) && self.picker.has_recent() {
                // The list clears the text and opens the entry, which shows only while nothing
                // is typed: the search ends with it, and so does its walk
                self.searching = false;
                self.picker.key(picker::Key::Recent);
                self.picker.forget_walks();
            } else if let Some(key) = picker_key(key) {
                self.picker.key(key);
            } else {
                return false;
            }
            return true;
        }
        let Some(typed) = picker_key(key) else {
            return false;
        };
        match typed {
            picker::Key::Char('/') => self.searching = true,
            picker::Key::Char('n') => {
                self.picker.key(picker::Key::Entry(Root::New));
            }
            picker::Key::Char('o') => {
                self.picker.key(picker::Key::Entry(Root::Open));
            }
            picker::Key::Char('r') => {
                self.picker.key(picker::Key::Recent);
            }
            picker::Key::Char('q') => {
                self.tmux.run(&["kill-server"]);
            }
            // With nothing typed, Backspace in a tree or the recent entry does what Left does
            picker::Key::Backspace if self.picker.query.is_empty() && self.on_tree() => {
                self.picker.key(typed);
            }
            picker::Key::Char(_) | picker::Key::Backspace => return false,
            _ => {
                if let Some(row) = self.picker.key(typed) {
                    open(self.tmux.as_ref(), &row);
                }
            }
        }
        true
    }

    /// Whether the selected row is an entry, a folder of its tree, or a session of the recent
    /// entry.
    fn on_tree(&mut self) -> bool {
        let row = self.picker.selected();
        matches!(
            row,
            Some(Row::Root { .. } | Row::Dir { .. } | Row::RecentEntry | Row::Recent { .. })
        )
    }

    /// Enter while searching: see [`Landing::key`].
    fn enter_searching(&mut self) {
        match self.picker.selected() {
            Some(
                Row::Root { .. }
                | Row::RecentEntry
                | Row::Dir {
                    root: Root::New, ..
                },
            ) => {
                self.picker.key(picker::Key::Enter);
            }
            Some(
                row @ (Row::Dir {
                    root: Root::Open, ..
                }
                | Row::Create { .. }
                | Row::Hit { .. }
                | Row::Recent { .. }),
            ) => {
                open(self.tmux.as_ref(), &row);
                self.end_search();
            }
            // The text stays, filtering the list; the walk read for it does not
            _ => {
                self.searching = false;
                self.picker.forget_walks();
            }
        }
    }

    /// Ends the search and clears it, with what it searched below and the walk it read.
    fn end_search(&mut self) {
        self.searching = false;
        self.picker.end_search();
        self.picker.forget_walks();
    }

    /// Reads again what is stale.
    fn reload(&mut self, now: f64) {
        let stale = std::mem::take(&mut self.shell.stale);
        if stale.records {
            let records = (self.records)(now);
            (self.opened, self.live) = open_sessions(&records);
        }
        let totals_due = self.shell.read_stats(&stale, now, true);
        let replies = self.index.read();
        if stale.records || totals_due || replies {
            self.load_folders();
        }
        // Each new history may come with new replies; a refresh still running is not doubled,
        // and the next reload tries again
        let generation = self.shell.history.generation();
        if self.refreshed != Some(generation) && self.index.refresh(self.scan.transcripts()) {
            self.refreshed = Some(generation);
        }
        // The page lives for hours, and a session started or ended may have made folders;
        // the statistics' minute ticks keep the folders read. A search keeps its walk until it
        // ends, so typing on does not read the whole tree again; text left after it ended
        // reads its walk anew
        if stale.records || stale.history {
            self.picker.forget_folders();
            if !self.searching {
                self.picker.forget_walks();
            }
        }
    }

    /// Reads the history's folders again.
    fn load_folders(&mut self) {
        // The cursor is an index: the rows may change under it, so it follows the row instead
        let before = self.picker.selected();
        let costs = self.shell.stats.totals.as_ref().map(|t| &t.per_session);
        let (folders, sessions) = pane::folders(
            &self.shell.history,
            &mut self.scan,
            &self.index,
            costs.unwrap_or(&Default::default()),
            &self.live,
        );
        self.picker.folders = folders;
        self.picker.set_sessions(sessions);
        self.picker.indexing = self.index.indexing();
        if let Some(before) = before {
            let at = self
                .picker
                .shown()
                .iter()
                .position(|r| r.same_line(&before));
            self.picker.cursor = at.unwrap_or(self.picker.cursor);
        }
    }

    /// Draws the page; a failed draw keeps the last screen.
    fn draw(&mut self, now: f64, screen: &mut Screen) {
        self.picker.cursor_lit = self.shell.schedule.cursor_lit(now);
        let drawn = screen.draw(|frame| {
            let area = frame.area();
            let lines = landing::screen(
                &mut self.picker,
                self.searching,
                self.opened,
                &self.shell.stats,
                now,
                area.width,
                area.height,
            );
            frame.render_widget(Paragraph::new(lines), area);
        });
        self.shell.drawn(drawn, now);
    }
}

impl App for Landing {
    fn schedule(&self) -> &Schedule {
        &self.shell.schedule
    }

    fn handle(&mut self, msg: Msg, now: f64, runtime: &mut Runtime) -> Step {
        let gate = self.shell.gate(&msg, runtime);
        gate.then(|| self.take(msg, now))
    }

    fn update(&mut self, now: f64, runtime: &mut Runtime, screen: &mut Screen) {
        if !self.shell.prepare(now, runtime) {
            return;
        }
        // Watched while on screen, as the roots are; what changed unwatched is checked again
        if let Some(dir) = self.index.dir() {
            if self
                .shell
                .watches
                .watch(runtime, dir, &mut self.shell.load_error)
            {
                self.index.missed();
            }
        }
        self.reload(now);
        self.shell.schedule.labels = labels(&self.shell.stats);
        self.shell.schedule.ages = ages(&mut self.picker);
        self.draw(now, screen);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashSet};
    use std::path::PathBuf;

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::claude::history::HistoryReader;
    use crate::claude::replies::{Replies, REPLIES};
    use crate::claude::statusline::Quota;
    use crate::claude::transcript::{transcript_path_in, Titles};
    use crate::core::state::Record;
    use crate::term::tmux::fake::FakeTmux;
    use crate::ui::folders::{ReplyIndex, Scan};
    use crate::ui::landing;
    use crate::ui::landing_app::{ages, labels, open_sessions, Landing};
    use crate::ui::pane::{App, LogOnce, Step};
    use crate::ui::picker::tests::hit_id;
    use crate::ui::picker::{Folder, Picker, Root, Row, Session};
    use crate::ui::runtime::{Msg, Runtime};
    use crate::ui::search::Searchable;
    use crate::ui::stats::Stats;
    use crate::ui::usage::Reader;

    const NOW: f64 = 1_700_000_000.0;

    fn folders() -> Vec<Folder> {
        vec![
            Folder {
                path: "/w/api".into(),
                name: "api".into(),
                last: NOW,
                count: 1,
                spend: 3.0,
                sessions: vec![Session {
                    id: "s1".into(),
                    title: "fix it".into(),
                    last: NOW - 60.0,
                    cost: Some(1.0),
                }],
            },
            Folder {
                path: "/w/web".into(),
                name: "web".into(),
                last: NOW - 9.0,
                count: 0,
                spend: 0.0,
                sessions: Vec::new(),
            },
        ]
    }

    /// A page on screen over two folders, its tmux calls recorded.
    fn page() -> (Landing, FakeTmux, Runtime) {
        let calls = FakeTmux::silent();
        let mut picker = Picker::new(Box::new(|_| false));
        picker.folders = folders();
        let mut page = Landing::new(Box::new(calls.clone()), picker);
        page.shell.schedule.visible = true;
        (page, calls, Runtime::headless().unwrap())
    }

    fn press(page: &mut Landing, runtime: &mut Runtime, codes: &[KeyCode]) {
        for &code in codes {
            let key = KeyEvent::new(code, KeyModifiers::NONE);
            page.handle(Msg::Key(key), NOW, runtime);
        }
    }

    /// [`page`] with its trees in a tempdir home holding `projects/` and `music/`.
    fn home_page() -> (tempfile::TempDir, String, Landing, FakeTmux, Runtime) {
        let t = tempfile::tempdir().unwrap();
        for dir in ["projects", "music"] {
            std::fs::create_dir(t.path().join(dir)).unwrap();
        }
        let home = t.path().to_string_lossy().into_owned();
        let (mut page, calls, runtime) = page();
        page.picker.home = home.clone();
        (t, home, page, calls, runtime)
    }

    /// Starts a search and types `text`.
    fn search(page: &mut Landing, runtime: &mut Runtime, text: &str) {
        press(page, runtime, &[KeyCode::Char('/')]);
        let keys: Vec<KeyCode> = text.chars().map(KeyCode::Char).collect();
        press(page, runtime, &keys);
    }

    /// The session id of a hit row.
    #[test]
    fn enter_while_searching_opens_a_disk_folder_at_once() {
        let (_t, home, mut page, calls, mut runtime) = home_page();
        press(&mut page, &mut runtime, &[KeyCode::Char('o')]);
        search(&mut page, &mut runtime, "pro");
        assert!(matches!(page.picker.selected(), Some(Row::Dir { .. })));
        press(&mut page, &mut runtime, &[KeyCode::Enter]);
        let dir = format!("{home}/projects");
        assert_eq!(
            calls.calls(),
            [["new-window", "-c", dir.as_str(), "claude"]]
        );
        assert_eq!((page.picker.query.as_str(), page.searching), ("", false));
        assert_eq!(page.picker.anchor, None);
    }

    #[test]
    fn enter_while_searching_on_a_create_row_creates_and_starts() {
        let (t, home, mut page, calls, mut runtime) = home_page();
        press(&mut page, &mut runtime, &[KeyCode::Char('o')]);
        search(&mut page, &mut runtime, "notes");
        assert!(matches!(page.picker.selected(), Some(Row::Create { .. })));
        press(&mut page, &mut runtime, &[KeyCode::Enter]);
        let dir = format!("{home}/notes");
        assert_eq!(
            calls.calls(),
            [["new-window", "-c", dir.as_str(), "claude"]]
        );
        assert!(t.path().join("notes").is_dir());
        assert!(!page.searching);
    }

    #[test]
    fn enter_on_a_new_folder_match_picks_the_parent_and_keeps_searching() {
        let (_t, home, mut page, calls, mut runtime) = home_page();
        press(&mut page, &mut runtime, &[KeyCode::Char('n')]);
        search(&mut page, &mut runtime, "pro");
        let picked = page.picker.selected().unwrap();
        assert!(matches!(
            picked,
            Row::Dir {
                root: Root::New,
                ..
            }
        ));
        press(&mut page, &mut runtime, &[KeyCode::Enter]);
        assert!(page.searching);
        assert_eq!(page.picker.query, "");
        let parent = format!("{home}/projects");
        assert!(page.picker.dirs.contains(&(Root::New, parent)));
        assert_eq!(calls.calls(), Vec::<Vec<String>>::new());
    }

    /// `n` sessions of the folder `path` about LinkedIn.
    fn linkedin_sessions(n: u32, path: &str) -> Vec<Searchable> {
        (0..n)
            .map(|i| {
                let (id, title) = (format!("h{i}"), format!("LinkedIn {i}"));
                let last = NOW - f64::from(i) * 60.0;
                Searchable::new(id, title, path.into(), last, false, true, &[], None)
            })
            .collect()
    }

    #[test]
    fn enter_while_searching_on_a_hit_resumes_at_once() {
        let (mut page, calls, mut runtime) = page();
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("deleted").to_string_lossy().into_owned();
        page.picker.set_sessions(linkedin_sessions(1, &dir));
        search(&mut page, &mut runtime, "linkedin");
        assert!(matches!(page.picker.selected(), Some(Row::Hit { .. })));
        press(&mut page, &mut runtime, &[KeyCode::Enter]);
        assert_eq!(
            calls.calls(),
            [["new-window", "-c", dir.as_str(), "claude --resume h0"]]
        );
        assert!(t.path().join("deleted").is_dir());
        assert_eq!((page.picker.query.as_str(), page.searching), ("", false));
    }

    #[test]
    fn r_opens_the_recent_entry_and_enter_resumes_a_session_in_its_folder() {
        let (mut page, calls, mut runtime) = page();
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().to_string_lossy().into_owned();
        page.picker.set_sessions(linkedin_sessions(2, &dir));
        // The page opens on the first folder, below the entry
        assert!(matches!(page.picker.selected(), Some(Row::Folder { .. })));
        press(&mut page, &mut runtime, &[KeyCode::Char('r')]);
        assert!(page.picker.recent_open);
        assert_eq!(page.picker.selected(), Some(Row::RecentEntry));
        // Its sessions' ages wake the page as the folders' do
        assert!(ages(&mut page.picker).contains(&(NOW - 60.0)));
        press(&mut page, &mut runtime, &[KeyCode::Down, KeyCode::Down]);
        press(&mut page, &mut runtime, &[KeyCode::Enter]);
        assert_eq!(
            calls.calls(),
            [["new-window", "-c", dir.as_str(), "claude --resume h1"]]
        );
        // Backspace closes it, as in a tree
        press(&mut page, &mut runtime, &[KeyCode::Backspace]);
        assert!(!page.picker.recent_open);
        press(
            &mut page,
            &mut runtime,
            &[KeyCode::Char('r'), KeyCode::Char('r')],
        );
        assert!(!page.picker.recent_open);
    }

    #[test]
    fn ctrl_r_while_searching_ends_the_search_for_the_recent_entry() {
        let ctrl_r = KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL);
        // Closed or already open, hidden by the text, it opens
        for open in [false, true] {
            let (mut page, _, mut runtime) = page();
            page.picker.set_sessions(linkedin_sessions(2, "/w/cv"));
            page.picker.recent_open = open;
            search(&mut page, &mut runtime, "we");
            page.handle(Msg::Key(ctrl_r), NOW, &mut runtime);
            assert_eq!((page.picker.query.as_str(), page.searching), ("", false));
            assert!(page.picker.recent_open);
            assert_eq!(page.picker.selected(), Some(Row::RecentEntry));
        }
        let (mut page, _, mut runtime) = page();
        page.picker.set_sessions(linkedin_sessions(2, "/w/cv"));
        search(&mut page, &mut runtime, "we");
        page.handle(Msg::Key(ctrl_r), NOW, &mut runtime);
        // Searching again with nothing typed, Enter on the entry closes it and the search goes on
        press(
            &mut page,
            &mut runtime,
            &[KeyCode::Char('/'), KeyCode::Enter],
        );
        assert!(!page.picker.recent_open && page.searching);
    }

    /// Draws the page `height` lines high, as the terminal would.
    fn draw(page: &mut Landing, height: u16) {
        let stats = Stats::default();
        landing::screen(
            &mut page.picker,
            page.searching,
            0,
            &stats,
            NOW,
            100,
            height,
        );
    }

    #[test]
    fn the_landing_fills_its_room_with_hits() {
        let (mut page, _, mut runtime) = page();
        page.picker.set_sessions(linkedin_sessions(30, "/w/cv"));
        search(&mut page, &mut runtime, "linkedin");
        // 20 lines of list: the tab row, one line a session, then a blank line and the detail
        // box of three lines of text
        draw(&mut page, 30);
        let shown = page.picker.shown();
        let hits = shown.iter().filter(|r| matches!(r, Row::Hit { .. }));
        assert_eq!(hits.count(), 13);
    }

    #[test]
    fn tab_while_searching_moves_through_the_tabs() {
        let (mut page, _, mut runtime) = page();
        page.picker.indexing = false;
        page.picker.set_sessions(linkedin_sessions(2, "/w/cv"));
        search(&mut page, &mut runtime, "linkedin");
        let all = page.picker.found().len();
        press(&mut page, &mut runtime, &[KeyCode::Tab]);
        assert!(page.searching);
        assert!(page.picker.tab().is_some());
        let back = KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT);
        page.handle(Msg::Key(back), NOW, &mut runtime);
        assert_eq!(page.picker.tab(), None);
        assert_eq!(page.picker.found().len(), all);
    }

    #[test]
    fn a_reload_fills_the_sessions_the_search_looks_in() {
        let (t, _, mut page, _, _) = home_page();
        let (config, state) = (t.path().join("config"), t.path().join("state"));
        std::fs::create_dir_all(&config).unwrap();
        let project = t.path().join("projects");
        let line = |at: u64, text: &str| {
            serde_json::json!({
                "sessionId": "s9", "project": project, "timestamp": at, "display": text
            })
        };
        let text = format!(
            "{}\n{}\n",
            line(1000, "first"),
            line(2000, "about LinkedIn")
        );
        std::fs::write(config.join("history.jsonl"), text).unwrap();
        page.scan = Scan::in_dir(Titles::new(false), config.clone());
        page.shell.history = HistoryReader::with_dirs(false, config, state);
        page.shell.usage = Reader::in_dir(t.path().join("journal"));
        page.records = Box::new(|_| Vec::new());
        page.shell.stale.history = true;
        page.reload(NOW);
        let hits = crate::ui::search::hits(page.picker.sessions(), "linkedin").hits;
        assert_eq!(hits.len(), 1);
        assert_eq!(page.picker.sessions()[hits[0].index].id, "s9");
    }

    #[test]
    fn a_reload_keeps_the_selected_hit() {
        let (t, _, mut page, _, mut runtime) = home_page();
        let (config, state) = (t.path().join("config"), t.path().join("state"));
        std::fs::create_dir_all(&config).unwrap();
        let project = t.path().join("projects");
        page.scan = Scan::in_dir(Titles::new(false), config.clone());
        page.shell.history = HistoryReader::with_dirs(false, config.clone(), state);
        page.shell.usage = Reader::in_dir(t.path().join("journal"));
        page.records = Box::new(|_| Vec::new());
        let write = |ids: &[(&str, u64)]| {
            let lines: Vec<String> = ids
                .iter()
                .map(|(id, at)| {
                    serde_json::json!({
                        "sessionId": id, "project": project, "timestamp": at,
                        "display": format!("LinkedIn {id}")
                    })
                    .to_string()
                })
                .collect();
            std::fs::write(config.join("history.jsonl"), lines.join("\n") + "\n").unwrap();
        };
        write(&[("s1", 1000), ("s2", 2000)]);
        page.shell.stale.history = true;
        page.reload(NOW);
        search(&mut page, &mut runtime, "linkedin");
        while page.picker.selected().and_then(hit_id).as_deref() != Some("s1") {
            press(&mut page, &mut runtime, &[KeyCode::Down]);
        }
        write(&[("s1", 1000), ("s2", 2000), ("s3", 3000)]);
        page.shell.stale.history = true;
        page.reload(NOW);
        assert_eq!(
            page.picker.selected().and_then(hit_id).as_deref(),
            Some("s1")
        );
    }

    #[test]
    fn a_reload_keeps_the_cursor_on_its_session_when_the_sessions_move() {
        let (t, _, mut page, _, _) = home_page();
        let (config, state) = (t.path().join("config"), t.path().join("state"));
        std::fs::create_dir_all(&config).unwrap();
        let project = t.path().join("projects");
        let write = |sessions: &[(&str, i64)]| {
            let lines: Vec<String> = (sessions.iter())
                .map(|(id, at)| {
                    serde_json::json!({
                        "sessionId": id, "project": project, "timestamp": at, "display": id
                    })
                    .to_string()
                })
                .collect();
            std::fs::write(config.join("history.jsonl"), lines.join("\n") + "\n").unwrap();
        };
        write(&[("s1", 1000), ("s2", 2000), ("s3", 3000)]);
        page.scan = Scan::in_dir(Titles::new(false), config.clone());
        page.shell.history = HistoryReader::with_dirs(false, config.clone(), state);
        page.shell.usage = Reader::in_dir(t.path().join("journal"));
        page.records = Box::new(|_| Vec::new());
        page.shell.stale.history = true;
        page.reload(NOW);
        page.picker
            .expanded
            .insert(project.to_string_lossy().into_owned());
        let on_s2 = |r: &Row| matches!(r, Row::Session { id, .. } if id == "s2");
        page.picker.cursor = page.picker.shown().iter().position(on_s2).unwrap();
        // A newer session goes first and pushes s2 down a row
        write(&[("s1", 1000), ("s2", 2000), ("s3", 3000), ("s4", 4000)]);
        page.shell.stale.history = true;
        page.reload(NOW);
        let selected = page.picker.selected().unwrap();
        assert!(on_s2(&selected), "{selected:?}");
        assert!(
            matches!(selected, Row::Session { index: 2, .. }),
            "{selected:?}"
        );
    }

    #[test]
    fn only_a_records_or_history_reload_drops_the_folder_cache() {
        let (t, _, mut page, _, mut runtime) = home_page();
        // History, journal, records and config of its own: nothing outside the tempdir is read
        let (config, state) = (t.path().join("config"), t.path().join("state"));
        page.scan = Scan::in_dir(Titles::new(false), config.clone());
        page.shell.history = HistoryReader::with_dirs(false, config, state);
        page.shell.usage = Reader::in_dir(t.path().join("journal"));
        page.records = Box::new(|_| Vec::new());
        press(&mut page, &mut runtime, &[KeyCode::Char('o')]);
        let listed = |page: &mut Landing, name: &str| {
            let shown = page.picker.shown();
            shown
                .iter()
                .any(|r| matches!(r, Row::Dir { label, .. } if *label == format!("{name}/")))
        };
        assert!(!listed(&mut page, "later"));
        std::fs::create_dir(t.path().join("later")).unwrap();
        assert!(!listed(&mut page, "later"), "read once and kept");
        // The statistics' minute ticks: the folders read are kept
        page.reload(NOW);
        page.reload(NOW + 60.0);
        assert!(!listed(&mut page, "later"));
        page.shell.stale.history = true;
        page.reload(NOW + 61.0);
        assert!(listed(&mut page, "later"));
        std::fs::create_dir(t.path().join("after")).unwrap();
        page.shell.stale.records = true;
        page.reload(NOW + 62.0);
        assert!(listed(&mut page, "after"));
    }

    #[test]
    fn a_reload_during_a_search_keeps_the_walk_until_the_search_ends() {
        let (t, _, mut page, _, mut runtime) = home_page();
        let (config, state) = (t.path().join("config"), t.path().join("state"));
        page.scan = Scan::in_dir(Titles::new(false), config.clone());
        page.shell.history = HistoryReader::with_dirs(false, config, state);
        page.shell.usage = Reader::in_dir(t.path().join("journal"));
        page.records = Box::new(|_| Vec::new());
        press(&mut page, &mut runtime, &[KeyCode::Char('o')]);
        let found = |page: &mut Landing| -> Vec<String> {
            let shown = page.picker.shown();
            let label = |r| match r {
                Row::Dir { label, .. } => Some(label),
                _ => None,
            };
            shown.into_iter().filter_map(label).collect()
        };
        search(&mut page, &mut runtime, "pro");
        assert_eq!(found(&mut page), ["projects"]);
        std::fs::create_dir(t.path().join("prolog")).unwrap();
        page.shell.stale.history = true;
        page.reload(NOW);
        assert_eq!(found(&mut page), ["projects"], "the walk is kept");
        press(&mut page, &mut runtime, &[KeyCode::Esc]);
        page.picker.cursor = 0;
        search(&mut page, &mut runtime, "pro");
        let mut hits = found(&mut page);
        hits.sort();
        assert_eq!(
            hits,
            ["projects", "prolog"],
            "read anew once the search ended"
        );
    }

    #[test]
    fn a_search_ended_on_a_history_row_keeps_no_walk_past_a_reload() {
        let (t, _, mut page, _, mut runtime) = home_page();
        let (config, state) = (t.path().join("config"), t.path().join("state"));
        page.scan = Scan::in_dir(Titles::new(false), config.clone());
        page.shell.history = HistoryReader::with_dirs(false, config, state);
        page.shell.usage = Reader::in_dir(t.path().join("journal"));
        page.records = Box::new(|_| Vec::new());
        press(&mut page, &mut runtime, &[KeyCode::Char('o')]);
        search(&mut page, &mut runtime, "w");
        while !matches!(page.picker.selected(), Some(Row::Folder { .. })) {
            press(&mut page, &mut runtime, &[KeyCode::Down]);
        }
        press(&mut page, &mut runtime, &[KeyCode::Enter]);
        assert!(!page.searching);
        let listed = |page: &mut Landing| {
            let shown = page.picker.shown();
            shown
                .iter()
                .any(|r| matches!(r, Row::Dir { label, .. } if label == "wiki"))
        };
        assert!(!listed(&mut page));
        std::fs::create_dir(t.path().join("wiki")).unwrap();
        page.shell.stale.history = true;
        page.reload(NOW);
        assert!(listed(&mut page), "the ended search's walk is read anew");
    }

    #[test]
    fn escape_while_searching_forgets_where_the_search_started() {
        let (_t, _, mut page, _, mut runtime) = home_page();
        press(&mut page, &mut runtime, &[KeyCode::Char('n')]);
        search(&mut page, &mut runtime, "pro");
        assert!(page.picker.anchor.is_some());
        press(&mut page, &mut runtime, &[KeyCode::Esc]);
        assert_eq!(page.picker.anchor, None);
        page.picker.cursor = 3;
        assert!(matches!(page.picker.selected(), Some(Row::Folder { .. })));
        let keys = [KeyCode::Char('/'), KeyCode::Backspace];
        press(&mut page, &mut runtime, &keys);
        assert_eq!(page.picker.cursor, 3);
    }

    #[test]
    fn backspace_outside_a_search_closes_like_left() {
        let (_t, _, mut page, _, mut runtime) = home_page();
        press(&mut page, &mut runtime, &[KeyCode::Char('n')]);
        assert!(page.picker.open.contains(&Root::New));
        press(&mut page, &mut runtime, &[KeyCode::Down, KeyCode::Right]);
        assert_eq!(page.picker.dirs.len(), 1);
        // On a tree folder, then on the entry
        press(&mut page, &mut runtime, &[KeyCode::Backspace]);
        assert!(page.picker.dirs.is_empty());
        press(&mut page, &mut runtime, &[KeyCode::Up, KeyCode::Backspace]);
        assert!(!page.picker.open.contains(&Root::New));
    }

    #[test]
    fn enter_on_an_entry_while_searching_closes_it() {
        let (_t, _, mut page, calls, mut runtime) = home_page();
        let keys = [KeyCode::Char('n'), KeyCode::Char('/'), KeyCode::Enter];
        press(&mut page, &mut runtime, &keys);
        assert!(page.picker.open.is_empty());
        assert!(page.searching);
        assert_eq!(calls.calls(), Vec::<Vec<String>>::new());
    }

    #[test]
    fn n_and_o_open_and_close_the_entries_outside_a_search() {
        for (c, root) in [('n', Root::New), ('o', Root::Open)] {
            let (_t, _, mut page, calls, mut runtime) = home_page();
            press(&mut page, &mut runtime, &[KeyCode::Char(c)]);
            assert_eq!(page.picker.open, vec![root]);
            let row = page.picker.selected().unwrap();
            assert!(matches!(row, Row::Root { root: r, .. } if r == root));
            assert_eq!(page.picker.query, "");
            press(&mut page, &mut runtime, &[KeyCode::Char(c)]);
            assert!(page.picker.open.is_empty());
            assert_eq!(page.picker.selected().unwrap().path(), "/w/api");
            assert_eq!(calls.calls(), Vec::<Vec<String>>::new());
        }
    }

    #[test]
    fn n_is_typed_while_searching_and_ctrl_n_opens_new_folder() {
        let (_t, home, mut page, _, mut runtime) = home_page();
        let keys = [KeyCode::Char('/'), KeyCode::Char('n'), KeyCode::Char('o')];
        press(&mut page, &mut runtime, &keys);
        assert_eq!(page.picker.query, "no");
        assert!(page.picker.open.is_empty());
        let ctrl = |c| Msg::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
        page.handle(ctrl('n'), NOW, &mut runtime);
        assert_eq!(page.picker.open, vec![Root::New]);
        assert!(page.searching);
        // The text typed searches the tree opened: "no" names a folder to create
        assert_eq!(page.picker.anchor, Some((Root::New, home.clone())));
        let row = page.picker.selected().unwrap();
        assert!(matches!(row, Row::Create { .. }));
        assert_eq!(row.path(), format!("{home}/no"));
        // Outside a search too
        press(&mut page, &mut runtime, &[KeyCode::Esc]);
        page.handle(ctrl('o'), NOW, &mut runtime);
        assert_eq!(page.picker.open, vec![Root::Open, Root::New]);
    }

    #[test]
    fn enter_on_a_folder_starts_a_session_there() {
        let (mut page, calls, mut runtime) = page();
        let keys = [KeyCode::Down, KeyCode::Enter];
        press(&mut page, &mut runtime, &keys);
        assert_eq!(calls.calls(), [["new-window", "-c", "/w/web", "claude"]]);
    }

    #[test]
    fn right_opens_a_folders_sessions_and_enter_resumes_one() {
        let (mut page, calls, mut runtime) = page();
        let keys = [KeyCode::Right, KeyCode::Down, KeyCode::Enter];
        press(&mut page, &mut runtime, &keys);
        assert!(calls.ran(&["new-window", "-c", "/w/api", "claude --resume s1"]));
    }

    #[test]
    fn slash_searches_and_enter_ends_the_search() {
        let (mut page, calls, mut runtime) = page();
        let keys = [
            KeyCode::Char('/'),
            KeyCode::Char('w'),
            KeyCode::Char('e'),
            KeyCode::Char('b'),
            KeyCode::Enter,
        ];
        press(&mut page, &mut runtime, &keys);
        assert_eq!(page.picker.query, "web");
        assert!(!page.searching);
        assert_eq!(calls.calls(), Vec::<Vec<String>>::new());
        let shown = page.picker.shown();
        let history: Vec<_> = shown
            .iter()
            .filter(|r| r.root().is_none())
            .map(Row::path)
            .collect();
        assert_eq!(history, ["/w/web"]);
    }

    #[test]
    fn escape_ends_the_search_and_clears_it() {
        let (mut page, _, mut runtime) = page();
        let keys = [KeyCode::Char('/'), KeyCode::Char('w'), KeyCode::Esc];
        press(&mut page, &mut runtime, &keys);
        assert_eq!((page.picker.query.as_str(), page.searching), ("", false));
    }

    #[test]
    fn q_ends_the_server_but_is_typed_while_searching() {
        let (mut page, calls, mut runtime) = page();
        press(&mut page, &mut runtime, &[KeyCode::Char('q')]);
        assert_eq!(calls.calls(), [["kill-server"]]);
        let (mut page, calls, mut runtime) = self::page();
        press(
            &mut page,
            &mut runtime,
            &[KeyCode::Char('/'), KeyCode::Char('q')],
        );
        assert!(!calls.ran(&["kill-server"]));
        assert_eq!(page.picker.query, "q");
    }

    #[test]
    fn letters_outside_a_search_and_ctrl_keys_do_nothing() {
        let (mut page, calls, mut runtime) = page();
        press(&mut page, &mut runtime, &[KeyCode::Char('w')]);
        for c in ['c', 'q'] {
            let key = KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
            page.handle(Msg::Key(key), NOW, &mut runtime);
        }
        assert_eq!(page.picker.query, "");
        // Never closes itself, nor its server, on Ctrl+C or Ctrl+Q
        assert_eq!(calls.calls(), Vec::<Vec<String>>::new());
    }

    #[test]
    fn escape_outside_a_search_clears_the_query() {
        let (mut page, _, mut runtime) = page();
        let keys = [KeyCode::Char('/'), KeyCode::Char('w'), KeyCode::Enter];
        press(&mut page, &mut runtime, &keys);
        assert_eq!(page.picker.query, "w");
        press(&mut page, &mut runtime, &[KeyCode::Esc]);
        assert_eq!(page.picker.query, "");
    }

    #[test]
    fn a_key_typed_while_hidden_shows_the_page() {
        let (mut page, _, mut runtime) = page();
        page.shell.hide(&mut runtime);
        let key = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(page.handle(Msg::Key(key), NOW, &mut runtime), Step::Draw);
        assert!(page.shell.schedule.visible);
        assert_eq!(page.picker.cursor, 1);
    }

    #[test]
    fn a_page_sent_away_reads_nothing_and_never_wakes() {
        let (mut page, calls, mut runtime) = page();
        let dir = tempfile::TempDir::new().unwrap();
        let mut log = LogOnce::new("landing");
        assert!(page.shell.watches.watch(&mut runtime, dir.path(), &mut log));
        page.shell.schedule.labels = vec![0.0];
        page.shell.schedule.dirty = true;
        let f11 = KeyEvent::new(KeyCode::F(11), KeyModifiers::NONE);
        assert_eq!(page.handle(Msg::Key(f11), NOW, &mut runtime), Step::Wait);
        assert_eq!(page.shell.schedule.next_wake(NOW), None);
        assert!(
            page.shell.watches.watch(&mut runtime, dir.path(), &mut log),
            "unwatched"
        );
        assert_eq!(calls.calls(), Vec::<Vec<String>>::new());
    }

    #[test]
    fn a_hidden_page_drops_changes_on_disk() {
        let (mut page, _, mut runtime) = page();
        page.shell.hide(&mut runtime);
        let changed = Msg::Changed(PathBuf::from("/run/cst/s1.json"));
        assert_eq!(page.handle(changed, NOW, &mut runtime), Step::Wait);
        assert!(!page.shell.schedule.visible && !page.shell.schedule.dirty);
    }

    #[test]
    fn headless_runs_are_not_open_but_not_offered_either() {
        let record = |id: &str, headless| Record {
            id: id.to_owned(),
            headless,
            ..Record::default()
        };
        let (opened, live) = open_sessions(&[record("a", false), record("p", true)]);
        assert_eq!(opened, 1);
        assert_eq!(live, HashSet::from(["a".to_owned(), "p".to_owned()]));
    }

    #[test]
    fn labels_are_resets_and_the_minute() {
        let stats = Stats {
            limits: BTreeMap::from([(
                "five_hour".to_owned(),
                Quota {
                    pct: 10.0,
                    resets_at: NOW + 3600.0,
                },
            )]),
            ..Stats::default()
        };
        let got = labels(&stats);
        assert_eq!(got, [0.0, NOW + 3600.0]);
    }

    #[test]
    fn ages_are_the_folders_and_their_sessions() {
        let (mut page, _, _) = page();
        assert_eq!(ages(&mut page.picker), [NOW, NOW - 60.0, NOW - 9.0]);
    }

    #[test]
    fn ages_add_the_sessions_found_on_show_only() {
        let (mut page, _, mut runtime) = page();
        let mut sessions = linkedin_sessions(20, "/w/cv");
        sessions.push(Searchable::new(
            "o".into(),
            "Other".into(),
            "/w/cv".into(),
            NOW - 5.0,
            false,
            true,
            &[],
            None,
        ));
        page.picker.set_sessions(sessions);
        assert_eq!(ages(&mut page.picker).len(), 3);
        search(&mut page, &mut runtime, "linkedin");
        // 22 lines of list: the tab row, 15 sessions of one line, then a blank line and the
        // detail box
        draw(&mut page, 32);
        let got = ages(&mut page.picker);
        // The folders, then the first 15 of the 20 found; the session not found is not there
        assert_eq!(got.len(), 3 + 15);
        assert!(!got.contains(&(NOW - 5.0)), "{got:?}");
    }

    #[test]
    fn a_written_index_fills_the_replies() {
        let (t, _, mut page, _, mut runtime) = home_page();
        let (config, state) = (t.path().join("config"), t.path().join("state"));
        std::fs::create_dir_all(&config).unwrap();
        std::fs::create_dir_all(&state).unwrap();
        let project = t.path().join("projects");
        let line = serde_json::json!({
            "sessionId": "s9", "project": project, "timestamp": 1000, "display": "first"
        });
        std::fs::write(config.join("history.jsonl"), format!("{line}\n")).unwrap();
        page.scan = Scan::in_dir(Titles::new(false), config.clone());
        page.shell.history = HistoryReader::with_dirs(false, config.clone(), state.clone());
        page.shell.usage = Reader::in_dir(t.path().join("journal"));
        page.records = Box::new(|_| Vec::new());
        page.index = ReplyIndex::new(state.clone());
        page.shell.stale.history = true;
        page.reload(NOW);
        // The build found no transcript: no index yet
        page.index.wait();
        assert!(page.picker.indexing);
        let found = |page: &Landing| crate::ui::search::hits(page.picker.sessions(), "zebracorn");
        assert!(found(&page).hits.is_empty());
        let cwd = project.to_string_lossy();
        let transcript = transcript_path_in(&config, "s9", &cwd);
        std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        let reply = serde_json::json!({"type": "assistant", "message": {"content": [
            {"type": "text", "text": "a zebracorn"}]}});
        std::fs::write(&transcript, format!("{reply}\n")).unwrap();
        let mut replies = Replies::default();
        replies.refresh(&[("s9".to_owned(), transcript)]);
        replies.save(&state).unwrap();
        page.handle(Msg::Changed(state.join(REPLIES)), NOW, &mut runtime);
        page.reload(NOW);
        assert!(!page.picker.indexing);
        let hits = found(&page).hits;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].sources, [false, false, true]);
    }
}
