//! Roots the user configured on an external volume are the one place outside home and temp
//! that standard mode cleans in, with every other floor check intact. A test cannot mount a
//! volume, so the floor gets a sandbox root injected the way `safe_configured_roots` would
//! hand it over; `clean::on_external_volume` has its own unit test. Deletes nothing.
//! One test: env vars are process-wide.

use poo::catalog;
use poo::clean::{floor_check_rule, safe_configured_roots};
use poo::config::Config;
use poo::model::*;
use poo::plan::{evaluate, summaries, Admission, Filter};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn item(path: &std::path::Path) -> Item {
    Item {
        id: "ext-1".into(),
        path: path.to_string_lossy().into(),
        name: "target".into(),
        rule: "rust.target".into(),
        bucket: "build".into(),
        group: "Rust".into(),
        tags: vec!["rust".into()],
        bytes: 1024,
        total_bytes: 1024,
        files: 4,
        last_used: None,
        tier: Tier::Cold,
        cost: Cost::Rebuild,
        reasons: vec![],
        rebuild: None,
        project: None,
        repo: None,
        agent: None,
        action: Action { kind: ActionKind::Delete, command: None },
        risks: vec![],
        safeguards: vec![],
        children: vec![],
        meta: BTreeMap::new(),
        frees: 1024,
        report_only: false,
        recommend: None,
    }
}

#[test]
fn configured_external_roots_clean_in_standard_mode_and_keep_the_floor() {
    // A sandbox outside the (fake) home and temp folders, as an external volume would be.
    let raw_base = PathBuf::from(format!("/tmp/poo-ext-roots-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&raw_base);
    std::fs::create_dir_all(&raw_base).unwrap();
    let base = std::fs::canonicalize(&raw_base).unwrap();
    let fake_home = base.join("home");
    let fake_tmp = base.join("tmp");
    let root = base.join("Storage/dev");
    let proj = root.join("my-app");
    let artifact = proj.join("target");
    let env_file = proj.join(".env.local");
    let ssh_dir = proj.join(".ssh/keys");
    let git_artifact = proj.join("fake-target");
    let link = proj.join("target-link");
    std::fs::create_dir_all(&fake_home).unwrap();
    std::fs::create_dir_all(&fake_tmp).unwrap();
    std::fs::create_dir_all(&artifact).unwrap();
    std::fs::write(&env_file, b"SECRET=1").unwrap();
    std::fs::create_dir_all(&ssh_dir).unwrap();
    std::fs::create_dir_all(git_artifact.join(".git")).unwrap();
    std::os::unix::fs::symlink(&artifact, &link).unwrap();

    let prev_home = std::env::var_os("HOME");
    let prev_tmp = std::env::var_os("TMPDIR");
    std::env::set_var("HOME", &fake_home);
    std::env::set_var("TMPDIR", &fake_tmp);
    std::env::remove_var("POO_CLEAN_ONLY_UNDER");
    std::env::set_var("POO_NO_TELEMETRY", "1");

    let cat = catalog::load(&Config::default());
    let rule = cat.rule("rust.target");
    let allowed = vec![root.clone()];
    let check = |p: &std::path::Path, mode, roots: &[PathBuf]| floor_check_rule(&item(p), rule, mode, roots);

    // Only roots on a mounted non-boot volume count: the sandbox (boot disk, outside home and
    // temp) and system folders are dropped, as is the boot disk reached through /Volumes.
    let mut tries: Vec<String> = vec![root.to_string_lossy().into(), base.to_string_lossy().into(), fake_home.to_string_lossy().into()];
    tries.extend(["/", "/Volumes", "/opt", "/opt/homebrew", "/usr/local", "/private/var", "/Library", "/Users/Shared"].map(String::from));
    for v in std::fs::read_dir("/Volumes").into_iter().flatten().flatten() {
        if std::fs::canonicalize(v.path()).map_or(false, |c| c == PathBuf::from("/")) {
            tries.push(v.path().join("Users").to_string_lossy().into());
            tries.push(v.path().join("private/tmp").to_string_lossy().into());
        }
    }
    assert_eq!(safe_configured_roots(&tries), Vec::<PathBuf>::new(), "{:?}", tries);

    // Without the root: refused below danger, with a hint only on /Volumes paths.
    for mode in [RiskLevel::Standard, RiskLevel::Force] {
        let e = check(&artifact, mode, &[]).unwrap_err();
        assert!(e.contains("outside your home"), "{}", e);
    }
    // A root that is not ours does not help either.
    assert!(check(&artifact, RiskLevel::Standard, &[base.join("other")]).is_err());

    // With it: standard mode cleans two or more levels below it, without a warning.
    assert_eq!(check(&artifact, RiskLevel::Standard, &allowed), Ok(vec![]));

    // The root and its direct children stay out, in every mode and any letter case.
    for mode in [RiskLevel::Standard, RiskLevel::Danger] {
        assert!(check(&root, mode, &allowed).unwrap_err().contains("configured dev root"));
        assert!(check(&proj, mode, &allowed).unwrap_err().contains("configured dev root"));
        // The item's own name is not canonicalized, so this one keeps its case.
        let upper = root.parent().unwrap().join("DEV");
        if std::fs::symlink_metadata(&upper).is_ok() {
            assert!(check(&upper, mode, &allowed).unwrap_err().contains("configured dev root"));
        }
    }
    // Only an exact prefix allows. Folders above the item are canonicalized (macOS returns the
    // case on disk), so a case variant passes exactly when it resolves into the root.
    let variant = PathBuf::from(artifact.to_string_lossy().replace("/Storage/dev/", "/STORAGE/dev/"));
    if std::fs::symlink_metadata(&variant).is_ok() {
        let resolves = std::fs::canonicalize(variant.parent().unwrap()).unwrap().starts_with(&root);
        let r = check(&variant, RiskLevel::Standard, &allowed);
        assert_eq!(r.is_ok(), resolves, "{:?}", r);
    }

    // Protected paths, env files, symlinks and folders with .git stay refused inside the root.
    assert!(check(&env_file, RiskLevel::Danger, &allowed).unwrap_err().contains("env file"));
    assert!(check(&ssh_dir, RiskLevel::Danger, &allowed).unwrap_err().contains("protected"));
    assert!(check(&link, RiskLevel::Danger, &allowed).unwrap_err().contains("symlink"));
    assert!(check(&git_artifact, RiskLevel::Force, &allowed).unwrap_err().contains(".git"));

    // System folders hold even when one is passed as a root.
    let bad = [PathBuf::from("/"), PathBuf::from("/System"), PathBuf::from("/Library")];
    assert!(check(std::path::Path::new("/System/Library/Caches"), RiskLevel::Danger, &bad).is_err());

    // Plans count the item only with the root, so their totals match what clean frees.
    let stale = cat.plan("stale").expect("stale plan");
    let report = Report {
        schema: SCHEMA,
        version: "test".into(),
        scanned_at: 0,
        duration_ms: 0,
        disk: DiskInfo { total: 1000, free: 500, used: 500 },
        roots: vec![root.to_string_lossy().into()],
        total_bytes: 1024,
        buckets: vec![],
        plans: vec![],
        projects: vec![],
        items: vec![item(&artifact)],
        warnings: vec![],
        detected: vec![],
        rule_hits: BTreeMap::new(),
        report_only_bytes: 0,
        growth: None,
    };
    assert_eq!(evaluate(stale, &report, &Filter::default(), None, &cat, Admission::default()).count, 0);
    let adm = Admission { allowed_roots: &allowed, ..Default::default() };
    assert_eq!(evaluate(stale, &report, &Filter::default(), None, &cat, adm).count, 1);
    assert_eq!(summaries(&cat, &report, &allowed).iter().find(|p| p.id == "stale").unwrap().count, 1);
    assert_eq!(summaries(&cat, &report, &[]).iter().find(|p| p.id == "stale").unwrap().count, 0);

    match prev_home {
        Some(v) => std::env::set_var("HOME", v),
        None => std::env::remove_var("HOME"),
    }
    match prev_tmp {
        Some(v) => std::env::set_var("TMPDIR", v),
        None => std::env::remove_var("TMPDIR"),
    }
    let _ = std::fs::remove_dir_all(&base);
}
