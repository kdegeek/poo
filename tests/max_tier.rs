//! `--max-tier` below warm is a limit someone set on purpose (an agent's autonomy tier, a
//! schedule's cap): it holds in every mode, not only in standard mode. The default limit,
//! warm, is what --include-in-use lifts. An agent cleaning on its own keeps to its limit
//! whatever mode it asks for. Read-only: only admission is checked.

use poo::catalog;
use poo::clean::{self, CleanOptions};
use poo::config::Config;
use poo::model::*;

fn item(path: &std::path::Path, tier: Tier) -> Item {
    serde_json::from_value(serde_json::json!({
        "id": "x", "path": path, "name": "x", "rule": "missing.rule", "bucket": "caches", "group": "G",
        "bytes": 1, "total_bytes": 1, "files": 1, "tier": tier, "cost": "rebuild", "reasons": [],
        "action": {"kind": "delete"},
    }))
    .unwrap()
}

#[test]
fn an_explicit_tier_limit_holds_in_every_mode() {
    let dir = std::env::temp_dir().join(format!("poo-max-tier-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cat = catalog::load(&Config::default());
    let idle = item(&dir, Tier::Idle);
    let hot = item(&dir, Tier::Hot);
    for mode in [RiskLevel::Standard, RiskLevel::Force, RiskLevel::Danger] {
        let e = clean::admit_static(&idle, &cat, mode, Some(Tier::Cold), &[]).expect_err(mode.as_str());
        assert!(e.contains("limit"), "{}", e);
        assert!(clean::admit_static(&idle, &cat, mode, Some(Tier::Idle), &[]).is_ok(), "{}", mode.as_str());
    }
    // The default limit: --include-in-use takes items in use.
    assert!(clean::admit_static(&hot, &cat, RiskLevel::Standard, Some(Tier::Warm), &[]).is_err());
    assert!(clean::admit_static(&hot, &cat, RiskLevel::Force, Some(Tier::Warm), &[]).is_ok());
    // `--max-tier auto --include-in-use` from an agent on its own: its limit holds, even warm.
    let opts = CleanOptions { mode: RiskLevel::Force, max_tier: Some(Tier::Warm), unattended: true, dry_run: true, ..Default::default() };
    let e = clean::admit(&hot, &cat, &opts, &[]).unwrap_err();
    assert!(e.contains("limit"), "{}", e);
    let _ = std::fs::remove_dir_all(&dir);
}
