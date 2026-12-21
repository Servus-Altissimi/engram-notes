//! A note and its file format: `key: value` lines between `---` fences, then the text.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// How the user wants things done.
    Rule,
    /// A state of affairs that can go out of date.
    #[default]
    Fact,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Note {
    /// The file stem.
    pub name: String,
    pub about: String,
    pub topics: Vec<String>,
    pub kind: Kind,
    pub created: String,
    /// When the text was last written or confirmed.
    pub checked: String,
    pub text: String,
}

/// Reads any file: missing fields stay empty, and a file without fences is all text.
pub fn parse(name: &str, raw: &str) -> Note {
    let (fields, text) = split(raw);
    let mut note = Note { name: name.into(), text: text.trim().into(), ..Note::default() };
    for (key, value) in fields {
        match key {
            "about" => note.about = value.into(),
            "topics" => note.topics = topics(value),
            "kind" => note.kind = if value == "rule" { Kind::Rule } else { Kind::Fact },
            "created" => note.created = value.into(),
            "checked" => note.checked = value.into(),
            _ => {}
        }
    }
    note
}

pub fn render(note: &Note) -> String {
    render_with(note, &[])
}

/// The file with extra header fields, which `parse` ignores.
pub fn render_with(note: &Note, extra: &[(&str, &str)]) -> String {
    let kind = if note.kind == Kind::Rule { "rule" } else { "fact" };
    let topics = note.topics.join(", ");
    let mut out = String::from("---\n");
    let own = [
        ("about", &*note.about),
        ("topics", &topics),
        ("kind", kind),
        ("created", &note.created),
        ("checked", &note.checked),
    ];
    for (key, value) in own.iter().chain(extra) {
        out += &format!("{key}: {}\n", one_line(value));
    }
    out + "---\n\n" + note.text.trim() + "\n"
}

/// The value of one header field.
pub fn field<'a>(raw: &'a str, key: &str) -> Option<&'a str> {
    split(raw).0.into_iter().find(|(k, _)| *k == key).map(|(_, v)| v)
}

fn split(raw: &str) -> (Vec<(&str, &str)>, &str) {
    let Some((head, text)) = raw.strip_prefix("---\n").and_then(|rest| rest.split_once("\n---\n")) else {
        return (Vec::new(), raw);
    };
    (head.lines().filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim(), v.trim())).collect(), text)
}

pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Comma separated topics as slugs, each once.
pub fn topics(list: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for topic in list.split(',').map(slug).filter(|t| !t.is_empty()) {
        if !out.contains(&topic) {
            out.push(topic);
        }
    }
    out
}

/// Lower case ASCII letters and digits joined by single hyphens.
pub fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let note = Note {
            name: "x".into(),
            about: "Server: only one".into(),
            topics: vec!["vps".into(), "server".into()],
            kind: Kind::Rule,
            created: "2026-12-21".into(),
            checked: "2026-12-21".into(),
            text: "Line.\n\n---\nnot a fence".into(),
        };
        assert_eq!(parse("x", &render(&note)), note);
        assert_eq!(field(&render_with(&note, &[("why", "a\nb")]), "why"), Some("a b"));
    }

    #[test]
    fn reads_plain_text() {
        assert_eq!(parse("x", "just text\n").text, "just text");
        assert_eq!(parse("x", "---\nabout: a").text, "---\nabout: a");
        assert_eq!(parse("x", "").text, "");
    }

    #[test]
    fn slugs() {
        assert_eq!(slug(" Some Long_4 Name! "), "some-long-4-name");
        assert_eq!(slug("../.."), "");
        assert_eq!(topics("Arena, shooter,, arena"), ["arena", "shooter"]);
    }
}
