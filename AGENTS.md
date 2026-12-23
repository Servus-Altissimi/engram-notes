# Notes for agents

To install engram for someone, follow `SETUP.md`. This file is for changing it.

- `src/store.rs` has the notes, inbox and archive, `src/note.rs` the file format,
  `src/search.rs` the ranking. `src/context.rs` is what the hooks add,
  `src/session.rs` whether the user asked, `src/setup.rs` the settings files.
  `src/server.rs` has the tools and `src/main.rs` the commands.
- Nothing changes in the store unless the user asked. A tool or command that changes it
  goes through `asked`, or leaves a proposal.
- When in doubt whether the user asked, they did not. A failure counts as no.
- `automatic` lists the messages that programs send. They never count as the user.
- The prompt hook runs on every message, so keep it fast and let it add little.
- Changes to the store hold `lock`, since several sessions share it.
- `edit` keeps the key order and a copy of a settings file. Never write one another way.
- Never print a secret that `src/secret.rs` found.
- Tests run in a temporary `ENGRAM_HOME`. Never run the program on real notes to try
  something out.
- Tokens in tests are obvious fakes, and the notes in them made up.

Before you are done:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```
