# Commit / PR loop design — honoring maker/checker

**Scope:** autocode/`serve`-side design (`IDE/PROTOCOL.md` additions). No kernel spec-amend
required — see §2 for why. Closes `temp-research/system-capabilities.md` gap 1 ("no RPC creates
a git commit or opens a pull request") and the review rail's ceiling noted repeatedly in
`design/UI-SPEC-V3.md` §3.2/§4.2 and `design/DESIGN-DELTA-1635.md`.

## 1. The key question

A human clicking **"Commit staged"** in the IDE and an **agent proposing a repo-op** are not the
same kind of action, and conflating them is the design mistake to avoid:

- **Agent-proposed repo-op** = a *maker* (the agent) proposing an effect a *checker* (the human)
  must approve before it executes — this is exactly maker/checker (VC-AC-7), and the machinery
  for it already exists: `07-KERNEL-API-CONTRACT.md` §4's Compiler pattern names `autocode.repo.v1`
  as an existing grammar autocode owns, which would validate a repo-op Proposal, band it (almost
  certainly `system-mutate`/`irreversible` per `git push`/`git commit`/`rm`'s explicit forced
  maker/checker in the contract's §3), stage it for review, and route it through the existing
  `approval.resolve` flow (maker fixed `"agent"`, checker fixed `"user:ide"`, `-32090
  self_approval_refused` if violated).
- **Human-initiated commit** has **no maker at all**. The human staged the diff, read it in the
  review rail, and is now directly authorizing a git operation with their own hands — there is no
  untrusted proposer whose claim needs checking. Forcing this through the Proposal→Band→Review
  pipeline built for *gating a model's claims* is a category error: `ToolCtx` is described in the
  contract (§4) as "the only way a **tool** touches the world" — a human clicking a button in the
  IDE is not a tool call, so it is architecturally outside what the EffectBroker is for. The
  existing precedent already draws this line: `fs.write` is documented as "human edit — still
  workspace-confined" with **no** approval card, and `agent.approval`'s `human:true` flag exists
  specifically to mark human-originated decisions as distinct from agent-originated ones.

The design below keeps these two paths structurally separate rather than forcing one shape onto
both.

## 2. Options analysis

**(a) serve-side human-gated `git.commit` RPC, explicit human origin, audit-evented.**
A new `IDE/PROTOCOL.md` method, same trust category as `fs.write`/`git.status`/`git.diff`
(workspace-confined shell-out, no kernel involvement, no EffectBroker in the loop because the
caller isn't a Tool). Every call still emits a hash-chained session event (P3, "everything is an
event") so the action is fully audited even though it isn't *approved*. **This does not require
a kernel amendment** — it's the same category of addition as `fs.write` was.

**(b) route through kernel repo-op banding (Proposal→Compiler→Band→Review) even for the
human-click case.** Rejected. There is no maker to check, so routing a direct human action
through the review lifecycle either (i) invents a fictitious maker=checker self-approval that
`-32090` would then need a carve-out to permit — quietly weakening the exact guarantee VC-AC-7
exists to enforce — or (ii) adds a mandatory approval step for an action the human already
performed the review of, manually, in the rail. Neither improves safety; both add latency and
conceptual noise. The Compiler/Band pipeline stays reserved for what it's for: gating claims made
by something the kernel doesn't trust by default (a model).

**(c) defer to external tooling — no `git.commit`/`git.pr_create` RPC at all; the user drops to a
real terminal.** The minimal-surface option: zero new trust decisions, zero new RPCs, and it's
consistent with not reinventing git tooling. But it abandons a UX target the project's own design
docs name explicitly and repeatedly — V3 §3.2 ("Draft PR link — GAP... Needed: a `git.commit` +
`git.pr_create` RPC"), §4.2 ("Commit / open PR → GAP"), and `DESIGN-DELTA-1635.md`'s whole
PR-reviewer-feedback sub-finding (Address/Reply per comment, "Address all with AutoCode") assumes
this loop exists. Filing it as permanently deferred rather than building it means the review rail
never closes its stated ceiling. Worth naming as the fallback if (a) turns out costlier than
expected, but not the recommendation.

## 3. Recommendation: (a), with the agent path continuing to use the existing Compiler pipeline

Two RPCs, both `serve`-side, both human-only-originated, no kernel change:

- **`git.commit`** `{message, files?}` → `{sha}` — commits the working tree (or a file subset)
  on the current branch. Workspace-confined like `fs.write`/`git.diff`. Pulls its default
  message from the existing `commitmsg.generate` (already `[HAVE]`, unchanged) — the human still
  edits/confirms it before commit, so this doesn't turn `commitmsg.generate`'s draft into an
  auto-applied action.
- **`git.pr_create`** `{title?, body?, base?}` → `{url, number}` or a clean "gh not installed"
  disabled state. **`gh` CLI presence detection:** `serve` probes `gh --version` once at startup
  (same pattern as the model-catalog gateway probe in doc 02) and caches the result; when absent,
  the IDE's "Commit staged & open PR" button ships **disabled with an honest reason**, never a
  silently-failing call — the same "0 = omit, don't fake" discipline used throughout this
  project. When present, `serve` shells `gh pr create --base <base> --head <branch>` using the
  session's own `workspace.branch`/`base_ref` (already tracked in `SessionInfo` for worktree-lane
  sessions per `agent.create {isolation:"worktree"}`).

**Per-lane branch → PR flow:** a worktree-lane session already carries `workspace {repo,
worktree_path, branch, base_ref}` (`IDE/PROTOCOL.md`'s `agent.create`). "Commit staged & open PR"
on such a session commits on `branch` and opens a PR against `base_ref` — no new branch-naming
logic needed, it reuses `agent/<profile>/<short-id>` naming already in place. For a non-worktree
(main-lane) session, `git.pr_create` requires the human to have already created/checked-out a
feature branch (`git.commit` refuses to commit directly to a protected default branch — a small,
cheap guard, not a new subsystem).

**Reviewer-feedback loop** (the `prState` lifecycle `null → creating → open` from
`DESIGN-DELTA-1635.md`'s completed-mockup finding): once `prState === "open"`, a `pr.status`
poll RPC (`{}` → `{reviews: [...], comments: [...]}`, backed by `gh pr view --json
reviews,comments`) feeds per-reviewer comment cards. **Address** wires one comment into the
composer as context — never auto-sent, mirrors §4.2's existing draft-comment→compose-prompt
pattern already named `[WIRE]` in V3. **"Address all with AutoCode"** batches every open comment
into one composer prompt. Neither of these needs a new kernel or protocol primitive past
`pr.status` — they terminate in ordinary `chat`/`agent.input` calls once the text is assembled.

**Agent-proposed path stays on the existing machinery.** If an agent's own turn wants to commit
(e.g. "commit and open a PR" as part of a task), that request must be expressed as a Proposal
through the `autocode.repo.v1` grammar, compiled, banded (`system-mutate`/`irreversible`, forced
maker/checker per the contract's §3), staged, and resolved via `approval.resolve` — the same path
`git push`/`rm` already use today. This design doesn't add a shortcut around that; it only fills
in the compiler/grammar work for repo-op proposals specifically, which is a pre-existing (not
new) gap the contract already anticipates by naming the grammar.

## 4. Audit / event trail per option

| Path | Actor recorded | Event | Approval gate |
|---|---|---|---|
| (a) `git.commit`/`git.pr_create`, human-clicked | `human:ide` | `repo_op {op, sha\|pr_number, url?}` hash-chained on the session log | none — human is already the terminal authority, same as `fs.write` |
| Agent-proposed commit (existing Compiler pipeline) | maker `agent`, checker `user:ide` | `review_proposed` → `review_transition` → `repo_op` (Applied) | `approval.resolve`, `-32090` self-approval refused |
| (c) deferred / external tooling | n/a | none inside autocode | n/a — outside the trace boundary entirely, which is exactly why it's the fallback, not the recommendation |

Both live rows keep P3 ("everything is an event") intact; only (c) would leave a gap in the trace
boundary, another reason it's ranked below (a).

## 5. VC tests each shipped piece needs

- **VC-AC-16:** `git.commit`/`git.pr_create` are unreachable from any Tool/agent code path —
  only the human-facing RPC dispatch can invoke them (conformance test mirroring VC-AC-1's
  `cargo tree`-style boundary check, applied to RPC dispatch instead of crate deps).
- **VC-AC-17:** every successful `git.commit`/`git.pr_create` call produces a corresponding
  `repo_op` event on the session's hash chain — no silent git mutation escapes the trace (conf).
- **VC-AC-18:** with `gh` absent, `git.pr_create` and its IDE affordance report a clean disabled
  state, never a fabricated PR URL/number (conf, extends the "0 = omit, don't fake" family used
  in docs 01/02).
- **VC-AC-19:** an agent-proposed commit routed through `autocode.repo.v1` cannot be
  self-approved — reuses VC-AC-7's maker/checker conformance test, extended to the repo-op
  grammar specifically (conf).
