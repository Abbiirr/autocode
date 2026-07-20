//! Skills (feature group D, SK3/SK4/SK5). A skill is a markdown prompt-pack — Anthropic
//! SKILL.md-compatible: optional `---` frontmatter (`name`, `description`) + a body that is
//! injected as an extra system instruction when the skill is invoked. Skills are loaded from
//! the project (`.autocode/skills/*.md`) and global (`~/.autocode/skills/*.md`), plus a
//! curated built-in set. A skill can never bypass policy: it only adds instructions; any
//! command it suggests still goes through the same compiler + banding as everything else.

use std::path::Path;

#[derive(Clone, Debug)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub body: String,
    /// A skill may pin the run to read-only (e.g. plan/review) — never widen it.
    pub read_only: bool,
}

/// Parse a SKILL.md: `--- name: x\ndescription: y ---` frontmatter + body. Tiny key:value
/// frontmatter parser — no YAML dependency for four scalar fields.
pub fn parse_skill(default_name: &str, text: &str) -> Skill {
    let mut name = default_name.to_string();
    let mut description = String::new();
    let mut read_only = false;
    let body;

    if let Some(rest) = text.strip_prefix("---") {
        if let Some(end) = rest.find("\n---") {
            let front = &rest[..end];
            for line in front.lines() {
                if let Some((k, v)) = line.split_once(':') {
                    let (k, v) = (k.trim(), v.trim());
                    match k {
                        "name" => name = v.to_string(),
                        "description" => description = v.to_string(),
                        "read_only" | "read-only" => read_only = v == "true",
                        _ => {}
                    }
                }
            }
            body = rest[end + 4..].trim_start().to_string();
            return Skill {
                name,
                description,
                body,
                read_only,
            };
        }
    }
    // No frontmatter: first non-empty line is the description.
    description = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").to_string();
    Skill {
        name,
        description,
        body: text.trim().to_string(),
        read_only,
    }
}

/// The curated built-in skills (SK5). Auditable, offline, no scripts that bypass policy.
pub fn builtin_skills() -> Vec<Skill> {
    vec![
        Skill {
            name: "plan".into(),
            description: "Read-only: produce a step-by-step plan before touching code.".into(),
            read_only: true,
            body: "You are in PLAN MODE (read-only). Do NOT edit files or run commands that \
                mutate state. Investigate with read_file/grep/list_files, then output a concise, \
                numbered implementation plan: the files to change, the exact change in each, and \
                how you will verify. End with the plan only — no edits."
                .into(),
        },
        Skill {
            name: "review".into(),
            description: "Read-only: review the code for bugs and risks.".into(),
            read_only: true,
            body: "You are a code reviewer (read-only). Inspect the relevant files and report \
                concrete findings: correctness bugs, edge cases, and risks, most severe first, \
                each with file:line and a one-line fix. Do not edit anything."
                .into(),
        },
        Skill {
            name: "test-writer".into(),
            description: "Write focused tests for the described behaviour.".into(),
            read_only: false,
            body: "You write tests. Read the target code, then add focused, deterministic tests \
                that pin the described behaviour and edge cases. Run them and confirm they pass \
                (or fail meaningfully) before finishing."
                .into(),
        },
        Skill {
            name: "fix".into(),
            description: "Fix a failing test with the PEV discipline.".into(),
            read_only: false,
            body: "Locate the single defect that makes the test fail, make the smallest correct \
                edit, and verify by running the tests. Do not modify the tests."
                .into(),
        },
        Skill {
            name: "commit".into(),
            description: "Draft a conventional commit message for the current changes.".into(),
            read_only: true,
            body: "Inspect the working changes (git_diff or read the changed files) and draft a \
                concise Conventional Commits message: a `type(scope): summary` subject plus a \
                short body of what and why. Output the message only."
                .into(),
        },
    ]
}

/// Load skills: built-ins overlaid by global then project markdown skills (later wins).
pub fn load_skills(workspace: &Path) -> Vec<Skill> {
    let mut skills = builtin_skills();
    if let Ok(home) = std::env::var("HOME") {
        load_dir(&Path::new(&home).join(".autocode/skills"), &mut skills);
    }
    load_dir(&workspace.join(".autocode/skills"), &mut skills);
    skills
}

fn load_dir(dir: &Path, skills: &mut Vec<Skill>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for p in entries {
        if p.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let default = p.file_stem().and_then(|s| s.to_str()).unwrap_or("skill");
        if let Ok(text) = std::fs::read_to_string(&p) {
            let skill = parse_skill(default, &text);
            // Later source overrides an earlier skill of the same name.
            skills.retain(|s| s.name != skill.name);
            skills.push(skill);
        }
    }
}

pub fn get<'a>(skills: &'a [Skill], name: &str) -> Option<&'a Skill> {
    skills.iter().find(|s| s.name == name)
}

/// Write the built-in skills to `.autocode/skills/` so users can see and edit them (OOBE).
pub fn init_skills(workspace: &Path) -> std::io::Result<usize> {
    let dir = workspace.join(".autocode/skills");
    std::fs::create_dir_all(&dir)?;
    let mut n = 0;
    for s in builtin_skills() {
        let path = dir.join(format!("{}.md", s.name));
        if !path.exists() {
            let md = format!(
                "---\nname: {}\ndescription: {}\nread_only: {}\n---\n\n{}\n",
                s.name, s.description, s.read_only, s.body
            );
            std::fs::write(path, md)?;
            n += 1;
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_frontmatter_skill() {
        let s = parse_skill(
            "file",
            "---\nname: refactor\ndescription: clean it up\nread_only: true\n---\n\nDo the thing.",
        );
        assert_eq!(s.name, "refactor");
        assert_eq!(s.description, "clean it up");
        assert!(s.read_only);
        assert_eq!(s.body, "Do the thing.");
    }

    #[test]
    fn parses_bare_skill() {
        let s = parse_skill("notes", "Just a prompt body.\nmore");
        assert_eq!(s.name, "notes");
        assert_eq!(s.description, "Just a prompt body.");
        assert!(!s.read_only);
    }

    #[test]
    fn builtins_have_plan_and_review() {
        let b = builtin_skills();
        assert!(get(&b, "plan").unwrap().read_only);
        assert!(get(&b, "review").is_some());
    }
}
