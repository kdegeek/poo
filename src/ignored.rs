//! What a worktree's ignored content holds that no rule explains: run output, notes, saves,
//! scratch data. `git worktree remove` erases everything git ignores, and only build output
//! comes back on its own, so poo backs this up first (backup.ignored_data) or refuses.

use crate::catalog::Catalog;
use crate::fsutil::{names, read_entries_lite};
use crate::model::RuleKind;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Files counted before poo stops and treats the rest as too much to back up.
const MAX_FILES: usize = 20_000;

#[derive(Debug, Default, Clone)]
pub struct IgnoredData {
    /// Regular files to copy, relative to the checkout.
    pub files: Vec<PathBuf>,
    /// Their total size (up to where counting stopped).
    pub bytes: u64,
    /// The ignored folders and files they sit in, relative ("runs/", "game.sav").
    pub roots: Vec<String>,
    /// Counting stopped early: more than the limit, or more than MAX_FILES files.
    pub over: bool,
}

impl IgnoredData {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && !self.over
    }

    /// "runs/, notes/ and game.sav" (at most three, then "and N more").
    pub fn describe(&self) -> String {
        let shown: Vec<&str> = self.roots.iter().take(3).map(|s| s.as_str()).collect();
        let rest = self.roots.len().saturating_sub(shown.len());
        match (shown.len(), rest) {
            (0, _) => String::new(),
            (_, r) if r > 0 => format!("{} and {} more", shown.join(", "), r),
            (1, _) => shown[0].to_string(),
            (n, _) => format!("{} and {}", shown[..n - 1].join(", "), shown[n - 1]),
        }
    }

    /// "5.03 MB" or "over 50 MB".
    pub fn size(&self, limit: u64) -> String {
        if self.over {
            format!("over {}", crate::util::bytes(limit))
        } else {
            crate::util::bytes(self.bytes)
        }
    }
}

/// Whether an enabled artifact rule says this folder is build output or a cache.
pub fn explained_by_rules(cat: &Catalog, dir: &Path) -> bool {
    let rules: Vec<_> = cat.enabled_rules().filter(|r| r.kind == RuleKind::Artifact).collect();
    if rules.is_empty() {
        return false;
    }
    let name = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let parent = dir.parent().map(|p| names(&read_entries_lite(p))).unwrap_or_default();
    let children = names(&read_entries_lite(dir));
    rules.iter().any(|r| r.matches_artifact(&name, dir, &parent, &children))
}

/// The ignored content of `checkout` that is neither build output (`explained`) nor a small
/// file the config backup takes (at most `small_file_bytes`). `listing` is git's
/// `ls-files --others --ignored --directory -z`. Folders holding a checkout of their own are
/// left to the nested-checkout check; symlinks and empty folders are not data. Stops once
/// the files pass `limit` bytes.
pub fn unexplained(checkout: &Path, listing: &[u8], small_file_bytes: u64, limit: u64, explained: &dyn Fn(&Path) -> bool) -> IgnoredData {
    let mut out = IgnoredData::default();
    // git lists a folder and, at times, ignored folders inside it too ("packages/" and
    // "packages/a/node_modules/"): a folder already counted counts once.
    let mut seen: Vec<PathBuf> = vec![];
    for entry in listing.split(|&b| b == 0).filter(|s| !s.is_empty()) {
        if out.over {
            break;
        }
        let is_dir = entry.ends_with(b"/");
        let rel = PathBuf::from(OsStr::from_bytes(if is_dir { &entry[..entry.len() - 1] } else { entry }));
        if seen.iter().any(|d| rel.starts_with(d)) {
            continue;
        }
        if is_dir {
            seen.push(rel.clone());
        }
        let abs = checkout.join(&rel);
        let Ok(md) = std::fs::symlink_metadata(&abs) else { continue };
        if md.file_type().is_symlink() {
            continue;
        }
        let before = out.files.len();
        if md.is_file() {
            if md.len() > small_file_bytes {
                add(&mut out, rel.clone(), md.len(), limit);
            }
        } else if md.is_dir() && !explained(&abs) && !abs.join(".git").exists() {
            walk(checkout, &abs, &mut out, limit, explained);
        }
        if out.files.len() > before || out.over {
            let mut label = rel.to_string_lossy().to_string();
            if md.is_dir() {
                label.push('/');
            }
            out.roots.push(label);
        }
    }
    out
}

fn add(out: &mut IgnoredData, rel: PathBuf, len: u64, limit: u64) {
    if out.bytes + len > limit || out.files.len() >= MAX_FILES {
        out.over = true;
        return;
    }
    out.bytes += len;
    out.files.push(rel);
}

fn walk(checkout: &Path, dir: &Path, out: &mut IgnoredData, limit: u64, explained: &dyn Fn(&Path) -> bool) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        if out.over {
            return;
        }
        let path = e.path();
        let Ok(md) = std::fs::symlink_metadata(&path) else { continue };
        if md.file_type().is_symlink() {
            continue;
        }
        if md.is_file() {
            let rel = path.strip_prefix(checkout).map(Path::to_path_buf).unwrap_or_default();
            add(out, rel, md.len(), limit);
        } else if md.is_dir() && !explained(&path) && !path.join(".git").exists() {
            walk(checkout, &path, out, limit, explained);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("poo-ignored-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn finds_data_and_skips_build_output_links_and_checkouts() {
        let d = sandbox("data");
        std::fs::create_dir_all(d.join("runs/deep")).unwrap();
        std::fs::write(d.join("runs/deep/trace.bin"), vec![0u8; 3000]).unwrap();
        std::fs::create_dir_all(d.join("scratch/node_modules/x")).unwrap();
        std::fs::write(d.join("scratch/node_modules/x/index.js"), b"x").unwrap();
        std::fs::write(d.join("scratch/notes.md"), b"todo").unwrap();
        std::fs::create_dir_all(d.join("scratch/clone/.git")).unwrap();
        std::fs::write(d.join("scratch/clone/a"), b"a").unwrap();
        std::os::unix::fs::symlink("/etc", d.join("scratch/link")).unwrap();
        std::fs::create_dir_all(d.join("target/debug")).unwrap();
        std::fs::write(d.join("target/debug/bin"), vec![0u8; 9000]).unwrap();
        std::fs::create_dir_all(d.join("empty")).unwrap();
        std::fs::write(d.join("game.sav"), vec![0u8; 2000]).unwrap();
        std::fs::write(d.join(".env"), b"K=V").unwrap();
        let listing = b"runs/\0runs/deep/\0scratch/\0scratch/node_modules/\0target/\0empty/\0game.sav\0.env\0";
        let explained = |p: &Path| p.ends_with("target") || p.ends_with("node_modules");
        let data = unexplained(&d, listing, 1000, 1_000_000, &explained);
        let mut files: Vec<String> = data.files.iter().map(|f| f.to_string_lossy().to_string()).collect();
        files.sort();
        assert_eq!(files, ["game.sav", "runs/deep/trace.bin", "scratch/notes.md"]);
        assert_eq!(data.bytes, 3000 + 4 + 2000);
        assert_eq!(data.roots, ["runs/", "scratch/", "game.sav"]);
        assert!(!data.over);
        assert_eq!(data.describe(), "runs/, scratch/ and game.sav");

        let small = unexplained(&d, listing, 1000, 2500, &explained);
        assert!(small.over);
        assert!(!small.is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn describe_caps_the_list() {
        let d = IgnoredData { roots: vec!["a/".into(), "b/".into(), "c/".into(), "d".into(), "e".into()], ..Default::default() };
        assert_eq!(d.describe(), "a/, b/, c/ and 2 more");
    }
}
