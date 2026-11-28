//! An agent-team lead and its teammates replayed through `cst hook` on a private tmux server,
//! and the status the sidebar shows for their window.
//!
//! Teammates in panes are Claude processes of their own, with sessions and hooks of their own,
//! in panes of the lead's window; their command line names the lead with
//! `--parent-session-id`. Each "Claude process" here is a long-lived dummy with that command
//! line, given to the hook as `CLAUDE_PID`.

mod support;

use std::fs;
use std::process::{Child, Command, Stdio};

use cst::core::state::{by_urgency, Record, Status};
use cst::core::store::process_start;
use cst::term::tmux::{panes, Cli};
use cst::ui::sidebar::load_entries;
use serde_json::{json, Value};
use support::{command, env, start, PrivateTmux, TestEnv};

const LEAD: &str = "lead-session";
const MATES: [&str; 2] = ["mate-one", "mate-two"];

/// A running background task of a `Stop`, as Claude Code lists it.
fn running(kind: &str) -> Value {
    json!({"type": kind, "status": "running"})
}

/// A Claude session in a pane of the team's window.
struct Member {
    id: &'static str,
    pane: String,
    /// The dummy Claude process.
    claude: Child,
}

/// One tmux window holding the lead's pane and, once [`Team::split`], a pane per teammate.
struct Team {
    tmux: PrivateTmux,
    env: TestEnv,
    /// `$TMUX` of the window's panes.
    tmux_var: String,
    lead: Member,
    mates: Vec<Member>,
}

impl Team {
    /// A private server whose only window holds the lead's pane; `None` when tmux is missing.
    fn start() -> Option<Self> {
        let tmux = PrivateTmux::new()?;
        let env = env();
        let pane = tmux.run(&[
            "-f",
            "/dev/null",
            "new-session",
            "-d",
            "-s",
            "t",
            "-x",
            "200",
            "-y",
            "50",
            "-P",
            "-F",
            "#{pane_id}",
            "sleep 600",
        ]);
        let pid = tmux.run(&["display-message", "-p", "-t", "t:", "#{pid}"]);
        let tmux_var = format!("{},{},0", tmux.socket_path().display(), pid.trim());
        let lead = Member {
            id: LEAD,
            pane: pane.trim().to_owned(),
            claude: claude(&[]),
        };
        Some(Team {
            tmux,
            env,
            tmux_var,
            lead,
            mates: Vec::new(),
        })
    }

    /// Opens a pane per teammate beside the lead's, each running a Claude process led by it.
    fn split(&mut self) {
        for id in MATES {
            let pane = self.tmux.run(&[
                "split-window",
                "-d",
                "-t",
                &self.lead.pane,
                "-P",
                "-F",
                "#{pane_id}",
                "sleep 600",
            ]);
            self.mates.push(Member {
                id,
                pane: pane.trim().to_owned(),
                claude: claude(&["--parent-session-id", LEAD]),
            });
        }
    }

    /// Runs `cst hook` for `member` with the hook input `fields`, from its pane and process.
    fn hook(&self, member: &Member, name: &str, fields: Value) {
        let mut input = json!({
            "session_id": member.id,
            "hook_event_name": name,
            "cwd": "/w/team",
        });
        input
            .as_object_mut()
            .expect("object")
            .extend(fields.as_object().expect("object").clone());
        let mut cmd = command(&self.env, &["hook"]);
        cmd.env("TMUX", &self.tmux_var)
            .env("TMUX_PANE", &member.pane)
            .env("CLAUDE_PID", member.claude.id().to_string());
        let out = start(cmd, input.to_string().as_bytes())
            .wait_with_output()
            .expect("wait for cst");
        assert_eq!(out.status.code(), Some(0), "{input}");
        let log = fs::read_to_string(self.env.state_dir().join("errors.log")).unwrap_or_default();
        assert!(log.is_empty(), "{input}: {log}");
    }

    fn lead(&self, name: &str, fields: Value) {
        self.hook(&self.lead, name, fields);
    }

    fn mate(&self, n: usize, name: &str, fields: Value) {
        self.hook(&self.mates[n], name, fields);
    }

    /// A session's first turn up to its tool call: start, prompt, tool.
    fn begin(&self, member: &Member, tool: &str) {
        self.hook(member, "SessionStart", json!({"source": "startup"}));
        self.hook(member, "UserPromptSubmit", json!({}));
        self.hook(member, "PreToolUse", json!({"tool_name": tool}));
        self.hook(member, "PostToolUse", json!({"tool_name": tool}));
    }

    /// The lead creates its team and spawns its teammates.
    fn lead_spawns(&self) {
        self.begin(&self.lead, "TeamCreate");
        self.lead("PreToolUse", json!({"tool_name": "Agent"}));
        self.lead("PostToolUse", json!({"tool_name": "Agent"}));
    }

    /// The lead ends its turn with its two teammates running.
    fn lead_stops(&self) {
        let tasks = [running("teammate"), running("teammate")];
        self.lead("Stop", json!({"background_tasks": tasks}));
    }

    /// Teammate `n` starts a shell command in the background and ends its turn waiting on it.
    fn mate_waits_on_shell(&self, n: usize) {
        let mate = &self.mates[n];
        self.begin(mate, "Bash");
        self.hook(
            mate,
            "Stop",
            json!({"background_tasks": [running("shell")]}),
        );
    }

    /// The status of the window as the sidebar shows it: the live records of the session
    /// directory, most urgent first, grouped into the server's windows by `load_entries`.
    fn window_status(&self) -> Status {
        let mut records: Vec<Record> = fs::read_dir(self.env.runtime_dir())
            .expect("read the records")
            .filter_map(|e| {
                let path = e.expect("entry").path();
                (path.extension()? == "json").then_some(path)
            })
            .filter_map(|path| serde_json::from_slice(&fs::read(path).ok()?).ok())
            .filter(|r: &Record| r.pid.is_some_and(|p| process_start(p) == r.pid_start))
            .collect();
        records.sort_by(by_urgency);
        let socket = self.tmux.socket_path().display().to_string();
        let listed = panes(&Cli::at(&socket));
        let entries = load_entries(&records, &listed, &socket);
        assert_eq!(entries.len(), 1, "one window: {entries:?}");
        entries[0].status
    }
}

impl Drop for Team {
    fn drop(&mut self) {
        for m in std::iter::once(&mut self.lead).chain(&mut self.mates) {
            let _ = m.claude.kill();
            let _ = m.claude.wait();
        }
    }
}

/// A long-lived process standing for Claude, with `args` on its command line.
fn claude(args: &[&str]) -> Child {
    // `; :` keeps the shell alive rather than exec'ing sleep, so its command line stays
    Command::new("sh")
        .args(["-c", "sleep 300; :", "claude"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn the dummy claude")
}

/// Teammates wake and finish: the window follows them, then ends with the lead's turn.
fn teammates_finish(team: &Team, seen: &mut Vec<(&'static str, Status)>) {
    // A message wakes a teammate, which works again
    team.mate(0, "UserPromptSubmit", json!({}));
    team.mate(0, "PreToolUse", json!({"tool_name": "Read"}));
    seen.push(("one teammate works", team.window_status()));
    // Both teammates finish, their shell commands done
    for n in 0..MATES.len() {
        team.mate(n, "UserPromptSubmit", json!({}));
        team.mate(n, "Stop", json!({"background_tasks": []}));
    }
    seen.push(("all teammates done", team.window_status()));
}

#[test]
fn a_team_in_panes_seen_before_the_lead_stops() {
    let Some(mut team) = Team::start() else {
        return;
    };
    team.lead_spawns();
    team.split();
    for n in 0..MATES.len() {
        team.mate_waits_on_shell(n);
    }
    team.lead_stops();
    let mut seen = vec![("teammates on shell", team.window_status())];
    teammates_finish(&team, &mut seen);
    assert_eq!(
        seen,
        [
            ("teammates on shell", Status::Shell),
            ("one teammate works", Status::Working),
            ("all teammates done", Status::Done),
        ]
    );
}

#[test]
fn a_team_in_panes_seen_after_the_lead_stops() {
    let Some(mut team) = Team::start() else {
        return;
    };
    team.lead_spawns();
    team.lead_stops();
    // Nothing yet tells the teammates from in-process ones
    let mut seen = vec![("lead stopped, no teammate yet", team.window_status())];
    team.split();
    for n in 0..MATES.len() {
        team.mate_waits_on_shell(n);
    }
    seen.push(("teammates on shell", team.window_status()));
    teammates_finish(&team, &mut seen);
    assert_eq!(
        seen,
        [
            ("lead stopped, no teammate yet", Status::Working),
            ("teammates on shell", Status::Shell),
            ("one teammate works", Status::Working),
            ("all teammates done", Status::Done),
        ]
    );
}

#[test]
fn in_process_teammates_keep_the_lead_working() {
    let Some(team) = Team::start() else {
        return;
    };
    team.lead_spawns();
    team.lead_stops();
    let mut seen = vec![("lead stopped", team.window_status())];
    // In-process teammates work through the lead's own hooks
    team.lead(
        "PreToolUse",
        json!({"tool_name": "Bash", "agent_id": "mate-in-process"}),
    );
    seen.push(("a teammate's tool call", team.window_status()));
    assert_eq!(
        seen,
        [
            ("lead stopped", Status::Working),
            ("a teammate's tool call", Status::Working),
        ]
    );
}
