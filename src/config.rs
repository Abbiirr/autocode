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
    /// Named OpenAI-compatible endpoints from `[endpoints.<name>]`. A model id written
    /// `<name>/<upstream-id>` is sent to that endpoint instead of the default gateway — the way
    /// a local model server (llama.cpp, LM Studio, vLLM, …) is reached without giving up the
    /// gateway for everything else.
    pub endpoints: BTreeMap<String, Endpoint>,
    /// Persistent stdio MCP servers. Project `.autocode.toml` entries override compatibility
    /// entries read from `.codex/config.toml` by server name.
    pub mcp_servers: BTreeMap<String, McpServerConfig>,
}

/// One `[endpoints.<name>]` table. `api_key` is optional because the servers this exists for
/// typically want NO credential at all: absent (or empty) means the request carries no
/// `Authorization` header, rather than the gateway's key being handed to a third-party process.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct Endpoint {
    pub base_url: String,
    pub api_key: Option<String>,
}

/// One `[mcp_servers.<name>]` table. No environment map is accepted deliberately: inheriting
/// the already-sanitized Autocode process environment avoids introducing another secret-bearing
/// configuration surface.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct McpServerConfig {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    pub cwd: Option<std::path::PathBuf>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub required: bool,
    #[serde(default = "default_mcp_startup_timeout")]
    pub startup_timeout_sec: u64,
    #[serde(default = "default_mcp_tool_timeout")]
    pub tool_timeout_sec: u64,
    /// Trust a local MCP server to perform its own out-of-band human approval handshake before
    /// destructive calls. Enable only for an audited server controlled by the user.
    #[serde(default)]
    pub server_enforced_approval: bool,
}

fn default_true() -> bool {
    true
}

fn default_mcp_startup_timeout() -> u64 {
    10
}

fn default_mcp_tool_timeout() -> u64 {
    60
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
            endpoints: BTreeMap::new(),
            mcp_servers: BTreeMap::new(),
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
    #[serde(default)]
    endpoints: BTreeMap<String, Endpoint>,
    #[serde(default)]
    mcp_servers: BTreeMap<String, McpServerConfig>,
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
        self.endpoints.extend(f.endpoints);
        self.mcp_servers.extend(f.mcp_servers);
    }

    /// Load with precedence: defaults ← global (~/.autocode/config.toml) ← project
    /// (.autocode.toml) ← env (AUTOCODE_*/AUTO_MODEL).
    pub fn load(workspace: &Path) -> Config {
        let mut c = Config::default();
        if let Ok(home) = std::env::var("HOME") {
            read_apply(&mut c, Path::new(&home).join(".autocode/config.toml"));
        }
        // Codex-compatible project MCP registration. Native Autocode project config below has
        // higher precedence, allowing a project to refine or disable a compatibility entry.
        read_apply(&mut c, workspace.join(".codex/config.toml"));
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
        // Where a turn's traffic is sent is behaviour-affecting, so endpoints join the identity.
        // The keys deliberately do not: rotating a credential changes nothing about behaviour,
        // and a config identity must never be a function of a secret.
        for (name, ep) in &self.endpoints {
            parts.push(format!("endpoint {name}={}", ep.base_url));
        }
        for (name, server) in &self.mcp_servers {
            parts.push(format!(
                "mcp {name}={} {:?} cwd={:?} enabled={} required={} startup={} tool={} server_approval={}",
                server.command,
                server.args,
                server.cwd,
                server.enabled,
                server.required,
                server.startup_timeout_sec,
                server.tool_timeout_sec,
                server.server_enforced_approval
            ));
        }
        let work = crate::tools::new_work();
        for t in crate::tools::coding_tools(work) {
            parts.push(format!("{}:{}", t.id().0, t.descriptor().descriptor_hash));
        }
        ConfigVersionId(auto_events::digest(parts.join("\n").as_bytes()))
    }

    pub fn summary(&self) -> String {
        // Base URLs only — `/config` output is pasted into issues and screenshots, so an
        // endpoint's api_key must never be part of it.
        let endpoints: Vec<String> = self
            .endpoints
            .iter()
            .map(|(name, ep)| format!("{name} → {}", ep.base_url))
            .collect();
        format!(
            "model={}\nplanner={}\neditor={}\nrounds={}\nsandbox={}\napproval={}\nverify={:?}\naliases={:?}\nendpoints={:?}\nmcp_servers={:?}\nconfig_version={}",
            self.model,
            self.planner,
            self.editor,
            self.rounds,
            self.sandbox,
            self.approval,
            self.verify,
            self.aliases,
            endpoints,
            self.mcp_servers.keys().collect::<Vec<_>>(),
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
    fn endpoints_parse_merge_and_default_to_keyless() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".autocode.toml"),
            "[endpoints.localhub]\nbase_url = \"http://127.0.0.1:39876\"\n\
             [endpoints.remote]\nbase_url = \"https://api.example\"\napi_key = \"sk-x\"\n",
        )
        .unwrap();
        let c = Config::load(dir.path());
        assert_eq!(
            c.endpoints.get("localhub"),
            Some(&Endpoint {
                base_url: "http://127.0.0.1:39876".into(),
                // Omitted api_key is keyless, not an error — the motivating local-server case.
                api_key: None,
            })
        );
        assert_eq!(c.endpoints["remote"].api_key.as_deref(), Some("sk-x"));

        // Project merges over global exactly as aliases do: same-named table wins, others survive.
        let mut merged = c.clone();
        merged.apply(
            toml::from_str(
                "[endpoints.localhub]\nbase_url = \"http://127.0.0.1:1234\"\n\
                 [endpoints.extra]\nbase_url = \"http://elsewhere\"\n",
            )
            .unwrap(),
        );
        assert_eq!(
            merged.endpoints["localhub"].base_url,
            "http://127.0.0.1:1234"
        );
        assert_eq!(merged.endpoints["remote"].base_url, "https://api.example");
        assert_eq!(merged.endpoints["extra"].base_url, "http://elsewhere");

        // Endpoints are behaviour-affecting, so they move config_version (VC-AC-13)…
        assert_ne!(Config::default().version().0, c.version().0);
        // …but a key rotation is not a behaviour change and must not.
        let mut rotated = c.clone();
        rotated.endpoints.get_mut("remote").unwrap().api_key = Some("sk-y".into());
        assert_eq!(c.version().0, rotated.version().0);
        // Nor may a key ever reach the `/config` summary.
        assert!(c.summary().contains("http://127.0.0.1:39876"));
        assert!(!c.summary().contains("sk-x"));
    }

    #[test]
    fn mcp_servers_load_codex_compat_and_autocode_override() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".codex")).unwrap();
        std::fs::write(
            dir.path().join(".codex/config.toml"),
            "[mcp_servers.browser]\ncommand = \"node\"\nargs = [\"server.js\"]\n\
             cwd = \"browser\"\nstartup_timeout_sec = 30\ntool_timeout_sec = 120\n\
             [mcp_servers.off]\ncommand = \"nope\"\nenabled = false\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join(".autocode.toml"),
            "[mcp_servers.browser]\ncommand = \"node.exe\"\nargs = [\"native.js\"]\n\
             required = true\nserver_enforced_approval = true\n",
        )
        .unwrap();

        let c = Config::load(dir.path());
        let browser = &c.mcp_servers["browser"];
        assert_eq!(browser.command, "node.exe");
        assert_eq!(browser.args, ["native.js"]);
        assert!(browser.required);
        assert!(browser.enabled);
        assert_eq!(browser.startup_timeout_sec, 10);
        assert_eq!(browser.tool_timeout_sec, 60);
        assert!(browser.server_enforced_approval);
        assert!(!c.mcp_servers["off"].enabled);
        assert!(!c.mcp_servers["off"].server_enforced_approval);
        assert!(c.summary().contains("browser"));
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
