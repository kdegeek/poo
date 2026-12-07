//! Removing a worktree erases everything git ignores in it. Build output comes back; run
//! output, notes and saves do not. With backup.ignored_data on, the scan flags ignored data
//! no rule explains, the clean backs it up when it fits in backup.max_total_bytes and refuses
//! otherwise; off (the default), the clean erases it and says so, and a
//! `git.ignored` folder is not passed on as build output. Everything runs in a throwaway HOME
//! and POO_HOME. One test: env vars are process-wide.
#![cfg(unix)]

use poo::catalog;
use poo::clean::{self, CleanOptions};
use poo::config::Config;
use poo::model::*;
use poo::scan::{self, ScanOptions};
use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "init.defaultBranch=main", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {:?}: {}", args, String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn item_at(report: &Report, p: &Path) -> Item {
    let p = p.to_string_lossy();
    report.items.iter().find(|i| i.path == p).unwrap_or_else(|| panic!("no item for {}", p)).clone()
}

fn write(p: &Path, bytes: usize) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, vec![7u8; bytes]).unwrap();
}

#[test]
fn ignored_data_is_backed_up_or_keeps_the_worktree() {
    let base = std::env::temp_dir().join(format!("poo-ignored-data-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let base = std::fs::canonicalize(&base).unwrap();
    let home = base.join("home");
    let dev = home.join("dev");
    for d in [&dev, &base.join("poo/config")] {
        std::fs::create_dir_all(d).unwrap();
    }
    // A small budget so a 300 KB folder does not fit; git.ignored reports folders over 100 KB.
    std::fs::write(
        base.join("poo/config/config.toml"),
        "[scan]\nmin_item_bytes = 1\n\n[backup]\nignored_data = true\nmax_file_bytes = 10000\nmax_total_bytes = 200000\n\n[rule_overrides.\"git.ignored\".params]\nmin_bytes = 100000\n",
    )
    .unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("POO_HOME", base.join("poo"));
    std::env::set_var("POO_CLEAN_ONLY_UNDER", &home);
    std::env::set_var("POO_NO_TELEMETRY", "1");
    std::env::remove_var("POO_STATE_DIR");
    std::env::remove_var("POO_READ_ONLY");
    let cfg = Config::load().unwrap();
    let cat = catalog::load(&cfg);
    assert!(cat.errors.is_empty(), "{:?}", cat.errors);

    let repo = dev.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join(".gitignore"), "runs/\nnotes/\nscratch/\n*.sav\nnode_modules/\n").unwrap();
    std::fs::write(repo.join("package.json"), "{}\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "init"]);

    // A: run output, a note, a save over max_file_bytes (so not a config file) and node_modules.
    let a = dev.join("repo-a");
    git(&repo, &["worktree", "add", "-q", "-b", "a", &a.to_string_lossy()]);
    write(&a.join("runs/deep/trace.bin"), 30_000);
    std::fs::create_dir_all(a.join("notes")).unwrap();
    std::fs::write(a.join("notes/tasks.md"), "todo\n").unwrap();
    write(&a.join("game.sav"), 20_000);
    write(&a.join("node_modules/x/index.js"), 50_000);
    // C: like A, cleaned with the default (backup.ignored_data off).
    let c = dev.join("repo-c");
    git(&repo, &["worktree", "add", "-q", "-b", "c", &c.to_string_lossy()]);
    std::fs::create_dir_all(c.join("notes")).unwrap();
    std::fs::write(c.join("notes/tasks.md"), "todo\n").unwrap();
    // B: a 300 KB scratch folder, more than the budget, and big enough for git.ignored.
    let b = dev.join("repo-b");
    git(&repo, &["worktree", "add", "-q", "-b", "b", &b.to_string_lossy()]);
    write(&b.join("scratch/state.db"), 300_000);

    let opts = ScanOptions { roots: Some(vec![dev.clone()]), no_providers: true, ..Default::default() };
    let report = scan::scan(&cfg, &cat, &opts);

    // A fits: no risk, the explanation says it backs it up, node_modules is build output.
    let ia = item_at(&report, &a);
    assert!(!ia.risks.iter().any(|r| r.tag == "ignored-data"), "{:?}", ia.risks);
    let data = ia.meta.get("ignored_data").expect("ignored_data meta");
    let roots: Vec<&str> = data["roots"].as_array().unwrap().iter().map(|r| r.as_str().unwrap()).collect();
    assert!(roots.contains(&"runs/") && roots.contains(&"notes/"), "{:?}", roots);
    assert!(!roots.iter().any(|r| r.contains("node_modules")), "{:?}", roots);

    // B does not fit: flagged danger, review, and scratch/ is not passed on as build output.
    let ib = item_at(&report, &b);
    let risk = ib.risks.iter().find(|r| r.tag == "ignored-data").unwrap_or_else(|| panic!("{:?}", ib.risks));
    assert_eq!(risk.level, RiskLevel::Danger);
    assert!(risk.message.contains("scratch/"), "{}", risk.message);
    assert!(ib.tier.rank() >= Tier::Review.rank(), "{:?}", ib.tier);
    assert_eq!(item_at(&report, &b.join("scratch")).rule, "git.ignored");
    let arts: Vec<&str> = ib.meta.get("artifacts").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
    assert!(!arts.iter().any(|p| p.ends_with("scratch")), "{:?}", arts);

    // Cleaning A (pretend cold) backs up the data and removes the worktree.
    let force = CleanOptions { mode: RiskLevel::Force, backup: cfg.backup.clone(), ..Default::default() };
    let res = clean::clean(&[ia.clone()], &cat, &force);
    assert_eq!(res.results[0].status, "cleaned", "{:?}", res.results[0]);
    let notes = res.results[0].notes.join("\n");
    assert!(notes.contains("of ignored data") && notes.contains("runs/"), "{}", notes);
    assert!(!a.exists());
    let backups = poo::backup::list();
    let saved = Path::new(backups[0].path.as_deref().unwrap());
    assert!(saved.join("runs/deep/trace.bin").is_file());
    assert_eq!(std::fs::read_to_string(saved.join("notes/tasks.md")).unwrap(), "todo\n");
    assert!(saved.join("game.sav").is_file());
    assert!(!saved.join("node_modules").exists(), "build output is not backed up");

    // B, even from a report that missed it and with --include-in-use, stays.
    let mut stale = ib.clone();
    stale.risks.retain(|r| r.tag != "ignored-data");
    stale.tier = Tier::Cold;
    let res = clean::clean(&[stale.clone()], &cat, &force);
    assert_eq!(res.results[0].status, "skipped", "{:?}", res.results[0]);
    let why = res.results[0].reason.clone().unwrap();
    assert!(why.contains("scratch/") && why.contains("--dangerously-include-protected"), "{}", why);
    assert!(b.join("scratch/state.db").is_file());

    // Danger mode erases it and says so.
    let danger = CleanOptions { mode: RiskLevel::Danger, backup: cfg.backup.clone(), ..Default::default() };
    let res = clean::clean(&[stale], &cat, &danger);
    assert_eq!(res.results[0].status, "cleaned", "{:?}", res.results[0]);
    assert!(res.results[0].notes.iter().any(|n| n.starts_with("erased") && n.contains("scratch/")), "{:?}", res.results[0].notes);
    assert!(res.results[0].warnings.iter().any(|w| w.starts_with("ignored-data")), "{:?}", res.results[0].warnings);

    // Off (the default): no refusal, no backup of it, and the notes say what went.
    let ic = item_at(&report, &c);
    assert!(!ic.risks.iter().any(|r| r.tag == "ignored-data"), "{:?}", ic.risks);
    assert!(!poo::config::BackupConfig::default().ignored_data, "opt-in");
    let off = CleanOptions { mode: RiskLevel::Force, ..Default::default() };
    let before = poo::backup::list().len();
    let res = clean::clean(&[ic], &cat, &off);
    assert_eq!(res.results[0].status, "cleaned", "{:?}", res.results[0]);
    assert!(res.results[0].notes.iter().any(|n| n.starts_with("erased") && n.contains("notes/") && n.contains("backup.ignored_data")), "{:?}", res.results[0].notes);
    assert_eq!(poo::backup::list().len(), before);
    assert!(!c.exists());

    let _ = std::fs::remove_dir_all(&base);
}
