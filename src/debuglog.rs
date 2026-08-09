//! Always-on verbose debug logging (feature group: observability).
//!
//! Every integration surface autocode owns writes its raw traffic here, unasked: the gateway's
//! model requests/SSE chunks/responses, and the SDK transports' JSON-RPC and SSE frames to the
//! external harnesses (codex app-server, opencode server). Integration bugs on those seams —
//! a model that answers in prose where tool_calls were required, a provider that never sends
//! the terminal frame we treat as done, a deployment that 410s mid-pool — are only diagnosable
//! from the bytes that actually crossed the wire, and by the time someone thinks to switch a
//! flag on, the failing run is over. So this defaults to ON.
//!
//! Layout: `$AUTOCODE_LOG_DIR/<YYYY-MM-DD>/<source>-<pid>.jsonl` (default `~/.autocode/logs`).
//! One JSON object per line: `{t, seq, pid, source, dir, payload}`.
//!
//! Off switch: `AUTOCODE_LOG_DIR=off` (also `0`/`none`/empty). A single source can be pinned to
//! an explicit file instead — `AUTOCODE_WIRE_LOG=<path>` for the gateway — which is what the
//! benchmark wrapper uses to land per-task captures next to that task's event stream.
//!
//! All file I/O happens on one dedicated writer thread fed by a bounded channel: `record()` on a
//! hot path (per-SSE-chunk in the gateway stream loop) costs a format + `try_send`, never a
//! syscall or a shared file lock. When the channel is full (writer stalled on a slow disk) lines
//! are dropped rather than back-pressuring the reactor — best-effort by design. The tail of a
//! process that exits abruptly can lose the last few queued lines; acceptable for a debug log.
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::OnceLock;

const RETENTION_DAYS: u64 = 14;
const QUEUE_CAP: usize = 4096;

static TX: OnceLock<Option<SyncSender<Rec>>> = OnceLock::new();
static SEQ: AtomicU64 = AtomicU64::new(0);

struct Rec {
    source: String,
    line: String,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Civil date (year, month, day) from days since the Unix epoch — Howard Hinnant's `civil_from_days`.
/// Inlined rather than pulling a date crate in for one format string; unit-tested below.
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn date_dir_name(secs: u64) -> String {
    let (y, m, d) = civil_from_days((secs / 86_400) as i64);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Strictly `YYYY-MM-DD`. `prune()` deletes only names this accepts, so a user pointing
/// `AUTOCODE_LOG_DIR` at a directory with other 10-char subdirectories loses nothing.
fn is_date_dir_name(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            _ => c.is_ascii_digit(),
        })
}

/// Resolved log root, or `None` when logging is switched off. Pure and free of the env reads
/// themselves so the precedence (explicit dir > off switch > `~/.autocode/logs`) is directly
/// unit-testable — mutating process env from a test is both unsafe and racy under `cargo test`.
fn log_root_from(raw: &str, home: Option<&str>) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if matches!(trimmed.to_ascii_lowercase().as_str(), "off" | "0" | "none" | "false") {
        return None;
    }
    if !trimmed.is_empty() {
        return Some(PathBuf::from(trimmed));
    }
    Some(PathBuf::from(home?).join(".autocode").join("logs"))
}

fn log_root() -> Option<PathBuf> {
    log_root_from(
        &std::env::var("AUTOCODE_LOG_DIR").unwrap_or_default(),
        std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .ok()
            .as_deref(),
    )
}

fn wire_log_path() -> Option<PathBuf> {
    match std::env::var("AUTOCODE_WIRE_LOG") {
        Ok(p) if !p.trim().is_empty() => Some(PathBuf::from(p.trim())),
        _ => None,
    }
}

/// Drop whole day-directories older than [`RETENTION_DAYS`]. Best-effort: a log that cannot be
/// pruned is never a reason to fail, or to stop logging. Runs on the writer thread only.
fn prune(root: &PathBuf, today: u64) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    let cutoff = today.saturating_sub(RETENTION_DAYS * 86_400);
    let keep_from = date_dir_name(cutoff);
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        // Date names sort lexicographically in chronological order, so a string compare is the
        // age check; is_date_dir_name confines deletion to directories this module created.
        if is_date_dir_name(&name) && name < keep_from && e.path().is_dir() {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// One open sink on the writer thread. `day` is empty for the fixed-path wire-log override,
/// which never rolls over.
struct Sink {
    day: String,
    file: File,
}

fn writer_loop(rx: Receiver<Rec>) {
    let mut sinks: HashMap<String, Option<Sink>> = HashMap::new();
    let mut pruned_day = String::new();
    while let Ok(rec) = rx.recv() {
        let today = date_dir_name(now_secs());
        let stale = match sinks.get(&rec.source) {
            // Reopen at midnight so a long-lived serve rolls to the new day directory.
            Some(Some(s)) => !s.day.is_empty() && s.day != today,
            Some(None) => false,
            None => true,
        };
        if stale {
            sinks.remove(&rec.source);
        }
        let sink = sinks.entry(rec.source.clone()).or_insert_with(|| open_sink(&rec.source));
        if let Some(s) = sink {
            let _ = writeln!(s.file, "{}", rec.line);
        }
        // Prune once per calendar day per process — cheap, and keeps disk bounded for
        // processes that live longer than the retention window.
        if pruned_day != today {
            pruned_day = today.clone();
            if let Some(root) = log_root() {
                prune(&root, now_secs());
            }
        }
    }
}

fn open_sink(source: &str) -> Option<Sink> {
    // An explicit per-source path wins: the benchmark wrapper points the gateway at a per-task
    // file so each task's model traffic sits beside that task's event capture.
    if source == "gateway" {
        if let Some(p) = wire_log_path() {
            return std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(p)
                .ok()
                .map(|file| Sink { day: String::new(), file });
        }
    }
    let root = log_root()?;
    let now = now_secs();
    let day = date_dir_name(now);
    let dir = root.join(&day);
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("{source}-{}.jsonl", std::process::id()));
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()
        .map(|file| Sink { day, file })
}

fn tx() -> Option<&'static SyncSender<Rec>> {
    TX.get_or_init(|| {
        // No root and no wire-log override: logging is fully off, never spawn the thread.
        if log_root().is_none() && wire_log_path().is_none() {
            return None;
        }
        let (tx, rx) = sync_channel::<Rec>(QUEUE_CAP);
        std::thread::Builder::new()
            .name("autocode-debuglog".into())
            .spawn(move || writer_loop(rx))
            .ok()?;
        Some(tx)
    })
    .as_ref()
}

/// Append one record. `source` names the surface ("gateway", "sdk-codex", "sdk-opencode"),
/// `dir` the direction/kind ("req", "resp", "chunk", "err", "rpc_out", "rpc_in", "sse").
/// Never blocks: formats the line and hands it to the writer thread; drops it if the queue
/// is full.
pub fn record(source: &str, dir: &str, payload: &Value) {
    let Some(tx) = tx() else { return };
    let line = json!({
        "t": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
        "seq": SEQ.fetch_add(1, Ordering::Relaxed),
        "pid": std::process::id(),
        "source": source,
        "dir": dir,
        "payload": payload,
    });
    let _ = tx.try_send(Rec { source: source.to_string(), line: line.to_string() });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_from_days_matches_known_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1)); // leap year boundary
        assert_eq!(civil_from_days(19_783), (2024, 3, 1)); // day after Feb 29
        assert_eq!(civil_from_days(20_659), (2026, 7, 25));
    }

    #[test]
    fn date_dir_name_is_sortable_iso() {
        assert_eq!(date_dir_name(0), "1970-01-01");
        assert_eq!(date_dir_name(20_659 * 86_400 + 3_600), "2026-07-25");
        // Lexicographic order == chronological order, which is what prune() relies on.
        assert!(date_dir_name(0) < date_dir_name(20_659 * 86_400));
    }

    #[test]
    fn prune_only_touches_strict_date_names() {
        assert!(is_date_dir_name("2026-07-25"));
        assert!(!is_date_dir_name("2026-07-2x"));
        assert!(!is_date_dir_name("2026_07_25"));
        assert!(!is_date_dir_name("attachment")); // 10 chars, sorts below any date
        assert!(!is_date_dir_name("0000000000"));
        // End-to-end: a 10-char non-date dir survives a prune that removes an ancient date dir.
        let tmp = std::env::temp_dir().join(format!("dbglog-prune-{}", std::process::id()));
        let keep = tmp.join("attachment");
        let drop_ = tmp.join("1999-01-01");
        std::fs::create_dir_all(&keep).unwrap();
        std::fs::create_dir_all(&drop_).unwrap();
        prune(&tmp, now_secs());
        assert!(keep.is_dir(), "non-date directory must never be pruned");
        assert!(!drop_.exists(), "expired date directory should be pruned");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn log_root_defaults_on_and_honors_the_off_switch() {
        // Unset => logging is ON, under ~/.autocode/logs. This default is the point of the module.
        assert_eq!(
            log_root_from("", Some("/home/u")),
            Some(PathBuf::from("/home/u/.autocode/logs"))
        );
        for off in ["off", "OFF", "0", "none", "false", " off "] {
            assert!(log_root_from(off, Some("/home/u")).is_none(), "{off} should disable logging");
        }
        assert_eq!(log_root_from("/var/log/ac", Some("/home/u")), Some(PathBuf::from("/var/log/ac")));
        // No HOME and no explicit dir: nowhere safe to write, so stay quiet rather than guess.
        assert_eq!(log_root_from("", None), None);
    }
}
