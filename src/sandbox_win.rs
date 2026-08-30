//! `WindowsProcessSandbox` — an honest, *unconfined but scoped* process backend implementing
//! the kernel's `auto_policy::sandbox::SandboxAdapter`.
//!
//! WHY THIS EXISTS. The kernel's probe ladder is bwrap → Landlock → `NullSandbox`
//! (`auto-policy/src/lib.rs::default_sandbox`), and neither real rung exists on Windows, so
//! `default_sandbox()` hands back `NullSandbox`, whose `run()` refuses EVERY spawn with
//! `no sandbox backend on this host; refusing to run unconfined (reduced guarantees)`. Measured
//! consequence on this host (HARNESS_BEHAVIOR.md §B2/§D4): the "V" of Plan-Execute-Verify can
//! never run, `RunReport.verified` is structurally false for any run that edits, the verify-gate
//! fires a nudge the model can *never* satisfy (12 consecutive denied `run_command` calls in one
//! run), and the model reacts by ASSERTING that tests pass ("Despite the environment's
//! restriction on running the test suite directly, the code changes are correct"). There was no
//! escape hatch: `AUTOCODE_SANDBOX=danger-full-access` + `AUTOCODE_APPROVAL=never` returned the
//! identical denial. Refusing outright made the harness strictly worse while looking safer —
//! claude-code and codex both run commands unconfined on Windows; the honest move is to run them
//! and *say* what is and isn't enforced.
//!
//! WHAT IS STILL ENFORCED, AND BY WHOM. Nothing about banding changes: `classify()` in the
//! kernel policy crate still decides every effect (P2), and it is the thing that keeps effects
//! inside the workspace — HARNESS_BEHAVIOR.md §D1/§D2/§C4 measured classify-only containment
//! working (out-of-workspace writes came back `policy-denied … out_of_sandbox`). This adapter is
//! downstream of that decision: it only *executes* what policy already approved.
//!
//! WHAT THIS ADAPTER PROVIDES ON TOP OF A BARE SPAWN:
//! - the working directory is pinned to the workspace, and a `cwd` outside the policy scope is
//!   refused rather than run (the one denial path below);
//! - the child gets a minimal, allowlisted environment — so the harness's own gateway key can
//!   never reach a model-chosen subprocess even though the process itself is unconfined;
//! - stdin is `/dev/null`, so an interactive program (a bare `python`, a prompting installer)
//!   fails fast instead of blocking a turn forever;
//! - every spawn is wall-clock bounded and the process *tree* is killed on expiry, because
//!   `timeout(1)` — the bound `exec.rs` relies on — does not exist on Windows.
//!
//! WHAT IT DOES **NOT** PROVIDE: no filesystem confinement, no network confinement, no
//! subprocess isolation. `capabilities()` says exactly that (`reduced_guarantees: true`,
//! `fs_scoping: false`, a name that reads "no OS confinement"), so `autocode doctor` tells the
//! truth. A spawned command *can* write outside the workspace if the model asks it to; what it
//! cannot do is get there through the effect broker.
//!
//! The module is compiled on every platform (it is plain `std`) so it stays reviewable and
//! testable anywhere, but `crate::sandbox()` only ever selects it on Windows: on Linux the
//! kernel has real backends and a `NullSandbox` there means "install bwrap", not "give up".

use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use auto_policy::sandbox::{
    AdapterCaps, SandboxAdapter, SandboxCommand, SandboxError, SandboxOutput, SandboxResult,
    SandboxScope,
};

/// The backend name `autocode doctor` prints. It must read as "not confined" at a glance: this
/// string is the user's only warning that a spawned command is not contained by the OS.
pub const NAME: &str = "windows-process (no OS confinement)";

/// Exit status reported when the wall-clock bound killed the command. 124 is `timeout(1)`'s
/// convention, so a model (or a log reader) sees the same number it would on Linux.
pub const TIMEOUT_EXIT: i32 = 124;

/// How long to keep draining the pipes after the child is gone. Only matters when a killed
/// process left a grandchild holding the write end; a healthy exit closes them immediately.
const READER_GRACE: Duration = Duration::from_secs(2);

/// Environment handed to every spawned command. An allowlist, not a filter: the child sees the
/// vars a compiler/test-runner genuinely needs and nothing else. That is the one confinement
/// this adapter *can* provide — `LITELLM_MASTER_KEY`, `AUTOCODE_*` wiring and everything else
/// the harness carries stay out of a model-chosen subprocess by construction.
const ENV_PASSTHROUGH: &[&str] = &[
    // Without these a Windows process does not reliably start at all.
    "PATH",
    "PATHEXT",
    "SYSTEMROOT",
    "SYSTEMDRIVE",
    "WINDIR",
    "COMSPEC",
    "OS",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    "PROCESSOR_IDENTIFIER",
    // Scratch space: a test runner that cannot find a temp dir fails in confusing ways.
    "TEMP",
    "TMP",
    "TMPDIR",
    // Identity/profile — toolchains resolve their per-user caches through these.
    "HOME",
    "HOMEDRIVE",
    "HOMEPATH",
    "USERPROFILE",
    "USERNAME",
    "COMPUTERNAME",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "PROGRAMW6432",
    "PUBLIC",
    // Locale/time: test output and date handling change without them.
    "LANG",
    "LC_ALL",
    "TZ",
    // Toolchain roots a real verify command reads (cargo/rustup/python/node/go/java/dotnet).
    "CARGO_HOME",
    "CARGO_TARGET_DIR",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "PYTHONHOME",
    "PYTHONPATH",
    "PYTHONIOENCODING",
    "VIRTUAL_ENV",
    "CONDA_PREFIX",
    "PYENV_ROOT",
    "NODE_PATH",
    "NPM_CONFIG_PREFIX",
    "NVM_HOME",
    "GOPATH",
    "GOROOT",
    "GOCACHE",
    "GOMODCACHE",
    "JAVA_HOME",
    "DOTNET_ROOT",
];

/// Runs commands with no OS confinement, and says so.
#[derive(Debug, Clone, Copy)]
pub struct WindowsProcessSandbox {
    timeout_secs: u32,
}

impl WindowsProcessSandbox {
    /// Bound taken from `AUTOCODE_CMD_TIMEOUT_SECS`, same contract as `exec.rs`.
    pub fn new() -> Self {
        Self {
            timeout_secs: timeout_secs(std::env::var("AUTOCODE_CMD_TIMEOUT_SECS").ok().as_deref()),
        }
    }

    /// Explicit bound, in seconds — for tests that need the expiry path to be quick.
    pub fn with_timeout_secs(timeout_secs: u32) -> Self {
        Self { timeout_secs }
    }
}

impl Default for WindowsProcessSandbox {
    fn default() -> Self {
        Self::new()
    }
}

impl SandboxAdapter for WindowsProcessSandbox {
    fn capabilities(&self) -> AdapterCaps {
        AdapterCaps {
            name: NAME,
            // All three are honestly false: we pin a working directory and prune an environment,
            // which is scoping *of the request*, not enforcement *on the process*. Note for
            // callers: `subprocess_isolation: false` means "this adapter does not isolate", NOT
            // "this adapter refuses to spawn" — spawns succeed here.
            fs_scoping: false,
            network_scoping: false,
            subprocess_isolation: false,
            syscall_filter: false,
            reduced_guarantees: true,
        }
    }

    fn run(&self, cmd: &SandboxCommand, scope: &SandboxScope) -> SandboxResult<SandboxOutput> {
        let cwd = std::fs::canonicalize(&cmd.cwd).map_err(|e| {
            SandboxError::Io(std::io::Error::new(
                e.kind(),
                format!("working directory {} is not usable: {e}", cmd.cwd.display()),
            ))
        })?;
        // The only refusal this adapter has. Running from outside the policy's roots is exactly
        // the unscoped execution we promise not to do, and it can only happen through a caller
        // bug — `exec.rs` always pins cwd to the workspace it also declares as the scope.
        let roots = canonical_roots(scope)?;
        if !path_within(&cwd, &roots) {
            return Err(SandboxError::Unenforceable(format!(
                "working directory {} is outside the policy scope ({}); this adapter pins every \
                 spawn to a scope root and will not run a command from outside one",
                cwd.display(),
                render_roots(&roots),
            )));
        }

        let child = match spawn(&cmd.program, &cmd.args, &cwd) {
            Ok(c) => c,
            // A bare `npm`/`yarn` is a `.cmd` on Windows and a bare `python3` may only exist as
            // `python.exe`: CreateProcess does not consult PATHEXT, so retry once with the name
            // resolved against PATH × PATHEXT before reporting failure. Only on the error path,
            // so a normal spawn costs nothing extra.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                match resolve_program(&cmd.program) {
                    Some(full) => spawn(&full.to_string_lossy(), &cmd.args, &cwd)
                        .map_err(|e| SandboxError::Io(not_found(&cmd.program, &e)))?,
                    None => return Err(SandboxError::Io(not_found(&cmd.program, &e))),
                }
            }
            Err(e) => return Err(SandboxError::Io(e)),
        };
        Ok(wait_bounded(child, self.timeout_secs))
    }
}

/// Build and start the child: pinned cwd, allowlisted env, piped output, null stdin.
fn spawn(program: &str, args: &[String], cwd: &Path) -> std::io::Result<Child> {
    let mut c = Command::new(program);
    c.args(args)
        .current_dir(cwd)
        .env_clear()
        .stdin(Stdio::null()) // an interactive program must fail fast, never block the turn
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in child_env() {
        c.env(k, v);
    }
    // No console window when autocode was launched from a GUI (server mode) — output is piped
    // anyway, so a flashing console would be pure noise.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c.spawn()
}

/// Wait for `child` with a wall-clock bound, draining both pipes concurrently.
///
/// Draining on threads is not optional: a command that fills the 4 KiB pipe buffer (any real
/// test suite) blocks forever if the parent waits before reading. The bound itself has to live
/// here because `exec::wrap_timeout` only wraps in `timeout(1)`, which no Windows host has.
fn wait_bounded(mut child: Child, timeout_secs: u32) -> SandboxOutput {
    let out_rx = drain(child.stdout.take());
    let err_rx = drain(child.stderr.take());

    let deadline = Instant::now() + Duration::from_secs(u64::from(timeout_secs));
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s.code().unwrap_or(-1),
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    kill_tree(&mut child);
                    let _ = child.wait();
                    break TIMEOUT_EXIT;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            // The child is unwaitable (already reaped elsewhere); report rather than spin.
            Err(_) => break -1,
        }
    };

    let stdout = out_rx.recv_timeout(READER_GRACE).unwrap_or_default();
    let mut stderr = err_rx.recv_timeout(READER_GRACE).unwrap_or_default();
    if timed_out {
        // The model must be able to tell "the tests failed" from "the tests never finished".
        stderr.extend_from_slice(
            format!(
                "\n[autocode] command exceeded the {timeout_secs}s wall-clock bound and was \
                 killed (raise AUTOCODE_CMD_TIMEOUT_SECS for long builds)\n"
            )
            .as_bytes(),
        );
    }
    SandboxOutput {
        status,
        stdout,
        stderr,
    }
}

/// Read one pipe to EOF on its own thread; the receiver yields the bytes exactly once.
fn drain<R: Read + Send + 'static>(pipe: Option<R>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    match pipe {
        Some(mut r) => {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = r.read_to_end(&mut buf);
                let _ = tx.send(buf);
            });
        }
        None => {
            let _ = tx.send(Vec::new());
        }
    }
    rx
}

/// Best-effort kill of the whole tree. `Child::kill` only kills the process we spawned, so a
/// `cmd /c pytest` would leave the real test runner alive (and holding our pipes) after the
/// bound expired; `taskkill /T` is the only tree-kill available without a job object.
fn kill_tree(child: &mut Child) {
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
}

/// The child's environment: allowlisted names only, in the parent's own spelling.
///
/// Matching is case-insensitive because Windows environment names are — the real process env
/// routinely spells the search path `Path`, and a case-sensitive lookup would hand the child an
/// empty `PATH` (every spawn then fails with a baffling "not found").
fn child_env() -> Vec<(OsString, OsString)> {
    std::env::vars_os()
        .filter(|(k, _)| {
            let upper = k.to_string_lossy().to_ascii_uppercase();
            ENV_PASSTHROUGH.contains(&upper.as_str())
        })
        .collect()
}

/// Scope roots, canonicalized so the containment check compares like with like (a `\\?\`
/// verbatim path never `starts_with` a plain `K:\…` one).
///
/// A genuinely empty declared scope retains the adapter's historical "nothing to check" meaning.
/// A non-empty scope whose roots all disappeared or are inaccessible is different: allowing it as
/// an empty canonical set would turn a broken restriction into allow-all, so that case fails closed.
fn canonical_roots(scope: &SandboxScope) -> SandboxResult<Vec<PathBuf>> {
    let declared = scope.write.len().saturating_add(scope.read.len());
    let roots: Vec<PathBuf> = scope
        .write
        .iter()
        .chain(scope.read.iter())
        .filter_map(|r| std::fs::canonicalize(r).ok())
        .collect();
    if declared > 0 && roots.is_empty() {
        return Err(SandboxError::Unenforceable(
            "the policy declared filesystem roots, but none are currently usable; refusing to run with an accidentally unscoped command"
                .into(),
        ));
    }
    Ok(roots)
}

/// Is `path` inside one of `roots`? An empty root set means the policy named no roots at all,
/// which is the caller's business (classify already banded the effect) — not ours to veto.
fn path_within(path: &Path, roots: &[PathBuf]) -> bool {
    roots.is_empty() || roots.iter().any(|r| path.starts_with(r))
}

fn render_roots(roots: &[PathBuf]) -> String {
    if roots.is_empty() {
        return "none".into();
    }
    roots
        .iter()
        .map(|r| r.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Wall-clock bound in seconds. Mirrors `exec::cmd_timeout_secs` (default 25, floored at 5 so a
/// typo cannot make every command fail instantly); duplicated rather than shared because the
/// adapter must bound itself — on Windows there is no `timeout(1)` for `exec.rs` to wrap with,
/// so a caller that forgets would otherwise hand the harness an unkillable process.
fn timeout_secs(raw: Option<&str>) -> u32 {
    raw.and_then(|s| s.trim().parse::<u32>().ok())
        .map(|v| v.max(5))
        .unwrap_or(25)
}

/// Search `PATH` × `PATHEXT` for `program`, for the Windows case where the executable exists
/// under an extension the caller did not spell out. Returns `None` for a program that already
/// carries a path separator or an extension (nothing to resolve) and for a genuine miss.
fn resolve_program(program: &str) -> Option<PathBuf> {
    if program.contains('/') || program.contains('\\') || Path::new(program).extension().is_some() {
        return None;
    }
    let path = std::env::var_os("PATH")?;
    let exts: Vec<String> = std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
        .split(';')
        .map(|e| e.trim().to_string())
        .filter(|e| !e.is_empty())
        .collect();
    std::env::split_paths(&path).find_map(|dir| {
        exts.iter().find_map(|ext| {
            let cand = dir.join(format!("{program}{ext}"));
            cand.is_file().then_some(cand)
        })
    })
}

/// A missing program is a normal, re-plannable observation for the model — name it, and say
/// where we looked, instead of surfacing the OS's "The system cannot find the file specified".
fn not_found(program: &str, source: &std::io::Error) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::NotFound,
        format!(
            "program not found: `{program}` (searched PATH and PATHEXT; on Windows use the real \
             executable name, e.g. `python` rather than `python3`) — {source}"
        ),
    )
}

/// True when `k` names an environment variable this adapter forwards. Exposed for the wiring
/// test in `lib.rs`-adjacent code and for callers auditing what a child can see.
pub fn forwards_env(k: &OsStr) -> bool {
    ENV_PASSTHROUGH.contains(&k.to_string_lossy().to_ascii_uppercase().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use auto_policy::policy::EgressAllowlist;

    fn scope(roots: Vec<PathBuf>) -> SandboxScope {
        SandboxScope {
            read: roots.clone(),
            write: roots,
            egress: EgressAllowlist::deny_all(),
            allow_network: false,
        }
    }

    /// `(program, args)` that prints `ok` on this host.
    fn echo_ok() -> (String, Vec<String>) {
        if cfg!(windows) {
            ("cmd".into(), vec!["/c".into(), "echo ok".into()])
        } else {
            ("/bin/sh".into(), vec!["-c".into(), "echo ok".into()])
        }
    }

    /// `(program, args)` that exits with status 3.
    fn exit_three() -> (String, Vec<String>) {
        if cfg!(windows) {
            ("cmd".into(), vec!["/c".into(), "exit 3".into()])
        } else {
            ("/bin/sh".into(), vec!["-c".into(), "exit 3".into()])
        }
    }

    /// THE regression test for HARNESS_BEHAVIOR.md §B2: a real process runs, and its exit code
    /// and stdout come back. Under `NullSandbox` this call was `Err(Unenforceable)`.
    #[test]
    fn spawns_a_real_process_and_captures_stdout_and_exit_code() {
        let dir = tempfile::tempdir().unwrap();
        let (program, args) = echo_ok();
        let out = WindowsProcessSandbox::new()
            .run(
                &SandboxCommand {
                    program,
                    args,
                    cwd: dir.path().to_path_buf(),
                },
                &scope(vec![dir.path().to_path_buf()]),
            )
            .expect("a spawn must actually execute on this host");
        assert_eq!(
            out.status,
            0,
            "stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ok");
    }

    /// A failing test suite is a *result*, not an adapter error: the exit code must survive so
    /// `RunReport.verified` can mean something.
    #[test]
    fn a_nonzero_exit_is_reported_as_output_not_as_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let (program, args) = exit_three();
        let out = WindowsProcessSandbox::new()
            .run(
                &SandboxCommand {
                    program,
                    args,
                    cwd: dir.path().to_path_buf(),
                },
                &scope(vec![dir.path().to_path_buf()]),
            )
            .unwrap();
        assert_eq!(out.status, 3);
    }

    /// The adapter's one denial path: a working directory outside the policy's roots.
    #[test]
    fn refuses_a_working_directory_outside_the_policy_scope() {
        let workspace = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let (program, args) = echo_ok();
        let err = WindowsProcessSandbox::new()
            .run(
                &SandboxCommand {
                    program,
                    args,
                    cwd: elsewhere.path().to_path_buf(),
                },
                &scope(vec![workspace.path().to_path_buf()]),
            )
            .unwrap_err();
        assert!(
            matches!(err, SandboxError::Unenforceable(_)),
            "expected an honest refusal, got {err:?}"
        );
    }

    /// `doctor` must not be able to print anything reassuring about this backend.
    #[test]
    fn capabilities_admit_there_is_no_confinement() {
        let caps = WindowsProcessSandbox::new().capabilities();
        assert!(caps.reduced_guarantees);
        assert!(!caps.fs_scoping);
        assert!(!caps.network_scoping);
        assert!(!caps.subprocess_isolation);
        assert!(
            caps.name.contains("no OS confinement"),
            "the name is the user's only warning: {}",
            caps.name
        );
    }

    /// The env handed to a child is exactly the allowlist — the property that keeps
    /// `LITELLM_MASTER_KEY` out of a model-chosen subprocess.
    #[test]
    fn the_child_environment_is_the_allowlist_and_nothing_else() {
        let env = child_env();
        for (k, _) in &env {
            assert!(
                forwards_env(k),
                "{} is not on the allowlist but was forwarded",
                k.to_string_lossy()
            );
        }
        assert!(
            !env.iter()
                .any(|(k, _)| k.to_string_lossy().to_ascii_uppercase() == "LITELLM_MASTER_KEY"),
            "the gateway key must never reach a spawned command"
        );
        assert!(
            env.iter()
                .any(|(k, _)| k.to_string_lossy().to_ascii_uppercase() == "PATH"),
            "PATH must survive the allowlist (case-insensitively: Windows spells it `Path`)"
        );
    }

    /// A runaway command is killed, reported as 124, and says why — the harness cannot hang.
    #[test]
    fn a_runaway_command_is_killed_at_the_wall_clock_bound() {
        let dir = tempfile::tempdir().unwrap();
        let (program, args) = if cfg!(windows) {
            (
                "cmd".to_string(),
                vec!["/c".into(), "ping -n 20 127.0.0.1 >nul".into()],
            )
        } else {
            ("/bin/sh".to_string(), vec!["-c".into(), "sleep 20".into()])
        };
        let out = WindowsProcessSandbox::with_timeout_secs(1)
            .run(
                &SandboxCommand {
                    program,
                    args,
                    cwd: dir.path().to_path_buf(),
                },
                &scope(vec![dir.path().to_path_buf()]),
            )
            .unwrap();
        assert_eq!(out.status, TIMEOUT_EXIT);
        assert!(String::from_utf8_lossy(&out.stderr).contains("wall-clock bound"));
    }

    #[test]
    fn timeout_defaults_floors_and_overrides() {
        assert_eq!(timeout_secs(None), 25);
        assert_eq!(timeout_secs(Some("garbage")), 25);
        assert_eq!(timeout_secs(Some("300")), 300);
        assert_eq!(
            timeout_secs(Some("1")),
            5,
            "floored so a typo cannot break every command"
        );
    }

    #[test]
    fn path_containment_compares_canonical_paths() {
        let root = PathBuf::from("/ws");
        assert!(path_within(
            Path::new("/ws/sub"),
            std::slice::from_ref(&root)
        ));
        assert!(path_within(&root, std::slice::from_ref(&root)));
        assert!(!path_within(Path::new("/elsewhere"), &[root]));
        assert!(
            path_within(Path::new("/anywhere"), &[]),
            "no roots ⇒ nothing to check"
        );
    }

    #[test]
    fn declared_but_unusable_roots_fail_closed_while_an_intentionally_empty_scope_does_not() {
        let missing = PathBuf::from("autocode-surely-missing-sandbox-root-xyzzy");
        let declared = scope(vec![missing]);
        let err = canonical_roots(&declared).unwrap_err();
        assert!(
            matches!(err, SandboxError::Unenforceable(_)),
            "all-invalid declared roots must not collapse into allow-all"
        );

        let empty = scope(Vec::new());
        assert!(canonical_roots(&empty).unwrap().is_empty());
        assert!(
            path_within(Path::new("/anywhere"), &[]),
            "only an intentionally empty declared scope keeps the empty-set behavior"
        );
    }

    /// Program resolution only fires for a bare name; anything already qualified is left alone.
    #[test]
    fn program_resolution_ignores_qualified_names() {
        assert_eq!(resolve_program("cmd.exe"), None, "already has an extension");
        assert_eq!(resolve_program("/bin/sh"), None, "already a path");
        assert_eq!(resolve_program("c:\\windows\\system32\\cmd"), None);
        assert_eq!(
            resolve_program("autocode-surely-no-such-program-xyzzy"),
            None
        );
    }

    /// On Windows the resolver must find a real interpreter that CreateProcess would miss.
    #[test]
    #[cfg(windows)]
    fn program_resolution_finds_a_bare_name_on_path() {
        let found = resolve_program("where").expect("where.exe is on PATH on every Windows host");
        assert!(found.is_file());
    }

    /// FIX 1's wiring: on Windows `crate::sandbox()` must hand out THIS adapter, not the
    /// kernel's refusing `NullSandbox`.
    #[test]
    #[cfg(windows)]
    fn crate_sandbox_selects_this_adapter_on_windows() {
        assert_eq!(crate::sandbox().capabilities().name, NAME);
    }
}
