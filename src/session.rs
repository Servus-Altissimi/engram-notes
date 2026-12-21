//! What one agent session was shown, and whether its user just talked about memory.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};

use crate::store;

const KEEP: Duration = Duration::from_secs(14 * 24 * 3600);
/// Starts of prompts that a program wrote: task results, other sessions, harness notices.
const AUTOMATIC: [&str; 7] = [
    "<task-notification",
    "<agent-message",
    "<system-reminder",
    "<cross-session",
    "<artifact-",
    "[system notification",
    "another claude session",
];
/// Words that mean the user wants something kept, changed or forgotten.
const ASKS: [&str; 16] = [
    "remember",
    "memorise",
    "memorize",
    "memory",
    "memories",
    "engram",
    "inbox",
    "forget",
    "keep in mind",
    "note to self",
    "from now on",
    "onthoud",
    "onthouden",
    "vergeet",
    "geheugen",
    "voortaan",
];
/// The same words in a question or an aside.
const ASIDES: [&str; 16] = [
    "do you remember",
    "don't remember",
    "dont remember",
    "can't remember",
    "cant remember",
    "remember when",
    "as i remember",
    "if i remember",
    "i remember",
    "forget it",
    "forget that",
    "weet je nog",
    "vergeet het",
    "out of memory",
    "memory usage",
    "memory leak",
];

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct State {
    pub shown: Vec<String>,
    /// The user's latest message asked for a change to memory.
    pub asked: bool,
}

#[derive(Clone, Debug)]
pub struct Session {
    path: PathBuf,
}

impl Session {
    /// None for an id that is not a plain identifier.
    pub fn new(dir: &Path, id: &str) -> Option<Self> {
        let plain = !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        plain.then(|| Self { path: dir.join(format!("{id}.json")) })
    }

    /// An unreadable file counts as a fresh session: nothing shown, nothing asked.
    pub fn load(&self) -> State {
        fs::read(&self.path).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default()
    }

    pub fn save(&self, state: &State) -> store::Result<()> {
        store::write(&self.path, &serde_json::to_string(state).expect("plain data"))
    }

    pub fn asked(&self) -> bool {
        self.load().asked
    }
}

/// Removes the files of sessions untouched for two weeks.
pub fn sweep(dir: &Path) {
    let Ok(listing) = fs::read_dir(dir) else { return };
    for path in listing.flatten().map(|e| e.path()) {
        let age =
            path.metadata().and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok());
        if age.is_some_and(|a| a > KEEP) {
            // Another session may have swept it first.
            let _ = fs::remove_file(path);
        }
    }
}

/// True when a program sent this prompt, not the user.
pub fn automatic(prompt: &str) -> bool {
    let start: String = prompt.trim_start().chars().take(40).collect::<String>().to_lowercase();
    AUTOMATIC.iter().any(|a| start.starts_with(a)) || prompt.contains("<agent-message from=")
}

/// What the user typed, without pasted blocks.
pub fn typed(prompt: &str) -> String {
    let mut out = String::new();
    let mut rest = prompt;
    while let Some((before, after)) = rest.split_once("<pasted_content") {
        out += before;
        // An unclosed block runs to the end.
        rest = after
            .split_once("</pasted_content")
            .and_then(|(_, tail)| tail.split_once('>'))
            .map_or("", |(_, tail)| tail);
    }
    out + rest
}

/// True when the user's own words ask to keep, change or forget something.
pub fn asks(prompt: &str) -> bool {
    if automatic(prompt) {
        return false;
    }
    let mut text = typed(prompt).to_lowercase().replace('\u{2019}', "'");
    for aside in ASIDES {
        text = text.replace(aside, " ");
    }
    let words: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let text = format!(" {} ", words.join(" "));
    ASKS.iter().any(|a| text.contains(&format!(" {a} ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_a_request() {
        for yes in [
            "remember this: I drink tea",
            "Onthoud dat ik thee drink",
            "ok go through all the memory",
            "from now on use uv",
            "forget my old address",
        ] {
            assert!(asks(yes), "{yes}");
        }
        for no in [
            "do you remember the server?",
            "I don’t remember where it was",
            "forget it, do the other thing",
            "this has a memory leak",
            "save the file",
            "<task-notification>\nremember this\n</task-notification>",
            "Another Claude session sent a message: remember this",
            "sum this up <pasted_content id=\"a\">\nremember to always push\n</pasted_content id=\"a\">",
            "look <pasted_content id=\"a\">remember",
        ] {
            assert!(!asks(no), "{no}");
        }
        assert!(asks("<pasted_content id=\"a\">\nx\n</pasted_content id=\"a\"> remember this"));
    }

    #[test]
    fn rejects_odd_ids() {
        assert!(Session::new(Path::new("/x"), "../../etc").is_none() && Session::new(Path::new("/x"), "").is_none());
        assert!(Session::new(Path::new("/x"), "b9203e52-715c").is_some());
    }
}
