//! The folder list's keys: the key presses it takes, those that end a panel, and opening the
//! row picked.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::core::paths;
use crate::term::tmux::Runner;
use crate::ui::picker;

/// Whether a key ends a panel: Ctrl+C or Ctrl+Q.
pub fn quits(key: &KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c' | 'q'))
}

/// The key the folder list takes for a key press, if any: arrows, Enter, Backspace, Ctrl+n,
/// Ctrl+o and Ctrl+r for the entries, Tab and Shift+Tab for the search's tabs, and a character
/// typed with no modifier but Shift.
pub fn picker_key(key: &KeyEvent) -> Option<picker::Key> {
    let ctrl = key.modifiers == KeyModifiers::CONTROL;
    Some(match key.code {
        KeyCode::Char('n') if ctrl => picker::Key::Entry(picker::Root::New),
        KeyCode::Char('o') if ctrl => picker::Key::Entry(picker::Root::Open),
        KeyCode::Char('r') if ctrl => picker::Key::Recent,
        KeyCode::Tab => picker::Key::Tab,
        KeyCode::BackTab => picker::Key::BackTab,
        KeyCode::Up => picker::Key::Up,
        KeyCode::Down => picker::Key::Down,
        KeyCode::Left => picker::Key::Left,
        KeyCode::Right => picker::Key::Right,
        KeyCode::Enter => picker::Key::Enter,
        KeyCode::Backspace => picker::Key::Backspace,
        KeyCode::Char(c) if (key.modifiers - KeyModifiers::SHIFT).is_empty() => {
            picker::Key::Char(c)
        }
        _ => return None,
    })
}

/// What a key did to the folder list as [`browse`] takes it.
#[derive(Debug, PartialEq)]
pub enum Browsed {
    /// The key did nothing.
    Ignored,
    /// The list may have changed.
    Changed,
    /// Enter picked a row to open; the search, if any, ended.
    Open(picker::Row),
    /// `q`, out of a search.
    Quit,
    /// Esc with no search to end or clear.
    Cancel,
}

/// Takes a key pressed in the folder list, as the landing page and the Alt+n panel do.
///
/// Searching, Esc ends the search and clears it, and keys other than Enter go to the folder
/// list. Enter opens a disk folder of Open another folder or a create row at once; on a folder
/// of New folder it picks the parent and the search goes on, its text cleared for the name; on
/// an entry it closes it (the recent entry, it opens or closes) and the search goes on; on a
/// folder, a session or a typed path it opens it; with nothing selected it ends the search.
/// Ctrl+r ends the search and opens the recent entry.
/// Otherwise `/` starts a search, `n`, `o` and `r` open or close New folder, Open another
/// folder and the recent entry, `q` quits, Esc clears text left typed or cancels, Backspace
/// with nothing typed does in a tree or the recent entry what ← does, and the arrows, Enter
/// and the entries' Ctrl keys go to the list.
///
/// # Arguments
/// * `picker`: the folder list.
/// * `searching`: whether characters type into the search; `/` sets it and leaving clears it.
/// * `key`: the key pressed.
pub fn browse(picker: &mut picker::Picker, searching: &mut bool, key: &KeyEvent) -> Browsed {
    if key.code == KeyCode::Esc {
        if !*searching && picker.query.is_empty() {
            return Browsed::Cancel;
        }
        end_search(picker, searching);
        return Browsed::Changed;
    }
    let Some(typed) = picker_key(key) else {
        return Browsed::Ignored;
    };
    if *searching {
        if typed == picker::Key::Enter {
            return enter_searching(picker, searching);
        }
        if typed == picker::Key::Recent && picker.has_recent() {
            // The list clears the text and opens the entry, which shows only while nothing is
            // typed: the search ends with it, and so does its walk
            *searching = false;
            picker.key(typed);
            picker.forget_walks();
        } else {
            picker.key(typed);
        }
        return Browsed::Changed;
    }
    match typed {
        picker::Key::Char('/') => *searching = true,
        picker::Key::Char('n') => {
            picker.key(picker::Key::Entry(picker::Root::New));
        }
        picker::Key::Char('o') => {
            picker.key(picker::Key::Entry(picker::Root::Open));
        }
        picker::Key::Char('r') => {
            picker.key(picker::Key::Recent);
        }
        picker::Key::Char('q') => return Browsed::Quit,
        // With nothing typed, Backspace in a tree or the recent entry does what Left does
        picker::Key::Backspace if picker.query.is_empty() && on_tree(picker) => {
            picker.key(typed);
        }
        picker::Key::Char(_) | picker::Key::Backspace => return Browsed::Ignored,
        _ => {
            if let Some(row) = picker.key(typed) {
                return Browsed::Open(row);
            }
        }
    }
    Browsed::Changed
}

/// Whether the selected row is an entry, a folder of its tree, or a session of the recent
/// entry.
fn on_tree(picker: &mut picker::Picker) -> bool {
    use picker::Row;
    matches!(
        picker.selected(),
        Some(Row::Root { .. } | Row::Dir { .. } | Row::RecentEntry | Row::Recent { .. })
    )
}

/// Enter while searching: see [`browse`].
fn enter_searching(picker: &mut picker::Picker, searching: &mut bool) -> Browsed {
    use picker::{Root, Row};
    match picker.selected() {
        Some(
            Row::Root { .. }
            | Row::RecentEntry
            | Row::Dir {
                root: Root::New, ..
            },
        ) => {
            picker.key(picker::Key::Enter);
        }
        Some(
            row @ (Row::Dir {
                root: Root::Open, ..
            }
            | Row::Create { .. }
            | Row::Hit { .. }
            | Row::Recent { .. }),
        ) => {
            end_search(picker, searching);
            return Browsed::Open(row);
        }
        // A folder, one of its sessions or a typed path opens, as the list opens it
        _ => {
            if let Some(row) = picker.key(picker::Key::Enter) {
                end_search(picker, searching);
                return Browsed::Open(row);
            }
            // Nothing to open: the text stays, filtering the list; the walk read for it does not
            *searching = false;
            picker.forget_walks();
        }
    }
    Browsed::Changed
}

/// Ends the search and clears it, with what it searched below and the walk it read.
fn end_search(picker: &mut picker::Picker, searching: &mut bool) {
    *searching = false;
    picker.end_search();
    picker.forget_walks();
}

/// Runs `new-window` for a row of the folder list: resume its session, or start one.
///
/// A create row's folder, and any missing parent, is created first, as is the folder of a
/// session, found or under the recent entry, that was deleted since; when that fails, the
/// failure goes to the error log and nothing starts.
pub fn open(tmux: &dyn Runner, row: &picker::Row) {
    open_with(tmux, row, &paths::process_env);
}

/// [`open`], logging to the state directory `env` names.
fn open_with(tmux: &dyn Runner, row: &picker::Row, env: paths::Lookup<'_>) {
    if let picker::Row::Create { path, .. }
    | picker::Row::Hit { path, .. }
    | picker::Row::Recent { path, .. } = row
    {
        if let Err(e) = std::fs::create_dir_all(path) {
            paths::log_error_with(env, &format_args!("cannot create {path}: {e}"));
            return;
        }
    }
    let Some(command) = picker::command(row) else {
        return;
    };
    let mut args = vec!["new-window"];
    args.extend(command.iter().map(String::as_str));
    tmux.run(&args);
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::core::paths::ERROR_LOG;
    use crate::term::tmux::fake::FakeTmux;
    use crate::ui::picker::keys::{open, open_with, picker_key, quits};
    use crate::ui::picker::{Key, Root, Row};
    use crate::ui::search::{Hit, Source};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn ctrl_c_and_ctrl_q_quit() {
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        assert!(quits(&ctrl('c')) && quits(&ctrl('q')));
        assert!(!quits(&key(KeyCode::Char('q'))) && !quits(&ctrl('x')));
    }

    #[test]
    fn keys_map_to_the_folder_list() {
        assert_eq!(picker_key(&key(KeyCode::Up)), Some(Key::Up));
        assert_eq!(picker_key(&key(KeyCode::Down)), Some(Key::Down));
        assert_eq!(picker_key(&key(KeyCode::Left)), Some(Key::Left));
        assert_eq!(picker_key(&key(KeyCode::Right)), Some(Key::Right));
        assert_eq!(picker_key(&key(KeyCode::Enter)), Some(Key::Enter));
        assert_eq!(picker_key(&key(KeyCode::Backspace)), Some(Key::Backspace));
        assert_eq!(picker_key(&key(KeyCode::Char('/'))), Some(Key::Char('/')));
        let shifted = KeyEvent::new(KeyCode::Char('W'), KeyModifiers::SHIFT);
        assert_eq!(picker_key(&shifted), Some(Key::Char('W')));
        let ctrl = KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL);
        let alt = KeyEvent::new(KeyCode::Char('w'), KeyModifiers::ALT);
        assert_eq!((picker_key(&ctrl), picker_key(&alt)), (None, None));
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        assert_eq!(picker_key(&ctrl('n')), Some(Key::Entry(Root::New)));
        assert_eq!(picker_key(&ctrl('o')), Some(Key::Entry(Root::Open)));
        assert_eq!(picker_key(&ctrl('r')), Some(Key::Recent));
        assert_eq!(picker_key(&key(KeyCode::Tab)), Some(Key::Tab));
        let back = KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT);
        assert_eq!(picker_key(&back), Some(Key::BackTab));
        assert_eq!(picker_key(&key(KeyCode::Esc)), None);
    }

    /// A row that creates the folder `path`, then starts a session in it.
    fn create_row(path: &std::path::Path) -> Row {
        Row::Create {
            root: Root::New,
            path: path.to_string_lossy().into_owned(),
            label: String::new(),
        }
    }

    /// A session found in the folder `path`, whose id is `id`.
    fn hit_row(path: &std::path::Path) -> Row {
        Row::Hit {
            hit: Hit {
                index: 0,
                sources: [true; 3],
                best: Some(Source::Title),
            },
            path: path.to_string_lossy().into_owned(),
            id: "id".into(),
            more_below: false,
        }
    }

    #[test]
    fn open_creates_the_folder_then_starts_there() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("Documents/Meu-Projeto");
        let tmux = FakeTmux::silent();
        open(&tmux, &create_row(&path));
        assert!(path.is_dir());
        let want = ["new-window", "-c", &path.to_string_lossy(), "claude"];
        assert_eq!(tmux.calls(), [want.map(str::to_owned).to_vec()]);
    }

    #[test]
    fn open_logs_and_starts_nothing_when_create_fails() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("x");
        std::fs::write(&path, "").unwrap();
        let state = t.path().join("state");
        let env = |key: &str| (key == "CST_STATE_DIR").then(|| state.clone().into_os_string());
        let tmux = FakeTmux::silent();
        open_with(&tmux, &create_row(&path), &env);
        assert!(tmux.calls().is_empty());
        let log = std::fs::read_to_string(state.join(ERROR_LOG)).unwrap();
        assert!(log.contains(&*path.to_string_lossy()), "{log}");
    }

    #[test]
    fn a_hit_in_a_deleted_folder_creates_it_and_resumes() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("gone/Projeto");
        let tmux = FakeTmux::silent();
        open(&tmux, &hit_row(&path));
        assert!(path.is_dir());
        let want = [
            "new-window",
            "-c",
            &path.to_string_lossy(),
            "claude --resume id",
        ];
        assert_eq!(tmux.calls(), [want.map(str::to_owned).to_vec()]);
    }

    #[test]
    fn a_recent_session_whose_folder_went_away_since_creates_it_and_resumes() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("gone/Projeto");
        let row = Row::Recent {
            index: 0,
            path: path.to_string_lossy().into_owned(),
            id: "id".into(),
            end: true,
            more_below: false,
        };
        let tmux = FakeTmux::silent();
        open(&tmux, &row);
        assert!(path.is_dir());
        let want = [
            "new-window",
            "-c",
            &path.to_string_lossy(),
            "claude --resume id",
        ];
        assert_eq!(tmux.calls(), [want.map(str::to_owned).to_vec()]);
    }

    #[test]
    fn a_hit_logs_and_starts_nothing_when_its_folder_cannot_be_made() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("x");
        std::fs::write(&path, "").unwrap();
        let state = t.path().join("state");
        let env = |key: &str| (key == "CST_STATE_DIR").then(|| state.clone().into_os_string());
        let tmux = FakeTmux::silent();
        open_with(&tmux, &hit_row(&path), &env);
        assert!(tmux.calls().is_empty());
        let log = std::fs::read_to_string(state.join(ERROR_LOG)).unwrap();
        assert!(log.contains(&*path.to_string_lossy()), "{log}");
    }
}
