//! Lightweight, durable mailboxes for coordinating multiple autocode TUI sessions.
//!
//! A station is deliberately just an inspectable inbox below `.auto/stations`, with one
//! atomically-published JSON file per message. That avoids cross-process JSONL write interleaving
//! without requiring a daemon or platform-specific file locks. Legacy JSONL inboxes remain
//! readable. Names are validated before they become paths, and polling advances only this
//! process's in-memory cursor: messages remain on disk as an audit trail.

use std::collections::{BTreeSet, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Message {
    pub from: String,
    pub to: String,
    pub text: String,
    pub sent_at_unix: u64,
}

#[derive(Debug)]
pub struct Station {
    root: PathBuf,
    name: String,
    seen: HashSet<String>,
}

impl Station {
    pub fn open(workspace: &Path, name: &str) -> anyhow::Result<Self> {
        validate_name(name)?;
        let root = workspace.join(".auto").join("stations");
        fs::create_dir_all(&root)?;
        let mut station = Self {
            root,
            name: name.to_string(),
            seen: HashSet::new(),
        };
        station.ensure_inbox()?;
        // A newly opened TUI only reports messages that arrive during this sitting. `/inbox`
        // can still inspect the durable history explicitly.
        station.seen = station
            .read_entries()?
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        Ok(station)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn rename(&mut self, name: &str) -> anyhow::Result<()> {
        validate_name(name)?;
        self.name = name.to_string();
        self.ensure_inbox()?;
        self.seen = self.read_entries()?.into_iter().map(|(id, _)| id).collect();
        Ok(())
    }

    pub fn list(&self) -> anyhow::Result<Vec<String>> {
        let mut names = BTreeSet::new();
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("jsonl") {
                if let Some(name) = path.file_stem().and_then(|s| s.to_str()) {
                    names.insert(name.to_string());
                }
            } else if path.is_dir()
                && let Some(dir_name) = path.file_name().and_then(|s| s.to_str())
                && let Some(name) = dir_name.strip_suffix(".inbox")
            {
                names.insert(name.to_string());
            }
        }
        Ok(names.into_iter().collect())
    }

    pub fn send(&self, to: &str, text: &str) -> anyhow::Result<()> {
        validate_name(to)?;
        let text = text.trim();
        anyhow::ensure!(!text.is_empty(), "message cannot be empty");
        let message = Message {
            from: self.name.clone(),
            to: to.to_string(),
            text: text.to_string(),
            sent_at_unix: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        };
        let inbox = self.inbox_dir(to);
        fs::create_dir_all(&inbox)?;
        // One message per file avoids interleaving entirely: independent processes write private
        // temporary files and publish them with an atomic same-directory rename.
        let id = ulid::Ulid::new().to_string();
        let temporary = inbox.join(format!(".{id}.tmp"));
        let published = inbox.join(format!("{id}.json"));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        serde_json::to_writer(&mut file, &message)?;
        file.write_all(b"\n")?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, &published)?;
        Ok(())
    }

    /// Return messages appended since this station was opened or last polled.
    pub fn poll(&mut self) -> anyhow::Result<Vec<Message>> {
        let mut new = Vec::new();
        for (id, message) in self.read_entries()? {
            if self.seen.insert(id) {
                new.push(message);
            }
        }
        Ok(new)
    }

    pub fn read_all(&self) -> anyhow::Result<Vec<Message>> {
        Ok(self
            .read_entries()?
            .into_iter()
            .map(|(_, message)| message)
            .collect())
    }

    fn ensure_inbox(&mut self) -> anyhow::Result<()> {
        fs::create_dir_all(self.inbox_dir(&self.name))?;
        Ok(())
    }

    /// Read legacy JSONL first, then atomically-published message files in filename order.
    fn read_entries(&self) -> anyhow::Result<Vec<(String, Message)>> {
        let mut messages = Vec::new();
        let legacy = self.inbox_path(&self.name);
        if legacy.is_file() {
            let file = OpenOptions::new().read(true).open(legacy)?;
            for (index, line) in BufReader::new(file).lines().enumerate() {
                let line = line?;
                if line.trim().is_empty() {
                    continue;
                }
                messages.push((format!("legacy:{index}"), serde_json::from_str(&line)?));
            }
        }

        let inbox = self.inbox_dir(&self.name);
        if inbox.is_dir() {
            let mut paths: Vec<PathBuf> = fs::read_dir(inbox)?
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .map(|entry| entry.path())
                .filter(|path| path.extension().and_then(|s| s.to_str()) == Some("json"))
                .collect();
            paths.sort();
            for path in paths {
                let id = format!(
                    "file:{}",
                    path.file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                );
                messages.push((id, serde_json::from_slice(&fs::read(path)?)?));
            }
        }
        Ok(messages)
    }

    fn inbox_path(&self, name: &str) -> PathBuf {
        self.root.join(format!("{name}.jsonl"))
    }

    fn inbox_dir(&self, name: &str) -> PathBuf {
        self.root.join(format!("{name}.inbox"))
    }
}

fn validate_name(name: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!name.is_empty(), "station name cannot be empty");
    anyhow::ensure!(name.len() <= 64, "station name is limited to 64 characters");
    anyhow::ensure!(
        name.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
        "station names may contain only letters, numbers, '.', '_' and '-'"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stations_exchange_durable_messages_without_replaying_old_mail() {
        let dir = tempfile::tempdir().unwrap();
        let alpha = Station::open(dir.path(), "alpha").unwrap();
        let mut beta = Station::open(dir.path(), "beta").unwrap();
        alpha.send("beta", "check the parser").unwrap();
        assert_eq!(beta.poll().unwrap()[0].text, "check the parser");
        assert!(
            beta.poll().unwrap().is_empty(),
            "poll advances only the local cursor"
        );
        assert_eq!(beta.read_all().unwrap().len(), 1, "history remains on disk");
    }

    #[test]
    fn station_names_cannot_escape_the_mailbox_directory() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Station::open(dir.path(), "../escape").is_err());
        let alpha = Station::open(dir.path(), "alpha").unwrap();
        assert!(alpha.send("..\\escape", "no").is_err());
    }

    #[test]
    fn concurrent_independent_senders_publish_complete_records() {
        let dir = tempfile::tempdir().unwrap();
        let mut receiver = Station::open(dir.path(), "receiver").unwrap();
        let workspace = dir.path().to_path_buf();
        let threads: Vec<_> = (0..8)
            .map(|worker| {
                let workspace = workspace.clone();
                std::thread::spawn(move || {
                    let sender = Station::open(&workspace, &format!("sender-{worker}")).unwrap();
                    for sequence in 0..50 {
                        sender
                            .send("receiver", &format!("{worker}:{sequence}"))
                            .unwrap();
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }

        let messages = receiver.poll().unwrap();
        assert_eq!(messages.len(), 400);
        assert_eq!(
            messages
                .iter()
                .map(|message| &message.text)
                .collect::<HashSet<_>>()
                .len(),
            400,
            "every concurrent send is complete and delivered exactly once"
        );
        assert!(receiver.poll().unwrap().is_empty());
        assert_eq!(
            receiver.read_all().unwrap().len(),
            400,
            "history remains durable"
        );
    }
}
