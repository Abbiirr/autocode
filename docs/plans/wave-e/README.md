# Wave E — GAP-backend designs

Design docs for the Wave E items (`TODO.md` §Wave E, `design/UI-SPEC-V3.md`). These are the
backend-blocked surfaces: each must ship as a `spec-amend:` PR and/or a new serve RPC with its own
VC-AC test, per CLAUDE.md ("feature PR = FR-AC id + implementation + its VC-AC test, together").
Until the backend exists the surface stays disabled/empty with a named-RPC tooltip — never faked.

| Doc | Scope | Status |
|---|---|---|
| `01-SPEC-AMEND-PLAN-EVENT.md` | **Kernel** spec-amend: an additive `TaskPlan` event (todo/in-progress/done step states) for the task-step rail — `context_plan` is context-assembly only and must not be overloaded. | Proposal drafted; **awaits the user's upstream decision** before filing. (TODO E4.) |
| `02-SPEC-AMEND-MODEL-METADATA.md` | Per-model context-window / max-output / pricing for the context-% ring. Analysis concludes **no kernel change** — a serve-side `model.catalog` RPC (gateway probe + static fallback + honest omission). | **Shipped** as `model.catalog` (VC-AC-17) + the W1 context ring. (TODO E6.) |
| `03-COMMIT-PR-DESIGN.md` | Human-initiated commit/PR vs agent-proposed repo-op (maker/checker). Human-only `git.commit`/`git.pr_create` serve RPCs + gh-detection + audit trail. | Commit/PR **creation shipped** (VC-AC-16). The **PR-reviewer feedback loop** (Address/Reply/Address-all over gh comment RPCs) is the open remainder. (TODO E1.) |

See `TODO.md` → **OPEN ITEMS** for the live disposition of each.
</content>
