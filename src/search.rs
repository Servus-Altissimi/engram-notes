//! Ranks notes against words, BM25 style, with name and topics counting most.

use std::collections::{HashMap, HashSet};

use crate::store::Entry;

const NAME: f64 = 3.0;
const TOPIC: f64 = 4.0;
const ABOUT: f64 = 2.0;
const SATURATION: f64 = 1.5;
const PROJECT: f64 = 1.5;

#[derive(Debug)]
pub struct Hit<'a> {
    pub entry: &'a Entry,
    pub score: f64,
    /// Distinct query words found in the name or topics.
    pub strong: usize,
    /// Distinct query words found anywhere in the note.
    pub words: usize,
    /// The query names the note's main subject, its first topic.
    pub subject: bool,
}

/// Notes that share a word with query, best first. A note on one of the project topics ranks higher.
pub fn rank<'a>(entries: &'a [Entry], query: &str, project: &[String]) -> Vec<Hit<'a>> {
    let terms: HashSet<String> = words(query).into_iter().collect();
    let docs: Vec<HashMap<String, (f64, bool)>> = entries.iter().map(weigh).collect();
    let average = docs.iter().map(|d| d.values().map(|w| w.0).sum::<f64>()).sum::<f64>() / docs.len().max(1) as f64;
    let rarity: HashMap<&str, f64> = terms
        .iter()
        .map(|t| {
            let found = docs.iter().filter(|d| d.contains_key(t)).count() as f64;
            (t.as_str(), (1.0 + (docs.len() as f64 - found + 0.5) / (found + 0.5)).ln())
        })
        .collect();
    let mut hits: Vec<Hit> = entries
        .iter()
        .zip(&docs)
        .filter_map(|(entry, doc)| {
            let length = doc.values().map(|w| w.0).sum::<f64>() / average;
            let (mut score, mut strong, mut found) = (0.0, 0, 0);
            for term in &terms {
                let Some(&(weight, heading)) = doc.get(term) else { continue };
                score +=
                    rarity[term.as_str()] * weight * (SATURATION + 1.0) / (weight + SATURATION * (0.4 + 0.6 * length));
                strong += usize::from(heading);
                found += 1;
            }
            if entry.note.topics.iter().any(|t| project.contains(t)) {
                score *= PROJECT;
            }
            let subject = entry
                .note
                .topics
                .first()
                .map(|t| words(t))
                .is_some_and(|t| !t.is_empty() && t.iter().all(|w| terms.contains(w)));
            (found > 0).then_some(Hit { entry, score, strong, words: found, subject })
        })
        .collect();
    hits.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.entry.note.name.cmp(&b.entry.note.name)));
    hits
}

/// Each word of a note with its weight, and whether it stands in the name or topics.
fn weigh(entry: &Entry) -> HashMap<String, (f64, bool)> {
    let note = &entry.note;
    let mut out: HashMap<String, (f64, bool)> = HashMap::new();
    let fields = [
        (note.name.clone(), NAME),
        (note.topics.join(" "), TOPIC),
        (note.about.clone(), ABOUT),
        (note.text.clone(), 1.0),
    ];
    for (text, weight) in fields {
        for word in words(&text) {
            let slot = out.entry(word).or_default();
            slot.0 += weight;
            slot.1 |= weight > ABOUT;
        }
    }
    out
}

/// Lower case words without stop words, plurals folded.
pub fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 1 && !STOP.contains(w))
        .map(|w| match w.strip_suffix('s') {
            Some(stem) if w.len() > 3 && !stem.ends_with(['s', 'u', 'i']) => stem.to_string(),
            _ => w.to_string(),
        })
        .collect()
}

#[rustfmt::skip]
const STOP: &[&str] = &[
    "the", "an", "and", "or", "but", "if", "then", "else", "of", "to", "in", "on", "at", "by", "for", "from", "with", "without",
    "is", "are", "was", "were", "be", "been", "am", "do", "does", "did", "done", "doing", "has", "have", "had", "can", "could", "will",
    "would", "should", "may", "might", "must", "it", "its", "this", "that", "these", "those", "there", "here", "my", "me", "you", "your",
    "we", "our", "us", "he", "she", "they", "them", "his", "her", "their", "who", "what", "when", "where", "why", "how", "which", "not",
    "no", "yes", "ok", "okay", "so", "as", "just", "only", "also", "too", "very", "more", "most", "less", "some", "any", "all", "every",
    "one", "two", "now", "new", "old", "out", "up", "down", "off", "over", "into", "about", "like", "want", "need", "make", "made", "get",
    "got", "go", "going", "use", "used", "using", "let", "please", "thing", "things", "way", "know", "think", "see", "look", "still",
    "again", "back", "dont", "doesnt", "didnt", "cant", "wont", "isnt", "im", "ill", "ive", "youre", "thats", "whats", "lets", "etc", "first", "last", "good", "bad", "right", "really", "actually", "maybe", "even", "much", "many", "same", "other",
    "because", "than", "after", "before", "while", "don", "doesn", "didn", "isn", "won", "ll", "re", "ve", "add", "put", "take", "give",
    "work", "works", "working", "run", "running", "fix", "try", "tell", "say", "said", "show", "check", "file", "files", "thanks", "user",
    "claude", "fuck", "fucking", "shit", "de", "het", "een", "en", "van", "ik", "je", "jij", "mijn", "te", "dat", "die", "dit", "niet",
    "met", "voor", "op", "aan", "er", "maar", "om", "ook", "als", "bij", "nog", "naar", "wel", "geen", "kan", "wat", "hoe", "waar", "wie",
    "zijn", "heb", "heeft", "moet", "wil", "gewoon", "even", "zo", "dan", "nu", "al", "uit", "over", "deze", "mij", "me", "doe", "maak",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{note::Note, store::Space};

    fn entry(name: &str, topics: &str, about: &str, text: &str) -> Entry {
        let topics = crate::note::topics(topics);
        Entry {
            space: Space::Own,
            note: Note { name: name.into(), about: about.into(), topics, text: text.into(), ..Note::default() },
        }
    }

    #[test]
    fn ranks_by_heading() {
        let notes = [
            entry("anki-audio", "anki", "Silent lead-in for clips", "Bluetooth sleeps between cards."),
            entry("arena-palette", "arena, shooter", "HUD colours", "No blue. The cards look warm."),
            entry("server", "vps", "Where the server is", "Log in as root."),
        ];
        let hits = rank(&notes, "make the anki cards play audio", &[]);
        assert_eq!(hits[0].entry.note.name, "anki-audio");
        assert_eq!((hits[0].strong, hits[0].words, hits[0].subject), (2, 3, true));
        assert!(!hits[1].subject);
        assert!(rank(&notes, "please make it work", &[]).is_empty());
        assert!(rank(&[], "anki", &[]).is_empty());
    }

    #[test]
    fn prefers_the_project() {
        let notes = [entry("a", "puzzle", "Sound rules", ""), entry("b", "arena", "Sound rules", "")];
        assert_eq!(rank(&notes, "sound", &["arena".into()])[0].entry.note.name, "b");
    }

    #[test]
    fn folds_words() {
        assert_eq!(words("Cards, CLASS status; the 10T's"), ["card", "class", "status", "10t"]);
    }
}
