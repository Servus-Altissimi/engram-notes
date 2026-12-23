use std::{
    fs,
    io::Write,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use serde_json::{Value, json};
use tempfile::TempDir;

struct Rig(TempDir);

impl Rig {
    /// Two installed profiles, as on a machine with a personal and a work config folder.
    fn new() -> Self {
        let rig = Self(TempDir::new().unwrap());
        for profile in ["personal", "work"] {
            fs::create_dir(rig.dir(profile)).unwrap();
            fs::write(rig.settings(profile), SETTINGS).unwrap();
            rig.ok(profile, &["--profile", profile, "install", rig.dir(profile).to_str().unwrap()], "");
        }
        rig
    }

    fn dir(&self, profile: &str) -> PathBuf {
        self.0.path().join(format!("claude-{profile}"))
    }

    fn settings(&self, profile: &str) -> PathBuf {
        self.dir(profile).join("settings.json")
    }

    fn read(&self, profile: &str) -> Value {
        serde_json::from_slice(&fs::read(self.settings(profile)).unwrap()).unwrap()
    }

    /// Runs engram the way a program started from this profile's Claude Code would.
    fn run(&self, profile: &str, args: &[&str], input: &str, agent: bool) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_engram"));
        command.args(args).env("ENGRAM_HOME", self.0.path().join("home")).env("CLAUDE_CONFIG_DIR", self.dir(profile));
        command.env_remove("CLAUDECODE").env_remove("ENGRAM_PROFILE").env("CLAUDE_CODE_SESSION_ID", "s1");
        if agent {
            command.env("CLAUDECODE", "1");
        }
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        child.wait_with_output().unwrap()
    }

    fn ok(&self, profile: &str, args: &[&str], input: &str) -> String {
        let out = self.run(profile, args, input, false);
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    }

    fn hook(&self, profile: &str, event: &str, input: Value) -> String {
        self.ok(profile, &["hook", event, "--profile", "personal"], &input.to_string())
    }

    fn note(&self, name: &str, about: &str, topics: &str, text: &str) {
        self.ok("personal", &["write", name, "--about", about, "--topics", topics], text);
    }

    /// Enough notes that a word can be rare.
    fn fill(&self) {
        for name in [
            "anki", "blender", "cargo", "dioxus", "ereader", "fonts", "geogebra", "harp", "inkscape", "jellyfin",
            "kicad", "luarocks",
        ] {
            self.note(name, &format!("Notes about {name}"), name, "Something else entirely.");
        }
    }
}

const SETTINGS: &str = r#"{
  "model": "opus",
  "hooks": { "SessionStart": [ { "hooks": [ { "type": "command", "command": "other" } ] } ] },
  "theme": "dark"
}"#;

fn prompt(text: &str) -> Value {
    json!({ "session_id": "s1", "cwd": "/nowhere/x", "prompt": text, "transcript_path": "/x" })
}

#[test]
fn adds_matching_notes_once() {
    let rig = Rig::new();
    rig.fill();
    rig.note("hud-palette", "Arena HUD colours: yellow and bone", "arena, hud", "No blue anywhere.");
    let ask = prompt("change the arena hud colours a bit");
    let first = rig.hook("personal", "prompt", ask.clone());
    assert!(first.contains("No blue anywhere.") && !first.contains("Something else"), "{first}");
    assert_eq!(rig.hook("personal", "prompt", ask.clone()), "");
    assert_eq!(rig.hook("personal", "prompt", prompt("what is the weather like")), "");
    // Without a list at the start, a subject is named when it comes up.
    let named = rig.hook("personal", "prompt", prompt("ok open kicad with the new board files and look at the traces"));
    assert!(named.contains("- kicad: Notes about kicad") && !named.contains("Something else"), "{named}");
    // A compaction drops the note from the conversation, a resume does not.
    rig.hook("personal", "start", json!({ "session_id": "s1", "source": "resume" }));
    assert_eq!(rig.hook("personal", "prompt", ask.clone()), "");
    rig.hook("personal", "start", json!({ "session_id": "s1", "source": "compact" }));
    assert!(rig.hook("personal", "prompt", ask).contains("No blue"));
}

#[test]
fn lets_an_agent_save_only_on_request() {
    let rig = Rig::new();
    let write = |name: &str| {
        let out = rig.run("personal", &["write", name, "--about", "a", "--topics", "t"], "x", true);
        String::from_utf8(out.stdout).unwrap()
    };
    assert!(write("one").contains("waits in the inbox"));
    rig.hook("personal", "prompt", prompt("remember this please"));
    assert!(write("two").contains("saved two"));
    // A subagent's report does not count as the user, and does not end the user's request either.
    rig.hook("personal", "prompt", prompt("<task-notification>remember</task-notification>"));
    assert!(write("three").contains("saved three"));
    rig.hook("personal", "prompt", prompt("now build it"));
    assert!(write("four").contains("waits"));
    assert!(!rig.run("personal", &["keep", "one"], "", true).status.success());
    rig.ok("personal", &["keep", "one"], "");
}

#[test]
fn stays_silent_in_the_other_profile() {
    let rig = Rig::new();
    rig.fill();
    // ~/.claude/settings.json loads as project settings for a work session started in ~.
    assert_eq!(rig.hook("work", "prompt", prompt("show my anki notes about cargo")), "");
    assert_eq!(rig.hook("work", "start", json!({ "session_id": "s1" })), "");
    assert_eq!(rig.ok("work", &["list"], ""), "");
    assert!(rig.ok("personal", &["list"], "").contains("anki"));
}

/// True when an agent may save after the user answered what it said.
fn may_save(said: &str, answer: &str) -> bool {
    let rig = Rig::new();
    let log = rig.0.path().join("log.jsonl");
    let line = json!({ "type": "assistant", "message": { "content": [{ "type": "text", "text": said }] } });
    fs::write(&log, line.to_string()).unwrap();
    let mut event = prompt(answer);
    event["transcript_path"] = json!(log);
    rig.hook("personal", "prompt", event);
    let out = rig.run("personal", &["write", "a", "--about", "a", "--topics", "t"], "x", true);
    out.stdout.starts_with(b"saved a")
}

#[test]
fn takes_an_answer_for_a_request() {
    let ask = "Shall I archive these engram notes?";
    assert!(may_save(ask, "yes, wipe them") && may_save(ask, "the first two"));
    assert!(!may_save("Shall I fix the build?", "yes"));
}

#[test]
fn takes_no_for_a_no() {
    for no in ["no", "No, leave them", "nope", "don't", "nee", "stop"] {
        assert!(!may_save("Shall I archive these engram notes?", no), "{no}");
    }
    assert!(may_save("Shall I archive these engram notes?", "nothing against it"));
}

#[test]
fn needs_a_question_for_an_answer() {
    assert!(!may_save("Done. Two notes wait in the engram inbox.", "ok now build it"));
}

#[test]
fn ends_a_request_when_the_hook_fails() {
    let rig = Rig::new();
    rig.hook("personal", "prompt", prompt("remember this please"));
    // A folder with the name of a note cannot be read.
    let odd = rig.0.path().join("home/data/personal/odd.md");
    fs::create_dir_all(&odd).unwrap();
    let args = ["hook", "prompt", "--profile", "personal"];
    assert!(!rig.run("personal", &args, &prompt("now build it").to_string(), false).status.success());
    fs::remove_dir(&odd).unwrap();
    let out = rig.run("personal", &["write", "a", "--about", "a", "--topics", "t"], "x", true);
    assert!(out.stdout.starts_with(b"a waits"));
}

#[test]
fn leaves_topics_to_the_user() {
    let rig = Rig::new();
    rig.note("a", "About a", "old", "x");
    assert!(!rig.run("personal", &["retopic", "old", "new"], "", true).status.success());
    assert!(!rig.ok("personal", &["show", "a"], "").contains("new"));
    assert_eq!(rig.ok("personal", &["retopic", "old", "new"], ""), "a\n");
}

#[test]
fn lists_every_note_while_they_are_few() {
    let rig = Rig::new();
    rig.fill();
    let start = |source: &str| rig.hook("personal", "start", json!({ "session_id": "s1", "source": source }));
    let text = start("startup");
    assert!(text.contains("Every note there is") && text.contains("- kicad: Notes about kicad"), "{text}");
    let subject = prompt("ok open kicad with the new board files and look at the traces");
    assert_eq!(rig.hook("personal", "prompt", subject), "");
    assert!(start("resume").contains("- kicad"));
    for n in 0..40 {
        rig.note(&format!("n{n}"), &"long ".repeat(35), "other", "x");
    }
    assert!(!start("startup").contains("- kicad"));
}

#[test]
fn names_project_notes_at_the_start() {
    let rig = Rig::new();
    rig.note("focus", "How focus moves", "tiles", "x");
    // Too many to list them all.
    for n in 0..40 {
        rig.note(&format!("n{n}"), &"long ".repeat(35), "other", "x");
    }
    let start =
        |cwd: &Path| rig.hook("personal", "start", json!({ "session_id": "s1", "cwd": cwd, "source": "startup" }));
    let repo = rig.0.path().join("moved/tiles");
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::create_dir_all(repo.join("src")).unwrap();
    assert!(start(&repo.join("src")).contains("- focus: How focus moves"));
    assert!(!start(rig.0.path()).contains("focus"));
}

#[test]
fn installs_and_uninstalls() {
    let rig = Rig::new();
    assert_eq!(rig.ok("personal", &["profiles"], ""), "personal\nwork\n");
    let installed = rig.read("personal");
    assert_eq!(installed["hooks"]["SessionStart"].as_array().unwrap().len(), 2);
    assert!(
        installed["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .ends_with("hook prompt --profile personal")
    );
    rig.ok("personal", &["--profile", "personal", "install", rig.dir("personal").to_str().unwrap()], "");
    assert_eq!(rig.read("personal"), installed);
    assert_eq!(fs::read_to_string(rig.dir("personal").join("settings.json.pre-engram")).unwrap(), SETTINGS);
    rig.ok("personal", &["uninstall"], "");
    assert_eq!(rig.read("personal"), serde_json::from_str::<Value>(SETTINGS).unwrap());
    let keys: Vec<_> = rig.read("personal").as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["model", "hooks", "theme"]);
}

#[test]
fn keeps_a_linked_settings_file() {
    let rig = Rig::new();
    let (link, file) = (rig.settings("personal"), rig.0.path().join("dotfiles.json"));
    fs::rename(&link, &file).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    symlink(&file, &link).unwrap();
    let backup = rig.dir("personal").join("settings.json.pre-engram");
    fs::remove_file(&backup).unwrap();
    rig.ok("personal", &["uninstall"], "");
    assert!(link.is_symlink());
    assert_eq!(rig.read("personal"), serde_json::from_str::<Value>(SETTINGS).unwrap());
    for path in [file, backup] {
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
}

#[test]
fn takes_over_and_gives_back() {
    let rig = Rig::new();
    let file = rig.0.path().join("system-prompt.md");
    let original = "# Harness\nx\n\n# Memory\n\nWrite files.\n\n# Environment\ny\n";
    fs::write(&file, original).unwrap();
    let path = file.to_str().unwrap();
    for _ in 0..2 {
        rig.ok("personal", &["takeover", "--prompt", path], "");
    }
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("engram") && !text.contains("Write files.") && text.ends_with("# Environment\ny\n"));
    assert!(rig.read("personal")["autoMemoryEnabled"] == false && rig.read("work")["autoMemoryEnabled"] == false);
    rig.ok("personal", &["takeover", "--prompt", path, "--undo"], "");
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    assert_eq!(rig.read("work")["autoMemoryEnabled"], true);
}

#[test]
fn prints_everything_as_json() {
    let rig = Rig::new();
    rig.note("a", "About a", "t", "x");
    rig.run("personal", &["write", "b", "--about", "b", "--topics", "t"], "y", true);
    let all: Value = serde_json::from_str(&rig.ok("personal", &["list", "--json"], "")).unwrap();
    assert_eq!(
        (&all["notes"][0]["name"], &all["notes"][0]["space"], &all["notes"][0]["unused"]),
        (&json!("a"), &json!("own"), &json!(false))
    );
    assert_eq!((&all["inbox"][0]["name"], &all["inbox"][0]["change"]), (&json!("b"), &json!("new")));
}
