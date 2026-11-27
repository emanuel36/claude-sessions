# Search by Source Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Search sessions by title, the owner's prompts and Claude's replies, with folded,
word-start matching, and a tab per source that shows why each session matched.

**Architecture:** A folding and matching module (`src/ui/fold.rs`) sits under the search
(`src/ui/search.rs`), which reports, per session, which sources hold every word. Claude's
replies come from an incremental index on disk (`src/claude/replies.rs`) that a background
thread refreshes; the landing page and the Alt+n panel watch its file and reload. The picker
draws a tab row, a coloured dot and an excerpt line per hit.

**Tech Stack:** Rust 2021, ratatui 0.29, crossterm 0.28, serde_json, memchr (already
dependencies). No new crate.

**Spec:** `docs/superpowers/specs/2026-11-27-search-sources-design.md`

## Global Constraints

- 100-column lines; `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test` green after every task.
- Absolute `crate::` imports; Google-style docstrings on non-trivial public APIs; comments say
  why, not what.
- Typing stays under 16 ms a key on the owner's history, replies included.
- Tab row copy: `All N · Title N · You N · Claude N`, `Tab ⇥` at its right; `indexing…` in the
  Claude tab while the first build runs; `No exact match · close matches` over the tabs when
  only close matches show.
- Plural rule: final `s`, `es`, and `ões`→`ão`, nothing else. Typos: 1 letter for words of 5+,
  2 for 8+, only when nothing matches exactly. Join only `-` and `_`, never dots or spaces.
- Never use or kill the tmux servers `-L claude` or `-L cst-new` in a manual check.

## Review Focus

1. **A transcript rewritten shorter** (compaction, `/clear` into the same file): the index must
   read it again from the start, not keep stale text or read past its end. Test in Task 3.
2. **A huge reply line** (a multi-MB pasted block in one JSON line): extraction must not stall
   the UI; it runs on the background thread, and the matcher stays under budget. Test in Task 2
   (20 MB corpus timing) and Task 3 (a 5 MB line).
3. **The index file missing, corrupt or from another version:** search works on title and
   prompts, the index is rebuilt; no panic. Test in Task 3.
4. **Characters whose lowercase is longer** (`İ`, `ẞ`): folding keeps one char per char so
   excerpt offsets line up; no slice panics on multibyte text. Test in Task 1.
5. **Tab pressed on a tab with no session, or after the query changes:** Tab skips empty tabs;
   typing returns to All; the cursor stays on a row that exists. Test in Task 5.

---

### Task 1: Folding and word matching

**Files:**
- Create: `src/ui/fold.rs`
- Modify: `src/ui/mod.rs` (add `pub mod fold;`)

**Interfaces:**
- Produces:
  - `pub fn fold(text: &str) -> String`: lowercase, Latin diacritics removed; maps **each char
    to exactly one char** (so char offsets of the original and the folded text line up).
    Covers Latin-1 Supplement and Latin Extended-A by a table (no crate); other chars:
    `to_lowercase()`'s first char.
  - `pub struct Query { words: Vec<Word> }` with `pub fn parse(text: &str) -> Query` (folds,
    drops `-` and `_`, splits on whitespace) and `pub fn is_blank(&self) -> bool`.
  - `pub fn find(text: &str, word: &Word, from: usize) -> Option<(usize, usize)>`: byte range
    in the folded `text` of the next match at or after `from`. A match starts at a word start
    (text start, or the previous char is not alphanumeric) and may run across `-`/`_` inside a
    compound (`govehicle` matches `go-vehicle`, the range covering `go-vehicle`). A word also
    matches its plural variants: the query word without a final `s`, without a final `es`, and
    with a final `oes` turned into `ao`.
  - `pub fn find_close(text: &str, word: &Word, from: usize) -> Option<(usize, usize)>`: as
    `find`, accepting edit distance 1 for words of 5+ chars and 2 for 8+, against whole words
    of the text.

- [ ] **Step 1: Write the failing tests** in `src/ui/fold.rs`:
  - `fold_strips_accents_and_case`: `fold("Débito TÉCNICO ação") == "debito tecnico acao"`.
  - `fold_keeps_one_char_per_char`: for `"İẞçÕ"`, `fold(s).chars().count() == s.chars().count()`.
  - `a_word_matches_at_word_starts_only`: `find("versao", w("sao"), 0) == None`;
    `find("sao paulo", w("sao"), 0) == Some((0, 3))`; `find("rapido api", w("api"), 0)` hits
    at 7.
  - `hyphen_and_underscore_join`: `find("o go-vehicle publica", w("govehicle"), 0) ==
    Some((2, 12))`; `find("go_vehicle", w("govehicle"), 0).is_some()`;
    `find("go-vehicle", w("vehicle"), 0).is_some()`; `find("go vehicle", w("govehicle"), 0) ==
    None`; `find("a gente", w("agente"), 0) == None`.
  - `plurals_match_the_singular`: `eventos`→`evento`, `atrasos`→`atraso`, `notificacoes`
    →`notificacao` all `is_some()`; `find("command", w("commits"), 0) == None`.
  - `close_matches_need_long_words`: `find_close("vehicle", w("vechicle"), 0).is_some()`;
    `find_close("essa", w("esse"), 0) == None` (4 letters); `find_close("workaround",
    w("workaroud"), 0).is_some()`.
  where `w(s)` is `Query::parse(s)`'s only word.

- [ ] **Step 2: Run** `cargo test --lib fold` — expect compile failure (module missing).

- [ ] **Step 3: Implement** `fold`, `Query::parse`, `find`, `find_close` in `src/ui/fold.rs`.
  `find` finds candidates with `memchr::memmem` on the word's first char run and checks the
  start boundary and the `-`/`_` skips at each candidate; `find_close` walks whole words.

- [ ] **Step 4: Run** `cargo test --lib fold` — expect PASS.

- [ ] **Step 5: Commit** `feat(search): fold text and match word starts`.

### Task 2: Per-source search, close matches and excerpts

**Files:**
- Modify: `src/ui/search.rs`, `src/ui/folders.rs:104-134` (build `Searchable` with replies),
  `src/ui/picker.rs` (`found()` and `Row::Hit` carry the new `Hit`), callers of
  `Searchable::new` in tests.

**Interfaces:**
- Consumes: Task 1's `fold`, `Query`, `find`, `find_close`.
- Produces:
  - `pub enum Source { Title, You, Claude }` (in that order of preference).
  - `Searchable::new(id, title, path, last, gone, own_title, prompts: &[String], replies:
    Option<Rc<str>>)`: keeps folded copies of the title, the prompts (joined by `\n`, the first
    prompt left out when it is the title) and the replies; `replies` is the raw reply text,
    `None` while unindexed.
  - `pub struct Hit { pub index: usize, pub sources: [bool; 3], pub best: Option<Source> }`:
    `sources[s]` when every query word occurs in source `s` alone; `best` the first such
    source, `None` when the words are spread over sources (the hollow dot).
  - `pub struct Found { pub hits: Vec<Hit>, pub close: bool }` and `pub fn hits(sessions:
    &[Searchable], query: &str) -> Found`: every session whose sources together hold every
    word, newest first; when none, the same with `find_close`, `close: true`.
  - `pub fn excerpt(session: &Searchable, source: Source, query: &str, width: usize) ->
    Option<Excerpt>` with `pub struct Excerpt { pub text: String, pub marks: Vec<(usize,
    usize)> }`: about `width` columns of the **original** text around the first match in that
    source, cut with `…` at either cut end, `marks` the byte ranges of matched words in
    `text`. `None` for `Source::Title` and for a source with no match. Computed only for rows on
    show.
  - `pub fn count(found: &Found, source: Option<Source>) -> usize` for the tab counts
    (`None` = All).

- [ ] **Step 1: Write the failing tests** in `src/ui/search.rs`:
  - `a_session_matches_by_each_source`: a session whose title holds `tablet`, prompts hold
    `tablet adb`, replies hold `adb tablet` → for `"tablet adb"`, `sources == [false, true,
    true]`, `best == Some(Source::You)`.
  - `words_spread_over_sources_show_with_no_best`: title `tablet`, replies `adb` → found, `best
    == None`, all `sources` false.
  - `close_matches_only_when_nothing_matches`: `"vechicle"` against a session with `vehicle`
    → `Found { close: true, .. }` with one hit; `"vehicle"` → `close: false`.
  - `the_excerpt_shows_the_original_text_around_the_match`: replies `"…o horário sai
    atrasado em até 40 s…"`, query `"atrasado"` → `text` contains `atrasado`, the mark covers
    exactly `atrasado` in `text`, `text` starts or ends with `…` when cut.
  - `typing_stays_fast_on_a_big_history` (`#[ignore]` is not allowed; keep it under 1 s of test
    time): 1 900 sessions with 20 MB of generated replies, 50 queries of 1–3 words typed letter
    by letter; assert the slowest `hits` call < 16 ms in release and < 160 ms in debug
    (`cfg!(debug_assertions)`).

- [ ] **Step 2: Run** `cargo test --lib search` — expect failures.

- [ ] **Step 3: Implement** the new `Searchable`, `Hit`, `Found`, `hits`, `excerpt`, `count`.
  Count nothing per hit beyond the source flags; `Rc<str>` for replies so reloads do not copy
  them. Update `folders.rs` to pass `None` for now and fix the picker and draw code to the new
  `Hit` shape while keeping today's two-block display (Task 5 replaces it).

- [ ] **Step 4: Run** the full `cargo test` — expect PASS.

- [ ] **Step 5: Commit** `feat(search): match by source with close matches`.

### Task 3: Claude's replies index

**Files:**
- Create: `src/claude/replies.rs`
- Modify: `src/claude/mod.rs` (add `pub mod replies;`)

**Interfaces:**
- Consumes: `crate::core::growing::{FileId, Position}` for incremental reads;
  `crate::claude::transcript::transcript_path_in`; `crate::core::paths::{state_dir,
  write_atomic}`.
- Produces:
  - `pub const REPLIES: &str = "replies.json";` in the state folder.
  - `pub struct Replies` with `pub fn load(dir: &Path) -> Replies` (missing, corrupt or another
    version's file → empty), `pub fn refresh(&mut self, sessions: &[(String, PathBuf)]) ->
    bool` (reads new bytes of each transcript; true when anything changed), `pub fn save(&self,
    dir: &Path) -> io::Result<()>` (atomic), `pub fn text(&self, id: &str) -> Option<Rc<str>>`.
  - Stored per session: transcript `FileId`, byte offset read, raw reply text (text parts of
    `"type":"assistant"` lines, joined by `\n`; no tool_use, tool_result, thinking, or
    `isMeta`).
  - `pub fn spawn_refresh(dir: PathBuf, sessions: Vec<(String, PathBuf)>) ->
    std::thread::JoinHandle<()>`: load, refresh, save if changed.

- [ ] **Step 1: Write the failing tests** in `src/claude/replies.rs`, on temp folders:
  - `only_assistant_text_is_kept`: a transcript with a user line, an assistant line with a
    `text` part and a `tool_use` part, a `thinking` part and an `isMeta` line → `text(id)`
    holds only the assistant text.
  - `a_refresh_reads_only_new_bytes`: append a line after a refresh → the new text is added
    and the old kept once; a second refresh with no change returns `false`.
  - `a_shorter_or_replaced_transcript_is_read_again`: truncate and rewrite the file → the text
    is the new content only.
  - `a_missing_or_corrupt_index_starts_empty`: write garbage to `replies.json` → `load` gives
    an empty index and `refresh` rebuilds it.
  - `a_huge_line_is_read`: one assistant line of 5 MB → its text is kept, the test runs under
    2 s in debug.

- [ ] **Step 2: Run** `cargo test --lib replies` — expect failures.

- [ ] **Step 3: Implement** `Replies`. Skip lines cheaply with `memchr::memmem` on `"text"`
  and `"assistant"` before parsing (measured 3.7× faster); read only up to the last complete
  line.

- [ ] **Step 4: Run** `cargo test --lib replies` — expect PASS.

- [ ] **Step 5: Commit** `feat(replies): index Claude's replies incrementally`.

### Task 4: Wire the index into the landing page and the panel

**Files:**
- Modify: `src/ui/folders.rs` (`Scan` takes a `&Replies` to fill `Searchable`'s replies),
  `src/ui/pane.rs:277-287` (`folders`), `src/ui/landing_app.rs` (reload, watch),
  `src/ui/panel_app.rs` (`folders`, watch), `src/ui/picker.rs` (`indexing: bool`).

**Interfaces:**
- Consumes: Task 3's `Replies`, `spawn_refresh`, `REPLIES`; Task 2's `Searchable::new`.
- Produces: `Picker::indexing: bool` (true until the first index is read), used by Task 5.

- [ ] **Step 1: Write the failing tests:**
  - in `landing_app.rs`: `a_written_index_fills_the_replies` — write a `replies.json` for a
    known session into the watched state folder, deliver the `Msg::Changed` for it → that
    session's search finds a word only its replies hold.
  - in `panel_app.rs`: `the_panel_searches_replies_from_the_stored_index` — with a stored
    index, `folders(now)`'s sessions carry replies; with none, `picker.indexing` is true.

- [ ] **Step 2: Run** the two tests — expect failures.

- [ ] **Step 3: Implement:** both panes load `replies.json` when they read the sessions, start
  `spawn_refresh` with the sessions' transcript paths once per reload of the history (never two
  at a time: keep the handle and skip while it runs), and watch the state folder so the new
  file triggers a reload. The landing page keeps its current reload cadence.

- [ ] **Step 4: Run** `cargo test` — expect PASS. Manually, in a private tmux server, open
  `cst new --pick`, type a word only a reply holds, and see it found within a few seconds.

- [ ] **Step 5: Commit** `feat(search): read Claude's replies in the search`.

### Task 5: The tab row, dots and excerpts

**Files:**
- Modify: `src/ui/picker.rs` (`tab: Option<Source>`, `Key::Tab`, `Key::BackTab`, row heights),
  `src/ui/picker/keys.rs` (Tab, Shift+Tab/BackTab), `src/ui/picker/draw.rs` (tab row, rows,
  excerpts), `src/ui/landing.rs`, `src/ui/landing_app.rs` (Tab while searching), goldens under
  `tests/golden/`.

**Interfaces:**
- Consumes: Task 2's `Found`, `Hit`, `Source`, `excerpt`, `count`; Task 4's
  `Picker::indexing`.
- Produces: the final screen.

- [ ] **Step 1: Write the failing tests** in `src/ui/picker/draw.rs` and `src/ui/picker.rs`:
  - `the_tab_row_counts_each_source`: query matching 2 by title, 3 by you, 4 by Claude, 5 in
    all → the line reads `All 5 · Title 2 · You 3 · Claude 4` with `Tab ⇥` at its right.
  - `tab_moves_through_non_empty_tabs`: with `Title 0`, Tab from All goes to You, BackTab
    from You goes to All; a char typed returns to All.
  - `all_shows_a_dot_per_row_and_a_hollow_one_for_spread_words`.
  - `a_row_has_an_excerpt_line_but_for_title_matches`, marks bold in the highlight colour.
  - `while_indexing_the_claude_tab_says_so`: `Claude indexing…`.
  - `only_close_matches_say_so`: the grey line `No exact match · close matches` over the tabs.
  - `results_fill_the_room_two_lines_each`: in a 24-line panel, as many hits as fit are shown.
- [ ] **Step 2: Run** them — expect failures.
- [ ] **Step 3: Implement.** Colours: title green, you blue, Claude the CLAUDE orange; the
  highlight bold in yellow (not orange). Excerpt ~70 columns, indented under the title, from
  the tab's source; in All from `best`, or for a hollow dot from the source holding most words.
  A tab with no session is faint. The
  two-block headers ("By title", "In prompts") are removed.
- [ ] **Step 4: Run** `cargo test`; regenerate goldens with `UPDATE_GOLDENS=1 cargo test --test
  golden` and check the diff is only the new search screens.
- [ ] **Step 5: Manual check** in a private tmux server with the real history: `tablet adb`,
  `debito atraso eventos`, `govehicle`, `vechicle`; capture each.
- [ ] **Step 6: Commit** `feat(search): show why each session matched`.

### Task 6: Docs

**Files:** Modify `README.md` (features table: search in titles, prompts and Claude's
replies; keys table: Tab / Shift+Tab while searching).

- [ ] **Step 1:** Update the two tables; keep the README's user-facing tone.
- [ ] **Step 2: Commit** `docs(readme): search by source`.
