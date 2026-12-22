//! What one agent session was shown, and whether its user just talked about memory.

use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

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

/// Words by which an agent's message brings up memory. "memory" alone is as often about RAM.
const TOPIC: [&str; 4] = ["engram", "inbox", "remember", "onthouden"];
/// First words of an answer that turns a question down.
const NO: [&str; 10] = ["no", "nope", "nah", "not", "don", "dont", "never", "stop", "nee", "niet"];
/// How far back in a transcript to look for the agent's last message.
const TAIL: u64 = 512 * 1024;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// Notes the session got in full or by name on a prompt.
    pub shown: Vec<String>,
    /// Notes named when the session started.
    pub listed: Vec<String>,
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

/// True when a prompt answers a question about memory with anything but a no, as in a bare "yes, do that".
pub fn answers(prompt: &str, transcript: &Path) -> bool {
    let text = typed(prompt).to_lowercase();
    let first = text.split(|c: char| !c.is_alphanumeric()).find(|w| !w.is_empty());
    first.is_some_and(|w| !NO.contains(&w)) && asked_about_memory(transcript)
}

/// Whether the agent's last message in a Claude Code transcript did. False when the transcript cannot be read.
fn asked_about_memory(transcript: &Path) -> bool {
    let tail = || -> std::io::Result<Vec<u8>> {
        let mut file = fs::File::open(transcript)?;
        let size = file.metadata()?.len();
        file.seek(SeekFrom::Start(size.saturating_sub(TAIL)))?;
        let mut raw = Vec::new();
        file.read_to_end(&mut raw)?;
        Ok(raw)
    };
    let raw = tail().unwrap_or_default();
    let said = String::from_utf8_lossy(&raw).lines().rev().find_map(said);
    said.is_some_and(|text| text.contains('?') && has_word(&text, &TOPIC))
}

/// What the agent told the user in one transcript line; None for tool calls, subagents and everything else.
fn said(line: &str) -> Option<String> {
    let record: Value = serde_json::from_str(line).ok()?;
    if record["type"] != "assistant" || record["isSidechain"] == true {
        return None;
    }
    let blocks = record["message"]["content"].as_array()?;
    let text: Vec<&str> = blocks.iter().filter_map(|b| b["text"].as_str()).collect();
    (!text.is_empty()).then(|| text.join(" "))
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
    has_word(&text, &ASKS)
}

fn has_word(text: &str, wanted: &[&str]) -> bool {
    let text = text.to_lowercase();
    let words: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let text = format!(" {} ", words.join(" "));
    wanted.iter().any(|w| text.contains(&format!(" {w} ")))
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
    fn reads_the_last_message() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("t.jsonl");
        let say = |text: &str, side: bool| {
            let content = serde_json::json!([{ "type": "text", "text": text }]);
            serde_json::json!({ "type": "assistant", "isSidechain": side, "message": { "content": content } })
                .to_string()
        };
        let call = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"engram"}]}}"#;
        let check = |lines: &[&str]| {
            fs::write(&path, lines.join("\n")).unwrap();
            asked_about_memory(&path)
        };
        let (notes, other) =
            (say("Restore these `engram` notes?", false), say("The build used too much memory.", false));
        assert!(check(&[&other, &notes]) && check(&[&notes, call, "{broken"]));
        assert!(!check(&[&notes, &other]) && !check(&[&other, &say("engram?", true)]) && !check(&[]));
        assert!(!asked_about_memory(&dir.path().join("none")));
    }

    #[test]
    fn rejects_odd_ids() {
        assert!(Session::new(Path::new("/x"), "../../etc").is_none() && Session::new(Path::new("/x"), "").is_none());
        assert!(Session::new(Path::new("/x"), "b9203e52-715c").is_some());
    }
}
