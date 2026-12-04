//! Icon textures for the grid.
//!
//! Icons are looked up through the GTK icon theme (or loaded from an absolute
//! path) and rendered once into a `GskRenderNode` per (icon, size). The node is
//! immutable and can be replayed every frame, so drawing the grid stays cheap.

use std::cell::RefCell;
use std::collections::HashMap;

use gtk::gdk;
use gtk::gsk;
use gtk::prelude::*;

use podium_core::IconSpec;

const FALLBACK_ICON: &str = "application-x-executable";
const MISSING_ICON: &str = "dialog-question";
const FOLDER_ICON: &str = "folder";

/// Caches rendered icons.
pub struct IconCache {
    theme: gtk::IconTheme,
    scale: i32,
    nodes: RefCell<HashMap<(String, i32), Option<gsk::RenderNode>>>,
}

impl IconCache {
    pub fn new(theme: gtk::IconTheme, scale: i32) -> Self {
        Self {
            theme,
            scale: scale.max(1),
            nodes: RefCell::new(HashMap::new()),
        }
    }

    /// Number of cached icon nodes (used by the startup timing probe).
    pub fn len(&self) -> usize {
        self.nodes.borrow().len()
    }

    /// Render node for an entry's icon at `size` logical pixels.
    pub fn node(&self, spec: &IconSpec, size: i32) -> Option<gsk::RenderNode> {
        match spec {
            IconSpec::Named(name) => self.named(name, size),
            IconSpec::Path(path) => self.path(path, size),
            IconSpec::None => self.special(MISSING_ICON, size),
        }
    }

    /// Placeholder for an application that is no longer installed.
    pub fn missing(&self, size: i32) -> Option<gsk::RenderNode> {
        self.special(MISSING_ICON, size)
    }

    /// Folder glyph.
    pub fn folder(&self, size: i32) -> Option<gsk::RenderNode> {
        self.special(FOLDER_ICON, size)
    }

    fn named(&self, name: &str, size: i32) -> Option<gsk::RenderNode> {
        let key = (format!("n:{name}"), size);
        if let Some(cached) = self.nodes.borrow().get(&key) {
            return cached.clone();
        }
        let icon_name = if self.theme.has_icon(name) {
            name
        } else {
            FALLBACK_ICON
        };
        // Do not pass a fallback list: GTK prefers an icon that lives in the
        // active theme over one found in an inherited theme, so a fallback that
        // exists in the theme would shadow every real icon (for example btop,
        // which lives in the Papirus fallback theme).
        let paintable = self.theme.lookup_icon(
            icon_name,
            &[],
            size,
            self.scale,
            gtk::TextDirection::None,
            gtk::IconLookupFlags::empty(),
        );
        let node = render_node(&paintable, size);
        self.nodes.borrow_mut().insert(key, node.clone());
        node
    }

    fn special(&self, name: &str, size: i32) -> Option<gsk::RenderNode> {
        self.named(name, size)
    }

    fn path(&self, path: &std::path::Path, size: i32) -> Option<gsk::RenderNode> {
        let key = (format!("p:{}", path.display()), size);
        if let Some(cached) = self.nodes.borrow().get(&key) {
            return cached.clone();
        }
        let node = gdk::Texture::from_filename(path)
            .ok()
            .and_then(|texture| render_node(&texture, size));
        self.nodes.borrow_mut().insert(key, node.clone());
        node
    }
}

fn render_node(paintable: &impl IsA<gdk::Paintable>, size: i32) -> Option<gsk::RenderNode> {
    let size = size.max(1);
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, f64::from(size), f64::from(size));
    snapshot.to_node()
}

impl std::fmt::Debug for IconCache {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("IconCache")
            .field("scale", &self.scale)
            .field("cached", &self.nodes.borrow().len())
            .finish()
    }
}
