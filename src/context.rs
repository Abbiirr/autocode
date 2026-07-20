//! Context management (feature group B): the deterministic repo map, AGENTS.md/CLAUDE.md
//! memory, and per-turn `ContextPlan` inspectability — all built on the kernel's fragment
//! graph + Assembler. This is the "0-token deterministic layer" that runs before any model
//! call: the model is handed structure it would otherwise have to spend tokens discovering.

use std::path::Path;

use auto_context::{Assembler, Fragment, FragmentGraph, FragmentSource};
use auto_events::EmitCtx;
use auto_events::event::{ContextPlan, Event, FragmentId};
use auto_session::Session;
use ulid::Ulid;

use crate::exec::walk_dir;

const CODE_EXTS: &[&str] = &[
    "py", "rs", "js", "ts", "tsx", "go", "java", "rb", "c", "h", "cpp", "sh",
];

fn is_code(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| CODE_EXTS.contains(&e))
        .unwrap_or(false)
}

fn is_def_line(t: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "def ",
        "class ",
        "fn ",
        "pub fn ",
        "pub async fn ",
        "async fn ",
        "function ",
        "export function ",
        "export const ",
        "impl ",
        "struct ",
        "enum ",
        "trait ",
        "type ",
        "func ",
    ];
    PREFIXES.iter().any(|p| t.starts_with(p))
}

/// A ranked structural map of the repo: files + their top-level symbols. Deterministic
/// (sorted) so identical repo state ⇒ identical map (the cache-key property, VC-AC-9).
pub fn repo_map(workspace: &Path, char_cap: usize) -> String {
    let files = walk_dir(workspace, workspace, 800);
    let mut out = String::from("# Repository map (deterministic, 0-token layer)\n");
    for f in &files {
        out.push_str(&format!("{f}\n"));
        if is_code(f) {
            if let Ok(content) = std::fs::read_to_string(workspace.join(f)) {
                for line in content.lines() {
                    let t = line.trim_start();
                    if is_def_line(t) {
                        let sym = t.trim_end().trim_end_matches('{').trim_end();
                        out.push_str(&format!("    {sym}\n"));
                    }
                }
            }
        }
        if out.len() > char_cap {
            out.push_str("... (truncated)\n");
            break;
        }
    }
    out
}

/// Load standing project memory (AGENTS.md / CLAUDE.md), which is pinned and survives
/// compaction by contract (VC-AC-10). First match wins.
pub fn load_memory(workspace: &Path) -> Option<String> {
    for name in ["AGENTS.md", "CLAUDE.md", ".autocode/AGENTS.md"] {
        let p = workspace.join(name);
        if let Ok(s) = std::fs::read_to_string(&p) {
            if !s.trim().is_empty() {
                return Some(s);
            }
        }
    }
    None
}

/// Build the turn's context fragment graph and emit the `ContextPlan` event — autocode's
/// flagship inspectability feature, free from the kernel. Returns the plan for `/context`.
pub fn plan_and_emit(
    session: &Session,
    assembler: &mut Assembler,
    turn_id: Ulid,
    system_prompt: &str,
    memory: Option<&str>,
    repo_map: &str,
    task: &str,
    observations: &[String],
) -> ContextPlan {
    let mut g = FragmentGraph::new();
    g.add(Fragment::pinned("system", system_prompt));
    if let Some(m) = memory {
        let mut f = Fragment::pinned("memory:AGENTS.md", m);
        f.source = FragmentSource::Memory;
        g.add(f);
    }
    // Repo map: SemiStable, elastic — high value, evictable under extreme pressure but not pinned.
    let mut rm = Fragment::volatile("repo_map", repo_map, None);
    rm.cache_stability = auto_context::CacheStability::SemiStable;
    rm.priority = auto_context::Priority::High;
    g.add(rm);
    g.add(Fragment::volatile("task", task, None));
    for (i, obs) in observations.iter().enumerate() {
        g.add(Fragment::volatile(&format!("obs{i}"), obs, None));
    }
    let (_prompt, plan) = assembler.assemble(&g);
    let _ = session.append(Event::ContextPlan(plan.clone()), &EmitCtx::turn(turn_id));
    plan
}

/// A short human-readable summary of a ContextPlan (the `/context` view, C5).
pub fn render_plan(plan: &ContextPlan) -> String {
    let loaded: Vec<String> = plan.loaded.iter().map(|FragmentId(s)| s.clone()).collect();
    let evicted: Vec<String> = plan
        .evicted
        .iter()
        .map(|(FragmentId(s), _)| s.clone())
        .collect();
    let total: u32 = plan.tokens_by_class.values().sum();
    format!(
        "context: loaded [{}] · pinned {} · evicted [{}] · ~{} tok · headroom {} · cache-hit est {:.0}%",
        loaded.join(", "),
        plan.pinned.len(),
        evicted.join(", "),
        total,
        plan.headroom,
        plan.cache_hit_estimate * 100.0
    )
}
