//! Reconciling a saved layout with a fresh scan, and resolving it for rendering.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::SCHEMA_VERSION;
use crate::entry::DesktopId;
use crate::model::{
    AppSlot, FolderSlot, GridSpec, Layout, MissingApp, Paging, ResolvedApp, ResolvedFolder,
    ResolvedItem, ResolvedLayout, Slot,
};
use crate::scan::ScanSnapshot;
use crate::search::pinyin_forms;

/// Folders show fewer icons per page than the main grid.
pub const FOLDER_GRID: GridSpec = GridSpec {
    columns: 5,
    rows: 3,
};

/// What [`reconcile`] changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReconcileReport {
    /// Applications appended to the end of the layout.
    pub added: Vec<DesktopId>,
    /// Applications that are in the layout but no longer installed.
    pub missing: Vec<DesktopId>,
    /// Applications that were present twice and got deduplicated.
    pub duplicates: Vec<DesktopId>,
    /// Missing applications that live inside folders.
    pub folder_missing: Vec<DesktopId>,
}

impl ReconcileReport {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.missing.is_empty()
            && self.duplicates.is_empty()
            && self.folder_missing.is_empty()
    }
}

/// Bring `layout` in line with `snapshot`.
///
/// The rules, in order of importance:
///
/// 1. Never drop a slot because an application disappeared. Uninstalled apps
///    keep their position and resolve to a greyed out placeholder.
/// 2. Never reorder existing slots. The user's arrangement is the source of
///    truth; new applications are appended.
/// 3. An application appears at most once, across the grid and all folders.
pub fn reconcile(layout: &mut Layout, snapshot: &ScanSnapshot) -> ReconcileReport {
    let available: HashSet<&DesktopId> = snapshot.entries.iter().map(|entry| &entry.id).collect();
    let mut report = ReconcileReport::default();
    let mut seen: HashSet<DesktopId> = HashSet::new();

    layout.schema = SCHEMA_VERSION;

    layout.items.retain_mut(|slot| match slot {
        Slot::App(app) => {
            if !seen.insert(app.id.clone()) {
                report.duplicates.push(app.id.clone());
                return false;
            }
            if !available.contains(&app.id) {
                report.missing.push(app.id.clone());
            }
            true
        }
        Slot::Folder(folder) => {
            folder.items.retain(|app| {
                if seen.insert(app.id.clone()) {
                    true
                } else {
                    report.duplicates.push(app.id.clone());
                    false
                }
            });
            for app in &folder.items {
                if !available.contains(&app.id) {
                    report.folder_missing.push(app.id.clone());
                }
            }
            true
        }
        Slot::Empty(_) => true,
    });

    for entry in &snapshot.entries {
        if seen.contains(&entry.id) {
            continue;
        }
        seen.insert(entry.id.clone());
        report.added.push(entry.id.clone());
        layout.items.push(Slot::App(AppSlot::new(entry.id.clone())));
    }

    report
}

/// Join a layout with a scan so the UI can render it.
pub fn resolve(layout: &Layout, snapshot: &ScanSnapshot, grid: GridSpec) -> ResolvedLayout {
    let pagination = Paging::new(grid);
    let items: Vec<ResolvedItem> = layout
        .items
        .iter()
        .map(|slot| resolve_slot(slot, snapshot))
        .collect();
    let page_count = pagination.page_count(items.len());

    ResolvedLayout {
        items,
        grid,
        pagination,
        page_count,
    }
}

fn resolve_slot(slot: &Slot, snapshot: &ScanSnapshot) -> ResolvedItem {
    match slot {
        Slot::App(app) => resolve_app(app, snapshot),
        Slot::Folder(folder) => resolve_folder(folder, snapshot),
        Slot::Empty(empty) => ResolvedItem::Empty(empty.clone()),
    }
}

fn resolve_app(app: &AppSlot, snapshot: &ScanSnapshot) -> ResolvedItem {
    match snapshot.find(&app.id) {
        Some(entry) => {
            let display_name = app
                .title
                .clone()
                .filter(|title| !title.trim().is_empty())
                .unwrap_or_else(|| entry.name.clone());
            let (pinyin, pinyin_initials, pinyin_alternatives) = match pinyin_forms(&display_name) {
                Some((pinyin, initials, alternatives)) => {
                    (Some(pinyin), Some(initials), alternatives)
                }
                None => (None, None, Vec::new()),
            };
            ResolvedItem::App(ResolvedApp {
                slot: app.clone(),
                entry: entry.clone(),
                display_name,
                pinyin,
                pinyin_initials,
                pinyin_alternatives,
            })
        }
        None => ResolvedItem::Missing(MissingApp {
            slot: app.clone(),
            display_name: app
                .title
                .clone()
                .filter(|title| !title.trim().is_empty())
                .unwrap_or_else(|| app.id.display_fallback()),
        }),
    }
}

fn resolve_folder(folder: &FolderSlot, snapshot: &ScanSnapshot) -> ResolvedItem {
    let items: Vec<ResolvedItem> = folder
        .items
        .iter()
        .map(|app| resolve_app(app, snapshot))
        .collect();
    let page_count = Paging::new(FOLDER_GRID).page_count(items.len());
    let (pinyin, pinyin_initials, pinyin_alternatives) = match pinyin_forms(&folder.name) {
        Some((pinyin, initials, alternatives)) => (Some(pinyin), Some(initials), alternatives),
        None => (None, None, Vec::new()),
    };

    ResolvedItem::Folder(ResolvedFolder {
        slot: folder.clone(),
        items,
        page_count,
        pinyin,
        pinyin_initials,
        pinyin_alternatives,
    })
}

/// Unique, stable-enough folder id. Not a security token, just a key.
pub fn new_folder_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    format!("f{nanos:x}{counter:x}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::AppEntry;
    use crate::model::EmptySlot;
    use std::sync::Arc;

    fn snapshot(ids: &[(&str, &str)]) -> ScanSnapshot {
        ScanSnapshot::from_entries(
            ids.iter()
                .map(|(id, name)| Arc::new(AppEntry::stub(id, name)))
                .collect(),
        )
    }

    fn app(id: &str) -> Slot {
        Slot::App(AppSlot::new(DesktopId::new(id)))
    }

    #[test]
    fn appends_new_apps_in_scan_order() {
        let mut layout = Layout::default();
        layout.items.push(app("b.desktop"));

        let scan = snapshot(&[
            ("a.desktop", "Alpha"),
            ("b.desktop", "Beta"),
            ("c.desktop", "Gamma"),
        ]);
        let report = reconcile(&mut layout, &scan);

        assert_eq!(
            report.added,
            [DesktopId::new("a.desktop"), DesktopId::new("c.desktop")]
        );
        assert_eq!(layout.app_count(), 3);
    }

    #[test]
    fn keeps_missing_apps_in_place() {
        let mut layout = Layout::default();
        layout.items.push(app("gone.desktop"));
        layout.items.push(app("kept.desktop"));

        let scan = snapshot(&[("kept.desktop", "Kept")]);
        let report = reconcile(&mut layout, &scan);

        assert_eq!(report.missing, [DesktopId::new("gone.desktop")]);
        assert_eq!(layout.len(), 2);
        assert_eq!(layout.items[0], app("gone.desktop"));

        let resolved = resolve(&layout, &scan, GridSpec::LAUNCHPAD);
        assert!(matches!(resolved.items[0], ResolvedItem::Missing(_)));
        assert_eq!(resolved.items[0].display_name(), "gone");
    }

    #[test]
    fn deduplicates_apps_across_grid_and_folders() {
        let mut layout = Layout::default();
        layout.items.push(app("a.desktop"));
        layout.items.push(app("a.desktop"));

        let mut folder = FolderSlot::new("f1", "Stuff");
        folder.items.push(AppSlot::new(DesktopId::new("a.desktop")));
        folder.items.push(AppSlot::new(DesktopId::new("b.desktop")));
        layout.items.push(Slot::Folder(folder));

        let scan = snapshot(&[("a.desktop", "Alpha"), ("b.desktop", "Beta")]);
        let report = reconcile(&mut layout, &scan);

        assert_eq!(report.duplicates.len(), 2);
        assert_eq!(layout.app_count(), 2);
        assert!(layout.contains(&DesktopId::new("b.desktop")));
    }

    #[test]
    fn preserves_order_and_missing_inside_folders() {
        let mut layout = Layout::default();
        let mut folder = FolderSlot::new("f1", "Tools");
        folder
            .items
            .push(AppSlot::new(DesktopId::new("gone.desktop")));
        folder
            .items
            .push(AppSlot::new(DesktopId::new("kept.desktop")));
        layout.items.push(Slot::Folder(folder));

        let scan = snapshot(&[("kept.desktop", "Kept")]);
        let report = reconcile(&mut layout, &scan);

        assert_eq!(report.folder_missing, [DesktopId::new("gone.desktop")]);
        let resolved = resolve(&layout, &scan, GridSpec::LAUNCHPAD);
        let ResolvedItem::Folder(resolved_folder) = &resolved.items[0] else {
            panic!("expected a folder");
        };
        assert_eq!(resolved_folder.items.len(), 2);
        assert!(matches!(resolved_folder.items[0], ResolvedItem::Missing(_)));
        assert!(matches!(resolved_folder.items[1], ResolvedItem::App(_)));
    }

    #[test]
    fn keeps_empty_slots_and_counts_pages() {
        let mut layout = Layout::default();
        layout.items.push(Slot::Empty(EmptySlot { id: 1 }));
        let scan = ScanSnapshot::empty();
        reconcile(&mut layout, &scan);

        assert_eq!(layout.items.len(), 1);
        let resolved = resolve(&layout, &scan, GridSpec::LAUNCHPAD);
        assert_eq!(resolved.page_count, 1);
        assert!(matches!(resolved.items[0], ResolvedItem::Empty(_)));
    }

    #[test]
    fn title_override_wins_in_display_name() {
        let mut layout = Layout::default();
        layout.items.push(Slot::App(AppSlot {
            id: DesktopId::new("a.desktop"),
            title: Some("My Browser".to_owned()),
        }));
        let scan = snapshot(&[("a.desktop", "Firefox")]);
        let resolved = resolve(&layout, &scan, GridSpec::LAUNCHPAD);
        assert_eq!(resolved.items[0].display_name(), "My Browser");
    }

    #[test]
    fn pages_are_slices_of_the_flat_list() {
        let mut layout = Layout::default();
        let ids: Vec<(String, String)> = (0..40)
            .map(|index| (format!("app{index}.desktop"), format!("App {index:02}")))
            .collect();
        let scan = ScanSnapshot::from_entries(
            ids.iter()
                .map(|(id, name)| Arc::new(AppEntry::stub(id, name)))
                .collect(),
        );
        reconcile(&mut layout, &scan);

        let resolved = resolve(&layout, &scan, GridSpec::LAUNCHPAD);
        assert_eq!(resolved.page_count, 2);
        assert_eq!(resolved.page(0).len(), 35);
        assert_eq!(resolved.page(1).len(), 5);
        assert_eq!(resolved.page(2).len(), 0);
    }
}
