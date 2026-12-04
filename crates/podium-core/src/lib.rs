//! Core, UI-agnostic building blocks for podium.
//!
//! The crate is intentionally free of any GTK/Wayland dependency so that the
//! launcher's real complexity -- discovering applications, keeping a stable
//! layout, searching and persisting it -- can be tested without a display.
//!
//! ```no_run
//! use podium_core::{Layout, ScanOptions, Scanner};
//!
//! let snapshot = Scanner::new(ScanOptions::from_env()).scan();
//! let mut layout = Layout::default();
//! layout.reconcile(&snapshot);
//! ```

pub mod desktop_file;
pub mod entry;
pub mod exec;
pub mod layout;
pub mod locale;
pub mod model;
pub mod persist;
pub mod scan;
pub mod search;
pub mod xdg;

pub use desktop_file::DesktopFile;
pub use entry::{
    AppEntry, DesktopId, EntryError, ExclusionReason, FilterOptions, IconSpec, LoadOptions,
    LoadOutcome,
};
pub use layout::{FOLDER_GRID, ReconcileReport, new_folder_id, reconcile, resolve};
pub use locale::LocaleChain;
pub use model::{
    AppSlot, EmptySlot, FolderSlot, GridSpec, Layout, Paging, ResolvedApp, ResolvedFolder,
    ResolvedItem, ResolvedLayout, Slot,
};
pub use persist::{PersistError, layout_path, load, load_or_default, save};
pub use scan::{RootStatus, ScanIssue, ScanOptions, ScanSnapshot, Scanner, ShadowedEntry, scan};
pub use search::{acronym, normalize, pinyin_forms, score, score_app};
pub use xdg::XdgPaths;

/// The layout/state schema version written to disk.
pub const SCHEMA_VERSION: u32 = 1;

impl Layout {
    /// Convenience wrapper around [`layout::reconcile`].
    pub fn reconcile(&mut self, snapshot: &ScanSnapshot) -> ReconcileReport {
        reconcile(self, snapshot)
    }

    /// Convenience wrapper around [`layout::resolve`].
    pub fn resolve(&self, snapshot: &ScanSnapshot, grid: GridSpec) -> ResolvedLayout {
        resolve(self, snapshot, grid)
    }
}
