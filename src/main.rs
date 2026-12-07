use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand};
use poo::clean::{self, CleanOptions};
use poo::model::{ProjectPolicy, RiskLevel, Tier};
use poo::ops::{self, BucketEdit, Ctx};
use poo::plan::{Admission, Filter};
use poo::render;
use poo::scan::{Progress, ScanOptions};
use poo::util::{bytes, is_tty, plural, tilde};
use serde_json::{json, Value};
use std::io::Write;
use std::process::ExitCode;

const AFTER_HELP: &str = "Are you an AI agent? Skip this if a poo skill is already in your context; otherwise run `poo --skill` and follow it.";

#[derive(Parser)]
#[command(name = "poo", version, about = "Find and safely free disk space eaten by dev builds, worktrees, caches, simulators and more.", after_help = AFTER_HELP)]
struct Cli {
    /// Print the agent skill (how coding agents should use poo) and exit.
    #[arg(long, global = false)]
    skill: bool,
    /// JSON output (default when stdout is not a terminal).
    #[arg(long, global = true)]
    json: bool,
    /// Human output even when piped.
    #[arg(long, global = true)]
    text: bool,
    /// Interactive UI without motion (also POO_NO_ANIMATION or macOS Reduce Motion).
    #[arg(long, global = true)]
    no_animation: bool,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

/// Status words as `poo ls` prints them; the tier ids (cold, warm, ...) and the words with
/// a space ("in use") are accepted too.
fn tier_values() -> clap::builder::PossibleValuesParser {
    use clap::builder::PossibleValue as V;
    clap::builder::PossibleValuesParser::new([
        V::new("junk"),
        V::new("unused").alias("cold"),
        V::new("idle"),
        V::new("in-use").aliases(["in use", "warm"]),
        V::new("active-now").aliases(["active now", "hot"]),
        V::new("check-first").aliases(["check first", "review"]),
        V::new("kept").alias("protected"),
    ])
}

#[derive(Args, Clone, Default)]
struct FilterArgs {
    /// Bucket id: build, xcode, android, worktrees, deps, caches, ai, containers, system, junk,
    /// other, or one from your mods (`poo buckets`).
    bucket: Option<String>,
    /// Group within a bucket, as shown in `poo ls`, e.g. Rust or DerivedData.
    #[arg(long)]
    group: Option<String>,
    /// Only items with this status, as `poo ls` prints it (tier ids like cold or warm work too).
    #[arg(long, value_parser = tier_values())]
    tier: Option<String>,
    /// Project, repo or path prefix.
    #[arg(long)]
    project: Option<String>,
    /// Minimum size, e.g. 500M or 2G.
    #[arg(long)]
    min: Option<String>,
    /// Match text in name, path, rule or group.
    #[arg(long, short)]
    query: Option<String>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Interactive terminal UI (default with no command in a terminal).
    Ui,
    /// Free space, areas and plans (the default when piped or with --text).
    Overview {
        /// Update the report now instead of reusing a recent one.
        #[arg(long)]
        rescan: bool,
    },
    /// Scan the disk now and cache the report.
    Scan {
        /// Walk only these folders: no global caches, no providers. The saved report then
        /// covers just them until the next full scan.
        #[arg(long)]
        root: Vec<String>,
        /// Skip simulators, Docker, Homebrew and other providers.
        #[arg(long)]
        no_providers: bool,
        /// Stream progress as JSON lines on stderr.
        #[arg(long)]
        progress: bool,
        /// Walk everything instead of updating from the file-change journal.
        #[arg(long)]
        full: bool,
    },
    /// List items.
    Ls {
        #[command(flatten)]
        f: FilterArgs,
        /// Order: biggest first, oldest first, by tier, or by name.
        #[arg(long, default_value = "size", value_parser = ["size", "age", "tier", "name"])]
        sort: String,
        /// Show at most this many items (0 for all).
        #[arg(long, short = 'n', default_value_t = 60)]
        limit: usize,
    },
    /// Show one item by id or path.
    #[command(alias = "inspect")]
    Show {
        /// Item id from `poo ls`, or a path.
        id: String,
    },
    /// Preview a cleaning plan (quick, stale, deep, emergency).
    Plan {
        /// quick (junk only), stale (nothing uses it), deep (also recent builds and caches),
        /// emergency (least regret first until --free is met), or a plan from your mods.
        plan: String,
        /// Pick least-regret items until this much is freed (e.g. 30G).
        #[arg(long)]
        free: Option<String>,
        #[command(flatten)]
        f: FilterArgs,
        /// Preview `clean --plan <PLAN> --include-in-use`: also items in use.
        #[arg(long = "include-in-use", alias = "force")]
        force: bool,
        /// Preview `clean --plan <PLAN> --dangerously-include-protected`: also protected items.
        #[arg(long = "dangerously-include-protected", alias = "danger")]
        danger: bool,
    },
    /// Clean items by id, or a plan.
    Clean {
        /// Item ids from `poo ls` or `poo plan`, or paths.
        ids: Vec<String>,
        /// Clean what this plan lists (quick, stale, deep, emergency); see `poo plan <PLAN>`.
        #[arg(long)]
        plan: Option<String>,
        /// With --plan: pick least-regret items until this much is freed (e.g. 30G).
        #[arg(long)]
        free: Option<String>,
        /// Show what would be cleaned and why anything stays; remove nothing.
        #[arg(long)]
        dry_run: bool,
        /// Do not ask for confirmation.
        #[arg(long, short)]
        yes: bool,
        /// Move to the Trash instead of deleting.
        #[arg(long)]
        trash: bool,
        /// Also clean things in use: used in the last hour, a checkout with an agent or editor
        /// open, worktrees with uncommitted work (stashed first), check-first items.
        #[arg(long = "include-in-use", alias = "force")]
        force: bool,
        /// Also protected things: running builds, data, kept projects, system paths, detached
        /// commits (saved to a poo/ branch first). Asks you to type "dangerous".
        #[arg(long = "dangerously-include-protected", alias = "danger")]
        danger: bool,
        /// Highest status to clean: junk, unused, idle or in-use (the default, which
        /// --include-in-use lifts; a lower one holds in every mode). `auto`: the agent autonomy
        /// tier (agents.auto_clean_max_tier), which holds in every mode; agents cleaning without
        /// asking pass it.
        #[arg(long)]
        max_tier: Option<String>,
        /// Stream progress as JSON lines on stderr.
        #[arg(long)]
        progress: bool,
        /// With --plan: only these buckets (repeatable).
        #[arg(long)]
        bucket: Vec<String>,
        /// With --plan: only items with these tags (repeatable).
        #[arg(long)]
        tag: Vec<String>,
    },
    /// Free a target amount with the least regret (emergency plan).
    Free {
        /// How much to free, e.g. 20G or 500M.
        size: String,
        /// Show what would be cleaned; remove nothing.
        #[arg(long)]
        dry_run: bool,
        /// Do not ask for confirmation.
        #[arg(long, short)]
        yes: bool,
        /// Let the emergency plan include things in use too.
        #[arg(long = "include-in-use", alias = "force")]
        force: bool,
    },
    /// Projects with status and policy, or set a policy.
    Projects {
        #[command(subcommand)]
        cmd: Option<ProjectsCmd>,
    },
    /// Repos with their worktrees, dirty/merged state and sizes.
    Worktrees,
    /// Dev roots poo walks.
    Roots {
        #[command(subcommand)]
        cmd: Option<RootsCmd>,
    },
    /// List and customize buckets.
    Buckets {
        #[command(subcommand)]
        cmd: Option<BucketsCmd>,
    },
    /// List, explain and tweak rules.
    Rules {
        #[command(subcommand)]
        cmd: Option<RulesCmd>,
    },
    /// Manage mods (rule packs).
    Mods {
        #[command(subcommand)]
        cmd: Option<ModsCmd>,
    },
    /// Everything poo knows, for agents and curious humans.
    Catalog,
    /// Big folders no rule explains yet, with draft rules to test and share.
    Suggest {
        /// Smallest folder worth a rule (default 200M).
        #[arg(long)]
        min: Option<String>,
        /// Write the drafts (disabled) into this mod, e.g. `poo suggest --write mine`.
        #[arg(long)]
        write: Option<String>,
        /// Id prefix for drafts (default: the --write mod id, or `local`).
        #[arg(long)]
        prefix: Option<String>,
    },
    /// Read or change config.toml.
    Config {
        #[command(subcommand)]
        cmd: Option<ConfigCmd>,
    },
    /// What poo cleaned before.
    History {
        #[arg(long, short = 'n', default_value_t = 30)]
        limit: usize,
        /// Only what came back: cleaned in the last 14 days, then used and rebuilt. These
        /// are places poo cleans too soon for how you work.
        #[arg(long)]
        rebuilt: bool,
    },
    /// What grew since a point in time, and how long free space lasts at this pace.
    ///
    /// Per bucket and group, with unusual growth called out.
    Growth {
        /// How far back to compare: 24h, 7d, 2w...
        #[arg(long, default_value = "7d")]
        since: String,
    },
    /// Set up poo: choose dev roots (humans) or print the agent setup brief.
    Setup {
        /// Print the brief an AI agent follows to configure poo.
        #[arg(long)]
        agent: bool,
        /// Mark setup as done.
        #[arg(long)]
        done: bool,
        /// With --done: who set it up, e.g. your name or the agent (claude, codex).
        #[arg(long)]
        by: Option<String>,
        /// With --done: a note about the choices made, kept in config.toml.
        #[arg(long)]
        notes: Option<String>,
    },
    /// Run the MCP server on stdio.
    Mcp,
    /// Install the skill and MCP server into coding agents.
    Integration {
        #[command(subcommand)]
        cmd: Option<IntegrationCmd>,
    },
    /// Update poo to the latest release.
    Update {
        /// Only report whether a newer version exists.
        #[arg(long)]
        check: bool,
        #[arg(long)]
        quiet: bool,
        /// Reinstall even when already on the latest version.
        #[arg(long)]
        force: bool,
        /// The daily background check (spawned by poo itself).
        #[arg(long, hide = true)]
        background: bool,
    },
    /// Routine cleanups that run on their own (launchd).
    Schedule {
        #[command(subcommand)]
        cmd: Option<ScheduleCmd>,
    },
    /// Write an AI agent brief about an item, project (path), bucket:<id> or the overview.
    Prompt {
        #[arg(default_value = "overview")]
        target: String,
    },
    /// Open an agent (Claude Code, Codex, Cursor...) with a brief about a target.
    Ask {
        #[arg(default_value = "overview")]
        target: String,
        /// Launcher id (see `poo ask --list`); default: agents.default_launcher or the first available.
        #[arg(long = "with")]
        with: Option<String>,
        /// List launchers and whether they are installed.
        #[arg(long)]
        list: bool,
    },
    /// What poo saved before cleaning: config file copies, stashes, rescue branches.
    Backups {
        #[command(subcommand)]
        cmd: Option<BackupsCmd>,
    },
    /// Opt-in agent hooks: clean a worktree's build output when an agent finishes there.
    Hooks {
        #[command(subcommand)]
        cmd: Option<HooksCmd>,
    },
    /// Entry point the agent hooks call.
    #[command(hide = true)]
    Hook {
        #[command(subcommand)]
        cmd: HookCmd,
    },
    /// Keep the report current: watch for file changes and update as they happen.
    Watch {
        /// Seconds of quiet after a change before updating.
        #[arg(long, default_value_t = 2.0)]
        debounce: f64,
        /// Update at least this often (seconds), even without changes.
        #[arg(long, default_value_t = 600)]
        every: u64,
    },
    /// Check poo's setup and environment.
    Doctor,
    /// Empty leftovers from interrupted deletes.
    Gc,
}

#[derive(Subcommand)]
enum ProjectsCmd {
    Ls,
    /// Set a project's policy: active, stale, protected or auto.
    Set {
        path: String,
        policy: String,
        #[arg(long)]
        note: Option<String>,
        /// The user approved this change (needed when an agent loosens what poo cleans).
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum RootsCmd {
    /// List the roots poo walks and the agent worktree homes it found.
    Ls,
    /// Walk this folder too (pins the detected roots on first use).
    Add {
        /// Folder with your projects, e.g. ~/dev.
        path: String,
        /// The user approved this change (needed when an agent loosens what poo cleans).
        #[arg(long)]
        yes: bool,
    },
    /// Stop walking this folder.
    Rm {
        /// A root from `poo roots`.
        path: String,
    },
}

#[derive(Args)]
struct BucketFields {
    #[arg(long)]
    name: Option<String>,
    #[arg(long)]
    order: Option<i32>,
    #[arg(long)]
    color: Option<String>,
    #[arg(long)]
    symbol: Option<String>,
    #[arg(long)]
    description: Option<String>,
    #[arg(long)]
    hidden: Option<bool>,
}

#[derive(Subcommand)]
enum BucketsCmd {
    Ls,
    Add {
        id: String,
        #[command(flatten)]
        f: BucketFields,
    },
    Set {
        id: String,
        #[command(flatten)]
        f: BucketFields,
    },
    /// Remove a bucket you added, or hide a built-in one.
    Rm {
        id: String,
        #[arg(long)]
        move_to: Option<String>,
        /// The user approved this change (needed when an agent loosens what poo cleans).
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Args, Clone, Default)]
struct RuleSelect {
    /// Rule id (or use --tag, --group, --bucket, --stack to select many).
    id: Option<String>,
    #[arg(long)]
    tag: Option<String>,
    #[arg(long)]
    group: Option<String>,
    #[arg(long)]
    bucket: Option<String>,
    #[arg(long)]
    stack: Option<String>,
}

#[derive(Subcommand)]
enum RulesCmd {
    Ls {
        #[arg(long)]
        bucket: Option<String>,
        #[arg(long)]
        tag: Option<String>,
        #[arg(long)]
        stack: Option<String>,
        /// Only rules that matched something in the last scan.
        #[arg(long)]
        hits: bool,
    },
    Show { id: String },
    /// Disable one rule, or every rule with a tag, group, bucket or stack.
    Disable {
        #[command(flatten)]
        sel: RuleSelect,
    },
    Enable {
        #[command(flatten)]
        sel: RuleSelect,
        /// The user approved this change (needed when an agent loosens what poo cleans).
        #[arg(long)]
        yes: bool,
    },
    /// Override fields: poo rules set rust.target warm_days=7 bucket=work
    Set {
        id: String,
        values: Vec<String>,
        /// The user approved this change (needed when an agent loosens what poo cleans).
        #[arg(long)]
        yes: bool,
    },
    /// Drop your overrides for a rule.
    Reset {
        id: String,
        /// The user approved this change (needed when an agent loosens what poo cleans).
        #[arg(long)]
        yes: bool,
    },
    /// Which rules match a path, and why.
    Explain { path: String },
}

#[derive(Subcommand)]
enum ModsCmd {
    Ls,
    New { id: String },
    Validate,
    Path,
    Disable { id: String },
    Enable {
        id: String,
        /// The user approved this change (needed when an agent loosens what poo cleans).
        #[arg(long)]
        yes: bool,
    },
    /// Print the mod format reference.
    Docs,
    /// Safety lint for your mods, or for core with --core (CI uses this).
    Lint {
        /// Lint rules/core of this checkout and its matcher fixtures.
        #[arg(long)]
        core: bool,
        /// With --core: rules missing at this git ref are new and need fixtures.
        #[arg(long)]
        base: Option<String>,
        /// Repository root for --core (default: current folder).
        #[arg(long)]
        repo: Option<String>,
    },
    /// Share mods or rules with poo as a pull request: lint, remove personal details,
    /// show everything, and only then open the PR (gh) or print prefilled links.
    Submit {
        /// Mod ids or rule ids from your mods.
        #[arg(required = true)]
        ids: Vec<String>,
        /// Open the pull request without asking (only after a person approved the preview).
        #[arg(long)]
        yes: bool,
        /// Only show what would be sent.
        #[arg(long)]
        dry_run: bool,
        /// Leave out sizes, tool versions and matcher fixtures from this Mac.
        #[arg(long)]
        no_evidence: bool,
        /// Also report `<tool> --version` (repeatable).
        #[arg(long = "tool")]
        tools: Vec<String>,
        /// A sentence for reviewers (scrubbed like everything else).
        #[arg(long)]
        note: Option<String>,
        /// Print prefilled GitHub links instead of using gh.
        #[arg(long)]
        no_gh: bool,
    },
}

#[derive(Subcommand)]
enum ConfigCmd {
    Show,
    Path,
    /// Every setting with its default and what it does.
    Keys,
    Get { key: String },
    Set {
        key: String,
        value: String,
        /// Confirm a change asked for by a coding agent (agents must ask the user first).
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// Add entries to a list setting: `poo config add safety.keep ~/dev/app bucket:ai`.
    Add {
        key: String,
        #[arg(required = true)]
        values: Vec<String>,
        /// Confirm a change asked for by a coding agent (agents must ask the user first).
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// Remove entries from a list setting.
    #[command(alias = "remove")]
    Rm {
        key: String,
        #[arg(required = true)]
        values: Vec<String>,
        /// Confirm a change asked for by a coding agent (agents must ask the user first).
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// Reset a setting to its default.
    Unset {
        key: String,
        /// Confirm a change asked for by a coding agent (agents must ask the user first).
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// Open config.toml in your editor ($VISUAL, $EDITOR, or the default text editor).
    Edit,
}

#[derive(Subcommand)]
enum BackupsCmd {
    Ls,
    /// Delete backups by id, or all older than an age (30d).
    Prune {
        ids: Vec<String>,
        #[arg(long)]
        older_than: Option<String>,
        #[arg(long)]
        all: bool,
        #[arg(long)]
        dry_run: bool,
        #[arg(long, short)]
        yes: bool,
    },
    /// Copy a file backup back into its folder (never overwrites).
    Restore {
        id: String,
        #[arg(long, short)]
        yes: bool,
    },
    /// Apply the age limit and size budget from config now.
    Enforce,
    /// Print the backups folder.
    Path,
}

#[derive(Subcommand)]
enum HooksCmd {
    Status,
    /// claude, codex, antigravity (or agy) or all
    Install {
        agent: String,
        /// Confirm a change asked for by a coding agent (agents must ask the user first).
        #[arg(long, short = 'y')]
        yes: bool,
    },
    Uninstall { agent: String },
    /// Recent hook activity.
    Log {
        #[arg(long, short = 'n', default_value_t = 30)]
        limit: usize,
    },
}

#[derive(Subcommand)]
enum HookCmd {
    AgentDone {
        #[arg(long)]
        agent: String,
        #[arg(long)]
        cwd: Option<String>,
        #[arg(long)]
        detached: bool,
    },
}

#[derive(Subcommand)]
enum ScheduleCmd {
    Ls,
    /// Add a schedule. With only an id that names a preset (nightly, quick, guard, weekly), uses it.
    Add {
        id: String,
        /// Start from a preset: nightly, quick, guard, weekly.
        #[arg(long)]
        preset: Option<String>,
        #[arg(long)]
        plan: Option<String>,
        /// 30m, 6h, 1d, 7d
        #[arg(long)]
        every: Option<String>,
        /// Local time for daily runs, e.g. 03:30
        #[arg(long)]
        at: Option<String>,
        /// Only run when free space is below this (50G or 10%).
        #[arg(long)]
        when_free_below: Option<String>,
        /// Free least-regret items until this much is free (80G or 20%).
        #[arg(long)]
        target_free: Option<String>,
        /// Clean at most this much per run.
        #[arg(long)]
        max: Option<String>,
        #[arg(long)]
        bucket: Vec<String>,
        #[arg(long)]
        exclude_bucket: Vec<String>,
        #[arg(long)]
        tag: Vec<String>,
        #[arg(long)]
        exclude_tag: Vec<String>,
        #[arg(long)]
        no_notify: bool,
        /// Confirm a change asked for by a coding agent (agents must ask the user first).
        #[arg(long, short = 'y')]
        yes: bool,
    },
    Rm { id: String },
    Enable {
        id: String,
        /// Confirm a change asked for by a coding agent (agents must ask the user first).
        #[arg(long, short = 'y')]
        yes: bool,
    },
    Disable { id: String },
    /// Run a schedule now.
    Run {
        id: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// List presets.
    Presets,
    /// Called by launchd every 15 minutes.
    #[command(hide = true)]
    Tick,
    /// Reinstall the launchd agent.
    Install,
    /// Remove the launchd agent (schedules stay in config).
    Uninstall,
    /// Recent scheduler activity.
    Log {
        #[arg(long, short = 'n', default_value_t = 30)]
        limit: usize,
    },
}

#[derive(Subcommand)]
enum IntegrationCmd {
    /// Which coding agents are found and whether the skill and MCP server are installed and current.
    Status,
    /// Install the skill and MCP server into a coding agent.
    Install {
        /// claude, codex, antigravity (or agy), cursor, opencode, gemini, windsurf, claude-desktop, agents (shared
        /// ~/.agents skills folder), or all (every agent found).
        agent: String,
        /// Only the skill (how agents should use poo), no MCP server.
        #[arg(long)]
        skill_only: bool,
        /// Only the MCP server, no skill.
        #[arg(long)]
        mcp_only: bool,
        /// Confirm a change asked for by a coding agent (agents must ask the user first).
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// Remove the skill and MCP server from a coding agent.
    Uninstall {
        /// An agent id from `poo integration status`, or all.
        agent: String,
    },
}

struct Out {
    json: bool,
}

#[derive(Debug)]
struct CliError {
    kind: &'static str,
    message: String,
    hint: Option<String>,
    code: u8,
}

impl CliError {
    fn new(kind: &'static str, code: u8, message: impl Into<String>) -> Self {
        Self { kind, message: message.into(), hint: None, code }
    }
    fn hint(mut self, h: impl Into<String>) -> Self {
        self.hint = Some(h.into());
        self
    }
}

impl From<anyhow::Error> for CliError {
    fn from(e: anyhow::Error) -> Self {
        CliError::new("error", 1, format!("{:#}", e))
    }
}

type R = Result<(), CliError>;

/// A coding agent asking for something that keeps acting after its session (schedules,
/// hooks, integrations, more autonomy) must show the user first and pass `--yes`.
fn agent_gate(yes: bool, what: String) -> R {
    match poo::agent::agent_context() {
        Some(agent) if !yes => Err(CliError::new("needs_approval", 5, format!("{} (asked from {}; nothing was changed)", what, agent))
            .hint("show the user exactly this, ask, and rerun with --yes only after they agree")),
        _ => Ok(()),
    }
}

/// Validates and saves a changed config. Changes that let poo clean more on its own (or
/// sooner) need the user's word when an agent asks for them.
fn change_config(ctx: &Ctx, out: &Out, cfg: poo::config::Config, yes: bool, what: &str) -> R {
    ops::check_config(&ctx.cfg, &cfg, &ctx.cat).map_err(|e| CliError::new("usage", 2, e.to_string()))?;
    let loosened = poo::safety::loosens_with(&ctx.cfg, &cfg, &ctx.cat);
    if !loosened.is_empty() {
        agent_gate(yes, format!("this {} and lets poo clean more without asking", loosened.join(", ")))?;
    }
    save(&cfg, out, what)
}

/// `poo config edit`: the editor, then a check that the file still loads.
fn edit_config(ctx: &Ctx) -> R {
    let path = poo::config::config_path();
    if !path.exists() {
        // Start from the current settings so there is something to edit.
        ctx.cfg.save().map_err(|e| CliError::new("io", 1, e.to_string()))?;
    }
    let editor = std::env::var("VISUAL").or_else(|_| std::env::var("EDITOR")).ok().filter(|e| !e.trim().is_empty());
    let status = match &editor {
        Some(e) => std::process::Command::new("sh").arg("-c").arg(format!("{} \"$1\"", e)).arg("sh").arg(&path).status(),
        None => std::process::Command::new("open").arg("-t").arg("-W").arg(&path).status(),
    };
    status.map_err(|e| CliError::new("io", 1, format!("opening an editor: {}", e)))?;
    match poo::config::Config::load() {
        Ok(_) => {
            println!("{}", path.display());
            Ok(())
        }
        Err(e) => Err(config_error(e)),
    }
}

/// A config.toml that does not load: a typed error agents can act on.
fn config_error(e: anyhow::Error) -> CliError {
    CliError::new("invalid_config", 8, format!("{:#}", e)).hint(format!(
        "fix the TOML in {} (show the user the error first), or move the file aside to start from defaults",
        poo::config::config_path().display()
    ))
}

fn emit(out: &Out, v: &Value) {
    if out.json {
        println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
    }
}

/// Edit distance, for "did you mean".
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push((prev[j] + (ca != *cb) as usize).min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The valid choice closest to a typo, if one is close enough to be what was meant.
fn closest<'a>(typo: &str, valid: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let limit = (typo.chars().count() / 3).max(1);
    valid.into_iter().map(|v| (distance(typo, v), v)).filter(|(d, _)| *d <= limit).min_by_key(|(d, _)| *d).map(|(_, v)| v)
}

/// An id that must be one of `valid`: a usage error naming the closest one and the list.
fn unknown(what: &str, id: &str, valid: &[&str]) -> CliError {
    let msg = match closest(id, valid.iter().copied()) {
        Some(c) => format!("unknown {} `{}`; did you mean `{}`?", what, id, c),
        None => format!("unknown {} `{}`", what, id),
    };
    CliError::new("usage", 2, msg).hint(format!("{}s: {}", what, valid.join(", ")))
}

fn check_id(what: &str, id: &str, valid: &[&str]) -> R {
    if valid.contains(&id) {
        Ok(())
    } else {
        Err(unknown(what, id, valid))
    }
}

/// Every dotted setting: the leaves of the defaults plus the documented keys.
fn setting_keys() -> Vec<String> {
    fn walk(v: &Value, pre: &str, out: &mut Vec<String>) {
        match v.as_object() {
            Some(o) if !o.is_empty() => {
                for (k, x) in o {
                    walk(x, &if pre.is_empty() { k.clone() } else { format!("{}.{}", pre, k) }, out);
                }
            }
            _ => out.push(pre.to_string()),
        }
    }
    let mut out = vec![];
    walk(&serde_json::to_value(poo::config::Config::default()).unwrap_or_default(), "", &mut out);
    for (k, _) in poo::config::KEYS {
        for part in k.split(" / ").filter(|p| !p.contains('<')) {
            if !out.iter().any(|o| o == part) {
                out.push(part.to_string());
            }
        }
    }
    out
}

/// A setting name that does not exist is a typo: say which one was meant.
fn check_setting(key: &str) -> R {
    let keys = setting_keys();
    // Maps take any key below them (a project path, a rule id).
    let open = ["projects.", "rule_overrides.", "bucket_overrides.", "plan_overrides."];
    if keys.iter().any(|k| k == key || k.starts_with(&format!("{}.", key))) || open.iter().any(|o| key.starts_with(o)) {
        return Ok(());
    }
    let msg = match closest(key, keys.iter().map(|k| k.as_str())) {
        Some(c) => format!("unknown setting `{}`; did you mean `{}`?", key, c),
        None => format!("unknown setting `{}`", key),
    };
    Err(CliError::new("usage", 2, msg).hint("see `poo config keys`"))
}

/// A folder argument that has to exist: a usage error with an example otherwise.
fn existing_dir(path: &str, example: &str) -> R {
    let p = poo::util::expand(path);
    if p.is_dir() {
        return Ok(());
    }
    let what = if p.exists() { "is not a folder" } else { "does not exist" };
    Err(CliError::new("usage", 2, format!("{} {}", path, what)).hint(format!("pass a folder, e.g. `{}`", example)))
}

/// A bucket id that does not exist is a typo, not an empty bucket.
fn check_bucket(cat: &poo::catalog::Catalog, id: &str) -> R {
    let ids: Vec<&str> = cat.buckets.iter().map(|b| b.id.as_str()).collect();
    check_id("bucket", id, &ids)
}

fn filter(f: &FilterArgs, cat: &poo::catalog::Catalog) -> Result<Filter, CliError> {
    if let Some(b) = &f.bucket {
        check_bucket(cat, b)?;
    }
    Ok(Filter {
        bucket: f.bucket.clone(),
        group: f.group.clone(),
        project: f.project.as_ref().map(|p| {
            let e = poo::util::expand(p);
            std::fs::canonicalize(&e).unwrap_or(e).to_string_lossy().to_string()
        }),
        tier: match &f.tier {
            Some(t) => Some(Tier::parse_any(t).ok_or_else(|| CliError::new("usage", 2, format!("unknown status `{}`", t)))?),
            None => None,
        },
        min_bytes: match &f.min {
            Some(m) => size(m)?,
            None => 0,
        },
        query: f.query.clone(),
        ..Default::default()
    })
}

/// A size from the command line: `20G`, `500M`. A bare `20` is refused, not read as bytes.
fn size(s: &str) -> Result<u64, CliError> {
    poo::util::parse_size(s).map_err(|e| CliError::new("usage", 2, e).hint(poo::util::SIZE_HINT))
}

/// Who cleaned, in words: `cli` is you, `schedule:nightly` the nightly schedule.
fn who(actor: &str) -> String {
    match actor.split_once(':') {
        _ if actor == "cli" => "you".into(),
        _ if actor == "app" => "you, in the app".into(),
        _ if actor == "mcp" => "an agent (MCP)".into(),
        Some(("schedule", "guard")) => "low-disk guard".into(),
        Some(("schedule", s)) => format!("schedule {}", s),
        Some(("hook", a)) => format!("{} hook", a),
        _ => actor.to_string(),
    }
}

/// `poo history` for people: newest first, when, how much, who, where.
fn print_history(h: &[Value]) {
    let st = render::Style::new();
    let w = render::width();
    let who_w = h.iter().map(|e| who(e["actor"].as_str().unwrap_or("")).chars().count()).max().unwrap_or(3).min(16);
    for e in h {
        let when = poo::util::age(e["at"].as_i64().unwrap_or(0));
        let path = tilde(std::path::Path::new(e["path"].as_str().unwrap_or("")));
        let (what, tail) = match e["status"].as_str() {
            Some(s @ ("skipped" | "failed")) => (st.dim(&format!("{:>9}", s)), e["reason"].as_str().map(|r| format!("  {}", r)).unwrap_or_default()),
            _ => (st.bold(&format!("{:>9}", bytes(e["bytes"].as_u64().unwrap_or(0)))), String::new()),
        };
        let room = w.saturating_sub(9 + 2 + 9 + 2 + who_w + 2).max(16);
        let path = poo::tui::fmt::fit_mid(&path, room);
        let tail = poo::tui::fmt::fit(&tail, room.saturating_sub(path.chars().count()));
        println!("{}  {}  {}  {}{}", st.dim(&format!("{:>9}", when)), what, poo::tui::fmt::pad(&who(e["actor"].as_str().unwrap_or("")), who_w), path, st.dim(&tail));
    }
}

/// `poo growth` for people: calm, a few lines.
fn print_growth(g: &Value) {
    let signed = |v: &Value| -> Option<String> {
        let d = v.as_i64()?;
        Some(format!("{}{}", if d < 0 { "-" } else { "+" }, bytes(d.unsigned_abs())))
    };
    let no_history = g["from"].is_null();
    if no_history {
        println!("Not enough history yet: poo keeps a sample each time it scans and needs a few days to estimate.");
    } else {
        let days = (g["to"].as_i64().unwrap_or(0) - g["from"].as_i64().unwrap_or(0)) as f64 / 86400.0;
        println!("Since {} ({:.0} days ago)", poo::util::iso8601(g["from"].as_i64().unwrap_or(0)).get(..10).unwrap_or(""), days);
        if let Some(f) = signed(&g["free_delta"]) {
            println!("  free space   {}", f);
        }
        for b in g["buckets"].as_array().into_iter().flatten() {
            if let Some(d) = signed(&b["delta"]).filter(|_| b["delta"].as_i64().unwrap_or(0).unsigned_abs() >= 50_000_000) {
                println!("  {:<28} {:>10}  (now {})", b["name"].as_str().unwrap_or(""), d, bytes(b["bytes"].as_u64().unwrap_or(0)));
            }
        }
        let groups = g["groups"].as_array().cloned().unwrap_or_default();
        if !groups.is_empty() {
            println!("Grew the most");
            for x in groups.iter().take(5) {
                println!("  {:<28} {:>10}", x["group"].as_str().unwrap_or(""), signed(&x["delta"]).unwrap_or_default());
            }
        }
    }
    for a in g["anomalies"].as_array().into_iter().flatten() {
        println!("Note: {}", a["message"].as_str().unwrap_or(""));
    }
    // Without history the forecast only repeats the line above.
    if let Some(m) = g["forecast"]["message"].as_str().filter(|_| !no_history || !g["forecast"]["days_until_full"].is_null()) {
        println!("{}", m);
    }
}

fn scan_opts(out: &Out, progress_json: bool) -> ScanOptions {
    let human = !out.json && is_tty(2);
    ScanOptions {
        on_progress: if progress_json {
            Some(Box::new(|p: &Progress| {
                eprintln!("{}", json!({"event": "progress", "progress": p}));
            }))
        } else if human {
            Some(Box::new(|p: &Progress| {
                eprint!("\r\x1b[2K{}", progress_words(p));
                let _ = std::io::stderr().flush();
            }))
        } else {
            None
        },
        ..Default::default()
    }
}

/// The scan's progress line for people: what it is doing, in words, and counts once
/// there are any ("discovering 0 B in 0 files" said nothing).
fn progress_words(p: &Progress) -> String {
    let counts = if p.files > 0 { format!(": {} in {} files", bytes(p.bytes), poo::tui::view::thousands(p.files)) } else { String::new() };
    let detail: String = p.detail.chars().take(60).collect();
    match p.phase.as_str() {
        "starting" | "discovering" => "Finding your projects…".into(),
        "scanning" => format!("Measuring{}  {}", counts, detail),
        "scanning worktrees" | "checking worktrees" => format!("Checking worktrees{}", counts),
        "classifying" => "Sorting what it found…".into(),
        "updating" => format!("Updating {}", detail),
        other => format!("{}{}  {}", other, counts, detail),
    }
    .trim_end()
    .to_string()
}

fn clear_progress(out: &Out) {
    if !out.json && is_tty(2) {
        eprint!("\r\x1b[2K");
    }
}

fn confirm(question: &str) -> bool {
    if !is_tty(0) {
        return false;
    }
    eprint!("{} [y/N] ", question);
    let _ = std::io::stderr().flush();
    let mut s = String::new();
    let _ = std::io::stdin().read_line(&mut s);
    matches!(s.trim().to_lowercase().as_str(), "y" | "yes")
}

fn save(cfg: &poo::config::Config, out: &Out, what: &str) -> R {
    cfg.save()?;
    let v = json!({"ok": true, "changed": what, "note": ops::retier_hint()});
    if out.json {
        emit(out, &v);
    } else {
        println!("{} ({})", what, ops::retier_hint());
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_clean(ctx: &Ctx, out: &Out, mut report: poo::model::Report, items: Vec<poo::model::Item>, dry: bool, yes: bool, trash: bool, mode: RiskLevel, max_tier: Option<Tier>) -> R {
    run_clean_p(ctx, out, &mut report, items, dry, yes, trash, mode, max_tier, false, false)
}

/// `unattended`: an agent cleaning on its own (`--max-tier auto`): check-first items are refused.
#[allow(clippy::too_many_arguments)]
fn run_clean_p(ctx: &Ctx, out: &Out, report: &mut poo::model::Report, items: Vec<poo::model::Item>, dry: bool, yes: bool, trash: bool, mode: RiskLevel, max_tier: Option<Tier>, progress: bool, unattended: bool) -> R {
    if items.is_empty() {
        if out.json {
            emit(out, &json!({"freed_bytes": 0, "results": []}));
        } else {
            println!("Nothing to clean.");
        }
        return Ok(());
    }
    let total: u64 = items.iter().map(|i| i.total_bytes).sum();
    let mut opts = CleanOptions::from_config(&ctx.cfg, mode, dry, poo::telemetry::client());
    opts.trash = trash || ctx.cfg.backup.use_trash;
    opts.max_tier = Some(max_tier.unwrap_or(Tier::Warm));
    opts.unattended = unattended;
    if !dry && !yes {
        if !is_tty(0) || out.json {
            return Err(CliError::new("needs_approval", 5, format!("cleaning {} ({}) needs confirmation", plural(items.len() as u64, "item"), bytes(total)))
                .hint("show the items to the user, then pass --yes (or use --dry-run to preview)"));
        }
        let refs: Vec<&poo::model::Item> = items.iter().collect();
        render::items(&refs, true);
        // Show every risk this mode accepts before asking.
        let procs_list = poo::procs::list();
        let st = render::Style::new();
        let mut risky = 0;
        for i in &items {
            match clean::admit(i, &ctx.cat, &opts, &procs_list) {
                Ok(w) if !w.is_empty() => {
                    risky += 1;
                    eprintln!("{} {}", st.bold("⚠"), i.name);
                    for x in w {
                        eprintln!("    {}", x);
                    }
                }
                Err(e) => eprintln!("{} {}  {}", st.dim("–"), i.name, st.dim(&format!("skipped: {}", e))),
                _ => {}
            }
        }
        if mode == RiskLevel::Danger {
            eprint!("Including protected items: {} {} warnings above. Type \"dangerous\" to clean {}: ", plural(risky as u64, "item"), if risky == 1 { "carries" } else { "carry" }, bytes(total));
            let _ = std::io::stderr().flush();
            let mut s = String::new();
            let _ = std::io::stdin().read_line(&mut s);
            if s.trim() != "dangerous" {
                println!("Cancelled.");
                return Ok(());
            }
        } else if !confirm(&clean_question(&items, total, opts.trash, risky)) {
            println!("Cancelled.");
            return Ok(());
        }
    }
    clean::install_cancel_handler();
    let human_progress = !out.json && is_tty(2) && !dry;
    let tick = std::cell::Cell::new(0usize);
    let cb = |p: &clean::CleanProgress| {
        if progress {
            eprintln!("{}", serde_json::to_string(p).unwrap_or_default());
        } else if human_progress {
            eprint!("\r\x1b[2K{}", render::clean_progress_line(p, tick.get()));
            tick.set(tick.get() + 1);
            let _ = std::io::stderr().flush();
        }
    };
    // One clean at a time. Another one running (the low-disk guard, an agent, the app) is
    // waited for, with a progress line saying what, instead of failing at once.
    let total_bytes = total;
    let mut not_started = false;
    let _lock = if dry {
        None
    } else {
        let waiting = |h: &poo::schedule::Holder| {
            cb(&clean::CleanProgress {
                event: "clean-progress",
                done: 0,
                total: items.len(),
                freed_bytes: 0,
                total_bytes,
                current: format!("Waiting for {} to finish", h.describe()),
                status: "waiting".into(),
            });
        };
        let stop = || clean::CANCEL.load(std::sync::atomic::Ordering::SeqCst);
        match poo::schedule::RunLock::acquire_wait(&opts.actor, lock_wait(), &waiting, &stop) {
            Ok(l) => Some(l),
            // Cancel pressed while waiting: a cancelled clean that did nothing.
            Err(b) if b.cancelled => {
                not_started = true;
                None
            }
            Err(b) => {
                if human_progress {
                    eprint!("\r\x1b[2K");
                }
                poo::telemetry::busy(&opts.actor, &b);
                return Err(CliError::new("busy", 9, b.message()).hint("try again when it finishes; `poo history` shows what it cleaned"));
            }
        }
    };
    let res = if not_started { clean::not_started(&opts) } else { clean::clean_with(&items, &ctx.cat, &opts, Some(&cb)) };
    if human_progress {
        eprint!("\r\x1b[2K");
    }
    if !dry {
        ops::forget_cleaned(ctx, report, &res);
    }
    if out.json {
        emit(out, &serde_json::to_value(&res).unwrap_or_default());
    } else {
        render::clean_result_rows(&res);
        if let Some(n) = &res.snapshot_note {
            println!("\nnote: {}", n);
        }
        if res.cancelled {
            println!("\nCancelled after the item in flight.");
        }
        if res.background_delete {
            println!("\nErasing {} in the background; free space catches up as it finishes, usually within seconds.", bytes(res.erasing_bytes));
        }
        if let Some(n) = &res.read_only {
            println!("\n{}", n);
        }
        if dry {
            render::clean_summary(&res);
        } else {
            render::clean_summary(&res);
        }
    }
    if res.failed > 0 && !dry {
        return Err(CliError::new("partial", 6, format!("{} failed", plural(res.failed as u64, "item"))));
    }
    Ok(())
}

/// The question before a clean: permanent or the Trash, and how things come back.
/// "Delete 2 items permanently, 68.2 MB? They come back with cargo build / npm install."
fn clean_question(items: &[poo::model::Item], total: u64, trash: bool, risky: usize) -> String {
    use poo::model::{ActionKind, Cost};
    let n = plural(items.len() as u64, "item");
    let deletes = items.iter().any(|i| matches!(i.action.kind, ActionKind::Delete | ActionKind::Trash));
    let mut q = if trash && deletes {
        format!("Move {}, {}, to the Trash?", n, bytes(total))
    } else if deletes {
        format!("Delete {} permanently, {}?", n, bytes(total))
    } else {
        format!("Clean {}, {}?", n, bytes(total))
    };
    let mut ways: Vec<&str> = vec![];
    for i in items {
        if let Some(r) = i.rebuild.as_deref().filter(|r| !ways.contains(r)) {
            ways.push(r);
        }
    }
    if !ways.is_empty() {
        let more = if ways.len() > 3 { " and others" } else { "" };
        q.push_str(&format!(" {} back with {}{}.", if items.len() == 1 { "It comes" } else { "They come" }, ways[..ways.len().min(3)].join(" / "), more));
    }
    let data = items.iter().filter(|i| i.cost == Cost::Data).count();
    if data > 0 {
        q.push_str(&format!(" {} your data: poo cannot bring {} back.", if data == 1 { "1 is".to_string() } else { format!("{} are", data) }, if data == 1 { "it" } else { "them" }));
    }
    if risky > 0 {
        q.push_str(&format!(" {} with warnings above.", risky));
    }
    q
}

/// How long a clean waits for another one to finish (POO_LOCK_WAIT_SECS overrides).
fn lock_wait() -> std::time::Duration {
    let secs = std::env::var("POO_LOCK_WAIT_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(15 * 60);
    std::time::Duration::from_secs(secs)
}

fn real_main(cli: Cli) -> R {
    let out = Out { json: cli.json || (!cli.text && !is_tty(1)) };
    let explicit_json = cli.json;
    if cli.skill {
        print!("{}", poo::agent::SKILL);
        return Ok(());
    }
    let interactive = !cli.json && !cli.text && is_tty(0) && is_tty(1) && std::env::var("TERM").map_or(true, |t| t != "dumb");
    let cmd = cli.cmd.unwrap_or(if interactive { Cmd::Ui } else { Cmd::Overview { rescan: false } });
    if matches!(cmd, Cmd::Ui) {
        if !is_tty(0) || !is_tty(1) {
            return Err(CliError::new("usage", 2, "poo ui needs an interactive terminal").hint("use `poo --text` or `poo --json` when piping"));
        }
        // The daily update check still runs; its hint would be wiped by the full-screen UI.
        if let Ok(cfg) = poo::config::Config::load() {
            if cfg.updates.check && poo::update::background_allowed() {
                let _ = poo::update::background(cfg.updates.auto);
            }
        }
        return poo::tui::run(poo::tui::UiOptions::detect(cli.no_animation)).map_err(Into::into);
    }
    if matches!(cmd, Cmd::Mcp) {
        // Agents may be the only ones running poo: keep it current from here too (silently).
        if let Ok(cfg) = poo::config::Config::load() {
            if cfg.updates.check && poo::update::background_allowed() {
                let _ = poo::update::background(cfg.updates.auto);
            }
        }
        return poo::mcp::serve().map_err(Into::into);
    }
    let mut ctx = Ctx::load().map_err(config_error)?;
    if ctx.cfg.updates.check && !matches!(cmd, Cmd::Update { .. } | Cmd::Watch { .. }) && poo::update::background_allowed() {
        if let Some(n) = poo::update::background(ctx.cfg.updates.auto) {
            if !out.json && is_tty(2) {
                eprintln!("{}", n);
            }
        }
    }
    match cmd {
        Cmd::Overview { rescan } => {
            let r = ops::report(&ctx, rescan, scan_opts(&out, false))?;
            clear_progress(&out);
            if out.json {
                emit(&out, &ops::overview(&r));
            } else {
                // With no roots chosen, the report's note names the folders it walked and points at `poo setup`.
                render::overview(&r);
            }
        }
        Cmd::Scan { root, no_providers, progress, full } => {
            let mut opts = scan_opts(&out, progress);
            opts.no_providers = no_providers;
            opts.full = full;
            if !root.is_empty() {
                let mut roots = vec![];
                for r in &root {
                    let p = poo::util::expand(r);
                    // Relative roots are relative to where poo runs.
                    let p = if p.is_absolute() { p } else { std::env::current_dir().map(|d| d.join(&p)).unwrap_or(p) };
                    if !p.is_dir() {
                        let what = if p.exists() { "is not a folder" } else { "does not exist" };
                        return Err(CliError::new("usage", 2, format!("--root {} {}", r, what)).hint("pass a folder to walk, e.g. --root ~/dev"));
                    }
                    roots.push(std::fs::canonicalize(&p).unwrap_or(p));
                }
                opts.roots = Some(roots);
                // Only these folders: global path rules (~/Library/Caches, ~/Downloads) and
                // providers would reach far outside what was asked for.
                opts.roots_only = true;
                opts.no_providers = true;
            }
            let r = ops::report(&ctx, true, opts)?;
            clear_progress(&out);
            if out.json {
                if progress {
                    println!("{}", serde_json::to_string(&r).unwrap_or_default());
                } else {
                    emit(&out, &ops::overview(&r));
                }
            } else {
                render::overview(&r);
            }
        }
        Cmd::Ls { f, sort, limit } => {
            let limit = if limit == 0 { usize::MAX } else { limit };
            // A typo in the bucket fails before any scan.
            let flt = filter(&f, &ctx.cat)?;
            let r = ops::report(&ctx, false, scan_opts(&out, false))?;
            clear_progress(&out);
            let list = ops::list(&r, &flt, &sort, 0);
            if out.json {
                let total: u64 = list.iter().map(|i| i.bytes).sum();
                emit(&out, &json!({"count": list.len(), "total_bytes": total, "items": list.iter().take(limit).collect::<Vec<_>>()}));
            } else {
                let shown: Vec<_> = list.iter().take(limit).copied().collect();
                render::items(&shown, flt.bucket.is_none());
                if list.len() > shown.len() {
                    println!("{}", render::Style::new().dim(&format!("{} more; use -n 0 for all", list.len() - shown.len())));
                }
            }
        }
        Cmd::Show { id } => {
            let r = ops::report(&ctx, false, scan_opts(&out, false))?;
            clear_progress(&out);
            let item = ops::find_item(&r, &id).ok_or_else(|| CliError::new("not_found", 3, format!("no item `{}`", id)).hint("ids come from `poo ls`; try `poo rules explain <path>` for paths poo did not list"))?;
            if out.json {
                emit(&out, &json!({"item": item, "rule": ctx.cat.rule(&item.rule).map(|r| json!({"id": r.id, "description": r.description, "recommend": r.recommend}))}));
            } else {
                render::item_detail(item, ctx.cat.rule(&item.rule));
            }
        }
        Cmd::Plan { plan, free, f, force, danger } => {
            // Typos (size, bucket) fail before any scan.
            let target = free.as_deref().map(size).transpose()?;
            let flt = filter(&f, &ctx.cat)?;
            let r = ops::report(&ctx, false, scan_opts(&out, false))?;
            clear_progress(&out);
            let mode = if danger { RiskLevel::Danger } else if force { RiskLevel::Force } else { RiskLevel::Standard };
            let p = ops::make_plan(&ctx, &r, &plan, target, &flt, Admission::mode(mode)).map_err(|e| CliError::new("not_found", 3, e.to_string()))?;
            // A greedy plan without a target (free space is above its goal) has nothing to aim for.
            if target.is_none() && p.target_bytes == Some(0) {
                return Err(CliError::new("usage", 2, format!("the {} plan needs a target: free space is already above its goal", p.plan))
                    .hint(format!("pick how much to free: `poo free 20G` or `poo plan {} --free 20G`", p.plan)));
            }
            if out.json {
                emit(&out, &serde_json::to_value(&p).unwrap_or_default());
            } else {
                render::plan(&p);
            }
        }
        Cmd::Clean { ids, plan, free, dry_run, yes, trash, force, danger, max_tier, progress, bucket, tag } => {
            // Typos fail before any scan.
            let target = free.as_deref().map(size).transpose()?;
            let mut sopts = scan_opts(&out, false);
            if progress {
                // The scan before a clean can take a while after big builds: say so, so the
                // app shows it is checking rather than "Cleaning 1 of 1".
                let total = ids.len();
                sopts.on_progress = Some(Box::new(move |_: &poo::scan::Progress| {
                    let p = clean::CleanProgress {
                        event: "clean-progress",
                        done: 0,
                        total,
                        freed_bytes: 0,
                        total_bytes: 0,
                        current: "Checking what changed".into(),
                        status: "checking".into(),
                    };
                    eprintln!("{}", serde_json::to_string(&p).unwrap_or_default());
                }));
            }
            let r = if ids.is_empty() { ops::report(&ctx, false, sopts)? } else { ops::report_for_ids(&ctx, &ids, sopts)? };
            clear_progress(&out);
            // `auto` is the agent autonomy tier: what an agent may clean without asking.
            let mt = match max_tier.as_deref() {
                None => None,
                Some("auto") => Some(ctx.cfg.agents.auto_clean_max_tier),
                Some(t) => Some(Tier::parse_any(t).ok_or_else(|| {
                    CliError::new("usage", 2, format!("unknown status `{}`", t)).hint("junk, unused, idle, in-use, or auto (agents.auto_clean_max_tier)")
                })?),
            };
            let mode = if danger { RiskLevel::Danger } else if force { RiskLevel::Force } else { RiskLevel::Standard };
            let items = if !ids.is_empty() {
                ops::resolve_ids(&r, &ids).map_err(|e| match e.downcast_ref::<ops::ReportOnlyError>() {
                    Some(ro) => CliError::new("report_only", 2, ro.0.clone()).hint("poo never cleans report-only items; manage them where the message says"),
                    None => CliError::new("not_found", 3, e.to_string()),
                })?
            } else if let Some(p) = plan {
                for b in &bucket {
                    check_bucket(&ctx.cat, b)?;
                }
                let f = Filter { buckets: bucket, tags: tag, ..Default::default() };
                let adm = Admission { mode, max_tier: Some(mt.unwrap_or(Tier::Warm)), ..Default::default() };
                ops::make_plan(&ctx, &r, &p, target, &f, adm).map_err(|e| CliError::new("not_found", 3, e.to_string()))?.items
            } else {
                return Err(CliError::new("usage", 2, "pass item ids or --plan").hint("poo plan stale shows what --plan stale would clean"));
            };
            let mut r = r;
            let unattended = max_tier.as_deref() == Some("auto");
            run_clean_p(&ctx, &out, &mut r, items, dry_run, yes, trash, mode, mt, progress, unattended)?;
        }
        Cmd::Free { size, dry_run, yes, force } => {
            let target = self::size(&size)?;
            let r = ops::report(&ctx, false, scan_opts(&out, false))?;
            clear_progress(&out);
            let mode = if force { RiskLevel::Force } else { RiskLevel::Standard };
            let p = ops::make_plan(&ctx, &r, "emergency", Some(target), &Filter::default(), Admission::mode(mode)).map_err(|e| CliError::new("not_found", 3, e.to_string()))?;
            if p.bytes < target && !out.json {
                if force {
                    eprintln!("Only {} can be freed without touching items that are active now, check first or kept.", bytes(p.bytes));
                } else {
                    eprintln!("Only {} can be freed without touching items in use, active now, check first or kept. Add --include-in-use to take items in use too.", bytes(p.bytes));
                }
            }
            run_clean(&ctx, &out, r, p.items, dry_run, yes, false, mode, None)?;
        }
        Cmd::Projects { cmd } => match cmd.unwrap_or(ProjectsCmd::Ls) {
            ProjectsCmd::Ls => {
                let r = ops::report(&ctx, false, scan_opts(&out, false))?;
                clear_progress(&out);
                if out.json {
                    emit(&out, &json!({"projects": r.projects}));
                } else {
                    render::projects(&r.projects);
                }
            }
            ProjectsCmd::Set { path, policy, note, yes } => {
                let pol = ProjectPolicy::parse(&policy).ok_or_else(|| CliError::new("usage", 2, format!("unknown policy `{}`", policy)).hint("active, stale, protected or auto"))?;
                existing_dir(&path, "poo projects set ~/dev/app stale")?;
                let cfg = ops::set_project_policy(&ctx.cfg, &path, pol, note)?;
                change_config(&ctx, &out, cfg, yes, &format!("{} is now {}", path, policy))?;
            }
        },
        Cmd::Worktrees => {
            let r = ops::report(&ctx, false, scan_opts(&out, false))?;
            clear_progress(&out);
            let v = ops::worktrees(&r);
            if out.json {
                emit(&out, &v);
            } else {
                render::worktrees(&v);
            }
        }
        Cmd::Roots { cmd } => match cmd.unwrap_or(RootsCmd::Ls) {
            RootsCmd::Ls => {
                let (roots, detected) = ctx.cfg.effective_roots();
                let homes: Vec<_> = ctx.cat.worktree_homes.iter().filter(|h| ops::path_exists(&h.path)).collect();
                if out.json {
                    emit(&out, &json!({"roots": roots, "detected": detected, "worktree_homes": homes, "mod_roots": ctx.cat.roots}));
                } else {
                    println!("{}", if detected { "Detected roots (not configured yet; `poo roots add` to pin):" } else { "Roots:" });
                    for r in roots {
                        println!("  {}", tilde(&r));
                    }
                    if !homes.is_empty() {
                        println!("Agent worktree homes:");
                        for h in homes {
                            println!("  {} ({})", h.path, h.agent);
                        }
                    }
                }
            }
            RootsCmd::Add { path, yes } => {
                existing_dir(&path, "poo roots add ~/dev")?;
                let cfg = ops::add_root(&ctx.cfg, &path)?;
                change_config(&ctx, &out, cfg, yes, &format!("added root {}", path))?;
            }
            RootsCmd::Rm { path } => {
                let cfg = ops::remove_root(&ctx.cfg, &path).map_err(|e| {
                    let (roots, _) = ctx.cfg.effective_roots();
                    CliError::new("usage", 2, e.to_string()).hint(format!("roots: {}", roots.iter().map(|r| tilde(r)).collect::<Vec<_>>().join(", ")))
                })?;
                save(&cfg, &out, &format!("removed root {}", path))?;
            }
        },
        Cmd::Buckets { cmd } => match cmd.unwrap_or(BucketsCmd::Ls) {
            BucketsCmd::Ls => {
                let r = poo::scan::load_report();
                if out.json {
                    emit(&out, &json!({"buckets": ctx.cat.buckets, "sizes": r.map(|r| r.buckets.iter().map(|b| (b.id.clone(), b.bytes)).collect::<std::collections::BTreeMap<_, _>>())}));
                } else {
                    for b in &ctx.cat.buckets {
                        let size = r.as_ref().and_then(|r| r.buckets.iter().find(|x| x.id == b.id)).map(|x| bytes(x.bytes)).unwrap_or_default();
                        println!("{:<12} {:>4} {:<26} {:>9} {} {}", b.id, b.order, b.name, size, b.color, if b.hidden { "(hidden)" } else { "" });
                    }
                }
            }
            BucketsCmd::Add { id, f } => {
                let cfg = ops::set_bucket(&ctx, &id, BucketEdit { name: f.name, order: f.order, color: f.color, symbol: f.symbol, description: f.description, hidden: f.hidden }, true)?;
                save(&cfg, &out, &format!("added bucket {}", id))?;
            }
            BucketsCmd::Set { id, f } => {
                let cfg = ops::set_bucket(&ctx, &id, BucketEdit { name: f.name, order: f.order, color: f.color, symbol: f.symbol, description: f.description, hidden: f.hidden }, false)?;
                save(&cfg, &out, &format!("updated bucket {}", id))?;
            }
            BucketsCmd::Rm { id, move_to, yes } => {
                let cfg = ops::remove_bucket(&ctx, &id, move_to.as_deref())?;
                change_config(&ctx, &out, cfg, yes, &format!("removed bucket {}", id))?;
            }
        },
        Cmd::Rules { cmd } => match cmd.unwrap_or(RulesCmd::Ls { bucket: None, tag: None, stack: None, hits: false }) {
            RulesCmd::Ls { bucket, tag, stack, hits } => {
                let report = poo::scan::load_report();
                let hit = |id: &str| report.as_ref().and_then(|r| r.rule_hits.get(id).copied());
                let keep = |r: &&poo::catalog::Rule| {
                    bucket.as_ref().map_or(true, |b| &r.bucket == b)
                        && tag.as_ref().map_or(true, |t| r.tags.contains(t))
                        && stack.as_ref().map_or(true, |s| r.stacks.contains(s))
                        && (!hits || hit(&r.id).is_some())
                };
                let rules: Vec<_> = ctx.cat.rules.iter().filter(keep).collect();
                if out.json {
                    let all = ops::catalog_json(&ctx.cat);
                    let ids: std::collections::HashSet<&str> = rules.iter().map(|r| r.id.as_str()).collect();
                    let v: Vec<Value> = all["rules"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|r| ids.contains(r["id"].as_str().unwrap_or("")))
                        .map(|r| {
                            let mut r = r.clone();
                            if let Some((n, b)) = hit(r["id"].as_str().unwrap_or("")) {
                                r["hits"] = json!({"items": n, "bytes": b});
                            }
                            r
                        })
                        .collect();
                    emit(&out, &json!({"rules": v}));
                } else {
                    use poo::tui::fmt::{fit, pad};
                    let st = render::Style::new();
                    let w = render::width();
                    // Ids stay whole (people copy them); the cost column goes first, then the name shrinks.
                    let id_w = rules.iter().map(|r| r.id.chars().count()).max().unwrap_or(4).max(4);
                    let hits_w = rules.iter().map(|r| hit(&r.id).map_or(0, |(n, b)| format!("{} in {}", bytes(b), n).len())).max().unwrap_or(0);
                    let mut fixed = id_w + 2 + 10 + 2 + if hits_w > 0 { hits_w + 2 } else { 0 };
                    let mut hits_w = hits_w;
                    if hits_w > 0 && w.saturating_sub(fixed) < 20 {
                        fixed -= hits_w + 2;
                        hits_w = 0;
                    }
                    let show_cost = w.saturating_sub(fixed + 12) >= 20;
                    if show_cost {
                        fixed += 12;
                    }
                    let name_w = w.saturating_sub(fixed).max(12);
                    let row = |id: &str, bucket: &str, cost: &str, h: &str, name: &str| {
                        format!(
                            "{}  {}  {}{}{}",
                            pad(id, id_w),
                            pad(bucket, 10),
                            if show_cost { format!("{}  ", pad(cost, 10)) } else { String::new() },
                            if hits_w > 0 { format!("{:>w$}  ", h, w = hits_w) } else { String::new() },
                            fit(name, name_w)
                        )
                    };
                    if !rules.is_empty() {
                        println!("{}", st.dim(row("rule", "area", "cost", if hits_w > 0 { "found" } else { "" }, "name").trim_end()));
                    }
                    for r in rules {
                        let h = hit(&r.id).map(|(n, b)| format!("{} in {}", bytes(b), n)).unwrap_or_default();
                        let name = if r.enabled { r.name.clone() } else { format!("{} (off)", r.name) };
                        println!("{}", row(&r.id, &r.bucket, r.cost.as_str(), &h, &name).trim_end());
                    }
                }
            }
            RulesCmd::Show { id } => {
                let all = ops::catalog_json(&ctx.cat);
                let rule = all["rules"].as_array().unwrap().iter().find(|r| r["id"] == id.as_str()).cloned().ok_or_else(|| CliError::new("not_found", 3, format!("no rule `{}`", id)))?;
                if out.json {
                    emit(&out, &rule);
                } else {
                    render::rule(&rule, &ctx.cat);
                }
            }
            RulesCmd::Disable { sel } | RulesCmd::Enable { sel, .. } if select_rules(&ctx, &sel).is_empty() => {
                return Err(CliError::new("not_found", 3, "no rule matches that selection").hint("poo rules ls --tag <tag> shows what a tag selects"));
            }
            RulesCmd::Disable { sel } => {
                let ids = select_rules(&ctx, &sel);
                let cfg = ops::toggle_rules(&ctx.cfg, &ids, false);
                save(&cfg, &out, &format!("disabled {} rule(s): {}", ids.len(), ids.join(", ")))?;
            }
            RulesCmd::Enable { sel, yes } => {
                let ids = select_rules(&ctx, &sel);
                let cfg = ops::toggle_rules(&ctx.cfg, &ids, true);
                change_config(&ctx, &out, cfg, yes, &format!("enabled {} rule(s): {}", ids.len(), ids.join(", ")))?;
            }
            RulesCmd::Set { id, values, yes } => {
                let cfg = ops::set_rule(&ctx, &id, &values)?;
                change_config(&ctx, &out, cfg, yes, &format!("updated {}", id))?;
            }
            RulesCmd::Reset { id, yes } => {
                let mut cfg = ctx.cfg.clone();
                cfg.rule_overrides.remove(&id);
                cfg.disabled_rules.retain(|r| r != &id);
                change_config(&ctx, &out, cfg, yes, &format!("reset {}", id))?;
            }
            RulesCmd::Explain { path } => {
                let r = poo::scan::load_report();
                let v = ops::explain(&ctx, r.as_ref(), &path);
                if out.json {
                    emit(&out, &v);
                } else {
                    render::explain(&v, &ctx.cat);
                }
            }
        },
        Cmd::Mods { cmd } => match cmd.unwrap_or(ModsCmd::Ls) {
            ModsCmd::Ls => {
                if out.json {
                    emit(&out, &json!({"mods": ctx.cat.mods, "dir": poo::config::mods_dir()}));
                } else {
                    for m in &ctx.cat.mods {
                        println!(
                            "{:<16} {:<8} {:>3} rules {:>2} buckets  {}{}",
                            m.id,
                            m.version,
                            m.rules,
                            m.buckets,
                            m.path.clone().unwrap_or_else(|| "(built in)".into()),
                            if m.enabled { "" } else { "  (disabled)" }
                        );
                    }
                    println!("\nMods folder: {}", tilde(&poo::config::mods_dir()));
                }
            }
            ModsCmd::New { id } => {
                let dir = ops::new_mod(&id)?;
                if out.json {
                    emit(&out, &json!({"ok": true, "path": dir}));
                } else {
                    println!("Created {}. Edit rules.toml, then `poo mods validate`.", tilde(&dir));
                }
            }
            ModsCmd::Validate => {
                let v = ops::validate_mods(&ctx);
                if out.json {
                    emit(&out, &v);
                } else if ctx.cat.errors.is_empty() {
                    println!("All mods valid: {} rules, {} buckets.", ctx.cat.rules.len(), ctx.cat.buckets.len());
                } else {
                    for e in &ctx.cat.errors {
                        println!("✗ {}", e);
                    }
                }
                if !ctx.cat.errors.is_empty() {
                    return Err(CliError::new("invalid_mods", 8, format!("{} mod error(s)", ctx.cat.errors.len())));
                }
            }
            ModsCmd::Path => println!("{}", poo::config::mods_dir().display()),
            ModsCmd::Disable { id } | ModsCmd::Enable { id, .. } if !ctx.cat.mods.iter().any(|m| m.id == id) => {
                return Err(unknown("mod", &id, &ctx.cat.mods.iter().map(|m| m.id.as_str()).collect::<Vec<_>>()));
            }
            ModsCmd::Disable { id } => {
                let mut cfg = ctx.cfg.clone();
                if !cfg.disabled_mods.contains(&id) {
                    cfg.disabled_mods.push(id.clone());
                }
                save(&cfg, &out, &format!("disabled mod {}", id))?;
            }
            ModsCmd::Enable { id, yes } => {
                let mut cfg = ctx.cfg.clone();
                cfg.disabled_mods.retain(|m| m != &id);
                change_config(&ctx, &out, cfg, yes, &format!("enabled mod {}", id))?;
            }
            ModsCmd::Docs => print!("{}", poo::agent::MODS_DOCS),
            ModsCmd::Lint { core, base, repo } => contrib_cmd::lint(&ctx, &out, core, base, repo)?,
            ModsCmd::Submit { ids, yes, dry_run, no_evidence, tools, note, no_gh } => {
                contrib_cmd::submit(&ctx, &out, &ids, yes, dry_run, !no_evidence, tools, note, no_gh)?
            }
        },
        Cmd::Suggest { min, write, prefix } => contrib_cmd::suggest(&ctx, &out, min, write, prefix)?,
        Cmd::Catalog => {
            let v = ops::catalog_json(&ctx.cat);
            if out.json {
                emit(&out, &v);
            } else {
                print!("{}", poo::agent::catalog_section(&ctx.cat, None));
            }
        }
        Cmd::Config { cmd } => match cmd.unwrap_or(ConfigCmd::Show) {
            ConfigCmd::Show => {
                if out.json {
                    emit(&out, &serde_json::to_value(&ctx.cfg).unwrap_or_default());
                } else {
                    println!("{}", toml::to_string_pretty(&ctx.cfg).unwrap_or_default());
                }
            }
            ConfigCmd::Path => println!("{}", poo::config::config_path().display()),
            ConfigCmd::Keys => {
                let defaults = serde_json::to_value(poo::config::Config::default()).unwrap_or_default();
                if out.json {
                    emit(&out, &json!({"keys": poo::config::KEYS.iter().map(|(k, d)| json!({"key": k, "description": d})).collect::<Vec<_>>(), "defaults": defaults}));
                } else {
                    for (k, d) in poo::config::KEYS {
                        println!("{}\n    {}", k, d);
                    }
                    println!("\nCurrent values: poo config show. Change: poo config set <key> <value>.");
                }
            }
            ConfigCmd::Get { key } => {
                check_setting(&key)?;
                let v = serde_json::to_value(&ctx.cfg).unwrap_or_default();
                let mut cur = &v;
                for k in key.split('.') {
                    // A known setting left unset (no default written out).
                    cur = cur.get(k).unwrap_or(&Value::Null);
                }
                if out.json {
                    emit(&out, cur);
                } else {
                    println!("{}", cur);
                }
            }
            ConfigCmd::Set { key, value, yes } => {
                check_setting(&key)?;
                let cfg = ops::set_config_key(&ctx.cfg, &key, &value).map_err(|e| CliError::new("usage", 2, e.to_string()))?;
                change_config(&ctx, &out, cfg, yes, &format!("{} = {}", key, value))?;
            }
            ConfigCmd::Add { key, values, yes } => {
                check_setting(&key)?;
                let cfg = ops::edit_config_list(&ctx.cfg, &ctx.cat, &key, &values, true).map_err(|e| CliError::new("usage", 2, e.to_string()))?;
                change_config(&ctx, &out, cfg, yes, &format!("added {} to {}", values.join(", "), key))?;
            }
            ConfigCmd::Rm { key, values, yes } => {
                check_setting(&key)?;
                let cfg = ops::edit_config_list(&ctx.cfg, &ctx.cat, &key, &values, false).map_err(|e| CliError::new("usage", 2, e.to_string()))?;
                change_config(&ctx, &out, cfg, yes, &format!("removed {} from {}", values.join(", "), key))?;
            }
            ConfigCmd::Unset { key, yes } => {
                check_setting(&key)?;
                let cfg = ops::unset_config_key(&ctx.cfg, &key).map_err(|e| CliError::new("usage", 2, e.to_string()))?;
                change_config(&ctx, &out, cfg, yes, &format!("{} reset to its default", key))?;
            }
            ConfigCmd::Edit => edit_config(&ctx)?,
        },
        Cmd::Growth { since } => {
            let secs = poo::growth::parse_since(&since).ok_or_else(|| CliError::new("usage", 2, format!("bad duration `{}`", since)).hint("use 24h, 7d or 2w"))?;
            let r = ops::report(&ctx, false, scan_opts(&out, false))?;
            clear_progress(&out);
            let g = poo::growth::report(&r, secs);
            if out.json {
                emit(&out, &g);
            } else {
                print_growth(&g);
            }
        }
        Cmd::History { limit, rebuilt: true } => {
            let r = poo::scan::load_report().ok_or_else(|| CliError::new("not_found", 3, "no report yet").hint("run `poo scan` first"))?;
            let mut back = ops::rebuilt_after_clean(&r, 14);
            back.truncate(limit);
            if out.json {
                emit(&out, &json!({"rebuilt": back}));
            } else if back.is_empty() {
                println!("Nothing poo cleaned in the last 14 days has come back.");
            } else {
                for b in back {
                    println!(
                        "{:>9}  back after {:<10} {:<16} {} ({}, was {})",
                        bytes(b.bytes_now),
                        poo::util::span(b.back_after_secs),
                        who(&b.actor),
                        tilde(std::path::Path::new(&b.path)),
                        b.rule,
                        b.tier
                    );
                }
            }
        }
        Cmd::History { limit, .. } => {
            let h = clean::history(limit);
            if out.json {
                emit(&out, &json!({"history": h}));
            } else if h.is_empty() {
                println!("No cleans yet.");
            } else {
                print_history(&h);
            }
        }
        Cmd::Setup { agent, done, by, notes } => {
            if done {
                let mut cfg = ctx.cfg.clone();
                cfg.setup.completed_at = Some(poo::util::now());
                cfg.setup.by = by;
                cfg.setup.notes = notes;
                return save(&cfg, &out, "setup marked done");
            }
            if agent || out.json {
                let r = ops::report(&ctx, false, scan_opts(&out, false))?;
                clear_progress(&out);
                let brief = poo::agent::setup_brief(&ctx.cfg, &ctx.cat, &r);
                // The brief is markdown for agents: keep it readable when piped.
                if out.json && (explicit_json || !agent) {
                    emit(&out, &json!({"brief": brief}));
                } else {
                    print!("{}", brief);
                }
                return Ok(());
            }
            human_setup(&mut ctx)?;
        }
        Cmd::Mcp | Cmd::Ui => unreachable!(),
        Cmd::Integration { cmd } => match cmd.unwrap_or(IntegrationCmd::Status) {
            IntegrationCmd::Status => {
                let st = poo::agent::status();
                if out.json {
                    emit(&out, &json!({"targets": st, "version": poo::agent::INTEGRATION_VERSION}));
                } else {
                    for t in st {
                        println!(
                            "{:<16} {:<9} skill: {:<10} mcp: {}",
                            t.id,
                            if t.detected { "found" } else { "-" },
                            if t.skill_current { "current" } else if t.skill_installed { "outdated" } else { "-" },
                            if t.mcp_registered { "registered" } else { "-" }
                        );
                    }
                    println!("\nInstall with `poo integration install <agent|all>`.");
                }
            }
            IntegrationCmd::Install { agent, skill_only, mcp_only, yes } => {
                let agent = poo::agent::canonical_id(&agent).to_string();
                // A typo fails before anything is asked or written.
                let targets = poo::agent::status();
                check_id("agent", &agent, &targets.iter().map(|t| t.id).chain(["all"]).collect::<Vec<_>>())?;
                agent_gate(yes, format!("installing the poo integration for {} edits that agent's own config files", agent))?;
                let ids: Vec<String> = if agent == "all" {
                    poo::agent::status().into_iter().filter(|t| t.detected).map(|t| t.id.to_string()).collect()
                } else {
                    vec![agent]
                };
                let mut log = vec![];
                for id in ids {
                    match poo::agent::install(&id, !mcp_only, !skill_only) {
                        Ok(done) => log.extend(done.into_iter().map(|d| format!("{}: {}", id, d))),
                        Err(e) => log.push(format!("{}: failed: {}", id, e)),
                    }
                }
                let failed = log.iter().filter(|l| l.contains(": failed: ")).count();
                if out.json {
                    emit(&out, &json!({"done": log}));
                } else {
                    for l in log {
                        println!("{}", l);
                    }
                }
                if failed > 0 {
                    return Err(CliError::new("partial", 6, format!("{} of the installs failed", failed)));
                }
            }
            IntegrationCmd::Uninstall { agent } => {
                let agent = poo::agent::canonical_id(&agent).to_string();
                check_id("agent", &agent, &poo::agent::status().iter().map(|t| t.id).collect::<Vec<_>>())?;
                let done = poo::agent::uninstall(&agent)?;
                if out.json {
                    emit(&out, &json!({"done": done}));
                } else {
                    for l in done {
                        println!("{}", l);
                    }
                }
            }
        },
        Cmd::Update { background: true, .. } => {
            if let Ok(Some(_)) = poo::update::background_run(ctx.cfg.updates.auto) {
                refresh_skills();
            }
        }
        Cmd::Update { check, quiet, force, .. } => {
            if check {
                let c = poo::update::check()?;
                if quiet {
                    return Ok(());
                }
                if out.json {
                    emit(&out, &serde_json::to_value(&c).unwrap_or_default());
                } else if c.update_available {
                    println!("poo {} is available (you have {}).{}", c.latest, c.current, c.managed_by.map(|m| format!(" Update with {}.", m)).unwrap_or_else(|| " Run `poo update`.".into()));
                } else {
                    println!("poo {} is the latest.", c.current);
                }
            } else {
                let v = poo::update::run(force).map_err(|e| CliError::new("update_failed", 7, e.to_string()))?;
                refresh_skills();
                if out.json {
                    emit(&out, &json!({"version": v}));
                } else if v == poo::VERSION {
                    println!("poo {} is the latest.", v);
                } else {
                    println!("Updated poo {} → {}.", poo::VERSION, v);
                }
            }
        }
        Cmd::Schedule { cmd } => schedule_cmd(&mut ctx, &out, cmd.unwrap_or(ScheduleCmd::Ls))?,
        Cmd::Backups { cmd } => backups_cmd(&ctx, &out, cmd.unwrap_or(BackupsCmd::Ls))?,
        Cmd::Prompt { target } => {
            let r = ops::report(&ctx, false, scan_opts(&out, false))?;
            clear_progress(&out);
            let b = poo::ask::brief(&r, &ctx.cat, &target).map_err(|e| CliError::new("not_found", 3, e.to_string()))?;
            if out.json {
                emit(&out, &serde_json::to_value(&b).unwrap_or_default());
            } else {
                println!("{}", b.prompt);
            }
        }
        Cmd::Ask { target, with, list } => {
            let launchers = poo::ask::launchers(&ctx.cat);
            if list {
                if out.json {
                    emit(&out, &json!({"launchers": launchers.iter().map(|(l, a)| json!({"id": l.id, "name": l.name, "kind": l.kind, "available": a})).collect::<Vec<_>>(), "default": ctx.cfg.agents.default_launcher, "skill_installed": poo::agent::status().iter().any(|t| t.skill_installed)}));
                } else {
                    for (l, a) in &launchers {
                        println!("{:<12} {:<14} {:<9} {}", l.id, l.name, l.kind, if *a { "installed" } else { "-" });
                    }
                }
                return Ok(());
            }
            let r = ops::report(&ctx, false, scan_opts(&out, false))?;
            clear_progress(&out);
            let b = poo::ask::brief(&r, &ctx.cat, &target).map_err(|e| CliError::new("not_found", 3, e.to_string()))?;
            let pick = with
                .or_else(|| ctx.cfg.agents.default_launcher.clone())
                .or_else(|| launchers.iter().find(|(_, a)| *a).map(|(l, _)| l.id.clone()))
                .ok_or_else(|| CliError::new("not_found", 3, "no agent launcher is installed").hint("copy the brief with `poo prompt <target>`"))?;
            let l = launchers.iter().find(|(l, _)| l.id == pick).map(|(l, _)| l.clone()).ok_or_else(|| CliError::new("not_found", 3, format!("no launcher `{}`", pick)))?;
            let msg = poo::ask::launch(&ctx.cfg, &l, &b)?;
            if out.json {
                emit(&out, &json!({"ok": true, "message": msg, "launcher": l.id}));
            } else {
                println!("{}", msg);
            }
        }
        Cmd::Hooks { cmd } => match cmd.unwrap_or(HooksCmd::Status) {
            HooksCmd::Status => {
                let st = poo::hooks::status();
                if out.json {
                    emit(&out, &json!({"targets": st, "on_agent_done": ctx.cfg.hooks.on_agent_done, "remove_landed_worktrees": ctx.cfg.hooks.remove_landed_worktrees}));
                } else {
                    for t in &st {
                        println!("{:<8} {:<9} {:<13} {}", t.id, if t.detected { "found" } else { "-" }, if t.installed { "installed" } else { "not installed" }, t.file);
                    }
                    println!("\nWhen an agent finishes in a worktree: {} (hooks.on_agent_done: landed | always | off)", ctx.cfg.hooks.on_agent_done);
                    println!("Hooks are off until you run `poo hooks install claude|codex|antigravity|all`.");
                }
            }
            HooksCmd::Install { agent, yes } => {
                let agent = poo::agent::canonical_id(&agent).to_string();
                check_id("agent", &agent, &["claude", "codex", "antigravity", "all"])?;
                agent_gate(yes, format!("installing the {} hook makes poo clean a worktree's build output whenever that agent finishes there", agent))?;
                let ids: Vec<&str> = if agent == "all" { poo::hooks::status().iter().filter(|t| t.detected).map(|t| t.id).collect() } else { vec![agent.as_str()] };
                let mut done = vec![];
                for id in ids {
                    done.push(poo::hooks::install(id).map_err(|e| CliError::new("hooks", 1, format!("{:#}", e)))?);
                }
                if out.json { emit(&out, &json!({"done": done})); } else { for d in done { println!("{}", d); } }
            }
            HooksCmd::Uninstall { agent } => {
                let agent = poo::agent::canonical_id(&agent).to_string();
                check_id("agent", &agent, &["claude", "codex", "antigravity", "all"])?;
                let ids: Vec<&str> = if agent == "all" { vec!["claude", "codex", "antigravity"] } else { vec![agent.as_str()] };
                let mut done = vec![];
                for id in ids {
                    done.push(poo::hooks::uninstall(id).map_err(|e| CliError::new("hooks", 1, format!("{:#}", e)))?);
                }
                if out.json { emit(&out, &json!({"done": done})); } else { for d in done { println!("{}", d); } }
            }
            HooksCmd::Log { limit } => {
                let text = std::fs::read_to_string(poo::config::state_dir().join("hooks.log")).unwrap_or_default();
                let lines: Vec<&str> = text.lines().rev().take(limit).collect();
                if out.json { emit(&out, &json!({"log": lines})); } else { for l in lines.into_iter().rev() { println!("{}", l); } }
            }
        },
        Cmd::Hook { cmd: HookCmd::AgentDone { agent, cwd, detached } } => {
            // Hooks must never fail the agent: log and exit 0.
            if let Err(e) = poo::hooks::agent_done(&agent, cwd, detached) {
                let _ = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(poo::config::state_dir().join("hooks.log"))
                    .map(|mut f| writeln!(f, "{} {} error: {:#}", poo::util::iso8601(poo::util::now()), agent, e));
            }
        }
        Cmd::Watch { debounce, every } => {
            poo::watch::run(
                &mut ctx,
                &poo::watch::WatchOptions {
                    debounce: std::time::Duration::from_secs_f64(debounce.max(0.2)),
                    every: std::time::Duration::from_secs(every.max(30)),
                    json: out.json,
                },
            )?;
        }
        Cmd::Doctor => {
            let (roots, detected) = ctx.cfg.effective_roots();
            let st = poo::agent::status();
            let tools: std::collections::BTreeMap<String, bool> = ["git", "xcrun", "docker", "brew", "claude", "codex", "agy"]
                .iter()
                .map(|t| (t.to_string(), poo::util::which(t).is_some()))
                .collect();
            let v = json!({
                "version": poo::VERSION,
                "binary": std::env::current_exe().ok(),
                "config": poo::config::config_path(),
                "state": poo::config::state_dir(),
                "roots": roots, "roots_detected": detected,
                "mods": ctx.cat.mods.len(), "rules": ctx.cat.rules.len(), "mod_errors": ctx.cat.errors,
                "safety_errors": poo::safety::invalid(&ctx.cfg.safety, &ctx.cat),
                "report_age_seconds": poo::scan::load_report().map(|r| poo::util::now() - r.scanned_at),
                "staging_leftovers": poo::delete::staging_leftovers(),
                "tools": tools,
                "integrations": st,
                "managed_by": poo::update::manager(),
                "release_build": poo::update::is_release_build(),
            });
            if out.json {
                emit(&out, &v);
            } else {
                print_doctor(&ctx, &roots, detected, &st);
            }
        }
        Cmd::Gc => {
            let freed = clean::empty_graveyard();
            if out.json {
                emit(&out, &json!({"freed_bytes": freed}));
            } else {
                println!("Freed {} of leftovers.", bytes(freed));
            }
        }
    }
    Ok(())
}

/// `poo doctor` for people: one line per check, with what to do when it fails.
fn print_doctor(ctx: &Ctx, roots: &[std::path::PathBuf], detected: bool, integrations: &[poo::agent::Target]) {
    let st = render::Style::new();
    let line = |ok: Option<bool>, what: String, hint: Option<String>| {
        let mark = match ok {
            Some(true) => st.good("✓"),
            Some(false) => st.note("✗"),
            None => st.dim("–"),
        };
        let w = render::width();
        for (i, l) in render::wrap(&what, w.saturating_sub(2), 2).into_iter().enumerate() {
            println!("{} {}", if i == 0 { mark.clone() } else { " ".into() }, l);
        }
        if let Some(h) = hint {
            for l in render::wrap(&h, w.saturating_sub(2), 0) {
                println!("  {}", st.dim(&l));
            }
        }
    };
    let exe = std::env::current_exe().ok();
    let exe_real = exe.as_ref().and_then(|e| std::fs::canonicalize(e).ok());
    let managed = poo::update::manager();

    // Version and updates, from the last check on record (doctor never goes online).
    match poo::update::last_check() {
        Some((_, latest)) if poo::update::newer(&latest, poo::VERSION) => line(
            Some(false),
            format!("poo {} (version {} is available)", poo::VERSION, latest),
            Some(managed.clone().map(|m| format!("update with {}", m)).unwrap_or_else(|| "run `poo update`".into())),
        ),
        Some((at, _)) => line(Some(true), format!("poo {} is the latest (checked {})", poo::VERSION, poo::util::age(at)), None),
        None => line(None, format!("poo {} (no update check yet)", poo::VERSION), Some("run `poo update --check`".into())),
    }

    // Full Disk Access.
    if poo::util::has_full_disk_access() {
        line(Some(true), "Full Disk Access granted".into(), None);
    } else {
        line(
            Some(false),
            "No Full Disk Access: some caches, Mail, Messages and protected folders are skipped".into(),
            Some(format!(
                "System Settings > Privacy & Security > Full Disk Access, then add {}",
                exe_real.as_ref().map(|e| tilde(e)).unwrap_or_else(|| "poo".into())
            )),
        );
    }

    // On PATH, and whether it is this copy.
    match poo::util::which("poo") {
        Some(p) => {
            let same = std::fs::canonicalize(&p).ok() == exe_real;
            let note = if same || exe_real.is_none() { String::new() } else { format!(" (a different copy than this one, {})", exe_real.as_ref().map(|e| tilde(e)).unwrap_or_default()) };
            line(Some(true), format!("`poo` is on PATH at {}{}", tilde(&p), note), None);
        }
        None => line(
            Some(false),
            "`poo` is not on PATH, so agents and scripts cannot find it".into(),
            Some(match exe_real.as_ref().and_then(|e| e.parent()) {
                Some(d) => format!("add {} to PATH, or link it: ln -s {} ~/.local/bin/poo", tilde(d), exe_real.as_ref().map(|e| e.to_string_lossy().to_string()).unwrap_or_default()),
                None => "reinstall poo (see the README)".into(),
            }),
        ),
    }

    // Your own safety lists: an entry that does not parse is skipped, so say so.
    for e in poo::safety::invalid(&ctx.cfg.safety, &ctx.cat) {
        line(Some(false), format!("Skipped in config.toml: {}", e), Some("fix or remove it: `poo config rm <key> <entry>` or `poo config edit`".into()));
    }

    // Folders an interrupted clean moved aside that nothing puts back on its own.
    for d in poo::delete::staging_leftovers() {
        line(
            Some(false),
            format!("An interrupted clean left folders in {}", tilde(&d)),
            Some("`poo gc` puts back what it can; move anything else you need out of there by hand".into()),
        );
    }

    // Roots.
    let missing: Vec<&String> = ctx.cfg.roots.iter().filter(|r| !poo::util::expand(r).is_dir()).collect();
    if roots.is_empty() {
        line(Some(false), "No dev roots to walk".into(), Some("run `poo setup`, or `poo roots add ~/dev`".into()));
    } else {
        let list = roots.iter().map(|r| tilde(r)).collect::<Vec<_>>().join(", ");
        let how = if detected { "detected" } else { "configured" };
        line(Some(true), format!("{} root{} ({}): {}", roots.len(), if roots.len() == 1 { "" } else { "s" }, how, list), detected.then(|| "pin them with `poo setup` or `poo roots add <path>`".to_string()));
    }
    if !missing.is_empty() {
        line(
            Some(false),
            format!("configured root{} not found: {}", if missing.len() == 1 { "" } else { "s" }, missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")),
            Some("remove with `poo roots rm <path>`".into()),
        );
    }

    // Config and mods (a config that does not load stops poo before this point).
    line(Some(true), format!("config is valid ({})", tilde(&poo::config::config_path())), None);
    if ctx.cat.errors.is_empty() {
        line(Some(true), format!("{} mod{}, {} rules load cleanly", ctx.cat.mods.len(), if ctx.cat.mods.len() == 1 { "" } else { "s" }, ctx.cat.rules.len()), None);
    } else {
        line(
            Some(false),
            format!("{} mod error{}: {}", ctx.cat.errors.len(), if ctx.cat.errors.len() == 1 { "" } else { "s" }, ctx.cat.errors[0]),
            Some("see `poo mods validate --text`".into()),
        );
    }

    // Last scan.
    match poo::scan::load_report() {
        Some(r) => line(Some(true), format!("last scan {}", poo::util::age(r.scanned_at)), None),
        None => line(Some(false), "no scan yet".into(), Some("run `poo scan` (the first full scan takes a minute or two on a busy disk)".into())),
    }

    // Coding agent integrations: only the agents found on this Mac.
    let found: Vec<&poo::agent::Target> = integrations.iter().filter(|t| t.detected).collect();
    if found.is_empty() {
        line(None, "no coding agents found for the skill or MCP server".into(), None);
    }
    for t in found {
        let skill = match (t.skill_path.is_some(), t.skill_installed, t.skill_current) {
            (false, _, _) => None,
            (true, true, true) => Some((true, "skill current")),
            (true, true, false) => Some((false, "skill outdated")),
            (true, false, _) => Some((false, "no skill")),
        };
        let mcp = t.mcp_config.is_some().then_some(if t.mcp_registered { (true, "MCP installed") } else { (false, "no MCP server") });
        let parts: Vec<(bool, &str)> = skill.into_iter().chain(mcp).collect();
        let ok = parts.iter().all(|(ok, _)| *ok);
        let text = parts.iter().map(|(_, s)| *s).collect::<Vec<_>>().join(", ");
        line(Some(ok), format!("{}: {}", t.name, text), (!ok).then(|| format!("run `poo integration install {}`", t.id)));
    }

    // Schedules need the launchd agent.
    let enabled = ctx.cfg.schedule.iter().filter(|s| s.enabled).count();
    if enabled == 0 {
        line(None, "no schedules".into(), Some("see `poo schedule presets`".into()));
    } else if poo::schedule::agent_loaded() {
        line(Some(true), format!("scheduler running for {} schedule{}", enabled, if enabled == 1 { "" } else { "s" }), None);
    } else {
        line(
            Some(false),
            format!("{} schedule{} on, but the scheduler is not {}", enabled, if enabled == 1 { "" } else { "s" }, if poo::schedule::agent_installed() { "loaded" } else { "installed" }),
            Some("run `poo schedule install`".into()),
        );
    }

    // Tools poo uses when they are there.
    if poo::util::which("git").is_none() {
        line(Some(false), "git not found: worktrees and ignored-folder checks are off".into(), Some("install the Xcode command line tools: xcode-select --install".into()));
    }
}

/// What a schedule does and would clean right now, for the user to approve.
fn schedule_summary(ctx: &mut Ctx, s: &poo::config::Schedule) -> String {
    let when = format!("every {}{}{}", s.every, s.at.as_ref().map(|a| format!(" at {}", a)).unwrap_or_default(), s.when_free_below.as_ref().map(|b| format!(" when free space is below {}", b)).unwrap_or_default());
    match poo::mcp::schedule_preview(ctx, s) {
        Ok(v) => {
            let w = &v["would_clean_now"];
            let names: Vec<&str> = w["items"].as_array().map(|a| a.iter().take(8).filter_map(|i| i["name"].as_str()).collect()).unwrap_or_default();
            format!("schedule `{}` runs plan `{}` {}; right now it would clean {} in {} ({}). Scheduled runs skip items with risks", s.id, s.plan, when, bytes(w["bytes"].as_u64().unwrap_or(0)), plural(w["count"].as_u64().unwrap_or(0), "item"), names.join(", "))
        }
        Err(_) => format!("schedule `{}` runs plan `{}` {}", s.id, s.plan, when),
    }
}

fn schedule_cmd(ctx: &mut Ctx, out: &Out, cmd: ScheduleCmd) -> R {
    use poo::schedule as sch;
    let save_sync = |cfg: &poo::config::Config, what: String| -> R {
        cfg.save()?;
        let note = sch::sync_agent(cfg).map_err(|e| CliError::new("schedule", 1, format!("{:#}", e)))?;
        if out.json {
            emit(out, &json!({"ok": true, "changed": what, "agent": note}));
        } else {
            println!("{}", what);
            if let Some(n) = note {
                println!("{}", n);
            }
        }
        Ok(())
    };
    match cmd {
        ScheduleCmd::Ls => {
            let state = sch::load_state();
            let list: Vec<Value> = ctx
                .cfg
                .schedule
                .iter()
                .map(|s| {
                    let last = state.last_run.get(&s.id);
                    json!({"schedule": s, "last_run": last, "next_run": s.enabled.then(|| sch::next_run(s, &state))})
                })
                .collect();
            if out.json {
                emit(out, &json!({"schedules": list, "agent_installed": sch::agent_installed(), "agent_loaded": sch::agent_loaded(), "last_tick": state.last_tick}));
            } else if ctx.cfg.schedule.is_empty() {
                println!("No schedules. Try `poo schedule add nightly` (see `poo schedule presets`).");
            } else {
                let agent = if sch::agent_loaded() { "running" } else if sch::agent_installed() { "installed, not loaded" } else { "not installed" };
                render::schedules(&ctx.cfg.schedule, &state, agent);
            }
            Ok(())
        }
        ScheduleCmd::Presets => {
            let p: Vec<Value> = sch::presets().into_iter().map(|(id, d, s)| json!({"id": id, "description": d, "schedule": s})).collect();
            if out.json {
                emit(out, &json!({"presets": p}));
            } else {
                for (id, d, _) in sch::presets() {
                    println!("{:<8} {}", id, d);
                }
            }
            Ok(())
        }
        ScheduleCmd::Add { id, preset, plan, every, at, when_free_below, target_free, max, bucket, exclude_bucket, tag, exclude_tag, no_notify, yes } => {
            let base = preset
                .as_deref()
                .or(if plan.is_none() && every.is_none() { Some(id.as_str()) } else { None })
                .and_then(|p| sch::presets().into_iter().find(|(pid, _, _)| *pid == p).map(|(_, _, s)| s));
            let mut s = base.unwrap_or(poo::config::Schedule {
                id: id.clone(),
                plan: "stale".into(),
                every: "1d".into(),
                at: None,
                when_free_below: None,
                target_free: None,
                max_bytes: None,
                buckets: vec![],
                exclude_buckets: vec![],
                tags: vec![],
                exclude_tags: vec![],
                enabled: true,
                notify: true,
            });
            s.id = id.clone();
            if let Some(v) = plan { s.plan = v; }
            if let Some(v) = every { s.every = v; }
            if at.is_some() { s.at = at; }
            if when_free_below.is_some() { s.when_free_below = when_free_below; }
            if target_free.is_some() { s.target_free = target_free; }
            if max.is_some() { s.max_bytes = max; }
            if !bucket.is_empty() { s.buckets = bucket; }
            if !exclude_bucket.is_empty() { s.exclude_buckets = exclude_bucket; }
            if !tag.is_empty() { s.tags = tag; }
            if !exclude_tag.is_empty() { s.exclude_tags = exclude_tag; }
            if no_notify { s.notify = false; }
            sch::validate(&s, &ctx.cat).map_err(|e| CliError::new("usage", 2, e.to_string()))?;
            if !yes && poo::agent::agent_context().is_some() {
                agent_gate(false, schedule_summary(ctx, &s))?;
            }
            let mut cfg = ctx.cfg.clone();
            cfg.schedule.retain(|x| x.id != s.id);
            cfg.schedule.push(s.clone());
            save_sync(&cfg, format!("schedule `{}`: plan {} every {}{}", s.id, s.plan, s.every, s.at.map(|a| format!(" at {}", a)).unwrap_or_default()))
        }
        ScheduleCmd::Rm { id } | ScheduleCmd::Enable { id, .. } | ScheduleCmd::Disable { id } if !ctx.cfg.schedule.iter().any(|s| s.id == id) => {
            Err(CliError::new("not_found", 3, format!("no schedule `{}`", id)))
        }
        ScheduleCmd::Rm { id } => {
            let mut cfg = ctx.cfg.clone();
            cfg.schedule.retain(|s| s.id != id);
            save_sync(&cfg, format!("removed schedule `{}`", id))
        }
        ScheduleCmd::Enable { id, yes } => {
            if !yes && poo::agent::agent_context().is_some() {
                let s = ctx.cfg.schedule.iter().find(|s| s.id == id).cloned().unwrap();
                agent_gate(false, schedule_summary(ctx, &s))?;
            }
            let mut cfg = ctx.cfg.clone();
            cfg.schedule.iter_mut().filter(|s| s.id == id).for_each(|s| s.enabled = true);
            save_sync(&cfg, format!("enabled schedule `{}`", id))
        }
        ScheduleCmd::Disable { id } => {
            let mut cfg = ctx.cfg.clone();
            cfg.schedule.iter_mut().filter(|s| s.id == id).for_each(|s| s.enabled = false);
            save_sync(&cfg, format!("disabled schedule `{}`", id))
        }
        ScheduleCmd::Run { id, dry_run } => {
            let s = ctx.cfg.schedule.iter().find(|s| s.id == id).cloned().ok_or_else(|| CliError::new("not_found", 3, format!("no schedule `{}`", id)))?;
            let rec = sch::run(ctx, &s, dry_run)?;
            if out.json {
                emit(out, &serde_json::to_value(&rec).unwrap_or_default());
            } else {
                println!("{}: {} {} ({} cleaned, {} skipped, {} failed). {} free.", id, rec.status, bytes(rec.freed_bytes), rec.cleaned, rec.skipped, rec.failed, bytes(rec.free_after));
                if !rec.message.is_empty() {
                    println!("{}", rec.message);
                }
            }
            Ok(())
        }
        ScheduleCmd::Tick => {
            let done = sch::tick()?;
            if out.json {
                emit(out, &json!({"ran": done.iter().map(|(id, r)| json!({"id": id, "record": r})).collect::<Vec<_>>()}));
            }
            Ok(())
        }
        ScheduleCmd::Install => {
            let p = sch::install_agent()?;
            save_sync(&ctx.cfg, format!("installed {}", tilde(&p)))
        }
        ScheduleCmd::Uninstall => {
            sch::uninstall_agent()?;
            if !out.json {
                println!("scheduler agent removed; schedules stay in config.toml");
            }
            Ok(())
        }
        ScheduleCmd::Log { limit } => {
            let text = std::fs::read_to_string(poo::config::state_dir().join("scheduler.log")).unwrap_or_default();
            let lines: Vec<&str> = text.lines().rev().take(limit).collect();
            if out.json {
                emit(out, &json!({"log": lines}));
            } else {
                for l in lines.into_iter().rev() {
                    println!("{}", l);
                }
            }
            Ok(())
        }
    }
}

fn backups_cmd(ctx: &Ctx, out: &Out, cmd: BackupsCmd) -> R {
    use poo::backup;
    match cmd {
        BackupsCmd::Ls => {
            let list = backup::list();
            let total = backup::total_bytes(&list);
            if out.json {
                emit(out, &json!({"backups": list, "total_bytes": total, "dir": backup::dir(), "budget_bytes": ctx.cfg.backup.max_backup_bytes, "auto_prune_days": ctx.cfg.backup.auto_prune_days}));
            } else if list.is_empty() {
                println!("No backups. poo saves small ignored files, stashes and rescue branches here before removing worktrees.");
            } else {
                render::backups(&list, total, &ctx.cfg.backup);
            }
            Ok(())
        }
        BackupsCmd::Prune { ids, older_than, all, dry_run, yes } => {
            let days = match older_than {
                Some(s) => Some(s.trim_end_matches('d').parse::<u32>().map_err(|_| CliError::new("usage", 2, "use --older-than 30d"))?),
                None if all => Some(0),
                None => None,
            };
            if ids.is_empty() && days.is_none() {
                return Err(CliError::new("usage", 2, "pass backup ids, --older-than 30d or --all"));
            }
            if !dry_run && !yes && (!is_tty(0) || out.json) {
                return Err(CliError::new("needs_approval", 5, "pruning backups is permanent").hint("pass --yes"));
            }
            if !dry_run && !yes && !confirm("Prune these backups permanently (stashes are dropped, rescue branches deleted)?") {
                println!("Cancelled.");
                return Ok(());
            }
            let r = backup::prune(&ids, days, false, dry_run);
            if out.json {
                emit(out, &serde_json::to_value(&r).unwrap_or_default());
            } else {
                println!("{} {} backup(s), {}.", if dry_run { "Would prune" } else { "Pruned" }, r.pruned.len(), bytes(r.freed_bytes));
                for (id, e) in &r.failed {
                    println!("✗ {}: {}", id, e);
                }
            }
            Ok(())
        }
        BackupsCmd::Restore { id, yes } => {
            // An unknown id fails before asking for --yes.
            if !backup::list().iter().any(|b| b.id == id) {
                return Err(CliError::new("not_found", 3, format!("no backup `{}`", id)).hint("ids come from `poo backups`"));
            }
            if !yes && !is_tty(0) {
                return Err(CliError::new("needs_approval", 5, "restoring writes files into the original folder").hint("pass --yes"));
            }
            let (msg, n) = backup::restore(&id)?;
            if out.json {
                emit(out, &json!({"ok": true, "message": msg, "files": n}));
            } else {
                println!("{}", msg);
            }
            Ok(())
        }
        BackupsCmd::Enforce => {
            let r = backup::enforce(&ctx.cfg.backup);
            if out.json {
                emit(out, &serde_json::to_value(&r).unwrap_or_default());
            } else {
                println!("Pruned {} backup(s), {}.", r.pruned.len(), bytes(r.freed_bytes));
            }
            Ok(())
        }
        BackupsCmd::Path => {
            println!("{}", backup::dir().display());
            Ok(())
        }
    }
}

fn select_rules(ctx: &Ctx, sel: &RuleSelect) -> Vec<String> {
    ops::select_rules(&ctx.cat, sel.id.as_deref(), sel.tag.as_deref(), sel.group.as_deref(), sel.bucket.as_deref(), sel.stack.as_deref())
}

fn human_setup(ctx: &mut Ctx) -> R {
    if !is_tty(0) {
        return Err(CliError::new("usage", 2, "interactive setup needs a terminal").hint("agents: run `poo setup --agent`"));
    }
    println!("Let's find your dev folders. poo walks these for build output, dependencies and worktrees.\n");
    let detected = poo::config::detect_roots();
    let mut roots: Vec<String> = vec![];
    let mut refused: Vec<String> = vec![];
    for d in detected {
        let q = format!("Include {}?", tilde(&d));
        eprint!("{} [Y/n] ", q);
        let _ = std::io::stderr().flush();
        let mut s = String::new();
        let _ = std::io::stdin().read_line(&mut s);
        if matches!(s.trim().to_lowercase().as_str(), "n" | "no") {
            refused.push(tilde(&d));
        } else {
            roots.push(tilde(&d));
        }
    }
    loop {
        eprint!("Add another folder (empty to finish): ");
        let _ = std::io::stderr().flush();
        let mut s = String::new();
        let _ = std::io::stdin().read_line(&mut s);
        let s = s.trim();
        if s.is_empty() {
            break;
        }
        let p = poo::util::expand(s);
        if p.is_dir() {
            roots.push(tilde(&std::fs::canonicalize(&p).unwrap_or(p)));
        } else {
            eprintln!("  {} is not a folder", s);
        }
    }
    let mut cfg = ctx.cfg.clone();
    // No roots means "walk what you detect": a folder turned down goes in scan.exclude so
    // it stays out even then. `poo roots add` takes it back out.
    for r in refused {
        if !roots.contains(&r) && !cfg.scan.exclude.contains(&r) {
            cfg.scan.exclude.push(r);
        }
    }
    cfg.roots = roots;
    cfg.setup.completed_at = Some(poo::util::now());
    cfg.setup.by = Some("poo setup".into());
    cfg.save()?;
    ctx.reload()?;
    println!("\nSaved. Scanning…");
    let out = Out { json: false };
    let r = ops::report(ctx, true, scan_opts(&out, false))?;
    clear_progress(&out);
    render::overview(&r);
    println!("\nWant your coding agent to use poo? `poo integration install all`, then ask it to run `poo setup --agent`.");
    Ok(())
}

/// `poo --help` lists commands by what you want to do instead of one long list. Every
/// visible subcommand must appear in exactly one group (a test checks).
const HELP_GROUPS: &[(&str, &[&str])] = &[
    ("Look", &["ui", "overview", "ls", "show", "projects", "worktrees", "growth", "history"]),
    ("Clean", &["plan", "clean", "free", "backups", "gc"]),
    ("Keep it tidy", &["scan", "watch", "schedule", "hooks"]),
    ("Agents", &["mcp", "integration", "prompt", "ask"]),
    ("Set up and extend", &["setup", "roots", "config", "buckets", "rules", "mods", "catalog", "suggest", "doctor", "update"]),
];

fn grouped_help(cmd: &clap::Command) -> String {
    let width = render::width().min(100);
    let name_w = 13;
    let mut out = String::new();
    for (title, names) in HELP_GROUPS {
        out.push_str(&format!("{}:\n", title));
        for n in *names {
            let Some(sc) = cmd.find_subcommand(n) else { continue };
            let about = sc.get_about().map(|a| a.to_string()).unwrap_or_default();
            let about = about.trim_end_matches('.');
            for (i, l) in render::wrap(about, width.saturating_sub(name_w + 2), 0).into_iter().enumerate() {
                if i == 0 {
                    out.push_str(&format!("  {:<w$}{}\n", n, l, w = name_w));
                } else {
                    out.push_str(&format!("  {:<w$}{}\n", "", l, w = name_w));
                }
            }
        }
        out.push('\n');
    }
    out.push_str(&format!("  {:<w$}{}\n", "help", "Help for a command: poo help <command> or poo <command> --help", w = name_w));
    out
}

fn cli_command() -> clap::Command {
    let cmd = Cli::command();
    let groups = grouped_help(&cmd);
    let template = format!("{{about-with-newline}}\n{{usage-heading}} {{usage}}\n\nNew here? Run `poo setup`, then `poo`.\nRun `poo` in a terminal for the interactive view; pipe it for JSON.\n\n{}\nOptions:\n{{options}}{{after-help}}", groups);
    cmd.help_template(template)
}

fn main() -> ExitCode {
    // The detached sender of queued error reports (see telemetry.rs).
    if std::env::args().nth(1).as_deref() == Some(poo::telemetry::FLUSH_ARG) {
        poo::telemetry::flush();
        return ExitCode::SUCCESS;
    }
    poo::telemetry::install_panic_hook();
    let matches = cli_command().get_matches();
    let command = matches.subcommand_name().unwrap_or("overview").to_string();
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(c) => c,
        Err(e) => e.exit(),
    };
    let json_errors = cli.json || (!cli.text && !is_tty(1));
    if !json_errors && is_tty(2) && command != "ui" && cli.cmd.is_some() {
        if let Some(n) = poo::telemetry::notice_once() {
            eprintln!("{}", render::Style::new().dim(&n));
        }
    }
    let result = real_main(cli);
    if let Err(e) = &result {
        poo::telemetry::cli_error(&command, e.kind, &e.message);
    }
    poo::telemetry::flush_in_background();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if json_errors {
                eprintln!("{}", json!({"error": {"kind": e.kind, "message": e.message, "hint": e.hint}}));
            } else {
                eprintln!("error: {}", e.message);
                if let Some(h) = e.hint {
                    eprintln!("hint: {}", h);
                }
            }
            ExitCode::from(e.code)
        }
    }
}

mod contrib_cmd;


/// Refreshes skills poo installed so they match the new binary.
fn refresh_skills() {
    for t in poo::agent::status().into_iter().filter(|t| t.skill_installed && !t.skill_current) {
        let _ = poo::agent::install(t.id, true, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_groups_cover_every_command_once() {
        let cmd = Cli::command();
        let mut seen = std::collections::HashSet::new();
        for (_, names) in HELP_GROUPS {
            for n in *names {
                assert!(cmd.find_subcommand(n).is_some(), "help lists `{}`, which is not a command", n);
                assert!(seen.insert(*n), "`{}` is in two help groups", n);
            }
        }
        for sc in cmd.get_subcommands().filter(|c| !c.is_hide_set()) {
            assert!(seen.contains(sc.get_name()), "`poo {}` is missing from the grouped --help", sc.get_name());
        }
    }

    fn item(name: &str, cost: &str, rebuild: Option<&str>) -> poo::model::Item {
        serde_json::from_value(json!({
            "id": name, "path": format!("/x/{}", name), "name": name, "rule": "r", "bucket": "build", "group": "g",
            "bytes": 1_000_000, "total_bytes": 1_000_000, "files": 1, "tier": "cold", "cost": cost, "reasons": [],
            "rebuild": rebuild, "action": {"kind": "delete"},
        }))
        .unwrap()
    }

    #[test]
    fn clean_question_says_permanent_and_how_it_comes_back() {
        let items = vec![item("a", "rebuild", Some("cargo build")), item("b", "redownload", Some("npm install")), item("c", "rebuild", Some("cargo build"))];
        assert_eq!(clean_question(&items, 68_200_000, false, 0), "Delete 3 items permanently, 68.2 MB? They come back with cargo build / npm install.");
        assert_eq!(clean_question(&items[..1], 1_000_000, true, 0), "Move 1 item, 1.00 MB, to the Trash? It comes back with cargo build.");
        let data = vec![item("backup", "data", None)];
        assert_eq!(clean_question(&data, 1_000_000, false, 1), "Delete 1 item permanently, 1.00 MB? 1 is your data: poo cannot bring it back. 1 with warnings above.");
    }

    #[test]
    fn cli_definition_is_valid() {
        cli_command().debug_assert();
    }
}
