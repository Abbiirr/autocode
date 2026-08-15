//! Slash commands (SK1). A single dispatcher turns a `/command …` input into either a
//! harness action to print, or a run directive (optionally augmented by a skill and pinned to
//! read-only). Works headless and identically under the TUI.

use crate::skills::{self, Skill};

pub enum Slash {
    /// Run the agent with an optional extra system instruction, optionally read-only.
    Run {
        system_add: Option<String>,
        task: String,
        read_only: bool,
    },
    /// Print this text and exit (help / listings / config).
    Print(String),
}

pub fn dispatch(input: &str, skills: &[Skill], cfg_summary: &str) -> Slash {
    let trimmed = input.trim();
    if !trimmed.starts_with('/') {
        return Slash::Run {
            system_add: None,
            task: input.to_string(),
            read_only: false,
        };
    }
    let (cmd, rest) = match trimmed.split_once(char::is_whitespace) {
        Some((c, r)) => (c, r.trim().to_string()),
        None => (trimmed, String::new()),
    };
    match cmd {
        "/help" => Slash::Print(help(skills)),
        "/skills" => Slash::Print(list_skills(skills)),
        "/config" => Slash::Print(cfg_summary.to_string()),
        name => {
            let skill_name = name.trim_start_matches('/');
            if let Some(sk) = skills::get(skills, skill_name) {
                let task = if rest.is_empty() {
                    sk.description.clone()
                } else {
                    rest
                };
                Slash::Run {
                    system_add: Some(sk.body.clone()),
                    task,
                    read_only: sk.read_only,
                }
            } else {
                Slash::Print(format!(
                    "unknown command `{name}`. Try /help. Known skills: {}",
                    skills
                        .iter()
                        .map(|s| s.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            }
        }
    }
}

fn help(skills: &[Skill]) -> String {
    let mut s = String::from(
        "autocode slash commands:\n\
         /help                 this help\n\
         /skills               list available skills\n\
         /config               show resolved config + config_version\n\
         /plan <task>          read-only: produce a plan before editing\n\
         /review <target>      read-only: review code for bugs\n\
         /agent <kind> <task> run a child-session subagent (TUI)\n\
         /wake <delay> <task> run once when the TUI is idle\n\
         /loop <delay> <task> repeat while the TUI stays open\n\
         /tasks               list/cancel wake jobs (TUI)\n\
         /stations            list TUI station mailboxes\n\
         /send <name> <text>  message another TUI station\n\
         /inbox               show durable station messages\n\
         /computer            approve/deny/stop Windows control (TUI)\n\
         /<skill> <task>       run a skill (see /skills)\n\
         <task>                run the coding agent on a task\n\n\
         skills:\n",
    );
    for sk in skills {
        s.push_str(&format!("  /{:<12} {}\n", sk.name, sk.description));
    }
    s
}

fn list_skills(skills: &[Skill]) -> String {
    let mut s = String::from("skills (built-in + .autocode/skills):\n");
    for sk in skills {
        s.push_str(&format!(
            "  {:<12} [{}] {}\n",
            sk.name,
            if sk.read_only { "read-only" } else { "write" },
            sk.description
        ));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_task_runs() {
        let sk = skills::builtin_skills();
        match dispatch("fix the bug", &sk, "") {
            Slash::Run {
                read_only, task, ..
            } => {
                assert!(!read_only);
                assert_eq!(task, "fix the bug");
            }
            _ => panic!(),
        }
    }

    #[test]
    fn plan_is_read_only_with_skill_body() {
        let sk = skills::builtin_skills();
        match dispatch("/plan add a feature", &sk, "") {
            Slash::Run {
                read_only,
                system_add,
                task,
            } => {
                assert!(read_only);
                assert!(system_add.unwrap().contains("PLAN MODE"));
                assert_eq!(task, "add a feature");
            }
            _ => panic!(),
        }
    }

    #[test]
    fn help_prints() {
        let sk = skills::builtin_skills();
        assert!(matches!(dispatch("/help", &sk, ""), Slash::Print(_)));
    }
}
