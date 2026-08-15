//! Model routing (feature group H, R2/R3): the architect/editor split. A reasoning model
//! (`planner`) reads the code read-only and produces a plan; a cheaper model (`editor`)
//! executes it under the edit compiler + PEV loop. This is pure Router/config policy — no new
//! agent machinery — and it measurably cuts cost when planning tokens are dear and edit tokens
//! cheap. Aliases (`coding`/`fast`/`thinking`/`local`) resolve to concrete models via config.

use std::path::Path;

use auto_policy::SandboxMode;

use crate::agent::{Agent, Profile, RunReport};
use crate::config::Config;
use crate::gateway::Gateway;
use crate::skills;

/// Run the architect→editor split. Returns (plan_text, combined_report). The architect is
/// pinned read-only so the planning phase cannot mutate the workspace.
pub async fn architect_editor(
    cfg: &Config,
    workspace: &Path,
    task: &str,
    rounds: u32,
) -> anyhow::Result<(String, RunReport)> {
    let store = crate::open_store(workspace)?;
    let plan_skill = skills::builtin_skills()
        .into_iter()
        .find(|s| s.name == "plan")
        .map(|s| s.body)
        .unwrap_or_default();

    // Phase 1 — architect (reasoning model, read-only).
    let planner_model = cfg.resolve(&cfg.planner);
    let mut architect = Agent::build(
        Profile::Autocode,
        planner_model.clone(),
        workspace,
        Gateway::from_env()?.with_endpoints(cfg),
        crate::new_session_cfg(&store, cfg)?,
        {
            let mut p = cfg.policy(workspace);
            p.sandbox = SandboxMode::ReadOnly;
            p
        },
        crate::sandbox(),
        rounds.min(8),
    );
    architect.augment_system(&plan_skill);
    let plan_report = architect.run(task).await;
    let plan = plan_report.final_text.clone();

    // Phase 2 — editor (cheaper model) executes under the plan + PEV discipline.
    let editor_model = cfg.resolve(&cfg.editor);
    let mut editor = Agent::build(
        Profile::Autocode,
        editor_model.clone(),
        workspace,
        Gateway::from_env()?.with_endpoints(cfg),
        crate::new_session_cfg(&store, cfg)?,
        cfg.policy(workspace),
        crate::sandbox(),
        rounds,
    );
    editor.set_verify_commands(cfg.verify.clone());
    editor.augment_system(&format!(
        "A senior engineer produced this implementation plan. Follow it; deviate only if a step \
         is wrong, and say why.\n\n=== PLAN (by {planner_model}) ===\n{plan}\n=== END PLAN ==="
    ));
    let mut report = editor.run(task).await;

    // Combine accounting so /cost reflects both phases.
    report.input_tokens += plan_report.input_tokens;
    report.output_tokens += plan_report.output_tokens;
    report.rounds += plan_report.rounds;
    report.tool_calls += plan_report.tool_calls;
    report.model = format!("{planner_model}→{editor_model}");
    report.profile = "autocode-architect".into();

    Ok((plan, report))
}
