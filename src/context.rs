//! What the hooks add to a conversation.

use std::{collections::HashSet, path::Path};

use serde::Deserialize;

use crate::{
    note::{self, Kind},
    search::{self, Hit},
    session::{self, Session, State},
    store::{Entry, Result, Store},
};

/// Notes per prompt, in full and by name, and characters per note and in all; Claude Code cuts a hook's output at 10,000.
const NOTES: usize = 3;
const NAMED: usize = 5;
const NOTE_CHARS: usize = 2_400;
const ALL_CHARS: usize = 6_000;
/// Below this a match is chance.
const SCORE: f64 = 9.0;
/// A second or third note must come this close to the best one.
const NEAR: f64 = 0.6;
/// A long prompt is judged by its beginning and end.
const EDGE: usize = 1_200;
/// A session starts with every note's description while they fit in this many characters.
const LIST_CHARS: usize = 6_000;
const PROJECT_NOTES: usize = 12;

#[derive(Debug, Default, Deserialize)]
pub struct Event {
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub transcript_path: String,
    /// How the session started: startup, resume, clear or compact.
    #[serde(default)]
    pub source: String,
}

/// Notes for a prompt the user just sent, or None when none match well.
pub fn on_prompt(store: &Store, sessions: &Path, event: &Event) -> Result<Option<String>> {
    // A program's message neither searches nor changes what the user asked.
    if session::automatic(&event.prompt) {
        return Ok(None);
    }
    let session = Session::new(sessions, &event.session_id);
    let mut state = session.as_ref().map(Session::load).unwrap_or_default();
    state.asked = session::asks(&event.prompt) || session::answers(&event.prompt, Path::new(&event.transcript_path));
    // Before anything that can fail, so that an earlier yes never outlives this message.
    if let Some(session) = &session {
        session.save(&state)?;
    }
    let entries = store.notes()?;
    let mut picked = pick(&entries, &edges(&session::typed(&event.prompt)), &project(&event.cwd), &state.shown);
    picked.named.retain(|e| !state.listed.contains(&e.note.name));
    state.shown.extend(picked.full.iter().chain(&picked.named).map(|e| e.note.name.clone()));
    if let Some(session) = session {
        session.save(&state)?;
    }
    if !picked.full.is_empty() {
        store.used(&picked.full)?;
    }
    Ok(picked.text())
}

/// What a prompt gets.
#[derive(Debug, Default)]
pub struct Picked<'a> {
    pub full: Vec<&'a Entry>,
    /// Notes on a subject the prompt names, that match no closer.
    pub named: Vec<&'a Entry>,
}

impl Picked<'_> {
    fn text(&self) -> Option<String> {
        let mut out = String::new();
        if !self.full.is_empty() {
            out += "Saved notes that match this message. A fact was true when it was checked: verify it before building on it.\n";
            for entry in &self.full {
                out += &format!("\n{}\n", block(entry));
            }
        }
        if !self.named.is_empty() {
            out += if out.is_empty() {
                "Saved notes on this subject, for `recall`:\n"
            } else {
                "\nMore on this subject, for `recall`:\n"
            };
            for entry in &self.named {
                out += &format!("- {}: {}\n", entry.note.name, entry.note.about);
            }
        }
        (!out.is_empty()).then_some(out)
    }
}

/// The few notes that clearly match, best first, without those already shown.
pub fn pick<'a>(entries: &'a [Entry], query: &str, project: &[String], shown: &[String]) -> Picked<'a> {
    let hits = search::rank(entries, query, project);
    // A longer message shares more words with any note by chance, so it takes more of them.
    let length = search::words(query).into_iter().collect::<HashSet<_>>().len();
    let clear = |h: &&Hit| {
        let evidence = if h.subject { h.words } else { h.strong };
        evidence >= 2 && (h.score >= SCORE && evidence * evidence * 3 >= length || h.subject && evidence == length)
    };
    let best = hits.iter().find(clear).map_or(f64::INFINITY, |h| h.score);
    let new = |h: &&Hit| !shown.contains(&h.entry.note.name);
    let mut out = Picked::default();
    let mut room = ALL_CHARS;
    for hit in hits.iter().filter(clear).take_while(|h| h.score >= best * NEAR).take(NOTES).filter(new) {
        let size = hit.entry.note.text.chars().count().min(NOTE_CHARS);
        if size <= room {
            room -= size;
            out.full.push(hit.entry);
        }
    }
    let rest = hits.iter().filter(|h| h.subject).filter(new).map(|h| h.entry);
    out.named = rest.filter(|e| !out.full.iter().any(|f| f.note.name == e.note.name)).take(NAMED).collect();
    out
}

/// How memory works here, and what the notes are about: all of them while they are few, else those of the project.
pub fn on_start(store: &Store, sessions: &Path, event: &Event) -> Result<String> {
    session::sweep(sessions);
    let project = project(&event.cwd);
    let mut entries = store.notes()?;
    let on_project = |e: &Entry| e.note.topics.iter().any(|t| project.contains(t));
    entries.sort_by_key(|e| (!on_project(e), std::cmp::Reverse(e.note.checked.clone())));
    let line = |e: &Entry| format!("- {}: {}\n", e.note.name, e.note.about);
    let all = entries.iter().map(|e| line(e).chars().count()).sum::<usize>() <= LIST_CHARS;
    let listed: Vec<&Entry> = if all {
        entries.iter().collect()
    } else {
        entries.iter().filter(|e| on_project(e)).take(PROJECT_NOTES).collect()
    };
    if let Some(session) = Session::new(sessions, &event.session_id) {
        // A resumed session still holds the notes it was shown.
        let mut state = if event.source == "resume" { session.load() } else { State::default() };
        state.listed = listed.iter().map(|e| e.note.name.clone()).collect();
        session.save(&state)?;
    }
    let mut out = String::from(
        "Long-term memory is engram (MCP server `engram`). Notes that share words with a message are added to it \
         automatically. `remember` saves what the user asks to keep. Without being asked, propose a note only for a \
         correction or decision of the user's that later sessions need and the code does not show; it waits in an inbox \
         until the user keeps it.\n",
    );
    if !listed.is_empty() {
        out += if all {
            "\nEvery note there is. `recall` one by name when it bears on a request, also when no word matches:\n"
        } else {
            "\nNotes on this project, by name for `recall`, which also searches the rest:\n"
        };
        listed.iter().for_each(|e| out += &line(e));
    }
    Ok(out)
}

/// Topics the working folder stands for: its own name and its repository's.
pub fn project(cwd: &str) -> Vec<String> {
    let cwd = Path::new(cwd);
    if cwd.as_os_str().is_empty() || std::env::home_dir().is_some_and(|h| h == cwd) {
        return Vec::new();
    }
    let repository = cwd.ancestors().find(|d| d.join(".git").exists());
    let mut out = Vec::new();
    for dir in [Some(cwd), repository].into_iter().flatten() {
        let name = note::slug(&dir.file_name().unwrap_or_default().to_string_lossy());
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

fn block(entry: &Entry) -> String {
    let note = &entry.note;
    let kind = if note.kind == Kind::Rule { "rule".into() } else { format!("fact, checked {}", note.checked) };
    let mut text: String = note.text.chars().take(NOTE_CHARS).collect();
    if text.len() < note.text.len() {
        text += &format!("\n(cut; `recall` {} for the rest)", note.name);
    }
    format!("## {} ({kind})\n{}\n\n{text}", note.name, note.about)
}

fn edges(prompt: &str) -> String {
    let chars: Vec<char> = prompt.chars().collect();
    if chars.len() <= 2 * EDGE {
        return prompt.into();
    }
    let (start, end) = (&chars[..EDGE], &chars[chars.len() - EDGE..]);
    start.iter().chain(&[' ']).chain(end).collect()
}
