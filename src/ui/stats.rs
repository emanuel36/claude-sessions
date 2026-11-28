//! The statistics blocks the sidebar and the landing page share: usage, today and the last 7
//! days, narrow at the bottom of the sidebar and wide on the landing page.
//!
//! Both say the same things in the same words; the wide one only shows more of them.

use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use serde::Deserialize;

use crate::claude::statusline::Quota;
use crate::ui::line::{
    cell_len, finish, ljust, push, rjust, start, truncate, width_of, BULLET, ELBOW, ELBOW_CELLS,
    INDENT,
};
use crate::ui::usage::{Day, Totals};
use crate::ui::words::{
    self, elbow, Bullet, BAR, CLAUDE, ERROR, INACTIVE, INK, STRONG, SUBTLE, SUCCESS,
};

/// The landing page's wide statistics: their width.
pub const PANEL_WIDTH: usize = 56;
/// The room inside the landing page's padding.
pub const PANEL_CONTENT: usize = PANEL_WIDTH - 2;
/// The title of the block of the last 7 days, narrow and wide.
const WEEK_TITLE: &str = "Last 7 days";
/// Active hours: a cell per hour, from no work to the busiest hour.
const HEAT: [&str; 5] = ["·", "░", "▒", "▓", "█"];
/// The hours the ruler under the active hours names, every 6 from midnight to midnight.
const RULED_HOURS: [usize; 5] = [0, 6, 12, 18, 24];
/// How many names the spend by folder and by model list.
const TOP_RANKED: usize = 4;
/// The most cells a ranked name takes; a shorter longest name takes less.
const RANKED_NAME: usize = 24;
/// The fewest cells a ranked bar keeps when the names are long.
const RANKED_BAR: usize = 8;
/// The cells a quota's percentage takes, right-aligned: ` 100%`.
const PCT_CELLS: usize = 5;
/// The cells a quota's reset time takes, right-aligned: `2d18h`.
const RESET_CELLS: usize = 5;

/// What the bottom of the sidebar shows: today, the quota and the week's spend.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Stats {
    /// The usage windows by name (`five_hour`, `seven_day`).
    pub limits: BTreeMap<String, Quota>,
    /// Dollars spent today.
    pub today: f64,
    /// `(date, dollars)` for each of the last 7 days, oldest first, today last.
    pub week: Vec<(NaiveDate, f64)>,
    /// What today's journal adds up to; `None` leaves the Today block out.
    pub day: Option<Day>,
    /// The week's totals, for the landing page's Last 7 days block.
    pub totals: Option<Totals>,
    /// Seconds sessions worked in each hour of the day over the last 7 days, for the landing
    /// page's week block.
    pub hours: Vec<f64>,
}

/// The blocks of the sidebar's statistics to show.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shown {
    /// The quota bars.
    pub(crate) usage: bool,
    /// Today's spend, lines, sessions and waiting.
    pub(crate) today: bool,
    /// The last 7 days' spend, a row per day.
    pub(crate) week: bool,
}

impl Shown {
    /// Every block.
    pub(crate) const ALL: Shown = Shown {
        usage: true,
        today: true,
        week: true,
    };
}

/// A statistics block's `•` line: its name, and its total on the right.
fn block(title: &str, value: &str, content: usize) -> Line<'static> {
    Bullet {
        mark: BULLET,
        mark_style: CLAUDE,
        title,
        title_style: STRONG,
        value,
        value_style: STRONG,
        base: Style::new(),
        content,
    }
    .line()
}

/// `value` as a horizontal bar scaled so `top` fills `cells`.
///
/// Any value above zero shows at least one cell; the scaled length rounds half to even.
fn hbar(value: f64, top: f64, cells: usize) -> String {
    let filled = if top != 0.0 {
        (value / top * cells as f64).round_ties_even()
    } else {
        0.0
    };
    let least = if value > 0.0 { 1.0 } else { 0.0 };
    BAR.repeat(filled.min(cells as f64).max(least) as usize)
}

/// Appends a chart bar for `value` scaled to `top`, padded so `value_text` ends the line at
/// `content` cells.
fn push_bar(line: &mut Line<'static>, value: f64, top: f64, value_text: &str, content: usize) {
    let used = cell_len(line).saturating_sub(1) + 1 + width_of(value_text);
    let cells = content.saturating_sub(used);
    push(line, ljust(&hbar(value, top, cells), cells + 1), CLAUDE);
}

/// A `⎿` line with the lines added and removed.
fn changed(added: u64, removed: u64) -> Line<'static> {
    let mut line = elbow(true, Style::new());
    push(&mut line, format!("+{}", words::thousands(added)), SUCCESS);
    push(&mut line, format!(" −{}", words::thousands(removed)), ERROR);
    push(&mut line, " lines", INACTIVE);
    line
}

/// Sessions and the time they waited on you, as `4 sessions · ⏳ 12m`.
fn sessions_waited(sessions: u32, waited: f64) -> String {
    let plural = if sessions == 1 { "" } else { "s" };
    format!("{sessions} session{plural} · ⏳ {}", words::span(waited))
}

/// The lines changed, then the sessions and the time they waited on you: on the lines' row
/// when they fit, else on a row of their own. Each row is cut to the content.
fn activity_lines(
    added: u64,
    removed: u64,
    sessions: u32,
    waited: f64,
    content: usize,
) -> Vec<Line<'static>> {
    let mut lines_changed = changed(added, removed);
    let said = sessions_waited(sessions, waited);
    if cell_len(&lines_changed) - 1 + 3 + width_of(&said) <= content {
        push(&mut lines_changed, format!(" · {said}"), INACTIVE);
        return vec![lines_changed];
    }
    truncate(&mut lines_changed, 1 + content);
    let mut counts = elbow(false, Style::new());
    let room = content.saturating_sub(ELBOW_CELLS);
    push(&mut counts, words::fit(&said, room), INACTIVE);
    vec![lines_changed, counts]
}

/// Today: its spend, the lines changed, the sessions and the time spent waiting.
fn today_lines(day: &Day, spent: f64, content: usize) -> Vec<Line<'static>> {
    let head = block("Today", &words::money(Some(spent)), content);
    let rows = activity_lines(day.added, day.removed, day.sessions, day.waited, content);
    std::iter::once(head).chain(rows).collect()
}

/// Usage: the 5-hour and 7-day quota bars, with when each resets against the right edge;
/// none without quota.
fn usage_lines(limits: &BTreeMap<String, Quota>, now: f64, content: usize) -> Vec<Line<'static>> {
    let quotas: Vec<(&str, &Quota, String)> = [("5h", "five_hour"), ("7d", "seven_day")]
        .into_iter()
        .filter_map(|(label, key)| {
            let quota = limits.get(key)?;
            Some((label, quota, words::span(quota.resets_at - now)))
        })
        .collect();
    // The room the longest reset takes, so both bars end in the same column
    let reset_cells = quotas
        .iter()
        .map(|(.., reset)| width_of(reset))
        .fold(RESET_CELLS, usize::max);
    let cells = content.saturating_sub(ELBOW_CELLS + 3 + PCT_CELLS + 1 + reset_cells);
    let mut lines = Vec::new();
    for (label, quota, reset) in quotas {
        let mut line = elbow(lines.is_empty(), Style::new());
        push(&mut line, format!("{label} "), INACTIVE);
        line.spans.extend(words::bar(quota.pct, cells));
        let pct = quota.pct.round_ties_even() as i64;
        push(
            &mut line,
            rjust(&format!("{pct}%"), PCT_CELLS),
            Style::new(),
        );
        push(
            &mut line,
            format!(" {}", rjust(&reset, reset_cells)),
            INACTIVE,
        );
        lines.push(line);
    }
    if !lines.is_empty() {
        lines.insert(0, block("Usage", "", content));
    }
    lines
}

/// The week's spend; Python's sum starts from the integer 0, so an empty week is $0.00, never
/// -0.00.
fn week_total(week: &[(NaiveDate, f64)]) -> f64 {
    week.iter().fold(0.0, |sum, (_, v)| sum + v)
}

/// A row per day, named with three letters, with a bar scaled to the most expensive one; none
/// for a week with no spend.
fn day_rows(week: &[(NaiveDate, f64)], content: usize) -> Vec<Line<'static>> {
    let top = week.iter().map(|(_, v)| *v).fold(0.0, f64::max);
    if top <= 0.0 {
        return Vec::new();
    }
    let values: Vec<String> = week.iter().map(|(_, v)| words::money(Some(*v))).collect();
    let value_cells = values.iter().map(|v| width_of(v)).max().unwrap_or(0);
    let mut lines = Vec::new();
    for ((day, dollars), value) in week.iter().zip(&values) {
        let weekday = day.weekday().num_days_from_monday() as usize;
        let mut line = elbow(false, Style::new());
        push(
            &mut line,
            format!("{} ", words::WEEKDAYS[weekday]),
            INACTIVE,
        );
        let value = rjust(value, value_cells);
        push_bar(&mut line, *dollars, top, &value, content);
        push(&mut line, value, INACTIVE);
        lines.push(line);
    }
    lines
}

/// Turns the first of a block's indented lines into its `⎿` line.
fn hook_first(lines: &mut [Line<'static>]) {
    if let Some(span) = lines.first_mut().and_then(|l| l.spans.get_mut(1)) {
        if span.content == INDENT {
            *span = Span::styled(ELBOW, SUBTLE);
        }
    }
}

/// The sidebar's last 7 days: the total, then a row per day, or only the total with no spend.
fn chart_lines(week: &[(NaiveDate, f64)], content: usize) -> Vec<Line<'static>> {
    let mut rows = day_rows(week, content);
    hook_first(&mut rows);
    let head = block(WEEK_TITLE, &words::money(Some(week_total(week))), content);
    std::iter::once(head).chain(rows).collect()
}

/// The dollars by model added up by the name the screens give each one ([`words::model_name`]),
/// most expensive first; equal ones keep their order.
fn by_name(models: &[(String, f64)]) -> Vec<(String, f64)> {
    let mut named: Vec<(String, f64)> = Vec::new();
    for (model, dollars) in models {
        let name = words::model_name(model);
        match named.iter_mut().find(|(n, _)| *n == name) {
            Some(entry) => entry.1 += dollars,
            None => named.push((name, *dollars)),
        }
    }
    named.sort_by(|a, b| b.1.total_cmp(&a.1));
    named
}

/// What cost most this week, by name, with a bar scaled to the first.
///
/// The names take the longest one's width, up to [`RANKED_NAME`] cells and as much as leaves
/// the bars [`RANKED_BAR`] cells; the bars take the rest.
///
/// # Arguments
/// * `ranked`: `(name, dollars)` pairs, most expensive first; the first [`TOP_RANKED`] show.
/// * `content`: columns available.
fn ranked_rows(ranked: &[(String, f64)], content: usize) -> Vec<Line<'static>> {
    let shown = &ranked[..ranked.len().min(TOP_RANKED)];
    let Some((_, top)) = shown.first() else {
        return Vec::new();
    };
    let values: Vec<String> = shown.iter().map(|(_, v)| words::money(Some(*v))).collect();
    let value_cells = values.iter().map(|v| width_of(v)).max().unwrap_or(0);
    let room = content.saturating_sub(ELBOW_CELLS + 1 + RANKED_BAR + 1 + value_cells);
    let longest = shown.iter().map(|(n, _)| width_of(n)).max().unwrap_or(0);
    let name_cells = longest.min(RANKED_NAME).min(room);
    let mut lines = Vec::new();
    for ((name, dollars), value) in shown.iter().zip(&values) {
        let mut line = elbow(false, Style::new());
        let name = ljust(&words::fit(name, name_cells), name_cells + 1);
        push(&mut line, name, INK);
        let value = rjust(value, value_cells);
        push_bar(&mut line, *dollars, *top, &value, content);
        push(&mut line, value, INACTIVE);
        lines.push(line);
    }
    lines
}

/// The ruler under the active hours, `per_hour` cells to an hour: each hour of
/// [`RULED_HOURS`] at its cell, the last ending with the last hour's cells.
fn hours_ruler(per_hour: usize) -> String {
    let cells = 24 * per_hour;
    let mut ruler = vec![' '; cells];
    for hour in RULED_HOURS {
        let label: Vec<char> = hour.to_string().chars().collect();
        let at = (hour * per_hour).min(cells - label.len());
        ruler[at..at + label.len()].copy_from_slice(&label);
    }
    ruler.into_iter().collect()
}

/// The hours of the day, darker the longer sessions worked in each, ruled under them; two
/// cells an hour when `content` has room for them, else one.
///
/// # Arguments
/// * `hours`: seconds sessions worked in each hour of the day, midnight first; none drawn
///   without any work.
/// * `content`: columns available.
fn hours_lines(hours: &[f64], content: usize) -> Vec<Line<'static>> {
    let top = hours.iter().copied().fold(0.0, f64::max);
    if top == 0.0 {
        return Vec::new();
    }
    let per_hour = if content >= ELBOW_CELLS + 48 { 2 } else { 1 };
    let darkest = (HEAT.len() - 1) as f64;
    let mut line = elbow(false, Style::new());
    for &seconds in hours {
        if seconds == 0.0 {
            push(&mut line, HEAT[0].repeat(per_hour), SUBTLE);
            continue;
        }
        // Rounded up, so any work shows
        let level = -words::floor_div(-seconds * darkest, top);
        let cell = HEAT[level.clamp(0.0, darkest) as usize];
        push(&mut line, cell.repeat(per_hour), CLAUDE);
    }
    let mut ruler = elbow(false, Style::new());
    push(&mut ruler, hours_ruler(per_hour), INACTIVE);
    vec![line, ruler]
}

/// A heading inside a block: an indented rule to the right edge with `title` in it, as
/// `── Hours ──────`.
fn heading(title: &str, content: usize) -> Line<'static> {
    let mut line = elbow(false, Style::new());
    push(&mut line, "── ", SUBTLE);
    push(&mut line, title, CLAUDE);
    let rest = content.saturating_sub(ELBOW_CELLS + 4 + width_of(title));
    push(&mut line, format!(" {}", "─".repeat(rest)), SUBTLE);
    line
}

/// The landing page's last 7 days in one block: the spend, the lines, sessions and waiting,
/// then the hours worked, the spend per day, by folder and, with `models`, by model.
///
/// A part with nothing to show is left out with its heading.
fn week_lines(stats: &Stats, content: usize, models: bool) -> Vec<Line<'static>> {
    let total = words::money(Some(week_total(&stats.week)));
    let mut rows = Vec::new();
    let mut parts = vec![
        ("Hours", hours_lines(&stats.hours, content)),
        ("Per day", day_rows(&stats.week, content)),
    ];
    if let Some(totals) = &stats.totals {
        rows.extend(activity_lines(
            totals.added,
            totals.removed,
            totals.sessions,
            totals.waited,
            content,
        ));
        parts.push(("By folder", ranked_rows(&totals.by_project, content)));
        if models {
            parts.push(("By model", ranked_rows(&by_name(&totals.by_model), content)));
        }
    }
    for (title, lines) in parts.into_iter().filter(|(_, l)| !l.is_empty()) {
        rows.push(heading(title, content));
        rows.extend(lines);
    }
    hook_first(&mut rows);
    std::iter::once(block(WEEK_TITLE, &total, content))
        .chain(rows)
        .collect()
}

/// The lines of the blocks that have any, a blank line between them.
fn spaced(blocks: Vec<Vec<Line<'static>>>) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for block in blocks.into_iter().filter(|b| !b.is_empty()) {
        if !lines.is_empty() {
            lines.push(start(Style::new()));
        }
        lines.extend(block);
    }
    lines
}

/// Usage, Today and `last` as `shown` picks them (Today only with a day to show), a blank line
/// between blocks; each line is padded to `content + 2` cells.
fn blocks(
    stats: &Stats,
    now: f64,
    content: usize,
    shown: Shown,
    last: Vec<Line<'static>>,
) -> Vec<Line<'static>> {
    let mut blocks = Vec::new();
    if shown.usage {
        blocks.push(usage_lines(&stats.limits, now, content));
    }
    if let Some(day) = stats.day.as_ref().filter(|_| shown.today) {
        blocks.push(today_lines(day, stats.today, content));
    }
    if shown.week {
        blocks.push(last);
    }
    spaced(blocks)
        .into_iter()
        .map(|l| finish(l, content))
        .collect()
}

/// The narrow statistics' blocks that `shown` picks, under a blank line and with one between
/// blocks; nothing, not even the blank line, when none has lines.
///
/// # Arguments
/// * `stats`: what to show.
/// * `now`: current time as a Unix timestamp.
/// * `content`: columns available; each line is padded to `content + 2` cells.
/// * `shown`: the blocks to show.
pub(crate) fn narrow_lines(
    stats: &Stats,
    now: f64,
    content: usize,
    shown: Shown,
) -> Vec<Line<'static>> {
    let chart = chart_lines(&stats.week, content);
    let lines = blocks(stats, now, content, shown, chart);
    if lines.is_empty() {
        return lines;
    }
    std::iter::once(finish(start(Style::new()), content))
        .chain(lines)
        .collect()
}

/// The statistics at the bottom, under a blank line and with one between blocks: Usage,
/// Today and the last 7 days.
///
/// # Arguments
/// * `stats`: what to show.
/// * `now`: current time as a Unix timestamp.
/// * `content`: columns available; each line is padded to `content + 2` cells.
/// * `today`: whether to show the Today block; it goes first when room is short.
pub fn stats_lines(stats: &Stats, now: f64, content: usize, today: bool) -> Vec<Line<'static>> {
    narrow_lines(
        stats,
        now,
        content,
        Shown {
            today,
            ..Shown::ALL
        },
    )
}

/// The landing page's wide statistics, a blank line between blocks: Usage, Today, and the
/// last 7 days in one block, by model only with `models`. Each line is padded to
/// `content + 2` cells.
pub fn panel_lines(stats: &Stats, now: f64, content: usize, models: bool) -> Vec<Line<'static>> {
    blocks(
        stats,
        now,
        content,
        Shown::ALL,
        week_lines(stats, content, models),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use chrono::{Days, NaiveDate};
    use ratatui::text::Line;

    use crate::claude::statusline::Quota;
    use crate::ui::line::{cell_len, plain};
    use crate::ui::stats::{
        by_name, hbar, hours_lines, hours_ruler, narrow_lines, panel_lines, ranked_rows,
        stats_lines, today_lines, Shown, Stats, PANEL_WIDTH,
    };
    use crate::ui::usage::{Day, Totals};

    /// 2026-11-03 14:07:00 UTC, a Tuesday; a multiple of 5 s, so the spinner is at frame 0.
    pub(crate) const NOW: f64 = 1_793_714_820.0;
    /// The sidebar's room inside its padding.
    use crate::ui::sidebar::CONTENT;

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 3).unwrap()
    }

    pub(crate) fn limits() -> std::collections::BTreeMap<String, Quota> {
        [
            ("five_hour", 58.0, NOW + 2.0 * 3600.0 + 33.0 * 60.0),
            // 2026-11-06 09:00
            ("seven_day", 31.0, NOW + 240_780.0),
        ]
        .into_iter()
        .map(|(k, pct, resets_at)| (k.to_owned(), Quota { pct, resets_at }))
        .collect()
    }

    pub(crate) fn week() -> Vec<(NaiveDate, f64)> {
        [0.0, 2.0, 4.0, 6.0, 8.0, 1.0, 3.0]
            .into_iter()
            .enumerate()
            .map(|(i, v)| {
                (
                    today().checked_sub_days(Days::new(6 - i as u64)).unwrap(),
                    v,
                )
            })
            .collect()
    }

    pub(crate) fn stats() -> Stats {
        Stats {
            limits: limits(),
            today: 9.59,
            week: week(),
            ..Stats::default()
        }
    }

    /// The content columns of each line, without the padding or trailing spaces.
    pub(crate) fn body(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| {
                let text: String = plain(l).chars().skip(1).take(CONTENT).collect();
                text.trim_end().to_owned()
            })
            .collect()
    }

    pub(crate) fn day(added: u64, removed: u64, sessions: u32, waited: f64) -> Day {
        Day {
            added,
            removed,
            sessions,
            waited,
        }
    }

    pub(crate) fn strs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn a_week_with_no_spend_shows_only_its_title() {
        let empty = Stats {
            week: week().into_iter().map(|(d, _)| (d, 0.0)).collect(),
            ..Stats::default()
        };
        let b = body(&stats_lines(&empty, NOW, CONTENT, true));
        assert_eq!(b, strs(&["", "• Last 7 days         $0.00"]));
        // The wide block leaves out its per-day part too
        let wide: Vec<String> = panel_lines(&empty, NOW, PANEL_WIDTH - 2, true)
            .iter()
            .map(|l| plain(l).trim_end().to_owned())
            .collect();
        assert_eq!(
            wide,
            strs(&[" • Last 7 days                                    $0.00"])
        );
    }

    #[test]
    fn the_sidebar_chart_shows_cents_and_three_letter_days() {
        let b = body(&stats_lines(&stats(), NOW, CONTENT, true));
        assert_eq!(
            b[b.len() - 8..],
            strs(&[
                "• Last 7 days        $24.00",
                "  ⎿  Wed              $0.00",
                "     Thu ━━━          $2.00",
                "     Fri ━━━━━━       $4.00",
                "     Sat ━━━━━━━━━    $6.00",
                "     Sun ━━━━━━━━━━━━ $8.00",
                "     Mon ━━           $1.00",
                "     Tue ━━━━         $3.00",
            ])[..]
        );
        // A big spend still fits the 27 cells
        let rich = Stats {
            week: week().into_iter().map(|(d, v)| (d, v * 150.0)).collect(),
            ..Stats::default()
        };
        let lines = stats_lines(&rich, NOW, CONTENT, true);
        assert!(lines.iter().all(|l| cell_len(l) == CONTENT + 2));
        assert!(body(&lines).last().unwrap().ends_with(" $450.00"));
    }

    #[test]
    fn the_quota_resets_end_against_the_right_edge() {
        let mut limits = limits();
        limits.get_mut("five_hour").unwrap().resets_at = NOW + 30.0;
        let stats = Stats {
            limits,
            ..Stats::default()
        };
        let b = body(&stats_lines(&stats, NOW, CONTENT, true));
        assert_eq!(
            b[1..4],
            strs(&[
                "• Usage",
                "  ⎿  5h ━━━━━━━━  58%   <1m",
                "     7d ━━━━━━━━  31% 2d18h",
            ])[..]
        );
        let edge = |l: &str| l.chars().count();
        assert_eq!(edge(&b[2]), edge(b.last().unwrap()));
    }

    #[test]
    fn narrow_lines_show_the_blocks_asked_for() {
        let stats = Stats {
            day: Some(day(1, 2, 3, 60.0)),
            ..stats()
        };
        let shown = |usage, today, week| {
            let lines = narrow_lines(&stats, NOW, CONTENT, Shown { usage, today, week });
            body(&lines)
                .into_iter()
                .filter(|l| l.starts_with('•'))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            shown(true, true, true),
            strs(&[
                "• Usage",
                "• Today               $9.59",
                "• Last 7 days        $24.00"
            ])
        );
        assert_eq!(shown(true, false, false), strs(&["• Usage"]));
        assert!(narrow_lines(
            &stats,
            NOW,
            CONTENT,
            Shown {
                usage: false,
                today: false,
                week: false
            }
        )
        .is_empty());
    }

    #[test]
    fn an_empty_journal_shows_a_positive_zero_spend() {
        let dir = tempfile::tempdir().unwrap();
        let mut reader = crate::ui::usage::Reader::in_dir(dir.path().to_path_buf());
        let totals = reader.totals(&[], 0, NOW).clone();
        let stats = Stats {
            today: totals.today,
            week: totals.days,
            day: Some(Day::default()),
            ..Stats::default()
        };
        let b = body(&stats_lines(&stats, NOW, CONTENT, true));
        assert_eq!(b[1], "• Today               $0.00");
        assert_eq!(b.last().unwrap(), "• Last 7 days         $0.00");
        assert!(!b.iter().any(|l| l.contains('-')), "{b:#?}");
    }

    #[test]
    fn hbar_draws_at_least_one_cell_for_any_spend() {
        assert_eq!(hbar(1.0, 2.0, 4), "━━");
        assert_eq!(hbar(0.001, 100.0, 4), "━");
        assert_eq!(hbar(0.0, 0.0, 4), "");
    }

    #[test]
    fn hbar_rounds_half_to_even() {
        // round(2.5) == 2 in Python
        assert_eq!(hbar(5.0, 8.0, 4), "━━");
    }

    #[test]
    fn the_panel_puts_the_week_in_one_block() {
        let by = [
            ("claude-sessions", 18.4),
            ("api", 9.3),
            ("dotfiles", 2.1),
            ("notes", 2.0),
            ("x", 1.0),
        ];
        let mut hours = vec![0.0; 24];
        hours[9] = 3600.0;
        let totals = Totals {
            by_project: by.iter().map(|(n, v)| ((*n).into(), *v)).collect(),
            by_model: vec![
                ("Opus 5.5".into(), 20.0),
                ("claude-opus-4-6".into(), 1.0),
                ("Sonnet 5.5".into(), 4.0),
            ],
            added: 8940,
            removed: 2115,
            sessions: 38,
            waited: 4320.0,
            ..Totals::default()
        };
        let mut stats = Stats {
            day: Some(day(1376, 58, 4, 720.0)),
            totals: Some(totals),
            hours,
            ..stats()
        };
        let rendered = panel_lines(&stats, NOW, PANEL_WIDTH - 2, true);
        assert!(rendered.iter().all(|l| cell_len(l) == PANEL_WIDTH));
        let lines: Vec<String> = rendered
            .iter()
            .map(|l| plain(l).trim_end().to_owned())
            .collect();
        assert_eq!(
            lines[..13],
            strs(&[
                " • Usage",
                &lines[1],
                &lines[2],
                "",
                " • Today                                          $9.59",
                "   ⎿  +1,376 −58 lines · 4 sessions · ⏳ 12m",
                "",
                " • Last 7 days                                   $24.00",
                "   ⎿  +8,940 −2,115 lines · 38 sessions · ⏳ 1h12",
                &rule("      ", "Hours"),
                &format!("      {}██{}", "··".repeat(9), "··".repeat(14)),
                &format!(
                    "      0{0}6{0}12{1}18{2}24",
                    " ".repeat(11),
                    " ".repeat(10),
                    " ".repeat(8)
                ),
                &rule("      ", "Per day"),
            ])[..]
        );
        // Both resets end against the right edge, as the totals do
        assert!(lines[1].ends_with("58%  2h33"));
        assert!(lines[2].ends_with("31% 2d18h"));
        let edge = |l: &str| l.chars().count();
        assert_eq!(edge(&lines[1]), edge(&lines[4]));
        assert_eq!(edge(&lines[2]), edge(&lines[4]));
        assert_eq!(
            lines[13],
            "      Wed                                         $0.00"
        );
        assert!(lines[17].ends_with("━ $8.00"));
        assert_eq!(lines[20], rule("      ", "By folder"));
        assert!(lines[21].starts_with("      claude-sessions ━") && lines[21].ends_with("$18.40"));
        assert!(!lines.iter().any(|l| l.contains(" x ")));
        let n = lines.len();
        assert_eq!(lines[n - 3], rule("      ", "By model"));
        // Models by family, Opus 5.5 and Opus 4.6 added up
        assert!(lines[n - 2].starts_with("      Opus   ━") && lines[n - 2].ends_with("$21.00"));
        assert!(lines[n - 1].starts_with("      Sonnet ━") && lines[n - 1].ends_with("$4.00"));
        // No work recorded this week: no hours, nor their heading
        stats.hours = vec![0.0; 24];
        assert_eq!(panel_lines(&stats, NOW, PANEL_WIDTH - 2, true).len(), n - 3);
        // Without models their part goes
        assert_eq!(
            panel_lines(&stats, NOW, PANEL_WIDTH - 2, false).len(),
            n - 3 - 3
        );
        // Without the week's totals the per-day rows start the block
        stats.totals = None;
        let bare: Vec<String> = panel_lines(&stats, NOW, PANEL_WIDTH - 2, true)
            .iter()
            .map(|l| plain(l).trim_end().to_owned())
            .collect();
        assert_eq!(bare[bare.len() - 8], rule("   ⎿  ", "Per day"));
    }

    #[test]
    fn active_hours_shade_each_hour_by_the_busiest() {
        let mut hours = vec![0.0; 24];
        hours[9] = 3600.0;
        hours[10] = 1800.0;
        hours[14] = 100.0;
        let lines: Vec<String> = hours_lines(&hours, CONTENT)
            .iter()
            .map(|l| {
                plain(l)
                    .chars()
                    .skip(1)
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect();
        assert_eq!(
            lines[0],
            format!("     {}█▒···░{}", "·".repeat(9), "·".repeat(9))
        );
        assert_eq!(lines[1], "     0     6     12    18  24");
        assert!(hours_lines(&[0.0; 24], CONTENT).is_empty());
        // With room for two cells an hour each hour takes two
        let wide = hours_lines(&hours, PANEL_WIDTH - 2);
        assert_eq!(cell_len(&wide[0]), 1 + 5 + 48);
        assert!(plain(&wide[0]).contains("██▒▒······░░"));
    }

    #[test]
    fn the_hours_ruler_ends_with_24_under_the_last_hour() {
        assert_eq!(hours_ruler(1), "0     6     12    18  24");
        let wide = hours_ruler(2);
        assert_eq!(wide.len(), 48);
        assert_eq!(wide.find("12"), Some(24));
        assert!(wide.ends_with("18        24"));
    }

    #[test]
    fn ranked_names_take_the_longest_names_width_up_to_a_cap() {
        let names = |ranked: &[(&str, f64)]| -> Vec<String> {
            let ranked: Vec<(String, f64)> =
                ranked.iter().map(|(n, v)| ((*n).to_owned(), *v)).collect();
            ranked_rows(&ranked, PANEL_WIDTH - 2)
                .iter()
                .map(|l| plain(l).trim_end().to_owned())
                .collect()
        };
        let short = names(&[("api", 2.0), ("docs", 1.0)]);
        assert!(short[0].starts_with("      api  ━"), "{short:#?}");
        let long = names(&[("a-very-long-folder-name-for-the-list", 2.0), ("api", 1.0)]);
        assert!(
            long[0].starts_with("      a-very-long-folder-name… ━"),
            "{long:#?}"
        );
        assert!(long[1].starts_with(&format!("      api{}━", " ".repeat(22))));
        assert!(long
            .iter()
            .all(|l| l.chars().count() == 1 + PANEL_WIDTH - 2));
    }

    #[test]
    fn models_add_up_by_family() {
        let models = [
            ("claude-sonnet-4-6".to_owned(), 1.0),
            ("Opus 5.5".to_owned(), 2.0),
            ("claude-opus-4-6".to_owned(), 0.5),
            ("claude-new-1".to_owned(), 0.25),
        ];
        assert_eq!(
            by_name(&models),
            vec![
                ("Opus".to_owned(), 2.5),
                ("Sonnet".to_owned(), 1.0),
                ("new-1".to_owned(), 0.25),
            ]
        );
    }

    #[test]
    fn today_lines_fit_the_column_with_big_numbers() {
        let big = day(1_234_567, 7_654_321, 123, 99.0 * 3600.0);
        let lines = today_lines(&big, 1234.5, CONTENT);
        assert!(lines.iter().all(|l| cell_len(l) <= 1 + CONTENT));
        assert_eq!(lines.len(), 3);
        assert_eq!(body(&lines)[2], "     123 sessions · ⏳ 4d0…");
    }

    /// A heading of the landing page's week block, after `lead`.
    fn rule(lead: &str, title: &str) -> String {
        let rest = PANEL_WIDTH - 2 - 9 - title.len();
        format!("{lead}── {title} {}", "─".repeat(rest))
    }
}
