# Working on poo

- `src/` is the Rust engine and CLI (`poo`), including the MCP server (`src/mcp.rs`).
  `app/` is the SwiftUI menu bar and window app; it only talks to the CLI.
- All knowledge lives in `rules/core/*.toml` (the built-in mod). Prefer adding or
  fixing rules there over special cases in code. New behavior that rules cannot
  express becomes a provider (`src/providers/`) that rules opt into.
- The safety floor is in `src/clean.rs::floor_check`. Never weaken it from a mod or
  config path. Its single exception: below a root from the user's own config file that sits
  on a mounted non-boot volume (`/Volumes/<name>/...`, see `safe_configured_roots`), standard
  mode cleans as it does in home, two or more levels down, with every other check intact.
- The JSON shapes in `src/model.rs` are a contract with the app (`app/Sources/Poo/Model.swift`)
  and agents. Additive changes only; bump `SCHEMA` for breaking ones.
- Test against real disks read-only: `POO_HOME=$(mktemp -d) cargo run --release -- scan`.
  For deletion tests, build a sandbox in `$TMPDIR`, use a fresh `POO_HOME`, and run
  `poo scan --root <sandbox>`: it walks only that folder (no global caches, no providers).
  Clean sandbox items by id; never `clean --plan`, which works from the whole report.
- `cargo test`, `cargo run -- mods validate --text`, `swift build --package-path app`.
- Commit messages are lowercase and scoped: `rules: ...`, `cli: ...`, `app: ...`.
