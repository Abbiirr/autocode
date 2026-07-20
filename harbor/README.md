# Harbor adapter for autocode (VC-AC-15)

VC-AC-15 requires running `autocode` end-to-end on a Terminal-Bench subset
through the [Harbor](https://harborframework.com) benchmark framework, plus a
minimal-baseline comparison on the same tasks/model ("harness lift"). The
verifier signal is Harbor's own reward file (`verifier/reward.txt`), never the
model's self-assessment.

## Files

- `autocode_agent.py` — Harbor custom agent (`--agent-import-path
  autocode_agent:AutocodeAgent`). Design:
  1. `setup()` bundles `target/release/autocode` with the build host's glibc
     runtime (loader + libc/libm/libgcc) and uploads it to `/opt/autocode-rt`
     in the task container — task images ship glibc 2.36, the binary needs
     2.39, so it is always run through the bundled loader.
  2. `run()` resolves the container's default gateway IP from
     `/proc/net/route` (the LiteLLM gateway binds 0.0.0.0:4000 on the host, so
     the compose network's gateway always reaches it), exports
     `LITELLM_BASE_URL`/`LITELLM_MASTER_KEY`, and executes
     `autocode run --workspace /app --model <m> --rounds <n> "<instruction>"`
     (falls back to `/work` when the task has no `/app`).
  3. Output is teed to `/logs/agent/autocode.txt` (mounted into the trial
     dir); token counts are parsed from autocode's final report line into the
     Harbor `AgentContext`.
  - Inside the container autocode's landlock sandbox is unavailable and
    degrades to `guarantees: REDUCED`; the container itself is the isolation
    boundary for benchmark runs.
- `run-tb-subset.sh` — reruns both jobs (autocode + baseline) on the subset.
- `collect_results.py` — aggregates the two Harbor job dirs into
  `../bench-results/harbor-tb21.json` and prints the lift table.

## Rerun

```sh
export LITELLM_MASTER_KEY=...   # gateway on host at 0.0.0.0:4000
cargo build --release           # repo root
./harbor/run-tb-subset.sh /path/to/jobs
python3 harbor/collect_results.py /path/to/jobs bench-results/harbor-tb21.json
```

Single-task smoke test:

```sh
PYTHONPATH=harbor harbor run --agent-import-path autocode_agent:AutocodeAgent \
  -m fast -d terminal-bench@2.0 -i fix-git -o /tmp/jobs
```

## Dataset / model caveats (plain statement)

- **Terminal-Bench 2.1 was not runnable**: the Harbor registry has no
  `terminal-bench@2.1` (nor 2.1.0/2.2/3.0 under any obvious name); only
  `terminal-bench@2.0` (89 tasks, source repo `laude-institute/terminal-bench-2`)
  downloads. Results are on **terminal-bench@2.0**, not 2.1. The results file
  keeps the `harbor-tb21.json` name required by the milestone but says so in
  `meta.dataset`.
- **Model**: the preferred gateway group `terminal_bench` responds to plain
  chat but its OpenRouter deployment 404s on tool-use requests (~3/4 probes
  failed: "No endpoints found that support tool use"), and both agents need
  native tool calling. Per the fallback rule, both agents use the `fast`
  gateway group — the same model for both, so the comparison stays controlled.
- **Subset rule (deterministic)**: all 4 tasks tagged `easy`
  (cobol-modernization, fix-git, overfull-hbox, prove-plus-comm) + the first 2
  `medium` tasks alphabetically (adaptive-rejection-sampler,
  break-filter-js-from-html). `--n-attempts 1`.
- **Baseline**: `mini-swe-agent` (Harbor built-in) with
  `OPENAI_API_BASE=http://172.17.0.1:4000` (docker host address) and
  `OPENAI_API_KEY=$LITELLM_MASTER_KEY`.

## Measured lift (run of 2026-07-07)

| task                       | autocode | mini-swe-agent |
|----------------------------|---------:|---------------:|
| adaptive-rejection-sampler |      0.0 |            0.0 |
| break-filter-js-from-html  |      0.0 |            0.0 |
| cobol-modernization        |      1.0 |            0.0 |
| fix-git                    |      0.0 |            1.0 |
| overfull-hbox              |      0.0 |            0.0 |
| prove-plus-comm            |      0.0 |            1.0 |
| **mean**                   | **0.167**|      **0.333** |

Measured lift on this run: **-0.167** (autocode 1/6, baseline 2/6). Reported
as-is — the harness does not currently beat the minimal baseline on this
subset with this model. Interpretation caveats:

- n=6 tasks x 1 attempt: a single task flip is 0.167, so this is far below
  statistical resolution.
- The `fast` gateway group has an aggressive 12 s server-side timeout; under
  3-way trial concurrency autocode's first request in several trials burned
  its retry budget on 408s before recovering.
- autocode used far less wall time (median ~220 s vs ~550 s) and far fewer
  tokens per trial; it terminates early where mini-swe-agent keeps looping.
- On fix-git autocode explained what to do instead of doing it; on
  prove-plus-comm it stalled asking for `list_files` output — both
  small-model prompting weaknesses in autocode's loop, useful VC-AC-15
  signal for AC-next work.

Per-task numbers (reward, pass, wall_s) live in
`../bench-results/harbor-tb21.json`; the raw Harbor job directories (agent
logs, verifier stdout, `reward.txt` files — the deterministic evidence
behind every number above) are archived in `../bench-results/harbor-jobs/`.
