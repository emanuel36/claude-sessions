//! How the picker draws: its list, the search box and what the keys do.

use std::collections::BTreeSet;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::ui::line::{cell_len, cells, ljust, push, rjust, styled, truncate, width_of};
use crate::ui::picker::{Folder, Picker, Root, Row};
use crate::ui::search::{self, Hit, Searchable, Source};
use crate::ui::words::{
    self, BLUE, CLAUDE, FAINT, GREEN, INACTIVE, INK, PERMISSION, RULE, SOFT, STRONG, SUBTLE,
    WARNING,
};

/// The cells a session's age takes.
const AGE_WIDTH: usize = 4;
/// The cells a session's cost takes: `$123.45`.
const SPEND_WIDTH: usize = 7;
/// Parts a row's columns, as the statistics part their figures.
const DOT: &str = " · ";
/// Marks the last line on show when the list goes on below it.
const MORE: char = '↓';
/// Marks the first line on show when the list was scrolled past lines above it.
const LESS: char = '↑';
/// Marks a list of one line with rows above and below it.
const BOTH: char = '↕';
/// The ground of the tab on show.
const TAB_GROUND: Color = Color::Indexed(237);
/// The words an excerpt matched: bold yellow, never read as Claude's orange.
const HIGHLIGHT: Style = WARNING.add_modifier(Modifier::BOLD);

/// The rule between two folders.
fn rule(width: usize) -> Line<'static> {
    let text = format!(" {}", "─".repeat(width.saturating_sub(1)));
    styled(&[(&text, RULE)])
}

/// A folder's two lines: name and last use, then its sessions and the week's spend.
fn folder_lines(
    folder: &Folder,
    expanded: &BTreeSet<String>,
    now: f64,
    width: usize,
) -> [Line<'static>; 2] {
    let arrow = if expanded.contains(&folder.path) {
        " ▾ "
    } else {
        " ▸ "
    };
    let age = format!("{} ago", words::age(folder.last, now));
    let age_cells = width_of(&age);
    let mut first = styled(&[(arrow, SOFT)]);
    let name = words::fit(&folder.name, width.saturating_sub(4 + age_cells));
    push(&mut first, name, STRONG);
    let gap = width.saturating_sub(cell_len(&first) + age_cells);
    push(&mut first, " ".repeat(gap), INK);
    push(&mut first, age, SOFT);
    let plural = if folder.count == 1 { "" } else { "s" };
    let spend = if folder.spend == 0.0 {
        String::new()
    } else {
        format!(" · {} 7d", words::money(Some(folder.spend)))
    };
    let second = format!("   {} session{plural}{spend}", folder.count);
    [first, styled(&[(&second, SOFT)])]
}

/// One of a folder's last sessions: its title, when it was used and what it cost.
///
/// # Arguments
/// * `folder`: the session's folder.
/// * `index`: the session's index in its folder's sessions; one past them draws an empty line.
/// * `end`: whether it is the last of its folder on show.
/// * `now`: current time as a Unix timestamp.
/// * `width`: columns available.
fn session_line(folder: &Folder, index: usize, end: bool, now: f64, width: usize) -> Line<'static> {
    let Some(session) = folder.sessions.get(index) else {
        return Line::default();
    };
    // The closing branch only under the folder's very last session: more may scroll into view
    let branch = if index + 1 == folder.sessions.len() {
        "└ ".to_owned()
    } else if end {
        format!("{MORE} ")
    } else {
        "├ ".to_owned()
    };
    let mut line = styled(&[("     ", INK), (&branch, FAINT)]);
    let money = words::money(session.cost);
    let cost = if money.is_empty() { "–" } else { &money };
    let title = width.saturating_sub(cell_len(&line) + 2 * width_of(DOT) + AGE_WIDTH + SPEND_WIDTH);
    let title = ljust(&words::fit(&session.title, title), title);
    push(&mut line, title, INK);
    push(&mut line, DOT, FAINT);
    push(
        &mut line,
        rjust(&words::age(session.last, now), AGE_WIDTH),
        SOFT,
    );
    push(&mut line, DOT, FAINT);
    push(&mut line, rjust(cost, SPEND_WIDTH), SOFT);
    line
}

/// A source's colour: the title green, the owner's prompts blue, Claude's replies orange.
fn source_style(source: Source) -> Style {
    match source {
        Source::Title => GREEN,
        Source::You => BLUE,
        Source::Claude => CLAUDE,
    }
}

/// A line saying something of the list as a whole, in grey: that the sessions found are close
/// matches only, that nothing matches, or that no folder is listed yet.
fn note_line(text: &str) -> Line<'static> {
    styled(&[(&format!("   {text}"), INACTIVE)])
}

/// The tabs over the sessions found, `All 5 · Title 2 · Prompts 3 · Replies 4`, each source's
/// name in its colour and `Tab` against the right edge when it fits. The tab on show is bold on a
/// grey ground; one with no session is faint. While Claude's replies are not indexed yet, their
/// tab says so in place of its count.
fn tab_line(picker: &Picker, width: usize) -> Line<'static> {
    let found = picker.found_all();
    let on = picker.tab();
    let mut line = styled(&[("  ", INK)]);
    let tabs = [
        (None, "All"),
        (Some(Source::Title), "Title"),
        (Some(Source::You), "Prompts"),
        (Some(Source::Claude), "Replies"),
    ];
    for (n, (tab, name)) in tabs.into_iter().enumerate() {
        if n > 0 {
            push(&mut line, "·", FAINT);
        }
        let count = search::count(&found, tab);
        let what = if tab == Some(Source::Claude) && picker.indexing {
            "indexing…".to_owned()
        } else {
            count.to_string()
        };
        let (name_style, count_style) = match (tab == on, count) {
            (true, _) => {
                let ground = Style::new().bg(TAB_GROUND);
                let name = tab.map_or(STRONG, |s| source_style(s).add_modifier(Modifier::BOLD));
                (name.patch(ground), INACTIVE.patch(ground))
            }
            (false, 0) => (SUBTLE, SUBTLE),
            (false, _) => (tab.map_or(INK, source_style), FAINT),
        };
        push(&mut line, " ", name_style);
        push(&mut line, name, name_style);
        push(&mut line, format!(" {what} "), count_style);
    }
    let hint = "Tab";
    if cell_len(&line) + 2 + width_of(hint) <= width {
        let gap = width - cell_len(&line) - width_of(hint);
        push(&mut line, " ".repeat(gap), INK);
        push(&mut line, hint, FAINT);
    }
    cut(line, width)
}

/// Pushes `text` in `style`, the chars inside the char ranges `marks` in `mark`.
fn push_marked(
    line: &mut Line<'static>,
    text: &str,
    marks: &[(usize, usize)],
    style: Style,
    mark: Style,
) {
    for (n, c) in text.chars().enumerate() {
        let marked = c != '…' && marks.iter().any(|&(s, e)| s <= n && n < e);
        let style = if marked { mark } else { style };
        match line.spans.last_mut() {
            Some(span) if span.style == style => span.content.to_mut().push(c),
            _ => line.spans.push(Span::styled(c.to_string(), style)),
        }
    }
}

/// The columns a session found gives its folder's name, by the list's width.
fn folder_width(width: usize) -> usize {
    (width / 4).clamp(12, 16)
}

/// The source a session found's context is shown from: the tab's; in All the prompts or
/// Claude's replies when they hold every word, else the best source, or for words spread over
/// sources the one holding the most.
fn shown_source(session: &Searchable, hit: &Hit, picker: &Picker) -> Source {
    let close = picker.found_all().close;
    // The title shows whole: a source the title is not is shown when it holds the words
    let other = [Source::You, Source::Claude]
        .into_iter()
        .find(|s| hit.sources[s.index()]);
    picker
        .tab()
        .or(other)
        .or(hit.best)
        .unwrap_or_else(|| search::richest(session, &picker.query, close))
}

/// A session found by the search on one line: a mark in the colour of the tab's source, else
/// of the best source holding every word (hollow and grey for words spread over sources), its
/// title with the matched words marked, its folder's name in a dim column, struck through when
/// the folder is gone, and its age against the right edge. The selected one's context shows in
/// the detail box below.
///
/// # Arguments
/// * `session`: the session found.
/// * `hit`: the sources that matched it.
/// * `picker`: the tab on show and the text typed.
/// * `more_below`: whether it is the last on show with more found below, marked before it.
/// * `now`: current time as a Unix timestamp.
/// * `width`: columns available.
fn hit_lines(
    session: &Searchable,
    hit: &Hit,
    picker: &Picker,
    more_below: bool,
    now: f64,
    width: usize,
) -> Vec<Line<'static>> {
    let close = picker.found_all().close;
    let (mark, mark_style) = match picker.tab().or(hit.best) {
        None => ("○ ", INACTIVE),
        Some(source) => ("● ", source_style(source)),
    };
    let lead = if more_below {
        format!("{MORE} ")
    } else {
        "  ".to_owned()
    };
    let lead = styled(&[(&lead, FAINT), (mark, mark_style)]);
    let marks = search::title_marks(session, &picker.query, close);
    vec![columns_line(lead, session, &marks, now, width)]
}

/// The lines of text the detail box holds in a list of `room` lines.
fn detail_rows(room: usize) -> usize {
    if room >= 24 {
        4
    } else {
        3
    }
}

/// The lines the detail box under the sessions found takes, its borders included, in a list
/// of `room` lines.
fn detail_height(room: usize) -> usize {
    detail_rows(room) + 2
}

/// The lines the detail box takes under the sessions found in a list of `room` lines, with the
/// blank line over it; none when the list is too short to hold it above the `over` lines over
/// the sessions found and two of them.
pub fn detail_space(room: usize, over: usize) -> usize {
    let height = detail_height(room);
    if room > height + over + 2 {
        height + 1
    } else {
        0
    }
}

/// Splits `text` into lines of `width` cells at most, as byte ranges: at whitespace, a newline
/// always ending a line, the whitespace at a break left out. A word longer than a line is cut
/// between its chars, a char wider than the whole line alone on one.
fn wrap(text: &str, width: usize) -> Vec<(usize, usize)> {
    let mut lines = Vec::new();
    if width == 0 {
        return lines;
    }
    // The line being filled, as a byte range, and the cells it takes
    let mut line: Option<(usize, usize)> = None;
    let mut used = 0;
    let mut word_end = 0;
    for (start, end) in word_ranges(text) {
        let gap = &text[word_end..start];
        word_end = end;
        let word = width_of(&text[start..end]);
        if let Some((from, to)) = line.take() {
            let joined = used + width_of(gap) + word;
            if !gap.contains('\n') && joined <= width {
                line = Some((from, end));
                used = joined;
                continue;
            }
            lines.push((from, to));
        }
        // On a line of its own, cut where it overflows
        let mut at = start;
        loop {
            let (cut, cells_used) = fitting(text, at, end, width);
            if cut == end {
                line = Some((at, end));
                used = cells_used;
                break;
            }
            lines.push((at, cut));
            at = cut;
        }
    }
    lines.extend(line);
    lines
}

/// The byte ranges of the runs of non-whitespace chars of `text`.
fn word_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for (at, c) in text.char_indices() {
        match (c.is_whitespace(), start) {
            (true, Some(from)) => {
                out.push((from, at));
                start = None;
            }
            (false, None) => start = Some(at),
            _ => {}
        }
    }
    if let Some(from) = start {
        out.push((from, text.len()));
    }
    out
}

/// Where the chars of `text` from the byte `start` stop fitting in `width` cells, before the
/// byte `end`, and the cells they take; one char at least, however wide.
fn fitting(text: &str, start: usize, end: usize, width: usize) -> (usize, usize) {
    let mut used = 0;
    for (at, c) in text[start..end].char_indices() {
        if at > 0 && used + cells(c) > width {
            return (start + at, used);
        }
        used += cells(c);
    }
    (end, used)
}

/// The detail box of the selected session found: a rounded box named after the source it
/// shows, holding a few wrapped lines of that source around the match, the matched words
/// marked. A session matched by its title alone shows the title, then how its prompts open.
///
/// # Arguments
/// * `session`: the selected session.
/// * `hit`: the sources that matched it.
/// * `picker`: the tab on show and the text typed.
/// * `rows`: the lines of text the box holds.
/// * `width`: columns the box takes, its borders included.
fn detail_lines(
    session: &Searchable,
    hit: &Hit,
    picker: &Picker,
    rows: usize,
    width: usize,
) -> Vec<Line<'static>> {
    let close = picker.found_all().close;
    let source = shown_source(session, hit, picker);
    let inner = width.saturating_sub(4);
    let name = match source {
        Source::Title => "Title",
        Source::You => "Prompts",
        Source::Claude => "Replies",
    };
    let mut top = styled(&[
        ("╭─ ", RULE),
        (name, source_style(source).add_modifier(Modifier::BOLD)),
        (" ", RULE),
    ]);
    let used = 3 + width_of(name) + 1 + 1;
    push(&mut top, "─".repeat(width.saturating_sub(used)), RULE);
    push(&mut top, "╮", RULE);
    // Each text line as spans, then boxed
    let mut body: Vec<Line<'static>> = Vec::new();
    // Some room is lost to wrapping at words: ask for a little less than the box holds
    let budget = (inner * rows).saturating_sub(rows * inner / 6);
    match search::excerpt(session, source, &picker.query, budget, close) {
        Some(excerpt) => {
            for (start, end) in wrap(&excerpt.text, inner) {
                let mut line = Line::default();
                let text = &excerpt.text[start..end];
                // Marks as char ranges of this line
                let marks: Vec<(usize, usize)> = excerpt
                    .marks
                    .iter()
                    .filter(|&&(s, e)| e > start && s < end)
                    .map(|&(s, e)| {
                        let s = s.max(start);
                        let e = e.min(end);
                        (
                            text[..s - start].chars().count(),
                            text[..e - start].chars().count(),
                        )
                    })
                    .collect();
                push_marked(&mut line, text, &marks, INK, HIGHLIGHT);
                body.push(line);
            }
        }
        None => {
            let mut line = Line::default();
            let title = words::fit(&session.title, inner);
            let marks = search::title_marks(session, &picker.query, close);
            push_marked(&mut line, &title, &marks, INK, HIGHLIGHT);
            body.push(line);
            let opening = search::opening(session, inner * rows.saturating_sub(1) - inner / 3);
            if let Some(opening) = opening {
                for (start, end) in wrap(&opening, inner) {
                    body.push(styled(&[(&opening[start..end], SOFT)]));
                }
            }
        }
    }
    if body.len() > rows {
        body.truncate(rows);
        if let Some(last) = body.last_mut() {
            if cell_len(last) + 1 > inner {
                truncate(last, inner.saturating_sub(1));
            }
            push(last, "…", FAINT);
        }
    }
    let mut out = vec![top];
    for n in 0..rows {
        let mut line = styled(&[("│ ", RULE)]);
        if let Some(text) = body.get(n) {
            line.spans.extend(text.spans.iter().cloned());
        }
        let gap = width.saturating_sub(cell_len(&line) + 1);
        push(&mut line, " ".repeat(gap), INK);
        push(&mut line, "│", RULE);
        out.push(line);
    }
    out.push(styled(&[(
        &format!("╰{}╯", "─".repeat(width.saturating_sub(2))),
        RULE,
    )]));
    out
}

/// The recent entry: a grey arrow and its name in bold, as a folder's first line starts.
fn recent_entry_line(open: bool, width: usize) -> Line<'static> {
    let arrow = if open { " ▾ " } else { " ▸ " };
    let line = styled(&[(arrow, SOFT), ("Recent sessions", STRONG)]);
    cut(line, width)
}

/// One of the latest sessions under the recent entry: a branch, its title, its folder's name in
/// a dim column and its age against the right edge, the columns those of a session found. The
/// last on show, with more listed below, starts with the mark that more lie below, as a
/// folder's sessions do.
///
/// # Arguments
/// * `session`: the session.
/// * `end`: whether it is the last on show.
/// * `more_below`: whether more are listed below it.
/// * `now`: current time as a Unix timestamp.
/// * `width`: columns available.
fn recent_line(
    session: &Searchable,
    end: bool,
    more_below: bool,
    now: f64,
    width: usize,
) -> Line<'static> {
    let branch = if more_below {
        format!("{MORE} ")
    } else if end {
        "└ ".to_owned()
    } else {
        "├ ".to_owned()
    };
    let lead = styled(&[("     ", INK), (&branch, FAINT)]);
    columns_line(lead, session, &[], now, width)
}

/// A session of any folder on one line after `lead`: its title, the chars in the char ranges
/// `marks` highlighted, its folder's name in a dim column, struck through when the folder is
/// gone, and its age against the right edge. The folder's column starts at the same cell
/// whatever the lead, so the sessions found and the recent ones line up.
fn columns_line(
    lead: Line<'static>,
    session: &Searchable,
    marks: &[(usize, usize)],
    now: f64,
    width: usize,
) -> Line<'static> {
    let mut line = lead;
    let folder_cells = folder_width(width);
    let dots = 2 * width_of(DOT);
    let title_cells = width.saturating_sub(cell_len(&line) + dots + folder_cells + AGE_WIDTH);
    let title = words::fit(&session.title, title_cells);
    push_marked(&mut line, &title, marks, INK, HIGHLIGHT);
    push(&mut line, " ".repeat(title_cells - width_of(&title)), INK);
    push(&mut line, DOT, FAINT);
    let folder = words::fit(&session.name, folder_cells);
    let folder_style = if session.gone {
        FAINT.add_modifier(Modifier::CROSSED_OUT)
    } else {
        FAINT
    };
    push(&mut line, folder.clone(), folder_style);
    push(&mut line, " ".repeat(folder_cells - width_of(&folder)), INK);
    push(&mut line, DOT, FAINT);
    push(
        &mut line,
        rjust(&words::age(session.last, now), AGE_WIDTH),
        SOFT,
    );
    line
}

/// Cuts a line longer than `width` with a grey ellipsis.
fn cut(mut line: Line<'static>, width: usize) -> Line<'static> {
    if cell_len(&line) > width {
        truncate(&mut line, width.saturating_sub(1));
        push(&mut line, "…", FAINT);
    }
    line
}

/// An open entry to the disk: a grey arrow, a green `+` for a new folder, its name in bold and
/// its hint in grey.
fn root_line(root: Root, hint: &str, width: usize) -> Line<'static> {
    let mut line = styled(&[(" ▾ ", SOFT)]);
    let name = match root {
        Root::New => {
            push(&mut line, "+ ", GREEN);
            "New folder…"
        }
        Root::Open => "Open another folder…",
    };
    push(&mut line, name, STRONG);
    push(&mut line, "  ", INK);
    push(&mut line, hint, INACTIVE);
    cut(line, width)
}

/// A folder of an entry's tree, or a match of a search: its tree lines, then its name, a match's
/// parent folders in grey and the letters the search matched in Claude's orange.
///
/// # Arguments
/// * `branch`: the tree lines before the name.
/// * `label`: the folder's name, or a match's path below the folder searched.
/// * `hits`: the byte offsets in `label` of the characters the search matched.
/// * `width`: columns available.
fn dir_line(branch: &str, label: &str, hits: &[usize], width: usize) -> Line<'static> {
    let mut line = styled(&[("   ", INK), (branch, SUBTLE)]);
    // A match's label is its path below the folder searched: the name is after the last `/`
    let name_at = label.trim_end_matches('/').rfind('/').map_or(0, |i| i + 1);
    let room = width.saturating_sub(cell_len(&line));
    let fits = width_of(label) <= room;
    let mut used = 0;
    let mut spans: Vec<Span<'static>> = Vec::new();
    // Marks by byte offset, as the search gives them
    for (at, c) in label.char_indices() {
        if !fits && used + cells(c) > room.saturating_sub(1) {
            break;
        }
        used += cells(c);
        let style = if hits.contains(&at) {
            CLAUDE.add_modifier(Modifier::BOLD)
        } else if at < name_at || (c == '/' && at + 1 == label.len()) {
            INACTIVE
        } else {
            INK
        };
        match spans.last_mut() {
            Some(span) if span.style == style => span.content.to_mut().push(c),
            _ => spans.push(Span::styled(c.to_string(), style)),
        }
    }
    line.spans.extend(spans);
    if !fits {
        push(&mut line, "…", FAINT);
    }
    line
}

/// A folder to create, then start a session in, `label` its path from home.
fn create_line(label: &str, width: usize) -> Line<'static> {
    let text = format!("Create {label} and start");
    cut(styled(&[("   + ", GREEN), (&text, INK)]), width)
}

/// The folder's index in the folders, for a folder row or one of its sessions.
fn folder_of(row: &Row) -> Option<usize> {
    match row {
        Row::Folder { index, .. } | Row::Session { folder: index, .. } => Some(*index),
        _ => None,
    }
}

/// Whether a row heads the list: an entry to the disk or a row of its tree, or the recent entry
/// or one of its sessions. A rule parts them from the history.
fn heads(row: &Row) -> bool {
    row.root().is_some() || row.is_recent()
}

/// Every row's lines, with a rule under the entries and between folders, the tab row over the
/// sessions found, with a line over it when they are close matches only, and the row each
/// line belongs to. With `note` set, a last line says it: that nothing matches, or that no
/// folder is listed yet.
///
/// # Arguments
/// * `shown`: the rows from [`Picker::shown`].
/// * `picker`: the list: its folders, open folders and the sessions searched.
/// * `note`: what the last line says, if any.
/// * `now`: current time as a Unix timestamp.
/// * `width`: columns available.
fn row_lines(
    shown: &[Row],
    picker: &Picker,
    note: Option<&str>,
    now: f64,
    width: usize,
) -> (Vec<Line<'static>>, Vec<Option<usize>>) {
    let folders = &picker.folders;
    let mut lines = Vec::new();
    let mut owners = Vec::new();
    for (i, row) in shown.iter().enumerate() {
        let after_entries = i > 0 && heads(&shown[i - 1]) && !heads(row);
        if !lines.is_empty() && (matches!(row, Row::Folder { .. }) || after_entries) {
            lines.push(rule(width));
            owners.push(None);
        }
        let is_hit = |r: &Row| matches!(r, Row::Hit { .. });
        if is_hit(row) && (i == 0 || !is_hit(&shown[i - 1])) {
            if picker.found_all().close {
                lines.push(note_line("No exact match · close matches"));
                owners.push(None);
            }
            lines.push(tab_line(picker, width));
            owners.push(None);
        }
        let drawn: Vec<Line<'static>> = match row {
            Row::RecentEntry => vec![recent_entry_line(picker.recent_open, width)],
            Row::Recent {
                index,
                end,
                more_below,
                ..
            } => {
                let session = picker.sessions.get(*index);
                let line = |s| recent_line(s, *end, *more_below, now, width);
                vec![session.map_or_else(Line::default, line)]
            }
            Row::Path { path } => {
                let open = words::fit(&format!("Open {path}"), width.saturating_sub(5));
                vec![styled(&[("   + ", GREEN), (&open, INK)])]
            }
            Row::Root { root, hint } => vec![root_line(*root, hint, width)],
            Row::Dir {
                branch,
                label,
                hits,
                ..
            } => vec![dir_line(branch, label, hits, width)],
            Row::Create { label, .. } => vec![create_line(label, width)],
            Row::Session {
                folder, index, end, ..
            } => vec![folders.get(*folder).map_or_else(Line::default, |folder| {
                session_line(folder, *index, *end, now, width)
            })],
            Row::Hit {
                hit, more_below, ..
            } => match picker.sessions.get(hit.index) {
                Some(s) => hit_lines(s, hit, picker, *more_below, now, width),
                None => vec![Line::default()],
            },
            Row::Folder { index, .. } => match folders.get(*index) {
                Some(folder) => folder_lines(folder, &picker.expanded, now, width).into(),
                None => Vec::new(),
            },
        };
        owners.extend(std::iter::repeat_n(Some(i), drawn.len()));
        lines.extend(drawn);
    }
    if let Some(note) = note {
        if !lines.is_empty() {
            lines.push(rule(width));
            owners.push(None);
        }
        lines.push(note_line(note));
        owners.push(None);
    }
    (lines, owners)
}

/// The rows around the selected one, in `room` lines at most, after a gutter column that holds
/// a lavender pointer on the selected row's first line; the selected row's text is lavender too.
/// Elsewhere the gutter marks the first line on show with `↑` when lines above it were scrolled
/// past, and the last with `↓` when more lie below it.
///
/// # Arguments
/// * `picker`: the list: its folders, selected row, open folders and search.
/// * `shown`: the rows from [`Picker::shown`].
/// * `now`: current time as a Unix timestamp.
/// * `room`: lines available.
/// * `width`: columns available.
pub fn list_lines(
    picker: &Picker,
    shown: &[Row],
    now: f64,
    room: usize,
    width: usize,
) -> Vec<Line<'static>> {
    let cursor = picker.cursor;
    // The selected session found shows its context in a box at the bottom of the list
    if let Some(Row::Hit { hit, .. }) = shown.get(cursor) {
        if let Some(session) = picker.sessions.get(hit.index) {
            let space = detail_space(room, picker.found_over());
            if space > 0 {
                let mut out = list_body(picker, shown, now, room - space, width);
                // Right under the sessions found, a blank line between
                out.push(Line::default());
                let rows = detail_rows(room);
                let boxed = detail_lines(session, hit, picker, rows, width.saturating_sub(1));
                out.extend(boxed.into_iter().map(|mut l| {
                    l.spans.insert(0, Span::raw(" "));
                    l
                }));
                return out;
            }
        }
    }
    list_body(picker, shown, now, room, width)
}

/// The rows around the selected one, as [`list_lines`] draws them, without the detail box.
fn list_body(
    picker: &Picker,
    shown: &[Row],
    now: f64,
    room: usize,
    width: usize,
) -> Vec<Line<'static>> {
    let cursor = picker.cursor;
    let typed = !picker.query.trim().is_empty();
    // A match: a history row, or a folder or create row of a searched tree
    let found = shown.iter().any(|r| match r {
        Row::Root { .. } | Row::RecentEntry | Row::Recent { .. } => false,
        Row::Dir { root, .. } => picker.searched(*root).is_some(),
        _ => true,
    });
    let note = if typed && !found {
        Some("Nothing matches")
    } else if !typed && picker.folders.is_empty() {
        Some("No folders yet")
    } else {
        None
    };
    // The gutter takes a column of the width
    let (lines, owners) = row_lines(shown, picker, note, now, width.saturating_sub(1));
    let total = lines.len();
    let picked: Vec<usize> = owners
        .iter()
        .enumerate()
        .filter(|(_, owner)| **owner == Some(cursor))
        .map(|(n, _)| n)
        .collect();
    // An open folder brings its sessions on show along with it
    let folder = shown.get(cursor).and_then(folder_of);
    let block_end = owners
        .iter()
        .rposition(|owner| {
            owner
                .and_then(|i| folder_of(&shown[i]))
                .is_some_and(|f| Some(f) == folder)
        })
        .or(picked.last().copied());
    // Scrolls just enough to keep every line of the selected row, and of its folder's open
    // sessions where they fit, in view
    // The first session found keeps the lines over it in view: the tab row, and the line
    // saying the matches are close
    let first = picked.first().map(|&first| {
        if !matches!(shown.get(cursor), Some(Row::Hit { .. })) {
            return first;
        }
        let over = 1 + usize::from(picker.found_all().close);
        let headers = owners[..first].iter().rev().take(over);
        first - headers.take_while(|o| o.is_none()).count()
    });
    let top = match (first.as_ref(), block_end) {
        (Some(&first), Some(last)) => (last + 1)
            .saturating_sub(room)
            .min(total.saturating_sub(room))
            .min(first),
        _ => 0,
    };
    let end = total.min(top + room);
    let mut out = Vec::with_capacity(end.saturating_sub(top));
    for (n, mut line) in lines.into_iter().enumerate().take(end).skip(top) {
        // A session's branch, or a session found's lead, already marks its own more below
        let marked = || {
            let mut chars = line.spans.iter().flat_map(|s| s.content.chars());
            let lead = chars.next();
            lead == Some(MORE) || chars.nth(4) == Some(MORE)
        };
        let less = n == top && top > 0;
        let more = n + 1 == end && end < total && !marked();
        let mark = match (less, more) {
            // A list of one line, with rows above and below
            (true, true) => Some(BOTH),
            (true, false) => Some(LESS),
            (false, true) => Some(MORE),
            (false, false) => None,
        };
        // Claude Code's menus: the text in lavender, no bar; grey parts stay grey
        if picked.contains(&n) {
            for span in &mut line.spans {
                let text = !span.content.trim().is_empty();
                if text && matches!(span.style.fg, None | Some(Color::White)) {
                    span.style.fg = PERMISSION.fg;
                }
            }
        }
        let gutter = match mark {
            _ if picked.first() == Some(&n) => {
                Span::styled("❯", PERMISSION.add_modifier(Modifier::BOLD))
            }
            Some(mark) => Span::styled(mark.to_string(), FAINT),
            None => Span::raw(" "),
        };
        line.spans.insert(0, gutter);
        out.push(line);
    }
    out
}

/// What the search box shows while nothing is typed: with a tree open, it also offers to name a
/// new folder.
pub fn placeholder(picker: &Picker) -> &'static str {
    if picker.open.is_empty() {
        "Search folders and sessions…"
    } else {
        "Search folders, or type a new folder's name…"
    }
}

/// The search in a rounded box, as Claude Code's prompt: three lines of `width` columns.
///
/// # Arguments
/// * `query`: what the user typed; text too long for the box keeps its end.
/// * `placeholder`: what the box shows in grey while `query` is empty.
/// * `focused`: whether keys type into it, shown by a cursor.
/// * `width`: columns the box takes, its border included.
pub fn search_box(
    query: &str,
    placeholder: &str,
    focused: bool,
    lit: bool,
    width: usize,
) -> Vec<Line<'static>> {
    let inner = width.saturating_sub(2);
    // A blinking cursor keeps its cell while dark, so the text does not shift
    let cursor = match (focused, lit) {
        (false, _) => "",
        (true, true) => "_",
        (true, false) => " ",
    };
    let mut middle = styled(&[("│", SOFT), (" ❯ ", CLAUDE)]);
    // What the text may take: the borders, the prompt, the cursor and a space before the right
    // border take the rest
    let room = inner.saturating_sub(4 + width_of(cursor));
    if query.is_empty() {
        // A space parts the cursor from the placeholder
        let (cursor, room) = if focused {
            (format!("{cursor} "), room.saturating_sub(1))
        } else {
            (String::new(), room)
        };
        push(&mut middle, cursor, CLAUDE);
        push(&mut middle, words::fit(placeholder, room), INACTIVE);
    } else {
        let mut used = 0;
        let kept: Vec<char> = query
            .chars()
            .rev()
            .take_while(|&c| {
                used += cells(c);
                used <= room
            })
            .collect();
        push(&mut middle, kept.into_iter().rev().collect::<String>(), INK);
        push(&mut middle, cursor, CLAUDE);
    }
    let gap = (inner + 1).saturating_sub(cell_len(&middle));
    push(&mut middle, " ".repeat(gap), INK);
    push(&mut middle, "│", SOFT);
    let border = "─".repeat(inner);
    vec![
        styled(&[(&format!("╭{border}╮"), SOFT)]),
        middle,
        styled(&[(&format!("╰{border}╯"), SOFT)]),
    ]
}

/// The keys that open the entries wherever characters are typed into the search: New folder's,
/// Open another folder's, then the recent entry's.
pub const ENTRY_KEYS: [&str; 3] = ["Ctrl+n", "Ctrl+o", "Ctrl+r"];

/// What the keys of New folder, Open another folder and the recent entry do, as
/// `(key, what it does)`: open the entry, or close it while it is open.
///
/// They come last in the footer, where a narrow one loses them first; on a recent row the recent
/// entry's key comes first, so the row that names the entry tells its key. With no session to
/// list, the recent entry is left out, and so is its key.
///
/// # Arguments
/// * `keys`: the keys of New folder, Open another folder and the recent entry, in that order.
/// * `row`: the selected row, if any.
/// * `picker`: what is open.
pub fn entry_hints(
    keys: [&'static str; 3],
    row: Option<&Row>,
    picker: &Picker,
) -> Vec<(&'static str, &'static str)> {
    let does = |open: bool, opens, closes| if open { closes } else { opens };
    let opened = |root| picker.open.contains(&root);
    let recent = (
        keys[2],
        does(picker.recent_open, "show recent", "hide recent"),
    );
    let mut out = vec![
        (
            keys[0],
            does(opened(Root::New), "add a folder", "close New folder"),
        ),
        (
            keys[1],
            does(opened(Root::Open), "open a folder", "close Open folder"),
        ),
    ];
    if row.is_some_and(Row::is_recent) {
        out.insert(0, recent);
    } else if picker.has_recent() {
        out.push(recent);
    }
    out
}

/// What the keys do on the selected row, as `(key, what it does)`, ending with Esc. ← in a
/// tree is offered only while nothing is typed, as it does nothing then.
///
/// # Arguments
/// * `row`: the selected row, if any.
/// * `picker`: what is open and typed, to tell whether → opens or ← closes.
pub fn hints(row: Option<&Row>, picker: &Picker) -> Vec<(&'static str, &'static str)> {
    let left = picker.query.is_empty();
    let mut keys = match row {
        Some(r) => match r {
            Row::Root { .. } => vec![(if left { "Enter/←" } else { "Enter" }, "close")],
            Row::Dir {
                root: Root::New, ..
            } if left => vec![("Enter", "pick as parent"), ("←", "go back")],
            Row::Dir {
                root: Root::New, ..
            } => vec![("Enter", "pick as parent")],
            Row::Dir { root, path, .. } if picker.dirs.contains(&(*root, path.clone())) => {
                let mut keys = vec![("Enter", "start here")];
                keys.extend(left.then_some(("←", "close")));
                keys
            }
            Row::Dir { .. } => vec![("Enter", "start here"), ("→", "open")],
            Row::Create { .. } => vec![("Enter", "create and start")],
            Row::Folder { path, .. } if picker.expanded.contains(path) => {
                vec![("Enter", "start a session"), ("←", "hide sessions")]
            }
            Row::Folder { .. } => vec![("Enter", "start a session"), ("→", "show sessions")],
            Row::RecentEntry if picker.recent_open => vec![("Enter/←", "hide sessions")],
            Row::RecentEntry => vec![("Enter/→", "show sessions")],
            Row::Recent { .. } => vec![("Enter", "resume"), ("←", "hide sessions")],
            Row::Session { .. } | Row::Hit { .. } => vec![("Enter", "resume")],
            Row::Path { .. } => vec![("Enter", "start here")],
        },
        None => Vec::new(),
    };
    keys.push(("Esc", "cancel"));
    keys
}

/// Hints in Claude Code's form, `{key} to {does}` in grey joined by ` · `.
///
/// A line too long for `width` is cut with an ellipsis.
pub fn hints_line(keys: &[(&str, &str)], width: usize) -> Line<'static> {
    let mut lines = hints_lines(keys, width, 1);
    lines.pop().unwrap_or_default()
}

/// [`hints_line`] over up to `most` lines: a hint that does not fit on a line starts the next,
/// and the last line is cut with an ellipsis.
pub fn hints_lines(keys: &[(&str, &str)], width: usize, most: usize) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from(Span::raw(" "))];
    for (key, does) in keys {
        let hint = format!("{key} to {does}");
        let line = lines.last_mut().expect("one line at least");
        let first = cell_len(line) == 1;
        let fits = cell_len(line) + 3 + width_of(&hint) <= width;
        if !first && !fits && lines.len() < most {
            lines.push(Line::from(Span::raw(" ")));
        } else if !first {
            push(lines.last_mut().expect("one line at least"), " · ", SUBTLE);
        }
        push(lines.last_mut().expect("one line at least"), hint, INACTIVE);
    }
    lines.into_iter().map(|line| cut(line, width)).collect()
}

/// The lines the Alt+n panel's keys take at its foot.
const PANEL_KEYS: usize = 2;

/// The Alt+n panel as `height` lines of `width` columns: the search box, a blank line, the list
/// and what the keys do: on the selected row, Esc, `/` out of a search, then the entries' keys,
/// over two lines.
///
/// # Arguments
/// * `picker`: the folder list and what the user did in it.
/// * `searching`: whether characters type into the search, so the entries take Ctrl+n, Ctrl+o
///   and Ctrl+r rather than `n`, `o` and `r`.
/// * `now`: current time as a Unix timestamp.
/// * `width`, `height`: the panel's size.
pub fn screen(
    picker: &mut Picker,
    searching: bool,
    now: f64,
    width: u16,
    height: u16,
) -> Vec<Line<'static>> {
    let height = usize::from(height);
    // A cell to spare on the right, as the landing page leaves
    let width = usize::from(width).saturating_sub(1);
    let room = height.saturating_sub(5 + PANEL_KEYS);
    picker.fit_found(room);
    let shown = picker.shown();
    // Out of a search, the box tells how to start one
    let hint = if searching {
        placeholder(picker)
    } else {
        "/ to search"
    };
    let mut lines = search_box(&picker.query, hint, searching, picker.cursor_lit, width);
    lines.push(Line::default());
    lines.extend(list_lines(picker, &shown, now, room, width));
    // The entries' keys last: a footer too long loses them first
    let row = shown.get(picker.cursor);
    let mut keys = hints(row, picker);
    let entries = if searching {
        ENTRY_KEYS
    } else {
        keys.push(("/", "search"));
        ["n", "o", "r"]
    };
    keys.extend(entry_hints(entries, row, picker));
    // Esc here ends the search, or clears text left from one, before it closes the panel
    if searching || !picker.query.is_empty() {
        for key in &mut keys {
            if key.0 == "Esc" {
                *key = ("Esc", "clear search");
            }
        }
    }
    let foot = hints_lines(&keys, width, PANEL_KEYS);
    // On the last lines, whether the keys take one or two
    lines.resize(
        height.saturating_sub(foot.len()).max(lines.len()),
        Line::default(),
    );
    lines.extend(foot);
    lines
        .into_iter()
        .map(|line| {
            if line.spans.iter().all(|s| s.content.is_empty()) {
                Line::raw(" ")
            } else {
                line
            }
        })
        .take(height)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use ratatui::style::Modifier;
    use ratatui::text::Line;

    use crate::ui::line::{cell_len, cells, width_of};
    use crate::ui::picker::draw::{
        dir_line, entry_hints, folder_lines, hints, hints_line, hit_lines, list_lines, placeholder,
        recent_line, screen, search_box, session_line, tab_line, wrap, DOT, ENTRY_KEYS, HIGHLIGHT,
        SPEND_WIDTH, TAB_GROUND,
    };
    use crate::ui::picker::tests::{
        creates, hit_id, home_picker, label, linkedin_picker, list, no_dirs, open_documents,
        picker, recent_picker, replied, searchable, session_ids, sessions, set, type_text, NOW,
    };
    use crate::ui::picker::{Folder, Key, Picker, Root, Row, WIDTH};
    use crate::ui::search::{Hit, Source};
    use crate::ui::words::{
        BLUE, CLAUDE, FAINT, GREEN, INACTIVE, INK, PERMISSION, SOFT, SUBTLE, WARNING,
    };

    fn plain(line: &Line) -> String {
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        text.trim_end().to_owned()
    }

    #[test]
    fn a_folders_sessions_scroll_past_the_last_and_back() {
        let mut p = picker(false);
        p.key(Key::Right);
        for _ in 0..7 {
            p.key(Key::Down);
        }
        // Two steps past the fifth session scroll by two; the cursor stays on the last line
        assert_eq!(p.cursor, 5);
        assert_eq!(p.scroll, HashMap::from([("/w/api".to_owned(), 2)]));
        let shown = p.shown();
        assert_eq!(
            session_ids(&shown, &p.folders),
            ["s2", "s3", "s4", "s5", "s6"]
        );
        let Some(Row::Session {
            folder, index, end, ..
        }) = p.selected()
        else {
            panic!("not on a session");
        };
        let last = plain(&session_line(&p.folders[folder], index, end, NOW, WIDTH));
        assert!(last.starts_with("     └ task 6"), "{last}");
        // With nothing older left, the cursor moves on to the next folder
        p.key(Key::Down);
        assert_eq!(p.selected().unwrap().path(), "/w/web");
        // Back up to the first session on show, then one more scrolls back by one
        for _ in 0..6 {
            p.key(Key::Up);
        }
        assert_eq!(p.cursor, 1);
        assert_eq!(p.scroll, HashMap::from([("/w/api".to_owned(), 1)]));
        p.key(Key::Left);
        assert!(p.scroll.is_empty() && p.expanded.is_empty());
    }

    #[test]
    fn screen_draws_two_lines_per_folder_and_the_open_sessions() {
        let mut p = picker(false);
        p.expanded = set(&["/w/api"]);
        let lines = screen(&mut p, true, NOW, WIDTH as u16 + 1, 19);
        assert_eq!(lines.len(), 19);
        let text: Vec<String> = lines.iter().map(plain).collect();
        for t in &text {
            assert!(t.chars().map(cells).sum::<usize>() <= WIDTH, "{t}");
        }
        // The search box, then a blank line, then the list in a gutter for the pointer
        assert!(text[0].starts_with('╭') && text[2].starts_with('╰'));
        assert!(text[1].starts_with("│ ❯ _ Search"), "{}", text[1]);
        assert_eq!(text[3], "");
        // The closed entries are not listed: the history comes first
        assert!(text[4].starts_with("❯ ▾ api") && text[4].ends_with("1m ago"));
        assert_eq!(text[5], "    41 sessions · $12.50 7d");
        assert!(text[6].starts_with("      ├ task 0") && text[6].ends_with("$1.50"));
        assert!(text[8].starts_with("      ├ task 2") && text[8].contains("2h"));
        // More sessions scroll into view below: a mark, no closing branch yet
        assert!(text[10].starts_with("      ↓ task 4"), "{}", text[10]);
        assert_eq!(text[11].trim(), "─".repeat(WIDTH - 2));
        // No spend this week: no spend part
        assert!(text[12].starts_with("  ▸ web"));
        assert_eq!(text[13], "    1 session");
        // The hints of the open folder over two lines, the second cut at this narrow width
        assert_eq!(text[17], " Enter to start a session · ← to hide sessions");
        assert_eq!(text[18], " Esc to clear search · Ctrl+n to add a folder ·…");
    }

    #[test]
    fn rows_end_their_ages_at_the_same_right_edge() {
        let mut p = picker(false);
        p.indexing = false;
        p.folders[0].sessions[1].last = NOW - 720.0;
        p.expanded = set(&["/w/api"]);
        let folder = &p.folders[0];
        let head = plain(&folder_lines(folder, &p.expanded, NOW, WIDTH)[0]);
        assert!(head.ends_with("ago") && width_of(&head) == WIDTH, "{head}");
        // A folder's sessions right-justify their age, with no "ago", before the cost
        let before_cost = |line: &Line| -> String {
            let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
            let chars: Vec<char> = text.chars().collect();
            chars[..chars.len() - SPEND_WIDTH - width_of(DOT) + 2]
                .iter()
                .collect()
        };
        let one = before_cost(&session_line(folder, 0, false, NOW, WIDTH));
        let twelve = before_cost(&session_line(folder, 1, false, NOW, WIDTH));
        assert!(
            one.ends_with(" 1m ·") && twelve.ends_with(" 12m ·"),
            "{one} / {twelve}"
        );
        assert!(!one.contains("ago"), "{one}");
        // A session found and a recent one end where the folder's line does
        let session = searchable("a", "short", "/w/api", 60.0, &[]);
        let hit = hit_lines(&session, &by_title(0), &p, false, NOW, WIDTH);
        assert_eq!(cell_len(&hit[0]), WIDTH, "{}", plain(&hit[0]));
        let recent = recent_line(&session, false, false, NOW, WIDTH);
        assert_eq!(cell_len(&recent), WIDTH, "{}", plain(&recent));
    }

    #[test]
    fn the_list_scrolls_to_keep_the_selected_row_in_view() {
        let many: Vec<Folder> = (0..30)
            .map(|i| Folder {
                path: format!("/w/f{i}"),
                name: format!("f{i}"),
                last: NOW - f64::from(i),
                count: 1,
                spend: 0.0,
                sessions: Vec::new(),
            })
            .collect();
        let none = set(&[]);
        let shown = list(&many, 0, &none).history_rows();
        let lines: Vec<String> = list_lines(&list(&many, 25, &none), &shown, NOW, 8, WIDTH)
            .iter()
            .map(plain)
            .collect();
        assert_eq!(lines.len(), 8);
        assert!(lines.iter().any(|x| x.contains(" f25")));
        // The gutter marks more below and lines scrolled past above
        assert_eq!(lines[7], "↓   1 session");
        assert!(lines[0].starts_with('↑'), "{lines:?}");
        assert!(!lines.iter().any(|x| x.contains(" f0")));
        let mark = &list_lines(&list(&many, 25, &none), &shown, NOW, 8, WIDTH)[7].spans[0];
        assert_eq!((mark.content.as_ref(), mark.style), ("↓", FAINT));
        // At the bottom of the list nothing more lies below
        let end = list_lines(&list(&many, 29, &none), &shown, NOW, 8, WIDTH);
        assert_eq!(plain(&end[7]), "    1 session");
        assert!(plain(&end[0]).starts_with('↑'));
        // At the top, nothing lies above; the pointer keeps its place in the gutter
        let top = list_lines(&list(&many, 0, &none), &shown, NOW, 8, WIDTH);
        assert!(plain(&top[0]).starts_with("❯ ▸ f0"), "{top:?}");
        assert!(plain(&top[7]).starts_with('↓'), "{top:?}");
        // One line of room keeps the selected row, its pointer in the gutter
        let one = list_lines(&list(&many, 25, &none), &shown, NOW, 1, WIDTH);
        assert_eq!(one.len(), 1);
        assert!(plain(&one[0]).starts_with("❯ ▸ f25"), "{one:?}");
    }

    #[test]
    fn the_panel_says_esc_clears_a_search_before_it_closes() {
        let mut p = picker(false);
        let lines = screen(&mut p, false, NOW, 120, 20);
        assert!(plain(lines.last().unwrap()).contains("Esc to cancel"));
        p.query = "ap".into();
        let lines = screen(&mut p, false, NOW, 120, 20);
        let foot = plain(lines.last().unwrap());
        assert!(foot.contains("Esc to clear search"), "{foot}");
        p.query.clear();
        let lines = screen(&mut p, true, NOW, 120, 20);
        assert!(plain(lines.last().unwrap()).contains("Esc to clear search"));
    }

    #[test]
    fn opening_a_folder_low_in_the_list_brings_its_sessions_into_view() {
        let mut many: Vec<Folder> = (0..8)
            .map(|i| Folder {
                path: format!("/w/f{i}"),
                name: format!("f{i}"),
                last: NOW - f64::from(i),
                count: 1,
                spend: 0.0,
                sessions: Vec::new(),
            })
            .collect();
        many[5].sessions = sessions();
        let open = set(&["/w/f5"]);
        let shown = list(&many, 0, &open).history_rows();
        let lines: Vec<String> = list_lines(&list(&many, 5, &open), &shown, NOW, 16, WIDTH)
            .iter()
            .map(plain)
            .collect();
        assert!(lines.iter().any(|x| x.starts_with("❯ ▾ f5")), "{lines:?}");
        let tasks: Vec<_> = lines.iter().filter(|x| x.contains("task ")).collect();
        assert_eq!(tasks.len(), 5, "{lines:?}");
    }

    #[test]
    fn nothing_matching_says_so() {
        let mut p = list(&[], 0, &set(&[]));
        p.query = "zz".into();
        let lines = list_lines(&p, &[], NOW, 8, WIDTH);
        assert_eq!(plain(&lines[0]), "    Nothing matches");
        let note = lines[0]
            .spans
            .iter()
            .find(|s| s.content.contains("Nothing"));
        assert_eq!(note.unwrap().style, INACTIVE);
    }

    #[test]
    fn nothing_matches_shows_only_once_something_is_typed() {
        let mut p = Picker::new(Box::new(no_dirs));
        let says = |p: &mut Picker| {
            screen(p, true, NOW, WIDTH as u16 + 1, 19)
                .iter()
                .any(|l| plain(l).contains("Nothing matches"))
        };
        assert!(!says(&mut p));
        p.query = " ".into();
        assert!(!says(&mut p));
        p.query = "zz".into();
        assert!(says(&mut p));
    }

    #[test]
    fn an_empty_list_says_no_folder_is_listed_yet() {
        let mut p = Picker::new(Box::new(no_dirs));
        let text: Vec<String> = screen(&mut p, true, NOW, WIDTH as u16 + 1, 19)
            .iter()
            .map(plain)
            .collect();
        // As the line saying the matches are close: grey, under the cursor's gutter
        assert_eq!(text[4], "    No folders yet");
        let shown = p.shown();
        let lines = list_lines(&p, &shown, NOW, 8, WIDTH);
        assert!(lines[0]
            .spans
            .iter()
            .all(|s| s.content.trim().is_empty() || s.style == INACTIVE));
        // Typed text that matches nothing says so instead
        p.query = "zz".into();
        let shown = p.shown();
        let lines = list_lines(&p, &shown, NOW, 8, WIDTH);
        assert_eq!(plain(&lines[0]), "    Nothing matches");
    }

    /// Whether the panel says nothing matches.
    fn says_nothing_matches(p: &mut Picker) -> bool {
        screen(p, true, NOW, WIDTH as u16 + 1, 40)
            .iter()
            .any(|l| plain(l).contains("Nothing matches"))
    }

    #[test]
    fn nothing_matches_only_when_no_row_at_all_matches() {
        let (_t, mut p, _) = home_picker();
        p.key(Key::Entry(Root::Open));
        // A folder on disk matches, no history folder does
        type_text(&mut p, "Music");
        assert!(!says_nothing_matches(&mut p));
        // Neither a folder on disk nor a history folder, and no create row
        let (_t, mut p, _) = home_picker();
        p.key(Key::Entry(Root::Open));
        type_text(&mut p, "~zz");
        assert!(!creates(&mut p, Root::Open));
        assert!(says_nothing_matches(&mut p));
        // A tree open but not searched: its folders match nothing
        let (_t, mut p, _) = home_picker();
        p.key(Key::Entry(Root::Open));
        p.key(Key::Down);
        p.key(Key::Down);
        p.key(Key::Down);
        p.key(Key::Down);
        assert!(matches!(p.selected(), Some(Row::Folder { .. })));
        type_text(&mut p, "zz");
        assert_eq!(p.anchor, None);
        assert!(says_nothing_matches(&mut p));
    }

    #[test]
    fn the_selected_row_gets_a_lavender_pointer_not_a_bar() {
        let mut p = picker(false);
        let shown = p.shown();
        let lines = list_lines(&p, &shown, NOW, 20, WIDTH);
        let at = lines.iter().position(|l| plain(l).contains("api")).unwrap();
        let first = &lines[at].spans[0];
        assert_eq!(first.content, "❯");
        assert_eq!(first.style, PERMISSION.add_modifier(Modifier::BOLD));
        // The name takes the pointer's colour; the other rows keep an empty gutter
        let name = lines[at].spans.iter().find(|s| s.content == "api").unwrap();
        assert_eq!(name.style.fg, PERMISSION.fg);
        assert!(lines
            .iter()
            .enumerate()
            .all(|(n, l)| n == at || plain(l).starts_with(' ')));
        let bars = lines
            .iter()
            .flat_map(|l| &l.spans)
            .any(|s| s.style.bg.is_some());
        assert!(!bars, "{lines:?}");
        assert!(lines.iter().all(|l| cell_len(l) <= WIDTH));
    }

    #[test]
    fn an_open_entry_shows_its_hint() {
        let (_t, mut p, _) = home_picker();
        p.key(Key::Entry(Root::Open));
        p.key(Key::Entry(Root::New));
        p.key(Key::Down);
        p.key(Key::Down);
        p.key(Key::Down);
        p.key(Key::Down);
        let shown = p.shown();
        let lines = list_lines(&p, &shown, NOW, 20, 80);
        assert_eq!(
            plain(&lines[0]),
            "  ▾ + New folder…  pick the parent, then type the name"
        );
        // Below New folder's tree, with no rule between the entries
        assert_eq!(
            plain(&lines[4]),
            "❯ ▾ Open another folder…  type to search below"
        );
        let hint = lines[4].spans.last().unwrap();
        assert_eq!(
            (hint.content.as_ref(), hint.style),
            ("type to search below", INACTIVE)
        );
        let plus = lines[0].spans.iter().find(|s| s.content == "+ ").unwrap();
        assert_eq!(plus.style, GREEN);
    }

    #[test]
    fn a_match_greys_its_parent_and_marks_its_letters() {
        let line = dir_line("├ ", "lta/vtp-sdk", &[8, 9, 10], WIDTH);
        assert_eq!(plain(&line), "   ├ lta/vtp-sdk");
        let style_of = |text: &str| {
            let span = line.spans.iter().find(|s| s.content == text);
            span.unwrap_or_else(|| panic!("{text} in {line:?}")).style
        };
        assert_eq!(style_of("├ "), SUBTLE);
        assert_eq!(style_of("lta/"), INACTIVE);
        assert_eq!(style_of("vtp-"), INK);
        assert_eq!(style_of("sdk"), CLAUDE.add_modifier(Modifier::BOLD));
    }

    #[test]
    fn a_long_match_is_cut_and_keeps_its_marks() {
        let line = dir_line("└ ", &format!("{}/ábc", "x".repeat(60)), &[61], 20);
        assert_eq!(cell_len(&line), 20);
        assert!(plain(&line).ends_with('…'), "{line:?}");
        // A mark on a character past the cut is dropped, never misplaced
        assert!(line
            .spans
            .iter()
            .all(|s| s.style != CLAUDE.add_modifier(Modifier::BOLD)));
    }

    #[test]
    fn a_create_row_names_the_folder_from_home() {
        let (_t, mut p, _) = home_picker();
        open_documents(&mut p, Root::New);
        type_text(&mut p, "Meu-Projeto");
        let shown = p.shown();
        let lines = list_lines(&p, &shown, NOW, 20, WIDTH);
        let create = lines
            .iter()
            .map(plain)
            .find(|l| l.contains("Create"))
            .unwrap();
        assert_eq!(create, "❯   + Create ~/Documents/Meu-Projeto and start");
    }

    #[test]
    fn the_search_box_is_rounded_and_holds_the_placeholder() {
        let lines = search_box("", "Search folders and sessions…", true, true, WIDTH);
        let text: Vec<String> = lines.iter().map(plain).collect();
        assert_eq!(text.len(), 3);
        assert!(
            text[0].starts_with('╭') && text[0].ends_with('╮'),
            "{}",
            text[0]
        );
        assert!(
            text[1].starts_with("│ ❯ _ Search folders and sessions…"),
            "{}",
            text[1]
        );
        assert!(text[1].ends_with('│'));
        assert!(
            text[2].starts_with('╰') && text[2].ends_with('╯'),
            "{}",
            text[2]
        );
        assert!(lines.iter().all(|l| cell_len(l) == WIDTH));
        assert_eq!(lines[0].spans[0].style, SOFT);
        assert_eq!(lines[1].spans[1].style, CLAUDE);
        // Dark in its blink, the cursor keeps its cell before the placeholder
        assert!(plain(&search_box("", "x", true, false, WIDTH)[1]).starts_with("│ ❯   x "));
        // A placeholder too long keeps the space before the right border
        let narrow = search_box("", "Search folders and sessions…", true, true, 20);
        assert_eq!(plain(&narrow[1]), "│ ❯ _ Search fold… │");
        // Not focused: no cursor; typed text replaces the placeholder
        assert!(plain(&search_box("", "x", false, true, WIDTH)[1]).starts_with("│ ❯ x "));
        assert!(plain(&search_box("ap", "x", true, true, WIDTH)[1]).starts_with("│ ❯ ap_ "));
        // Dark in its blink, the cursor keeps its cell
        assert!(plain(&search_box("ap", "x", true, false, WIDTH)[1]).starts_with("│ ❯ ap  "));
        // Text too long for the box keeps its end, where the cursor is
        let long = search_box(&"y".repeat(80), "x", true, true, 20);
        assert!(long.iter().all(|l| cell_len(l) == 20));
        assert!(plain(&long[1]).ends_with("yy_ │"), "{}", plain(&long[1]));
    }

    #[test]
    fn the_placeholder_offers_a_name_once_a_tree_is_open() {
        let (_t, mut p, _) = home_picker();
        assert_eq!(placeholder(&p), "Search folders and sessions…");
        p.key(Key::Entry(Root::New));
        assert_eq!(
            placeholder(&p),
            "Search folders, or type a new folder's name…"
        );
    }

    /// The hints of the selected row, each as `"{key} to {does}"`.
    fn hint_texts(p: &mut Picker) -> Vec<String> {
        let row = p.selected();
        hints(row.as_ref(), p)
            .iter()
            .map(|(key, does)| format!("{key} to {does}"))
            .collect()
    }

    #[test]
    fn hints_follow_the_selected_row() {
        let (_t, mut p, _) = home_picker();
        p.key(Key::Entry(Root::Open));
        p.key(Key::Down);
        assert_eq!(
            hint_texts(&mut p),
            ["Enter to start here", "→ to open", "Esc to cancel"]
        );
        let joined = |p: &mut Picker| plain(&hints_line(&hints(p.selected().as_ref(), p), 80));
        assert_eq!(
            joined(&mut p),
            " Enter to start here · → to open · Esc to cancel"
        );
        p.key(Key::Up);
        assert_eq!(joined(&mut p), " Enter/← to close · Esc to cancel");
        p.key(Key::Down);
        type_text(&mut p, "zz-new");
        assert!(matches!(p.selected(), Some(Row::Create { .. })));
        assert!(joined(&mut p).contains("Enter to create and start"));
        let (_t, mut p, _) = home_picker();
        p.key(Key::Entry(Root::New));
        p.key(Key::Down);
        assert!(joined(&mut p).contains("Enter to pick as parent · ← to go back"));
    }

    /// The panel's footer, `width` columns wide: its one or two lines, joined by a newline.
    fn panel_footer(p: &mut Picker, width: u16) -> String {
        let lines = screen(p, true, NOW, width, 20);
        let foot: Vec<String> = lines[lines.len() - 2..].iter().map(plain).collect();
        foot.join("\n").trim_start_matches('\n').to_owned()
    }

    #[test]
    fn the_panel_footer_ends_with_esc_then_the_entry_keys() {
        // As wide as the Alt+n popup: the entries' keys go to a second line
        let mut p = picker(false);
        assert_eq!(
            panel_footer(&mut p, 75),
            " Enter to start a session · → to show sessions · Esc to clear search\n \
             Ctrl+n to add a folder · Ctrl+o to open a folder"
        );
        assert_eq!(
            panel_footer(&mut p, 120),
            " Enter to start a session · → to show sessions · Esc to clear search · Ctrl+n to \
             add a folder · Ctrl+o to open a folder"
        );
        // On an entry and in its tree too
        let (_t, mut p, _) = home_picker();
        p.key(Key::Entry(Root::New));
        assert_eq!(
            panel_footer(&mut p, 120),
            " Enter/← to close · Esc to clear search · Ctrl+n to close New folder · Ctrl+o to \
             open a folder"
        );
        p.key(Key::Down);
        assert!(panel_footer(&mut p, 120).ends_with(
            "← to go back · Esc to clear search · Ctrl+n to close New folder · Ctrl+o to open a \
             folder"
        ));
    }

    #[test]
    fn an_open_entrys_key_says_it_closes_it() {
        let (_t, mut p, _) = home_picker();
        p.key(Key::Entry(Root::New));
        assert_eq!(
            entry_hints(ENTRY_KEYS, None, &p),
            [("Ctrl+n", "close New folder"), ("Ctrl+o", "open a folder")]
        );
        // On a history row too
        p.key(Key::Entry(Root::Open));
        p.cursor = p.shown().iter().position(|r| r.path() == "/w/api").unwrap();
        assert!(panel_footer(&mut p, 160).ends_with(
            "Esc to clear search · Ctrl+n to close New folder · Ctrl+o to close Open folder"
        ));
        p.key(Key::Entry(Root::New));
        assert_eq!(
            entry_hints(["n", "o", "r"], None, &p),
            [("n", "add a folder"), ("o", "close Open folder")]
        );
    }

    #[test]
    fn left_is_hinted_only_while_nothing_is_typed() {
        let (_t, mut p, _) = home_picker();
        p.key(Key::Entry(Root::New));
        type_text(&mut p, "Doc");
        assert_eq!(label(&p.selected().unwrap()), "Documents");
        assert_eq!(
            hint_texts(&mut p),
            ["Enter to pick as parent", "Esc to cancel"]
        );
        p.key(Key::Up);
        p.key(Key::Up);
        assert!(matches!(p.selected(), Some(Row::Root { .. })));
        assert_eq!(hint_texts(&mut p), ["Enter to close", "Esc to cancel"]);
        // An open folder of the tree, then text typed outside it: a search of the sessions,
        // which lists no tree
        let (_t, mut p, _) = home_picker();
        for key in [Key::Entry(Root::New), Key::Down, Key::Right] {
            p.key(key);
        }
        assert_eq!(
            hint_texts(&mut p),
            ["Enter to pick as parent", "← to go back", "Esc to cancel"]
        );
        p.query = "x".into();
        assert_eq!(hint_texts(&mut p), ["Esc to cancel"]);
    }

    #[test]
    fn hints_line_is_grey_and_cut_with_an_ellipsis() {
        let keys = [("Enter", "start here"), ("Esc", "cancel")];
        let line = hints_line(&keys, 80);
        assert_eq!(plain(&line), " Enter to start here · Esc to cancel");
        let style_of = |text: &str| line.spans.iter().find(|s| s.content == text).unwrap().style;
        assert_eq!(style_of("Enter to start here"), INACTIVE);
        assert_eq!(style_of(" · "), SUBTLE);
        let cut = hints_line(&keys, 12);
        assert_eq!(plain(&cut), " Enter to s…");
    }

    #[test]
    fn typed_text_lists_the_sessions_found_newest_first_under_the_tabs() {
        let mut p = linkedin_picker();
        p.indexing = false;
        type_text(&mut p, "linkedin");
        let shown = p.shown();
        let text: Vec<String> = list_lines(&p, &shown, NOW, 40, WIDTH)
            .iter()
            .map(plain)
            .collect();
        let tabs = text
            .iter()
            .position(|t| t.trim().starts_with("All 2 · Title 1"));
        let tabs = tabs.unwrap_or_else(|| panic!("{text:?}"));
        // Newest first, though the older one holds the word in its title
        assert!(text[tabs + 1].contains("● Banner options "), "{text:?}");
        assert!(text[tabs + 1].contains(" · cv "), "{text:?}");
        assert!(text[tabs + 2].contains("● Post on LinkedIn "), "{text:?}");
        // The selected one's prompt, in the box under the list
        assert!(text[tabs + 4].contains("╭─ Prompts ─"), "{text:?}");
        assert!(text[tabs + 5].contains("a linkedin banner"), "{text:?}");
        assert!(!text
            .iter()
            .any(|t| t.contains("By title") || t.contains("In prompts")));
        assert_eq!(p.selected().and_then(hit_id).as_deref(), Some("b"));
    }

    #[test]
    fn the_first_session_found_keeps_the_tab_row_in_view() {
        let mut p = linkedin_picker();
        p.indexing = false;
        type_text(&mut p, "linkedin");
        let shown = p.shown();
        let text: Vec<String> = list_lines(&p, &shown, NOW, 3, WIDTH)
            .iter()
            .map(plain)
            .collect();
        assert!(text[0].trim().starts_with("All 2"), "{text:?}");
        assert!(text[1].contains("Banner options"), "{text:?}");
    }

    /// A hit on `session` by its title alone.
    fn by_title(index: usize) -> Hit {
        Hit {
            index,
            sources: [true, false, false],
            best: Some(Source::Title),
        }
    }

    #[test]
    fn a_deleted_folder_is_struck_through() {
        let mut session = searchable("a", "Banner", "/w/cv", 60.0, &[]);
        session.gone = true;
        let p = picker(false);
        let lines = hit_lines(&session, &by_title(0), &p, false, NOW, WIDTH);
        assert_eq!(lines.len(), 1);
        let folder = lines[0].spans.iter().find(|s| s.content == "cv").unwrap();
        assert!(folder.style.add_modifier.contains(Modifier::CROSSED_OUT));
        assert!(!plain(&lines[0]).contains("deleted"));
    }

    #[test]
    fn a_hit_line_fits_the_narrow_panel() {
        let title = "A very long title about posting on LinkedIn in English, with more words";
        let path = "/w/a-folder-with-a-really-long-name-indeed";
        let session = searchable("a", title, path, 7200.0, &[]);
        let p = picker(false);
        let lines = hit_lines(&session, &by_title(0), &p, false, NOW, WIDTH);
        let line = &lines[0];
        assert!(cell_len(line) <= WIDTH, "{}", plain(line));
        let text = plain(line);
        assert!(text.ends_with(" 2h"), "{text}");
        assert!(text.starts_with("  ● A very"), "{text}");
        assert!(text.contains("… · a-folder"), "{text}");
    }

    /// The picker searching five sessions for `adb`: 2 by title, 3 by the owner's prompts and 4
    /// by Claude's replies.
    fn adb_picker() -> Picker {
        let mut p = picker(false);
        p.indexing = false;
        p.set_sessions(vec![
            replied("t1", "adb one", 60.0, &["adb"], "other"),
            replied("t2", "adb two", 120.0, &[], "adb"),
            replied("y1", "x", 180.0, &["adb"], "adb"),
            replied("y2", "x", 240.0, &["adb"], "adb"),
            replied("y3", "x", 300.0, &["no"], "adb"),
        ]);
        type_text(&mut p, "adb");
        p
    }

    #[test]
    fn the_tab_row_counts_each_source() {
        let p = adb_picker();
        let line = tab_line(&p, 60);
        let text = plain(&line);
        assert_eq!(cell_len(&line), 60, "{text}");
        assert!(
            text.starts_with("   All 5 · Title 2 · Prompts 3 · Replies 4 "),
            "{text}"
        );
        assert!(text.ends_with(" Tab"), "{text}");
        let style_of = |name: &str| line.spans.iter().find(|s| s.content == name).unwrap().style;
        // All on show: bold on a grey ground; each source's name in its colour
        assert_eq!(style_of("All").bg, Some(TAB_GROUND));
        assert!(style_of("All").add_modifier.contains(Modifier::BOLD));
        assert_eq!(style_of("Title"), GREEN);
        assert_eq!(style_of("Prompts"), BLUE);
        assert_eq!(style_of("Replies"), CLAUDE);
        // Too narrow for the hint, the tabs keep their room
        assert!(!plain(&tab_line(&p, 44)).contains("Tab"));
    }

    #[test]
    fn a_tab_with_no_session_is_faint_and_the_one_on_show_bold() {
        let mut p = picker(false);
        p.indexing = false;
        p.set_sessions(vec![replied("y", "one", 60.0, &["adb"], "")]);
        type_text(&mut p, "adb");
        p.key(Key::Tab);
        let line = tab_line(&p, 60);
        let style_of = |name: &str| line.spans.iter().find(|s| s.content == name).unwrap().style;
        assert_eq!(style_of("Title"), SUBTLE);
        assert_eq!(style_of("Replies"), SUBTLE);
        assert_eq!(style_of("Prompts").fg, BLUE.fg);
        assert_eq!(style_of("Prompts").bg, Some(TAB_GROUND));
        assert_eq!(style_of("All"), INK);
    }

    #[test]
    fn while_indexing_the_replies_tab_says_so() {
        let mut p = adb_picker();
        p.indexing = true;
        let text = plain(&tab_line(&p, 80));
        assert!(text.contains("· Replies indexing… "), "{text}");
    }

    /// The lines of the hit on the session `id` among those found.
    fn lines_of(p: &Picker, id: &str) -> Vec<Line<'static>> {
        let found = p.found();
        let hit = found
            .iter()
            .find(|h| p.sessions()[h.index].id == id)
            .unwrap();
        hit_lines(&p.sessions()[hit.index], hit, p, false, NOW, 80)
    }

    #[test]
    fn a_title_with_whitespace_runs_highlights_exactly_the_words_found() {
        let mut p = picker(false);
        p.indexing = false;
        p.set_sessions(vec![replied("t", "fix  the\nadb bridge", 60.0, &[], "")]);
        type_text(&mut p, "adb");
        let lines = lines_of(&p, "t");
        let marked: Vec<String> = lines[0]
            .spans
            .iter()
            .filter(|s| s.style == HIGHLIGHT)
            .map(|s| s.content.to_string())
            .collect();
        assert_eq!(marked, ["adb"]);
        assert!(plain(&lines[0]).contains("fix the adb bridge"));
    }

    #[test]
    fn wrap_breaks_at_spaces_and_cuts_words_longer_than_a_line() {
        let lines = |text: &str, width| -> Vec<String> {
            let ranges = wrap(text, width);
            ranges.iter().map(|&(s, e)| text[s..e].to_owned()).collect()
        };
        assert_eq!(lines("abcde fg", 5), ["abcde", "fg"]);
        assert_eq!(lines("ab cdefghij k", 4), ["ab", "cdef", "ghij", "k"]);
        assert_eq!(lines("a b", 1), ["a", "b"]);
        assert!(wrap("a b", 0).is_empty());
        assert_eq!(lines("one\ntwo three", 20), ["one", "two three"]);
        assert_eq!(lines("…日本語の文", 4), ["…日", "本語", "の文"]);
    }

    #[test]
    fn the_detail_box_holds_a_word_as_long_as_a_line_at_any_width() {
        for length in 1..60 {
            let mut p = picker(false);
            p.indexing = false;
            let prompt = format!("adb {} more", "w".repeat(length));
            p.set_sessions(vec![replied("y", "one", 60.0, &[&prompt], "")]);
            type_text(&mut p, "adb");
            let shown = p.shown();
            for width in 40..100 {
                for line in list_lines(&p, &shown, NOW, 18, width) {
                    assert!(cell_len(&line) <= width, "{length} {width}: {line:?}");
                }
            }
        }
    }

    proptest::proptest! {
        #[test]
        fn wrap_never_overflows_nor_loses_text(
            text in "[a-zé日本語😀… \n]{0,60}",
            width in 1usize..100,
        ) {
            let ranges = wrap(&text, width);
            let mut last = 0;
            for &(start, end) in &ranges {
                proptest::prop_assert!(start < end && last <= start, "{ranges:?}");
                // Only whitespace between the lines
                proptest::prop_assert!(text[last..start].chars().all(char::is_whitespace));
                let line = &text[start..end];
                proptest::prop_assert!(!line.contains('\n'), "{line:?}");
                // A char wider than the whole line has one to itself
                proptest::prop_assert!(
                    width_of(line) <= width || line.chars().count() == 1,
                    "{line:?} in {width}"
                );
                last = end;
            }
            proptest::prop_assert!(text[last..].chars().all(char::is_whitespace));
        }
    }

    #[test]
    fn all_shows_a_mark_per_row_and_a_hollow_one_for_spread_words() {
        let mut p = picker(false);
        p.indexing = false;
        p.set_sessions(vec![
            replied("t", "adb usb", 60.0, &[], ""),
            replied("y", "one", 120.0, &["adb usb"], ""),
            replied("c", "two", 180.0, &[], "adb usb"),
            replied("s", "adb", 240.0, &[], "usb"),
        ]);
        type_text(&mut p, "adb usb");
        let mark = |p: &Picker, id: &str| {
            let lines = lines_of(p, id);
            let span = lines[0]
                .spans
                .iter()
                .find(|s| s.content.contains(['●', '○']));
            span.map(|s| (s.content.to_string(), s.style))
        };
        assert_eq!(mark(&p, "t"), Some(("● ".into(), GREEN)));
        assert_eq!(mark(&p, "y"), Some(("● ".into(), BLUE)));
        assert_eq!(mark(&p, "c"), Some(("● ".into(), CLAUDE)));
        assert_eq!(mark(&p, "s"), Some(("○ ".into(), INACTIVE)));
        // The hollow mark's box shows the source holding the most words
        for _ in 0..3 {
            p.key(Key::Down);
        }
        let text = detail_text(&mut p, 18);
        assert!(text[0].starts_with(" ╭─ Replies ─"), "{text:#?}");
        assert!(text[1].starts_with(" │ usb "), "{text:#?}");
        // A source's tab marks its rows in its own colour
        p.key(Key::Tab);
        assert_eq!(p.tab(), Some(Source::Title));
        assert_eq!(mark(&p, "t"), Some(("● ".into(), GREEN)));
    }

    /// The plain text of the detail box in the list of `p`, its top border first.
    fn detail_text(p: &mut Picker, room: usize) -> Vec<String> {
        let shown = p.shown();
        let text: Vec<String> = list_lines(p, &shown, NOW, room, WIDTH)
            .iter()
            .map(plain)
            .collect();
        let top = text.iter().position(|t| t.starts_with(" ╭─ "));
        let top = top.unwrap_or_else(|| panic!("no detail box: {text:#?}"));
        text[top..].to_vec()
    }

    /// The text of the spans of the detail box in the list of `p` shown in the highlight.
    fn detail_marks(p: &mut Picker, room: usize) -> Vec<String> {
        let shown = p.shown();
        let lines = list_lines(p, &shown, NOW, room, WIDTH);
        let top = lines
            .iter()
            .position(|l| plain(l).starts_with(" ╭─ "))
            .unwrap();
        lines[top..]
            .iter()
            .flat_map(|l| l.spans.iter())
            .filter(|s| s.style == HIGHLIGHT)
            .map(|s| s.content.to_string())
            .collect()
    }

    #[test]
    fn the_detail_box_shows_the_selected_hits_source_and_context() {
        let mut p = picker(false);
        p.indexing = false;
        let long = format!(
            "{} the tablet adb bridge {}",
            "word ".repeat(30),
            "end ".repeat(30)
        );
        p.set_sessions(vec![
            replied("t", "tablet adb", 60.0, &["tablet adb too"], ""),
            replied("y", "one", 120.0, &[&long], ""),
        ]);
        type_text(&mut p, "tablet adb");
        // One line a session, the context only in the box
        assert_eq!(lines_of(&p, "t").len(), 1);
        assert_eq!(lines_of(&p, "y").len(), 1);
        // The title holds the words, but the prompts do too: the box shows them
        let text = detail_text(&mut p, 18);
        assert!(text[0].starts_with(" ╭─ Prompts ─"), "{text:#?}");
        assert!(text[1].starts_with(" │ tablet adb too  "), "{text:#?}");
        assert!(
            text[1].ends_with('│') && width_of(&text[1]) == WIDTH,
            "{text:#?}"
        );
        // Three lines of text in the panel, between the borders
        assert_eq!(text.len(), 5, "{text:#?}");
        assert!(text[4].starts_with(" ╰─"), "{text:#?}");
        // The selected one's context, around the match, cut at whole words
        p.key(Key::Down);
        let text = detail_text(&mut p, 18);
        assert!(text[0].starts_with(" ╭─ Prompts ─"), "{text:#?}");
        let body: Vec<&str> = text[1..4]
            .iter()
            .map(|t| t.trim_start_matches(" │ ").trim_end_matches('│').trim_end())
            .collect();
        assert!(body[0].starts_with('…'), "{body:?}");
        assert!(body.join(" ").contains("the tablet adb bridge"), "{body:?}");
        assert!(body[2].ends_with("end…"), "{body:?}");
        for line in &text {
            assert!(width_of(line) <= WIDTH, "{line}");
        }
        assert_eq!(detail_marks(&mut p, 18), ["tablet", "adb"]);
        assert_eq!(HIGHLIGHT, WARNING.add_modifier(Modifier::BOLD));
        // Four lines of text in a list of 24 lines or more, as on the landing page
        assert_eq!(detail_text(&mut p, 30).len(), 6);
        // In the title's tab, the box shows the title, then how the prompts open
        p.key(Key::Up);
        p.key(Key::Tab);
        assert_eq!(p.tab(), Some(Source::Title));
        let text = detail_text(&mut p, 18);
        assert!(text[0].starts_with(" ╭─ Title ─"), "{text:#?}");
        assert!(text[1].starts_with(" │ tablet adb "), "{text:#?}");
        assert!(text[2].starts_with(" │ tablet adb too "), "{text:#?}");
        assert_eq!(detail_marks(&mut p, 18), ["tablet", "adb"]);
    }

    #[test]
    fn the_last_hit_on_show_marks_more_below() {
        let p = adb_picker();
        let found = p.found();
        let hit = found
            .iter()
            .find(|h| p.sessions()[h.index].id == "y1")
            .unwrap();
        let lines = hit_lines(&p.sessions()[hit.index], hit, &p, true, NOW, 80);
        assert_eq!(lines.len(), 1);
        let text = plain(&lines[0]);
        assert!(text.starts_with("↓ ● x "), "{text}");
        let lines = hit_lines(&p.sessions()[hit.index], hit, &p, false, NOW, 80);
        let text = plain(&lines[0]);
        assert!(text.starts_with("  ● x "), "{text}");
    }

    #[test]
    fn only_close_matches_say_so() {
        let mut p = picker(false);
        p.indexing = false;
        p.set_sessions(vec![replied("y", "one", 60.0, &["the vehicle"], "")]);
        let text = |p: &mut Picker| -> Vec<String> {
            let shown = p.shown();
            list_lines(p, &shown, NOW, 20, 80)
                .iter()
                .map(plain)
                .collect()
        };
        type_text(&mut p, "vechicle");
        let lines = text(&mut p);
        let at = lines
            .iter()
            .position(|l| l.contains("No exact match · close matches"));
        let at = at.unwrap_or_else(|| panic!("{lines:?}"));
        assert!(lines[at + 1].trim().starts_with("All 1"), "{lines:?}");
        let shown = p.shown();
        let close = &list_lines(&p, &shown, NOW, 20, 80)[at];
        assert!(close
            .spans
            .iter()
            .all(|s| s.content.trim().is_empty() || s.style == INACTIVE));
        p.query = "vehicle".into();
        assert!(!text(&mut p).iter().any(|l| l.contains("No exact match")));
    }

    #[test]
    fn a_list_too_short_for_the_detail_box_fills_with_sessions() {
        let mut p = picker(false);
        p.indexing = false;
        let sessions = (0..20)
            .map(|i| replied(&format!("s{i}"), "x", f64::from(i), &["linkedin"], ""))
            .collect();
        p.set_sessions(sessions);
        type_text(&mut p, "linkedin");
        p.fit_found(8);
        let shown = p.shown();
        let text: Vec<String> = list_lines(&p, &shown, NOW, 8, WIDTH)
            .iter()
            .map(plain)
            .collect();
        // The tab row and seven sessions: no room is kept for a box not drawn
        assert_eq!(p.found_shown, 7);
        assert!(!text.iter().any(|t| t.contains('╭')), "{text:#?}");
        assert!(text[7].starts_with(" ↓ ● x "), "{text:#?}");
    }

    #[test]
    fn a_typed_path_and_close_matches_stay_on_show_in_a_short_list() {
        let mut p = picker(false);
        p.indexing = false;
        p.is_dir = Box::new(|_| true);
        let sessions = (0..20)
            .map(|i| replied(&format!("s{i}"), "x", f64::from(i), &["the vehicle"], ""))
            .collect();
        p.set_sessions(sessions);
        type_text(&mut p, "/vechicle");
        p.key(Key::Down);
        assert!(matches!(p.selected(), Some(Row::Hit { .. })));
        let text: Vec<String> = screen(&mut p, true, NOW, WIDTH as u16, 15)
            .iter()
            .map(plain)
            .collect();
        // No room for the detail box over the path row, the close line, the tab row and two
        // sessions: the sessions fill the list instead
        assert!(text[4].contains("+ Open /vechicle"), "{text:#?}");
        assert!(
            !text
                .iter()
                .any(|t| t.contains('╭') && t.contains("prompts")),
            "{text:#?}"
        );
        assert_eq!(p.found_shown, 5);
        assert!(
            text.iter().any(|t| t.contains("No exact match")),
            "{text:#?}"
        );
    }

    #[test]
    fn results_fill_the_room_one_line_each() {
        let mut p = picker(false);
        p.indexing = false;
        let sessions = (0..20)
            .map(|i| {
                replied(
                    &format!("s{i}"),
                    &format!("s{i}"),
                    f64::from(i),
                    &["linkedin"],
                    "",
                )
            })
            .collect();
        p.set_sessions(sessions);
        type_text(&mut p, "linkedin");
        let text = panel_text(&mut p, WIDTH as u16 + 1);
        // The box, a blank line, then 17 lines of list: the tab row, 10 sessions of one line,
        // then a blank line and the detail box of three lines of text
        let hits = text.iter().filter(|t| t.contains(" · cv ")).count();
        assert_eq!(hits, 10, "{text:#?}");
        assert!(text[4].trim().starts_with("All 20"), "{text:#?}");
        assert!(text[14].starts_with(" ↓ ● s9 "), "{text:#?}");
        assert_eq!(text[15], "");
        assert!(text[16].starts_with(" ╭─ Prompts ─"), "{text:#?}");
        assert!(text[20].starts_with(" ╰─"), "{text:#?}");
        // The landing page fills its own room too
        assert_eq!(p.found_shown, 10);
    }

    /// The panel's lines as text, `width` columns wide.
    fn panel_text(p: &mut Picker, width: u16) -> Vec<String> {
        screen(p, true, NOW, width, 24).iter().map(plain).collect()
    }

    #[test]
    fn the_recent_entry_heads_the_list_and_opens_its_sessions_as_branches() {
        let mut p = recent_picker();
        let text = panel_text(&mut p, 80);
        assert_eq!(text[4], "  ▸ Recent sessions");
        assert_eq!(text[5].trim(), "─".repeat(77));
        assert!(text[6].starts_with("❯ ▸ api"), "{}", text[6]);
        p.key(Key::Recent);
        let text = panel_text(&mut p, 80);
        assert_eq!(text[4], "❯ ▾ Recent sessions");
        // The folders in a column, as the sessions found have them
        let at = |t: &str, name: &str| t.find(&format!(" · {name} ")).unwrap();
        assert!(text[5].starts_with("      ├ task 0 "), "{}", text[5]);
        assert!(text[5].ends_with(" 1m"), "{}", text[5]);
        assert!(
            text[6].starts_with("      ├ Banner options "),
            "{}",
            text[6]
        );
        assert!(
            text[7].starts_with("      └ Post on LinkedIn "),
            "{}",
            text[7]
        );
        assert_eq!(at(&text[5], "api"), at(&text[6], "cv"));
        assert_eq!(at(&text[6], "cv"), at(&text[7], "cv"));
        // A rule parts its sessions from the folders
        assert_eq!(text[8].trim(), "─".repeat(77));
        let shown = p.shown();
        let line = list_lines(&p, &shown, NOW, 20, 80);
        let name = line[0]
            .spans
            .iter()
            .find(|s| s.content == "Recent sessions")
            .unwrap();
        // Bold as a folder's name; lavender only because it is selected
        assert!(name.style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn the_recent_entry_sits_with_the_open_entries_with_no_rule_between() {
        let (_t, mut p, _) = home_picker();
        p.set_sessions(recent_picker().sessions().to_vec());
        p.key(Key::Entry(Root::Open));
        let shown = p.shown();
        let lines: Vec<String> = list_lines(&p, &shown, NOW, 20, 80)
            .iter()
            .map(plain)
            .collect();
        let at = lines
            .iter()
            .position(|l| l.contains("Recent sessions"))
            .unwrap();
        assert!(lines[at - 1].contains("workspace/"), "{lines:?}");
        assert!(lines[at + 1].contains('─'), "{lines:?}");
    }

    #[test]
    fn a_narrow_recent_line_cuts_the_title_before_the_folder() {
        let title = "Dashboard de terminal em Rust para dispositivos";
        let session = searchable("a", title, "/w/vehicle.k265", 7200.0, &[]);
        let line = recent_line(&session, false, false, NOW, WIDTH);
        let text = plain(&line);
        // Its age ends at the right edge, as a folder's does
        assert_eq!(cell_len(&line), WIDTH, "{text}");
        assert!(text.starts_with("     ├ Dashboard"), "{text}");
        assert!(text.contains("… · vehicle.k265 "), "{text}");
        assert!(text.ends_with(" 2h"), "{text}");
        let name = line
            .spans
            .iter()
            .find(|s| s.content == "vehicle.k265")
            .unwrap();
        assert_eq!(name.style, FAINT);
        // A folder name too long for its column is cut too
        let path = "/w/a-folder-with-a-really-long-name-indeed";
        let line = recent_line(
            &searchable("a", "short", path, 60.0, &[]),
            true,
            false,
            NOW,
            WIDTH,
        );
        assert!(cell_len(&line) <= WIDTH, "{}", plain(&line));
        assert!(
            plain(&line).starts_with("     └ short ") && plain(&line).contains(" · a-folder"),
            "{}",
            plain(&line)
        );
    }

    #[test]
    fn the_last_recent_line_on_show_marks_more_below() {
        let session = searchable("a", "short", "/w/api", 60.0, &[]);
        let line = recent_line(&session, true, true, NOW, WIDTH);
        assert!(
            plain(&line).starts_with("     ↓ short ") && plain(&line).contains(" · api "),
            "{}",
            plain(&line)
        );
    }

    #[test]
    fn hints_on_the_recent_rows_name_its_key_first() {
        let mut p = recent_picker();
        // On a folder, the recent key last of the entries' keys
        assert!(panel_footer(&mut p, 200)
            .ends_with("Ctrl+n to add a folder · Ctrl+o to open a folder · Ctrl+r to show recent"));
        p.key(Key::Up);
        assert_eq!(
            hint_texts(&mut p),
            ["Enter/→ to show sessions", "Esc to cancel"]
        );
        // As wide as the Alt+n popup on an 80-column terminal, no key is cut off
        assert_eq!(
            panel_footer(&mut p, 77),
            " Enter/→ to show sessions · Esc to clear search · Ctrl+r to show recent\n \
             Ctrl+n to add a folder · Ctrl+o to open a folder"
        );
        p.key(Key::Right);
        assert_eq!(
            hint_texts(&mut p),
            ["Enter/← to hide sessions", "Esc to cancel"]
        );
        p.key(Key::Down);
        assert_eq!(
            hint_texts(&mut p),
            ["Enter to resume", "← to hide sessions", "Esc to cancel"]
        );
        assert_eq!(
            panel_footer(&mut p, 77),
            " Enter to resume · ← to hide sessions · Esc to clear search\n Ctrl+r to hide recent · \
             Ctrl+n to add a folder · Ctrl+o to open a folder"
        );
    }
}
