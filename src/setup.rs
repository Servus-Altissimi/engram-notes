//! Profiles, and wiring a Claude Code config folder to the store.

use std::{
    collections::BTreeMap,
    env, fs, io,
    path::{Path, PathBuf},
};

use serde_json::{Map, Value, json};

use crate::store::{self, Error, Result};

const HEADING: &str = "# Memory\n";
const SECTION: &str = "# Memory

Your long-term memory is the `engram` MCP server. Notes that match a message are added to it automatically; use `recall` \
to look for others. Save with `remember` when the user asks you to keep something. Without being asked, propose a note only \
for a correction or decision of the user's that later sessions need and the code or its history does not show: it waits in an \
inbox for the user. Never write memory files yourself.

";

/// Where everything lives.
#[derive(Clone, Debug)]
pub struct Paths {
    pub data: PathBuf,
    pub sessions: PathBuf,
    pub config: PathBuf,
}

impl Paths {
    /// The XDG folders, or all of it under $ENGRAM_HOME.
    pub fn find() -> Result<Self> {
        if let Some(home) = env::var_os("ENGRAM_HOME").map(PathBuf::from) {
            return Ok(Self { data: home.join("data"), sessions: home.join("sessions"), config: home.join("config") });
        }
        let home = home()?;
        let base = |var: &str, default: &str| {
            env::var_os(var).map_or_else(|| home.join(default), PathBuf::from).join("engram")
        };
        Ok(Self {
            data: base("XDG_DATA_HOME", ".local/share"),
            sessions: base("XDG_STATE_HOME", ".local/state").join("sessions"),
            config: base("XDG_CONFIG_HOME", ".config"),
        })
    }
}

fn home() -> Result<PathBuf> {
    env::home_dir().ok_or_else(|| Error::Refused("no home folder".into()))
}

/// Profile name to Claude config folder.
pub fn profiles(paths: &Paths) -> Result<BTreeMap<String, PathBuf>> {
    let path = paths.config.join("profiles.json");
    match fs::read(&path) {
        Ok(raw) => serde_json::from_slice(&raw).map_err(|e| Error::Io(path, e.into())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(Error::Io(path, e)),
    }
}

/// The config folder the calling Claude Code uses.
fn current_dir() -> Result<PathBuf> {
    match env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        Some(dir) => Ok(PathBuf::from(dir)),
        None => Ok(home()?.join(".claude")),
    }
}

/// The profile whose config folder is in use.
pub fn detect(paths: &Paths) -> Result<Option<String>> {
    let here = real(&current_dir()?);
    Ok(profiles(paths)?.into_iter().find(|(_, dir)| real(dir) == here).map(|(name, _)| name))
}

fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.into())
}

/// Records the profile and adds the hooks to its settings.json. Running it again changes nothing.
pub fn install(paths: &Paths, profile: &str, dir: &Path, binary: &Path) -> Result<()> {
    let mut all = profiles(paths)?;
    all.insert(profile.into(), dir.into());
    store::write(&paths.config.join("profiles.json"), &pretty(&json!(all)))?;
    edit(dir, |settings| {
        remove_hooks(settings);
        let hooks = settings.entry("hooks").or_insert_with(|| json!({}));
        for (event, name) in [("SessionStart", "start"), ("UserPromptSubmit", "prompt")] {
            let command = format!("{} hook {name} --profile {profile}", binary.display());
            let group = json!({ "hooks": [{ "type": "command", "command": command, "timeout": 5 }] });
            match hooks.as_object_mut().map(|h| h.entry(event).or_insert_with(|| json!([]))) {
                Some(Value::Array(groups)) => groups.push(group),
                _ => return Err(Error::Refused(format!("{event} in settings.json is not a list"))),
            }
        }
        Ok(())
    })
}

/// Takes the hooks out again and forgets the profile; its notes stay.
pub fn uninstall(paths: &Paths, profile: &str) -> Result<()> {
    let mut all = profiles(paths)?;
    let Some(dir) = all.remove(profile) else {
        return Err(Error::Refused(format!("no profile {profile:?}")));
    };
    edit(&dir, |settings| {
        remove_hooks(settings);
        Ok(())
    })?;
    store::write(&paths.config.join("profiles.json"), &pretty(&json!(all)))
}

fn remove_hooks(settings: &mut Map<String, Value>) {
    let Some(events) = settings.get_mut("hooks").and_then(Value::as_object_mut) else { return };
    for groups in events.values_mut().filter_map(Value::as_array_mut) {
        groups.retain(|g| {
            let ours = |h: &Value| h["command"].as_str().is_some_and(|c| c.contains("engram hook "));
            !g["hooks"].as_array().is_some_and(|hooks| hooks.iter().any(ours))
        });
    }
    events.retain(|_, groups| groups.as_array().is_none_or(|g| !g.is_empty()));
}

/// Turns Claude Code's own auto memory off (or back on) in every profile, and swaps the memory section of a custom
/// system prompt file.
pub fn takeover(paths: &Paths, prompt: Option<&Path>, undo: bool) -> Result<()> {
    for dir in profiles(paths)?.values() {
        edit(dir, |settings| {
            settings.insert("autoMemoryEnabled".into(), json!(undo));
            Ok(())
        })?;
    }
    let Some(prompt) = prompt else { return Ok(()) };
    let kept = paths.config.join("system-prompt-memory.md");
    let text = fs::read_to_string(prompt).map_err(|e| Error::Io(prompt.into(), e))?;
    let (before, section, after) = split_section(&text)
        .ok_or_else(|| Error::Refused(format!("{} has no \"# Memory\" section", prompt.display())))?;
    let new = if undo {
        fs::read_to_string(&kept).map_err(|e| Error::Io(kept, e))?
    } else {
        // A second run must not save engram's own section as the original.
        if section != SECTION {
            store::write(&kept, section)?;
        }
        SECTION.into()
    };
    store::write(prompt, &format!("{before}{new}{after}"))
}

/// Text before the "# Memory" section, the section, and the rest from the next top heading on.
fn split_section(text: &str) -> Option<(&str, &str, &str)> {
    let start = if text.starts_with(HEADING) { 0 } else { text.find(&format!("\n{HEADING}"))? + 1 };
    let mut end = text.len();
    let (mut at, mut fenced) = (start, false);
    for line in text[start..].split_inclusive('\n') {
        fenced ^= line.starts_with("```");
        if at > start && !fenced && line.starts_with("# ") {
            end = at;
            break;
        }
        at += line.len();
    }
    Some((&text[..start], &text[start..end], &text[end..]))
}

/// Changes settings.json in dir, keeping key order and a copy of the file as it was before the first change.
fn edit(dir: &Path, change: impl FnOnce(&mut Map<String, Value>) -> Result<()>) -> Result<()> {
    let path = dir.join("settings.json");
    let raw = fs::read_to_string(&path).map_err(|e| Error::Io(path.clone(), e))?;
    let mut settings: Map<String, Value> = serde_json::from_str(&raw).map_err(|e| Error::Io(path.clone(), e.into()))?;
    let before = settings.clone();
    change(&mut settings)?;
    if settings == before {
        return Ok(());
    }
    let backup = dir.join("settings.json.pre-engram");
    if !backup.exists() {
        fs::copy(&path, &backup).map_err(|e| Error::Io(backup, e))?;
    }
    store::write(&path, &pretty(&Value::Object(settings)))
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).expect("plain data") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_the_section() {
        let text = "# A\nx\n# Memory\n```\n# not a heading\n```\ny\n# B\nz\n";
        assert_eq!(split_section(text), Some(("# A\nx\n", "# Memory\n```\n# not a heading\n```\ny\n", "# B\nz\n")));
        assert_eq!(split_section("# Memory\nx"), Some(("", "# Memory\nx", "")));
        assert_eq!(split_section("## Memory\n"), None);
    }
}
