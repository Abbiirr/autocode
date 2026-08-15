//! `autocode` — the coding-harness CLI.

use std::io::IsTerminal;
use std::path::PathBuf;

use anyhow::{Result, bail};
use autocode::agent::{Agent, Profile};
use autocode::gateway::Gateway;
use clap_lite::Args;

mod clap_lite;

#[tokio::main(flavor = "multi_thread")]
async fn main() -> Result<()> {
    let args = Args::parse(std::env::args().skip(1).collect());
    match args.cmd.as_deref() {
        Some("run") => run(args).await,
        Some("models") => models().await,
        Some("doctor") => doctor(),
        Some("config") => config_cmd(args),
        Some("skills") => skills_cmd(args),
        Some("sessions") => sessions_cmd(args),
        Some("session") => session_cmd(args),
        Some("mcp-serve") | Some("mcp") => mcp_serve(args).await,
        Some("serve") => serve(args).await,
        Some("app") => app(args).await,
        Some("bench") => bench(args).await,
        Some("help") | Some("--help") | Some("-h") => {
            println!("{USAGE}");
            Ok(())
        }
        // Bare `autocode` (and `autocode --model X`) opens an interactive session, the way
        // `claude` and `codex` do. Piped or redirected I/O has no terminal to drive, so that
        // case keeps printing usage instead of failing inside terminal setup.
        None => {
            if std::io::stdout().is_terminal() && std::io::stdin().is_terminal() {
                tui(args).await
            } else {
                println!("{USAGE}");
                Ok(())
            }
        }
        Some(unknown) => {
            eprintln!("autocode: unknown command `{unknown}`\n\n{USAGE}");
            std::process::exit(2);
        }
    }
}

const USAGE: &str = "autocode — a coding harness on the auto kernel\n\
     usage:\n  \
     autocode                                  interactive session (the default)\n  \
     autocode run --workspace DIR [--model M] [--profile autocode|bash|files] \"task\"\n  \
     autocode serve --workspace DIR [--port N] [--ide DIR] [--agentd-url WS] [--agentd-token-file PATH]\n  \
     autocode app --workspace DIR [--port N]   (native desktop window)\n  \
     autocode mcp-serve [--workspace DIR]      (stdio MCP server; workspace defaults to cwd)\n  \
     autocode models\n  \
     autocode doctor";

/// `--workspace`, validated. An explicitly-passed path that is not an existing directory is fatal
/// (exit 2, the code the CLI already uses for a bad invocation) instead of the silent fallback to
/// the current directory it used to be — the workspace is the run's blast radius, and the old
/// behavior pointed a write-enabled run at whatever directory the user happened to be in
/// (`HARNESS_BEHAVIOR.md` F5). Omitting the flag still defaults to the cwd.
fn workspace(args: &Args) -> PathBuf {
    match args.workspace() {
        Ok(p) => p,
        Err(msg) => {
            eprintln!("autocode: {msg}");
            std::process::exit(2);
        }
    }
}

/// Bare `autocode` — the interactive terminal session.
async fn tui(args: Args) -> Result<()> {
    let workspace = workspace(&args);
    let profile = Profile::parse(&args.get("profile").unwrap_or_else(|| "autocode".into()))
        .ok_or_else(|| anyhow::anyhow!("unknown profile"))?;
    autocode::tui::run(autocode::tui::Options {
        workspace,
        model: args.get("model"),
        profile,
        rounds: args.get("rounds").and_then(|s| s.parse().ok()),
    })
    .await
}

async fn run(args: Args) -> Result<()> {
    let workspace = workspace(&args);
    let cfg = autocode::config::Config::load(&workspace);
    // --model may be an alias (coding/fast/thinking/local) or a concrete gateway model.
    let model = cfg.resolve(&args.get("model").unwrap_or_else(|| cfg.model.clone()));
    let profile = Profile::parse(&args.get("profile").unwrap_or_else(|| "autocode".into()))
        .ok_or_else(|| anyhow::anyhow!("unknown profile"))?;
    let raw_task = args
        .positional
        .first()
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("no task given"))?;
    let max_rounds: u32 = args
        .get("rounds")
        .and_then(|s| s.parse().ok())
        .unwrap_or(cfg.rounds);

    // Slash-command / skill preprocessing.
    let skills = autocode::skills::load_skills(&workspace);
    let raw_task = demangle_task(raw_task, &skills);
    let (system_add, task, read_only) =
        match autocode::slash::dispatch(&raw_task, &skills, &cfg.summary()) {
            autocode::slash::Slash::Print(s) => {
                println!("{s}");
                return Ok(());
            }
            autocode::slash::Slash::Run {
                system_add,
                task,
                read_only,
            } => (system_add, task, read_only),
        };

    // Architect/editor split: a reasoning model plans, a cheaper model executes (R2).
    if args.get("mode").as_deref() == Some("architect") {
        let (plan, report) =
            autocode::roles::architect_editor(&cfg, &workspace, &task, max_rounds).await?;
        println!("\n=== plan ===\n{}", plan.trim());
        print_report(&report);
        return finish(&report);
    }

    let gateway = Gateway::from_env()?.with_endpoints(&cfg);
    let store = autocode::open_store(&workspace)?;
    let session = autocode::new_session_cfg(&store, &cfg)?;
    let mut policy = cfg.policy(&workspace);
    if read_only {
        policy.sandbox = auto_policy::SandboxMode::ReadOnly;
    }
    let sandbox = autocode::sandbox();

    let mut agent = Agent::build(
        profile, model, &workspace, gateway, session, policy, sandbox, max_rounds,
    );
    agent.set_verify_commands(cfg.verify.clone());
    if let Some(s) = system_add {
        agent.augment_system(&s);
    }
    let report = agent.run(&task).await;
    print_report(&report);
    finish(&report)
}

/// The slash commands `slash::dispatch` handles itself. Skill names are added at call time.
const SLASH_COMMANDS: [&str; 3] = ["help", "skills", "config"];

/// Repair a task argument that Git Bash (MSYS2) path-converted on the way in.
///
/// `autocode run "/plan …"` reaches the process as `C:/Program Files/Git/plan …`, which matches no
/// skill — so the read-only command the user typed runs write-enabled, silently
/// (`HARNESS_BEHAVIOR.md` C2/C3/C5). The rewrite itself is conservative and lives in
/// [`clap_lite::demangle_msys_slash`]; this only supplies the known names and says what it did,
/// because a task the harness *changed* must never be a silent change.
fn demangle_task(raw_task: String, skills: &[autocode::skills::Skill]) -> String {
    let known: Vec<String> = SLASH_COMMANDS
        .iter()
        .map(|s| (*s).to_string())
        .chain(skills.iter().map(|s| s.name.clone()))
        .collect();
    match clap_lite::demangle_msys_slash(&raw_task, &known, |p| p.exists()) {
        Some(fixed) => {
            let name = fixed.split_whitespace().next().unwrap_or("").to_string();
            eprintln!(
                "autocode: the shell path-converted `{name}` into an absolute path; reading it as \
                 `{name}` (set MSYS_NO_PATHCONV=1 in Git Bash to stop the rewrite)"
            );
            fixed
        }
        None => raw_task,
    }
}

/// Exit status for a completed run: non-zero when the run carried a hard error, so scripts and CI
/// can tell a failed run from a successful one. It used to print the error and exit 0
/// (`HARNESS_BEHAVIOR.md` F2/F9). `process::exit` rather than `Err` — the error text is already on
/// stdout from [`print_report`], and returning it would print it a second time.
fn finish(report: &autocode::agent::RunReport) -> Result<()> {
    if report.error.is_some() {
        std::process::exit(1);
    }
    Ok(())
}

/// The end-of-run receipt.
///
/// `verified` and `finished` are printed because they are the harness's own honesty signals and
/// were previously computed but never shown (`HARNESS_BEHAVIOR.md` B3/B6): `verified=yes` means an
/// edit was applied AND a real verification command succeeded, `no` means edits happened with no
/// passing verification, `n/a` means the run made no edits so there was nothing to verify.
///
/// The two counters are named `*_attempted` because that is what they count — they increment when a
/// call is dispatched, not when it succeeds, so a run whose every command was denied still shows a
/// non-zero count (`HARNESS_BEHAVIOR.md` B4). Nothing machine-parses this text (`bench` emits its
/// own JSON; the harbor adapter reads only the `tokens=…(in …, out …)` group, which is unchanged).
fn print_report(report: &autocode::agent::RunReport) {
    println!("\n=== {} @ {} ===", report.profile, report.model);
    if let Some(e) = &report.error {
        println!("error: {e}");
    }
    println!("final: {}", report.final_text.trim());
    println!(
        "rounds={} tool_calls={} edits_attempted={} commands_attempted={} tokens={}(in {}, out {}) wall={}ms events={} chain={} verified={} finished={}",
        report.rounds,
        report.tool_calls,
        report.edits,
        report.commands,
        report.total_tokens(),
        report.input_tokens,
        report.output_tokens,
        report.wall_ms,
        report.events,
        if report.chain_ok { "ok" } else { "BROKEN" },
        match report.verified {
            Some(true) => "yes",
            Some(false) => "no",
            None => "n/a",
        },
        report.finished,
    );
}

async fn bench(args: Args) -> Result<()> {
    if let Some(dir) = args.get("materialize") {
        let n = autocode::bench::materialize(std::path::Path::new(&dir))?;
        println!("materialized {n} tasks under {dir}");
        return Ok(());
    }
    let models: Vec<String> = args
        .get("models")
        .unwrap_or_else(|| "coding".into())
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let profiles = autocode::bench::parse_profiles(
        &args
            .get("profiles")
            .unwrap_or_else(|| "autocode,bash".into()),
    );
    if profiles.is_empty() {
        bail!("no valid profiles (use autocode,bash,files)");
    }
    let rounds: u32 = args
        .get("rounds")
        .and_then(|s| s.parse().ok())
        .unwrap_or(18);
    let concurrency: usize = args
        .get("concurrency")
        .and_then(|s| s.parse().ok())
        .unwrap_or(6);
    let root = args
        .get("root")
        .map(PathBuf::from)
        .unwrap_or_else(autocode::bench::default_root);

    let limit = args.get("limit").and_then(|s| s.parse().ok());
    let rows =
        autocode::bench::run_matrix(&models, &profiles, rounds, concurrency, &root, limit).await;

    if let Some(out) = args.get("out") {
        let json = autocode::bench::to_json(&rows);
        std::fs::write(&out, serde_json::to_string_pretty(&json)?)?;
        println!("wrote {out}");
    }
    Ok(())
}

fn config_cmd(args: Args) -> Result<()> {
    let workspace = workspace(&args);
    let cfg = autocode::config::Config::load(&workspace);
    match args.positional.first().map(String::as_str) {
        Some("path") => {
            println!("global : $HOME/.autocode/config.toml");
            println!("project: {}/.autocode.toml", workspace.display());
        }
        Some("check") => {
            println!("config OK (config_version {})", cfg.version().0);
        }
        _ => println!("{}", cfg.summary()),
    }
    Ok(())
}

fn skills_cmd(args: Args) -> Result<()> {
    let workspace = workspace(&args);
    if args.positional.first().map(String::as_str) == Some("init") {
        let n = autocode::skills::init_skills(&workspace)?;
        println!(
            "wrote {n} skill(s) to {}/.autocode/skills",
            workspace.display()
        );
        return Ok(());
    }
    for s in autocode::skills::load_skills(&workspace) {
        println!(
            "{:<14} [{}] {}",
            s.name,
            if s.read_only { "read-only" } else { "write" },
            s.description
        );
    }
    Ok(())
}

fn store_root(workspace: &std::path::Path) -> PathBuf {
    std::env::var("AUTO_STATE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| workspace.join(".auto").join("sessions"))
}

fn sessions_cmd(args: Args) -> Result<()> {
    let workspace = workspace(&args);
    let root = store_root(&workspace);
    let sessions = autocode::sessions::list(&root)?;
    if sessions.is_empty() {
        println!("(no sessions under {})", root.display());
    }
    for s in sessions {
        println!(
            "{}  events={:<4} chain={:<6} {}{}",
            s.id,
            s.events,
            if s.chain_ok { "ok" } else { "BROKEN" },
            s.label.clone().unwrap_or_default(),
            s.parent
                .map(|p| format!(" (branch of {p})"))
                .unwrap_or_default(),
        );
    }
    Ok(())
}

fn session_cmd(args: Args) -> Result<()> {
    match args.positional.first().map(String::as_str) {
        Some("verify") => {
            let dir = args
                .positional
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("usage: autocode session verify <dir>"))?;
            match auto_session::verify_session(std::path::Path::new(dir)) {
                Ok(r) => {
                    println!(
                        "OK — {} events across {} segments; head {}",
                        r.events, r.segments, r.head
                    );
                    Ok(())
                }
                Err(e) => bail!("verification FAILED: {e}"),
            }
        }
        _ => bail!("usage: autocode session verify <dir>"),
    }
}

async fn mcp_serve(args: Args) -> Result<()> {
    let workspace = workspace(&args);
    let serve = autocode::mcp::build(&workspace)?;
    eprintln!(
        "autocode MCP server on stdio — exposing the coding tool surface with kernel banding + trace"
    );
    serve.serve_stdio().await
}

async fn serve(args: Args) -> Result<()> {
    let workspace = workspace(&args);
    let port: u16 = args
        .get("port")
        .and_then(|s| s.parse().ok())
        .unwrap_or(8930);
    // The IDE bundle ships next to the autocode checkout; --ide overrides for dev.
    let ide = ide_dist(&args);
    autocode::server::serve(workspace, port, ide, agentd_config(&args)).await
}

/// agentd bridge config for `serve`/`app`: `--agentd-url` / `--agentd-token-file` flags, falling
/// back to `AGENTD_URL` / `AGENTD_TOKEN_FILE`. Unset ⇒ `agent.*` methods return `-32094`.
fn agentd_config(args: &Args) -> autocode::agentd::AgentConfig {
    autocode::agentd::AgentConfig {
        url: args
            .get("agentd-url")
            .or_else(|| std::env::var("AGENTD_URL").ok()),
        token_file: args
            .get("agentd-token-file")
            .or_else(|| std::env::var("AGENTD_TOKEN_FILE").ok())
            .map(PathBuf::from),
    }
}

/// `autocode app` — launch the IDE as a native-feeling desktop window.
///
/// ponytail: no embedded webview / Tauri. We reuse the local `serve` bridge and open it in the OS
/// browser's app-mode (chromeless window, own taskbar icon, no tabs/URL bar). Cross-platform
/// (Ubuntu + Windows) with zero extra deps. Upgrade path if a self-contained installer that doesn't
/// rely on the user's browser is ever needed: swap this for a wry/Tauri shell — Linux then needs
/// `libwebkit2gtk-4.1-dev` at build time; Windows uses the bundled WebView2 runtime.
async fn app(args: Args) -> Result<()> {
    let workspace = workspace(&args);
    let port: u16 = args
        .get("port")
        .and_then(|s| s.parse().ok())
        .unwrap_or(8930);
    let ide = ide_dist(&args);

    // The bridge runs in the background; the browser window is the foreground process we wait on.
    let server = tokio::spawn(autocode::server::serve(
        workspace,
        port,
        ide,
        agentd_config(&args),
    ));

    // Wait for the bridge to accept connections — or surface why the server task died (e.g. port in use).
    let url = format!("http://127.0.0.1:{port}/");
    let mut ready = false;
    for _ in 0..100 {
        if server.is_finished() {
            return server.await?;
        }
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            ready = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    if !ready {
        server.abort();
        bail!("IDE bridge did not come up on port {port} within 5s");
    }

    let browser = find_browser().ok_or_else(|| {
        anyhow::anyhow!(
            "no Chrome/Edge/Chromium found — install one, or run `autocode serve` and open {url} in any browser"
        )
    })?;
    // A dedicated profile dir makes this its own window (own icon, not a tab handed off to a
    // running browser) and keeps it isolated from the user's normal profile.
    let profile = std::env::temp_dir().join("autocode-ide-profile");
    let status = tokio::process::Command::new(browser)
        .arg(format!("--app={url}"))
        .arg(format!("--user-data-dir={}", profile.display()))
        .args(["--no-first-run", "--no-default-browser-check"])
        .status()
        .await?;

    // Window closed → tear the bridge down with us. (A non-zero status here is just the user
    // closing the window; not worth failing the command over.)
    server.abort();
    let _ = status;
    Ok(())
}

/// Where the built IDE bundle lives. Resolution order lets the harness run from any directory and,
/// once `AUTOCODE_HOME` is exported, survive the checkout being moved or a binary shipped elsewhere:
///   --ide flag  >  $AUTOCODE_IDE  >  $AUTOCODE_HOME/IDE/dist  >  compiled-in checkout path.
/// ponytail: env var is the pin; the compiled path is just a dev fallback so it works with zero setup.
/// The web IDE lives in the sibling `autocode-ide` checkout (the harness and the IDE are
/// separate projects); the dev fallback points there.
fn ide_dist(args: &Args) -> PathBuf {
    args.get("ide")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("AUTOCODE_IDE").map(PathBuf::from))
        .or_else(|| {
            std::env::var_os("AUTOCODE_HOME").map(|h| PathBuf::from(h).join("IDE").join("dist"))
        })
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("autocode-ide")
                .join("IDE")
                .join("dist")
        })
}

/// First Chromium-family browser we can find. Ubuntu names live on `PATH`; on Windows Edge/Chrome
/// usually don't, so we also probe their standard install locations.
fn find_browser() -> Option<PathBuf> {
    let candidates: &[&str] = if cfg!(windows) {
        &[
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
            "msedge",
            "chrome",
        ]
    } else {
        &[
            "google-chrome",
            "google-chrome-stable",
            "chromium",
            "chromium-browser",
            "microsoft-edge",
        ]
    };
    candidates.iter().find_map(|c| {
        let p = PathBuf::from(c);
        if p.is_absolute() {
            p.is_file().then_some(p)
        } else {
            on_path(c)
        }
    })
}

/// Locate an executable on `PATH` (adds `.exe` on Windows). Avoids pulling in a `which` crate.
fn on_path(name: &str) -> Option<PathBuf> {
    let exts: &[&str] = if cfg!(windows) { &[".exe", ""] } else { &[""] };
    std::env::split_paths(&std::env::var_os("PATH")?).find_map(|dir| {
        exts.iter()
            .map(|e| dir.join(format!("{name}{e}")))
            .find(|p| p.is_file())
    })
}

/// Where the gateway lives when nothing configures one — the same default the kernel provider and
/// `Gateway::from_env` apply.
const DEFAULT_GATEWAY_BASE: &str = "http://localhost:4000";

/// Gateway credentials as the harness actually resolves them: process env first, then `./.env`,
/// then `~/.autocode/.env` (see [`autocode::envfile`]). `LiteLlmProvider::from_env` reads the
/// process environment only, so a key that lives in a `.env` file would be invisible to it — this
/// is the reason `models` builds the provider by hand instead. The key is returned so a provider
/// can be constructed; it is never printed.
fn gateway_env() -> Result<(String, String)> {
    let key = autocode::envfile::var("LITELLM_MASTER_KEY")
        .ok_or_else(|| anyhow::anyhow!("LITELLM_MASTER_KEY not set"))?;
    let base = autocode::envfile::var("LITELLM_BASE_URL")
        .unwrap_or_else(|| DEFAULT_GATEWAY_BASE.to_string());
    Ok((base, key))
}

/// Which layer defined `key`, for `doctor`'s benefit: `env` / `./.env` / `~/.autocode/.env` /
/// `default`. [`autocode::envfile::var`] is a value facade and deliberately reports no provenance,
/// so this re-walks the same files in the same precedence order. It reads names only — never a
/// value — so a key can be located without ever being shown.
fn env_source(key: &str) -> String {
    if std::env::var(key).is_ok() {
        return "env".into();
    }
    let mut files = vec![(PathBuf::from(".env"), "./.env")];
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        files.push((
            PathBuf::from(home).join(".autocode").join(".env"),
            "~/.autocode/.env",
        ));
    }
    for (path, label) in files {
        let defined = std::fs::read_to_string(&path)
            .map(|text| defines_key(&text, key))
            .unwrap_or(false);
        if defined {
            return label.into();
        }
    }
    "default".into()
}

/// Whether dotenv-style `text` assigns `key`. Mirrors `envfile`'s boring subset (blank and `#`
/// lines skipped, an optional `export ` prefix tolerated); used only to name a source, never to
/// read a value, so it does not need that parser's quote handling.
fn defines_key(text: &str, key: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            return false;
        }
        let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
        line.split_once('=').is_some_and(|(k, _)| k.trim() == key)
    })
}

async fn models() -> Result<()> {
    // Reuse the kernel provider's model listing, but resolve the gateway through `envfile` so a
    // base URL / key configured in a `.env` file is honored here exactly as the run path honors it.
    let (base, key) = gateway_env()?;
    let p = auto_provider::LiteLlmProvider::new(base, key);
    for id in p
        .list_models()
        .await
        .map_err(|e| anyhow::anyhow!(e.to_string()))?
    {
        println!("{id}");
    }
    Ok(())
}

/// `doctor` is the command a user runs when something is wrong, so it names the gateway it would
/// actually talk to and where that setting came from — "why is it talking to localhost?" was not
/// answerable from this output before (`HARNESS_BEHAVIOR.md` A4/A6). The key's *presence* and
/// *source* are reported; its value never is.
fn doctor() -> Result<()> {
    let caps = autocode::sandbox().capabilities();
    println!("sandbox backend : {}", caps.name);
    println!("fs scoping      : {}", caps.fs_scoping);
    println!(
        "guarantees      : {}",
        if caps.reduced_guarantees {
            "REDUCED"
        } else {
            "full"
        }
    );
    let base = autocode::envfile::var("LITELLM_BASE_URL")
        .unwrap_or_else(|| DEFAULT_GATEWAY_BASE.to_string());
    println!(
        "gateway base    : {base}  (from {})",
        env_source("LITELLM_BASE_URL")
    );
    println!(
        "gateway key set : {}",
        match autocode::envfile::var("LITELLM_MASTER_KEY") {
            Some(_) => format!("true (from {})", env_source("LITELLM_MASTER_KEY")),
            None => "false".to_string(),
        }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dotenv_assignment_is_recognized_by_name_only() {
        let text = "\
# a comment\n\
\n\
OTHER=1\n\
export LITELLM_BASE_URL=http://192.168.0.157:4000\n\
  SPACED  = value\n\
#LITELLM_MASTER_KEY=commented-out\n\
NOEQUALS\n";
        assert!(
            defines_key(text, "LITELLM_BASE_URL"),
            "export prefix tolerated"
        );
        assert!(
            defines_key(text, "SPACED"),
            "padding around the key ignored"
        );
        assert!(
            !defines_key(text, "LITELLM_MASTER_KEY"),
            "a comment defines nothing"
        );
        assert!(!defines_key(text, "NOEQUALS"));
        assert!(!defines_key(text, "ABSENT"));
    }

    #[test]
    fn an_unset_key_reports_the_default_source() {
        // Nothing in the process env and (barring a `.env` that names it) nothing in a file.
        assert_eq!(env_source("AUTOCODE_TEST_SURELY_UNSET_XYZZY"), "default");
        // PATH is always in the process env, so provenance must say so.
        assert_eq!(env_source("PATH"), "env");
    }
}
