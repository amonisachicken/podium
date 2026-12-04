//! The persisted layout model and its resolved, render-ready counterpart.
//!
//! A layout is a *flat, ordered* list of slots. Pagination is derived from the
//! grid size, exactly like the classic Launchpad: changing the number of
//! columns or rows must never require migrating saved data.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::SCHEMA_VERSION;
use crate::entry::{AppEntry, DesktopId};

/// A saved slot in the launcher grid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Slot {
    App(AppSlot),
    Folder(FolderSlot),
    Empty(EmptySlot),
}

/// A reference to an installed application.
///
/// Only the desktop id is persisted. Everything else is re-read from disk so a
/// renamed or updated application shows up correctly without a migration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSlot {
    pub id: DesktopId,
    /// User supplied title override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

impl AppSlot {
    pub fn new(id: DesktopId) -> Self {
        Self { id, title: None }
    }
}

/// A folder. Folders are one level deep, like the original Launchpad.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderSlot {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub items: Vec<AppSlot>,
}

impl FolderSlot {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            items: Vec::new(),
        }
    }
}

/// An explicit empty cell (kept so a user can leave a gap on purpose).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmptySlot {
    pub id: u32,
}

/// The saved layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout {
    pub schema: u32,
    pub items: Vec<Slot>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            schema: SCHEMA_VERSION,
            items: Vec::new(),
        }
    }
}

impl Layout {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// True when the application already has a home in the layout.
    pub fn contains(&self, id: &DesktopId) -> bool {
        self.items.iter().any(|slot| match slot {
            Slot::App(app) => &app.id == id,
            Slot::Folder(folder) => folder.items.iter().any(|app| &app.id == id),
            Slot::Empty(_) => false,
        })
    }

    pub fn app_count(&self) -> usize {
        self.items
            .iter()
            .map(|slot| match slot {
                Slot::App(_) => 1,
                Slot::Folder(folder) => folder.items.len(),
                Slot::Empty(_) => 0,
            })
            .sum()
    }

    pub fn folders(&self) -> impl Iterator<Item = &FolderSlot> {
        self.items.iter().filter_map(|slot| match slot {
            Slot::Folder(folder) => Some(folder),
            _ => None,
        })
    }

    /// Remove an application wherever it lives. Returns true when it was found.
    pub fn remove_app(&mut self, id: &DesktopId) -> bool {
        let before = self.items.len();
        let mut removed = false;
        self.items.retain_mut(|slot| match slot {
            Slot::App(app) => {
                let keep = &app.id != id;
                removed |= !keep;
                keep
            }
            Slot::Folder(folder) => {
                let folder_before = folder.items.len();
                folder.items.retain(|app| &app.id != id);
                removed |= folder.items.len() != folder_before;
                true
            }
            Slot::Empty(_) => true,
        });
        removed || self.items.len() != before
    }

    /// Move a top-level slot to another top-level position.
    pub fn move_item(&mut self, from: usize, to: usize) -> bool {
        if from >= self.items.len() || to >= self.items.len() || from == to {
            return false;
        }
        let slot = self.items.remove(from);
        self.items.insert(to, slot);
        true
    }

    /// Merge two top-level applications into a new folder placed where the
    /// target icon was.
    ///
    /// `target` is the icon the user dropped onto; `dragged` is the icon that
    /// was dragged. Returns the folder so the UI can animate its creation.
    pub fn merge_into_folder(&mut self, target: usize, dragged: usize) -> Option<FolderSlot> {
        if target == dragged || target >= self.items.len() || dragged >= self.items.len() {
            return None;
        }

        let target_app = match self.items.get(target)? {
            Slot::App(app) => app.clone(),
            _ => return None,
        };
        let dragged_app = match self.items.get(dragged)? {
            Slot::App(app) => app.clone(),
            _ => return None,
        };

        let mut target_index = target;
        if dragged < target_index {
            target_index -= 1;
        }
        self.items.remove(dragged);
        self.items.remove(target_index);

        let folder = FolderSlot {
            id: crate::layout::new_folder_id(),
            name: "New Folder".to_owned(),
            items: vec![target_app, dragged_app],
        };
        self.items
            .insert(target_index, Slot::Folder(folder.clone()));
        Some(folder)
    }

    /// Append a top-level application to an existing folder.
    pub fn add_to_folder(&mut self, folder: usize, dragged: usize) -> bool {
        if folder == dragged || folder >= self.items.len() || dragged >= self.items.len() {
            return false;
        }
        if !matches!(self.items[folder], Slot::Folder(_)) {
            return false;
        }
        let Slot::App(app) = &self.items[dragged] else {
            return false;
        };
        let app = app.clone();

        let mut folder_index = folder;
        if dragged < folder_index {
            folder_index -= 1;
        }
        self.items.remove(dragged);
        if let Slot::Folder(folder_slot) = &mut self.items[folder_index] {
            folder_slot.items.push(app);
            true
        } else {
            false
        }
    }

    /// Rename a folder at `index`.
    pub fn rename_folder(&mut self, index: usize, name: impl Into<String>) -> bool {
        match self.items.get_mut(index) {
            Some(Slot::Folder(folder)) => {
                folder.name = name.into();
                true
            }
            _ => false,
        }
    }

    /// Remove a folder, returning its applications to the grid in order.
    pub fn remove_folder(&mut self, index: usize) -> bool {
        let Some(Slot::Folder(folder)) = self.items.get(index) else {
            return false;
        };
        let apps: Vec<AppSlot> = folder.items.clone();
        if apps.is_empty() {
            self.items.remove(index);
            return true;
        }
        self.items
            .splice(index..=index, apps.into_iter().map(Slot::App));
        true
    }

    /// Reorder an application inside a folder.
    pub fn move_folder_item(&mut self, folder_index: usize, from: usize, to: usize) -> bool {
        let Some(Slot::Folder(folder)) = self.items.get_mut(folder_index) else {
            return false;
        };
        if from >= folder.items.len() || to >= folder.items.len() || from == to {
            return false;
        }
        let app = folder.items.remove(from);
        folder.items.insert(to, app);
        true
    }

    /// Move an application out of a folder and back onto the grid.
    ///
    /// `to` is the top-level insertion index; `None` appends the application.
    /// A folder that becomes empty is removed.
    pub fn eject_folder_item(
        &mut self,
        folder_index: usize,
        from: usize,
        to: Option<usize>,
    ) -> bool {
        let Some(Slot::Folder(folder)) = self.items.get_mut(folder_index) else {
            return false;
        };
        if from >= folder.items.len() {
            return false;
        }
        let app = folder.items.remove(from);
        if folder.items.is_empty() {
            self.items.remove(folder_index);
        }
        let insert_at = to
            .map(|index| index.min(self.items.len()))
            .unwrap_or(self.items.len());
        self.items.insert(insert_at, Slot::App(app));
        true
    }

    /// Index of a folder by its stable id.
    pub fn folder_position(&self, folder_id: &str) -> Option<usize> {
        self.items.iter().position(|slot| match slot {
            Slot::Folder(folder) => folder.id == folder_id,
            _ => false,
        })
    }

    /// Next free numeric id for an empty slot.
    pub fn next_empty_id(&self) -> u32 {
        self.items
            .iter()
            .filter_map(|slot| match slot {
                Slot::Empty(empty) => Some(empty.id),
                _ => None,
            })
            .max()
            .map_or(1, |max| max + 1)
    }
}

/// How many icons fit on one page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridSpec {
    pub columns: u32,
    pub rows: u32,
}

impl Default for GridSpec {
    fn default() -> Self {
        Self::LAUNCHPAD
    }
}

impl GridSpec {
    /// The classic 7x5 Launchpad grid.
    pub const LAUNCHPAD: Self = Self {
        columns: 7,
        rows: 5,
    };

    pub fn new(columns: u32, rows: u32) -> Self {
        Self {
            columns: columns.max(1),
            rows: rows.max(1),
        }
    }

    /// Choose a grid that keeps icons readable on the actual display.
    ///
    /// The classic 7x5 grid needs roughly 900 logical pixels of height; below
    /// that the labels and icon gaps get cramped.
    pub fn for_logical_size(width: f64, height: f64) -> Self {
        if height >= 900.0 && width >= 1280.0 {
            Self::LAUNCHPAD
        } else if height >= 700.0 {
            Self::new(6, 4)
        } else {
            Self::new(5, 3)
        }
    }

    pub fn per_page(&self) -> usize {
        self.columns as usize * self.rows as usize
    }
}

/// Page arithmetic for a flat list of items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paging {
    per_page: usize,
}

impl Paging {
    pub fn new(grid: GridSpec) -> Self {
        Self {
            per_page: grid.per_page().max(1),
        }
    }

    pub fn per_page(&self) -> usize {
        self.per_page
    }

    /// Page count for `items` entries. An empty layout still has one page.
    pub fn page_count(&self, items: usize) -> usize {
        items.div_ceil(self.per_page).max(1)
    }

    pub fn page_of(&self, index: usize) -> usize {
        index / self.per_page
    }

    /// Start index of a page, clamped to the total number of items.
    pub fn page_start(&self, page: usize, items: usize) -> usize {
        (page * self.per_page).min(items)
    }

    pub fn range(&self, page: usize, items: usize) -> std::ops::Range<usize> {
        let start = self.page_start(page, items);
        let end = (start + self.per_page).min(items);
        start..end
    }
}

/// A layout slot resolved against a scan snapshot.
#[derive(Debug, Clone)]
pub enum ResolvedItem {
    App(ResolvedApp),
    Folder(ResolvedFolder),
    Empty(EmptySlot),
    /// The application is in the layout but no longer installed. It keeps its
    /// place so re-installing restores it.
    Missing(MissingApp),
}

impl ResolvedItem {
    pub fn display_name(&self) -> &str {
        match self {
            Self::App(app) => &app.display_name,
            Self::Folder(folder) => &folder.slot.name,
            Self::Empty(_) => "",
            Self::Missing(missing) => &missing.display_name,
        }
    }

    pub fn app(&self) -> Option<&ResolvedApp> {
        match self {
            Self::App(app) => Some(app),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedApp {
    pub slot: AppSlot,
    pub entry: Arc<AppEntry>,
    /// `slot.title` when the user renamed the app, otherwise the entry name.
    pub display_name: String,
    /// Space separated pinyin syllables of a Chinese `display_name`.
    pub pinyin: Option<String>,
    /// First letters of those syllables.
    pub pinyin_initials: Option<String>,
    /// Alternative readings for heteronyms (乐 → le/yue), spaced syllables.
    pub pinyin_alternatives: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct MissingApp {
    pub slot: AppSlot,
    pub display_name: String,
}

#[derive(Debug, Clone)]
pub struct ResolvedFolder {
    pub slot: FolderSlot,
    pub items: Vec<ResolvedItem>,
    pub page_count: usize,
    /// Pinyin of a Chinese folder name, for search.
    pub pinyin: Option<String>,
    pub pinyin_initials: Option<String>,
    pub pinyin_alternatives: Vec<String>,
}

impl ResolvedFolder {
    pub fn apps(&self) -> impl Iterator<Item = &ResolvedApp> {
        self.items.iter().filter_map(ResolvedItem::app)
    }
}

/// The layout joined with the current scan.
#[derive(Debug, Clone)]
pub struct ResolvedLayout {
    pub items: Vec<ResolvedItem>,
    pub grid: GridSpec,
    pub pagination: Paging,
    pub page_count: usize,
}

impl ResolvedLayout {
    pub fn page(&self, page: usize) -> &[ResolvedItem] {
        let range = self.pagination.range(page, self.items.len());
        &self.items[range]
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn missing(&self) -> impl Iterator<Item = &MissingApp> {
        self.items.iter().filter_map(|item| match item {
            ResolvedItem::Missing(missing) => Some(missing),
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pagination_math() {
        let paging = Paging::new(GridSpec::new(7, 5));
        assert_eq!(paging.per_page(), 35);
        assert_eq!(paging.page_count(0), 1);
        assert_eq!(paging.page_count(35), 1);
        assert_eq!(paging.page_count(36), 2);
        assert_eq!(paging.page_of(34), 0);
        assert_eq!(paging.page_of(35), 1);
        assert_eq!(paging.range(1, 36), 35..36);
        assert_eq!(paging.range(9, 36), 36..36);
    }

    #[test]
    fn grid_scales_down_on_small_screens() {
        assert_eq!(
            GridSpec::for_logical_size(1920.0, 1080.0),
            GridSpec::LAUNCHPAD
        );
        assert_eq!(
            GridSpec::for_logical_size(2560.0, 1440.0),
            GridSpec::LAUNCHPAD
        );
        assert_eq!(
            GridSpec::for_logical_size(1366.0, 768.0),
            GridSpec::new(6, 4)
        );
        assert_eq!(
            GridSpec::for_logical_size(1280.0, 640.0),
            GridSpec::new(5, 3)
        );
    }

    #[test]
    fn remove_app_touches_folders_too() {
        let mut layout = Layout::default();
        layout
            .items
            .push(Slot::App(AppSlot::new(DesktopId::new("a.desktop"))));
        let mut folder = FolderSlot::new("f1", "Stuff");
        folder.items.push(AppSlot::new(DesktopId::new("b.desktop")));
        layout.items.push(Slot::Folder(folder));

        assert!(layout.contains(&DesktopId::new("b.desktop")));
        assert!(layout.remove_app(&DesktopId::new("b.desktop")));
        assert!(!layout.contains(&DesktopId::new("b.desktop")));
        assert!(!layout.remove_app(&DesktopId::new("b.desktop")));
        assert_eq!(layout.app_count(), 1);
    }

    #[test]
    fn empty_slot_ids_do_not_collide() {
        let mut layout = Layout::default();
        assert_eq!(layout.next_empty_id(), 1);
        layout.items.push(Slot::Empty(EmptySlot { id: 1 }));
        assert_eq!(layout.next_empty_id(), 2);
    }
}

#[cfg(test)]
mod mutation_tests {
    use super::*;

    fn layout_with_apps(ids: &[&str]) -> Layout {
        let mut layout = Layout::default();
        for id in ids {
            layout
                .items
                .push(Slot::App(AppSlot::new(DesktopId::new(*id))));
        }
        layout
    }

    #[test]
    fn move_item_reorders_without_losing_slots() {
        let mut layout = layout_with_apps(&["a", "b", "c", "d"]);
        assert!(layout.move_item(0, 2));
        let ids: Vec<&str> = layout
            .items
            .iter()
            .map(|slot| match slot {
                Slot::App(app) => app.id.as_str(),
                _ => "",
            })
            .collect();
        assert_eq!(ids, ["b", "c", "a", "d"]);
        assert!(!layout.move_item(0, 9));
    }

    #[test]
    fn merge_creates_a_folder_at_the_target_position() {
        let mut layout = layout_with_apps(&["a", "b", "c", "d"]);
        let folder = layout.merge_into_folder(2, 0).expect("folder");
        assert_eq!(folder.items.len(), 2);
        assert_eq!(folder.items[0].id.as_str(), "c");
        assert_eq!(folder.items[1].id.as_str(), "a");

        assert_eq!(layout.items.len(), 3);
        assert!(matches!(&layout.items[1], Slot::Folder(f) if f.id == folder.id));
        let ids: Vec<&str> = layout
            .items
            .iter()
            .filter_map(|slot| match slot {
                Slot::App(app) => Some(app.id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(ids, ["b", "d"]);
    }

    #[test]
    fn merge_rejects_folders_and_duplicates() {
        let mut layout = layout_with_apps(&["a", "b"]);
        assert!(layout.merge_into_folder(0, 0).is_none());
        let folder = layout.merge_into_folder(0, 1).expect("folder");
        assert_eq!(layout.folder_position(&folder.id), Some(0));
        assert!(layout.merge_into_folder(0, 1).is_none());
    }

    #[test]
    fn add_to_folder_moves_the_app_inside() {
        let mut layout = layout_with_apps(&["a", "b", "c"]);
        let folder = layout.merge_into_folder(0, 1).expect("folder");
        let folder_index = layout.folder_position(&folder.id).unwrap();

        assert!(layout.add_to_folder(folder_index, 1));
        let Slot::Folder(updated) = &layout.items[folder_index] else {
            panic!("folder");
        };
        assert_eq!(updated.items.len(), 3);
        assert_eq!(layout.items.len(), 1);
    }
}

#[cfg(test)]
mod folder_mutation_tests {
    use super::*;

    fn layout_with_folder() -> Layout {
        let mut layout = Layout::with_apps(&["a", "b", "c", "d"]);
        layout.merge_into_folder(1, 3).expect("folder");
        layout
    }

    impl Layout {
        fn with_apps(ids: &[&str]) -> Layout {
            let mut layout = Layout::default();
            for id in ids {
                layout
                    .items
                    .push(Slot::App(AppSlot::new(DesktopId::new(*id))));
            }
            layout
        }
    }

    #[test]
    fn rename_folder_changes_only_that_folder() {
        let mut layout = layout_with_folder();
        assert!(layout.rename_folder(1, "Tools"));
        assert_eq!(layout.folders().next().unwrap().name, "Tools");
        assert!(!layout.rename_folder(0, "Nope"));
    }

    #[test]
    fn remove_folder_returns_apps_in_order() {
        let mut layout = layout_with_folder();
        assert!(layout.remove_folder(1));
        let ids: Vec<&str> = layout
            .items
            .iter()
            .filter_map(|slot| match slot {
                Slot::App(app) => Some(app.id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(ids, ["a", "b", "d", "c"]);
        assert_eq!(layout.folders().count(), 0);
    }

    #[test]
    fn move_folder_item_reorders_inside_the_folder() {
        let mut layout = layout_with_folder();
        assert!(layout.move_folder_item(1, 0, 1));
        let folder = layout.folders().next().unwrap();
        assert_eq!(folder.items[0].id.as_str(), "d");
        assert_eq!(folder.items[1].id.as_str(), "b");
        assert!(!layout.move_folder_item(1, 0, 9));
    }

    #[test]
    fn eject_returns_the_app_to_the_grid_and_removes_empty_folders() {
        let mut layout = layout_with_folder();
        // Folder contains b and d; eject d to the end.
        assert!(layout.eject_folder_item(1, 1, None));
        assert_eq!(layout.folders().count(), 1);
        assert_eq!(layout.items.len(), 4);
        assert!(matches!(&layout.items.last(), Some(Slot::App(app)) if app.id.as_str() == "d"));

        // Eject the remaining app; the folder disappears and the app lands at
        // the requested index.
        assert!(layout.eject_folder_item(1, 0, Some(0)));
        assert_eq!(layout.folders().count(), 0);
        assert!(matches!(&layout.items[0], Slot::App(app) if app.id.as_str() == "b"));
    }
}
