//! Configured dev roots outside `$HOME` (e.g. projects on an external SSD) are cleanable
//! in standard mode while keeping every floor invariant intact. Read-only: deletes nothing.
//! One test: env vars are process-wide.

use poo::catalog;
use poo::clean::{floor_check, floor_check_with_roots, safe_configured_roots};
use poo::config::Config;
use poo::model::*;
use poo::plan::{evaluate, summaries_with_roots, Admission, Filter};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn item(path: &str, rule: &str) -> Item {
    Item {
        id: "ext-1".into(),
        path: path.into(),
        name: "target".into(),
        rule: rule.into(),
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
fn configured_external_roots_allow_standard_clean_and_keep_floor_intact() {
    // Place the sandbox under /tmp (canonicalized) and point HOME & TMPDIR at sibling
    // subdirectories so `ext_root` is genuinely outside `$HOME`, `$TMPDIR`, and Darwin user cache.
    let raw_base = PathBuf::from(format!("/tmp/poo-ext-roots-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&raw_base);
    std::fs::create_dir_all(&raw_base).unwrap();
    let base = std::fs::canonicalize(&raw_base).unwrap();

    let fake_home = base.join("home");
    let fake_tmp = base.join("tmp");
    let ext_root = base.join("external-ssd/Projects");
    let proj_dir = ext_root.join("my-app");
    let artifact = proj_dir.join("target");
    let env_file = proj_dir.join(".env.local");
    let ssh_dir = proj_dir.join(".ssh/keys");
    let git_artifact = proj_dir.join("fake-target");
    let link_path = proj_dir.join("target-link");

    std::fs::create_dir_all(&fake_home).unwrap();
    std::fs::create_dir_all(&fake_tmp).unwrap();
    std::fs::create_dir_all(&artifact).unwrap();
    std::fs::write(&env_file, b"SECRET=1").unwrap();
    std::fs::create_dir_all(&ssh_dir).unwrap();
    std::fs::create_dir_all(git_artifact.join(".git")).unwrap();
    std::os::unix::fs::symlink(&artifact, &link_path).unwrap();

    let prev_home = std::env::var_os("HOME");
    let prev_tmp = std::env::var_os("TMPDIR");
    std::env::set_var("HOME", &fake_home);
    std::env::set_var("TMPDIR", &fake_tmp);
    std::env::remove_var("POO_CLEAN_ONLY_UNDER");
    std::env::set_var("POO_NO_TELEMETRY", "1");

    let art_s = artifact.to_string_lossy().to_string();
    let root_s = ext_root.to_string_lossy().to_string();
    let proj_s = proj_dir.to_string_lossy().to_string();

    // 1. Without configured roots, standard & force modes refuse with actionable hint.
    let err = floor_check(&item(&art_s, "rust.target"), Some(RuleKind::Artifact), false, RiskLevel::Standard)
        .expect_err("external path without configured root must be refused in standard mode");
    assert!(err.contains("outside your home"), "unexpected error: {}", err);
    assert!(err.contains("poo roots add"), "missing roots add hint: {}", err);
    assert!(floor_check(&item(&art_s, "rust.target"), Some(RuleKind::Artifact), false, RiskLevel::Force).is_err());

    // 2. safe_configured_roots keeps the external root and drops system, shallow, and home paths.
    let configured = safe_configured_roots(&[
        root_s.clone(),
        "/".into(),
        "/Volumes".into(),
        "/System".into(),
        "/usr".into(),
        "/Library".into(),
        fake_home.to_string_lossy().to_string(),
        base.to_string_lossy().to_string(),
    ]);
    assert_eq!(configured, vec![ext_root.clone()]);

    // 3. Artifact >= 2 levels under configured external root passes in Standard mode.
    let ok = floor_check_with_roots(
        &item(&art_s, "rust.target"),
        Some(RuleKind::Artifact),
        false,
        RiskLevel::Standard,
        &configured,
    );
    assert!(ok.is_ok(), "expected external root artifact to pass: {:?}", ok);

    // 4. Configured root itself and direct children (depth < 2) are refused.
    assert!(
        floor_check_with_roots(&item(&root_s, "rust.target"), Some(RuleKind::Artifact), false, RiskLevel::Standard, &configured)
            .unwrap_err()
            .contains("configured dev root")
    );
    assert!(
        floor_check_with_roots(&item(&proj_s, "rust.target"), Some(RuleKind::Artifact), false, RiskLevel::Standard, &configured)
            .unwrap_err()
            .contains("too close")
    );

    // 5. Protected paths, .env, symlinks, and .git artifacts inside an external root stay refused.
    assert!(
        floor_check_with_roots(
            &item(&env_file.to_string_lossy(), "rust.target"),
            Some(RuleKind::Artifact),
            false,
            RiskLevel::Danger,
            &configured,
        )
        .unwrap_err()
        .contains("env file")
    );
    assert!(
        floor_check_with_roots(
            &item(&ssh_dir.to_string_lossy(), "rust.target"),
            Some(RuleKind::Artifact),
            false,
            RiskLevel::Danger,
            &configured,
        )
        .unwrap_err()
        .contains("protected")
    );
    assert!(
        floor_check_with_roots(
            &item(&link_path.to_string_lossy(), "rust.target"),
            Some(RuleKind::Artifact),
            false,
            RiskLevel::Danger,
            &configured,
        )
        .unwrap_err()
        .contains("symlink")
    );
    assert!(
        floor_check_with_roots(
            &item(&git_artifact.to_string_lossy(), "rust.target"),
            Some(RuleKind::Artifact),
            false,
            RiskLevel::Force,
            &configured,
        )
        .unwrap_err()
        .contains(".git")
    );

    // 6. System paths cannot be bypassed even if passed directly in allowed_roots.
    let bad_roots = vec![PathBuf::from("/"), PathBuf::from("/System"), PathBuf::from("/Library")];
    assert!(
        floor_check_with_roots(
            &item("/System/Library/Caches", "fake.rule"),
            Some(RuleKind::Path),
            false,
            RiskLevel::Danger,
            &bad_roots,
        )
        .unwrap_err()
        .contains("system folder")
    );

    // 7. Plan evaluation and summaries admit external-root items when configured, omit when not.
    let cat = catalog::load(&Config::default());
    let stale = cat.plan("stale").expect("stale plan");
    let report = Report {
        schema: SCHEMA,
        version: "test".into(),
        scanned_at: 0,
        duration_ms: 0,
        disk: DiskInfo { total: 1000, free: 500, used: 500 },
        roots: vec![root_s],
        total_bytes: 1024,
        buckets: vec![],
        plans: vec![],
        projects: vec![],
        items: vec![item(&art_s, "rust.target")],
        warnings: vec![],
        detected: vec![],
        rule_hits: BTreeMap::new(),
        report_only_bytes: 0,
        growth: None,
    };
    let without = evaluate(stale, &report, &Filter::default(), None, &cat, Admission::default());
    assert_eq!(without.count, 0);
    let with = evaluate(stale, &report, &Filter::default(), None, &cat, Admission::default().with_roots(configured.clone()));
    assert_eq!(with.count, 1);
    let sums = summaries_with_roots(&cat, &report, &configured);
    assert_eq!(sums.iter().find(|p| p.id == "stale").unwrap().count, 1);

    // Restore env and clean sandbox.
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
