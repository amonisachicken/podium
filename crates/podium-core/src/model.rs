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
