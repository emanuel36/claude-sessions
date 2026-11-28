//! The Alt+n panel, `cst new --pick`: the folder list that starts a session, in the popup tmux
//! opens for Alt+n.
//!
//! It draws its search line first, then reads the history, which takes a moment when long. Its
//! keys are the landing page's: `/` starts a search, `n`, `o` and `r` open the entries. It ends
//! on `q`, Esc out of a search, Ctrl+C or Ctrl+Q, and once Enter opened a window. It reads
//! Claude's replies from their index, refreshes the index in the background and reads it again
//! once rewritten.

use std::collections::HashSet;
use std::path::Path;

use anyhow::Context;
use ratatui::widgets::Paragraph;

use crate::claude::history::HistoryReader;
use crate::claude::hook;
use crate::claude::transcript::Titles;
use crate::core::paths;
use crate::core::state::unix_now;
use crate::term::tmux::{Cli, Runner};
use crate::ui::folders::{ReplyIndex, Scan};
use crate::ui::pane::{self, App, LogOnce, Step};
use crate::ui::picker::keys::{browse, open, quits, Browsed};
use crate::ui::picker::{self, Picker};
use crate::ui::runtime::{Msg, Runtime, Schedule, Screen};
use crate::ui::usage::Reader;

/// Runs the panel in the terminal this process runs in, until the user leaves it.
///
/// # Errors
///
/// Fails when the terminal or the event loop cannot be set up.
pub fn main_panel() -> anyhow::Result<()> {
    let mut runtime = Runtime::start().context("cannot start the event loop")?;
    let mut screen = Screen::enter().context("cannot set the terminal up")?;
    let mut app = Panel::new(Box::new(Cli::default()), Picker::default());
    app.scan = Scan::new(Titles::new(true));
    app.index = ReplyIndex::new(paths::state_dir());
    // Reading the history takes a moment on a long one: the search line comes first
    app.update(unix_now(), &mut runtime, &mut screen);
    let now = unix_now();
    let mut history = HistoryReader::new(true);
    history.load();
    let live = hook::live_sessions(now).into_iter().map(|r| r.id).collect();
    // Before the refresh starts, so its rewrite is not missed
    if let Some(dir) = app.index.dir() {
        // A failed watch only means the replies come with the next panel
        let _ = runtime.watch(dir);
    }
    app.load(&history, &mut Reader::new(), live, now);
    app.update(unix_now(), &mut runtime, &mut screen);
    pane::run(&mut app, &mut runtime, &mut screen);
    Ok(())
}

/// The panel: the folder list, and the server it opens windows in.
struct Panel {
    tmux: Box<dyn Runner>,
    picker: Picker,
    /// Whether the user is typing a search.
    searching: bool,
    /// The history's sessions, kept to search Claude's replies once their index is rewritten.
    scan: Scan,
    /// The sessions open now, not offered to resume.
    live: HashSet<String>,
    /// Claude's replies, for the search; reads and builds nothing until given a folder.
    index: ReplyIndex,
    /// Wakes the panel by itself only to blink the search cursor.
    schedule: Schedule,
    draw_error: LogOnce,
}

impl Panel {
    fn new(tmux: Box<dyn Runner>, picker: Picker) -> Self {
        Panel {
            tmux,
            picker,
            searching: false,
            scan: Scan::new(Titles::new(false)),
            live: HashSet::new(),
            index: ReplyIndex::default(),
            // The popup is on screen while it runs; the search cursor blinks once a search starts
            schedule: Schedule {
                visible: true,
                ..Schedule::default()
            },
            draw_error: LogOnce::new("new"),
        }
    }

    /// Lists the folders of `history` that still exist, last used first, and the sessions to
    /// search, none of those in `live`; `usage` adds up their spend at `now`. Starts a refresh
    /// of the replies' index, which the panel reads again once it is rewritten.
    fn load(
        &mut self,
        history: &HistoryReader,
        usage: &mut Reader,
        live: HashSet<String>,
        now: f64,
    ) {
        let totals = usage.totals(history.sessions(), history.generation(), now);
        self.live = live;
        self.index.read();
        let (folders, sessions) = pane::folders(
            history,
            &mut self.scan,
            &self.index,
            &totals.per_session,
            &self.live,
        );
        self.picker.folders = folders;
        self.picker.set_sessions(sessions);
        self.picker.indexing = self.index.indexing();
        self.index.refresh(self.scan.transcripts());
    }

    /// Reads the replies' index again after a change at `path`; returns whether the sessions
    /// searched changed.
    fn changed(&mut self, path: &Path) -> bool {
        if !self.index.changed(path) || !self.index.read() {
            return false;
        }
        // The sessions found may change order under the cursor, so it follows its row
        let before = self.picker.selected();
        self.picker
            .set_sessions(self.scan.searchable(&self.live, &self.index));
        self.picker.indexing = self.index.indexing();
        self.picker.follow(before);
        true
    }

    /// What a message does to the panel.
    fn step(&mut self, msg: Msg) -> Step {
        match msg {
            Msg::Key(key) if quits(&key) => Step::Quit,
            Msg::Key(key) => match browse(&mut self.picker, &mut self.searching, &key) {
                Browsed::Ignored => Step::Wait,
                Browsed::Changed => Step::Draw,
                Browsed::Open(row) => {
                    open(self.tmux.as_ref(), &row);
                    Step::Quit
                }
                Browsed::Quit | Browsed::Cancel => Step::Quit,
            },
            Msg::Resize => Step::Draw,
            Msg::Changed(path) if self.changed(&path) => Step::Draw,
            // Clicks do nothing
            Msg::Mouse(_) | Msg::Changed(_) => Step::Wait,
        }
    }
}

impl App for Panel {
    fn schedule(&self) -> &Schedule {
        &self.schedule
    }

    fn handle(&mut self, msg: Msg, now: f64, _runtime: &mut Runtime) -> Step {
        let step = self.step(msg);
        if step == Step::Draw {
            // Typing keeps the cursor lit, as a terminal does; it blinks only while searching
            self.schedule.blink = self.searching.then_some(now);
        }
        step
    }
    fn update(&mut self, now: f64, _runtime: &mut Runtime, screen: &mut Screen) {
        self.picker.cursor_lit = self.schedule.cursor_lit(now);
        let drawn = screen.draw(|frame| {
            let area = frame.area();
            let lines = picker::screen(
                &mut self.picker,
                self.searching,
                now,
                area.width,
                area.height,
            );
            frame.render_widget(Paragraph::new(lines), area);
        });
        if let Err(e) = drawn {
            self.draw_error.log(&format_args!("cannot draw: {e}"));
        }
    }
}

#[cfg(test)]
mod tests {

    use std::collections::HashSet;

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::claude::history::HistoryReader;
    use crate::claude::replies::Replies;
    use crate::claude::transcript::{transcript_path_in, Titles};
    use crate::term::tmux::fake::FakeTmux;
    use crate::ui::folders::{ReplyIndex, Scan};
    use crate::ui::pane::{App, Step};
    use crate::ui::panel_app::Panel;
    use crate::ui::picker::{Folder, Picker, Root, Row, Session};
    use crate::ui::runtime::{Msg, Runtime};
    use crate::ui::search::{self, Searchable};
    use crate::ui::usage::Reader;

    const NOW: f64 = 1_700_000_000.0;

    fn session(id: &str, title: &str, last: f64) -> Session {
        Session {
            id: id.into(),
            title: title.into(),
            last,
            cost: None,
        }
    }

    fn folders() -> Vec<Folder> {
        vec![
            Folder {
                path: "/w/api".into(),
                name: "api".into(),
                last: NOW,
                count: 5,
                spend: 0.0,
                sessions: vec![session("s1", "fix it", NOW - 60.0), session("s2", "x", 0.0)],
            },
            Folder {
                path: "/w/web".into(),
                name: "web".into(),
                last: NOW - 9.0,
                count: 2,
                spend: 0.0,
                sessions: Vec::new(),
            },
        ]
    }

    /// A panel over two folders, `/w/api` and `/w/web` being the only folders on disk; the
    /// steps of its last key and its tmux calls.
    fn drive(codes: &[KeyCode]) -> (Panel, Vec<Step>, FakeTmux) {
        let keys: Vec<KeyEvent> = codes
            .iter()
            .map(|&code| KeyEvent::new(code, KeyModifiers::NONE))
            .collect();
        drive_keys(&keys)
    }

    /// [`drive`] with keys that may carry modifiers.
    fn drive_keys(keys: &[KeyEvent]) -> (Panel, Vec<Step>, FakeTmux) {
        let calls = FakeTmux::silent();
        let mut picker = Picker::new(Box::new(|p| p == "/w/api" || p == "/w/web"));
        picker.folders = folders();
        let mut panel = Panel::new(Box::new(calls.clone()), picker);
        let mut runtime = Runtime::headless().unwrap();
        let steps = keys
            .iter()
            .map(|&key| panel.handle(Msg::Key(key), NOW, &mut runtime))
            .collect();
        (panel, steps, calls)
    }

    const DOWN: KeyCode = KeyCode::Down;

    fn chars(text: &str) -> Vec<KeyCode> {
        text.chars().map(KeyCode::Char).collect()
    }

    #[test]
    fn enter_on_a_folder_starts_a_session_there() {
        let (_, steps, calls) = drive(&[DOWN, KeyCode::Enter]);
        assert_eq!(calls.calls(), [["new-window", "-c", "/w/web", "claude"]]);
        assert_eq!(steps, [Step::Draw, Step::Quit]);
    }

    #[test]
    fn right_opens_the_sessions_and_enter_resumes_one() {
        let (_, _, calls) = drive(&[KeyCode::Right, DOWN, KeyCode::Enter]);
        assert_eq!(
            calls.calls(),
            [["new-window", "-c", "/w/api", "claude --resume s1"]]
        );
    }

    #[test]
    fn left_from_a_session_goes_back_to_its_folder_and_closes_it() {
        let keys = [KeyCode::Right, DOWN, DOWN, KeyCode::Left];
        let (panel, _, _) = drive(&keys);
        assert_eq!(panel.picker.cursor, 0);
        assert!(panel.picker.expanded.is_empty());
    }

    #[test]
    fn a_typed_path_opens_there() {
        let mut keys = chars("//w/api");
        keys.push(KeyCode::Enter);
        let (_, _, calls) = drive(&keys);
        assert_eq!(calls.calls(), [["new-window", "-c", "/w/api", "claude"]]);
    }

    #[test]
    fn a_typed_path_stays_selected_and_opens_no_folder() {
        let mut keys = chars("//w/api");
        keys.extend([KeyCode::Down, KeyCode::Right, KeyCode::Down, KeyCode::Left]);
        let (mut panel, _, _) = drive(&keys);
        assert!(matches!(panel.picker.selected(), Some(Row::Path { .. })));
        assert!(panel.picker.expanded.is_empty());
    }

    #[test]
    fn ctrl_n_and_ctrl_o_open_and_close_the_entries() {
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        for (c, root) in [('n', Root::New), ('o', Root::Open)] {
            let (mut panel, steps, _) = drive_keys(&[ctrl(c)]);
            assert_eq!(steps, [Step::Draw]);
            assert_eq!(panel.picker.open, vec![root]);
            let row = panel.picker.selected().unwrap();
            assert!(matches!(row, Row::Root { root: r, .. } if r == root));
            let (panel, _, _) = drive_keys(&[ctrl(c), ctrl(c)]);
            assert!(panel.picker.open.is_empty());
        }
    }

    #[test]
    fn ctrl_r_opens_the_recent_sessions_and_enter_resumes_one() {
        let calls = FakeTmux::silent();
        let mut picker = Picker::new(Box::new(|_| false));
        picker.folders = folders();
        let t = tempfile::tempdir().unwrap();
        let web = t.path().to_string_lossy().into_owned();
        let session = |id: &str, path: &str, last| {
            let (id, path) = (id.to_owned(), path.to_owned());
            Searchable::new(id, "t".into(), path, last, false, true, &[], None)
        };
        picker.set_sessions(vec![
            session("old", "/w/api", NOW - 99.0),
            session("new", &web, NOW),
        ]);
        let mut panel = Panel::new(Box::new(calls.clone()), picker);
        let mut runtime = Runtime::headless().unwrap();
        let keys = [
            KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL),
            KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        ];
        let steps: Vec<Step> = (keys.iter())
            .map(|&key| panel.handle(Msg::Key(key), NOW, &mut runtime))
            .collect();
        assert_eq!(steps, [Step::Draw, Step::Draw, Step::Quit]);
        assert_eq!(
            calls.calls(),
            [["new-window", "-c", web.as_str(), "claude --resume new"]]
        );
    }

    #[test]
    fn the_panel_opens_out_of_a_search_and_plain_n_and_o_open_the_entries() {
        let (panel, steps, _) = drive(&[KeyCode::Char('n')]);
        assert_eq!(steps, [Step::Draw]);
        assert_eq!(panel.picker.open, vec![Root::New]);
        let (panel, _, _) = drive(&[KeyCode::Char('o')]);
        assert_eq!(panel.picker.open, vec![Root::Open]);
        assert!(panel.picker.query.is_empty());
    }

    #[test]
    fn slash_starts_a_search_where_n_and_o_filter() {
        let (panel, _, _) = drive(&chars("/no"));
        assert!(panel.searching);
        assert_eq!(panel.picker.query, "no");
        assert!(panel.picker.open.is_empty());
    }

    #[test]
    fn escape_ends_a_search_then_closes() {
        let (panel, steps, _) = drive(&[KeyCode::Char('/'), KeyCode::Char('a'), KeyCode::Esc]);
        assert_eq!(steps.last(), Some(&Step::Draw));
        assert!(!panel.searching && panel.picker.query.is_empty());
        let (_, steps, calls) = drive(&[KeyCode::Esc]);
        assert_eq!(steps, [Step::Quit]);
        assert_eq!(calls.calls(), Vec::<Vec<String>>::new());
    }

    #[test]
    fn q_closes_out_of_a_search_and_types_in_one() {
        let (_, steps, _) = drive(&[KeyCode::Char('q')]);
        assert_eq!(steps, [Step::Quit]);
        let (panel, steps, _) = drive(&chars("/q"));
        assert_eq!(steps.last(), Some(&Step::Draw));
        assert_eq!(panel.picker.query, "q");
    }

    #[test]
    fn ctrl_c_and_ctrl_q_close_without_starting_anything() {
        for c in ['c', 'q'] {
            let (mut panel, _, calls) = drive(&[]);
            let key = KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
            let mut runtime = Runtime::headless().unwrap();
            assert_eq!(panel.handle(Msg::Key(key), NOW, &mut runtime), Step::Quit);
            assert_eq!(calls.calls(), Vec::<Vec<String>>::new());
        }
    }

    #[test]
    fn enter_with_nothing_listed_stays() {
        let mut keys = chars("/zzz");
        keys.push(KeyCode::Enter);
        let (_, steps, calls) = drive(&keys);
        assert_eq!(steps.last(), Some(&Step::Draw));
        assert_eq!(calls.calls(), Vec::<Vec<String>>::new());
    }

    #[test]
    fn a_resize_redraws() {
        let (mut panel, _, _) = drive(&[]);
        let mut runtime = Runtime::headless().unwrap();
        assert_eq!(panel.handle(Msg::Resize, NOW, &mut runtime), Step::Draw);
    }

    #[test]
    fn the_panel_searches_replies_from_the_stored_index() {
        let t = tempfile::tempdir().unwrap();
        let (config, state) = (t.path().join("config"), t.path().join("state"));
        let project = t.path().join("api");
        for dir in [&config, &state, &project] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let line = serde_json::json!({
            "sessionId": "s9", "project": project, "timestamp": 1000, "display": "first"
        });
        std::fs::write(config.join("history.jsonl"), format!("{line}\n")).unwrap();
        let load = || {
            let picker = Picker::new(Box::new(|_| false));
            let mut panel = Panel::new(Box::new(FakeTmux::silent()), picker);
            panel.scan = Scan::in_dir(Titles::new(false), config.clone());
            panel.index = ReplyIndex::new(state.clone());
            let mut history = HistoryReader::with_dirs(false, config.clone(), state.clone());
            history.load();
            let mut usage = Reader::in_dir(t.path().join("journal"));
            panel.load(&history, &mut usage, HashSet::new(), NOW);
            panel.index.wait();
            panel
        };
        let found = |panel: &Panel| search::hits(panel.picker.sessions(), "zebracorn").hits;
        // No index stored
        let panel = load();
        assert!(panel.picker.indexing);
        assert_eq!(panel.picker.sessions().len(), 1);
        assert!(found(&panel).is_empty());
        let transcript = transcript_path_in(&config, "s9", &project.to_string_lossy());
        std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        let reply = serde_json::json!({"type": "assistant", "message": {"content": [
            {"type": "text", "text": "a zebracorn"}]}});
        std::fs::write(&transcript, format!("{reply}\n")).unwrap();
        let mut replies = Replies::default();
        replies.refresh(&[("s9".to_owned(), transcript)]);
        replies.save(&state).unwrap();
        let panel = load();
        assert!(!panel.picker.indexing);
        let hits = found(&panel);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].sources, [false, false, true]);
    }
}
