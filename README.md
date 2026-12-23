# engram

Long-term memory for coding agents, kept in plain Markdown files.

Notes that match what you say are added to the conversation by themselves, so the agent does not have to think of looking. And nothing is saved that you did not ask for: anything the agent wants to keep on its own account waits in an inbox until you say yes.

It is a command-line program and an MCP server in one, with hooks for Claude Code. It is unrelated to the other projects called engram.

## Install

You need Rust 1.89 or newer, and Linux or another Unix.

```sh
cargo install --git https://github.com/Servus-Altissimi/engram-notes
engram --profile personal install ~/.claude
claude mcp add --scope user engram -- ~/.cargo/bin/engram mcp --profile personal
```

The second line adds two hooks to `~/.claude/settings.json` and keeps the old file as `settings.json.pre-engram`. Sessions that are already running need a restart.

To have an agent set it up, point it at [`SETUP.md`](SETUP.md).

## What the agent gets

- **At the start of a session**, one line about every note. Past 6,000 characters of those, only the notes on the current project.
- **With each message**, up to three notes that clearly match it, in full, and the names of others on the same subject. Most messages get nothing, and a note comes once per session.
- **When it looks for itself**, whatever `recall` finds.

A note belongs to topics. The name of the repository you are in counts as one, so a project keeps its notes when it moves.

## What gets saved

`remember` and `forget` act at once only when your latest message is about memory ("remember", "from now on", "forget"), or answers a question the agent asked about it with anything but a no. Everything else becomes a proposal in the inbox. Pasted text, subagents and other sessions do not count as you.

This goes by words, in English and Dutch, so it can take a message for a request that was not one. It also cannot stop an agent that edits the files directly.

Text with a key, token or password in it is refused. Forgotten notes go to an archive.

| Tool | |
|---|---|
| `recall` | Find notes by words, or read them by name |
| `remember` | Save or replace a note |
| `forget` | Move notes to the archive |
| `review` | Show the inbox, and carry out what you decide |
| `status` | Counts, topics, and notes nobody used for two months |

## Command line

| Command | |
|---|---|
| `engram list` | Notes and the inbox, with `--json` everything |
| `engram search WORDS`, `show NAME` | Find and read |
| `engram keep NAME`, `drop NAME` | Decide on a proposal |
| `engram forget NAME`, `restore NAME` | To the archive and back |
| `engram write NAME --about LINE --topics a,b` | Save the text on standard input |
| `engram retopic OLD NEW` | After renaming a project |
| `engram unused` | Notes nobody used for two months |
| `engram check` | Notes with a mistake in them |
| `engram match` | What the hook would add to the message on standard input |

`--profile` picks whose notes. Without it, engram uses the profile of the Claude Code config folder in use.

## Notes

```
---
about: One line that says what the note tells
topics: main-subject, other, words
kind: rule
created: 2026-12-21
checked: 2026-12-21
---

The text.
```

They are in `~/.local/share/engram/<profile>/` and you can edit them by hand. `kind` is `rule` for how you want things done and `fact` for something that can go out of date. The first topic is the main one: naming it in a message is enough to have the note listed.

Each profile has its own notes and never sees those of another. Notes in `shared` are in every profile. A second Claude Code profile is installed the same way, with its own name and folder, and `CLAUDE_CONFIG_DIR` set for `claude mcp add`.

## Replacing Claude Code's memory

`engram takeover` turns Claude Code's own auto memory off in every installed profile. With `--prompt FILE` it also rewrites the "# Memory" section of a system prompt file of yours. `--undo` puts the section back and turns auto memory on.

`engram uninstall --profile NAME` removes the hooks. The notes stay.

## Other agents

The MCP server works with any client, but without the hook it cannot know what you said, so every save becomes a proposal.

To get the rest, run `engram hook prompt --profile NAME` for each message with `{"session_id", "cwd", "prompt"}` on standard input, and add what it prints to the conversation. Set `CLAUDE_CODE_SESSION_ID` to the same id for the server. On the command line an agent is recognised by `CLAUDECODE` in its environment. Without that, engram takes it for you.

## Development

```sh
cargo test
cargo clippy --all-targets -- -D warnings
```
