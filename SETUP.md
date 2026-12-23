# Setup: engram

Set this up for me. This is a Rust program that gives agents long-term memory: Markdown
notes, an MCP server, and hooks that bring up the notes that fit a message. Do the
following from the directory this file is in.

## 1. Prerequisites

- Rust 1.89 or newer (`cargo`). If missing, install from https://rustup.rs
  (`curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`).
- Claude Code for the hooks. Without it, skip `engram install` below: the server still
  works, and every note it saves waits in the inbox for me.

## 2. Install

```sh
cargo install --path .
engram --profile personal install ~/.claude
```

`install` adds two hooks to `settings.json` in that folder and keeps the old file as
`settings.json.pre-engram`. Show me what it changed.

## 3. Register

Add a stdio server to the config of the MCP client I use:

```json
"engram": {
  "command": "/home/me/.cargo/bin/engram",
  "args": ["mcp", "--profile", "personal"]
}
```

Back up the config first and leave the other servers as they are. Use full paths.

## 4. Verify

Restart the client and call `status`. Then ask me for a first note, save it with
`remember`, and check that it says `saved: true`. Never write the note files yourself.
