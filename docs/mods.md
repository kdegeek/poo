# Mods

Everything poo knows comes from mods: which folders are build output, which caches are
safe, how worktrees and simulators are found, and how each kind of item is cleaned.
poo's own knowledge ships as the built-in `core` mod, written in the same format you
use. You (or your coding agent) can add rules, override any field of a built-in rule,
disable rules, add scan roots and write custom providers and guards in any language.

The one thing a mod cannot change is the **safety floor** (see the end of this page).

## Where mods live

| Location | Purpose |
|---|---|
| built in (`rules/core/*.toml` in the repo) | the `core` mod, embedded in the binary |
| `~/.config/poo/mods/<id>/` | user and agent mods, loaded in id order |
| `~/.config/poo/config.toml` | roots, project policies, disabled rules, per-rule overrides, what is safe to delete (`[safety]`), tier windows, and Poo.app's own settings |

`poo mods new <id>` scaffolds a mod. `poo mods validate` checks every mod and prints
precise errors. `poo rules explain <path>` shows which rule matches a path and why.

## Layout

```
~/.config/poo/mods/team/
  mod.toml          # manifest
  *.toml            # any number of rule files
  bin/              # optional executables used by exec providers and guards
```

`mod.toml`:

```toml
id = "team"
name = "Team rules"
version = "0.1.0"
description = "Extra build folders our monorepo produces"
priority = 10            # higher priority wins when two mods define the same rule id
```

## Buckets

Buckets are the top-level sections you see in the app, the CLI and MCP. They are mod
data too, so you can rename, reorder, recolor, hide, add or merge them.

```toml
[[bucket]]
id = "build"
name = "Build output"
order = 10
color = "#E8833A"          # chart color
symbol = "hammer"          # SF Symbol name used by the app
description = "Compiled output inside your projects and worktrees"
```

Move a rule to another bucket with `bucket = "..."` in an override, or add a new bucket
and point rules at it. `poo buckets` lists, adds, edits and removes buckets from the
command line (`poo buckets set build --name "Builds" --order 1`), which writes to
`config.toml` so built-in defaults stay untouched. Hidden buckets still count toward the
total under "Hidden".

## Rules

Every rule file holds `[[rule]]` tables. A rule with an id that already exists
(for example `rust.target`) **overrides only the fields you set**.

```toml
[[rule]]
id = "rust.target"
name = "Rust target directories"
bucket = "build"           # top-level bucket id (see Buckets)
group = "Rust"             # subsection shown inside the bucket
kind = "artifact"          # artifact | path | provider
names = ["target"]         # directory names (globs allowed) to match while walking roots
parent_any = ["Cargo.toml"]          # parent folder must contain one of these entries
children_any = ["debug", "release", "CACHEDIR.TAG", ".rustc_info.json"]
cost = "rebuild"           # none | rebuild | redownload | data
rebuild = "cargo build"    # shown to users and agents
warm_days = 14             # touched within N days counts as warm (in use)
description = "Compiled Rust output. Rebuilds on the next cargo build."
action = "delete"          # delete | trash | command
```

### Kinds

- `artifact` matches directories found while walking your dev roots and agent worktree
  homes. Matching uses the directory name plus entries of the parent and of the
  directory itself, which poo has already read, so matchers are free.
  Fields: `names`, `parent_any`, `parent_all`, `parent_none`, `children_any`,
  `children_all`, `children_none`, `path_contains`, `path_excludes`.
- `path` matches fixed locations. `paths` take `~`, `$TMPDIR` and globs; each match is
  one item. `each = true` lists the **children** of each match as separate items instead
  (every folder in `~/Library/Caches`). `files = true` includes files among those
  children, `extensions` restricts them, `exclude` skips names (globs), `min_age_days`
  keeps only entries untouched for a while, `min_bytes` drops small ones,
  `contents = true` cleans what is inside but keeps the folder, `system = true` allows a
  location outside your home folder.
  An exact path in one rule beats the same path produced by another rule's `each`, and a
  path claimed by a more specific rule is subtracted from its parent's size.
- `provider` asks a provider for items. Built-in providers: `git-worktrees`,
  `git-ignored`, `xcode-derived-data`, `simulator-devices`, `simulator-runtimes`,
  `docker`, `homebrew`, `versions`, `exec`. Providers take parameters under `params`.
  `versions` lists old versions in `params.path`, keeping the one any `params.active`
  symlink points into and the newest `params.keep` others.

Matching extras for any kind:

- `ignored = true` (artifact rules) only matches when git ignores the folder, so
  generic names like `dist` or `build` never hit committed folders.
- `running_apps = ["Google Chrome"]` makes items hot while one of those processes runs.
- `tier = "review"` forces a tier (for example archives you should look at first).
- `recommend` is advice shown to people and agents.
- `tags = ["needs-permission"]` marks locations macOS protects (browser profiles,
  Safari, Mail, Messages, device backups, other apps' containers). poo only reads them
  when it has Full Disk Access, so a scan never triggers a permission prompt or a
  "Data Access Blocked" notice; `poo rules enable <id>` turns one on anyway.

### Writing safe rules

Core follows these conventions, and mods should too:

- **Generic names need proof.** `build`, `dist`, `out`, `lib`, `site`, `vendor`,
  `release`, `ios`, `android` match only with a marker in the parent (`parent_any`), a
  telltale child (`children_any`) and `ignored = true`, so a committed folder never
  matches.
- **Exclude the source tree.** A rule that matches any folder by its contents (`names =
  ["*"]`) adds `children_none` for the files only sources have: `cmake.build` refuses a
  folder with `CMakeLists.txt` (an in-source build), `python.conda-env` refuses a whole
  conda install.
- **Split by permission.** If some paths of a rule are protected and others are not,
  make two rules so the open part still works without Full Disk Access
  (`browser.chrome-cache` and `browser.chrome-profile-caches`).
- **Toolchains and model weights get `tier = "review"`.** Language versions, SDKs,
  board cores and models are large, slow to fetch again and often pinned by projects.
- **`cost = "data"` for anything a person made or cannot fetch again** (transcripts,
  local databases, VM disks, notebooks' checkpoints). It is shown, never planned.
- **Guard apps that hold their caches open** with `running_apps`.

### Cost and tiers

`cost` says what you pay to get the space back as it was:

| cost | meaning |
|---|---|
| `none` | junk: logs, temp, crash reports, unavailable simulators |
| `rebuild` | regenerated by a build (target, .build, DerivedData) |
| `redownload` | fetched again by a package manager (node_modules, cargo registry) |
| `data` | real data (Docker volumes, model weights you pulled, transcripts); never in plans |

poo combines cost with activity into a tier for each item:

| tier | meaning | in plans |
|---|---|---|
| `junk` | cost `none` | Quick, Not in use, Deep, Emergency |
| `cold` | untouched for longer than `warm_days`, orphaned, or its worktree's work already landed (merged, squash- or rebase-merged, or its PR merged) and the checkout has been quiet for `scan.landed_idle_hours` | Not in use, Deep, Emergency |
| `idle` | nothing uses it now: builds of agent worktrees nobody has open for `scan.worktree_idle_hours`; builds of checkouts other than your `scan.keep_recent_checkouts` newest per repo, untouched for `scan.idle_hours`; landed worktrees with leftover commits or edits; or anything untouched for `idle_days` with nobody working there | Not in use, Deep, Emergency |
| `warm` | in active use (recent, or an agent, editor or shell is open in that checkout) | Deep, Emergency |
| `hot` | in use now (a build tool runs there, an app that owns it is open, touched in the last hour) | never |
| `review` | needs a human look (unknown ignored folder, worktree with uncommitted work) | never |
| `protected` | never cleaned without `--danger` (data, protected projects) | never |

### Risks and modes

Every item carries `risks`. Each risk names the mode that may clean it anyway:

| mode (JSON) | CLI flag | allows |
|---|---|---|
| `safe` | (default) | items without risks; plans and schedules only ever use this |
| `in-use` | `--include-in-use` | `recent`, `agent-active`, `review`, `whole-checkout`, `dirty` (poo stashes the real changes first, never build output) |
| `dangerous` | `--dangerously-include-protected` | `build-running`, `app-running`, `data`, `protected`, `unreachable-commits` (saved to a `poo/<name>` branch first), paths outside your home folder except system trees |

Status labels people see: junk, unused (cold), idle, in use (warm), active now (hot), check
first (review), kept (protected).

## Backups

Before removing a worktree poo copies small ignored files (`.env`, `Local.xcconfig`) into a
dated folder (`~/.local/state/poo/backups/2026-11-15/194407-<name>`). Other ignored content
goes with the worktree. With `backup.ignored_data = true` (off by default) poo also copies
ignored folders and large ignored files no artifact rule calls build output (run output,
notes, saves); together they must fit in `backup.max_total_bytes` (50 MB), and a worktree
holding more stays (risk `ignored-data`) until `--dangerously-include-protected` erases it,
so give recurring tool or scratch folders a rule in your mod. It also stashes uncommitted
work when you chose `--include-in-use`, and saves detached commits to a `poo/` branch.
Every one is recorded: `poo backups` lists them, `poo backups restore <id>` copies files
back, `poo backups prune <id>|--older-than 30d` removes them. File backups have a budget
(`backup.max_backup_bytes`, 2 GB) and an age limit (`backup.auto_prune_days`, 90); stashes
and branches stay until you prune them unless `backup.auto_prune_git = true`.
`backup.use_trash = true` moves deleted folders to the Trash instead.

## Agent hooks (opt-in)

`poo hooks install claude|codex|antigravity|all` adds a hook (Claude Code `SessionEnd`, Codex and Antigravity `Stop`)
that runs `poo hook agent-done` in the background when an agent finishes in a linked
worktree. With `hooks.on_agent_done = "landed"` (default) poo cleans that worktree's build
output once its commits are in the main branch; `"always"` cleans after every Claude Code
session in a worktree. `hooks.remove_landed_worktrees = true` also removes the landed,
clean worktree. Never the main checkout. `poo hooks uninstall all` removes them.
`poo config keys` lists every setting with its default.

### Tags and stacks

`tags = ["rust", "build-output"]` group rules into packs that can be switched on or off
together: `poo rules disable --tag games`, `poo rules enable --stack android`, also
`--group` and `--bucket`. `stacks = ["rust"]` tells poo which stack a rule belongs to so the
app and CLI show what is relevant to the machine (`poo rules ls --hits` lists rules that
matched something). Rules with `enabled = false` are opt-in packs.

Project policies (`poo projects set <path> active|stale|protected`) move every item of a
project up or down.

### Actions

- `delete` removes the folder (fast: it is renamed into poo's graveyard first and
  erased in the background).
- `trash` moves it to the macOS Trash.
- `command` runs `command = ["xcrun", "simctl", "delete", "{id}"]` where `{path}`,
  `{id}` and `{name}` are replaced with item fields.

## Plans

Recommended plans are data too. Core ships `quick`, `stale`, `deep` and `emergency`.

```toml
[[plan]]
id = "weekly"
name = "Weekly tidy"
order = 15
description = "Junk plus cold build output, never caches"
tiers = ["junk", "cold"]
max_cost = "rebuild"
exclude_buckets = ["caches"]
```

`greedy = true` with `target_free_percent` (or `poo free 30G`) picks the least
regrettable items (safest tier, cheapest cost, longest unused) until the target is met.
Override a built-in plan from config with `[plan_overrides.stale]`.

## Stacks

`[[stack]] id = "rust" markers = ["Cargo.toml"]` tells poo what a project is built with.
Stacks show up in `poo projects`, help agents reason about rebuild costs, and decide
which rule packs the app offers: a rule whose `stacks` you never use stays out of the way.
Core ships about 96 stacks, from Rust, Swift and Node to Lean, PlatformIO and Electron;
`poo catalog` lists them.

`tools = ["cargo", "rustc"]` names the build tools that write a stack's build output. poo
uses them to tell which items a running build is not using, and stays on the safe side
whenever it cannot tell:

- Anything the build runs in or names in its arguments is in use: its working folder, the
  folders its flags point at (`make -C`, `--manifest-path`, `-project`), and every path it
  passes (`-o`, `-I`, `-derivedDataPath`, `SYMROOT=`, compiler response files,
  `CARGO_TARGET_DIR`).
- Everything else in its checkout stays in use too, except build output of the build's own
  toolchain (rules in the `build` and `xcode` buckets whose stacks name the tool):
  - a tool that said where this kind of output goes does not use other copies of it:
    `xcodebuild -derivedDataPath .dd-a` leaves `.dd-b` alone, `cargo --target-dir`
    another `target/`, and a compiler with `-o` everything it did not name;
  - in stacks marked `isolated = true` (SwiftPM), a build uses only output at or
    above its folder: `swift build` in one package leaves its sibling's `.build`.
- Another toolchain's output stays in use (Xcode may link a Rust staticlib from `target/`,
  `go:embed` may read `web/dist`), and so do dependencies and caches (Xcode run-script
  phases and Gradle read `node_modules` in React Native apps). So does everything near a
  build whose arguments poo could not read, and everything in a checkout where a tool that
  runs anything is at work (make, ninja, bazel, buck2, turbo, nx, fastlane).

poo sees through interpreters: `node .../npm-cli.js` is npm, `ruby .../pod` is pod,
`java ...GradleDaemon` is gradle, `python -m pip` is pip, `arm-none-eabi-gcc` is gcc. Name
tools as they appear that way.

Only the core mod narrows this check. Tools a mod adds to a stack count as builds but never
free anything; a stack may not name an interpreter, shell or agent (node, zsh, claude) or a
tool that runs anything; and a core rule that a mod or config changed is no longer scoped.

## Launchers

`[[launcher]]` entries tell "Ask your agent" how to hand a prompt to a coding agent.
`kind = "terminal"` runs `command` in the item's folder (`{prompt}` is replaced),
`kind = "url"` opens `url`. `detect` lists commands and `detect_app` app bundles that
must exist for the launcher to show. Core ships Claude Code, Codex, Cursor (app and
CLI), Gemini, OpenCode, Copilot CLI, Qwen Code, Factory Droid, Goose, Kiro CLI and the
Claude app.

```toml
[[launcher]]
id = "my-agent"
name = "My agent"
kind = "terminal"
command = ["my-agent", "--prompt", "{prompt}"]
detect = ["my-agent"]
order = 200
```

## Schedules

Schedules live in `config.toml` and are managed with `poo schedule` (presets: nightly,
quick, guard, weekly) or the MCP `schedules` tool. A launchd agent
(`com.morajabi.poo.scheduler`) wakes poo every 15 minutes; due schedules rescan, evaluate
their plan with their filters, and clean in standard mode.

```toml
[[schedule]]
id = "nightly"
plan = "stale"
every = "1d"
at = "03:30"
exclude_buckets = ["ai"]
exclude_tags = ["browsers"]
max_bytes = "200G"

[[schedule]]
id = "guard"
plan = "emergency"
every = "30m"
when_free_below = "10%"
target_free = "20%"
```

## Exec providers

An exec provider is any executable that prints JSON. Agents use this to teach poo about
tools it does not know.

```toml
[[rule]]
id = "team.big-fixtures"
name = "Downloaded test fixtures"
bucket = "build"
group = "Fixtures"
kind = "provider"
provider = "exec"
params.command = ["bin/list-fixtures.sh"]
cost = "redownload"
```

The command prints:

```json
{"items": [{"path": "/Users/me/dev/app/fixtures/cache", "name": "fixtures cache",
            "bytes": 123456, "last_used": 1731600000, "cost": "redownload"}]}
```

`bytes` is optional (poo measures when missing).

## Guards

Guards veto cleaning. They run right before poo deletes anything.

```toml
[[guard]]
id = "team.running-file"
description = "Skip projects with an active build listed in .running"
kind = "file-nonempty"     # file-nonempty | process | exec
file = "{project}/.running"
```

`process` guards list process names (`names = ["xcodebuild", "cargo"]`) and block items
whose project contains the working directory of such a process. `exec` guards get the
item as JSON on stdin and exit non-zero to block, printing a reason.

## Roots and worktree homes

```toml
[[root]]
path = "~/work"            # extra dev root to walk

[[worktree_home]]
path = "~/.codex/worktrees"
agent = "codex"
```

## Config file

```toml
# ~/.config/poo/config.toml
roots = ["~/dev", "~/Developer"]
disabled_rules = ["system.downloads-installers"]
disabled_mods = []

[rule_overrides."rust.target"]
warm_days = 7
bucket = "rust"

[[bucket]]                  # add or override buckets from config too
id = "rust"
name = "Rust"
order = 5

[bucket_overrides.system]
hidden = true

[projects."/Users/me/dev/old-app"]
policy = "stale"           # active | stale | protected | auto

[agents]
auto_clean_max_tier = "cold"   # MCP may clean junk and cold without asking

[safety]
auto_max_tier = "idle"         # schedules and the guard: junk | cold | idle (default) | warm
keep = ["~/dev/data-app/fixtures"]            # never cleaned
check_first = ["bucket:models", "rule:docker.*"]  # only when you pick it
disposable = ["~/scratch/**", "tag:logs"]     # unused as soon as nothing uses it

[scan]                         # when things count as active, idle or unused
hot_minutes = 60
warm_days = 7
idle_days = 3
pace = "default"               # relaxed doubles every window, eager halves

[menubar]
show = true                    # Poo.app follows these too, live

[app]
overview_items = "all"         # all | not_in_use

[updates]
check = true                   # also Poo.app's automatic update checks
auto = true
```

`[safety]` entries are folders (with everything inside them, and any parent whose removal
would take them), globs, `bucket:<id>`, `rule:<id>` (globs allowed) or `tag:<tag>`.
Change them with `poo config add|rm <key> <entry>`, reset any key with `poo config unset`,
and open the file with `poo config edit`. A mod can add rules and change their windows;
only config.toml (yours) can keep, check first or mark disposable.

## Share a rule

Rules that help you probably help others. The loop:

1. `poo suggest` lists big folders no specific rule explains: git-ignored folders in projects,
   `~/Library/Caches` and `~/.cache` folders only the catch-all rules cover, and big dot or
   Application Support folders. `poo suggest --write mine` drafts a disabled rule for each
   into the mod `mine`.
2. Fill in the TODOs, check with `poo rules explain <path>`, set `enabled = true`.
3. `poo mods lint` runs the safety lint (paths under `~` or `$TMPDIR`, nothing on the never
   list, generic names with markers, descriptions and stacks set).
4. `poo mods submit mine` removes personal details, shows the exact files and pull request
   text, saves them under `~/.local/state/poo/submissions/`, and with your yes opens a pull
   request through `gh`. Without `gh` it prints prefilled GitHub links. `--dry-run` only shows,
   `--no-evidence` leaves out sizes, tool versions and fixtures, `--json` is for agents.

New rules go to the core file for their stack, or `rules/core/contrib-<name>.toml` when no
file fits. Changes to built-in rules go to `rules/proposals/` for a maintainer to fold in.
Matcher fixtures go to `tests/rule-fixtures/`. [CONTRIBUTING.md](../CONTRIBUTING.md) has the
conventions reviewers check.

## Safety floor

These checks run for every item and no mod or config can turn them off:

- Only paths inside your home folder, your temp folder, or rule-declared system cache
  folders, never the home folder itself, a dev root, or a parent of one.
- Never a symlink, never a path through `.ssh`, `.gnupg`, `Keychains`, `Mobile Documents`
  or `.Trash` of another volume, never anything named like `.env`.
- Project artifacts must not contain a `.git` entry; whole worktrees are only removed
  through `git worktree remove`, which refuses uncommitted changes.
- The item is re-checked against its rule immediately before cleaning.
- Items a running build process may be using are skipped (see Stacks for how poo tells),
  whatever guards a mod or config turns off.
  The process list is read again during long cleans.
