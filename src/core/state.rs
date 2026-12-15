//! Session state machine driven by Claude Code hook events.
//!
//! Pure: no I/O. A [`Record`] is plain data stored as JSON. It is runtime data, written and read
//! by one version of `cst`: a status this version does not know loads as [`Status::Unknown`]
//! and fields it does not know are dropped, so a record does not round-trip through another
//! version unchanged.

use std::cmp::Ordering;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// What a session is doing, in display order: what needs the user first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Blocked on an approval.
    Permission,
    /// Blocked on an answer to a question or a plan.
    Input,
    /// The turn is over.
    Done,
    /// A turn is running.
    Working,
    /// The turn ended with only shell commands left running in the background.
    Shell,
    /// Nothing is happening.
    #[default]
    Idle,
    /// A status this version does not know. Only ever read from disk, never produced by
    /// [`apply_event`]; it sorts after every known status.
    #[serde(other)]
    Unknown,
}

/// Blocked on the user: an approval, or an answer.
pub const NEEDS_YOU: [Status; 2] = [Status::Permission, Status::Input];
/// Statuses that show how long the session has been in them.
pub const TIMED: [Status; 3] = [Status::Permission, Status::Input, Status::Shell];
/// Statuses of a turn that Esc can interrupt.
pub const INTERRUPTIBLE: [Status; 3] = [Status::Working, Status::Permission, Status::Input];

impl Status {
    /// The name this status has on disk and in the journal.
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Permission => "permission",
            Status::Input => "input",
            Status::Done => "done",
            Status::Working => "working",
            Status::Shell => "shell",
            Status::Idle => "idle",
            Status::Unknown => "unknown",
        }
    }
}

/// What an agent that waits on the user waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Waiting {
    /// An approval.
    Permission,
    /// An answer.
    Input,
}

/// An agent waiting on the user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    /// `"main"`, a subagent id, or `"notification"`.
    pub agent: String,
    /// What it waits for.
    pub kind: Waiting,
}

/// Where the session's terminal lives in the multiplexer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mux {
    /// The tmux socket name.
    pub socket: String,
    /// The tmux pane id.
    pub pane: String,
}

/// Usage numbers the status line reports.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    /// Cost so far in dollars.
    pub cost: Option<f64>,
    /// Seconds spent in API calls.
    pub api_duration: Option<f64>,
    /// The model's display name.
    pub model: Option<String>,
    /// Lines added.
    pub added: u64,
    /// Lines removed.
    pub removed: u64,
}

/// One session, as stored on disk.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    /// The session id.
    pub id: String,
    /// Current status.
    pub status: Status,
    /// Working directory.
    pub cwd: String,
    /// Process id of Claude Code.
    pub pid: Option<i32>,
    /// Start time of that process, to tell a reused pid apart.
    pub pid_start: Option<u64>,
    /// Path to the transcript file.
    pub transcript: Option<PathBuf>,
    /// Background tasks still running at the last stop.
    pub background: u32,
    /// Subagents that went on working after the lead's turn ended without a stop to list
    /// them, as Esc ends it: each until it stops.
    pub agents: Vec<String>,
    /// Whether the session leads teammates that run in sessions of their own.
    pub team_in_panes: bool,
    /// Set when only running teammates not yet known to have sessions of their own keep the
    /// lead working: what its own work left it in. `None` once the lead acts again.
    pub without_team: Option<TeamWait>,
    /// Agents waiting on the user.
    pub pending: Vec<Pending>,
    /// When the session entered its current status.
    pub status_since: f64,
    /// When the last hook arrived.
    pub updated_at: f64,
    /// When the session was first seen.
    pub started_at: f64,
    /// Where its terminal lives, when known.
    pub mux: Option<Mux>,
    /// Whether it runs without a terminal (`claude -p`).
    pub headless: bool,
    /// The session title.
    pub title: String,
    /// Latest usage numbers.
    pub usage: Option<Usage>,
}

/// A lead whose turn ended with teammates still running.
///
/// Teammates in-process report their work only through the lead, which then shows as working
/// while they run. Teammates with sessions of their own show what they do there, and the lead
/// shows its own work instead ([`mark_team_in_panes`]).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TeamWait {
    /// [`Status::Done`], or [`Status::Shell`] with only shell commands of its own running.
    pub status: Status,
    /// When the turn ended.
    pub since: f64,
}

/// A background task listed in a `Stop` event.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackgroundTask {
    /// Task status, such as `running` or `completed`.
    pub status: Option<String>,
    /// Task kind (`type` in the JSON), such as `shell` or `subagent`.
    pub kind: Option<String>,
}

fn opt_string(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_owned)
}

fn lenient_tasks<'de, D: Deserializer<'de>>(de: D) -> Result<Vec<BackgroundTask>, D::Error> {
    let Value::Array(items) = Value::deserialize(de)? else {
        return Ok(Vec::new());
    };
    Ok(items
        .iter()
        .filter_map(Value::as_object)
        .map(|task| BackgroundTask {
            status: opt_string(task.get("status")),
            kind: opt_string(task.get("type")),
        })
        .collect())
}

fn lenient_string<'de, D: Deserializer<'de>>(de: D) -> Result<Option<String>, D::Error> {
    Ok(opt_string(Some(&Value::deserialize(de)?)))
}

/// A hook input as Claude Code sends it. Fields of the wrong type read as absent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Event {
    /// The session id.
    pub session_id: String,
    /// The hook event name, such as `PreToolUse`.
    pub hook_event_name: String,
    /// The subagent the event belongs to; absent for the main agent.
    #[serde(deserialize_with = "lenient_string")]
    pub agent_id: Option<String>,
    /// The tool involved.
    #[serde(deserialize_with = "lenient_string")]
    pub tool_name: Option<String>,
    /// Working directory.
    #[serde(deserialize_with = "lenient_string")]
    pub cwd: Option<String>,
    /// Path to the transcript file.
    #[serde(deserialize_with = "lenient_string")]
    pub transcript_path: Option<String>,
    /// Why a `SessionStart` happened, such as `compact`.
    #[serde(deserialize_with = "lenient_string")]
    pub source: Option<String>,
    /// Why a `SessionEnd` happened.
    #[serde(deserialize_with = "lenient_string")]
    pub reason: Option<String>,
    /// The kind of a `Notification`.
    #[serde(deserialize_with = "lenient_string")]
    pub notification_type: Option<String>,
    /// Background tasks of a `Stop`; anything not a list is empty.
    #[serde(deserialize_with = "lenient_tasks")]
    pub background_tasks: Vec<BackgroundTask>,
}

/// Tools that stop and wait for the user: a question, a plan to approve.
const ASKING_TOOLS: [&str; 2] = ["AskUserQuestion", "ExitPlanMode"];
const FINISHED_TASKS: [&str; 5] = ["completed", "failed", "killed", "stopped", "cancelled"];
const SHELL_TASK: &str = "shell";
/// A teammate of an agent team, which may run in a session of its own.
const TEAMMATE_TASK: &str = "teammate";
/// Hooks of the lead's own that start or carry on its work.
const LEAD_ACTS: [&str; 6] = [
    "UserPromptSubmit",
    "PreToolUse",
    "PermissionRequest",
    "PostToolUse",
    "PostToolUseFailure",
    "StopFailure",
];
const MAIN_AGENT: &str = "main";
/// Stands for a prompt known only from a notification, not from a hook of its own.
const NOTIFIED: &str = "notification";

/// Returns an empty record for a session seen for the first time.
pub fn new_record(id: &str) -> Record {
    Record {
        id: id.to_owned(),
        ..Record::default()
    }
}

fn wait(pending: &mut Vec<Pending>, agent: &str, kind: Waiting) {
    if pending.iter().all(|p| p.agent != agent) {
        pending.push(Pending {
            agent: agent.to_owned(),
            kind,
        });
    }
}

fn done_waiting(pending: &mut Vec<Pending>, agent: &str) {
    pending.retain(|p| p.agent != agent);
}

/// Advances a session record by one hook event.
///
/// `record` is `None` for an unknown session. The input record is not modified.
pub fn apply_event(record: Option<&Record>, event: &Event, now: f64) -> Record {
    let mut r = record
        .cloned()
        .unwrap_or_else(|| new_record(&event.session_id));
    // `r.pending` holds the agents (the main one, or a subagent) waiting on the user, each with
    // what it waits for. Hooks of parallel tools and subagents interleave, so one agent's tool
    // call must not hide another agent's open prompt.
    let agent = event
        .agent_id
        .as_deref()
        .filter(|a| !a.is_empty())
        .unwrap_or(MAIN_AGENT);

    if record.is_none() {
        r.started_at = now;
    }
    if let Some(cwd) = event.cwd.as_deref().filter(|c| !c.is_empty()) {
        r.cwd = cwd.to_owned();
    }
    if let Some(path) = event.transcript_path.as_deref().filter(|p| !p.is_empty()) {
        r.transcript = Some(PathBuf::from(path));
    }

    // The lead acts again: its teammates no longer explain its status, and its turn owns the
    // subagents that act from now on
    if agent == MAIN_AGENT && LEAD_ACTS.contains(&event.hook_event_name.as_str()) {
        r.without_team = None;
        r.agents.clear();
    }
    // A subagent acting once the lead's turn is over runs in the background
    let after_turn = !r.agents.is_empty() || !INTERRUPTIBLE.contains(&r.status);
    if agent != MAIN_AGENT
        && record.is_some()
        && after_turn
        && event.hook_event_name != "SubagentStop"
        && !r.agents.iter().any(|a| a == agent)
    {
        r.agents.push(agent.to_owned());
    }
    match event.hook_event_name.as_str() {
        "SessionStart" => {
            // A compaction restarts the context in the middle of a turn: nothing else changes
            if event.source.as_deref() != Some("compact") {
                r.pending.clear();
                r.status = Status::Idle;
                r.background = 0;
                r.agents.clear();
                // A resumed or cleared session starts a team anew, maybe in-process
                r.team_in_panes = false;
                r.without_team = None;
            }
        }
        "UserPromptSubmit" => {
            // The next Stop counts the background tasks again; until then the turn can be
            // interrupted
            r.pending.clear();
            r.status = Status::Working;
            r.background = 0;
        }
        "PreToolUse" => {
            done_waiting(&mut r.pending, agent);
            if event
                .tool_name
                .as_deref()
                .is_some_and(|t| ASKING_TOOLS.contains(&t))
            {
                wait(&mut r.pending, agent, Waiting::Input);
            }
            r.status = Status::Working;
        }
        "PermissionRequest" => wait(&mut r.pending, agent, Waiting::Permission),
        "PostToolUse" | "PostToolUseFailure" => {
            done_waiting(&mut r.pending, agent);
            done_waiting(&mut r.pending, NOTIFIED);
            r.status = Status::Working;
        }
        "Notification" => {
            // Usually echoes a prompt already pending; it only counts when nothing else
            // explains it
            let kind = match event.notification_type.as_deref() {
                Some("permission_prompt") => Some(Waiting::Permission),
                Some("elicitation_dialog") => Some(Waiting::Input),
                _ => None,
            };
            if let (Some(kind), true) = (kind, r.pending.is_empty()) {
                wait(&mut r.pending, NOTIFIED, kind);
            }
        }
        "SubagentStop" => {
            done_waiting(&mut r.pending, agent);
            r.agents.retain(|a| a != agent);
        }
        "Stop" => {
            // It lists the background tasks itself
            r.pending.clear();
            r.agents.clear();
            let running = || {
                event.background_tasks.iter().filter(|t| {
                    t.status
                        .as_deref()
                        .is_none_or(|s| !FINISHED_TASKS.contains(&s))
                })
            };
            let kind = |t: &BackgroundTask, k: &str| t.kind.as_deref() == Some(k);
            let own = || running().filter(|t| !kind(t, TEAMMATE_TASK));
            let alone = if own().next().is_none() {
                Status::Done
            } else if own().all(|t| kind(t, SHELL_TASK)) {
                Status::Shell
            } else {
                Status::Working
            };
            // See [`TeamWait`]
            let mates = running().any(|t| kind(t, TEAMMATE_TASK)) && !r.team_in_panes;
            // Teammates in sessions of their own are no background work of the lead's
            let count = if mates {
                running().count()
            } else {
                own().count()
            };
            r.background = u32::try_from(count).unwrap_or(u32::MAX);
            r.status = if mates { Status::Working } else { alone };
            r.without_team = (mates && alone != Status::Working).then_some(TeamWait {
                status: alone,
                since: now,
            });
        }
        "StopFailure" => {
            // A failed turn is over too
            r.pending.clear();
            r.status = Status::Done;
        }
        _ => {}
    }

    follow_pending(&mut r);
    r.updated_at = now;
    // Hooks keep coming while a session waits (notifications, subagents), so how long it has
    // been in its status is kept apart from when it last changed
    if record.is_none_or(|old| old.status != r.status) || r.status_since == 0.0 {
        r.status_since = now;
    }
    r
}

/// Sets the status from the open prompts: waiting while there is one, else as it was.
fn follow_pending(r: &mut Record) {
    if !r.pending.is_empty() {
        r.status = if r.pending.iter().any(|p| p.kind == Waiting::Permission) {
            Status::Permission
        } else {
            Status::Input
        };
    } else if NEEDS_YOU.contains(&r.status) {
        // The last open prompt went away (a subagent stopped) and the turn goes on
        r.status = Status::Working;
    }
}

/// Settles an approval known only from a notification, which the user gave elsewhere: the
/// session showed it for a teammate, whose own hooks report the answer. The session's own
/// approvals come with a hook of their own.
///
/// Returns `None` when the session has no such approval.
pub fn mark_answered(r: &Record, now: f64) -> Option<Record> {
    let notified = Pending {
        agent: NOTIFIED.to_owned(),
        kind: Waiting::Permission,
    };
    if !r.pending.contains(&notified) {
        return None;
    }
    let mut answered = r.clone();
    done_waiting(&mut answered.pending, NOTIFIED);
    follow_pending(&mut answered);
    if answered.status != r.status {
        answered.status_since = now;
    }
    Some(answered)
}

/// Whether a session may have been interrupted with Esc, which fires no hook: it is in a turn,
/// and nothing it runs in the background keeps it there.
pub fn may_be_interrupted(r: &Record) -> bool {
    INTERRUPTIBLE.contains(&r.status) && r.background == 0 && r.agents.is_empty()
}

/// Settles a finished session the user looked at as idle; callers check it is finished.
pub fn mark_seen(r: &Record, now: f64) -> Record {
    Record {
        status: Status::Idle,
        without_team: None,
        status_since: now,
        ..r.clone()
    }
}

/// Marks a lead as leading teammates in sessions of their own, which show what they do: a
/// turn it ended waiting only on them shows what its own work left it in.
///
/// Returns `None` when the lead was already marked.
pub fn mark_team_in_panes(lead: &Record) -> Option<Record> {
    if lead.team_in_panes {
        return None;
    }
    let mut r = Record {
        team_in_panes: true,
        without_team: None,
        ..lead.clone()
    };
    if let (Status::Working, Some(w)) = (lead.status, lead.without_team) {
        r.status = w.status;
        r.status_since = w.since;
    }
    Some(r)
}

/// Settles a session the user stopped with Esc, which fires no hook.
pub fn mark_interrupted(r: &Record, now: f64) -> Record {
    Record {
        status: Status::Idle,
        pending: Vec::new(),
        background: 0,
        agents: Vec::new(),
        without_team: None,
        status_since: now,
        ..r.clone()
    }
}

/// The project folder's name, which names the session everywhere; `?` when there is none.
pub fn project(r: &Record) -> &str {
    r.cwd
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or("?")
}

/// When the session entered its current status.
pub fn since(r: &Record) -> f64 {
    if r.status_since != 0.0 {
        r.status_since
    } else {
        r.updated_at
    }
}

/// Where a status is listed: what needs the user first, then what runs, then the rest.
///
/// Finished, idle and unknown statuses share the last place, so looking at a finished session
/// (which makes it idle) never moves it.
pub fn urgency(status: Status) -> u8 {
    if NEEDS_YOU.contains(&status) {
        0
    } else if matches!(status, Status::Working | Status::Shell) {
        1
    } else {
        2
    }
}

/// Orders sessions by status, in declaration order, then the ones in that status longest first.
fn sort_key(r: &Record) -> (u8, f64) {
    (r.status as u8, since(r))
}

/// Compares two sessions by status, then the longest in it: the most urgent first.
pub fn by_urgency(a: &Record, b: &Record) -> Ordering {
    let (a, b) = (sort_key(a), sort_key(b));
    a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
}

/// The current time as seconds since the Unix epoch.
pub fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use crate::core::state::{
        apply_event, mark_answered, mark_interrupted, mark_seen, mark_team_in_panes,
        may_be_interrupted, new_record, project, since, sort_key, BackgroundTask, Event, Pending,
        Record, Status, Waiting, INTERRUPTIBLE, NEEDS_YOU, TIMED,
    };

    const NOW: f64 = 1000.0;

    #[test]
    fn status_names_match_their_serialized_form() {
        let all = [
            Status::Permission,
            Status::Input,
            Status::Done,
            Status::Working,
            Status::Shell,
            Status::Idle,
        ];
        for status in all {
            assert_eq!(
                serde_json::to_string(&status).unwrap(),
                format!("\"{}\"", status.as_str())
            );
        }
        assert_eq!(Status::Unknown.as_str(), "unknown");
    }

    fn event(name: &str) -> Event {
        Event {
            session_id: "s1".into(),
            hook_event_name: name.into(),
            cwd: Some("/w/k265".into()),
            ..Event::default()
        }
    }

    fn tool(name: &str, tool_name: &str) -> Event {
        Event {
            tool_name: Some(tool_name.into()),
            ..event(name)
        }
    }

    fn by(agent: &str, e: Event) -> Event {
        Event {
            agent_id: Some(agent.into()),
            ..e
        }
    }

    fn notification(kind: &str) -> Event {
        Event {
            notification_type: Some(kind.into()),
            ..event("Notification")
        }
    }

    fn stop(tasks: &[(&str, &str)]) -> Event {
        let background_tasks = tasks
            .iter()
            .map(|(kind, status)| BackgroundTask {
                status: Some((*status).into()),
                kind: (!kind.is_empty()).then(|| (*kind).into()),
            })
            .collect();
        Event {
            background_tasks,
            ..event("Stop")
        }
    }

    fn run(events: &[Event], record: Option<Record>) -> Record {
        let mut record = record;
        for e in events {
            record = Some(apply_event(record.as_ref(), e, NOW));
        }
        record.expect("at least one event")
    }

    fn pending(agent: &str, kind: Waiting) -> Pending {
        Pending {
            agent: agent.into(),
            kind,
        }
    }

    #[test]
    fn new_session_is_idle() {
        let r = run(
            &[Event {
                source: Some("startup".into()),
                ..event("SessionStart")
            }],
            None,
        );
        assert_eq!(
            (r.id.as_str(), r.status, r.cwd.as_str()),
            ("s1", Status::Idle, "/w/k265")
        );
        assert_eq!(r.started_at, NOW);
    }

    #[test]
    fn a_prompt_or_a_tool_means_working() {
        assert_eq!(
            run(&[event("UserPromptSubmit")], None).status,
            Status::Working
        );
        assert_eq!(
            run(&[tool("PreToolUse", "Edit")], None).status,
            Status::Working
        );
    }

    #[test]
    fn permission_request_needs_permission_until_the_tool_runs() {
        let r = run(
            &[event("UserPromptSubmit"), tool("PermissionRequest", "Bash")],
            None,
        );
        assert_eq!(r.status, Status::Permission);
        let r = run(&[tool("PostToolUse", "Bash")], Some(r));
        assert_eq!(r.status, Status::Working);
    }

    #[test]
    fn questions_and_plans_need_input() {
        for name in ["AskUserQuestion", "ExitPlanMode"] {
            let asked = run(&[tool("PreToolUse", name)], None);
            assert_eq!(asked.status, Status::Input);
            // Their permission request neither counts twice nor turns them into a permission
            let again = run(&[tool("PermissionRequest", name)], Some(asked));
            assert_eq!(again.status, Status::Input);
            assert_eq!(again.pending, vec![pending("main", Waiting::Input)]);
        }
    }

    #[test]
    fn a_permission_outranks_a_question() {
        let asked = run(&[tool("PreToolUse", "AskUserQuestion")], None);
        let both = run(&[by("a1", tool("PermissionRequest", "Bash"))], Some(asked));
        assert_eq!(both.status, Status::Permission);
        let after = run(&[by("a1", tool("PostToolUse", "Bash"))], Some(both));
        assert_eq!(after.status, Status::Input);
    }

    #[test]
    fn notifications() {
        let working = run(&[event("UserPromptSubmit")], None);
        let asked = run(&[notification("permission_prompt")], Some(working.clone()));
        assert_eq!(asked.status, Status::Permission);
        let elicited = run(&[notification("elicitation_dialog")], Some(working.clone()));
        assert_eq!(elicited.status, Status::Input);
        let idle = run(&[notification("idle_prompt")], Some(working));
        assert_eq!(idle.status, Status::Working);
    }

    #[test]
    fn another_agents_tool_use_keeps_a_pending_permission() {
        let asked = run(&[by("a1", tool("PermissionRequest", "Bash"))], None);
        for other in [
            tool("PreToolUse", "Read"),
            by("a2", tool("PostToolUse", "Grep")),
        ] {
            assert_eq!(
                run(&[other], Some(asked.clone())).status,
                Status::Permission
            );
        }
        let r = run(
            &[by("a1", tool("PostToolUse", "Bash"))],
            Some(asked.clone()),
        );
        assert_eq!(r.status, Status::Working);
        let r = run(&[by("a1", event("SubagentStop"))], Some(asked));
        assert_eq!(r.status, Status::Working);
    }

    #[test]
    fn a_notification_already_explained_by_a_prompt_changes_nothing() {
        let asked = run(&[tool("PermissionRequest", "Bash")], None);
        let r = run(&[notification("permission_prompt")], Some(asked.clone()));
        assert_eq!(r.pending, asked.pending);
    }

    #[test]
    fn compaction_keeps_the_turn_going() {
        let working = run(&[event("UserPromptSubmit")], None);
        let compact = Event {
            source: Some("compact".into()),
            ..event("SessionStart")
        };
        assert_eq!(
            run(&[compact], Some(working.clone())).status,
            Status::Working
        );
        let clear = Event {
            source: Some("clear".into()),
            ..event("SessionStart")
        };
        assert_eq!(run(&[clear], Some(working)).status, Status::Idle);
    }

    #[test]
    fn stop_finishes_the_turn() {
        let r = run(&[event("UserPromptSubmit"), stop(&[])], None);
        assert_eq!(r.status, Status::Done);
        assert_eq!(run(&[event("StopFailure")], None).status, Status::Done);
    }

    #[test]
    fn stop_with_background_tasks_keeps_working() {
        let r = run(
            &[stop(&[("", "running"), ("", "completed"), ("", "pending")])],
            None,
        );
        assert_eq!((r.status, r.background), (Status::Working, 2));
    }

    #[test]
    fn stop_with_only_shell_commands_running_waits_on_the_shell() {
        let tasks = [("shell", "running"), ("subagent", "completed")];
        let r = run(&[event("UserPromptSubmit"), stop(&tasks)], None);
        assert_eq!((r.status, r.background), (Status::Shell, 1));
        // The command finishes and wakes Claude, which works again
        let woke = run(&[tool("PreToolUse", "Read")], Some(r.clone()));
        assert_eq!(woke.status, Status::Working);
        // A prompt while the build runs starts a turn that Esc can interrupt
        let again = run(&[event("UserPromptSubmit")], Some(r));
        assert_eq!((again.status, again.background), (Status::Working, 0));
    }

    #[test]
    fn stop_with_teammates_running_keeps_what_the_lead_is_left_in() {
        let left_in = |r: &Record| r.without_team.map(|w| w.status);
        let mates = [("teammate", "running"), ("teammate", "running")];
        let r = run(&[event("UserPromptSubmit"), stop(&mates)], None);
        assert_eq!(
            (r.status, left_in(&r)),
            (Status::Working, Some(Status::Done))
        );
        let shell = [("teammate", "running"), ("shell", "running")];
        let r = run(&[stop(&shell)], None);
        assert_eq!(
            (r.status, left_in(&r)),
            (Status::Working, Some(Status::Shell))
        );
        let busy = [("teammate", "running"), ("subagent", "running")];
        assert_eq!(run(&[stop(&busy)], None).without_team, None);
        // A teammate in-process works through the lead's hooks; a notification is no work
        let mut in_process = tool("PreToolUse", "Bash");
        in_process.agent_id = Some("mate".into());
        let woke = run(&[in_process, event("Notification")], Some(r.clone()));
        assert_eq!(left_in(&woke), Some(Status::Shell));
        // The lead's own tool call means it works again
        let woke = run(&[tool("PreToolUse", "Read")], Some(r.clone()));
        assert_eq!((woke.status, woke.without_team), (Status::Working, None));
        // Seen, the turn is settled
        assert_eq!(mark_seen(&r, 9.0).without_team, None);
    }

    #[test]
    fn a_lead_with_its_team_in_panes_shows_its_own_work() {
        let mates = [("teammate", "running")];
        let r = run(&[event("UserPromptSubmit"), stop(&mates)], None);
        // A teammate's session shows up after the turn ended: the lead's turn is over then
        let marked = mark_team_in_panes(&r).expect("not marked yet");
        assert_eq!(
            (marked.status, marked.status_since, marked.without_team),
            (Status::Done, r.without_team.unwrap().since, None)
        );
        assert_eq!(mark_team_in_panes(&marked), None);
        // Later turns end on the lead's own work at once
        let shell = [("teammate", "running"), ("shell", "running")];
        let next = run(&[event("UserPromptSubmit"), stop(&shell)], Some(marked));
        assert_eq!(
            (next.status, next.without_team, next.background),
            (Status::Shell, None, 1)
        );
        // A resumed session starts its team anew; a compaction goes on with the turn
        let compact = Event {
            source: Some("compact".into()),
            ..event("SessionStart")
        };
        assert!(run(&[compact], Some(next.clone())).team_in_panes);
        assert!(!run(&[event("SessionStart")], Some(next)).team_in_panes);
        // Marked while it works, the lead keeps working
        let busy = run(&[event("UserPromptSubmit")], None);
        assert_eq!(mark_team_in_panes(&busy).unwrap().status, Status::Working);
    }

    #[test]
    fn stop_with_a_subagent_running_keeps_working() {
        let tasks = [("shell", "running"), ("subagent", "running")];
        assert_eq!(run(&[stop(&tasks)], None).status, Status::Working);
    }

    #[test]
    fn answered_drops_only_a_notified_prompt() {
        let working = run(&[event("UserPromptSubmit")], None);
        let notified = run(&[notification("permission_prompt")], Some(working.clone()));
        let answered = mark_answered(&notified, NOW + 5.0).expect("a notified prompt");
        assert_eq!(answered.status, Status::Working);
        assert_eq!(answered.status_since, NOW + 5.0);
        assert!(answered.pending.is_empty());
        // The session's own prompt stays open
        let both = run(&[tool("PermissionRequest", "Bash")], Some(notified));
        let kept = mark_answered(&both, NOW + 5.0).expect("a notified prompt");
        assert_eq!((kept.status, kept.status_since), (Status::Permission, NOW));
        assert_eq!(kept.pending, [pending("main", Waiting::Permission)]);
        let asked = run(&[tool("PermissionRequest", "Bash")], Some(working.clone()));
        assert_eq!(mark_answered(&asked, NOW + 5.0), None);
        let elicited = run(&[notification("elicitation_dialog")], Some(working.clone()));
        assert_eq!(mark_answered(&elicited, NOW + 5.0), None);
        assert_eq!(mark_answered(&working, NOW + 5.0), None);
    }

    #[test]
    fn a_subagent_working_after_an_interrupt_keeps_the_session_working() {
        let settled = mark_interrupted(&run(&[event("UserPromptSubmit")], None), NOW);
        assert!(!may_be_interrupted(&settled));
        // Esc left a background agent running: its hooks are the only sign of it
        let r = run(&[by("a1", tool("PreToolUse", "Bash"))], Some(settled));
        assert_eq!(
            (r.status, r.agents.clone()),
            (Status::Working, vec!["a1".into()])
        );
        assert!(!may_be_interrupted(&r));
        // A second agent counts too, though the session already shows as working
        let r = run(&[by("a2", tool("PostToolUse", "Bash"))], Some(r));
        assert_eq!(r.agents, ["a1", "a2"]);
        // Once the last one stops, the transcript decides again
        let r = run(&[by("a1", event("SubagentStop"))], Some(r));
        assert!(!may_be_interrupted(&r));
        let r = run(&[by("a2", event("SubagentStop"))], Some(r));
        assert!(r.agents.is_empty() && may_be_interrupted(&r));
    }

    #[test]
    fn subagents_of_a_running_turn_are_the_turns_own() {
        let r = run(
            &[
                event("UserPromptSubmit"),
                by("a1", tool("PreToolUse", "Bash")),
            ],
            None,
        );
        assert!(r.agents.is_empty() && may_be_interrupted(&r));
        // A record first made by a subagent's hook knows of no turn to have ended
        let r = run(&[by("a1", tool("PreToolUse", "Bash"))], None);
        assert!(r.agents.is_empty());
    }

    #[test]
    fn the_lead_acting_again_owns_the_subagents_from_then_on() {
        let settled = mark_interrupted(&run(&[event("UserPromptSubmit")], None), NOW);
        let r = run(&[by("a1", tool("PreToolUse", "Bash"))], Some(settled));
        // a1 ends and its notification starts a turn of the lead's, with no prompt
        let r = run(
            &[
                by("a1", event("SubagentStop")),
                by("a9", tool("PreToolUse", "Bash")),
                tool("PreToolUse", "Agent"),
                by("a2", tool("PreToolUse", "Bash")),
            ],
            Some(r),
        );
        // a9 was left from before; Esc may now stop the turn and a2 with it
        assert!(r.agents.is_empty() && may_be_interrupted(&r));
    }

    #[test]
    fn an_interrupt_forgets_the_agents() {
        let settled = mark_interrupted(&run(&[event("UserPromptSubmit")], None), NOW);
        let r = run(&[by("a1", tool("PreToolUse", "Bash"))], Some(settled));
        assert!(mark_interrupted(&r, NOW).agents.is_empty());
    }

    #[test]
    fn a_new_turn_or_stop_forgets_the_agents_after_an_interrupt() {
        let settled = mark_interrupted(&run(&[event("UserPromptSubmit")], None), NOW);
        let r = run(&[by("a1", tool("PreToolUse", "Bash"))], Some(settled));
        for e in ["UserPromptSubmit", "Stop", "StopFailure", "SessionStart"] {
            assert!(run(&[event(e)], Some(r.clone())).agents.is_empty(), "{e}");
        }
    }

    #[test]
    fn seen_settles_a_finished_session_as_idle() {
        let seen = mark_seen(&run(&[event("Stop")], None), NOW + 5.0);
        assert_eq!((seen.status, seen.status_since), (Status::Idle, NOW + 5.0));
    }

    #[test]
    fn interrupted_settles_a_session_as_idle_and_clears_its_waits() {
        let asked = run(&[tool("PermissionRequest", "Bash")], None);
        let r = mark_interrupted(&asked, NOW + 5.0);
        assert_eq!(
            (r.status, r.status_since, r.background),
            (Status::Idle, NOW + 5.0, 0)
        );
        assert!(r.pending.is_empty());
    }

    #[test]
    fn apply_event_does_not_modify_its_input() {
        let r = run(&[event("SessionStart")], None);
        let before = r.clone();
        run(&[event("UserPromptSubmit")], Some(r.clone()));
        assert_eq!(r, before);
    }

    #[test]
    fn sort_puts_what_needs_you_first_and_oldest_first() {
        let rec = |status, updated_at| Record {
            status,
            updated_at,
            ..Record::default()
        };
        let a = rec(Status::Working, 1.0);
        let b = rec(Status::Permission, 9.0);
        let c = rec(Status::Permission, 2.0);
        let d = rec(Status::Input, 0.0);
        let mut all = vec![a.clone(), b.clone(), c.clone(), d.clone()];
        all.sort_by(|x, y| sort_key(x).partial_cmp(&sort_key(y)).unwrap());
        assert_eq!(all, vec![c, b, d, a.clone()]);
        // Every status in display order, the unknown one last instead of failing
        let order = [
            Status::Permission,
            Status::Input,
            Status::Done,
            Status::Working,
            Status::Shell,
            Status::Idle,
            Status::Unknown,
        ];
        let mut all: Vec<Record> = order.iter().rev().map(|&s| rec(s, 0.0)).collect();
        all.sort_by(|x, y| sort_key(x).partial_cmp(&sort_key(y)).unwrap());
        assert_eq!(all.iter().map(|r| r.status).collect::<Vec<_>>(), order);
    }

    #[test]
    fn status_since_survives_hooks_that_keep_the_status() {
        let asked = apply_event(None, &tool("PermissionRequest", "Bash"), NOW);
        let later = apply_event(Some(&asked), &notification("permission_prompt"), NOW + 30.0);
        assert_eq!((later.status_since, later.updated_at), (NOW, NOW + 30.0));
        let working = apply_event(Some(&later), &tool("PostToolUse", "Bash"), NOW + 40.0);
        assert_eq!(working.status_since, NOW + 40.0);
    }

    #[test]
    fn project_is_the_folder_name() {
        let at = |cwd: &str| Record {
            cwd: cwd.into(),
            ..Record::default()
        };
        assert_eq!(project(&at("/w/notes/")), "notes");
        assert_eq!(project(&at("/w/notes///")), "notes");
        assert_eq!(project(&at("/")), "?");
        assert_eq!(project(&Record::default()), "?");
    }

    #[test]
    fn since_falls_back_to_updated_at() {
        let r = Record {
            updated_at: 7.0,
            ..Record::default()
        };
        assert_eq!(since(&r), 7.0);
        let r = Record {
            status_since: 3.0,
            ..r
        };
        assert_eq!(since(&r), 3.0);
    }

    #[test]
    fn new_record_is_empty_and_idle() {
        let r = new_record("abc");
        assert_eq!((r.id.as_str(), r.status), ("abc", Status::Idle));
        assert_eq!((r.status_since, r.updated_at, r.background), (0.0, 0.0, 0));
        assert!(r.pending.is_empty() && r.mux.is_none() && r.usage.is_none());
    }

    #[test]
    fn status_groups() {
        assert_eq!(NEEDS_YOU, [Status::Permission, Status::Input]);
        assert_eq!(TIMED, [Status::Permission, Status::Input, Status::Shell]);
        assert_eq!(
            INTERRUPTIBLE,
            [Status::Working, Status::Permission, Status::Input]
        );
    }

    #[test]
    fn unknown_status_loads_and_serializes_harmlessly() {
        let r: Record = serde_json::from_str(r#"{"id":"s","status":"error"}"#).unwrap();
        assert_eq!(r.status, Status::Unknown);
        assert_eq!(serde_json::to_value(r.status).unwrap(), "unknown");
        let back: Record = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(back, r);
    }

    #[test]
    fn record_round_trips_with_pending() {
        let r = run(&[tool("PermissionRequest", "Bash")], None);
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains(r#""status":"permission""#));
        assert_eq!(serde_json::from_str::<Record>(&json).unwrap(), r);
    }

    #[test]
    fn record_loads_with_missing_fields() {
        let r: Record = serde_json::from_str(r#"{"id":"s","cwd":"/a"}"#).unwrap();
        assert_eq!(
            (r.status, r.cwd.as_str(), r.started_at),
            (Status::Idle, "/a", 0.0)
        );
    }

    #[test]
    fn event_background_tasks_are_lenient() {
        let parse = |json: &str| {
            serde_json::from_str::<Event>(json)
                .unwrap()
                .background_tasks
        };
        assert!(parse(r#"{"background_tasks":"nope"}"#).is_empty());
        assert!(parse(r#"{"background_tasks":null}"#).is_empty());
        assert!(parse(r#"{"background_tasks":{"status":"running"}}"#).is_empty());
        assert!(parse(r#"{}"#).is_empty());
        let tasks =
            parse(r#"{"background_tasks":[1,"x",null,{"type":"shell","status":"running"},{}]}"#);
        assert_eq!(
            tasks,
            vec![
                BackgroundTask {
                    status: Some("running".into()),
                    kind: Some("shell".into())
                },
                BackgroundTask::default(),
            ]
        );
    }

    #[test]
    fn event_fields_of_the_wrong_type_read_as_absent() {
        let e: Event =
            serde_json::from_str(r#"{"session_id":"s","agent_id":5,"tool_name":null,"cwd":"/x"}"#)
                .unwrap();
        assert_eq!(
            (e.agent_id, e.tool_name, e.cwd),
            (None, None, Some("/x".into()))
        );
    }

    const NAMES: [&str; 11] = [
        "SessionStart",
        "SessionEnd",
        "UserPromptSubmit",
        "PreToolUse",
        "PermissionRequest",
        "PostToolUse",
        "PostToolUseFailure",
        "Notification",
        "SubagentStop",
        "Stop",
        "StopFailure",
    ];

    fn arb_task() -> impl Strategy<Value = BackgroundTask> {
        (
            prop::option::of(prop::sample::select(vec![
                "running",
                "pending",
                "completed",
                "killed",
            ])),
            prop::option::of(prop::sample::select(vec!["shell", "subagent"])),
        )
            .prop_map(|(status, kind)| BackgroundTask {
                status: status.map(Into::into),
                kind: kind.map(Into::into),
            })
    }

    fn arb_event() -> impl Strategy<Value = Event> {
        (
            prop::sample::select(NAMES.to_vec()),
            prop::option::of(prop::sample::select(vec!["a1", "a2"])),
            prop::option::of(prop::sample::select(vec![
                "Bash",
                "AskUserQuestion",
                "ExitPlanMode",
            ])),
            prop::option::of(prop::sample::select(vec![
                "permission_prompt",
                "elicitation_dialog",
                "idle_prompt",
            ])),
            prop::collection::vec(arb_task(), 0..4),
        )
            .prop_map(|(name, agent, tool, notification, tasks)| Event {
                session_id: "s1".into(),
                hook_event_name: name.into(),
                agent_id: agent.map(Into::into),
                tool_name: tool.map(Into::into),
                notification_type: notification.map(Into::into),
                background_tasks: tasks,
                ..Event::default()
            })
    }

    proptest! {
        #[test]
        fn invariants_hold_for_any_event_sequence(
            events in prop::collection::vec(arb_event(), 1..=40)
        ) {
            let mut record: Option<Record> = None;
            for (i, e) in events.iter().enumerate() {
                let now = 100.0 + i as f64;
                let next = apply_event(record.as_ref(), e, now);
                let mut agents: Vec<&str> = next.pending.iter().map(|p| p.agent.as_str()).collect();
                agents.sort_unstable();
                let count = agents.len();
                agents.dedup();
                prop_assert_eq!(agents.len(), count, "an agent is pending twice");
                let any_permission = next.pending.iter().any(|p| p.kind == Waiting::Permission);
                prop_assert_eq!(next.status == Status::Permission, any_permission);
                prop_assert_eq!(
                    next.status == Status::Input,
                    !next.pending.is_empty() && !any_permission
                );
                let changed = record.as_ref().is_none_or(|r| r.status != next.status);
                let moved = record.as_ref().is_none_or(|r| r.status_since != next.status_since);
                prop_assert_eq!(moved, changed);
                prop_assert_eq!(next.updated_at, now);
                prop_assert_ne!(next.status, Status::Unknown);
                record = Some(next);
            }
        }
    }
}
