//! A 20-line argv parser. ponytail: the CLI needs `cmd --flag value positional` and nothing
//! more — a clap derive tree would be more code than this, not less.

use std::collections::HashMap;

pub struct Args {
    pub cmd: Option<String>,
    pub flags: HashMap<String, String>,
    pub positional: Vec<String>,
}

impl Args {
    pub fn parse(argv: Vec<String>) -> Self {
        let mut it = argv.into_iter();
        let cmd = it.next();
        let rest: Vec<String> = it.collect();
        let mut flags = HashMap::new();
        let mut positional = Vec::new();
        let mut i = 0;
        while i < rest.len() {
            if let Some(k) = rest[i].strip_prefix("--") {
                let v = rest.get(i + 1).cloned().unwrap_or_default();
                flags.insert(k.to_string(), v);
                i += 2;
            } else {
                positional.push(rest[i].clone());
                i += 1;
            }
        }
        Args {
            cmd,
            flags,
            positional,
        }
    }

    pub fn get(&self, k: &str) -> Option<String> {
        self.flags.get(k).cloned()
    }
}
