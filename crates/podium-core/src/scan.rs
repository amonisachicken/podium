//! Discovering applications across the XDG application roots.
//!
//! The scanner is deliberately a single synchronous pass: a few hundred
//! `.desktop` files are cheap to read, and a snapshot that is taken in one go
//! is much easier to reconcile with the saved layout than a stream of
//! incremental events. Callers run it on a worker thread if they care.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::entry::{
    self, AppEntry, DesktopId, ExclusionReason, FilterOptions, LoadOptions, LoadOutcome,
};
use crate::locale::LocaleChain;
use crate::xdg::XdgPaths;

/// Configuration for one scan.
#[derive(Debug, Clone)]
pub struct ScanOptions {
    pub xdg: XdgPaths,
    pub load: LoadOptions,
    /// Additional roots scanned after the XDG ones (lower precedence).
    pub extra_roots: Vec<PathBuf>,
    /// When set, scan exactly these roots instead of the XDG ones. Used by
    /// tests and by `podium scan --root`.
    pub roots: Option<Vec<PathBuf>>,
    /// Maximum directory depth below a root. The spec allows subdirectories,
    /// but nothing sane nests deeper than a handful of levels.
    pub max_depth: usize,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self::from_env()
    }
}

impl ScanOptions {
    pub fn from_env() -> Self {
        let desktops = std::env::var("XDG_CURRENT_DESKTOP")
            .ok()
            .map(|value| {
                value
                    .split(':')
                    .map(str::trim)
                    .filter(|part| !part.is_empty())
                    .map(ToOwned::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        Self {
            xdg: XdgPaths::from_env(),
            load: LoadOptions {
                locales: LocaleChain::from_env(),
                filter: FilterOptions {
                    desktops,
                    ..FilterOptions::default()
                },
            },
            extra_roots: Vec::new(),
            roots: None,
            max_depth: 6,
        }
    }
}

/// One application root and what came out of it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RootStatus {
    pub path: PathBuf,
    pub exists: bool,
    pub readable: bool,
    pub included: usize,
    pub excluded: BTreeMap<ExclusionReason, usize>,
    pub issues: usize,
}

/// An entry that lost the precedence race against an identically named file in
/// an earlier root.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShadowedEntry {
    pub id: DesktopId,
    pub winner: PathBuf,
    pub shadowed: PathBuf,
}

/// A file that could not be read or parsed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanIssue {
    pub path: PathBuf,
    pub message: String,
}

/// The result of one full scan. Cheap to clone through `Arc<AppEntry>`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanSnapshot {
    pub entries: Vec<Arc<AppEntry>>,
    pub roots: Vec<RootStatus>,
    pub shadowed: Vec<ShadowedEntry>,
    pub issues: Vec<ScanIssue>,
    /// Seconds since the Unix epoch.
    pub scanned_at: u64,
}

impl ScanSnapshot {
    pub fn empty() -> Self {
        Self {
            entries: Vec::new(),
            roots: Vec::new(),
            shadowed: Vec::new(),
            issues: Vec::new(),
            scanned_at: now_secs(),
        }
    }

    /// Build a snapshot from entries directly. Useful for tests and for
    /// offline previews of a saved layout.
    pub fn from_entries(entries: Vec<Arc<AppEntry>>) -> Self {
        Self {
            entries,
            ..Self::empty()
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn find(&self, id: &DesktopId) -> Option<&Arc<AppEntry>> {
        self.entries.iter().find(|entry| &entry.id == id)
    }

    /// Look up an application by desktop id string.
    pub fn find_id(&self, id: &str) -> Option<&Arc<AppEntry>> {
        self.entries.iter().find(|entry| entry.id.as_str() == id)
    }

    pub fn total_excluded(&self) -> usize {
        self.roots
            .iter()
            .map(|root| root.excluded.values().sum::<usize>())
            .sum()
    }
}

/// Scans the application roots.
#[derive(Debug, Clone)]
pub struct Scanner {
    options: ScanOptions,
}

impl Scanner {
    pub fn new(options: ScanOptions) -> Self {
        Self { options }
    }

    pub fn options(&self) -> &ScanOptions {
        &self.options
    }

    /// Read every `.desktop` file once and return a snapshot.
    pub fn scan(&self) -> ScanSnapshot {
        let roots: Vec<PathBuf> = if let Some(roots) = &self.options.roots {
            roots.clone()
        } else {
            let mut roots = self.options.xdg.application_roots();
            roots.extend(self.options.extra_roots.iter().cloned());
            roots
        };

        let mut entries: Vec<Arc<AppEntry>> = Vec::new();
        let mut root_status = Vec::with_capacity(roots.len());
        let mut shadowed = Vec::new();
        let mut issues = Vec::new();
        let mut claimed: HashMap<DesktopId, PathBuf> = HashMap::new();

        for root in roots {
            let mut status = RootStatus {
                exists: root.is_dir(),
                readable: false,
                included: 0,
                excluded: BTreeMap::new(),
                issues: 0,
                path: root.clone(),
            };
            if !status.exists {
                root_status.push(status);
                continue;
            }
            status.readable = std::fs::read_dir(&root).is_ok();
            if !status.readable {
                issues.push(ScanIssue {
                    path: root.clone(),
                    message: "application root is not readable".to_owned(),
                });
                status.issues += 1;
                root_status.push(status);
                continue;
            }

            for dir_entry in WalkDir::new(&root)
                .max_depth(self.options.max_depth)
                .follow_links(false)
                .into_iter()
                .filter_entry(|entry| {
                    entry.depth() == 0 || !entry.file_name().to_string_lossy().starts_with('.')
                })
            {
                let dir_entry = match dir_entry {
                    Ok(entry) => entry,
                    Err(error) => {
                        status.issues += 1;
                        issues.push(ScanIssue {
                            path: error.path().map_or_else(|| root.clone(), Path::to_owned),
                            message: error.to_string(),
                        });
                        continue;
                    }
                };

                let path = dir_entry.path();
                // Follow file symlinks (distributions ship them), but never
                // descend into directory symlinks: WalkDir has follow_links
                // disabled and that keeps cycles impossible.
                if !path.is_file() {
                    continue;
                }
                if path
                    .extension()
                    .is_none_or(|extension| extension != "desktop")
                {
                    continue;
                }

                let relative = path.strip_prefix(&root).unwrap_or(path);
                let id = DesktopId::from_relative_path(relative);

                if let Some(winner) = claimed.get(&id) {
                    shadowed.push(ShadowedEntry {
                        id,
                        winner: winner.clone(),
                        shadowed: path.to_owned(),
                    });
                    continue;
                }

                match entry::load(path, &root, &self.options.load) {
                    Ok(LoadOutcome::Included(entry)) => {
                        claimed.insert(id, path.to_owned());
                        status.included += 1;
                        entries.push(Arc::from(entry));
                    }
                    Ok(LoadOutcome::Excluded { reason, .. }) => {
                        *status.excluded.entry(reason).or_insert(0) += 1;
                    }
                    Err(error) => {
                        status.issues += 1;
                        issues.push(ScanIssue {
                            path: path.to_owned(),
                            message: error.to_string(),
                        });
                    }
                }
            }

            root_status.push(status);
        }

        entries.sort_by_cached_key(|entry| (entry.name.to_lowercase(), entry.id.to_string()));

        ScanSnapshot {
            entries,
            roots: root_status,
            shadowed,
            issues,
            scanned_at: now_secs(),
        }
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

/// Convenience wrapper used by the CLI and UI.
pub fn scan(options: ScanOptions) -> ScanSnapshot {
    Scanner::new(options).scan()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    struct World {
        dir: tempfile::TempDir,
    }

    impl World {
        fn new() -> Self {
            Self {
                dir: tempfile::tempdir().unwrap(),
            }
        }

        fn root(&self, name: &str) -> PathBuf {
            let path = self.dir.path().join(name);
            fs::create_dir_all(&path).unwrap();
            path
        }

        fn app(&self, root: &Path, relative: &str, name: &str) {
            let path = root.join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            let mut file = fs::File::create(&path).unwrap();
            write!(
                file,
                "[Desktop Entry]\nType=Application\nName={name}\nExec=/bin/true\nIcon={name}\n"
            )
            .unwrap();
        }

        fn scanner(&self, roots: &[&Path]) -> Scanner {
            let xdg = XdgPaths::from_lookup(|_| None);
            let options = ScanOptions {
                xdg,
                load: LoadOptions {
                    locales: LocaleChain::from_locale("C"),
                    filter: FilterOptions::default(),
                },
                extra_roots: Vec::new(),
                roots: Some(roots.iter().map(|root| (*root).to_owned()).collect()),
                max_depth: 4,
            };
            Scanner::new(options)
        }
    }

    #[test]
    fn scans_subdirectories_and_sorts_by_name() {
        let world = World::new();
        let root = world.root("apps");
        world.app(&root, "zeta.desktop", "Zeta");
        world.app(&root, "alpha.desktop", "Alpha");
        world.app(&root, "kde/gamma.desktop", "Gamma");

        let snapshot = world.scanner(&[&root]).scan();
        let names: Vec<&str> = snapshot.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "Gamma", "Zeta"]);
        assert_eq!(snapshot.entries[1].id.as_str(), "kde-gamma.desktop");
    }

    #[test]
    fn earlier_roots_win_and_shadowed_entries_are_reported() {
        let world = World::new();
        let first = world.root("first");
        let second = world.root("second");
        world.app(&first, "same.desktop", "First Copy");
        world.app(&second, "same.desktop", "Second Copy");
        world.app(&second, "extra.desktop", "Extra");

        let snapshot = world.scanner(&[&first, &second]).scan();
        assert_eq!(snapshot.len(), 2);
        assert_eq!(snapshot.find_id("same.desktop").unwrap().name, "First Copy");
        assert_eq!(snapshot.shadowed.len(), 1);
        assert_eq!(snapshot.shadowed[0].shadowed, second.join("same.desktop"));
        assert_eq!(snapshot.shadowed[0].winner, first.join("same.desktop"));
    }

    #[test]
    fn counts_exclusions_per_root() {
        let world = World::new();
        let root = world.root("apps");
        world.app(&root, "visible.desktop", "Visible");
        let hidden = root.join("hidden.desktop");
        fs::write(
            &hidden,
            "[Desktop Entry]\nType=Application\nName=Hidden\nExec=/bin/true\nHidden=true\n",
        )
        .unwrap();
        fs::write(root.join("broken.desktop"), "not a desktop file\n").unwrap();

        let snapshot = world.scanner(&[&root]).scan();
        assert_eq!(snapshot.len(), 1);
        assert_eq!(
            snapshot.roots[0].excluded.get(&ExclusionReason::Hidden),
            Some(&1)
        );
        assert_eq!(snapshot.roots[0].issues, 1);
        assert_eq!(snapshot.issues.len(), 1);
    }

    #[test]
    fn missing_roots_are_reported_but_not_fatal() {
        let world = World::new();
        let root = world.dir.path().join("does-not-exist");
        let snapshot = world.scanner(&[&root]).scan();
        assert_eq!(snapshot.len(), 0);
        assert!(!snapshot.roots[0].exists);
    }

    #[test]
    fn hidden_directories_are_skipped() {
        let world = World::new();
        let root = world.root("apps");
        world.app(&root, ".git/ignored.desktop", "Ignored");
        world.app(&root, "kept.desktop", "Kept");

        let snapshot = world.scanner(&[&root]).scan();
        let names: Vec<&str> = snapshot.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Kept"]);
    }
}
