//! The interactive event loop behind a bare `autocode` invocation.
//!
//! One `Agent` — and therefore one kernel session and one event chain — serves the whole
//! sitting, so successive prompts continue a conversation and the audit log reads as a single
//! coherent transcript.
//!
//! Streaming and interrupt fall out of one `select!`: the turn future is polled alongside the
//! session's broadcast tap and the keyboard, so tokens land on screen as they arrive AND a
//! cancel keypress is seen *during* the turn rather than after it. Interrupting simply stops
//! polling the turn future and drops it, which cancels the work in flight.

use std::collections::HashMap;
use std::io::{self, Stdout};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use auto_events::EventEnvelope;
use auto_events::event::{Event as KEvent, ToolCallId};
use crossterm::event::{Event as CEvent, EventStream, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use futures::StreamExt;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use serde_json::Value;
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use tokio::task::JoinHandle;

use super::render::render;
use super::state::{AppState, CommandSuggestion, Entry, Stage, fold};
use crate::agent::{Agent, Profile, RunReport};
use crate::config::Config;
use crate::gateway::Gateway;
use crate::skills::Skill;
use crate::slash::{self, Slash};
use crate::stations::Station;

/// Lines a PageUp/PageDown moves the scrollback.
const PAGE: u16 = 10;

/// Spinner/elapsed refresh interval while a turn is in flight.
const TICK: Duration = Duration::from_millis(100);

/// Idle-loop cadence. This drives station inbox delivery and session-scoped wake jobs; neither
/// runs in the middle of an active agent turn.
const IDLE_TICK: Duration = Duration::from_millis(250);

#[derive(Debug)]
struct ScheduledJob {
    id: u64,
    prompt: String,
    next: Instant,
    every: Option<Duration>,
}

enum SubagentStatus {
    Running(JoinHandle<anyhow::Result<RunReport>>),
    Completed,
    Failed(String),
    Cancelled,
}

struct SubagentTask {
    id: u64,
    kind: crate::subagent::SubagentKind,
    task: String,
    status: SubagentStatus,
}

#[derive(Default)]
struct SubagentTasks {
    tasks: Vec<SubagentTask>,
    next_id: u64,
}

struct SubagentOutcome {
    id: u64,
    kind: crate::subagent::SubagentKind,
    task: String,
    result: anyhow::Result<RunReport>,
}

impl SubagentTasks {
    fn insert(
        &mut self,
        kind: crate::subagent::SubagentKind,
        task: String,
        handle: JoinHandle<anyhow::Result<RunReport>>,
    ) -> u64 {
        self.next_id = self.next_id.saturating_add(1);
        let id = self.next_id;
        self.tasks.push(SubagentTask {
            id,
            kind,
            task,
            status: SubagentStatus::Running(handle),
        });
        id
    }

    fn cancel(&mut self, id: u64) -> bool {
        let Some(item) = self.tasks.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        let SubagentStatus::Running(handle) = &item.status else {
            return false;
        };
        handle.abort();
        item.status = SubagentStatus::Cancelled;
        true
    }

    async fn collect(&mut self) -> Vec<SubagentOutcome> {
        let mut outcomes = Vec::new();
        while let Some(index) = self.tasks.iter().position(
            |item| matches!(&item.status, SubagentStatus::Running(handle) if handle.is_finished()),
        ) {
            let placeholder = SubagentStatus::Cancelled;
            let SubagentStatus::Running(handle) =
                std::mem::replace(&mut self.tasks[index].status, placeholder)
            else {
                unreachable!()
            };
            let result = match handle.await {
                Ok(result) => result,
                Err(error) => Err(anyhow::anyhow!("worker join failed: {error}")),
            };
            self.tasks[index].status = match &result {
                Ok(_) => SubagentStatus::Completed,
                Err(error) => SubagentStatus::Failed(error.to_string()),
            };
            outcomes.push(SubagentOutcome {
                id: self.tasks[index].id,
                kind: self.tasks[index].kind,
                task: self.tasks[index].task.clone(),
                result,
            });
        }
        outcomes
    }

    fn listing(&self) -> String {
        if self.tasks.is_empty() {
            return "no subagents".into();
        }
        let mut text = String::from("subagents:");
        for item in &self.tasks {
            let status = match &item.status {
                SubagentStatus::Running(_) => "running".to_string(),
                SubagentStatus::Completed => "completed".to_string(),
                SubagentStatus::Cancelled => "cancelled".to_string(),
                SubagentStatus::Failed(error) => format!("failed: {error}"),
            };
            text.push_str(&format!(
                "\n  {}  {:?}  {}  {}",
                item.id, item.kind, status, item.task
            ));
        }
        text.push_str("\n/agents cancel <id> stops a running worker");
        text
    }
}

/// Honest per-tool stats the agent records, keyed by call_id.
type ToolStats = Arc<Mutex<HashMap<ToolCallId, Value>>>;

/// What a bare `autocode` was invoked with.
pub struct Options {
    pub workspace: PathBuf,
    /// `--model`; falls back to the configured default. May be an alias.
    pub model: Option<String>,
    pub profile: Profile,
    /// `--rounds`; falls back to the configured default.
    pub rounds: Option<u32>,
}

/// Start an interactive session. Everything that can fail with a message the user needs to READ
/// (no gateway configured, unwritable session store) fails here — before the alternate screen is
/// entered, so the error is not wiped off the terminal on the way out.
pub async fn run(opts: Options) -> Result<()> {
    let workspace = opts.workspace;
    let cfg = Config::load(&workspace);
    let model = cfg.resolve(&opts.model.unwrap_or_else(|| cfg.model.clone()));
    let rounds = opts.rounds.unwrap_or(cfg.rounds);
    let skills = crate::skills::load_skills(&workspace);

    let gateway = Gateway::from_env()?.with_endpoints(&cfg);
    let store = crate::open_store(&workspace)?;
    let session = crate::new_session_cfg(&store, &cfg)?;
    let policy = cfg.policy(&workspace);
    let mut agent = Agent::build(
        opts.profile,
        model,
        &workspace,
        gateway,
        session,
        policy,
        crate::sandbox(),
        rounds,
    );
    agent.set_verify_commands(cfg.verify.clone());
    // The whole point of the TUI: tokens appear as they are produced.
    agent.set_stream(true);
    // Conversational framing, both halves (`docs/TUI-CONVERSATIONAL-TURNS.md`): the gate stops
    // reading a no-edit answer as a stall, and the prompt tells the model it may answer without
    // exploring. Scoped to the interactive session — `autocode run` and bench are untouched.
    agent.set_chat_mode(true);
    agent.augment_system(crate::prompts::CHAT_ADDENDUM);

    let mut terminal = enter()?;
    let result = event_loop(&mut agent, &cfg, &skills, &mut terminal).await;
    let cleanup = leave(&mut terminal);
    result.and(cleanup.map_err(Into::into))
}

/// Put the terminal into raw mode + alternate screen, undoing partial setup if a step fails — a
/// half-configured terminal that is never restored is how a crashed TUI wrecks a shell.
fn enter() -> Result<Terminal<CrosstermBackend<Stdout>>> {
    enable_raw_mode()?;
    if let Err(e) = execute!(io::stdout(), EnterAlternateScreen) {
        let _ = disable_raw_mode();
        return Err(e.into());
    }
    match Terminal::new(CrosstermBackend::new(io::stdout())) {
        Ok(t) => Ok(t),
        Err(e) => {
            let _ = both(disable_raw_mode, || {
                execute!(io::stdout(), LeaveAlternateScreen)
            });
            Err(e.into())
        }
    }
}

/// Restore the terminal. Both steps always run.
fn leave(terminal: &mut Terminal<CrosstermBackend<Stdout>>) -> io::Result<()> {
    let r = both(disable_raw_mode, || {
        execute!(terminal.backend_mut(), LeaveAlternateScreen)
    });
    let _ = terminal.show_cursor();
    r
}

/// Run both steps unconditionally and report the first failure, rather than short-circuiting on
/// the first error: a failing `disable_raw_mode` must never skip leaving the alternate screen,
/// or the terminal is stranded in the alt screen forever.
fn both(a: impl FnOnce() -> io::Result<()>, b: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    let ra = a();
    let rb = b();
    ra.and(rb)
}

/// Idle loop: edit the composer, scroll, recall previous prompts, submit.
async fn event_loop(
    agent: &mut Agent,
    cfg: &Config,
    skills: &[Skill],
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
) -> Result<()> {
    let mut reader = EventStream::new();
    let mut state = AppState::new(agent.model(), agent.workspace());
    state.gateway = gateway_host(&gateway_base());
    let session_id = agent.session().id().to_string().to_ascii_lowercase();
    let default_station = format!("main-{}", &session_id[..8.min(session_id.len())]);
    let mut station = Station::open(agent.workspace(), &default_station)?;
    state.entries.push(Entry::Notice(format!(
        "station {} online - /stations lists peers, /send delivers a message",
        station.name()
    )));
    let mut jobs: Vec<ScheduledJob> = Vec::new();
    let mut next_job_id = 1_u64;
    let mut subagents = SubagentTasks::default();
    // Previously submitted prompts, oldest first, for Up/Down recall.
    let mut submitted: Vec<String> = Vec::new();
    let mut recall: Option<usize> = None;

    loop {
        for outcome in subagents.collect().await {
            match outcome.result {
                Ok(report) => {
                    let final_text = report.final_text.trim();
                    if !final_text.is_empty() {
                        state.entries.push(Entry::Assistant(final_text.into()));
                        agent.push_history(
                            &format!(
                                "Subagent {} {:?} result for: {}",
                                outcome.id, outcome.kind, outcome.task
                            ),
                            final_text,
                        );
                    }
                    state.entries.push(Entry::Notice(format!(
                        "subagent {} complete - {}",
                        outcome.id,
                        summary(&report)
                    )));
                }
                Err(error) => state.entries.push(Entry::Error(format!(
                    "subagent {} failed: {error}",
                    outcome.id
                ))),
            }
        }
        if let Some(index) = jobs.iter().position(|job| job.next <= Instant::now()) {
            let mut job = jobs.remove(index);
            let id = job.id;
            let prompt = job.prompt.clone();
            state
                .entries
                .push(Entry::Notice(format!("wake job {id} fired")));
            state.entries.push(Entry::User(prompt.clone()));
            run_turn(agent, &prompt, &mut state, &mut reader, terminal).await?;
            // No catch-up burst: if a recurring job became due while its prior turn was still
            // running, schedule the next interval from completion rather than firing repeatedly.
            if let Some(every) = job.every {
                job.next = Instant::now() + every;
                jobs.push(job);
            }
            continue;
        }
        terminal.draw(|f| render(f, &state))?;

        let key = tokio::select! {
            event = reader.next() => match event {
            None => break, // stdin closed
            Some(Ok(CEvent::Key(k))) if k.kind == KeyEventKind::Press => k,
            Some(_) => continue, // resize / mouse / key-release → just redraw
            },
            _ = tokio::time::sleep(IDLE_TICK) => {
                match station.poll() {
                    Ok(messages) => for message in messages {
                        state.entries.push(Entry::Notice(format!(
                            "message from {}: {}", message.from, message.text
                        )));
                    },
                    Err(e) => state.entries.push(Entry::Error(format!("station inbox: {e}"))),
                }
                continue;
            }
        };

        match (key.code, key.modifiers) {
            (KeyCode::Char('c'), KeyModifiers::CONTROL) => break,
            // Ctrl-D is EOF only on an empty composer, matching every other REPL — otherwise a
            // stray Ctrl-D while typing would discard the draft and quit.
            (KeyCode::Char('d'), KeyModifiers::CONTROL) if state.composer.is_empty() => break,

            (KeyCode::F(1), _) => state.help = !state.help,

            (KeyCode::PageUp, _) => state.scroll_up(PAGE),
            (KeyCode::PageDown, _) => state.scroll_down(PAGE),

            // Up/Down recall previous prompts (PgUp/PgDn is the scrollback).
            (KeyCode::Up, _) if !state.suggestions.is_empty() => {
                state.suggestion = state.suggestion.saturating_sub(1);
            }
            (KeyCode::Down, _) if !state.suggestions.is_empty() => {
                state.suggestion = (state.suggestion + 1).min(state.suggestions.len() - 1);
            }
            (KeyCode::Up, _) => {
                recall_prev(&mut state, &submitted, &mut recall);
                refresh_suggestions(&mut state, skills);
            }
            (KeyCode::Down, _) => {
                recall_next(&mut state, &submitted, &mut recall);
                refresh_suggestions(&mut state, skills);
            }
            (KeyCode::Tab, _) if !state.suggestions.is_empty() => {
                let command = state.suggestions[state.suggestion].command.clone();
                state.composer = format!("{command} ");
                refresh_suggestions(&mut state, skills);
            }

            // Newline inside the composer. Terminals cannot generally distinguish Shift+Enter,
            // so Alt+Enter and Ctrl-J are the two portable bindings.
            (KeyCode::Enter, KeyModifiers::ALT) | (KeyCode::Char('j'), KeyModifiers::CONTROL) => {
                state.composer.push('\n');
                refresh_suggestions(&mut state, skills);
            }

            (KeyCode::Enter, _) => {
                let line = state.composer.trim().to_string();
                state.composer.clear();
                state.suggestions.clear();
                recall = None;
                if line.is_empty() {
                    continue;
                }
                submitted.push(line.clone());
                state.entries.push(Entry::User(line.clone()));
                state.scroll = 0;

                match local_command(
                    &line,
                    &mut state,
                    agent,
                    cfg,
                    &mut jobs,
                    &mut next_job_id,
                    &mut station,
                    &mut subagents,
                )
                .await
                {
                    Some(Local::Quit) => break,
                    Some(Local::Handled) => continue,
                    None => {}
                }

                match slash::dispatch(&line, skills, &cfg.summary()) {
                    Slash::Print(text) => state.entries.push(Entry::Notice(text)),
                    Slash::Run {
                        system_add,
                        task,
                        read_only,
                    } => {
                        // A read-only skill narrows this one turn. Releasing restores the mode
                        // the agent was built with, so this can never widen past config.
                        agent.set_read_only(read_only);
                        agent.set_turn_system(system_add);
                        run_turn(agent, &task, &mut state, &mut reader, terminal).await?;
                    }
                }
            }

            (KeyCode::Backspace, _) => {
                state.composer.pop();
                refresh_suggestions(&mut state, skills);
            }
            (KeyCode::Esc, _) => {
                if state.help {
                    state.help = false;
                } else {
                    state.composer.clear();
                    state.suggestions.clear();
                }
            }
            // Printable input. SHIFT is expected (it is how capitals arrive); CONTROL/ALT
            // combinations are commands, not text, so they must not land in the draft.
            (KeyCode::Char(c), m)
                if !m.contains(KeyModifiers::CONTROL) && !m.contains(KeyModifiers::ALT) =>
            {
                state.composer.push(c);
                refresh_suggestions(&mut state, skills);
            }
            _ => {}
        }
    }
    Ok(())
}

/// Refresh the keyboard-first command palette. It is intentionally pure over the draft and
/// loaded skills: typing `/` opens it, additional characters filter it, arrows select, and Tab
/// completes. Once arguments begin, the palette closes so it never covers normal composition.
fn refresh_suggestions(state: &mut AppState, skills: &[Skill]) {
    state.suggestions = command_suggestions(&state.composer, skills);
    state.suggestion = state
        .suggestion
        .min(state.suggestions.len().saturating_sub(1));
}

fn command_suggestions(input: &str, skills: &[Skill]) -> Vec<CommandSuggestion> {
    let token = input.trim_start();
    if !token.starts_with('/') || token.chars().any(char::is_whitespace) {
        return Vec::new();
    }
    let builtins = [
        ("/help", "show commands and skills"),
        ("/skills", "list available skills"),
        ("/config", "show resolved configuration"),
        ("/model", "show or switch the active model"),
        ("/models", "list configured and live models"),
        ("/agent", "run an explorer, reviewer, or test-runner child"),
        ("/agents", "show the subagent command surface"),
        ("/wake", "run a prompt once after a delay"),
        ("/loop", "run a prompt repeatedly while this TUI is open"),
        ("/tasks", "list or cancel wake and loop jobs"),
        ("/station", "show or rename this TUI station"),
        ("/stations", "list station mailboxes"),
        ("/send", "message another station"),
        ("/inbox", "show this station's durable inbox"),
        (
            "/computer",
            "approve, deny, stop, or inspect Windows control requests",
        ),
        ("/clear", "clear visible conversation context"),
        ("/new", "start a fresh visible conversation"),
        ("/quit", "exit autocode"),
    ];
    let mut out = builtins
        .into_iter()
        .filter(|(command, _)| command.starts_with(token))
        .map(|(command, description)| CommandSuggestion {
            command: command.to_string(),
            description: description.to_string(),
        })
        .collect::<Vec<_>>();
    for skill in skills {
        let command = format!("/{}", skill.name);
        if command.starts_with(token) && !out.iter().any(|item| item.command == command) {
            out.push(CommandSuggestion {
                command,
                description: format!("skill: {}", skill.description),
            });
        }
    }
    out
}

/// Replace the draft with an older prompt.
fn recall_prev(state: &mut AppState, submitted: &[String], recall: &mut Option<usize>) {
    if submitted.is_empty() {
        return;
    }
    let idx = match *recall {
        None => submitted.len() - 1,
        Some(0) => 0,
        Some(i) => i - 1,
    };
    *recall = Some(idx);
    state.composer = submitted[idx].clone();
}

/// Step back toward the newest prompt; past the end, restore an empty draft.
fn recall_next(state: &mut AppState, submitted: &[String], recall: &mut Option<usize>) {
    let Some(i) = *recall else { return };
    if i + 1 < submitted.len() {
        *recall = Some(i + 1);
        state.composer = submitted[i + 1].clone();
    } else {
        *recall = None;
        state.composer.clear();
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Local {
    Quit,
    Handled,
}

/// Which commands the TUI owns itself, because they act on the *session* rather than asking the
/// model to do something. `None` falls through to the shared slash dispatcher, so skills behave
/// identically here and on the command line.
fn local_kind(line: &str) -> Option<Local> {
    match line.split_whitespace().next()? {
        "/quit" | "/q" | "/exit" => Some(Local::Quit),
        "/clear" | "/new" | "/model" | "/models" | "/agent" | "/agents" | "/wake" | "/loop"
        | "/tasks" | "/station" | "/stations" | "/send" | "/inbox" | "/computer" => {
            Some(Local::Handled)
        }
        _ => None,
    }
}

/// Apply a locally-owned command. Routing lives in [`local_kind`] so it can be tested without
/// constructing a gateway-backed `Agent`. Async because `/models` asks the live gateway.
async fn local_command(
    line: &str,
    state: &mut AppState,
    agent: &mut Agent,
    cfg: &Config,
    jobs: &mut Vec<ScheduledJob>,
    next_job_id: &mut u64,
    station: &mut Station,
    subagents: &mut SubagentTasks,
) -> Option<Local> {
    let kind = local_kind(line)?;
    if kind == Local::Quit {
        return Some(Local::Quit);
    }
    let mut parts = line.split_whitespace();
    match parts.next() {
        Some("/clear") | Some("/new") => {
            agent.clear_history();
            state.entries.clear();
            state.streaming.clear();
            state.reasoning.clear();
            state.scroll = 0;
            state.entries.push(Entry::Notice(
                "conversation cleared (the session's event log is unchanged)".into(),
            ));
        }
        Some("/model") => match parts.next() {
            Some(id) => {
                // Resolve config aliases (coding/fast/thinking/…) exactly as `--model` does, so
                // the session never runs on a literal alias string the gateway can't route.
                let resolved = cfg.resolve(id);
                agent.set_model(resolved.as_str());
                state.model = resolved.clone();
                let note = if resolved == id {
                    format!("model → {resolved}")
                } else {
                    format!("model → {resolved} (alias {id})")
                };
                state.entries.push(Entry::Notice(note));
            }
            None => state.entries.push(Entry::Notice(format!(
                "model is {} — /model <id or alias> switches, /models lists",
                agent.model()
            ))),
        },
        Some("/models") => {
            state.entries.push(Entry::Notice(models_listing(cfg).await));
        }
        Some("/agent") => {
            let kind = match parts.next() {
                Some("explorer") => Some(crate::subagent::SubagentKind::Explorer),
                Some("reviewer") => Some(crate::subagent::SubagentKind::Reviewer),
                Some("test-runner" | "test") => Some(crate::subagent::SubagentKind::TestRunner),
                _ => None,
            };
            let task = parts.collect::<Vec<_>>().join(" ");
            let Some(kind) = kind else {
                state.entries.push(Entry::Notice(
                    "usage: /agent <explorer|reviewer|test-runner> <task>".into(),
                ));
                return Some(Local::Handled);
            };
            if task.is_empty() {
                state.entries.push(Entry::Notice(
                    "usage: /agent <explorer|reviewer|test-runner> <task>".into(),
                ));
                return Some(Local::Handled);
            }
            match crate::subagent::spawn(
                kind,
                cfg,
                agent.workspace(),
                agent.session(),
                agent.sandbox_mode(),
                task.clone(),
            ) {
                Ok(handle) => {
                    let id = subagents.insert(kind, task, handle);
                    state.entries.push(Entry::Notice(format!(
                        "subagent {id} {kind:?} started in a policy-tightened child session"
                    )));
                }
                Err(error) => state
                    .entries
                    .push(Entry::Error(format!("subagent start failed: {error}"))),
            }
        }
        Some("/agents") => match parts.next() {
            Some("cancel") => match parts.next().and_then(|id| id.parse::<u64>().ok()) {
                Some(id) => state.entries.push(Entry::Notice(if subagents.cancel(id) {
                    format!("subagent {id} cancelled")
                } else {
                    format!("running subagent {id} not found")
                })),
                None => state
                    .entries
                    .push(Entry::Notice("usage: /agents cancel <id>".into())),
            },
            _ => state.entries.push(Entry::Notice(subagents.listing())),
        },
        Some("/wake") | Some("/loop") => {
            let recurring = line.starts_with("/loop");
            let delay = parts.next().and_then(parse_duration);
            let prompt = parts.collect::<Vec<_>>().join(" ");
            match (delay, prompt.is_empty()) {
                (Some(delay), false) => {
                    let id = *next_job_id;
                    *next_job_id = (*next_job_id).saturating_add(1);
                    jobs.push(ScheduledJob {
                        id,
                        prompt,
                        next: Instant::now() + delay,
                        every: recurring.then_some(delay),
                    });
                    let mode = if recurring { "loop" } else { "wake" };
                    state.entries.push(Entry::Notice(format!(
                        "{mode} job {id} scheduled in {}",
                        format_duration(delay)
                    )));
                }
                _ => state.entries.push(Entry::Notice(
                    "usage: /wake <10s|5m|2h> <prompt> or /loop <duration> <prompt>".into(),
                )),
            }
        }
        Some("/tasks") => match parts.next() {
            Some("cancel") => match parts.next().and_then(|id| id.parse::<u64>().ok()) {
                Some(id) => {
                    let before = jobs.len();
                    jobs.retain(|job| job.id != id);
                    state.entries.push(Entry::Notice(if jobs.len() < before {
                        format!("job {id} cancelled")
                    } else {
                        format!("job {id} not found")
                    }));
                }
                None => state
                    .entries
                    .push(Entry::Notice("usage: /tasks cancel <id>".into())),
            },
            _ if jobs.is_empty() => state
                .entries
                .push(Entry::Notice("no scheduled jobs".into())),
            _ => {
                let now = Instant::now();
                let mut listing = String::from("scheduled jobs:");
                for job in jobs.iter() {
                    let mode = if job.every.is_some() { "loop" } else { "wake" };
                    listing.push_str(&format!(
                        "\n  {}  {}  in {}  {}",
                        job.id,
                        mode,
                        format_duration(job.next.saturating_duration_since(now)),
                        job.prompt
                    ));
                }
                listing.push_str("\n/tasks cancel <id> stops a job");
                state.entries.push(Entry::Notice(listing));
            }
        },
        Some("/station") => match parts.next() {
            Some(name) => match station.rename(name) {
                Ok(()) => state
                    .entries
                    .push(Entry::Notice(format!("station renamed to {name}"))),
                Err(e) => state.entries.push(Entry::Error(e.to_string())),
            },
            None => state
                .entries
                .push(Entry::Notice(format!("station: {}", station.name()))),
        },
        Some("/stations") => match station.list() {
            Ok(names) => state.entries.push(Entry::Notice(format!(
                "stations:\n  {}",
                names.join("\n  ")
            ))),
            Err(e) => state.entries.push(Entry::Error(format!("stations: {e}"))),
        },
        Some("/send") => {
            let to = parts.next();
            let text = parts.collect::<Vec<_>>().join(" ");
            match to {
                Some(to) => match station.send(to, &text) {
                    Ok(()) => state
                        .entries
                        .push(Entry::Notice(format!("message sent to {to}"))),
                    Err(e) => state
                        .entries
                        .push(Entry::Error(format!("send failed: {e}"))),
                },
                None => state
                    .entries
                    .push(Entry::Notice("usage: /send <station> <message>".into())),
            }
        }
        Some("/inbox") => match station.read_all() {
            Ok(messages) if messages.is_empty() => {
                state.entries.push(Entry::Notice("inbox is empty".into()))
            }
            Ok(messages) => {
                let mut listing = String::from("inbox:");
                for message in messages.iter().rev().take(50).rev() {
                    listing.push_str(&format!("\n  {}: {}", message.from, message.text));
                }
                state.entries.push(Entry::Notice(listing));
            }
            Err(e) => state.entries.push(Entry::Error(format!("inbox: {e}"))),
        },
        Some("/computer") => {
            let args = parts.collect::<Vec<_>>();
            match computer_control(agent.workspace(), &args) {
                Ok(message) => state.entries.push(Entry::Notice(message)),
                Err(error) => state
                    .entries
                    .push(Entry::Error(format!("computer use: {error}"))),
            }
        }
        _ => {}
    }
    Some(Local::Handled)
}

fn computer_control(workspace: &std::path::Path, args: &[&str]) -> anyhow::Result<String> {
    use std::fs::{self, OpenOptions};
    use std::io::Write;

    let root = workspace.join(".auto/computer-use");
    let pending = root.join("pending");
    match args.first().copied() {
        Some("approve") | Some("deny") => {
            let id = args.get(1).copied().unwrap_or("");
            if id.len() != 32 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                anyhow::bail!("usage: /computer approve|deny <32-character request id>");
            }
            let request = pending.join(format!("{id}.json"));
            if !request.is_file() {
                anyhow::bail!("pending request {id} not found");
            }
            if args[0] == "approve" {
                fs::create_dir_all(&pending)?;
                let marker = pending.join(format!("{id}.approved"));
                match OpenOptions::new().write(true).create_new(true).open(&marker) {
                    Ok(mut file) => writeln!(file, "approved by TUI user")?,
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error.into()),
                }
                Ok(format!("computer action {id} approved once; the server will revalidate it"))
            } else {
                let _ = fs::remove_file(pending.join(format!("{id}.approved")));
                fs::remove_file(request)?;
                Ok(format!("computer action {id} denied and removed"))
            }
        }
        Some("requests") => {
            let mut requests = Vec::new();
            if pending.is_dir() {
                for entry in fs::read_dir(&pending)? {
                    let path = entry?.path();
                    if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                        continue;
                    }
                    let value: Value = serde_json::from_slice(&fs::read(&path)?)?;
                    requests.push(format!(
                        "{}  {}  {}  {}{}",
                        value["id"].as_str().unwrap_or("unknown"),
                        value["app"].as_str().unwrap_or("unknown"),
                        value["action"].as_str().unwrap_or("unknown"),
                        value["selector"].as_str().unwrap_or("unknown"),
                        if value["sensitive"].as_bool() == Some(true) { "  SENSITIVE" } else { "" }
                    ));
                }
            }
            requests.sort();
            Ok(if requests.is_empty() { "no pending computer actions".into() } else { format!("pending computer actions:\n  {}", requests.join("\n  ")) })
        }
        Some("stop") => {
            fs::create_dir_all(&root)?;
            fs::write(root.join("STOP"), b"stopped by TUI user\n")?;
            Ok("computer use emergency stop engaged".into())
        }
        Some("resume") => {
            let stop = root.join("STOP");
            if stop.exists() { fs::remove_file(stop)?; }
            Ok("computer use resumed; hard security blocks remain active".into())
        }
        _ => Ok("computer controls:\n  /computer requests\n  /computer approve <id>\n  /computer deny <id>\n  /computer stop\n  /computer resume".into()),
    }
}

fn parse_duration(text: &str) -> Option<Duration> {
    if text.len() < 2 {
        return None;
    }
    let (number, unit) = text.split_at(text.len() - 1);
    let value = number.parse::<u64>().ok()?;
    if value == 0 {
        return None;
    }
    let seconds = match unit {
        "s" => value,
        "m" => value.checked_mul(60)?,
        "h" => value.checked_mul(60 * 60)?,
        _ => return None,
    };
    Some(Duration::from_secs(seconds))
}

fn format_duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    if seconds >= 3600 && seconds.is_multiple_of(3600) {
        format!("{}h", seconds / 3600)
    } else if seconds >= 60 && seconds.is_multiple_of(60) {
        format!("{}m", seconds / 60)
    } else {
        format!("{seconds}s")
    }
}

/// The `/models` listing: configured aliases first (always available), then whatever the live
/// gateway enumerates, then each configured endpoint's own catalog. Every fetch failure is
/// reported in place of that one list — the other sections still render, so the command degrades
/// instead of dying with whichever server happens to be down.
async fn models_listing(cfg: &Config) -> String {
    let mut out = String::from(
        "models — switch with /model <id or alias>; <endpoint>/<model> targets a \
                      configured endpoint",
    );
    if !cfg.aliases.is_empty() {
        out.push_str("\naliases:");
        for (alias, model) in &cfg.aliases {
            out.push_str(&format!("\n  {alias:<10} → {model}"));
        }
    }
    match gateway_provider() {
        Ok(p) => match p.list_models().await {
            Ok(ids) if ids.is_empty() => out.push_str("\ngateway lists no models"),
            Ok(ids) => {
                out.push_str("\ngateway:");
                for id in ids {
                    out.push_str(&format!("\n  {id}"));
                }
            }
            Err(e) => out.push_str(&format!("\ngateway list unavailable: {e}")),
        },
        Err(e) => out.push_str(&format!("\ngateway not configured: {e}")),
    }
    for (name, ep) in &cfg.endpoints {
        match endpoint_model_ids(ep).await {
            Ok(ids) if ids.is_empty() => out.push_str(&format!("\n{name}: lists no models")),
            Ok(ids) => {
                out.push_str(&format!("\n{name}:"));
                for id in ids {
                    // Listed exactly as they must be typed back into /model.
                    out.push_str(&format!("\n  {name}/{id}"));
                }
            }
            Err(e) => out.push_str(&format!("\n  {name}: unavailable ({e})")),
        }
    }
    out
}

/// Where the gateway lives when nothing configures one — the kernel provider's own default.
const DEFAULT_GATEWAY_BASE: &str = "http://localhost:4000";

/// The gateway's base URL as the harness resolves it: process env, then `./.env`, then
/// `~/.autocode/.env` (see [`crate::envfile`]).
fn gateway_base() -> String {
    crate::envfile::var("LITELLM_BASE_URL").unwrap_or_else(|| DEFAULT_GATEWAY_BASE.to_string())
}

/// A provider for the `/models` listing, built from the SAME resolution the run path uses.
/// `LiteLlmProvider::from_env` reads the process environment only, so a key or base URL that lives
/// in a `.env` file would make `/models` report "not configured" while turns worked fine.
fn gateway_provider() -> Result<auto_provider::LiteLlmProvider, String> {
    let key = crate::envfile::var("LITELLM_MASTER_KEY")
        .ok_or_else(|| "LITELLM_MASTER_KEY not set".to_string())?;
    Ok(auto_provider::LiteLlmProvider::new(gateway_base(), key))
}

/// The `host:port` of a gateway base URL, for the header — enough to see at a glance that a
/// session is pointed at the wrong gateway, without spending header width on the scheme or path.
/// Falls back to the input when it does not look like a URL, since a wrong value is exactly what
/// this is meant to expose.
fn gateway_host(base: &str) -> String {
    let after_scheme = base.split_once("://").map(|(_, rest)| rest).unwrap_or(base);
    after_scheme
        .split(['/', '?'])
        .next()
        .filter(|h| !h.is_empty())
        .unwrap_or(base)
        .to_string()
}

/// One endpoint's `/v1/models` ids. Short deadline: a local server that is not running should
/// cost the listing a moment, not the three-minute wait a model call is allowed.
async fn endpoint_model_ids(ep: &crate::config::Endpoint) -> Result<Vec<String>, String> {
    let url = format!("{}/v1/models", ep.base_url.trim_end_matches('/'));
    let req = reqwest::Client::new()
        .get(url)
        .timeout(Duration::from_secs(3));
    // Same keyless rule as the chat path: no key configured ⇒ no Authorization header.
    let req = match ep.api_key.as_deref().filter(|k| !k.trim().is_empty()) {
        Some(k) => req.bearer_auth(k),
        None => req,
    };
    let resp = req.send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let body: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok(body
        .get("data")
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(|m| m.get("id").and_then(Value::as_str).map(String::from))
                .collect()
        })
        .unwrap_or_default())
}

/// Run one turn, streaming it. Returns once the turn finishes or the user interrupts.
async fn run_turn(
    agent: &mut Agent,
    task: &str,
    state: &mut AppState,
    reader: &mut EventStream,
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
) -> Result<()> {
    // Subscribe BEFORE the run starts, or the first events are missed.
    let mut rx = agent.session().subscribe();
    let stats = agent.tool_stats();
    let mark = state.entries.len();
    let started = Instant::now();
    let mut ticker = tokio::time::interval(TICK);

    state.scroll = 0;
    state.rounds = 0;
    state.elapsed_ms = 0;
    state.stage = Stage::Thinking;

    // Scope the turn future so its `&mut agent` borrow ends before the agent is touched again.
    let outcome: Option<RunReport> = {
        let fut = agent.run(task);
        tokio::pin!(fut);
        loop {
            terminal.draw(|f| render(f, state))?;
            tokio::select! {
                report = &mut fut => break Some(report),
                _ = ticker.tick() => {
                    state.tick = state.tick.wrapping_add(1);
                    state.elapsed_ms = started.elapsed().as_millis() as u64;
                }
                ev = rx.recv() => match ev {
                    Ok(env) => apply(state, &env, &stats),
                    // A lagging subscriber dropped events; the durable chain still has them.
                    // Keep tailing rather than tearing the turn down over a display gap.
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => {}
                },
                key = reader.next() => {
                    if let Some(Ok(CEvent::Key(k))) = key
                        && k.kind == KeyEventKind::Press
                    {
                        match (k.code, k.modifiers) {
                            (KeyCode::Esc, _) | (KeyCode::Char('c'), KeyModifiers::CONTROL) => {
                                // Leaving the loop drops `fut`, which cancels the work in
                                // flight — no separate cancellation channel needed.
                                break None;
                            }
                            (KeyCode::PageUp, _) => state.scroll_up(PAGE),
                            (KeyCode::PageDown, _) => state.scroll_down(PAGE),
                            _ => {}
                        }
                    }
                }
            }
        }
    };

    // The turn future resolving does NOT mean every event it emitted has been folded in: a fast
    // round can append several events (final ModelResponse, TurnCompleted, …) inside one poll
    // without ever yielding back to `select!`. Drain what is queued before reading `state`.
    drain(&mut rx, state, &stats);
    state.stage = Stage::Idle;
    state.elapsed_ms = started.elapsed().as_millis() as u64;
    state.flush();

    match outcome {
        Some(report) => {
            if let Some(err) = &report.error {
                state.entries.push(Entry::Error(err.clone()));
            }
            let final_text = report.final_text.trim();
            // Only when streaming produced nothing this turn — otherwise the answer is already
            // on screen and re-adding it would show the user the same text twice.
            if !final_text.is_empty() && !state.has_assistant_since(mark) {
                state.entries.push(Entry::Assistant(final_text.to_string()));
            }
            agent.push_history(task, final_text);
            state.entries.push(Entry::Notice(summary(&report)));
        }
        None => {
            // Nothing is recorded to history: the exchange has no assistant reply, and storing
            // an empty one would teach the model that silence is an acceptable answer.
            state.entries.push(Entry::Notice(
                "interrupted — nothing further was run".into(),
            ));
        }
    }
    Ok(())
}

/// Fold an event, then enrich a tool result with the honest stats the agent measured for it.
fn apply(state: &mut AppState, env: &EventEnvelope, stats: &ToolStats) {
    fold(state, env);
    if let KEvent::ToolResult { call_id, .. } = &env.kind {
        // Poison-proof: a panic elsewhere while this lock was held must not stop the display.
        let recorded = stats
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(call_id)
            .cloned();
        if let Some(s) = recorded {
            state.annotate_tool(*call_id, &s);
        }
    }
}

/// Fold everything already queued, without blocking.
fn drain(rx: &mut Receiver<EventEnvelope>, state: &mut AppState, stats: &ToolStats) {
    loop {
        match rx.try_recv() {
            Ok(env) => apply(state, &env, stats),
            Err(TryRecvError::Lagged(_)) => continue,
            Err(_) => break, // Empty or Closed
        }
    }
}

/// One-line turn receipt. Every number is measured, and `verified` reports the honest signal —
/// including when the harness could not confirm anything.
fn summary(report: &RunReport) -> String {
    let verified = match report.verified {
        Some(true) => "verified",
        Some(false) => "NOT verified",
        None => "no verify signal",
    };
    format!(
        "{:.1}s · {} rounds · {} tool calls · {} edits · {} tokens · {verified}",
        report.wall_ms as f64 / 1000.0,
        report.rounds,
        report.tool_calls,
        report.edits,
        report.total_tokens(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recall_walks_back_through_previous_prompts_and_returns_to_an_empty_draft() {
        let mut state = AppState::default();
        let submitted = vec!["first".to_string(), "second".to_string()];
        let mut recall = None;

        recall_prev(&mut state, &submitted, &mut recall);
        assert_eq!(state.composer, "second", "Up starts at the newest prompt");
        recall_prev(&mut state, &submitted, &mut recall);
        assert_eq!(state.composer, "first");
        recall_prev(&mut state, &submitted, &mut recall);
        assert_eq!(state.composer, "first", "held at the oldest, never wraps");

        recall_next(&mut state, &submitted, &mut recall);
        assert_eq!(state.composer, "second");
        recall_next(&mut state, &submitted, &mut recall);
        assert_eq!(
            state.composer, "",
            "stepping past the newest restores an empty draft"
        );
    }

    #[test]
    fn recall_on_an_empty_history_leaves_the_draft_alone() {
        let mut state = AppState::default();
        state.composer = "typing".into();
        let mut recall = None;
        recall_prev(&mut state, &[], &mut recall);
        assert_eq!(state.composer, "typing");
    }

    #[test]
    fn only_session_commands_are_claimed_locally_skills_fall_through() {
        for line in ["/quit", "/q", "/exit"] {
            assert_eq!(local_kind(line), Some(Local::Quit), "{line} quits");
        }
        for line in [
            "/clear",
            "/new",
            "/model",
            "/model gpt-x",
            "/models",
            "/agent explorer map the parser",
            "/agents",
            "/wake 5m check tests",
            "/loop 1h review CI",
            "/tasks",
            "/station",
            "/stations",
            "/send peer hello",
            "/inbox",
            "/computer requests",
        ] {
            assert_eq!(local_kind(line), Some(Local::Handled), "{line} is local");
        }
        // These must reach `slash::dispatch` so the TUI and the CLI resolve skills identically.
        assert_eq!(
            local_kind("/modelsfoo"),
            None,
            "prefix must not match /models"
        );
        assert_eq!(local_kind("/plan add a feature"), None);
        assert_eq!(local_kind("/help"), None);
        assert_eq!(local_kind("just a task"), None);
        assert_eq!(local_kind(""), None);
    }

    #[test]
    fn the_header_gateway_is_reduced_to_host_and_port() {
        assert_eq!(
            gateway_host("http://192.168.0.157:4000"),
            "192.168.0.157:4000"
        );
        assert_eq!(gateway_host("https://gw.example.com/v1/"), "gw.example.com");
        assert_eq!(gateway_host("http://localhost:4000"), "localhost:4000");
        // Not a URL at all — show it verbatim; a malformed base URL is exactly the misconfiguration
        // this header exists to expose, so it must not be silently blanked.
        assert_eq!(gateway_host("localhost:4000"), "localhost:4000");
        assert_eq!(gateway_host("nonsense"), "nonsense");
    }

    #[test]
    fn summary_reports_an_absent_verify_signal_honestly() {
        // `None` means the harness could not confirm anything. It must never read as success.
        let mut r = RunReport {
            wall_ms: 1500,
            rounds: 2,
            ..Default::default()
        };
        assert!(summary(&r).contains("no verify signal"), "{}", summary(&r));
        r.verified = Some(false);
        assert!(summary(&r).contains("NOT verified"));
        r.verified = Some(true);
        assert!(summary(&r).contains("verified"));
    }

    #[test]
    fn slash_palette_filters_builtins_and_skills_and_tab_has_a_value_to_insert() {
        let skills = crate::skills::builtin_skills();
        let matches = command_suggestions("/mo", &skills);
        assert_eq!(
            matches
                .iter()
                .map(|item| item.command.as_str())
                .collect::<Vec<_>>(),
            vec!["/model", "/models"]
        );
        let plan = command_suggestions("/pla", &skills);
        assert!(plan.iter().any(|item| item.command == "/plan"));
        assert!(command_suggestions("/model ", &skills).is_empty());
        assert!(command_suggestions("normal prompt", &skills).is_empty());
    }

    #[test]
    fn wake_duration_parser_is_explicit_and_bounded() {
        assert_eq!(parse_duration("10s"), Some(Duration::from_secs(10)));
        assert_eq!(parse_duration("5m"), Some(Duration::from_secs(300)));
        assert_eq!(parse_duration("2h"), Some(Duration::from_secs(7200)));
        assert_eq!(parse_duration("0s"), None);
        assert_eq!(parse_duration("soon"), None);
    }

    #[tokio::test]
    async fn subagent_registry_collects_a_result_exactly_once() {
        let mut tasks = SubagentTasks::default();
        let id = tasks.insert(
            crate::subagent::SubagentKind::Explorer,
            "map parser".into(),
            tokio::spawn(async {
                Ok(RunReport {
                    final_text: "found it".into(),
                    ..Default::default()
                })
            }),
        );
        tokio::task::yield_now().await;
        let outcomes = tasks.collect().await;
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].id, id);
        assert_eq!(outcomes[0].result.as_ref().unwrap().final_text, "found it");
        assert!(
            tasks.collect().await.is_empty(),
            "completion is delivered once"
        );
        assert!(tasks.listing().contains("completed"));
    }

    #[tokio::test]
    async fn subagent_registry_cancels_only_running_ids() {
        let mut tasks = SubagentTasks::default();
        let id = tasks.insert(
            crate::subagent::SubagentKind::Reviewer,
            "wait".into(),
            tokio::spawn(async {
                futures::future::pending::<()>().await;
                Ok(RunReport::default())
            }),
        );
        assert!(tasks.cancel(id));
        assert!(!tasks.cancel(id), "a cancelled task is not running");
        assert!(!tasks.cancel(id + 1), "unknown ids are left alone");
        assert!(tasks.listing().contains("cancelled"));
    }

    #[test]
    fn computer_approval_is_human_local_one_shot_and_stop_is_explicit() {
        let dir = tempfile::tempdir().unwrap();
        let id = "0123456789abcdef0123456789abcdef";
        let pending = dir.path().join(".auto/computer-use/pending");
        std::fs::create_dir_all(&pending).unwrap();
        std::fs::write(
            pending.join(format!("{id}.json")),
            format!(r#"{{"id":"{id}","app":"notepad","action":"invoke","selector":"Save","sensitive":true}}"#),
        )
        .unwrap();

        assert!(
            computer_control(dir.path(), &["requests"])
                .unwrap()
                .contains("SENSITIVE")
        );
        assert!(
            computer_control(dir.path(), &["approve", id])
                .unwrap()
                .contains("approved once")
        );
        assert!(pending.join(format!("{id}.approved")).is_file());
        assert!(
            computer_control(dir.path(), &["deny", id])
                .unwrap()
                .contains("denied")
        );
        assert!(!pending.join(format!("{id}.json")).exists());

        computer_control(dir.path(), &["stop"]).unwrap();
        assert!(dir.path().join(".auto/computer-use/STOP").is_file());
        computer_control(dir.path(), &["resume"]).unwrap();
        assert!(!dir.path().join(".auto/computer-use/STOP").exists());
    }
}
