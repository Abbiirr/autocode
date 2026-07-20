# 08 — AUTOCODE Build Bootstrap (day one)

How to actually start building autocode. Assumes the `auto` kernel has reached **M4** (kernel done, verified). If the kernel isn't done yet, build it first (kernel package) — autocode cannot exist without it.

## 0. Prerequisites
- The `auto` kernel at M4: engine + public trait crates (`auto-ext`, `auto-tool`, `auto-provider`, `auto-context`, `auto-policy`, `auto-effect`, `auto-events`) published in the workspace; headless `auto --json` and MCP-server mode working; three profiles enforcing bands; sandbox adapters (bwrap/landlock) live.
- Rust stable (workspace toolchain), `bubblewrap` on PATH, language servers for target languages (rust-analyzer/pyright/tsserver/gopls) for the LSP tools, `cargo-nextest`.
- A local model runtime (Ollama or llama.cpp-server) for the small-local-model track, plus optionally a cloud provider key.

## 1. Where autocode lives
In the monorepo: `extensions/autocode/` — its own crate, depending ONLY on the kernel public trait crates + `auto-ext`. Never on `auto-core`. CI check (`cargo tree`) enforces this from commit one.

```
extensions/autocode/
├─ Cargo.toml            # deps: auto-ext, auto-tool, auto-provider, auto-context, auto-policy, auto-effect, auto-events + tree-sitter, lsp client, git2/gix
├─ manifest.toml         # the audited claim sheet (SPEC-05): every tool's effect/risk/scope
├─ src/
│  ├─ tools/             # the 51-tool surface, grouped (files/search/lsp/lint/run/git/session)
│  ├─ compilers/         # edit-cr → hunk, command-plan → card, repo-op → card (grammars owned here)
│  ├─ context/           # repo_map, agents_memory, working_set, todo providers
│  ├─ review/            # hunk / command-card / egress-card / repo-card renderers
│  ├─ roles/             # architect/editor split, subagent definitions
│  ├─ prompts/           # coding system prompts, verification profiles
│  ├─ slash/             # coding slash commands
│  └─ lib.rs             # Extension impl wiring it all together
└─ tests/                # VC-AC suite (reuses kernel conformance harness)
```

## 2. Build order = milestones AC0→AC5 (doc 06), each gated by its VC-AC criteria
- **AC0** skeleton: manifest parses, `Extension` registers, one read-only tool runs through the kernel loop with full trace. Prove `cargo tree` shows no auto-core dep.
- **AC1** read & search (all read-only, L1/L2): file reads, grep, semantic_search, LSP read tools, tree-sitter, repo map, AGENTS memory. Small-model-friendly by design (0-token deterministic layer).
- **AC2** edit pipeline: `autocode.edit.v1` grammar + hunk compiler (read-before-edit, uniqueness, stale-hunk) + staged-hunk review + Plan-Execute-Verify loop.
- **AC3** command/git/sessions: command compiler + cards, git tools, maker/checker, combined restore points, config precedence, model aliases.
- **AC4** roles/subagents/TUI polish: architect/editor split, subagents (profile ≤ parent), full TUI interaction set, hooks.
- **AC5** interop/benchmarking: MCP-serve, external-MCP consume, headless exec, harbor adapter → run TB2.1 + SWE subset locally, produce the harness-lift number.

Do not start a milestone with the previous VC-AC gate red.

## 3. Working agreements
- **Zero kernel changes.** The acceptance test for the whole boundary. If autocode needs a kernel capability, open a `spec-amend:` PR against the kernel — never a private hole. (VC-AC-1 is this check.)
- **Declare every effect.** Every tool's effects go in `manifest.toml`; the kernel refuses undeclared effects at emission. No exceptions.
- **VC-driven PRs.** A feature PR names its FR-AC id and lands its VC-AC test in the same PR.
- **Small-model first.** Test every feature against a ~14B local model, not just a frontier model. If it only works with a frontier model, it's not done (the pillar in the capstone).
- **Deterministic-first.** Always add the L1/L2 (tree-sitter/LSP/grep) path before reaching for a model call.
- **Grammars stay in autocode.** The kernel must never see a hunk/diff/command grammar (P1). Keep them in `src/compilers/`.

## 4. First session prompt for the build agent
"Read INDEX.md, then 07-KERNEL-API-CONTRACT.md, then 00-AUTOCODE-OVERVIEW.md and 02-AUTOCODE-ARCHITECTURE.md. Scaffold `extensions/autocode/` per 08 §1, wire the Extension trait + manifest with one read-only `list_files` tool declaring `fs.read`/`read-only`, and prove AC0: it registers, runs through the kernel loop with a full trace, and `cargo tree` shows no auto-core dependency. Stop at the AC0 gate."
