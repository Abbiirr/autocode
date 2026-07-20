"""Aggregate Harbor job results into bench-results/harbor-tb21.json.

Usage: python3 collect_results.py <jobs_dir> <out_json>

Expects two job directories under <jobs_dir>: autocode-tb and baseline-tb
(as produced by run-tb-subset.sh). Emits:
    {agent: {task: {reward, pass, wall_s, error?}}, meta: {...}}
"""

import json
import sys
from datetime import datetime, timezone
from pathlib import Path

JOB_TO_AGENT = {"autocode-tb": "autocode", "baseline-tb": "mini-swe-agent"}


def collect_job(job_dir: Path) -> dict:
    tasks: dict[str, dict] = {}
    for trial_dir in sorted(job_dir.iterdir()):
        result_path = trial_dir / "result.json"
        if not trial_dir.is_dir() or not result_path.exists():
            continue
        r = json.loads(result_path.read_text())
        task = r.get("task_name") or trial_dir.name.split("__")[0]

        reward = None
        verifier = r.get("verifier_result") or {}
        rewards = verifier.get("rewards") or {}
        if "reward" in rewards:
            reward = rewards["reward"]

        wall_s = None
        started, finished = r.get("started_at"), r.get("finished_at")
        if started and finished:
            wall_s = round(
                (
                    datetime.fromisoformat(finished) - datetime.fromisoformat(started)
                ).total_seconds(),
                1,
            )

        entry: dict = {
            "reward": reward,
            "pass": reward == 1.0,
            "wall_s": wall_s,
        }
        exc = r.get("exception_info")
        if exc:
            entry["error"] = exc.get("exception_type")
        tasks[task] = entry
    return tasks


def main() -> None:
    jobs_dir, out_path = Path(sys.argv[1]), Path(sys.argv[2])

    agents = {
        agent: collect_job(jobs_dir / job)
        for job, agent in JOB_TO_AGENT.items()
        if (jobs_dir / job).is_dir()
    }

    subset = sorted({t for tasks in agents.values() for t in tasks})
    out = {
        **agents,
        "meta": {
            "model": "fast (LiteLLM gateway model group; 'terminal_bench' group "
            "rejected tool-use requests via its OpenRouter route, see README)",
            "dataset": "terminal-bench@2.0 (harbor registry; version 2.1 not "
            "published on the registry as of this run — plain fallback, "
            "not TB 2.1)",
            "subset": subset,
            "subset_rule": "all 4 'easy' tasks + first 2 'medium' alphabetically",
            "n_attempts": 1,
            "date": "2026-07-07",
        },
    }
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(out, indent=2) + "\n")
    print(f"wrote {out_path}")

    # Lift table
    tasks = subset
    ac, bl = agents.get("autocode", {}), agents.get("mini-swe-agent", {})
    print(f"\n{'task':<32} {'autocode':>10} {'baseline':>10}")
    for t in tasks:
        a = ac.get(t, {}).get("reward")
        b = bl.get(t, {}).get("reward")
        print(f"{t:<32} {str(a):>10} {str(b):>10}")
    n = len(tasks) or 1
    a_mean = sum(ac.get(t, {}).get("reward") or 0 for t in tasks) / n
    b_mean = sum(bl.get(t, {}).get("reward") or 0 for t in tasks) / n
    print(f"{'MEAN':<32} {a_mean:>10.3f} {b_mean:>10.3f}  lift={a_mean - b_mean:+.3f}")


if __name__ == "__main__":
    main()
