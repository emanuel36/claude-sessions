//! Spend, lines and activity totals for the sidebar and the landing page.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use chrono::{DateTime, Days as ChronoDays, Local, NaiveDate, NaiveTime, TimeZone, Timelike, Utc};
use serde::Deserialize;

use crate::claude::history::HistorySession;
use crate::claude::spend::ModelSpend;
use crate::core::journal::{
    day_costs, day_of, journal_dir, session_model_costs, window_totals, DayReader, Days,
    SessionTotals, ENDED,
};
use crate::core::state::{Status, NEEDS_YOU};

/// Days of spend the sidebar shows, today included.
const WEEK_DAYS: u64 = 7;
/// The longest a working session goes without an event and still counts as working, in
/// seconds. A longer silence is a suspended machine or a session killed mid-turn, which writes
/// no event to end its turn; the silences of real turns stay well under it.
const MAX_SILENCE: f64 = 3600.0;
/// The most a wait still going counts, in seconds. A session killed while it waited (a crash, a
/// lost server) writes no next status, and its last wait would otherwise grow for days.
const MAX_OPEN_WAIT: f64 = 86_400.0;

/// What today's journal adds up to.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Day {
    /// Lines added today.
    pub added: u64,
    /// Lines removed today.
    pub removed: u64,
    /// Sessions that had an event today other than ending.
    pub sessions: u32,
    /// Seconds sessions spent blocked on the user, an approval or an answer.
    pub waited: f64,
}

/// What the journal adds up to over the last week.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Totals {
    /// Dollars spent today.
    pub today: f64,
    /// Dollars by folder name, most expensive first.
    pub by_project: Vec<(String, f64)>,
    /// Dollars by model, most expensive first.
    pub by_model: Vec<(String, f64)>,
    /// Lines added over the week.
    pub added: u64,
    /// Lines removed over the week.
    pub removed: u64,
    /// Sessions that added anything over the week.
    pub sessions: u32,
    /// Seconds sessions spent blocked on the user over the week, up to the last call.
    pub waited: f64,
    /// Dollars of each session over the week.
    pub per_session: HashMap<String, f64>,
    /// What each of the last 7 days cost, oldest first, today last.
    pub days: Vec<(NaiveDate, f64)>,
    /// What each session added from today on, for the lines of the day.
    pub(crate) today_by_session: HashMap<String, SessionTotals>,
}

/// What a [`Totals`] was computed from.
#[derive(Debug, PartialEq)]
struct Key {
    days: Vec<NaiveDate>,
    generations: Vec<u64>,
    history_gen: u64,
}

/// Reads the journal's last days, keeping the days' readers between calls.
#[derive(Debug, Default)]
pub struct Reader {
    dir: Option<PathBuf>,
    journals: BTreeMap<NaiveDate, DayReader>,
    key: Option<Key>,
    totals: Totals,
    /// The waits of the week and of today, read again with the totals.
    week_waits: Waits,
    today_waits: Waits,
    /// Splits each session's spend between its models; without it, a session's spend goes to
    /// the model its status line names.
    split: Option<ModelSpend>,
}

impl Reader {
    /// Returns a reader of the journal in the state directory.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a reader of the day files in `dir`.
    #[cfg(test)]
    pub fn in_dir(dir: PathBuf) -> Self {
        Self {
            dir: Some(dir),
            ..Self::default()
        }
    }

    /// Splits each session's spend by model with `split`, which reads its transcripts; only the
    /// landing page shows the spend by model, so only it pays for the reading.
    pub fn split_models(mut self, split: ModelSpend) -> Self {
        self.split = Some(split);
        self
    }

    /// Returns the cost, lines and sessions of today and of the last 7 days.
    ///
    /// The result is computed again only when a day's events changed or `history_gen` did.
    ///
    /// # Arguments
    /// * `history`: the sessions of the prompt history, to name each one's folder.
    /// * `history_gen`: a number that changes when `history` does.
    /// * `now`: current time as a Unix timestamp.
    pub fn totals(&mut self, history: &[HistorySession], history_gen: u64, now: f64) -> &Totals {
        self.totals_in(history, history_gen, now, &Local)
    }

    fn totals_in<Tz: TimeZone>(
        &mut self,
        history: &[HistorySession],
        history_gen: u64,
        now: f64,
        tz: &Tz,
    ) -> &Totals {
        let Some(today) = day_of(now, tz) else {
            return &self.totals;
        };
        let days: Vec<NaiveDate> = (0..=WEEK_DAYS)
            .rev()
            .filter_map(|n| today.checked_sub_days(ChronoDays::new(n)))
            .collect();
        let Some(&first) = days.get(1) else {
            return &self.totals;
        };
        self.journals.retain(|d, _| days.contains(d));
        let dir = self.dir.clone().unwrap_or_else(journal_dir);
        for &d in &days {
            self.journals.entry(d).or_default().read_in(&dir, d);
        }
        // A reader's generation moves only when its file grew: nothing new, nothing to redo
        let key = Key {
            days,
            generations: self.journals.values().map(DayReader::generation).collect(),
            history_gen,
        };
        if self.key.as_ref() != Some(&key) {
            let split = &mut self.split;
            let mut estimate = |id: &str, cwd: &str| match split {
                Some(s) => s.estimate(id, cwd),
                None => HashMap::new(),
            };
            self.totals = sum_up(
                &events_of(&self.journals),
                history,
                first,
                today,
                &mut estimate,
            );
            if let Some(split) = &mut self.split {
                split.save();
            }
            let events = events_of(&self.journals);
            let start = |day| midnight_of(day, tz).unwrap_or(now);
            self.week_waits = Waits::from(&events, first, start(first));
            self.today_waits = Waits::from(&events, today, start(today));
            self.key = Some(key);
        }
        // A wait still going grows with the time, whether or not the journal changed
        self.totals.waited = self.week_waits.at(now);
        &self.totals
    }

    /// Returns the seconds sessions worked in each hour of the day over the last 7 days,
    /// today included, midnight first.
    ///
    /// Reads what [`Reader::totals`] read last, so call it after `totals` in the same tick.
    pub fn hours(&self, now: f64) -> [f64; 24] {
        self.hours_in(now, &Local)
    }

    fn hours_in<Tz: TimeZone>(&self, now: f64, tz: &Tz) -> [f64; 24] {
        let Some(first) = day_of(now, tz)
            .and_then(|today| today.checked_sub_days(ChronoDays::new(WEEK_DAYS - 1)))
        else {
            return [0.0; 24];
        };
        working_hours_in(&events_of(&self.journals), first, now, tz)
    }

    /// Returns today's lines, sessions and waiting.
    ///
    /// Reads what [`Reader::totals`] read last, so call it after `totals` in the same tick.
    pub fn day(&self, now: f64) -> Day {
        self.day_in(now, &Local)
    }

    fn day_in<Tz: TimeZone>(&self, now: f64, tz: &Tz) -> Day {
        let Some(today) = day_of(now, tz) else {
            return Day::default();
        };
        if !self.journals.contains_key(&today) {
            return Day::default();
        }
        // The lines need the whole week's costs, which `totals` added up once
        let known = &self.totals.today_by_session;
        let mut day = day_summary(&events_of(&self.journals), today, Some(known));
        day.waited = self.today_waits.at(now);
        day
    }
}

fn events_of(journals: &BTreeMap<NaiveDate, DayReader>) -> Days<'_> {
    journals.iter().map(|(&d, r)| (d, r.events())).collect()
}

/// What a session's models cost, estimated from its id and folder: `{model: dollars}`.
type Estimate<'a> = dyn FnMut(&str, &str) -> HashMap<String, f64> + 'a;

/// Adds up the window from `first` on: the week's costs, lines and sessions.
///
/// A session's spend goes to its models in the proportions `estimate` gives; with no estimate,
/// to the model of each event that raised it.
fn sum_up(
    events: &Days,
    history: &[HistorySession],
    first: NaiveDate,
    today: NaiveDate,
    estimate: &mut Estimate<'_>,
) -> Totals {
    let week = window_totals(events, first);
    let cwds: HashMap<&str, &str> = history
        .iter()
        .map(|s| (s.id.as_str(), s.cwd.as_str()))
        .collect();
    // Sessions in the order they first show a cost, so ties rank the same on every run
    let mut seen = HashSet::new();
    let mut order = Vec::new();
    for e in events.range(first..).flat_map(|(_, evs)| evs.iter()) {
        if e.cost.is_some() && seen.insert(e.id.as_str()) {
            order.push(e.id.as_str());
        }
    }
    let mut projects: Vec<(String, f64)> = Vec::new();
    for sid in order {
        let (Some(t), Some(cwd)) = (week.get(sid), cwds.get(sid).filter(|c| !c.is_empty())) else {
            continue;
        };
        if t.cost <= 0.0 {
            continue;
        }
        let name = cwd.trim_end_matches('/').rsplit('/').next().unwrap_or("");
        match projects.iter_mut().find(|p| p.0 == name) {
            Some(p) => p.1 += t.cost,
            None => projects.push((name.to_owned(), t.cost)),
        }
    }
    let mut by_model: HashMap<String, f64> = HashMap::new();
    for (sid, reported) in session_model_costs(events, first) {
        let total: f64 = reported.values().sum();
        let weights = match cwds.get(sid.as_str()).filter(|c| !c.is_empty()) {
            Some(cwd) if total > 0.0 => estimate(&sid, cwd),
            _ => HashMap::new(),
        };
        let weight: f64 = weights.values().sum();
        let shares = if weight > 0.0 {
            weights
                .into_iter()
                .map(|(m, w)| (m, total * w / weight))
                .collect()
        } else {
            reported
        };
        for (model, dollars) in shares {
            *by_model.entry(model).or_default() += dollars;
        }
    }
    let mut models: Vec<(String, f64)> = by_model.into_iter().collect();
    // The map has no order of its own: equal costs fall back to the names
    models.sort_by(|a, b| a.0.cmp(&b.0));
    let days: Vec<(NaiveDate, f64)> = day_costs(events)
        .into_iter()
        .filter(|(d, _)| *d >= first)
        .collect();
    Totals {
        // From the same per-day sums as the chart, so the today line and today's column agree
        today: days.last().map_or(0.0, |d| d.1),
        by_project: ranked(projects),
        by_model: ranked(models),
        added: week.values().map(|t| t.added).sum(),
        removed: week.values().map(|t| t.removed).sum(),
        sessions: week
            .values()
            .filter(|t| t.cost != 0.0 || t.added != 0 || t.removed != 0)
            .count() as u32,
        // It grows with the time: each call of `Reader::totals` adds it up again
        waited: 0.0,
        per_session: week.iter().map(|(sid, t)| (sid.clone(), t.cost)).collect(),
        days,
        today_by_session: window_totals(events, today),
    }
}

/// `(name, dollars)` pairs, most expensive first; equal amounts keep their order.
fn ranked(mut costs: Vec<(String, f64)>) -> Vec<(String, f64)> {
    costs.sort_by(|a, b| b.1.total_cmp(&a.1));
    costs
}

fn needs_you(status: &str) -> bool {
    NEEDS_YOU.iter().any(|s| s.as_str() == status)
}

/// Adds up, by hour of the day, the time sessions spent working from `first_day` on.
///
/// A session works from a `working` event to its next status event, except for silences of
/// more than [`MAX_SILENCE`] between its events; work that began the day before counts from
/// midnight. One still working counts up to `now`, or up to its last event once that is more
/// than [`MAX_SILENCE`] old. Hours and midnight are in the zone `tz`.
///
/// Returns 24 sums of seconds, midnight first.
fn working_hours_in<Tz: TimeZone>(
    events: &Days,
    first_day: NaiveDate,
    now: f64,
    tz: &Tz,
) -> [f64; 24] {
    let mut hours = [0.0; 24];
    let Some(midnight) = midnight_of(first_day, tz) else {
        return hours;
    };
    // (session, start of its current span, its last event), in the order sessions started
    // working, which is the order of their sums
    let mut started: Vec<(&str, f64, f64)> = Vec::new();
    let mut spans: Vec<(f64, f64)> = Vec::new();
    let from = first_day.pred_opt().unwrap_or(first_day);
    for e in events.range(from..).flat_map(|(_, evs)| evs.iter()) {
        let open = started.iter().position(|s| s.0 == e.id);
        if let Some(i) = open {
            let (_, start, last) = started[i];
            if e.t - last > MAX_SILENCE {
                spans.push((start, last));
                started[i].1 = e.t;
            }
            started[i].2 = e.t;
        }
        let Some(status) = e.status.as_deref() else {
            continue;
        };
        if let Some(i) = open {
            let (_, start, _) = started.remove(i);
            spans.push((start, e.t));
        }
        if status == Status::Working.as_str() {
            started.push((&e.id, e.t, e.t));
        }
    }
    for &(_, start, last) in &started {
        let end = if now - last > MAX_SILENCE { last } else { now };
        spans.push((start, end));
    }
    for (start, end) in spans {
        let mut start = start.max(midnight);
        while start < end {
            let Some(t) = DateTime::<Utc>::from_timestamp(start.floor() as i64, 0) else {
                break;
            };
            let t = t.with_timezone(tz);
            // The end of the hour `start` falls in, in local time
            let into_hour = f64::from(t.minute() * 60 + t.second());
            let edge = start.floor() - into_hour + 3600.0;
            let stop = end.min(edge);
            hours[t.hour() as usize] += stop - start;
            start = stop;
        }
    }
    hours
}

/// The first moment of a local day, as a Unix timestamp.
fn midnight_of<Tz: TimeZone>(day: NaiveDate, tz: &Tz) -> Option<f64> {
    // A zone that skips midnight starts its day at the first hour that exists
    (0..24)
        .find_map(|h| {
            let time = NaiveTime::from_hms_opt(h, 0, 0)?;
            tz.from_local_datetime(&day.and_time(time)).earliest()
        })
        .map(|t| t.timestamp() as f64)
}

/// The time sessions spent blocked on the user, an approval or an answer, from a moment on.
#[derive(Clone, Debug, Default, PartialEq)]
struct Waits {
    /// Seconds of the waits that ended.
    closed: f64,
    /// When each wait still going began, or the moment counted from for one that began before.
    open: Vec<f64>,
}

impl Waits {
    /// The waits from the day `first` on, which begins at `start`: from each status that needs
    /// you to the session's next status. A wait that began before `first` counts from `start`.
    fn from(events: &Days, first: NaiveDate, start: f64) -> Self {
        // Each session's last status and when it began, in the order sessions first show one
        let mut last: Vec<(&str, &str, f64)> = Vec::new();
        let mut closed = 0.0;
        for (&day, evs) in events {
            for e in evs.iter() {
                let Some(status) = e.status.as_deref() else {
                    continue;
                };
                let at = e.t.max(start);
                match last.iter_mut().find(|l| l.0 == e.id) {
                    Some(l) => {
                        if day >= first && needs_you(l.1) {
                            closed += (at - l.2).max(0.0);
                        }
                        (l.1, l.2) = (status, at);
                    }
                    None => last.push((&e.id, status, at)),
                }
            }
        }
        let open = (last.iter().filter(|l| needs_you(l.1)))
            .map(|l| l.2)
            .collect();
        Waits { closed, open }
    }

    /// The seconds waited up to `now`, each wait still going counted up to [`MAX_OPEN_WAIT`].
    fn at(&self, now: f64) -> f64 {
        let open = self
            .open
            .iter()
            .map(|&t| (now - t).clamp(0.0, MAX_OPEN_WAIT));
        self.closed + open.sum::<f64>()
    }
}

/// Adds up one day of the journal, its waiting left out (see [`Waits`]).
///
/// `events` holds each day's events, including the days before.
/// `totals` is [`crate::core::journal::window_totals`] of the events from `today` on, if already
/// known.
fn day_summary(
    events: &Days,
    today: NaiveDate,
    totals: Option<&HashMap<String, SessionTotals>>,
) -> Day {
    let mut day = Day::default();
    let seen: HashSet<&str> = (events.get(&today).copied().unwrap_or_default().iter())
        .filter(|e| e.status.as_deref() != Some(ENDED))
        .map(|e| e.id.as_str())
        .collect();
    let owned;
    let totals = match totals {
        Some(t) => t,
        None => {
            owned = window_totals(events, today);
            &owned
        }
    };
    day.added = totals.values().map(|t| t.added).sum();
    day.removed = totals.values().map(|t| t.removed).sum();
    day.sessions = seen.len() as u32;
    day
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::path::Path;

    use chrono::{Duration, FixedOffset, NaiveDate, TimeZone};
    use tempfile::TempDir;

    use crate::claude::history::HistorySession;
    use crate::claude::spend::{ModelSpend, STORED_SPEND};
    use crate::claude::transcript::transcript_path_in;
    use crate::core::journal::{Days, JournalEvent, SessionTotals};
    use crate::ui::usage::{
        day_summary, working_hours_in, Day, Reader, Totals, Waits, MAX_OPEN_WAIT,
    };

    fn tz() -> FixedOffset {
        // Not UTC, so a function that ignores the zone gets the wrong hours and days
        FixedOffset::west_opt(3 * 3600).unwrap()
    }

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 4).unwrap()
    }

    fn ago(days: i64) -> NaiveDate {
        today() - Duration::days(days)
    }

    /// A local time of `day`, as a Unix timestamp.
    fn at(day: NaiveDate, h: u32, m: u32) -> f64 {
        tz().from_local_datetime(&day.and_hms_opt(h, m, 0).unwrap())
            .unwrap()
            .timestamp() as f64
    }

    fn now() -> f64 {
        at(today(), 12, 0)
    }

    fn session(id: &str, cwd: &str) -> HistorySession {
        HistorySession {
            id: id.into(),
            cwd: cwd.into(),
            last: 0.0,
            first_prompt: String::new(),
            prompts: Vec::new(),
        }
    }

    fn status(t: f64, id: &str, s: &str) -> JournalEvent {
        JournalEvent {
            t,
            id: id.into(),
            status: Some(s.into()),
            ..Default::default()
        }
    }

    fn usage(t: f64, id: &str, cost: f64, added: u64, removed: u64) -> JournalEvent {
        JournalEvent {
            t,
            id: id.into(),
            cost: Some(cost),
            added: Some(added),
            removed: Some(removed),
            ..Default::default()
        }
    }

    /// Appends an event to the file of the day `days_ago` days back, as the hook does.
    fn log(dir: &Path, days_ago: i64, e: &JournalEvent) {
        let path = dir.join(format!("{}.jsonl", ago(days_ago)));
        let mut file = OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .unwrap();
        writeln!(file, "{}", serde_json::to_string(e).unwrap()).unwrap();
    }

    fn cost_log(dir: &Path, id: &str, days_ago: i64, cost: f64, added: u64, removed: u64) {
        let t = now() - days_ago as f64 * 86400.0;
        log(dir, days_ago, &usage(t, id, cost, added, removed));
    }

    fn reader(dir: &TempDir) -> Reader {
        Reader::in_dir(dir.path().to_path_buf())
    }

    #[test]
    fn totals_cover_today_the_week_projects_and_lines() {
        let dir = TempDir::new().unwrap();
        cost_log(dir.path(), "a", 7, 1.0, 5, 1);
        cost_log(dir.path(), "a", 2, 2.0, 10, 2);
        cost_log(dir.path(), "b", 1, 0.5, 0, 0);
        cost_log(dir.path(), "a", 0, 4.0, 25, 4);
        let history = [session("a", "/w/api"), session("b", "/w/web/")];
        let mut reader = reader(&dir);
        let t = reader.totals_in(&history, 0, now(), &tz());
        assert_eq!(t.today, 2.0);
        assert_eq!(
            t.by_project,
            vec![("api".to_string(), 3.0), ("web".to_string(), 0.5)]
        );
        assert_eq!((t.added, t.removed, t.sessions), (20, 3, 2));
        // One amount per day of the week, oldest first, today last
        let days: Vec<_> = (0..7).rev().map(ago).collect();
        assert_eq!(t.days.iter().map(|d| d.0).collect::<Vec<_>>(), days);
        let amounts: Vec<f64> = t.days.iter().map(|d| d.1).collect();
        assert_eq!(amounts, [0.0, 0.0, 0.0, 0.0, 1.0, 0.5, 2.0]);
        // The today line and today's column agree
        assert_eq!(t.today, t.days[6].1);
        let per_session: HashMap<String, f64> = [("a".into(), 3.0), ("b".into(), 0.5)].into();
        assert_eq!(t.per_session, per_session);
    }

    #[test]
    fn totals_name_models_and_skip_sessions_without_a_folder() {
        let dir = TempDir::new().unwrap();
        let mut e = usage(now(), "a", 2.0, 0, 0);
        e.model = Some("opus".into());
        log(dir.path(), 0, &e);
        cost_log(dir.path(), "ghost", 0, 1.0, 0, 0);
        let history = [session("a", "/w/api"), session("empty", "")];
        let t = reader(&dir).totals_in(&history, 0, now(), &tz()).clone();
        assert_eq!(t.by_project, vec![("api".to_string(), 2.0)]);
        assert_eq!(
            t.by_model,
            vec![("opus".to_string(), 2.0), ("unknown".to_string(), 1.0)]
        );
    }

    #[test]
    fn a_sessions_spend_splits_between_the_models_of_its_transcripts() {
        let dir = TempDir::new().unwrap();
        let config = TempDir::new().unwrap();
        let mut e = usage(now(), "a", 10.0, 0, 0);
        e.model = Some("Opus 5.5".into());
        log(dir.path(), 0, &e);
        // Its subagents ran on Sonnet, which by tokens and price made 40% of what it spent
        let main = transcript_path_in(config.path(), "a", "/w/api");
        let reply = |id: &str, model: &str, output: u64| {
            let usage = serde_json::json!({ "output_tokens": output });
            serde_json::json!({"message": {"id": id, "model": model, "usage": usage}}).to_string()
        };
        fs::create_dir_all(main.parent().unwrap()).unwrap();
        fs::write(&main, reply("m1", "claude-opus-5-5", 1_500_000) + "\n").unwrap();
        let sub = main.with_extension("").join("subagents/agent-x.jsonl");
        fs::create_dir_all(sub.parent().unwrap()).unwrap();
        fs::write(&sub, reply("m2", "claude-sonnet-5-5", 2_000_000) + "\n").unwrap();
        let history = [session("a", "/w/api")];
        let mut r = reader(&dir).split_models(ModelSpend::in_dir(config.path().to_path_buf()));
        let t = r.totals_in(&history, 0, now(), &tz()).clone();
        // Opus $30 and Sonnet $20 by price split the reported $10 into 6 and 4
        assert_eq!(
            t.by_model,
            vec![
                ("Opus 5.5".to_string(), 6.0),
                ("Sonnet 5.5".to_string(), 4.0)
            ]
        );
        assert_eq!(t.today, 10.0);
    }

    #[test]
    fn the_split_keeps_its_readings_for_the_next_process() {
        let dir = TempDir::new().unwrap();
        let config = TempDir::new().unwrap();
        let state = TempDir::new().unwrap();
        log(dir.path(), 0, &usage(now(), "a", 2.0, 0, 0));
        let main = transcript_path_in(config.path(), "a", "/w/api");
        fs::create_dir_all(main.parent().unwrap()).unwrap();
        fs::write(&main, "{}\n").unwrap();
        let split = ModelSpend::in_dirs(config.path().into(), state.path().into());
        let mut r = reader(&dir).split_models(split);
        r.totals_in(&[session("a", "/w/api")], 0, now(), &tz());
        assert!(state.path().join(STORED_SPEND).exists());
    }

    #[test]
    fn a_session_without_transcripts_keeps_its_reported_model() {
        let dir = TempDir::new().unwrap();
        let config = TempDir::new().unwrap();
        let mut e = usage(now(), "a", 2.0, 0, 0);
        e.model = Some("Opus 5.5".into());
        log(dir.path(), 0, &e);
        let history = [session("a", "/w/api")];
        let mut r = reader(&dir).split_models(ModelSpend::in_dir(config.path().to_path_buf()));
        let t = r.totals_in(&history, 0, now(), &tz()).clone();
        assert_eq!(t.by_model, vec![("Opus 5.5".to_string(), 2.0)]);
    }

    #[test]
    fn ranked_lists_put_the_most_expensive_first_and_keep_the_order_of_ties() {
        let dir = TempDir::new().unwrap();
        cost_log(dir.path(), "c", 0, 1.0, 0, 0);
        cost_log(dir.path(), "b", 0, 3.0, 0, 0);
        cost_log(dir.path(), "a", 0, 1.0, 0, 0);
        let history = [
            session("a", "/w/first"),
            session("b", "/w/top"),
            session("c", "/w/second"),
        ];
        let t = reader(&dir).totals_in(&history, 0, now(), &tz()).clone();
        // a and c tie: c appeared first in the journal, as in a dict filled in event order
        let names: Vec<&str> = t.by_project.iter().map(|p| p.0.as_str()).collect();
        assert_eq!(names, ["top", "second", "first"]);
    }

    #[test]
    fn totals_are_reused_until_the_journal_or_the_history_changes() {
        let dir = TempDir::new().unwrap();
        cost_log(dir.path(), "a", 0, 1.0, 0, 0);
        let mut reader = reader(&dir);
        let history = [session("a", "/w/api")];
        let first = reader.totals_in(&history, 0, now(), &tz()).clone();
        // The key is what decides, not the history's contents: a stale history proves a reuse
        let other = [session("a", "/w/web")];
        assert_eq!(reader.totals_in(&other, 0, now(), &tz()), &first);
        assert_eq!(
            reader.totals_in(&other, 1, now(), &tz()).by_project,
            vec![("web".to_string(), 1.0)]
        );
        cost_log(dir.path(), "a", 0, 2.0, 0, 0);
        assert_eq!(reader.totals_in(&other, 1, now(), &tz()).today, 2.0);
    }

    #[test]
    fn totals_start_over_on_a_new_day() {
        let dir = TempDir::new().unwrap();
        cost_log(dir.path(), "a", 1, 1.0, 0, 0);
        let mut reader = reader(&dir);
        let history = [session("a", "/w/api")];
        assert_eq!(reader.totals_in(&history, 0, now(), &tz()).today, 0.0);
        let tomorrow = now() + 86400.0;
        let t = reader.totals_in(&history, 0, tomorrow, &tz());
        assert_eq!(t.days.last().map(|d| d.0), Some(ago(-1)));
    }

    #[test]
    fn the_day_and_the_hours_read_what_the_totals_read() {
        let dir = TempDir::new().unwrap();
        cost_log(dir.path(), "a", 1, 1.0, 5, 0);
        cost_log(dir.path(), "a", 0, 2.0, 15, 0);
        log(dir.path(), 0, &status(at(today(), 9, 0), "a", "working"));
        log(dir.path(), 0, &status(at(today(), 9, 30), "a", "done"));
        let mut reader = reader(&dir);
        let history = [session("a", "/w/api")];
        reader.totals_in(&history, 0, now(), &tz());
        let day = reader.day_in(now(), &tz());
        assert_eq!((day.added, day.sessions), (10, 1));
        assert_eq!(reader.hours_in(now(), &tz())[9], 1800.0);
        // The lines come from the totals: a file that grew since is not counted until they run
        cost_log(dir.path(), "a", 0, 3.0, 20, 0);
        assert_eq!(reader.day_in(now() + 1.0, &tz()).added, 10);
        reader.totals_in(&history, 0, now(), &tz());
        assert_eq!(reader.day_in(now(), &tz()).added, 15);
    }

    #[test]
    fn the_hours_add_up_the_last_7_days() {
        let dir = TempDir::new().unwrap();
        for (days, start, end) in [
            (0, (9, 0), (9, 30)),
            (6, (9, 0), (9, 15)),
            (7, (9, 0), (10, 0)),
        ] {
            let day = ago(days);
            log(
                dir.path(),
                days,
                &status(at(day, start.0, start.1), "a", "working"),
            );
            log(
                dir.path(),
                days,
                &status(at(day, end.0, end.1), "a", "done"),
            );
        }
        let mut reader = reader(&dir);
        reader.totals_in(&[session("a", "/w/api")], 0, now(), &tz());
        // Today and 6 days ago; 7 days ago is out of the week
        assert_eq!(reader.hours_in(now(), &tz())[9], 2700.0);
    }

    #[test]
    fn the_day_is_empty_before_the_totals_read_anything() {
        let reader = Reader::in_dir(TempDir::new().unwrap().path().to_path_buf());
        assert_eq!(reader.day_in(now(), &tz()), Day::default());
        assert_eq!(reader.hours_in(now(), &tz()), [0.0; 24]);
    }

    #[test]
    fn day_summary_adds_up_lines_and_sessions() {
        let yesterday = [usage(at(today(), 0, 0) - 60.0, "a", 1.0, 10, 0)];
        let events = [
            status(at(today(), 9, 0), "a", "input"),
            status(at(today(), 9, 10), "a", "working"),
            usage(at(today(), 9, 20), "a", 2.0, 40, 5),
            status(at(today(), 10, 0), "b", "permission"),
            status(at(today(), 11, 0), "old", "ended"),
        ];
        let days: Days = [(ago(1), &yesterday[..]), (today(), &events[..])].into();
        let day = day_summary(&days, today(), None);
        // a waited 10 minutes for an answer; b is still waiting, 30 minutes so far
        let waits = Waits::from(&days, today(), at(today(), 0, 0));
        assert_eq!(waits.at(at(today(), 10, 30)), 600.0 + 1800.0);
        // Lines count only what the sessions grew by today; an ended session is not one of
        // today's
        assert_eq!((day.added, day.removed, day.sessions), (30, 5, 2));
    }

    #[test]
    fn the_weeks_waiting_adds_up_every_day_and_a_wait_still_going() {
        let before = [status(at(ago(7), 9, 0), "z", "permission")];
        let monday = [
            status(at(ago(3), 9, 0), "a", "permission"),
            status(at(ago(3), 9, 20), "a", "working"),
        ];
        let events = [status(at(today(), 10, 0), "b", "input")];
        let days: Days = [
            (ago(7), &before[..]),
            (ago(3), &monday[..]),
            (today(), &events[..]),
        ]
        .into();
        // a waited 20 minutes three days ago; b waits from 10:00; z has waited since before
        // the week, with no status since: a session gone without a word, counted a day at most
        let now = at(today(), 10, 30);
        let week = Waits::from(&days, ago(6), at(ago(6), 0, 0));
        assert_eq!(week.at(now), 1200.0 + 1800.0 + MAX_OPEN_WAIT);
        let today_waits = Waits::from(&days, today(), at(today(), 0, 0));
        assert_eq!(today_waits.at(now), 1800.0 + (now - at(today(), 0, 0)));
    }

    #[test]
    fn a_wait_from_before_the_day_counts_from_its_start() {
        // An answer asked at 23:50 yesterday, given at 9:00 today
        let before = [status(at(ago(1), 23, 50), "a", "input")];
        let after = [status(at(today(), 9, 0), "a", "working")];
        let days: Days = [(ago(1), &before[..]), (today(), &after[..])].into();
        let waits = Waits::from(&days, today(), at(today(), 0, 0));
        assert_eq!(waits.at(at(today(), 10, 0)), 9.0 * 3600.0);
        // The week holds the whole wait
        let week = Waits::from(&days, ago(6), at(ago(6), 0, 0));
        assert_eq!(week.at(at(today(), 10, 0)), 9.0 * 3600.0 + 600.0);
    }

    #[test]
    fn day_summary_takes_the_totals_it_is_given() {
        let events = [usage(at(today(), 9, 0), "a", 2.0, 40, 5)];
        let days: Days = [(today(), &events[..])].into();
        let given: HashMap<String, SessionTotals> = [(
            "a".to_string(),
            SessionTotals {
                cost: 0.0,
                added: 7,
                removed: 1,
            },
        )]
        .into();
        let day = day_summary(&days, today(), Some(&given));
        assert_eq!((day.added, day.removed), (7, 1));
    }

    #[test]
    fn working_hours_split_spans_across_hours() {
        let day = ago(1);
        let nine = at(day, 9, 30);
        let events = [
            status(nine, "a", "working"),
            status(nine + 3600.0, "a", "done"),
            status(nine, "b", "permission"),
            status(nine + 600.0, "b", "working"),
        ];
        let days: Days = [(day, &events[..])].into();
        let hours = working_hours_in(&days, day, nine + 1200.0, &tz());
        // a: 9:30-10:30; b: 9:40 until now, 9:50
        assert_eq!((hours[9], hours[10]), (1800.0 + 600.0, 1800.0));
        assert_eq!(hours.iter().sum::<f64>(), 4200.0);
        // A session left working with no event for over an hour counts up to its last event
        let late = working_hours_in(&days, day, nine + 86400.0, &tz());
        assert_eq!(late.iter().sum::<f64>(), 3600.0);
    }

    #[test]
    fn a_long_silence_while_working_is_not_work() {
        // Working at 22:00, the machine suspends at 22:20 and wakes at 8:00
        let day = ago(1);
        let ten = at(day, 22, 0);
        let evening = [
            status(ten, "a", "working"),
            usage(ten + 1200.0, "a", 1.0, 0, 0),
        ];
        let morning = [status(at(today(), 8, 0), "a", "done")];
        let days: Days = [(day, &evening[..]), (today(), &morning[..])].into();
        let hours = working_hours_in(&days, day, at(today(), 9, 0), &tz());
        assert_eq!(hours[22], 1200.0);
        assert_eq!(hours.iter().sum::<f64>(), 1200.0);
    }

    #[test]
    fn working_hours_count_work_from_yesterday_from_midnight() {
        let midnight = at(today(), 0, 0);
        let before = [status(midnight - 600.0, "a", "working")];
        let after = [status(midnight + 2400.0, "a", "done")];
        let days: Days = [(ago(1), &before[..]), (today(), &after[..])].into();
        let hours = working_hours_in(&days, today(), midnight + 6.0 * 3600.0, &tz());
        assert_eq!(hours[0], 2400.0);
        assert_eq!(hours.iter().sum::<f64>(), 2400.0);
    }

    #[test]
    fn working_hours_follow_a_zone_that_is_not_on_the_hour() {
        let zone = FixedOffset::east_opt(5 * 3600 + 1800).unwrap();
        let start = zone
            .from_local_datetime(&today().and_hms_opt(9, 45, 0).unwrap())
            .unwrap()
            .timestamp() as f64;
        let events = [
            status(start, "a", "working"),
            status(start + 1800.0, "a", "done"),
        ];
        let days: Days = [(today(), &events[..])].into();
        let hours = working_hours_in(&days, today(), start + 3600.0, &zone);
        assert_eq!((hours[9], hours[10]), (900.0, 900.0));
    }

    #[test]
    fn totals_and_day_load_from_a_subset_of_fields() {
        let t: Totals =
            serde_json::from_str(r#"{"today": 1.5, "by_project": [["x", 2]]}"#).unwrap();
        assert_eq!((t.today, t.by_project), (1.5, vec![("x".to_string(), 2.0)]));
        let d: Day = serde_json::from_str(r#"{"added": 3, "waited": 720}"#).unwrap();
        assert_eq!((d.added, d.waited, d.sessions), (3, 720.0, 0));
    }
}
