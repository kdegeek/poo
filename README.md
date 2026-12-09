<p align="center">
  <img src="docs/images/icon.png" alt="Poo" width="128">
</p>

<h1 align="center">Poo</h1>

<p align="center">
  Always have free disk space.
  <br>
  Built for heavy dev use: builds, caches, worktrees, simulators and SDKs.
</p>

<p align="center">
  <a href="https://poo.morajabi.com">Website</a>
  ·
  <a href="https://github.com/morajabi/poo/releases/latest/download/Poo.app.zip">Download</a>
  ·
  <a href="#install">Install</a>
  ·
  <a href="docs/mods.md">Rules and mods</a>
  ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

<p align="center">
  <a href="https://github.com/morajabi/poo/releases/latest"><img src="https://img.shields.io/github/v/release/morajabi/poo?sort=semver&label=release" alt="Latest release"></a>
  <a href="https://github.com/morajabi/poo/actions/workflows/ci.yml"><img src="https://github.com/morajabi/poo/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="#install"><img src="https://img.shields.io/badge/macOS-15%2B-black?logo=apple" alt="macOS 15+"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>

<p align="center">
  <img src="docs/images/overview.png" alt="The Poo window: free space, and what is not in use grouped by what a clean costs you" width="100%">
</p>
<p align="center">
  <img src="docs/images/menubar-expanded.png" alt="The menu bar panel: free space, one Clean button, the areas behind it" width="49%">
  <img src="docs/images/cli-overview.png" alt="The poo terminal UI overview" width="49%">
</p>

I got tired of agents getting stuck on "out of disk space" while I had 50 GB of unused
worktrees and duplicate builds. Yes, you can ask Claude or Codex to "clean some disk
space". poo gives them a CLI to do it 10x better, even without the app.

Install it, give it Full Disk Access, set up the skill for your agents and forget about it.

## Why poo

- **Made for people building stuff with agents**, not for general Mac cleanup. It finds
  unused git worktrees and the stale build caches duplicated across them.
- **Knows what is safe to delete.** It understands warm caches and active work, and backs
  up worktrees before removing them.
- **Fits your workflow.** CleanMyMac and Mole ship static, generic rules. poo's rules and
  checks are inspectable and editable from the config, CLI or app, and your agent can tailor
  them to your system for you.
- **Cleans on its own** with schedules, a low-disk trigger and agent hooks, so you never
  think about freeing disk manually again.
- **Open source**, with a CLI and MCP server so your LLM can analyze and free space within
  poo's safety rules.

## Install

**App:** [download Poo.app](https://github.com/morajabi/poo/releases/latest/download/Poo.app.zip)
and move it to Applications. macOS 15+, signed and notarized. Updates itself.

**CLI** (macOS and Linux):

```sh
curl -fsSL poo.morajabi.com/install | sh
```

Already have the app? Use **Poo › Install Command-Line Tool** instead.

**Homebrew:**

```sh
brew install morajabi/tap/poo             # CLI
brew install --cask morajabi/tap/poo-app  # Poo.app, with its CLI
```

Other builds are on the [releases page](https://github.com/morajabi/poo/releases/latest).

## Quick start

- **App:** open Poo, confirm your project folders, then press **Clean** and review the list.
- **CLI:** `poo setup`, then `poo` for the interactive view, or:

  ```sh
  poo plan stale              # preview what nothing is using
  poo clean --plan stale      # clean it, after you confirm
  ```

- **Agent:** `poo integration install all`, then ask your agent to
  *"set up poo for me with `poo setup --agent`"*.

## What it finds

Every worktree (yours, Claude Code's, Codex's, Conductor's) gets its own `target`, `.build`,
DerivedData, `node_modules` and `dist`. poo finds those, plus merged worktrees, old
simulators, toolchains and agent CLI versions, and checks each worktree for uncommitted
work and whether it landed. It also covers app, browser and system caches, logs, Docker and
Homebrew.

| | |
|---|---|
| ![Browse every item, with why it is there and what cleaning it costs](docs/images/browse.png) | ![Elsewhere on This Mac: snapshots, purgeable space and device backups Poo explains but leaves alone](docs/images/elsewhere.png) |
| ![Cleaning progress with a running total and Stop](docs/images/cleaning.png) | ![After a clean: freed space and what was backed up](docs/images/freed.png) |

## Tiers

| tier | meaning | cleaned by plans |
|---|---|---|
| junk | nothing to rebuild: logs, temp, crash reports | quick, stale, deep, emergency |
| cold | unused for days, orphaned, or its worktree landed | stale, deep, emergency |
| idle | builds of older checkouts, untouched for hours | stale, deep, emergency |
| warm | in active use | deep, emergency |
| hot | a build or its app is running | never |
| review | big downloads, unknown folders, uncommitted worktrees | never |
| protected | data, Docker volumes, projects you protected | never |

Schedules and the low-disk guard stop at `idle` by default. Nothing automatic ever touches
`review` or `protected`. Change what counts as safe in Settings or with `poo config`.

## Safety

- Nothing is deleted until you confirm it or turn on a schedule or hook.
- Worktrees are backed up first: uncommitted work is stashed, detached commits saved to a
  branch, small ignored files like `.env` copied aside. `poo backups` restores them.
- poo skips projects with a running build or agent, never deletes through a symlink or
  outside your home and temp folders, and never touches `.ssh`, Keychains or iCloud Drive.
  The one exception is a root you added on an external drive (`poo roots add
  /Volumes/SSD/dev`): build output and dependencies inside it clean as they do in home.
- Every clean is logged (`poo history`).
- No account. Error reports are off unless you turn them on, and never include paths or names.

## Routine cleanups

```sh
poo schedule add nightly    # every night: clean what nothing is using
poo schedule add guard      # below 5 GB free, clean until 20 GB are free
poo hooks install all       # agents clean a worktree once its work landed
```

## CLI

```
poo                         interactive terminal UI
poo scan [--full]           update the report
poo ls [bucket] [--tier unused] [--min 1G]
poo show <id|path>          why it is there and what it costs to rebuild
poo plan stale              preview a plan (quick, stale, deep, emergency)
poo clean <id>... | --plan stale [--dry-run] [--trash]
poo free 30G                least-regret items until 30 GB are free
poo growth                  what grew, and when the disk fills
poo rules explain <path>    which rule matches and why
```

Piped, every command prints JSON. `poo --help` lists everything.

## For coding agents

```sh
poo integration install all   # skill + MCP for Claude Code, Codex, Cursor, Gemini CLI and more
```

Agents can inspect, plan and clean up to the tier you allow
(`agents.auto_clean_max_tier`, `cold` by default). Anything above needs your approval.

## Rules and mods

Everything poo knows is about 650 rules in plain TOML, covering Apple, JS, Python, Rust,
Go, JVM, Docker, local models, agent tools and macOS caches. Settings live in
`~/.config/poo/config.toml`. To add or override rules, see [docs/mods.md](docs/mods.md).
`poo suggest` drafts rules for big folders nothing explains yet, and `poo mods submit`
shares one as a pull request after showing you what is sent.

## Development

```sh
cargo build --release          # CLI
./scripts/build-app.sh         # dist/Poo.app with the CLI bundled
```

See [CONTRIBUTING.md](CONTRIBUTING.md) and [docs/releasing.md](docs/releasing.md).

## License

[MIT](LICENSE)
