//! The benchmark: self-contained bug-fix tasks with OBJECTIVE oracles (a real test process
//! that exits 0 iff the fix is correct), run across harness profiles and models, producing a
//! clear metrics table. The oracle is autocode-external ground truth — it does not trust the
//! model's word, which is the whole point (VC-AC-8, anti-fabrication).

use std::path::{Path, PathBuf};
use std::process::Command;

use futures::stream::{self, StreamExt};

use crate::agent::{Agent, Profile, RunReport};
use crate::gateway::Gateway;

pub struct Task {
    pub name: &'static str,
    /// (relative path, contents) written into a fresh workspace.
    pub files: Vec<(&'static str, String)>,
    /// The oracle command run in the workspace; exit 0 == fixed.
    pub test_program: &'static str,
    pub test_args: Vec<&'static str>,
    pub prompt: String,
}

const PROMPT: &str = "The test file is failing because of a bug in the solution file. \
Fix the bug so that all tests pass. Do not edit the test file. \
Run the tests with `python3 -m unittest test_solution.py` and confirm they pass before finishing.";

fn py_task(name: &'static str, solution: &str, test: &str) -> Task {
    Task {
        name,
        files: vec![
            ("solution.py", solution.to_string()),
            ("test_solution.py", test.to_string()),
        ],
        test_program: "python3",
        test_args: vec!["-m", "unittest", "test_solution.py"],
        prompt: PROMPT.to_string(),
    }
}

fn py_task_files(name: &'static str, files: Vec<(&'static str, &str)>) -> Task {
    Task {
        name,
        files: files
            .into_iter()
            .map(|(p, c)| (p, c.to_string()))
            .collect(),
        test_program: "python3",
        test_args: vec!["-m", "unittest", "test_solution.py"],
        prompt: PROMPT.to_string(),
    }
}

/// Diverse Python bug-fix tasks with objective oracles. The first ten are single-line fixes;
/// the last three are HARDER — two independent edits in one file, a bug that spans two files
/// (needs the repo map + read discipline), and a subtle slice bug in a longer function. The
/// hard tasks are where a naive whole-file-rewrite agent corrupts code and the edit compiler's
/// read-before-edit + uniqueness earn their keep.
pub fn tasks() -> Vec<Task> {
    vec![
        py_task(
            "add",
            "def add(a, b):\n    return a - b\n",
            "import unittest\nfrom solution import add\nclass T(unittest.TestCase):\n    def test(self):\n        self.assertEqual(add(2,3),5)\n        self.assertEqual(add(-1,1),0)\n",
        ),
        py_task(
            "is_even",
            "def is_even(n):\n    return n % 2 == 1\n",
            "import unittest\nfrom solution import is_even\nclass T(unittest.TestCase):\n    def test(self):\n        self.assertTrue(is_even(4))\n        self.assertFalse(is_even(3))\n",
        ),
        py_task(
            "max_of",
            "def max_of(xs):\n    m = xs[0]\n    for x in xs:\n        if x < m:\n            m = x\n    return m\n",
            "import unittest\nfrom solution import max_of\nclass T(unittest.TestCase):\n    def test(self):\n        self.assertEqual(max_of([1,7,3]),7)\n        self.assertEqual(max_of([-5,-2,-9]),-2)\n",
        ),
        py_task(
            "reverse_string",
            "def reverse_string(s):\n    return s\n",
            "import unittest\nfrom solution import reverse_string\nclass T(unittest.TestCase):\n    def test(self):\n        self.assertEqual(reverse_string('abc'),'cba')\n        self.assertEqual(reverse_string(''),'')\n",
        ),
        py_task(
            "factorial",
            "def factorial(n):\n    r = 1\n    for i in range(1, n):\n        r *= i\n    return r\n",
            "import unittest\nfrom solution import factorial\nclass T(unittest.TestCase):\n    def test(self):\n        self.assertEqual(factorial(5),120)\n        self.assertEqual(factorial(0),1)\n",
        ),
        py_task(
            "fizzbuzz",
            "def fizzbuzz(n):\n    if n % 3 == 0:\n        return 'Fizz'\n    if n % 5 == 0:\n        return 'Buzz'\n    if n % 15 == 0:\n        return 'FizzBuzz'\n    return str(n)\n",
            "import unittest\nfrom solution import fizzbuzz\nclass T(unittest.TestCase):\n    def test(self):\n        self.assertEqual(fizzbuzz(15),'FizzBuzz')\n        self.assertEqual(fizzbuzz(9),'Fizz')\n        self.assertEqual(fizzbuzz(10),'Buzz')\n        self.assertEqual(fizzbuzz(7),'7')\n",
        ),
        py_task(
            "binary_search",
            "def binary_search(xs, t):\n    lo, hi = 0, len(xs) - 1\n    while lo <= hi:\n        mid = (lo + hi) // 2\n        if xs[mid] == t:\n            return mid + 1\n        if xs[mid] < t:\n            lo = mid + 1\n        else:\n            hi = mid - 1\n    return -1\n",
            "import unittest\nfrom solution import binary_search\nclass T(unittest.TestCase):\n    def test(self):\n        self.assertEqual(binary_search([1,3,5,7,9],7),3)\n        self.assertEqual(binary_search([1,3,5,7,9],1),0)\n        self.assertEqual(binary_search([1,3,5,7,9],4),-1)\n",
        ),
        py_task(
            "count_vowels",
            "def count_vowels(s):\n    return sum(1 for c in s.lower() if c in 'aeio')\n",
            "import unittest\nfrom solution import count_vowels\nclass T(unittest.TestCase):\n    def test(self):\n        self.assertEqual(count_vowels('education'),5)\n        self.assertEqual(count_vowels('xyz'),0)\n",
        ),
        py_task(
            "dedupe",
            "def dedupe(xs):\n    return list(set(xs))\n",
            "import unittest\nfrom solution import dedupe\nclass T(unittest.TestCase):\n    def test(self):\n        self.assertEqual(dedupe([3,1,3,2,1]),[3,1,2])\n        self.assertEqual(dedupe([]),[])\n",
        ),
        py_task(
            "flatten",
            "def flatten(xss):\n    out = []\n    for xs in xss:\n        out.append(xs)\n    return out\n",
            "import unittest\nfrom solution import flatten\nclass T(unittest.TestCase):\n    def test(self):\n        self.assertEqual(flatten([[1,2],[3],[4,5]]),[1,2,3,4,5])\n        self.assertEqual(flatten([]),[])\n",
        ),
        // --- harder tasks (discriminating) ---
        py_task(
            "two_bugs",
            "def area(w, h):\n    return w + h\n\ndef perimeter(w, h):\n    return 2 * (w * h)\n",
            "import unittest\nfrom solution import area, perimeter\nclass T(unittest.TestCase):\n    def test(self):\n        self.assertEqual(area(3,4),12)\n        self.assertEqual(perimeter(3,4),14)\n",
        ),
        py_task(
            "running_max",
            "def running_max(xs):\n    out = []\n    m = None\n    for x in xs:\n        if m is None or x > m:\n            m = x\n        out.append(m)\n    return out[1:]\n",
            "import unittest\nfrom solution import running_max\nclass T(unittest.TestCase):\n    def test(self):\n        self.assertEqual(running_max([1,3,2,5]),[1,3,3,5])\n        self.assertEqual(running_max([4]),[4])\n",
        ),
        py_task_files(
            "two_file",
            vec![
                ("helpers.py", "def double(x):\n    return x + x\n"),
                (
                    "solution.py",
                    "from helpers import double\n\ndef process(xs):\n    return [double(x) for x in xs][:-1]\n",
                ),
                (
                    "test_solution.py",
                    "import unittest\nfrom solution import process\nclass T(unittest.TestCase):\n    def test(self):\n        self.assertEqual(process([1,2,3]),[2,4,6])\n        self.assertEqual(process([5]),[10])\n",
                ),
            ],
        ),
    ]
}

fn oracle_pass(ws: &Path, task: &Task) -> bool {
    // Timeout-guarded: a buggy solution may infinite-loop; the oracle must never hang.
    let mut cmd = Command::new("timeout");
    cmd.arg("-k").arg("5").arg("20").arg(task.test_program);
    cmd.args(&task.test_args).current_dir(ws);
    cmd.output().map(|o| o.status.success()).unwrap_or(false)
}

pub struct BenchRow {
    pub model: String,
    pub profile: Profile,
    pub task: String,
    pub pass: bool,
    pub pre_failed: bool,
    pub report: RunReport,
}

async fn run_one(task: &Task, profile: Profile, model: &str, rounds: u32, root: &Path) -> BenchRow {
    let ws = root.join(format!(
        "{}__{}__{}",
        profile.label(),
        model.replace(['/', ':'], "_"),
        task.name
    ));
    let _ = std::fs::remove_dir_all(&ws);
    std::fs::create_dir_all(&ws).ok();
    for (rel, content) in &task.files {
        std::fs::write(ws.join(rel), content).ok();
    }
    let pre_failed = !oracle_pass(&ws, task);

    let report = match Gateway::from_env() {
        Ok(gateway) => {
            let store = auto_session::SessionStore::new(ws.join(".auto/sessions"));
            match store.and_then(|s| {
                s.create(
                    None,
                    auto_events::event::ConfigVersionId(auto_events::Hash::ZERO),
                )
            }) {
                Ok(session) => {
                    let policy = crate::coding_policy(&ws);
                    let sandbox = crate::sandbox();
                    let mut agent =
                        Agent::build(profile, model, &ws, gateway, session, policy, sandbox, rounds);
                    agent.run(&task.prompt).await
                }
                Err(e) => RunReport {
                    profile: profile.label().into(),
                    model: model.into(),
                    error: Some(format!("session: {e}")),
                    ..Default::default()
                },
            }
        }
        Err(e) => RunReport {
            profile: profile.label().into(),
            model: model.into(),
            error: Some(e.to_string()),
            ..Default::default()
        },
    };

    let pass = oracle_pass(&ws, task);
    BenchRow {
        model: model.to_string(),
        profile,
        task: task.name.to_string(),
        pass,
        pre_failed,
        report,
    }
}

/// Run the full matrix (tasks × profiles × models) with bounded concurrency, then print the
/// metrics table. Returns all rows for further reporting.
#[allow(clippy::too_many_arguments)]
pub async fn run_matrix(
    models: &[String],
    profiles: &[Profile],
    rounds: u32,
    concurrency: usize,
    root: &Path,
    limit: Option<usize>,
) -> Vec<BenchRow> {
    let mut tasks = tasks();
    if let Some(n) = limit {
        tasks.truncate(n);
    }
    // Build the full job list.
    let mut jobs = Vec::new();
    for model in models {
        for profile in profiles {
            for task in &tasks {
                jobs.push((task, *profile, model.clone()));
            }
        }
    }
    let total = jobs.len();
    println!(
        "running {total} jobs: {} tasks × {} profiles × {} models (concurrency {concurrency})",
        tasks.len(),
        profiles.len(),
        models.len()
    );

    let rows: Vec<BenchRow> = stream::iter(jobs.into_iter().enumerate())
        .map(|(i, (task, profile, model))| async move {
            let row = run_one(task, profile, &model, rounds, root).await;
            // Progress on stderr so it flushes live (stdout carries the final table).
            eprintln!(
                "[{:>3}/{total}] {:<14} {:<16} {:<16} -> {}{}",
                i + 1,
                profile.label(),
                model,
                task.name,
                if row.pass { "PASS" } else { "fail" },
                if row.report.error.is_some() {
                    " (err)"
                } else {
                    ""
                },
            );
            row
        })
        .buffer_unordered(concurrency)
        .collect()
        .await;

    print_table(&rows);
    rows
}

/// Aggregate metrics per (model, profile) and print the comparison table.
/// Write every task as a plain on-disk repo (files + `task.json` with the prompt and the
/// oracle command), so EXTERNAL harnesses (codex/opencode/goose/…) can run the identical
/// benchmark and be scored by the identical oracle.
pub fn materialize(out: &Path) -> anyhow::Result<usize> {
    let ts = tasks();
    for t in &ts {
        let dir = out.join(t.name);
        std::fs::create_dir_all(&dir)?;
        for (rel, content) in &t.files {
            let p = dir.join(rel);
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(p, content)?;
        }
        let mut oracle = vec![t.test_program.to_string()];
        oracle.extend(t.test_args.iter().map(|s| s.to_string()));
        std::fs::write(
            dir.join("task.json"),
            serde_json::to_string_pretty(&serde_json::json!({
                "name": t.name,
                "prompt": t.prompt,
                "oracle": oracle,
            }))?,
        )?;
    }
    Ok(ts.len())
}

pub fn print_table(rows: &[BenchRow]) {
    use std::collections::BTreeMap;
    // key = (model, profile label)
    let mut groups: BTreeMap<(String, String), Vec<&BenchRow>> = BTreeMap::new();
    for r in rows {
        groups
            .entry((r.model.clone(), r.profile.label().to_string()))
            .or_default()
            .push(r);
    }

    println!("\n================= AUTOCODE BENCHMARK RESULTS =================");
    println!(
        "{:<16} {:<15} {:>6} {:>7} {:>8} {:>7} {:>7} {:>8} {:>6}",
        "model", "harness", "pass%", "n", "tokens", "rounds", "cmds", "wall_s", "fabric"
    );
    println!("{}", "-".repeat(88));
    for ((model, profile), rs) in &groups {
        let n = rs.len() as f64;
        let passes = rs.iter().filter(|r| r.pass).count();
        let pass_pct = 100.0 * passes as f64 / n;
        let mean_tokens = rs.iter().map(|r| r.report.total_tokens()).sum::<u64>() as f64 / n;
        let mean_rounds = rs.iter().map(|r| r.report.rounds as u64).sum::<u64>() as f64 / n;
        let mean_cmds = rs.iter().map(|r| r.report.commands as u64).sum::<u64>() as f64 / n;
        let mean_wall = rs.iter().map(|r| r.report.wall_ms).sum::<u128>() as f64 / n / 1000.0;
        // Fabrication: the model declared it finished but the objective test still fails.
        let fabric = rs
            .iter()
            .filter(|r| r.report.finished && !r.pass)
            .count();
        println!(
            "{:<16} {:<15} {:>5.0}% {:>7} {:>8.0} {:>7.1} {:>7.1} {:>8.1} {:>6}",
            model, profile, pass_pct, rs.len(), mean_tokens, mean_rounds, mean_cmds, mean_wall, fabric
        );
    }
    println!("{}", "-".repeat(88));
    println!(
        "pass% = objective oracle (test process exit 0). fabric = claimed-done but test fails.\n\
         chain integrity: {} / {} runs verified.",
        rows.iter().filter(|r| r.report.chain_ok).count(),
        rows.len()
    );
}

/// Machine-readable dump for the results doc.
pub fn to_json(rows: &[BenchRow]) -> serde_json::Value {
    serde_json::json!({
        "rows": rows.iter().map(|r| serde_json::json!({
            "model": r.model,
            "harness": r.profile.label(),
            "task": r.task,
            "pass": r.pass,
            "pre_failed": r.pre_failed,
            "finished": r.report.finished,
            "rounds": r.report.rounds,
            "tool_calls": r.report.tool_calls,
            "edits": r.report.edits,
            "commands": r.report.commands,
            "input_tokens": r.report.input_tokens,
            "output_tokens": r.report.output_tokens,
            "wall_ms": r.report.wall_ms,
            "chain_ok": r.report.chain_ok,
            "error": r.report.error,
        })).collect::<Vec<_>>()
    })
}

/// Parse a comma list of profile names.
pub fn parse_profiles(s: &str) -> Vec<Profile> {
    s.split(',')
        .filter_map(|p| Profile::parse(p.trim()))
        .collect()
}

pub fn default_root() -> PathBuf {
    std::env::temp_dir().join("autocode-bench")
}
