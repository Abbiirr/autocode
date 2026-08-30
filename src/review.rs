//! Maker/checker resolution for staged reviews (VC-AC-7): a destructive command —
//! `git push`, `git commit`, `rm` — can never be approved by the same identity that
//! proposed it. Every approval of a staged effect routes through [`resolve`], which is
//! the only place a `ReviewTransition` to `Accepted`/`Rejected` is emitted, so the
//! invariant cannot be bypassed by a different call site.

use auto_events::EmitCtx;
use auto_events::event::{
    ApproverId, Decision, EffectId, ErrorScope, Event, ReviewId, ReviewState,
};
use auto_session::Session;
use ulid::Ulid;

/// Commands whose approval requires a checker distinct from the maker. Covers the direct
/// spawn form, path-prefixed programs (`/bin/rm`), and the `sh|bash -c "…"` wrapper a model
/// reaches for when the direct form is refused.
///
/// The classification deliberately OVER-approximates: a security gate's safe failure mode is
/// "require a checker when unsure", never "wave it through". So any `git` invocation carrying
/// a `push`/`commit` token counts, without trying to out-parse git's flag grammar.
pub fn is_destructive(program: &str, args: &[String]) -> bool {
    match basename(program) {
        "rm" | "shred" => true,
        "git" => git_is_destructive(args),
        "sh" | "bash" | "zsh" | "dash" | "ksh" => args.iter().any(|a| shell_has_destructive(a)),
        _ => false,
    }
}

/// The program's final path component, so `/usr/bin/rm` and `rm` classify identically.
fn basename(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

/// Conservative: any bare `push`/`commit` token in a git invocation requires a checker. This
/// catches `git -c user.email=x push` (the flag-value bypass) at the cost of also flagging the
/// rare `git log --grep push` — a checker prompt, never a silent allow.
fn git_is_destructive(args: &[String]) -> bool {
    args.iter().any(|a| a == "push" || a == "commit")
}

/// Scan a `-c` shell script conservatively: separators (`;` `&` `|` `(` `)` newline) are
/// normalized to spaces so `echo hi; rm -rf x` and `a&&rm b` both surface `rm` as its own
/// token; quotes are stripped so the shell's own `r""m`/`g""it` collapse is matched; and a
/// path-prefixed `rm`/`git` is matched by basename.
///
/// ponytail: token-text heuristic, not a real shell parser — it cannot see through `$IFS`
/// tricks, `eval`, base64-decoded commands, or `${x}` expansion. Ceiling accepted because on
/// the IDE path the human is always the distinct checker; upgrade to a real lexer only if an
/// agent-approves-agent (subagent checker) mode ships.
fn shell_has_destructive(script: &str) -> bool {
    let norm: String = script
        .chars()
        .map(|c| match c {
            ';' | '&' | '|' | '(' | ')' | '\n' | '`' => ' ',
            '"' | '\'' => '\0', // drop quotes so r""m -> rm
            other => other,
        })
        .collect();
    let mut saw_git = false;
    for raw in norm.split_whitespace() {
        let tok: String = raw.chars().filter(|c| *c != '\0').collect();
        match basename(&tok) {
            "rm" | "shred" => return true,
            "git" => saw_git = true,
            "push" | "commit" if saw_git => return true,
            _ => {}
        }
    }
    false
}

/// Why a resolution was refused (folded back to the caller as an observation, never a panic).
#[derive(Debug, PartialEq, Eq)]
pub enum ResolveError {
    /// VC-AC-7: the checker is the maker and the command is destructive.
    SelfApproval,
}

/// Resolve a staged review. Enforces maker≠checker for destructive commands, then emits
/// the `ApprovalDecision` + `ReviewTransition` pair on the hash-chained log. Refusal is
/// itself an event (`self_approval_refused`) so the audit trail shows the attempt.
pub fn resolve(
    session: &Session,
    review_id: Ulid,
    effect_id: EffectId,
    program: &str,
    args: &[String],
    maker: &ApproverId,
    checker: &ApproverId,
    decision: Decision,
) -> Result<Decision, ResolveError> {
    if decision == Decision::Approved && is_destructive(program, args) && checker == maker {
        let _ = session.append(
            Event::Error {
                scope: ErrorScope::Policy,
                code: "self_approval_refused".into(),
                message: format!(
                    "VC-AC-7: `{program}` is destructive; maker `{}` cannot approve its own proposal",
                    maker.0
                ),
            },
            &EmitCtx::default(),
        );
        return Err(ResolveError::SelfApproval);
    }
    let _ = session.append(
        Event::ApprovalDecision {
            review_id: ReviewId(review_id),
            effect_id,
            decision: decision.clone(),
            approver: checker.clone(),
        },
        &EmitCtx::default(),
    );
    let to = match decision {
        Decision::Approved => ReviewState::Accepted,
        Decision::Rejected => ReviewState::Rejected,
        Decision::Deferred => ReviewState::Staged,
    };
    let _ = session.append(Event::ReviewTransition { review_id, to }, &EmitCtx::default());
    Ok(decision)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn destructive_classification() {
        assert!(is_destructive("rm", &s(&["-rf", "src"])));
        assert!(is_destructive("/bin/rm", &s(&["-rf", "src"])));
        assert!(is_destructive("git", &s(&["push", "origin", "main"])));
        assert!(is_destructive("git", &s(&["commit", "-m", "x"])));
        assert!(is_destructive("git", &s(&["-C", "/ws", "push"])));
        assert!(is_destructive("bash", &s(&["-c", "git push origin main"])));
        assert!(is_destructive("bash", &s(&["-c", "rm -rf /ws"])));
        assert!(is_destructive("sh", &s(&["-c", "true && rm x"])));
        // Bypasses the review found — all must now classify as destructive:
        assert!(is_destructive("git", &s(&["-c", "user.email=x", "push"])), "git -c flag-value bypass");
        assert!(is_destructive("sh", &s(&["-c", "echo done; rm -rf .git"])), "glued-separator rm bypass");
        assert!(is_destructive("bash", &s(&["-c", "git -C /ws push"])), "wrapped git -C push bypass");
        assert!(is_destructive("/usr/bin/git", &s(&["push"])), "path-prefixed git");
        assert!(is_destructive("sh", &s(&["-c", "a&&/bin/rm b"])), "path-prefixed rm in wrapper");
        assert!(is_destructive("sh", &s(&["-c", "r\"\"m -rf x"])), "quote-collapse rm bypass");
        assert!(is_destructive("bash", &s(&["-c", "g\"\"it push"])), "quote-collapse git push bypass");
        // Non-destructive stays non-destructive:
        assert!(!is_destructive("git", &s(&["status"])));
        assert!(!is_destructive("git", &s(&["diff", "--stat"])));
        assert!(!is_destructive("cargo", &s(&["test"])));
        assert!(!is_destructive("bash", &s(&["-c", "echo rmdir"])));
        assert!(!is_destructive("python3", &s(&["-m", "pytest"])));
    }
}
