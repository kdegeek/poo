use crate::model::{BucketSpec, PlanSpec, ProjectPolicy, RuleSpec, Tier};
use crate::util::{expand, home};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// `~/.config/poo` unless `POO_CONFIG_DIR` or `POO_HOME` says otherwise.
pub fn config_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("POO_CONFIG_DIR") {
        return PathBuf::from(p);
    }
    if let Some(p) = std::env::var_os("POO_HOME") {
        return PathBuf::from(p).join("config");
    }
    if let Some(p) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(p).join("poo");
    }
    home().join(".config/poo")
}

/// `~/.local/state/poo` for the scan cache, history and graveyard.
pub fn state_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("POO_STATE_DIR") {
        return PathBuf::from(p);
    }
    if let Some(p) = std::env::var_os("POO_HOME") {
        return PathBuf::from(p).join("state");
    }
    if let Some(p) = std::env::var_os("XDG_STATE_HOME") {
        return PathBuf::from(p).join("poo");
    }
    home().join(".local/state/poo")
}

pub fn mods_dir() -> PathBuf {
    config_dir().join("mods")
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.toml")
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectConfig {
    pub policy: Option<ProjectPolicy>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AgentsConfig {
    /// Highest tier an agent may clean through MCP without `approved_by_user`.
    pub auto_clean_max_tier: Tier,
    /// Terminal app terminal launchers open (Terminal, iTerm, Ghostty, Warp...).
    pub terminal_app: String,
    /// Launcher `poo ask` uses when none is named.
    pub default_launcher: Option<String>,
}

impl Default for AgentsConfig {
    fn default() -> Self {
        Self { auto_clean_max_tier: Tier::Cold, terminal_app: "Terminal".into(), default_launcher: None }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ScanConfig {
    pub max_depth: usize,
    /// Paths (globs allowed) never walked.
    pub exclude: Vec<String>,
    /// Items smaller than this are dropped from reports.
    pub min_item_bytes: u64,
    /// Default warm window for rules that do not set one.
    pub warm_days: u32,
    /// Reports younger than this are reused as they are; older ones update from the
    /// file-change journal first (usually well under a second).
    pub fresh_seconds: u64,
    /// When the journal cannot help (it needs a full walk), reports younger than this are
    /// still reused by `poo ls` and friends instead of blocking on a full walk.
    pub cache_minutes: u64,
    /// Rebuildable things untouched this many days (and with nobody working there) are idle.
    pub idle_days: u32,
    /// Per repo, this many most recently used checkouts keep their builds warm.
    pub keep_recent_checkouts: usize,
    /// Builds of other checkouts become idle after this many hours without use.
    pub idle_hours: u32,
    /// Builds of a worktree whose commits already landed go cold after this many idle hours.
    pub landed_idle_hours: u32,
    /// Builds of an agent worktree nobody has open go idle after this many hours: agents
    /// make one worktree per task and rarely come back once it is done.
    pub worktree_idle_hours: u32,
    /// Ask GitHub (through an installed, signed-in `gh`) whether a worktree's pull request
    /// merged. Catches squash merges of branches that changed after the merge.
    pub pr_lookup: bool,
    /// relaxed | default | eager: scales every warm and idle window (x2, x1, x0.5).
    pub pace: Pace,
    /// Anything used this recently (minutes) is active now: no plan cleans it.
    pub hot_minutes: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pace {
    Relaxed,
    #[default]
    Default,
    Eager,
}

impl ScanConfig {
    /// A window in seconds after the pace is applied.
    pub fn window(&self, secs: i64) -> i64 {
        match self.pace {
            Pace::Relaxed => secs * 2,
            Pace::Default => secs,
            Pace::Eager => secs / 2,
        }
    }
}

impl Default for ScanConfig {
    fn default() -> Self {
        Self {
            max_depth: 14,
            exclude: vec![],
            min_item_bytes: 1_000_000,
            warm_days: 7,
            fresh_seconds: 20,
            cache_minutes: 60,
            idle_days: 3,
            keep_recent_checkouts: 2,
            idle_hours: 6,
            landed_idle_hours: 1,
            worktree_idle_hours: 4,
            pr_lookup: true,
            pace: Pace::Default,
            hot_minutes: 60,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct UpdatesConfig {
    pub check: bool,
    /// Install new releases in the background (script installs only).
    pub auto: bool,
    pub channel: String,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self { check: true, auto: true, channel: "stable".into() }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SetupState {
    pub completed_at: Option<i64>,
    pub by: Option<String>,
    pub notes: Option<String>,
}

/// What poo saves before cleaning, and for how long.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BackupConfig {
    /// Copy small ignored files (.env, Local.xcconfig) before removing a worktree.
    pub config_files: bool,
    /// Opt-in: copy ignored folders and large ignored files no rule explains (run output,
    /// notes, saves) before removing a worktree; one that holds more than `max_total_bytes`
    /// stays. Off (default): removal erases them, as `git worktree remove` does.
    pub ignored_data: bool,
    /// Largest single file copied as a config file.
    pub max_file_bytes: u64,
    /// Most copied per worktree.
    pub max_total_bytes: u64,
    /// Stash uncommitted work before a forced worktree removal (off: refuse instead).
    pub stash_dirty: bool,
    /// Save detached commits to a poo/ branch before a danger-mode removal.
    pub rescue_branches: bool,
    /// Move deleted folders to the Trash instead of deleting them.
    pub use_trash: bool,
    /// Delete poo's file backups older than this many days (0 keeps them until you prune).
    pub auto_prune_days: u32,
    /// Also drop poo's stashes and rescue branches after `auto_prune_days`.
    pub auto_prune_git: bool,
    /// Total size budget for file backups; the oldest go first when it is exceeded.
    pub max_backup_bytes: u64,
}

impl Default for BackupConfig {
    fn default() -> Self {
        Self {
            config_files: true,
            ignored_data: false,
            max_file_bytes: 1_000_000,
            max_total_bytes: 50_000_000,
            stash_dirty: true,
            rescue_branches: true,
            use_trash: false,
            auto_prune_days: 90,
            auto_prune_git: false,
            max_backup_bytes: 2_000_000_000,
        }
    }
}

/// What the menu bar item and its panel show (Poo.app reads this and follows changes live).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct MenubarConfig {
    /// Show Poo in the menu bar. Off: Poo is a regular Dock app.
    pub show: bool,
    /// The status item: icon, free, not_in_use, percent_free, or several joined with `+`
    /// ("free+not_in_use"). The icon always shows when there is no text.
    pub title: String,
    /// Tint the free space orange when it falls below `warn_below` (off by default: calm).
    pub warn: bool,
    /// Low-space threshold for the tint: "10%" of the disk or a size like "20G".
    pub warn_below: String,
    /// Post a calm notification when free space falls below `warn_below` (off by default).
    pub notify: bool,
    /// Panel sections, top to bottom: health (what you can free, growth), disk (bar), areas (pick and clean),
    /// buckets (one row and Clean button per bucket), freed (this week), schedules.
    pub sections: Vec<String>,
    /// How the areas are ordered: size (biggest first), bucket (bucket order) or name.
    pub area_order: String,
    /// Most areas listed before the rest fold into one row.
    pub max_areas: u32,
}

impl Default for MenubarConfig {
    fn default() -> Self {
        Self {
            show: true,
            title: "icon".into(),
            warn: false,
            warn_below: "10%".into(),
            notify: false,
            sections: vec!["areas".to_string()],
            area_order: "size".into(),
            max_areas: 6,
        }
    }
}

/// What happens when a coding agent finishes in a worktree (only once `poo hooks install` ran).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct HooksConfig {
    /// landed: clean a worktree's build output once its commits are in the main branch.
    /// always: whenever a Claude Code session ends in a worktree. off: do nothing.
    pub on_agent_done: String,
    /// Also remove the worktree itself when its work landed and nothing is uncommitted.
    pub remove_landed_worktrees: bool,
    pub notify: bool,
}

impl Default for HooksConfig {
    fn default() -> Self {
        Self { on_agent_done: "landed".into(), remove_landed_worktrees: false, notify: true }
    }
}

/// A routine cleanup the scheduler runs on its own (standard mode only).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    pub id: String,
    /// Plan to run: quick, stale, deep, emergency or one from a mod.
    pub plan: String,
    /// How often: 30m, 6h, 1d, 7d.
    pub every: String,
    /// Local time of day for daily or weekly runs, "03:30".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// Only run when free space is below this ("50G" or "10%").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when_free_below: Option<String>,
    /// Free least-regret items until this much is free ("80G" or "20%").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_free: Option<String>,
    /// Never clean more than this per run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buckets: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_buckets: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_tags: Vec<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default = "yes")]
    pub notify: bool,
}

fn yes() -> bool {
    true
}

/// What poo may treat as safe to delete, and what it cleans on its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SafetyConfig {
    /// Highest tier schedules and the low-disk guard clean on their own: junk, cold, idle
    /// or warm. Check-first and kept items are never cleaned on their own, whatever this says.
    /// A guard still below its trigger after that pass goes on to items in use, least
    /// regret first, so a full disk never waits on politeness.
    pub auto_max_tier: Tier,
    /// Never cleaned (kept), not even with `--include-in-use`. Folders (and what is inside
    /// them), globs (`~/dev/**/fixtures`), `bucket:<id>`, `rule:<id>` or `tag:<tag>`.
    pub keep: Vec<String>,
    /// Cleaned only when someone picks them: never by schedules, the guard, hooks, or agents
    /// without your approval. Same forms as `keep`.
    pub check_first: Vec<String>,
    /// Not in use as soon as nothing is using it right now: no waiting for days. Never
    /// overrides data, kept items, protected projects or check-first rules. Same forms as `keep`.
    pub disposable: Vec<String>,
}

impl Default for SafetyConfig {
    fn default() -> Self {
        Self { auto_max_tier: Tier::Idle, keep: vec![], check_first: vec![], disposable: vec![] }
    }
}

impl SafetyConfig {
    /// `auto_max_tier`, never above warm: hot, check-first and kept never clean on their own.
    pub fn auto_tier(&self) -> Tier {
        if self.auto_max_tier.rank() > Tier::Warm.rank() {
            Tier::Warm
        } else {
            self.auto_max_tier
        }
    }
}

/// Poo.app's own preferences. The CLI reads only `notify_cleans`, for scheduled runs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AppConfig {
    /// Open Poo.app at login. Unset: left as macOS has it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_at_login: Option<bool>,
    /// The overview's largest items: all | not_in_use.
    pub overview_items: String,
    /// How the overview draws areas: grouped (by what a clean costs) | ranked | classic.
    pub overview_area_style: String,
    /// A notification when schedules or the low-disk guard clean something. Off silences them
    /// all; a schedule's own `notify` can still turn one off.
    pub notify_cleans: bool,
    /// Text size in Poo.app: default | large | larger | largest.
    pub text_size: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self { open_at_login: None, overview_items: "all".into(), overview_area_style: "grouped".into(), notify_cleans: true, text_size: "default".into() }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub roots: Vec<String>,
    pub disabled_rules: Vec<String>,
    pub disabled_mods: Vec<String>,
    pub disabled_guards: Vec<String>,
    pub rule_overrides: BTreeMap<String, RuleSpec>,
    pub bucket: Vec<BucketSpec>,
    pub bucket_overrides: BTreeMap<String, BucketSpec>,
    pub plan_overrides: BTreeMap<String, PlanSpec>,
    pub projects: BTreeMap<String, ProjectConfig>,
    pub safety: SafetyConfig,
    pub agents: AgentsConfig,
    pub scan: ScanConfig,
    pub updates: UpdatesConfig,
    pub setup: SetupState,
    pub backup: BackupConfig,
    pub hooks: HooksConfig,
    pub menubar: MenubarConfig,
    pub schedule: Vec<Schedule>,
    pub telemetry: TelemetryConfig,
    pub app: AppConfig,
}

/// Anonymous error reports: what failed and why, never paths, names or file contents.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct TelemetryConfig {
    pub enabled: bool,
}

/// Off until the user opts in: error text comes from git and the system, so poo can only
/// promise it removes names, not that no new message shape ever carries one.
impl Default for TelemetryConfig {
    fn default() -> Self {
        Self { enabled: false }
    }
}

/// Every setting with its default and a plain explanation, for `poo config keys`.
pub const KEYS: &[(&str, &str)] = &[
    ("roots", "Folders poo walks for projects. Empty: auto-detected (~/dev, ~/Developer, ~/code...)."),
    ("disabled_rules / disabled_mods / disabled_guards", "Turned-off rules, mods and guards. Prefer `poo rules disable --tag <pack>`."),
    ("rule_overrides.<id>.<field>", "Change any field of a built-in rule: warm_days, idle_days, bucket, enabled, tier..."),
    ("bucket / bucket_overrides.<id>", "Add buckets or rename, recolor, reorder or hide built-in ones."),
    ("plan_overrides.<id>", "Change a plan's tiers, max_cost, exclude_buckets or target."),
    ("projects.<path>.policy", "auto | active (keep warm) | stale (treat as unused) | protected (never touch)."),
    ("safety.auto_max_tier", "Highest tier schedules and the low-disk guard clean on their own: junk | cold | idle | warm (default idle: what nothing is using). A guard still below its trigger after that also cleans items in use, least regret first. Check-first and kept items never clean on their own."),
    ("safety.keep", "Never cleaned, not even with --include-in-use: folders (and everything inside), globs (~/dev/**/fixtures), bucket:<id>, rule:<id> or tag:<tag>. `poo config add safety.keep <entry>`."),
    ("safety.check_first", "Cleaned only when someone picks them: never by schedules, the guard, agent hooks, or agents without your approval. Same forms as safety.keep."),
    ("safety.disposable", "Not in use as soon as nothing is using it right now, no waiting for days. Never overrides data, kept items, protected projects or check-first rules. Same forms as safety.keep."),
    ("agents.auto_clean_max_tier", "Highest tier an agent may clean through MCP without asking (default cold)."),
    ("scan.pace", "relaxed | default | eager: scales every warm and idle window below, rules' own included (x2, x1, x0.5)."),
    ("scan.hot_minutes", "Used this many minutes ago or less counts as active now: no plan cleans it (default 60)."),
    ("scan.warm_days", "Unused this many days counts as unused (default 7, rules can override)."),
    ("scan.idle_days", "Untouched this many days with nobody working there counts as idle (default 3)."),
    ("scan.keep_recent_checkouts", "Per repo, this many most recent checkouts keep their builds in use (default 2)."),
    ("scan.idle_hours", "Builds of other checkouts go idle after this many hours (default 6)."),
    ("scan.landed_idle_hours", "Builds of worktrees whose work landed (merged, squash-merged, rebased, PR merged) go unused after this many hours (default 1)."),
    ("scan.worktree_idle_hours", "Builds of agent worktrees nobody has open go idle after this many hours (default 4)."),
    ("scan.pr_lookup", "Ask GitHub through `gh` whether a worktree's pull request merged (default on; answers cached)."),
    ("scan.max_depth / scan.exclude / scan.min_item_bytes / scan.fresh_seconds / scan.cache_minutes", "How deep and where poo walks, the smallest item shown, how long a report is reused before it updates from the file-change journal, and how long it is reused when a full walk would be needed."),
    ("backup.config_files", "Copy small ignored files (.env, Local.xcconfig) before removing a worktree (default on)."),
    ("backup.ignored_data", "Copy ignored folders and large ignored files no rule explains (run output, notes, saves) before removing a worktree (default off: they are erased with it). A worktree holding more than max_total_bytes of them then stays, except with --dangerously-include-protected, which erases them."),
    ("backup.max_file_bytes / backup.max_total_bytes", "Largest config file, and most copied per worktree in all (1 MB / 50 MB)."),
    ("backup.stash_dirty", "Stash uncommitted work before an --include-in-use worktree removal (default on; off refuses it, except --dangerously-include-protected, which discards the work)."),
    ("backup.rescue_branches", "Save detached commits to a poo/ branch before removing (default on)."),
    ("backup.use_trash", "Move deleted folders to the Trash instead of deleting (default off)."),
    ("backup.max_backup_bytes", "Budget for file backups; the oldest go first (default 2 GB)."),
    ("backup.auto_prune_days", "Drop file backups older than this (default 90; 0 keeps them until you prune)."),
    ("backup.auto_prune_git", "Also drop poo's stashes and rescue branches after auto_prune_days (default off)."),
    ("hooks.on_agent_done", "After `poo hooks install`: landed (default) | always | off."),
    ("hooks.remove_landed_worktrees", "Also remove a landed, clean worktree from the hook (default off)."),
    ("hooks.notify", "Show a notification after a hook cleans something (default on)."),
    ("schedule", "Routine cleanups; manage with `poo schedule` (presets nightly, quick, guard, weekly)."),
    ("menubar.show", "Show Poo in the menu bar (default on). Off: Poo is a regular Dock app."),
    ("menubar.title", "What the menu bar shows: icon | free | not_in_use | percent_free, or a mix joined with + (default icon)."),
    ("menubar.warn / menubar.warn_below", "Tint the menu bar number when free space is below this, \"10%\" or \"20G\" (default off, 10%)."),
    ("menubar.notify", "Notify once when free space falls below menubar.warn_below (default off)."),
    ("menubar.sections", "Panel sections in order: health, disk, areas, buckets, freed, schedules (default [areas])."),
    ("menubar.area_order / menubar.max_areas", "Areas in the panel by size | bucket | name, and how many before the rest fold (default size, 6)."),
    ("telemetry.enabled", "Send anonymous error reports when a clean fails or poo crashes: the built-in rule, the error with every path and name removed, poo and macOS versions, and a random install id (default off). POO_NO_TELEMETRY=1 / DO_NOT_TRACK=1 always send nothing."),
    ("updates.check", "Check for new versions once a day, in the background, from an interactive terminal (default on). Poo.app follows it for its own automatic update checks."),
    ("updates.auto", "Install new versions in the background when poo was installed by the script (default on). Off: print a one-line hint instead. Poo.app follows it for downloading and installing updates on its own; Homebrew installs update through brew."),
    ("app.open_at_login", "Open Poo.app at login (unset: left as macOS has it)."),
    ("app.overview_items / app.overview_area_style", "The overview's largest items (all | not_in_use) and how it draws areas (grouped | ranked | classic)."),
    ("app.notify_cleans", "Notify when a schedule or the low-disk guard cleans something (default on)."),
    ("app.text_size", "Text size in Poo.app: default | large | larger | largest (View › Make Text Bigger)."),
];

/// Common places developers keep projects. Used when no roots are configured.
pub const CANDIDATE_ROOTS: &[&str] = &[
    "~/dev",
    "~/Developer",
    "~/code",
    "~/Code",
    "~/src",
    "~/projects",
    "~/Projects",
    "~/work",
    "~/repos",
    "~/git",
    "~/github",
    "~/GitHub",
    "~/workspace",
    "~/Workspace",
    "~/Sites",
    "~/Documents/GitHub",
    "~/Documents/Projects",
    "~/Documents/dev",
    "~/Documents/Code",
];

impl Config {
    pub fn load() -> Result<Config> {
        let path = config_path();
        if !path.exists() {
            return Ok(Config::default());
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }

    pub fn save(&self) -> Result<()> {
        let path = config_path();
        std::fs::create_dir_all(path.parent().unwrap())?;
        // Only what differs from the defaults is written, so improved defaults reach
        // everyone who never changed that setting.
        let mut mine = toml::Value::try_from(self)?;
        let defaults = toml::Value::try_from(Config::default())?;
        prune_defaults(&mut mine, &defaults);
        let body = toml::to_string_pretty(&mine)?;
        let text = format!(
            "# poo configuration: only settings that differ from the defaults are listed.\n# Edit freely, or use `poo config set`, `poo roots`, `poo rules`, `poo buckets` and\n# `poo projects`. All keys: `poo config keys`. Docs: https://github.com/morajabi/poo/blob/main/docs/mods.md\n\n{}",
            body
        );
        let tmp = path.with_extension(format!("toml.tmp-{}", std::process::id()));
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    /// Configured roots, or detected candidates when none are configured.
    pub fn effective_roots(&self) -> (Vec<PathBuf>, bool) {
        if !self.roots.is_empty() {
            let roots = self
                .roots
                .iter()
                .map(|r| expand(r))
                .filter(|p| p.is_dir())
                .collect();
            return (roots, false);
        }
        // Folders turned down in `poo setup` are in scan.exclude: never walked.
        let excluded: Vec<PathBuf> = self.scan.exclude.iter().map(|x| expand(x)).map(|p| std::fs::canonicalize(&p).unwrap_or(p)).collect();
        (detect_roots().into_iter().filter(|r| !excluded.contains(r)).collect(), true)
    }

    /// The note a scan carries while no roots are configured: which folders it walked
    /// and how to choose.
    pub fn detected_roots_note(&self) -> String {
        let (roots, _) = self.effective_roots();
        if roots.is_empty() {
            return "No dev folders to walk. Add the folder that holds your projects with `poo roots add ~/dev`, or run `poo setup`.".into();
        }
        let list = roots.iter().map(|r| crate::util::tilde(r)).collect::<Vec<_>>().join(", ");
        format!("poo walks the dev folders it found: {}. Choose yours with `poo setup` (or have your coding agent run `poo setup --agent`).", list)
    }

    pub fn policy_for(&self, project: &str) -> ProjectPolicy {
        self.projects
            .get(project)
            .and_then(|p| p.policy)
            .unwrap_or(ProjectPolicy::Auto)
    }
}

pub fn detect_roots() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = vec![];
    for c in CANDIDATE_ROOTS {
        let p = expand(c);
        // ~/Documents/… would show a privacy prompt just to look.
        if crate::fsutil::held_back(&p) {
            continue;
        }
        let Ok(canon) = std::fs::canonicalize(&p) else { continue };
        // macOS volumes are usually case-insensitive: ~/Code and ~/code are one folder.
        let lower = PathBuf::from(canon.to_string_lossy().to_lowercase());
        let overlaps = out.iter().any(|o| {
            let o = PathBuf::from(o.to_string_lossy().to_lowercase());
            lower.starts_with(&o) || o.starts_with(&lower)
        });
        if !canon.is_dir() || overlaps {
            continue;
        }
        out.push(canon);
    }
    out
}

/// Removes keys whose value equals the default, and tables left empty.
fn prune_defaults(v: &mut toml::Value, d: &toml::Value) {
    if let (toml::Value::Table(t), toml::Value::Table(dt)) = (v, d) {
        let keys: Vec<String> = t.keys().cloned().collect();
        for k in keys {
            let Some(dv) = dt.get(&k) else { continue };
            let drop = {
                let cur = t.get_mut(&k).unwrap();
                if cur == dv {
                    true
                } else {
                    prune_defaults(cur, dv);
                    matches!(cur, toml::Value::Table(x) if x.is_empty())
                }
            };
            if drop {
                t.remove(&k);
            }
        }
    }
}
