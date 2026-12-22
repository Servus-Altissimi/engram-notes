use std::{
    env,
    io::{self, Read},
    path::PathBuf,
    process::ExitCode,
};

use clap::{Parser, Subcommand};
use engram::{
    context::{self, Event},
    note::{self, Kind},
    search,
    server::Server,
    session::Session,
    setup::{self, Paths},
    store::{self, Draft, Entry, Error, Outcome, Result, Space, Store},
};
use rmcp::{ServiceExt, transport::stdio};
use serde_json::json;

/// Memory for coding agents: notes that come to the agent, and nothing saved unasked.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Whose notes to use. Default: $ENGRAM_PROFILE, else the profile of the Claude config folder in use.
    #[arg(long, global = true)]
    profile: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List notes, the inbox and the archive.
    List {
        /// Everything as one JSON object, for other programs.
        #[arg(long)]
        json: bool,
    },
    /// List the installed profiles.
    Profiles,
    /// Print notes.
    Show { names: Vec<String> },
    /// Search notes.
    Search { query: Vec<String> },
    /// Save a note; the text comes from standard input.
    Write {
        name: String,
        #[arg(long)]
        about: String,
        /// Comma separated.
        #[arg(long)]
        topics: String,
        #[arg(long, value_enum, default_value = "fact")]
        kind: Kind,
        /// Visible in every profile.
        #[arg(long)]
        shared: bool,
        /// The note this takes the place of.
        #[arg(long)]
        replace: Option<String>,
    },
    /// Move notes to the archive.
    Forget { names: Vec<String> },
    /// Bring notes back from the archive.
    Restore { names: Vec<String> },
    /// Accept proposals from the inbox.
    Keep { names: Vec<String> },
    /// Throw proposals away.
    Drop { names: Vec<String> },
    /// Notes nobody used for two months.
    Unused,
    /// Look for notes that break the rules for saving: too long, no topic, a secret in them.
    Check,
    /// Give every note on topic OLD the topic NEW as well, after renaming a project.
    Retopic { old: String, new: String },
    /// Print what the prompt hook would add for a prompt on standard input, without recording it.
    Match,
    /// Run as a Claude Code hook: event JSON on standard input.
    Hook {
        #[arg(value_enum)]
        event: Hook,
    },
    /// Run the MCP server on standard input and output.
    Mcp,
    /// Add the hooks to a Claude config folder and register it as this profile.
    Install { dir: PathBuf },
    /// Remove the hooks of this profile again. Notes stay.
    Uninstall,
    /// Turn Claude Code's own auto memory off in every installed profile.
    Takeover {
        /// A custom system prompt file whose "# Memory" section should describe engram instead.
        #[arg(long)]
        prompt: Option<PathBuf>,
        /// Put everything back.
        #[arg(long)]
        undo: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum Hook {
    Start,
    Prompt,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("engram: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<()> {
    let paths = Paths::find()?;
    let named = cli.profile.or_else(|| env::var("ENGRAM_PROFILE").ok());
    let profile = || -> Result<String> {
        named
            .clone()
            .map_or_else(|| setup::detect(&paths), |p| Ok(Some(p)))?
            .ok_or_else(|| Error::Refused("which profile? pass --profile".into()))
    };
    let store = || Store::open(&paths.data, &profile()?);
    match cli.command {
        Command::List { json: true } => println!("{}", everything(&store()?)?),
        Command::List { json: false } => {
            let store = store()?;
            store.notes()?.iter().for_each(print_line);
            for p in store.inbox()? {
                println!("inbox  {}: {}", p.note.name, p.note.about);
            }
        }
        Command::Profiles => setup::profiles(&paths)?.keys().for_each(|name| println!("{name}")),
        Command::Show { names } => {
            let store = store()?;
            for name in names {
                let entry = store.get(&name)?;
                println!("# {}\n{}", store.path(entry.space, &entry.note.name).display(), note::render(&entry.note));
            }
        }
        Command::Search { query } => {
            let entries = store()?.notes()?;
            search::rank(&entries, &query.join(" "), &[]).iter().take(20).for_each(|h| print_line(h.entry));
        }
        Command::Write { name, about, topics, kind, shared, replace } => {
            let space = if shared { Space::Shared } else { Space::Own };
            let draft = Draft {
                name,
                about,
                topics: vec![topics],
                kind,
                text: stdin()?,
                space,
                replaces: replace,
                why: String::new(),
            };
            report(store()?.remember(draft, asked(&paths))?, "saved");
        }
        Command::Forget { names } => {
            let store = store()?;
            for name in names {
                report(store.forget(&name, "", asked(&paths))?, "archived");
            }
        }
        Command::Restore { names } => decide(&paths, names, |name| store()?.restore(name))?,
        Command::Keep { names } => decide(&paths, names, |name| store()?.keep(name).map(drop))?,
        Command::Drop { names } => decide(&paths, names, |name| store()?.drop_proposal(name).map(drop))?,
        Command::Unused => {
            for (entry, last) in store()?.stale()? {
                println!(
                    "{}  {}: {}",
                    if last.is_empty() { "never     " } else { &last },
                    entry.note.name,
                    entry.note.about
                );
            }
        }
        Command::Check => {
            for entry in store()?.notes()? {
                if let Err(e) = store::check(&entry.note) {
                    println!("{}: {e}", entry.note.name);
                }
            }
        }
        Command::Retopic { old, new } => decide(&paths, vec![old], |old| {
            println!("{}", store()?.retopic(old, &new)?.join("\n"));
            Ok(())
        })?,
        Command::Match => {
            let entries = store()?.notes()?;
            let cwd = env::current_dir().unwrap_or_default();
            let picked = context::pick(&entries, &stdin()?, &context::project(&cwd.to_string_lossy()), &[]);
            picked.full.iter().for_each(|e| println!("full  {}", e.note.name));
            picked.named.iter().for_each(|e| println!("named {}", e.note.name));
        }
        Command::Hook { event } => {
            let profile = profile()?;
            // ~/.claude/settings.json also loads as project settings for another profile's session started in ~.
            if setup::detect(&paths)?.is_some_and(|here| here != profile) {
                return Ok(());
            }
            let input: Event =
                serde_json::from_str(&stdin()?).map_err(|e| Error::Refused(format!("hook input: {e}")))?;
            let store = Store::open(&paths.data, &profile)?;
            let added = match event {
                Hook::Start => Some(context::on_start(&store, &paths.sessions, &input)?),
                Hook::Prompt => context::on_prompt(&store, &paths.sessions, &input)?,
            };
            if let Some(text) = added {
                print!("{text}");
            }
        }
        Command::Mcp => serve(Server::new(store()?, session(&paths)))?,
        Command::Install { dir } => {
            let profile = named.ok_or_else(|| Error::Refused("name the profile with --profile".into()))?;
            Store::open(&paths.data, &profile)?;
            let dir = dir.canonicalize().map_err(|e| Error::Io(dir, e))?;
            let binary = env::current_exe().map_err(|e| Error::Io("engram".into(), e))?;
            setup::install(&paths, &profile, &dir, &binary)?;
            println!("Hooks added to {}. Register the server with:", dir.join("settings.json").display());
            println!("claude mcp add --scope user engram -- {} mcp --profile {profile}", binary.display());
        }
        Command::Uninstall => setup::uninstall(&paths, &profile()?)?,
        Command::Takeover { prompt, undo } => setup::takeover(&paths, prompt.as_deref(), undo)?,
    }
    Ok(())
}

/// The session of the agent that runs this, if one does.
fn session(paths: &Paths) -> Option<Session> {
    env::var("CLAUDE_CODE_SESSION_ID").ok().and_then(|id| Session::new(&paths.sessions, &id))
}

/// A person at a terminal always asked; an agent only when its user did.
fn asked(paths: &Paths) -> bool {
    env::var_os("CLAUDECODE").is_none() || session(paths).is_some_and(|s| s.asked())
}

fn decide(paths: &Paths, names: Vec<String>, act: impl Fn(&str) -> Result<()>) -> Result<()> {
    if !asked(paths) {
        return Err(Error::Refused("only the user decides this; ask first".into()));
    }
    names.iter().try_for_each(|name| act(name))
}

fn report(outcome: Outcome, done: &str) {
    match outcome {
        Outcome::Saved(name) => println!("{done} {name}"),
        Outcome::Waiting(name) => println!("{name} waits in the inbox"),
    }
}

fn print_line(entry: &Entry) {
    let space = if entry.space == Space::Shared { "shared" } else { "own   " };
    println!("{space} {}: {} [{}]", entry.note.name, entry.note.about, entry.note.topics.join(", "));
}

fn everything(store: &Store) -> Result<serde_json::Value> {
    let unused: Vec<String> = store.stale()?.into_iter().map(|(e, _)| e.note.name).collect();
    let mut notes = Vec::new();
    for entry in store.notes()? {
        let mut value = json!(entry);
        value["usage"] = json!(store.usage(&entry)?);
        value["unused"] = json!(unused.contains(&entry.note.name));
        value["path"] = json!(store.path(entry.space, &entry.note.name));
        notes.push(value);
    }
    Ok(json!({ "profile": store.profile(), "notes": notes, "inbox": store.inbox()?, "archive": store.archived()? }))
}

fn stdin() -> Result<String> {
    let mut text = String::new();
    io::stdin().read_to_string(&mut text).map_err(|e| Error::Io("standard input".into(), e))?;
    Ok(text)
}

#[tokio::main(flavor = "current_thread")]
async fn serve(server: Server) -> Result<()> {
    let failed = |e: String| Error::Refused(format!("mcp: {e}"));
    let running = server.serve(stdio()).await.map_err(|e| failed(e.to_string()))?;
    running.waiting().await.map(drop).map_err(|e| failed(e.to_string()))
}
