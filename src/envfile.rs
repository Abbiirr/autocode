//! `.env` detection without process-env mutation.
//!
//! This crate is `unsafe_code = deny` and edition-2024 `std::env::set_var` is unsafe, so a
//! classic dotenv loader is off the table (see the note in `server.rs` tests). Instead this is
//! a READ-side facade: [`var`] consults the real process environment first and falls back to a
//! lazily-loaded snapshot of `./.env` then `~/.autocode/.env`. Callers that today read
//! `std::env::var` for gateway configuration read [`var`] instead; nothing else changes.
//!
//! Precedence is the dotenv convention: a variable set in the environment ALWAYS wins over the
//! file — the file only fills gaps. The snapshot is taken once per process (first call), which
//! matches how the gateway reads its configuration (once, at construction).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

/// Process env first, then the `.env` snapshot. `None` when neither defines the key.
pub fn var(key: &str) -> Option<String> {
    if let Ok(v) = std::env::var(key) {
        return Some(v);
    }
    snapshot().get(key).cloned()
}

fn snapshot() -> &'static HashMap<String, String> {
    static SNAP: OnceLock<HashMap<String, String>> = OnceLock::new();
    SNAP.get_or_init(|| {
        let mut map = HashMap::new();
        // Later sources must NOT override earlier ones: cwd (most specific) is loaded first,
        // then the global fallback only fills keys cwd left undefined.
        let mut paths = vec![PathBuf::from(".env")];
        if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
            paths.push(PathBuf::from(home).join(".autocode").join(".env"));
        }
        for path in paths {
            if let Ok(text) = std::fs::read_to_string(&path) {
                for (k, v) in parse(&text) {
                    map.entry(k).or_insert(v);
                }
            }
        }
        map
    })
}

/// Parse dotenv-style text: `KEY=VALUE` per line, blank lines and `#` comments skipped, an
/// optional `export ` prefix tolerated, matching single/double quotes around the value
/// stripped. No interpolation, no multi-line values — deliberately the boring subset.
fn parse(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
            let (key, value) = line.split_once('=')?;
            let key = key.trim();
            if key.is_empty() || key.contains(char::is_whitespace) {
                return None;
            }
            let value = value.trim();
            let value = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
                .unwrap_or(value);
            Some((key.to_string(), value.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_boring_dotenv_subset() {
        let text = "\
# comment\n\
\n\
LITELLM_BASE_URL=http://192.168.0.157:4000\n\
export LITELLM_MASTER_KEY=\"sk-abc\"\n\
QUOTED='single'\n\
  SPACED  =  padded value  \n\
NOEQUALS\n\
BAD KEY=x\n\
EMPTY=\n";
        let vars: HashMap<_, _> = parse(text).into_iter().collect();
        assert_eq!(vars["LITELLM_BASE_URL"], "http://192.168.0.157:4000");
        assert_eq!(
            vars["LITELLM_MASTER_KEY"], "sk-abc",
            "export prefix + quotes stripped"
        );
        assert_eq!(vars["QUOTED"], "single");
        assert_eq!(vars["SPACED"], "padded value");
        assert_eq!(vars["EMPTY"], "");
        assert!(
            !vars.contains_key("NOEQUALS"),
            "a line without = is skipped"
        );
        assert!(
            !vars.contains_key("BAD KEY"),
            "whitespace in a key is not a variable"
        );
        assert_eq!(vars.len(), 5);
    }

    #[test]
    fn process_env_wins_over_the_file() {
        // PATH is guaranteed present in the process env; whatever a .env said must not
        // shadow it. (The snapshot itself is not exercised here — mutating the process env
        // in tests is exactly what this module exists to avoid.)
        let from_facade = var("PATH");
        assert_eq!(from_facade, std::env::var("PATH").ok());
    }

    #[test]
    fn absent_everywhere_is_none() {
        assert_eq!(var("AUTOCODE_TEST_SURELY_UNSET_XYZZY"), None);
    }
}
