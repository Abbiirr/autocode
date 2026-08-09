//! `autocode` — the coding-harness CLI.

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
        _ => {
            eprintln!(
                "autocode — a coding harness on the auto kernel\n\
                 usage:\n  \
                 autocode run --workspace DIR [--model M] [--profile autocode|bash|files] \"task\"\n  \
                 autocode serve --workspace DIR [--port N] [--ide DIR] [--agentd-url WS] [--agentd-token-file PATH]\n  \
                 autocode app --workspace DIR [--port N]   (native desktop window)\n  \
                 autocode mcp-serve [--workspace DIR]      (stdio MCP server; workspace defaults to cwd)\n  \
                 autocode models\n  \
                 autocode doctor"
            );
            Ok(())
        }
    }
}

async fn run(args: Args) -> Result<()> {
    let workspace = PathBuf::from(args.get("workspace").unwrap_or_else(|| ".".into()))
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from("."));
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
        return Ok(());
    }

    let gateway = Gateway::from_env()?;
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
    Ok(())
}

fn print_report(report: &autocode::agent::RunReport) {
    println!("\n=== {} @ {} ===", report.profile, report.model);
    if let Some(e) = &report.error {
        println!("error: {e}");
    }
    println!("final: {}", report.final_text.trim());
    println!(
        "rounds={} tool_calls={} edits={} commands={} tokens={}(in {}, out {}) wall={}ms events={} chain={}",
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
        &args.get("profiles").unwrap_or_else(|| "autocode,bash".into()),
    );
    if profiles.is_empty() {
        bail!("no valid profiles (use autocode,bash,files)");
    }
    let rounds: u32 = args.get("rounds").and_then(|s| s.parse().ok()).unwrap_or(18);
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
    let workspace = PathBuf::from(args.get("workspace").unwrap_or_else(|| ".".into()))
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from("."));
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
    let workspace = PathBuf::from(args.get("workspace").unwrap_or_else(|| ".".into()))
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from("."));
    if args.positional.first().map(String::as_str) == Some("init") {
        let n = autocode::skills::init_skills(&workspace)?;
        println!("wrote {n} skill(s) to {}/.autocode/skills", workspace.display());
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
    let workspace = PathBuf::from(args.get("workspace").unwrap_or_else(|| ".".into()))
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from("."));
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
    let workspace = PathBuf::from(args.get("workspace").unwrap_or_else(|| ".".into()))
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from("."));
    let serve = autocode::mcp::build(&workspace)?;
    eprintln!(
        "autocode MCP server on stdio — exposing the coding tool surface with kernel banding + trace"
    );
    serve.serve_stdio().await
}

async fn serve(args: Args) -> Result<()> {
    let workspace = PathBuf::from(args.get("workspace").unwrap_or_else(|| ".".into()))
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from("."));
    let port: u16 = args.get("port").and_then(|s| s.parse().ok()).unwrap_or(8930);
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
    let workspace = PathBuf::from(args.get("workspace").unwrap_or_else(|| ".".into()))
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from("."));
    let port: u16 = args.get("port").and_then(|s| s.parse().ok()).unwrap_or(8930);
    let ide = ide_dist(&args);

    // The bridge runs in the background; the browser window is the foreground process we wait on.
    let server = tokio::spawn(autocode::server::serve(workspace, port, ide, agentd_config(&args)));

    // Wait for the bridge to accept connections — or surface why the server task died (e.g. port in use).
    let url = format!("http://127.0.0.1:{port}/");
    let mut ready = false;
    for _ in 0..100 {
        if server.is_finished() {
            return server.await?;
        }
        if tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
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
        .or_else(|| std::env::var_os("AUTOCODE_HOME").map(|h| PathBuf::from(h).join("IDE").join("dist")))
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
        &["google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "microsoft-edge"]
    };
    candidates.iter().find_map(|c| {
        let p = PathBuf::from(c);
        if p.is_absolute() { p.is_file().then_some(p) } else { on_path(c) }
    })
}

/// Locate an executable on `PATH` (adds `.exe` on Windows). Avoids pulling in a `which` crate.
fn on_path(name: &str) -> Option<PathBuf> {
    let exts: &[&str] = if cfg!(windows) { &[".exe", ""] } else { &[""] };
    std::env::split_paths(&std::env::var_os("PATH")?).find_map(|dir| {
        exts.iter().map(|e| dir.join(format!("{name}{e}"))).find(|p| p.is_file())
    })
}

async fn models() -> Result<()> {
    // Reuse the kernel provider's model listing.
    let p = auto_provider::LiteLlmProvider::from_env().map_err(|e| anyhow::anyhow!(e.to_string()))?;
    for id in p.list_models().await.map_err(|e| anyhow::anyhow!(e.to_string()))? {
        println!("{id}");
    }
    Ok(())
}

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
    println!(
        "gateway key set : {}",
        std::env::var("LITELLM_MASTER_KEY").is_ok()
    );
    Ok(())
}
