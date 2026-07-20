//! Configuration (feature group I) with precedence env > project > global > defaults, model
//! aliases, and the content-hashed `config_version` (CF2 / VC-AC-13): any change to a prompt,
//! tool descriptor, or behaviour-affecting config changes the session's config identity, which
//! is what makes regression bisection and future auto-evolve possible.
//!
//! ponytail: the project file is `.autocode.toml` (TOML is already a workspace dep); the docs
//! say `.autocode.yaml`, but adding an unmaintained YAML crate for a config file TOML handles
//! is exactly the dependency bloat ponytail exists to refuse.

use std::collections::BTreeMap;
use std::path::Path;

use auto_events::event::ConfigVersionId;
use auto_policy::{ApprovalPolicy, ResolvedPolicy, SandboxMode};
use serde::Deserialize;

#[derive(Debug, Clone)]
pub struct Config {
    pub model: String,
    pub planner: String,
    pub editor: String,
    pub rounds: u32,
    /// The project's real verify/test commands, e.g. `["cargo test"]`. When non-empty, wired
    /// into the agent via `Agent::set_verify_commands` — `RunReport.verified`/the verify-gate
    /// then require one of THESE commands specifically to have run and succeeded, not merely any
    /// successful command. Empty (the default) keeps the old, permissive behavior.
    pub verify: Vec<String>,
    pub sandbox: String,
    pub approval: String,
    pub aliases: BTreeMap<String, String>,
}

impl Default for Config {
    fn default() -> Self {
        let aliases = [
            ("coding", "coding"),
            ("fast", "fast"),
            ("thinking", "thinking"),
            ("local", "qwen3.6-local"),
            ("big", "big"),
            ("tools", "tools"),
            ("swebench", "swebench"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        Self {
            model: "coding".into(),
            planner: "thinking".into(),
            editor: "coding".into(),
            rounds: 20,
            verify: vec![],
            sandbox: "workspace-write".into(),
            approval: "on-request".into(),
            aliases,
        }
    }
}

#[derive(Deserialize, Default)]
struct FileConfig {
    model: Option<String>,
    planner: Option<String>,
    editor: Option<String>,
    rounds: Option<u32>,
    verify: Option<Vec<String>>,
    sandbox: Option<String>,
    approval: Option<String>,
    #[serde(default)]
    aliases: BTreeMap<String, String>,
}

impl Config {
    fn apply(&mut self, f: FileConfig) {
        if let Some(m) = f.model {
            self.model = m;
        }
        if let Some(m) = f.planner {
            self.planner = m;
        }
        if let Some(m) = f.editor {
            self.editor = m;
        }
        if let Some(r) = f.rounds {
            self.rounds = r;
        }
        if let Some(v) = f.verify {
            self.verify = v;
        }
        if let Some(s) = f.sandbox {
            self.sandbox = s;
        }
        if let Some(a) = f.approval {
            self.approval = a;
        }
        self.aliases.extend(f.aliases);
    }

    /// Load with precedence: defaults ← global (~/.autocode/config.toml) ← project
    /// (.autocode.toml) ← env (AUTOCODE_*/AUTO_MODEL).
    pub fn load(workspace: &Path) -> Config {
        let mut c = Config::default();
        if let Ok(home) = std::env::var("HOME") {
            read_apply(&mut c, Path::new(&home).join(".autocode/config.toml"));
        }
        read_apply(&mut c, workspace.join(".autocode.toml"));
        // env overrides (highest precedence).
        if let Ok(m) = std::env::var("AUTOCODE_MODEL").or_else(|_| std::env::var("AUTO_MODEL")) {
            c.model = m;
        }
        if let Ok(s) = std::env::var("AUTOCODE_SANDBOX") {
            c.sandbox = s;
        }
        if let Ok(a) = std::env::var("AUTOCODE_APPROVAL") {
            c.approval = a;
        }
        c
    }

    /// Resolve an alias (coding/fast/thinking/local/…) to a concrete gateway model, or pass
    /// through an unknown name unchanged.
    pub fn resolve(&self, alias_or_model: &str) -> String {
        self.aliases
            .get(alias_or_model)
            .cloned()
            .unwrap_or_else(|| alias_or_model.to_string())
    }

    /// The resolved policy for this config (sandbox mode + approval axis, two axes never
    /// conflated — SPEC-03).
    pub fn policy(&self, workspace: &Path) -> ResolvedPolicy {
        let mut p = ResolvedPolicy::workspace_write(workspace);
        p.sandbox = match self.sandbox.as_str() {
            "read-only" => SandboxMode::ReadOnly,
            "danger-full-access" => SandboxMode::DangerFullAccess,
            _ => SandboxMode::WorkspaceWrite,
        };
        p.approval = match self.approval.as_str() {
            "never" => ApprovalPolicy::Never,
            "untrusted" => ApprovalPolicy::Untrusted,
            _ => ApprovalPolicy::OnRequest,
        };
        p
    }

    /// The content-hashed config identity (CF2 / VC-AC-13). Folds prompts + every tool
    /// descriptor hash + the manifest + behaviour-affecting config into one hash.
    pub fn version(&self) -> ConfigVersionId {
        let mut parts = vec![
            crate::manifest::MANIFEST_TOML.to_string(),
            crate::prompts::AUTOCODE_SYSTEM.to_string(),
            crate::prompts::BASELINE_SYSTEM.to_string(),
            crate::prompts::UNDISCIPLINED_SYSTEM.to_string(),
            format!(
                "model={} planner={} editor={} sandbox={} approval={} rounds={}",
                self.model, self.planner, self.editor, self.sandbox, self.approval, self.rounds
            ),
        ];
        let work = crate::tools::new_work();
        for t in crate::tools::coding_tools(work) {
            parts.push(format!("{}:{}", t.id().0, t.descriptor().descriptor_hash));
        }
        ConfigVersionId(auto_events::digest(parts.join("\n").as_bytes()))
    }

    pub fn summary(&self) -> String {
        format!(
            "model={}\nplanner={}\neditor={}\nrounds={}\nsandbox={}\napproval={}\nverify={:?}\naliases={:?}\nconfig_version={}",
            self.model,
            self.planner,
            self.editor,
            self.rounds,
            self.sandbox,
            self.approval,
            self.verify,
            self.aliases,
            self.version().0,
        )
    }
}

fn read_apply(c: &mut Config, path: std::path::PathBuf) {
    if let Ok(s) = std::fs::read_to_string(&path) {
        if let Ok(f) = toml::from_str::<FileConfig>(&s) {
            c.apply(f);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_resolve_aliases() {
        let c = Config::default();
        assert_eq!(c.resolve("local"), "qwen3.6-local");
        assert_eq!(c.resolve("coding"), "coding");
        assert_eq!(c.resolve("gpt-4o-mini"), "gpt-4o-mini"); // pass-through
    }

    #[test]
    fn project_overrides_and_version_is_sensitive() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".autocode.toml"),
            "model = \"fast\"\nrounds = 7\n[aliases]\nzip = \"thinking\"\n",
        )
        .unwrap();
        let c = Config::load(dir.path());
        assert_eq!(c.model, "fast");
        assert_eq!(c.rounds, 7);
        assert_eq!(c.resolve("zip"), "thinking");

        // config_version changes when a behaviour-affecting field changes (VC-AC-13).
        let mut c2 = c.clone();
        c2.model = "coding".into();
        assert_ne!(c.version().0, c2.version().0);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn policy_maps_axes_independently() {
        let mut c = Config::default();
        c.sandbox = "read-only".into();
        c.approval = "never".into();
        let p = c.policy(Path::new("/ws"));
        assert_eq!(p.sandbox, SandboxMode::ReadOnly);
        assert_eq!(p.approval, ApprovalPolicy::Never);
    }
}
