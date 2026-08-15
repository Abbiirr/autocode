//! A 20-line argv parser. ponytail: the CLI needs `cmd --flag value positional` and nothing
//! more — a clap derive tree would be more code than this, not less.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub struct Args {
    pub cmd: Option<String>,
    pub flags: HashMap<String, String>,
    pub positional: Vec<String>,
}

impl Args {
    pub fn parse(argv: Vec<String>) -> Self {
        let mut it = argv.into_iter();
        let first = it.next();
        // The interactive TUI is the default command, so its options may lead argv:
        // `autocode --model fast --workspace repo`. Keep command switches such as `--help`
        // in the command slot, and only treat options the bare TUI actually accepts as global.
        // Subcommands retain the original `command --flag value` grammar.
        let leading_tui_option = first
            .as_deref()
            .is_some_and(|arg| matches!(arg, "--workspace" | "--model" | "--profile" | "--rounds"));
        let (cmd, rest) = if leading_tui_option {
            let mut rest = Vec::new();
            if let Some(first) = first {
                rest.push(first);
            }
            rest.extend(it);
            (None, rest)
        } else {
            (first, it.collect())
        };
        let mut flags = HashMap::new();
        let mut positional = Vec::new();
        let mut i = 0;
        while i < rest.len() {
            if let Some(k) = rest[i].strip_prefix("--") {
                let v = rest.get(i + 1).cloned().unwrap_or_default();
                flags.insert(k.to_string(), v);
                i += 2;
            } else {
                positional.push(rest[i].clone());
                i += 1;
            }
        }
        Args {
            cmd,
            flags,
            positional,
        }
    }

    pub fn get(&self, k: &str) -> Option<String> {
        self.flags.get(k).cloned()
    }

    /// Resolve `--workspace` into the directory every subcommand operates on.
    ///
    /// The workspace is the run's blast radius, so an EXPLICIT `--workspace` that does not name an
    /// existing directory is an error, never a fallback. It used to be
    /// `canonicalize().unwrap_or_else(|_| ".".into())`, which silently ran the task against the
    /// current directory — typically the user's home — and wrote its session there
    /// (`HARNESS_BEHAVIOR.md` F5/H016-H020, `TUI_BEHAVIOR.md` §7.1's "home-directory trap").
    /// An OMITTED `--workspace` still defaults to the current directory.
    ///
    /// `Err` carries the message to print; the caller owns the exit code.
    pub fn workspace(&self) -> Result<PathBuf, String> {
        match self.get("workspace") {
            Some(raw) => {
                let path = PathBuf::from(&raw);
                if let Some(msg) = workspace_error(&raw, path.exists(), path.is_dir()) {
                    return Err(msg);
                }
                // Canonicalizing an existing directory can still fail (permissions, a race); the
                // path is known-good here, so keeping it verbatim is better than falling back to
                // a different directory.
                Ok(path.canonicalize().unwrap_or(path))
            }
            None => Ok(PathBuf::from(".")
                .canonicalize()
                .unwrap_or_else(|_| PathBuf::from("."))),
        }
    }
}

/// Why an explicitly-passed `--workspace` is unusable, or `None` if it is fine. Pure (the two
/// filesystem facts are passed in) so the policy is directly unit-testable.
pub fn workspace_error(raw: &str, exists: bool, is_dir: bool) -> Option<String> {
    if !exists {
        Some(format!("--workspace does not exist: {raw}"))
    } else if !is_dir {
        Some(format!("--workspace is not a directory: {raw}"))
    } else {
        None
    }
}

/// Undo Git Bash's (MSYS2's) POSIX-path conversion of a leading slash command.
///
/// Under MSYS2 an argument that looks like an absolute POSIX path is rewritten to a Windows path
/// before the process ever sees it, so `autocode run "/plan fix the bug"` arrives as
/// `C:/Program Files/Git/plan fix the bug`. The task then matches no skill, `read_only` stays
/// false, and a command the user typed *because* it is read-only silently becomes a write-enabled
/// run against their repo (`HARNESS_BEHAVIOR.md` C2/C3/C5 — the highest-impact finding there).
///
/// The recovery is deliberately conservative. It fires only when all of these hold:
///   * the task starts with a drive letter (`X:/` or `X:\`),
///   * some path component is the MSYS root marker `Git` or `usr`, immediately followed by a
///     word-character name that ends the path (end of string, or whitespace + the rest),
///   * that path does NOT exist on disk — a real file or directory argument is never touched,
///   * and the name is a known slash command or a loaded skill.
///
/// `exists` is injected so the decision is testable without touching the filesystem. Returns the
/// rewritten task, or `None` to leave the input exactly as given.
pub fn demangle_msys_slash(
    task: &str,
    known: &[String],
    exists: impl Fn(&Path) -> bool,
) -> Option<String> {
    let bytes = task.as_bytes();
    if bytes.len() < 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || !matches!(bytes[2], b'/' | b'\\')
    {
        return None;
    }

    // Walk the separators so `prev+1..i` is exactly one path component, and keep the LAST
    // `<marker>/<name>` hit (the regex equivalent's `.*` is greedy) — `C:/…/Git/usr/plan` should
    // resolve against `usr`, not `Git`.
    let is_sep = |c: char| c == '/' || c == '\\';
    let mut hit: Option<(usize, usize)> = None; // (name start, name end)
    let mut prev: Option<usize> = None;
    for (i, c) in task.char_indices() {
        if !is_sep(c) {
            continue;
        }
        if let Some(p) = prev {
            let component = &task[p + 1..i];
            if component.eq_ignore_ascii_case("git") || component.eq_ignore_ascii_case("usr") {
                let start = i + 1;
                let end = task[start..]
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .map(|k| start + k)
                    .unwrap_or(task.len());
                let ends_the_path =
                    end == task.len() || task[end..].starts_with(|c: char| c.is_whitespace());
                if end > start && ends_the_path {
                    hit = Some((start, end));
                }
            }
        }
        prev = Some(i);
    }

    let (start, end) = hit?;
    let name = &task[start..end];
    if exists(Path::new(&task[..end])) || !known.iter().any(|k| k == name) {
        return None;
    }
    Some(format!("/{name}{}", &task[end..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known() -> Vec<String> {
        ["help", "skills", "config", "plan", "review"]
            .iter()
            .map(|s| s.to_string())
            .collect()
    }

    /// Nothing on disk — the state the mangled path is actually in.
    fn nothing_exists(_: &Path) -> bool {
        false
    }

    #[test]
    fn a_missing_explicit_workspace_is_an_error_an_omitted_one_is_not() {
        assert_eq!(
            workspace_error("/nope", false, false).as_deref(),
            Some("--workspace does not exist: /nope")
        );
        assert_eq!(
            workspace_error("Cargo.toml", true, false).as_deref(),
            Some("--workspace is not a directory: Cargo.toml")
        );
        assert_eq!(workspace_error("src", true, true), None);
        // The omitted case never reaches `workspace_error`; it defaults to the cwd.
        assert!(
            Args::parse(vec!["run".into(), "task".into()])
                .workspace()
                .is_ok()
        );
    }

    #[test]
    fn leading_tui_options_leave_the_default_command_selected() {
        let args = Args::parse(vec![
            "--model".into(),
            "fast".into(),
            "--workspace".into(),
            "repo".into(),
            "--profile".into(),
            "files".into(),
            "--rounds".into(),
            "7".into(),
        ]);
        assert_eq!(args.cmd, None);
        assert_eq!(args.get("model").as_deref(), Some("fast"));
        assert_eq!(args.get("workspace").as_deref(), Some("repo"));
        assert_eq!(args.get("profile").as_deref(), Some("files"));
        assert_eq!(args.get("rounds").as_deref(), Some("7"));
        assert!(args.positional.is_empty());
    }

    #[test]
    fn subcommands_and_help_keep_their_command_slot() {
        let run = Args::parse(vec![
            "run".into(),
            "--model".into(),
            "fast".into(),
            "task".into(),
        ]);
        assert_eq!(run.cmd.as_deref(), Some("run"));
        assert_eq!(run.get("model").as_deref(), Some("fast"));
        assert_eq!(run.positional, ["task"]);

        let help = Args::parse(vec!["--help".into()]);
        assert_eq!(help.cmd.as_deref(), Some("--help"));
    }

    #[test]
    fn git_bash_mangled_slash_commands_are_recovered() {
        // The exact shape observed in HARNESS_BEHAVIOR.md C3.
        assert_eq!(
            demangle_msys_slash(
                "C:/Program Files/Git/plan change VALUE to 2 in mod.py",
                &known(),
                nothing_exists
            )
            .as_deref(),
            Some("/plan change VALUE to 2 in mod.py")
        );
        // No trailing text (C5's `/help`).
        assert_eq!(
            demangle_msys_slash("C:/Program Files/Git/help", &known(), nothing_exists).as_deref(),
            Some("/help")
        );
        // Backslashes and the MSYS2 `usr` root are the same case.
        assert_eq!(
            demangle_msys_slash(r"C:\msys64\usr\review src/lib.rs", &known(), nothing_exists)
                .as_deref(),
            Some("/review src/lib.rs")
        );
    }

    #[test]
    fn a_real_path_argument_is_never_rewritten() {
        // Same shape, but the path is on disk — it is an argument, not a mangled command.
        assert_eq!(
            demangle_msys_slash(
                "C:/Program Files/Git/plan check this file",
                &known(),
                |_| true
            ),
            None
        );
    }

    #[test]
    fn an_unknown_word_is_never_rewritten() {
        assert_eq!(
            demangle_msys_slash(
                "C:/Program Files/Git/frobnicate now",
                &known(),
                nothing_exists
            ),
            None
        );
        // Plain tasks and already-correct slash commands pass straight through.
        assert_eq!(
            demangle_msys_slash("fix the failing test", &known(), nothing_exists),
            None
        );
        assert_eq!(
            demangle_msys_slash("/plan fix it", &known(), nothing_exists),
            None
        );
        // No MSYS root marker anywhere in the path.
        assert_eq!(
            demangle_msys_slash("C:/repos/tools/plan the work", &known(), nothing_exists),
            None
        );
        // The marker is there but the name is not the tail of the path.
        assert_eq!(
            demangle_msys_slash(
                "C:/Program Files/Git/usr/bin/bash -c ls",
                &known(),
                nothing_exists
            ),
            None
        );
    }
}
