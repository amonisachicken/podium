//! The custom paged grid: a `GtkWidget` that draws icons with Gsk, animates
//! page changes with a spring, supports drag-and-drop reordering/folder
//! creation and opens folders in place.
//!
//! The widget owns no business state beyond the resolved layout it was given:
//! filtering, paging, selection and drag state are view concerns and live here,
//! while the saved layout stays in `podium-core`.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gtk::gdk;
use gtk::gsk;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{glib, graphene, pango};

use podium_core::{AppEntry, DesktopId, GridSpec, Paging, ResolvedFolder, ResolvedItem, score_app};

use crate::i18n::Messages;
use crate::icons::IconCache;
use crate::settings::Settings;

/// Silence that ends a scroll gesture; the snap decision happens here because
/// Gtk scroll events carry no phase information.
const SCROLL_IDLE_RESET: Duration = Duration::from_millis(150);

/// Distance from the window/panel edge that starts a page flip while dragging
/// (LaunchNext's edgeFlipMargin).
const DRAG_EDGE_MARGIN: f64 = 15.0;

/// Page snapping stops within half a pixel of the target.
const PAGE_SCROLL_SNAP_PX: f64 = 0.5;

// Geometry copied from LaunchNext's grid: 72 pt icons, 11 pt labels with an
// 8 pt line box, 6 pt between icon and label, 20/14 cell spacing.
const ICON_SIZE: f64 = 72.0;
const LABEL_FONT_PT: f64 = 11.0;
const LABEL_HEIGHT: f64 = LABEL_FONT_PT + 8.0;
const LABEL_SPACING: f64 = 6.0;
const COLUMN_SPACING: f64 = 20.0;
const ROW_SPACING: f64 = 14.0;
const GRID_INSET_TOP: f64 = 8.0;
const GRID_INSET_BOTTOM: f64 = 56.0;
const GRID_INSET_HORIZONTAL_RATIO: f64 = 0.04;
const FOLDER_COLUMN_SPACING: f64 = 22.0;
const FOLDER_ROW_SPACING: f64 = 18.0;

/// Folders show fewer, smaller icons than the main grid.
const FOLDER_SPEC: GridSpec = GridSpec {
    columns: 5,
    rows: 3,
};

/// A layout edit requested by the user.
#[derive(Debug, Clone, PartialEq)]
pub enum GridChange {
    /// Move the slot at `from` to `to` (top level indices).
    Move { from: usize, to: usize },
    /// Drop `dragged` onto `target` to create a folder.
    MakeFolder { target: usize, dragged: usize },
    /// Drop `dragged` onto an existing folder.
    AddToFolder { folder: usize, dragged: usize },
    /// Delete a folder; its applications return to the grid.
    RemoveFolder { folder_index: usize },
    /// Reorder an application inside a folder.
    ReorderFolder {
        folder_index: usize,
        from: usize,
        to: usize,
    },
    /// Move an application out of a folder, optionally to a grid position.
    EjectFromFolder {
        folder_index: usize,
        from: usize,
        to: Option<usize>,
    },
    /// Dragged out of the folder panel: eject the app and keep dragging it at
    /// the top level, at the pointer position.
    EjectToRootAndDrag {
        folder_index: usize,
        from: usize,
        to: Option<usize>,
        at: (f64, f64),
        start: (f64, f64),
    },
}

// ---------------------------------------------------------------------------
// Geometry (pure, unit tested)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    fn inset(&self, horizontal: f64, top: f64, bottom: f64) -> Self {
        Self {
            x: self.x + horizontal,
            y: self.y + top,
            w: (self.w - 2.0 * horizontal).max(1.0),
            h: (self.h - top - bottom).max(1.0),
        }
    }

    fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && y >= self.y && x <= self.x + self.w && y <= self.y + self.h
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub origin_x: f64,
    pub origin_y: f64,
    pub cell_w: f64,
    pub cell_h: f64,
    pub gap_x: f64,
    pub gap_y: f64,
    pub icon: f64,
}

pub fn metrics(width: f64, height: f64, spec: GridSpec) -> Metrics {
    let horizontal = (width * GRID_INSET_HORIZONTAL_RATIO).min(120.0);
    let area = Rect {
        x: horizontal,
        y: GRID_INSET_TOP,
        w: (width - 2.0 * horizontal).max(1.0),
        h: (height - GRID_INSET_TOP - GRID_INSET_BOTTOM).max(1.0),
    };
    metrics_in(&area, spec, COLUMN_SPACING, ROW_SPACING, ICON_SIZE)
}

fn metrics_in(area: &Rect, spec: GridSpec, gap_x: f64, gap_y: f64, icon: f64) -> Metrics {
    let columns = f64::from(spec.columns.max(1));
    let rows = f64::from(spec.rows.max(1));
    let cell_w = ((area.w - gap_x * (columns - 1.0)) / columns).max(1.0);
    let cell_h = ((area.h - gap_y * (rows - 1.0)) / rows).max(1.0);
    Metrics {
        origin_x: area.x,
        origin_y: area.y,
        cell_w,
        cell_h,
        gap_x,
        gap_y,
        icon: icon.min(cell_w).min(cell_h),
    }
}

pub fn cell_rect(metrics: &Metrics, spec: GridSpec, index_in_page: usize) -> Rect {
    let columns = spec.columns.max(1) as usize;
    let row = index_in_page / columns;
    let column = index_in_page % columns;
    Rect {
        x: metrics.origin_x + column as f64 * (metrics.cell_w + metrics.gap_x),
        y: metrics.origin_y + row as f64 * (metrics.cell_h + metrics.gap_y),
        w: metrics.cell_w,
        h: metrics.cell_h,
    }
}

pub fn hit_test(metrics: &Metrics, spec: GridSpec, x: f64, y: f64) -> Option<usize> {
    if x < metrics.origin_x || y < metrics.origin_y {
        return None;
    }
    let column_position = (x - metrics.origin_x) / (metrics.cell_w + metrics.gap_x);
    let row_position = (y - metrics.origin_y) / (metrics.cell_h + metrics.gap_y);
    let column = column_position.floor();
    let row = row_position.floor();
    if column < 0.0 || row < 0.0 {
        return None;
    }
    // Clicks in the gap between cells do not hit anything.
    if (column_position - column) * (metrics.cell_w + metrics.gap_x) > metrics.cell_w
        || (row_position - row) * (metrics.cell_h + metrics.gap_y) > metrics.cell_h
    {
        return None;
    }
    let column = column as usize;
    let row = row as usize;
    if column >= spec.columns as usize || row >= spec.rows as usize {
        return None;
    }
    Some(row * spec.columns as usize + column)
}

/// Nearest grid slot for a pointer position, including the gaps between cells
/// (LaunchNext clamps the pointer into the grid before flooring).
pub fn slot_at_clamped(metrics: &Metrics, spec: GridSpec, x: f64, y: f64) -> Option<usize> {
    let columns = spec.columns.max(1) as f64;
    let rows = spec.rows.max(1) as f64;
    let area_right = metrics.origin_x + columns * (metrics.cell_w + metrics.gap_x) - metrics.gap_x;
    let area_bottom = metrics.origin_y + rows * (metrics.cell_h + metrics.gap_y) - metrics.gap_y;
    if x < metrics.origin_x - metrics.gap_x || y < metrics.origin_y - metrics.gap_y {
        return None;
    }
    if x > area_right + metrics.gap_x || y > area_bottom + metrics.gap_y {
        return None;
    }

    let x = x.clamp(metrics.origin_x, area_right - 0.001);
    let y = y.clamp(metrics.origin_y, area_bottom - 0.001);
    let column = ((x - metrics.origin_x) / (metrics.cell_w + metrics.gap_x)).floor() as usize;
    let row = ((y - metrics.origin_y) / (metrics.cell_h + metrics.gap_y)).floor() as usize;
    let column = column.min(spec.columns as usize - 1);
    let row = row.min(spec.rows as usize - 1);
    Some(row * spec.columns as usize + column)
}

/// Insertion position in the reduced list (dragged item removed), or `None`
/// when the pointer is over the dragged item itself.
fn insertion_index(
    metrics: &Metrics,
    spec: GridSpec,
    hover_index: usize,
    page_start: usize,
    from: usize,
    pointer_x: f64,
    item_count: usize,
) -> Option<usize> {
    if hover_index == from {
        return None;
    }
    let offset = hover_index.checked_sub(page_start)?;
    let rect = cell_rect(metrics, spec, offset);
    // Left half of an icon inserts before it, right half after it.
    let after = pointer_x > rect.x + rect.w / 2.0;
    let boundary = if after { hover_index + 1 } else { hover_index };
    let mut target = if from < boundary {
        boundary - 1
    } else {
        boundary
    };
    if item_count > 0 {
        target = target.min(item_count - 1);
    }
    (target != from).then_some(target)
}

fn folder_tile_rect(state: &State, width: f64, height: f64, main_index: usize) -> Rect {
    let metrics = metrics(width, height, state.main_spec);
    let per_page = state.main_spec.per_page();
    let start = state.main_page * per_page;
    let offset = main_index.saturating_sub(start);
    let rect = cell_rect(&metrics, state.main_spec, offset);
    let content_height = metrics.icon + LABEL_SPACING + LABEL_HEIGHT;
    Rect {
        x: rect.x + (rect.w - metrics.icon) / 2.0,
        y: rect.y + (rect.h - content_height) / 2.0,
        w: metrics.icon,
        h: metrics.icon,
    }
}

fn lerp_rect(from: &Rect, to: &Rect, t: f64) -> Rect {
    Rect {
        x: from.x + (to.x - from.x) * t,
        y: from.y + (to.y - from.y) * t,
        w: from.w + (to.w - from.w) * t,
        h: from.h + (to.h - from.h) * t,
    }
}

fn ease_out_cubic(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn step_folder_animation(state: &mut State) -> bool {
    let Some(animation) = state.folder_anim.as_ref() else {
        return true;
    };
    let duration = Duration::from_millis(state.settings.animation.folder_zoom_ms);
    if animation.started.elapsed() < duration {
        return false;
    }
    let opening = animation.opening;
    state.folder_anim = None;
    if !opening {
        finish_folder_close(state);
    }
    true
}

/// Restore the main grid after a folder closes, without any animation.
fn finish_folder_close(state: &mut State) {
    state.mode = GridMode::Main;
    state.spec = state.main_spec;
    state.items = state.main_items.clone();
    state.filter.clear();
    state.page = state.main_page.min(
        Paging::new(state.spec)
            .page_count(state.items.len())
            .saturating_sub(1),
    );
    state.position = state.page as f64;
    state.velocity = 0.0;
    state.selected = None;
    state.hovered = None;
    state.drag = None;
    state.folder_index = None;
    state.folder_id = None;
    state.icon_motions.clear();
    rebuild_visible(state);
}

fn panel_rect(width: f64, height: f64) -> Rect {
    let w = (width * 0.72)
        .clamp(560.0, 980.0)
        .min((width - 80.0).max(200.0));
    let h = (height * 0.56)
        .clamp(380.0, 600.0)
        .min((height - 80.0).max(200.0));
    Rect {
        x: (width - w) / 2.0,
        y: (height - h) / 2.0,
        w,
        h,
    }
}

fn folder_metrics(panel: &Rect) -> Metrics {
    let area = panel.inset(36.0, 68.0, 52.0);
    metrics_in(
        &area,
        FOLDER_SPEC,
        FOLDER_COLUMN_SPACING,
        FOLDER_ROW_SPACING,
        ICON_SIZE,
    )
}

/// Order the items as they should be drawn while dragging: the dragged item is
/// removed and reinserted at the target slot.
fn reordered_while_dragging(
    items: &[ResolvedItem],
    dragged: usize,
    target: Option<usize>,
) -> Vec<ResolvedItem> {
    let Some(target) = target else {
        return items.to_vec();
    };
    if dragged >= items.len() {
        return items.to_vec();
    }
    let mut reordered = items.to_vec();
    let item = reordered.remove(dragged);
    let target = target.min(reordered.len());
    reordered.insert(target, item);
    reordered
}

// ---------------------------------------------------------------------------
// Widget state
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum GridMode {
    Main,
    Folder { title: String },
}

impl GridMode {
    fn is_main(&self) -> bool {
        matches!(self, Self::Main)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragMode {
    Main,
    Folder { folder_index: usize },
}

struct Drag {
    mode: DragMode,
    index: usize,
    item: ResolvedItem,
    start: (f64, f64),
    current: (f64, f64),
    target: Option<usize>,
    merge: Option<usize>,
    pending: Option<usize>,
    moved: bool,
    flip_side: Option<i32>,
    flip_since: Option<Instant>,
}

struct EdgeBounce {
    direction: f64,
    started: Instant,
}

struct FolderAnim {
    opening: bool,
    started: Instant,
    tile: Rect,
}

struct IconMotion {
    from: (f64, f64),
    to: (f64, f64),
    started: Instant,
}

struct State {
    items: Vec<ResolvedItem>,
    visible: Vec<ResolvedItem>,
    entries: HashMap<DesktopId, Arc<AppEntry>>,
    spec: GridSpec,
    icons: Option<Rc<IconCache>>,
    filter: String,
    page: usize,
    position: f64,
    velocity: f64,
    last_frame_us: i64,
    scroll_accumulator: f64,
    scroll_latch: bool,
    scroll_generation: u64,
    following: bool,
    follow_start_page: usize,
    scroll_velocity: f64,
    drag_generation: u64,
    icon_motions: HashMap<String, IconMotion>,
    show_fps: bool,
    fps: f64,
    frame_ms: f64,
    fps_last_us: i64,
    wallpaper: Option<gdk::Texture>,
    settings: Settings,
    messages: Messages,
    last_activation: Option<Instant>,
    folder_anim: Option<FolderAnim>,
    renaming_folder: Option<usize>,
    edge_bounce: Option<EdgeBounce>,
    selected: Option<usize>,
    hovered: Option<usize>,
    mode: GridMode,
    main_items: Vec<ResolvedItem>,
    main_spec: GridSpec,
    main_page: usize,
    drag: Option<Drag>,
    suppress_click: bool,
    last_drag_end: Option<Instant>,
    on_dismiss: Option<Rc<dyn Fn()>>,
    folder_index: Option<usize>,
    folder_id: Option<String>,
    context_menu: Option<gtk::Popover>,
    on_activate: Option<Rc<dyn Fn(Arc<AppEntry>)>>,
    on_change: Option<Rc<dyn Fn(GridChange)>>,
    on_rename: Option<Rc<dyn Fn(usize, String)>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            visible: Vec::new(),
            entries: HashMap::new(),
            spec: GridSpec::default(),
            icons: None,
            filter: String::new(),
            page: 0,
            position: 0.0,
            velocity: 0.0,
            last_frame_us: 0,
            scroll_accumulator: 0.0,
            scroll_latch: false,
            scroll_generation: 0,
            following: false,
            follow_start_page: 0,
            scroll_velocity: 0.0,
            drag_generation: 0,
            icon_motions: HashMap::new(),
            show_fps: false,
            fps: 0.0,
            frame_ms: 0.0,
            fps_last_us: 0,
            wallpaper: None,
            settings: Settings::default(),
            messages: Messages::default(),
            last_activation: None,
            folder_anim: None,
            renaming_folder: None,
            edge_bounce: None,
            selected: None,
            hovered: None,
            mode: GridMode::Main,
            main_items: Vec::new(),
            main_spec: GridSpec::default(),
            main_page: 0,
            drag: None,
            suppress_click: false,
            last_drag_end: None,
            on_dismiss: None,
            folder_index: None,
            folder_id: None,
            context_menu: None,
            on_activate: None,
            on_change: None,
            on_rename: None,
        }
    }
}

impl State {
    fn page_count(&self) -> usize {
        Paging::new(self.spec).page_count(self.visible.len())
    }

    fn per_page(&self) -> usize {
        self.spec.per_page()
    }
}

fn rebuild_visible(state: &mut State) {
    let query = state.filter.trim();

    if query.is_empty() {
        state.visible = state.items.clone();
        state.selected = None;
        return;
    }

    let mut matches: Vec<(u32, ResolvedItem)> = Vec::new();
    for item in &state.items {
        match item {
            ResolvedItem::App(app) => {
                if let Some(score) = score_app(
                    query,
                    &app.display_name,
                    app.pinyin.as_deref(),
                    app.pinyin_initials.as_deref(),
                    &app.pinyin_alternatives,
                ) {
                    matches.push((score, item.clone()));
                }
            }
            ResolvedItem::Missing(missing) => {
                if let Some(score) = score_app(query, &missing.display_name, None, None, &[]) {
                    matches.push((score, item.clone()));
                }
            }
            ResolvedItem::Folder(folder) => {
                if let Some(score) = score_app(
                    query,
                    &folder.slot.name,
                    folder.pinyin.as_deref(),
                    folder.pinyin_initials.as_deref(),
                    &folder.pinyin_alternatives,
                ) {
                    matches.push((score, item.clone()));
                }
                for child in &folder.items {
                    if let ResolvedItem::App(app) = child
                        && let Some(score) = score_app(
                            query,
                            &app.display_name,
                            app.pinyin.as_deref(),
                            app.pinyin_initials.as_deref(),
                            &app.pinyin_alternatives,
                        )
                    {
                        matches.push((score, child.clone()));
                    }
                }
            }
            ResolvedItem::Empty(_) => {}
        }
    }

    matches.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| left.1.display_name().cmp(right.1.display_name()))
    });

    state.visible = matches.into_iter().map(|(_, item)| item).collect();
    state.selected = if state.visible.is_empty() {
        None
    } else {
        Some(0)
    };
}

// ---------------------------------------------------------------------------
// GObject subclass
// ---------------------------------------------------------------------------

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct PodiumGrid {
        pub(super) state: RefCell<State>,
        pub(super) labels: RefCell<HashMap<(String, i32, bool), pango::Layout>>,
        /// Text nodes built from `labels`, replayed every frame. Turning a
        /// Pango layout into a render node costs a glyph extraction pass, so
        /// caching the node keeps page transitions cheap on slow GPUs.
        pub(super) label_nodes: RefCell<HashMap<(String, i32, bool), gsk::RenderNode>>,
        pub(super) ticking: Cell<bool>,
        pub(super) last_size: Cell<(i32, i32)>,
        pub(super) rename_popover: RefCell<Option<gtk::Popover>>,
        pub(super) started: RefCell<Option<Instant>>,
        pub(super) presented: Cell<bool>,
        pub(super) show_started: RefCell<Option<Instant>>,
        pub(super) first_frame_logged: Cell<bool>,
    }

    impl std::fmt::Debug for PodiumGrid {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.debug_struct("PodiumGrid").finish_non_exhaustive()
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PodiumGrid {
        const NAME: &'static str = "PodiumGrid";
        type Type = super::PodiumGrid;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for PodiumGrid {
        fn constructed(&self) {
            self.parent_constructed();
            let widget = self.obj();
            widget.set_hexpand(true);
            widget.set_vexpand(true);
            widget.set_focusable(true);

            let click = gtk::GestureClick::new();
            click.set_button(gdk::BUTTON_PRIMARY);
            let grid = widget.clone();
            click.connect_pressed(move |_, _, x, y| grid.handle_press(x, y));
            let grid = widget.clone();
            click.connect_released(move |_, _, x, y| grid.handle_click(x, y));
            widget.add_controller(click);

            let secondary = gtk::GestureClick::new();
            secondary.set_button(gdk::BUTTON_SECONDARY);
            let grid = widget.clone();
            secondary.connect_pressed(move |_, _, x, y| grid.handle_secondary_click(x, y));
            widget.add_controller(secondary);

            let drag = gtk::GestureDrag::new();
            drag.set_button(gdk::BUTTON_PRIMARY);
            let grid = widget.clone();
            drag.connect_drag_begin(move |_, x, y| grid.handle_drag_begin(x, y));
            let grid = widget.clone();
            drag.connect_drag_update(move |_, dx, dy| grid.handle_drag_update(dx, dy));
            let grid = widget.clone();
            drag.connect_drag_end(move |_, _, _| grid.handle_drag_end());
            let grid = widget.clone();
            drag.connect_cancel(move |_, _| grid.cancel_drag());
            widget.add_controller(drag);

            let motion = gtk::EventControllerMotion::new();
            let grid = widget.clone();
            motion.connect_motion(move |_, x, y| grid.handle_motion(x, y));
            let grid = widget.clone();
            motion.connect_leave(move |_| grid.clear_hover());
            widget.add_controller(motion);

            if std::env::var_os("PODIUM_FPS").is_some() {
                widget.imp().state.borrow_mut().show_fps = true;
                widget.add_tick_callback(move |widget, clock| {
                    let now = clock.frame_time();
                    let imp = widget.imp();
                    let mut state = imp.state.borrow_mut();
                    let last = state.fps_last_us;
                    state.fps_last_us = now;
                    if last > 0 {
                        let dt = (now - last) as f64 / 1_000_000.0;
                        if dt > 0.0 && dt < 1.0 {
                            let fps = 1.0 / dt;
                            state.fps = if state.fps == 0.0 {
                                fps
                            } else {
                                state.fps * 0.9 + fps * 0.1
                            };
                            state.frame_ms = state.frame_ms * 0.9 + dt * 1000.0 * 0.1;
                        }
                    }
                    drop(state);
                    widget.queue_draw();
                    glib::ControlFlow::Continue
                });
            }

            let scroll =
                gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
            let grid = widget.clone();
            scroll.connect_scroll(move |controller, dx, dy| {
                if grid.handle_scroll(dx, dy, controller.unit()) {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
            widget.add_controller(scroll);
        }
    }

    impl WidgetImpl for PodiumGrid {
        fn measure(&self, _orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            (0, 640, -1, -1)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.obj().draw(snapshot);
        }
    }
}

glib::wrapper! {
    pub struct PodiumGrid(ObjectSubclass<imp::PodiumGrid>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for PodiumGrid {
    fn default() -> Self {
        Self::new()
    }
}

impl PodiumGrid {
    pub fn new() -> Self {
        glib::Object::new()
    }

    /// Replace the data shown by the grid.
    pub fn set_data(
        &self,
        items: Vec<ResolvedItem>,
        entries: HashMap<DesktopId, Arc<AppEntry>>,
        spec: GridSpec,
        icons: Rc<IconCache>,
    ) {
        let mut state = self.imp().state.borrow_mut();
        state.items = items.clone();
        state.main_items = items;
        state.entries = entries;
        state.spec = spec;
        state.main_spec = spec;
        state.icons = Some(icons);
        state.filter.clear();
        state.mode = GridMode::Main;
        state.page = 0;
        state.position = 0.0;
        state.velocity = 0.0;
        state.selected = None;
        state.hovered = None;
        state.drag = None;
        state.scroll_accumulator = 0.0;
        state.scroll_latch = false;
        state.icon_motions.clear();
        rebuild_visible(&mut state);
        drop(state);
        self.queue_draw();
    }

    /// Update the main grid after the layout was edited, keeping the page and
    /// selection where the user left them.
    pub fn set_items(&self, items: Vec<ResolvedItem>) {
        let mut state = self.imp().state.borrow_mut();
        state.main_items = items.clone();
        let open_folder = state.folder_id.as_ref().and_then(|folder_id| {
            items.iter().position(
                |item| matches!(item, ResolvedItem::Folder(folder) if &folder.slot.id == folder_id),
            )
        });
        if let Some(folder_index) = open_folder
            && let Some(ResolvedItem::Folder(folder)) = items.get(folder_index)
        {
            // The open folder may have gained or lost applications.
            state.folder_index = Some(folder_index);
            state.mode = GridMode::Folder {
                title: folder.slot.name.clone(),
            };
            state.items = folder.items.clone();
        } else if !state.mode.is_main() {
            // The folder disappeared (all apps moved out or deleted).
            state.folder_index = None;
            state.folder_id = None;
            state.mode = GridMode::Main;
            state.spec = state.main_spec;
            state.items = items.clone();
            state.page = state.main_page;
        }

        if state.mode.is_main() {
            state.items = items;
        }
        rebuild_visible(&mut state);
        let page_count = state.page_count();
        state.page = state.page.min(page_count.saturating_sub(1));
        let position = state.page as f64;
        if (state.position - position).abs() > 0.001 {
            state.position = position;
            state.velocity = 0.0;
        }
        if let Some(selected) = state.selected {
            state.selected = Some(selected.min(state.visible.len().saturating_sub(1)));
        }
        drop(state);
        self.queue_draw();
    }

    pub fn set_activate_callback(&self, callback: impl Fn(Arc<AppEntry>) + 'static) {
        self.imp().state.borrow_mut().on_activate = Some(Rc::new(callback));
    }

    pub fn set_change_callback(&self, callback: impl Fn(GridChange) + 'static) {
        self.imp().state.borrow_mut().on_change = Some(Rc::new(callback));
    }

    /// The already-blurred wallpaper texture, used by the folder glass panel.
    pub fn set_wallpaper(&self, texture: Option<gdk::Texture>) {
        self.imp().state.borrow_mut().wallpaper = texture;
        self.queue_draw();
    }

    /// Number of pages at the current window size.
    pub fn warm_page_count(&self) -> usize {
        self.imp().state.borrow().page_count()
    }

    /// Render one page offscreen so its icon textures, glyphs and pipelines are
    /// uploaded before the page is shown. Used by the idle warm-up that runs
    /// while the overlay is hidden; returns the time the render took, or `None`
    /// when there is nothing to draw yet.
    pub fn warm_page(&self, page: usize, width: f64, height: f64) -> Option<Duration> {
        let started = Instant::now();
        if width <= 1.0 || height <= 1.0 {
            return None;
        }
        let renderer = self.native().and_then(|native| native.renderer())?;
        let state = self.imp().state.borrow();
        let icons = state.icons.as_ref()?;
        if page >= state.page_count() {
            return None;
        }
        let metrics = metrics(width, height, state.spec);
        let display = state.visible.clone();
        let snapshot = gtk::Snapshot::new();
        self.draw_page(&snapshot, &state, icons, &metrics, &display, page);
        let node = snapshot.to_node()?;
        drop(state);

        let viewport = graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
        let texture = renderer.render_texture(&node, Some(&viewport));
        if texture.width() <= 0 || texture.height() <= 0 {
            return None;
        }
        drop(texture);
        Some(started.elapsed())
    }

    /// True when the click is on the folder title in the open folder.
    fn title_hit(&self, state: &State, x: f64, y: f64) -> bool {
        let GridMode::Folder { title } = &state.mode else {
            return false;
        };
        let width = f64::from(self.width());
        let height = f64::from(self.height());
        let panel = panel_rect(width, height);
        let layout = self.title_layout(title);
        let (text_width, _) = layout.pixel_size();
        let center = panel.x + panel.w / 2.0;
        let rect = Rect {
            x: center - f64::from(text_width) / 2.0 - 16.0,
            y: panel.y + 12.0,
            w: f64::from(text_width) + 32.0,
            h: 34.0,
        };
        rect.contains(x, y)
    }

    fn rename_current_folder(&self) {
        let state = self.imp().state.borrow();
        let GridMode::Folder { title } = &state.mode else {
            return;
        };
        let Some(index) = state.folder_index else {
            return;
        };
        let title = title.clone();
        drop(state);
        self.start_folder_rename(index, &title);
    }

    /// Start the inline editor for a folder that is already open.
    pub fn start_folder_rename(&self, folder_index: usize, name: &str) {
        self.close_rename_editor();
        {
            let mut state = self.imp().state.borrow_mut();
            if !state.mode.is_main() && state.folder_index == Some(folder_index) {
                state.renaming_folder = Some(folder_index);
            } else {
                return;
            }
        }
        self.queue_draw();

        let popover = gtk::Popover::new();
        popover.add_css_class("rename-popover");
        popover.set_parent(self);
        popover.set_has_arrow(false);
        popover.set_position(gtk::PositionType::Bottom);
        popover.set_autohide(true);

        let entry = gtk::Entry::new();
        entry.add_css_class("podium-rename");
        entry.set_text(name);
        entry.set_width_request(320);
        popover.set_child(Some(&entry));

        let width = f64::from(self.width());
        let height = f64::from(self.height());
        let panel = panel_rect(width, height);
        popover.set_pointing_to(Some(&gdk::Rectangle::new(
            (panel.x + panel.w / 2.0 - 160.0) as i32,
            (panel.y + 22.0) as i32,
            320,
            1,
        )));

        *self.imp().rename_popover.borrow_mut() = Some(popover.clone());
        let done = Rc::new(Cell::new(false));
        let cancelled = Rc::new(Cell::new(false));

        {
            let grid = self.clone();
            let popover = popover.clone();
            let entry = entry.clone();
            let entry_for_activate = entry.clone();
            let done = done.clone();
            entry.connect_activate(move |_| {
                if done.replace(true) {
                    return;
                }
                grid.commit_folder_rename(folder_index, entry_for_activate.text().as_str());
                popover.popdown();
            });
        }

        {
            let key = gtk::EventControllerKey::new();
            let popover = popover.clone();
            let done = done.clone();
            let cancelled = cancelled.clone();
            key.connect_key_pressed(move |_, key, _, _| {
                if key == gdk::Key::Escape {
                    if !done.replace(true) {
                        cancelled.set(true);
                    }
                    popover.popdown();
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
            entry.add_controller(key);
        }

        {
            let grid = self.clone();
            let entry = entry.clone();
            let done = done.clone();
            let cancelled = cancelled.clone();
            popover.connect_closed(move |popover| {
                popover.unparent();
                grid.imp().rename_popover.borrow_mut().take();
                grid.imp().state.borrow_mut().renaming_folder = None;
                grid.queue_draw();
                if !done.replace(true) && !cancelled.get() {
                    grid.commit_folder_rename(folder_index, entry.text().as_str());
                }
            });
        }

        popover.popup();
        entry.grab_focus();
        entry.select_region(0, -1);
    }

    fn commit_folder_rename(&self, folder_index: usize, text: &str) {
        let name = text.trim();
        if name.is_empty() {
            return;
        }
        let callback = self.imp().state.borrow().on_rename.clone();
        if let Some(callback) = callback {
            callback(folder_index, name.to_owned());
        }
    }

    fn close_rename_editor(&self) {
        if let Some(popover) = self.imp().rename_popover.borrow_mut().take() {
            popover.popdown();
            popover.unparent();
        }
    }

    /// Open a folder from the context menu and start the inline editor once
    /// the zoom animation has finished.
    pub fn schedule_rename_after_open(&self, folder_index: usize) {
        let grid = self.clone();
        let delay =
            Duration::from_millis(self.imp().state.borrow().settings.animation.folder_zoom_ms + 30);
        glib::timeout_add_local_once(delay, move || {
            let state = grid.imp().state.borrow();
            let GridMode::Folder { title } = &state.mode else {
                return;
            };
            let title = title.clone();
            drop(state);
            grid.start_folder_rename(folder_index, &title);
        });
    }

    pub fn set_started(&self, started: Instant) {
        self.imp().started.replace(Some(started));
    }

    pub fn mark_presented(&self, show_started: Instant) {
        self.imp().presented.set(true);
        self.imp().show_started.replace(Some(show_started));
        // Report the first frame of every show, not only the first one: the
        // show-to-first-frame latency is what a warm-up is meant to remove.
        self.imp().first_frame_logged.set(false);
    }

    pub fn set_messages(&self, messages: Messages) {
        self.imp().state.borrow_mut().messages = messages;
    }

    pub fn set_settings(&self, settings: Settings) {
        self.imp().state.borrow_mut().settings = settings;
        self.queue_draw();
    }

    /// Called when the user clicks empty space in the main grid.
    pub fn set_dismiss_callback(&self, callback: impl Fn() + 'static) {
        self.imp().state.borrow_mut().on_dismiss = Some(Rc::new(callback));
    }

    /// Called when the user asks to rename a folder (index, current name).
    pub fn set_rename_callback(&self, callback: impl Fn(usize, String) + 'static) {
        self.imp().state.borrow_mut().on_rename = Some(Rc::new(callback));
    }

    /// Apply a search query. An empty query restores the saved layout.
    pub fn set_filter(&self, query: &str) {
        {
            let state = self.imp().state.borrow();
            if state.filter == query || !state.mode.is_main() {
                return;
            }
        }
        {
            let mut state = self.imp().state.borrow_mut();
            state.filter = query.to_owned();
            rebuild_visible(&mut state);
            state.page = 0;
            state.position = 0.0;
            state.velocity = 0.0;
            state.hovered = None;
            state.drag = None;
            state.scroll_accumulator = 0.0;
            state.scroll_latch = false;
            state.icon_motions.clear();
        }
        self.queue_draw();
    }

    pub fn is_folder_open(&self) -> bool {
        !self.imp().state.borrow().mode.is_main()
    }

    /// Escape handling helper: closes an open folder and reports whether it
    /// did, so the caller can hide the window otherwise.
    pub fn escape(&self) -> bool {
        if self.imp().state.borrow().mode.is_main() {
            return false;
        }
        self.close_folder();
        true
    }

    pub fn close_folder(&self) {
        let width = f64::from(self.width());
        let height = f64::from(self.height());
        let mut state = self.imp().state.borrow_mut();
        if state.mode.is_main() {
            return;
        }
        if state.folder_anim.as_ref().is_some_and(|anim| !anim.opening) {
            return;
        }
        let tile = state
            .folder_index
            .map(|index| folder_tile_rect(&state, width, height, index))
            .unwrap_or_else(|| panel_rect(width, height));
        state.drag = None;
        state.icon_motions.clear();
        state.folder_anim = Some(FolderAnim {
            opening: false,
            started: Instant::now(),
            tile,
        });
        drop(state);
        self.ensure_tick();
        self.queue_draw();
    }

    /// Close the folder immediately, without the zoom-out animation.
    pub fn close_folder_immediate(&self) {
        let mut state = self.imp().state.borrow_mut();
        if state.mode.is_main() {
            return;
        }
        state.folder_anim = None;
        finish_folder_close(&mut state);
        drop(state);
        self.queue_draw();
    }

    /// Jump to the page containing an application id, if it is visible.
    pub fn jump_to_app(&self, id: &DesktopId) {
        let mut state = self.imp().state.borrow_mut();
        let Some(index) = state
            .visible
            .iter()
            .position(|item| item.app().is_some_and(|app| &app.entry.id == id))
        else {
            return;
        };
        let per_page = state.per_page().max(1);
        let page = (index / per_page).min(state.page_count().saturating_sub(1));
        state.page = page;
        state.position = page as f64;
        state.velocity = 0.0;
        state.edge_bounce = None;
        state.icon_motions.clear();
        drop(state);
        self.queue_draw();
    }

    pub fn open_folder(&self, folder: &ResolvedFolder, index: usize) {
        // Search results have their own order; always locate the folder in the
        // main layout by its stable id so later operations use the right slot.
        let index = self.main_folder_index(&folder.slot.id).unwrap_or(index);
        self.imp().state.borrow_mut().icon_motions.clear();
        let mut state = self.imp().state.borrow_mut();
        if !state.mode.is_main() {
            return;
        }
        state.main_page = state.page;
        state.folder_index = Some(index);
        state.folder_id = Some(folder.slot.id.clone());
        state.mode = GridMode::Folder {
            title: folder.slot.name.clone(),
        };
        state.spec = FOLDER_SPEC;
        state.items = folder.items.clone();
        state.filter.clear();
        state.page = 0;
        state.position = 0.0;
        state.velocity = 0.0;
        state.selected = None;
        state.hovered = None;
        state.drag = None;
        rebuild_visible(&mut state);
        let width = f64::from(self.width());
        let height = f64::from(self.height());
        let tile = folder_tile_rect(&state, width, height, index);
        state.folder_anim = Some(FolderAnim {
            opening: true,
            started: Instant::now(),
            tile,
        });
        drop(state);
        self.ensure_tick();
        self.queue_draw();
    }

    pub fn page_count(&self) -> usize {
        self.imp().state.borrow().page_count()
    }

    pub fn current_page(&self) -> usize {
        self.imp().state.borrow().page
    }

    pub fn next_page(&self) {
        let current = self.imp().state.borrow().page;
        self.request_page(current + 1);
    }

    pub fn previous_page(&self) {
        let current = self.imp().state.borrow().page;
        self.request_page(current.saturating_sub(1));
    }

    /// Move the keyboard selection. Returns false when there is nothing to
    /// select (for example while the search has no results).
    pub fn move_selection(&self, dx: i32, dy: i32) -> bool {
        let mut state = self.imp().state.borrow_mut();
        let count = state.visible.len();
        if count == 0 {
            return false;
        }

        let columns = state.spec.columns.max(1) as i32;
        let per_page = state.per_page();
        let current = state.selected.unwrap_or(0) as i32;
        let mut next = current;
        if dx != 0 {
            next += dx;
        }
        if dy != 0 {
            next += dy * columns;
        }
        let next = next.clamp(0, count as i32 - 1) as usize;

        state.selected = Some(next);
        let page = (next / per_page).min(state.page_count().saturating_sub(1));
        let page_changed = page != state.page;
        if page_changed {
            state.page = page;
        }
        drop(state);

        if page_changed {
            self.ensure_tick();
        }
        self.queue_draw();
        true
    }

    /// Launch the selected application, or open the selected folder.
    pub fn activate_selected(&self) -> bool {
        let (item, index, callback) = {
            let state = self.imp().state.borrow();
            let index = match state.selected {
                Some(index) => Some(index),
                None if !state.visible.is_empty() => Some(0),
                None => None,
            };
            let Some(index) = index else {
                return false;
            };
            let Some(item) = state.visible.get(index).cloned() else {
                return false;
            };
            (item, index, state.on_activate.clone())
        };
        self.activate_item(&item, index, callback.as_ref())
    }

    fn activate_item(
        &self,
        item: &ResolvedItem,
        index: usize,
        callback: Option<&Rc<dyn Fn(Arc<AppEntry>)>>,
    ) -> bool {
        match item {
            ResolvedItem::App(app) => {
                if let Some(callback) = callback {
                    callback(app.entry.clone());
                    true
                } else {
                    false
                }
            }
            ResolvedItem::Folder(folder) => {
                self.open_folder(folder, index);
                true
            }
            _ => false,
        }
    }

    fn request_page(&self, page: usize) {
        let mut state = self.imp().state.borrow_mut();
        let page = page.min(state.page_count().saturating_sub(1));
        if page == state.page && (state.position - page as f64).abs() < 0.001 {
            return;
        }
        state.page = page;
        state.edge_bounce = None;
        state.icon_motions.clear();
        drop(state);
        self.ensure_tick();
    }

    fn ensure_tick(&self) {
        if self.imp().ticking.get() {
            return;
        }
        self.imp().ticking.set(true);
        // The previous animation may have stopped a long time ago; without the
        // reset the first frame would integrate a clamped 50 ms step and jump
        // a large part of the distance at once.
        self.imp().state.borrow_mut().last_frame_us = 0;

        let grid = self.clone();
        self.add_tick_callback(move |_, clock| {
            let now = clock.frame_time();
            let imp = grid.imp();
            let mut state = imp.state.borrow_mut();
            let last = state.last_frame_us;
            state.last_frame_us = now;
            let dt = if last == 0 {
                1.0 / 120.0
            } else {
                ((now - last) as f64 / 1_000_000.0).clamp(0.001, 0.05)
            };
            let bounce_active = step_edge_bounce(&mut state, Instant::now());
            let convergence = state.settings.animation.page_convergence;
            let page_done = if bounce_active {
                true
            } else {
                step_page_animation(&mut state, dt, f64::from(grid.width()), convergence)
            };
            let icon_duration = Duration::from_millis(state.settings.animation.icon_slide_ms);
            let icons_active = step_icon_motions(
                &mut state,
                f64::from(grid.width()),
                f64::from(grid.height()),
                Instant::now(),
                icon_duration,
            );
            let folder_done = step_folder_animation(&mut state);
            let dragging = state.drag.is_some();
            let done = page_done && !icons_active && !dragging && folder_done && !bounce_active;
            drop(state);

            grid.queue_draw();
            if done {
                imp.ticking.set(false);
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }

    // -----------------------------------------------------------------------
    // Pointer handling
    // -----------------------------------------------------------------------

    fn handle_press(&self, x: f64, y: f64) {
        let mut state = self.imp().state.borrow_mut();
        state.suppress_click = false;
        if state.mode.is_main() {
            let width = f64::from(self.width());
            if width <= 1.0 {
                return;
            }
            let metrics = metrics(width, f64::from(self.height()), state.spec);
            state.hovered = hit_test(&metrics, state.spec, x, y)
                .map(|offset| state.page * state.per_page() + offset)
                .filter(|index| *index < state.visible.len());
        }
    }

    /// Which page indicator dot is under the pointer, if any.
    fn dot_page_at(&self, state: &State, x: f64, y: f64) -> Option<usize> {
        let page_count = state.page_count();
        if page_count <= 1 {
            return None;
        }
        let width = f64::from(self.width());
        let height = f64::from(self.height());
        if width <= 1.0 || height <= 1.0 {
            return None;
        }

        let (center_x, center_y) = if state.mode.is_main() {
            (width / 2.0, height - 34.0)
        } else {
            let panel = panel_rect(width, height);
            (panel.x + panel.w / 2.0, panel.y + panel.h - 26.0)
        };
        if (y - center_y).abs() > 14.0 {
            return None;
        }

        let spacing = 18.0;
        let total = (page_count - 1) as f64 * spacing;
        let start = center_x - total / 2.0;
        let index = ((x - start) / spacing).round();
        if index < -0.5 || index > (page_count - 1) as f64 + 0.5 {
            return None;
        }
        Some(index.clamp(0.0, (page_count - 1) as f64) as usize)
    }

    /// Which visible item is under the pointer, in either grid or folder mode.
    fn item_at(&self, state: &State, x: f64, y: f64) -> Option<usize> {
        let width = f64::from(self.width());
        let height = f64::from(self.height());
        if width <= 1.0 || height <= 1.0 {
            return None;
        }
        if state.mode.is_main() {
            let metrics = metrics(width, height, state.spec);
            let page = (state.position + x / width).floor().max(0.0) as usize;
            let local_x = x - (page as f64 - state.position) * width;
            hit_test(&metrics, state.spec, local_x, y)
                .map(|offset| page * state.per_page() + offset)
                .filter(|index| *index < state.visible.len())
        } else {
            let panel = panel_rect(width, height);
            let metrics = folder_metrics(&panel);
            if !panel.contains(x, y) {
                return None;
            }
            hit_test(&metrics, state.spec, x, y)
                .map(|offset| state.page * state.per_page() + offset)
                .filter(|index| *index < state.visible.len())
        }
    }

    fn handle_click(&self, x: f64, y: f64) {
        let (item, index, callback) = {
            let mut state = self.imp().state.borrow_mut();
            // A release right after a drag must not activate the icon. The
            // time window also covers compositors that deliver the click
            // release after the drag gesture ends.
            let recent_drag = state
                .last_drag_end
                .is_some_and(|at| at.elapsed() < Duration::from_millis(200));
            if state.suppress_click || recent_drag {
                state.suppress_click = false;
                return;
            }

            if state.folder_anim.is_some() {
                return;
            }

            let width = f64::from(self.width());
            let height = f64::from(self.height());
            if width <= 1.0 || height <= 1.0 {
                return;
            }

            if !state.mode.is_main() {
                let panel = panel_rect(width, height);
                if !panel.contains(x, y) {
                    drop(state);
                    self.close_folder();
                    return;
                }
            }

            if state.renaming_folder.is_some() {
                return;
            }

            if !state.mode.is_main() && self.title_hit(&state, x, y) {
                drop(state);
                self.rename_current_folder();
                return;
            }

            if let Some(page) = self.dot_page_at(&state, x, y) {
                drop(state);
                self.request_page(page);
                return;
            }

            let Some(index) = self.item_at(&state, x, y) else {
                if state.mode.is_main() {
                    let dismiss = state.on_dismiss.clone();
                    drop(state);
                    if let Some(dismiss) = dismiss {
                        dismiss();
                    }
                }
                return;
            };
            let Some(item) = state.visible.get(index).cloned() else {
                return;
            };
            (item, index, state.on_activate.clone())
        };

        if self.begin_activation() {
            self.activate_item(&item, index, callback.as_ref());
        }
    }

    fn handle_secondary_click(&self, x: f64, y: f64) {
        enum Target {
            Folder(usize, ResolvedFolder),
            App(usize, Arc<AppEntry>),
        }

        let target = {
            let state = self.imp().state.borrow();
            if !state.mode.is_main() {
                return;
            }
            let Some(index) = self.item_at(&state, x, y) else {
                return;
            };
            match state.visible.get(index) {
                Some(ResolvedItem::Folder(folder)) => Target::Folder(index, folder.clone()),
                Some(ResolvedItem::App(app)) => Target::App(index, app.entry.clone()),
                _ => return,
            }
        };

        match target {
            Target::Folder(index, folder) => {
                self.show_folder_menu(index, &folder, x, y);
            }
            Target::App(_index, app) => {
                self.show_app_menu(app, x, y);
            }
        }
    }

    fn menu_popover(&self, x: f64, y: f64) -> (gtk::Popover, gtk::Box) {
        if let Some(previous) = self.imp().state.borrow_mut().context_menu.take() {
            previous.unparent();
        }

        let popover = gtk::Popover::new();
        popover.set_parent(self);
        // No arrow: the menu is a compact dark panel; this also avoids the
        // arrow sharing the user theme's black border and shadow.
        popover.set_has_arrow(false);
        popover.set_position(gtk::PositionType::Bottom);

        let menu = gtk::Box::new(gtk::Orientation::Vertical, 2);
        menu.set_margin_top(6);
        menu.set_margin_bottom(6);
        menu.set_margin_start(6);
        menu.set_margin_end(6);

        popover.set_child(Some(&menu));
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));

        {
            let grid = self.clone();
            popover.connect_closed(move |popover| {
                popover.unparent();
                grid.imp().state.borrow_mut().context_menu = None;
            });
        }

        self.imp().state.borrow_mut().context_menu = Some(popover.clone());
        (popover, menu)
    }

    fn show_app_menu(&self, app: Arc<AppEntry>, x: f64, y: f64) {
        let messages = self.imp().state.borrow().messages;
        let (popover, menu) = self.menu_popover(x, y);

        let open = menu_button(messages.open());
        {
            let grid = self.clone();
            let popover = popover.clone();
            let app = app.clone();
            open.connect_clicked(move |_| {
                popover.popdown();
                let callback = grid.imp().state.borrow().on_activate.clone();
                if let Some(callback) = callback {
                    callback(app.clone());
                }
            });
        }
        menu.append(&open);

        let show = menu_button(messages.show_in_files());
        {
            let popover = popover.clone();
            let app = app.clone();
            show.connect_clicked(move |_| {
                popover.popdown();
                if let Some(parent) = app.source.parent() {
                    let uri = gtk::gio::File::for_path(parent).uri();
                    if let Err(error) = gtk::gio::AppInfo::launch_default_for_uri(
                        uri.as_str(),
                        None::<&gtk::gio::AppLaunchContext>,
                    ) {
                        eprintln!("podium: cannot open {}: {error}", parent.display());
                    }
                }
            });
        }
        menu.append(&show);

        let copy = menu_button(messages.copy_command());
        {
            let popover = popover.clone();
            let command = shell_join(&app.exec_args);
            copy.connect_clicked(move |_| {
                popover.popdown();
                if let Some(display) = gdk::Display::default() {
                    display.clipboard().set_text(&command);
                }
            });
        }
        menu.append(&copy);

        if let Some(dock) = crate::dock::Dock::detect() {
            menu.append(&separator());
            let pinned = dock.is_pinned(app.id.as_str());
            let pin = menu_button(if pinned {
                messages.already_in_dock()
            } else {
                messages.keep_in_dock()
            });
            pin.set_sensitive(!pinned);
            {
                let popover = popover.clone();
                pin.connect_clicked(move |_| {
                    popover.popdown();
                    match dock.pin(app.id.as_str()) {
                        Ok(()) => debug_log(&format!("pinned {} to the Pantheon dock", app.id)),
                        Err(error) => eprintln!("podium: failed to pin to the dock: {error}"),
                    }
                });
            }
            menu.append(&pin);
        }

        popover.popup();
    }

    fn main_folder_index(&self, folder_id: &str) -> Option<usize> {
        let state = self.imp().state.borrow();
        state.main_items.iter().position(
            |item| matches!(item, ResolvedItem::Folder(folder) if folder.slot.id == folder_id),
        )
    }

    fn show_folder_menu(&self, index: usize, folder: &ResolvedFolder, x: f64, y: f64) {
        let index = self.main_folder_index(&folder.slot.id).unwrap_or(index);
        let (popover, menu) = self.menu_popover(x, y);
        let messages = self.imp().state.borrow().messages;
        let open = menu_button(messages.open());
        let rename = menu_button(messages.rename());
        let remove = menu_button(messages.dissolve_folder());

        {
            let grid = self.clone();
            let popover = popover.clone();
            let folder = folder.clone();
            open.connect_clicked(move |_| {
                popover.popdown();
                grid.open_folder(&folder, index);
            });
        }
        {
            let grid = self.clone();
            let popover = popover.clone();
            let folder = folder.clone();
            rename.connect_clicked(move |_| {
                popover.popdown();
                grid.open_folder(&folder, index);
                grid.schedule_rename_after_open(index);
            });
        }
        {
            let grid = self.clone();
            let popover = popover.clone();
            remove.connect_clicked(move |_| {
                popover.popdown();
                let callback = grid.imp().state.borrow().on_change.clone();
                if let Some(callback) = callback {
                    callback(GridChange::RemoveFolder {
                        folder_index: index,
                    });
                }
            });
        }

        menu.append(&open);
        menu.append(&rename);
        menu.append(&separator());
        menu.append(&remove);
        popover.popup();
    }

    fn handle_motion(&self, x: f64, y: f64) {
        if let Some(mut drag) = self.take_drag() {
            drag.current = (x, y);
            let threshold = self.imp().state.borrow().settings.drag.move_threshold;
            mark_drag_moved(&mut drag, threshold);
            if drag.moved {
                self.update_drag_target(&mut drag);
            }
            self.imp().state.borrow_mut().drag = Some(drag);
            self.queue_draw();
            self.maybe_exit_folder_drag();
            return;
        }

        let mut state = self.imp().state.borrow_mut();
        let hovered = self.item_at(&state, x, y);

        if hovered != state.hovered {
            state.hovered = hovered;
            drop(state);
            self.queue_draw();
        }
    }

    fn clear_hover(&self) {
        let mut state = self.imp().state.borrow_mut();
        state.hovered = None;
        drop(state);
        self.queue_draw();
    }

    fn handle_scroll(&self, dx: f64, dy: f64, unit: gdk::ScrollUnit) -> bool {
        let delta = if dx.abs() > dy.abs() { dx } else { dy };
        if delta.abs() < f64::EPSILON {
            return false;
        }
        if self.imp().state.borrow().drag.is_some() {
            return false;
        }

        match unit {
            gdk::ScrollUnit::Wheel => self.handle_wheel_scroll(delta),
            _ => self.handle_surface_scroll(delta),
        }
    }

    /// Touchpads: move the page with the fingers, snap on release.
    fn handle_surface_scroll(&self, delta: f64) -> bool {
        let mut state = self.imp().state.borrow_mut();
        state.scroll_generation = state.scroll_generation.wrapping_add(1);
        let generation = state.scroll_generation;

        if !state.following {
            state.following = true;
            state.follow_start_page = state.page;
            state.position = state.page as f64;
            state.velocity = 0.0;
            state.scroll_velocity = 0.0;
            state.scroll_latch = false;
        }

        state.edge_bounce = None;
        let page_delta = delta / state.settings.scroll.units_per_page;
        state.scroll_velocity = state.scroll_velocity * 0.65 + page_delta * 0.35;

        // At most one page away from where the gesture started, so a single
        // swipe can peek at the neighbour but never skip a page. At the very
        // first/last page the position may go slightly past the edge with
        // resistance, which reads as "it won't move any further".
        let last_page = state.page_count().saturating_sub(1) as f64;
        let overshoot = state.settings.edge.overshoot;
        let minimum = if state.follow_start_page == 0 {
            -overshoot
        } else {
            (state.follow_start_page as f64 - 1.0).max(0.0)
        };
        let maximum = if state.follow_start_page == state.page_count().saturating_sub(1) {
            last_page + overshoot
        } else {
            (state.follow_start_page as f64 + 1.0).min(last_page)
        };
        state.position = edge_resisted(
            state.position,
            page_delta,
            last_page,
            minimum,
            maximum,
            state.settings.edge.resistance,
        );
        drop(state);

        self.schedule_scroll_finalize(generation);
        self.queue_draw();
        true
    }

    /// Mouse wheels have no gesture phases: one notch, one page.
    fn handle_wheel_scroll(&self, delta: f64) -> bool {
        let mut state = self.imp().state.borrow_mut();
        state.scroll_generation = state.scroll_generation.wrapping_add(1);
        let generation = state.scroll_generation;

        let mut changed = false;
        if !state.scroll_latch {
            state.scroll_latch = true;
            let direction = if delta > 0.0 { 1 } else { -1 };
            let page_count = state.page_count();
            let next = (state.page as i64 + direction).clamp(0, page_count as i64 - 1) as usize;
            if next != state.page {
                state.page = next;
                changed = true;
            } else {
                state.edge_bounce = Some(EdgeBounce {
                    direction: direction as f64,
                    started: Instant::now(),
                });
                changed = true;
            }
        }
        drop(state);

        if changed {
            self.ensure_tick();
        }
        self.schedule_scroll_finalize(generation);
        changed
    }

    fn schedule_scroll_finalize(&self, generation: u64) {
        let grid = self.clone();
        glib::timeout_add_local_once(SCROLL_IDLE_RESET, move || {
            let mut state = grid.imp().state.borrow_mut();
            if state.scroll_generation != generation {
                return;
            }
            state.scroll_latch = false;
            if !state.following {
                return;
            }
            state.following = false;

            let start = state.follow_start_page;
            let page_count = state.page_count();
            let displacement = state.position - start as f64;
            let velocity = state.scroll_velocity;
            let flip = displacement.abs() >= state.settings.scroll.snap_threshold
                || velocity.abs() >= state.settings.scroll.flick_velocity;

            state.page = if flip {
                let direction = if displacement.abs() > f64::EPSILON {
                    displacement.signum()
                } else {
                    velocity.signum()
                };
                (start as i64 + direction as i64).clamp(0, page_count as i64 - 1) as usize
            } else {
                start.min(page_count.saturating_sub(1))
            };
            state.velocity = 0.0;
            state.scroll_velocity = 0.0;
            drop(state);

            grid.ensure_tick();
            grid.queue_draw();
        });
    }

    // -----------------------------------------------------------------------
    // Drag and drop
    // -----------------------------------------------------------------------

    fn handle_drag_begin(&self, x: f64, y: f64) {
        let width = f64::from(self.width());
        if width <= 1.0 {
            return;
        }
        let mut state = self.imp().state.borrow_mut();
        if state.drag.is_some() || state.folder_anim.is_some() {
            return;
        }
        if state.mode.is_main() && !state.filter.trim().is_empty() {
            return;
        }
        let Some(index) = self.item_at(&state, x, y) else {
            return;
        };
        let Some(item) = state.visible.get(index).cloned() else {
            return;
        };
        if matches!(item, ResolvedItem::Empty(_) | ResolvedItem::Missing(_)) {
            return;
        }

        let mode = if state.mode.is_main() {
            DragMode::Main
        } else {
            let Some(folder_index) = state.folder_index else {
                return;
            };
            DragMode::Folder { folder_index }
        };

        state.suppress_click = true;
        state.drag_generation = state.drag_generation.wrapping_add(1);
        state.drag = Some(Drag {
            mode,
            index,
            item,
            start: (x, y),
            current: (x, y),
            target: None,
            merge: None,
            pending: None,
            moved: false,
            flip_side: None,
            flip_since: None,
        });
        drop(state);
        debug_log(&format!("drag begin index={index} at ({x:.0}, {y:.0})"));
        self.ensure_tick();
        self.queue_draw();
    }

    fn handle_drag_update(&self, offset_x: f64, offset_y: f64) {
        let Some(mut drag) = self.take_drag() else {
            return;
        };
        drag.current = (drag.start.0 + offset_x, drag.start.1 + offset_y);
        let threshold = self.imp().state.borrow().settings.drag.move_threshold;
        mark_drag_moved(&mut drag, threshold);
        if drag.moved {
            self.update_drag_target(&mut drag);
        }
        self.imp().state.borrow_mut().drag = Some(drag);
        self.queue_draw();
        self.maybe_exit_folder_drag();
    }

    fn handle_drag_end(&self) {
        let Some(drag) = self.take_drag() else {
            return;
        };
        debug_log(&format!(
            "drag end moved={} merge={:?} target={:?} at ({:.0}, {:.0})",
            drag.moved, drag.merge, drag.target, drag.current.0, drag.current.1
        ));
        {
            let mut state = self.imp().state.borrow_mut();
            state.suppress_click = true;
            state.last_drag_end = Some(Instant::now());
            state.drag_generation = state.drag_generation.wrapping_add(1);
        }
        if !drag.moved {
            // Treat a zero-movement drag as a click. Needed on setups where
            // GtkGestureDrag claims the press and GtkGestureClick never fires.
            let (item, index, callback) = {
                let state = self.imp().state.borrow();
                let Some(index) = self.item_at(&state, drag.start.0, drag.start.1) else {
                    return;
                };
                let Some(item) = state.visible.get(index).cloned() else {
                    return;
                };
                (item, index, state.on_activate.clone())
            };
            if self.begin_activation() {
                debug_log(&format!("drag was a click, activating index={index}"));
                self.activate_item(&item, index, callback.as_ref());
            }
            self.queue_draw();
            return;
        }

        let callback = self.imp().state.borrow().on_change.clone();
        let Some(callback) = callback else {
            return;
        };

        match drag.mode {
            DragMode::Main => {
                if let Some(target) = drag.merge {
                    let target_is_folder = self
                        .imp()
                        .state
                        .borrow()
                        .visible
                        .get(target)
                        .is_some_and(|item| matches!(item, ResolvedItem::Folder(_)));
                    if target_is_folder {
                        callback(GridChange::AddToFolder {
                            folder: target,
                            dragged: drag.index,
                        });
                    } else {
                        callback(GridChange::MakeFolder {
                            target,
                            dragged: drag.index,
                        });
                    }
                } else if let Some(target) = drag.target
                    && target != drag.index
                {
                    callback(GridChange::Move {
                        from: drag.index,
                        to: target,
                    });
                }
            }
            DragMode::Folder { folder_index } => {
                let width = f64::from(self.width());
                let height = f64::from(self.height());
                let panel = panel_rect(width, height);
                if !panel.contains(drag.current.0, drag.current.1) {
                    // Dropped outside the panel: move the app back onto the grid,
                    // at the cell under the pointer when there is one.
                    let to = self.main_index_at(drag.current.0, drag.current.1);
                    callback(GridChange::EjectFromFolder {
                        folder_index,
                        from: drag.index,
                        to,
                    });
                } else if let Some(target) = drag.target.filter(|target| *target != drag.index) {
                    callback(GridChange::ReorderFolder {
                        folder_index,
                        from: drag.index,
                        to: target,
                    });
                }
            }
        }
        self.queue_draw();
    }

    /// Guards against a click and a zero-movement drag both activating.
    fn begin_activation(&self) -> bool {
        let mut state = self.imp().state.borrow_mut();
        if state
            .last_activation
            .is_some_and(|at| at.elapsed() < Duration::from_millis(150))
        {
            return false;
        }
        state.last_activation = Some(Instant::now());
        true
    }

    /// Dragging an app out of the folder panel hands the drag back to the
    /// top-level grid: the app is ejected and keeps following the pointer.
    fn maybe_exit_folder_drag(&self) {
        let (moved, pointer) = {
            let state = self.imp().state.borrow();
            let Some(drag) = state.drag.as_ref() else {
                return;
            };
            if !matches!(drag.mode, DragMode::Folder { .. }) {
                return;
            }
            (drag.moved, drag.current)
        };
        if !moved {
            return;
        }
        let width = f64::from(self.width());
        let height = f64::from(self.height());
        if width <= 1.0 || height <= 1.0 {
            return;
        }
        if panel_rect(width, height).contains(pointer.0, pointer.1) {
            return;
        }

        let to = self.main_index_at(pointer.0, pointer.1);
        let callback = self.imp().state.borrow().on_change.clone();
        let Some(drag) = self.take_drag() else {
            return;
        };
        let DragMode::Folder { folder_index } = drag.mode else {
            self.imp().state.borrow_mut().drag = Some(drag);
            return;
        };
        let Some(callback) = callback else {
            self.imp().state.borrow_mut().drag = Some(drag);
            return;
        };
        callback(GridChange::EjectToRootAndDrag {
            folder_index,
            from: drag.index,
            to,
            at: pointer,
            start: drag.start,
        });
        self.queue_draw();
    }

    /// Continue a drag that came out of a folder, now in the main grid.
    pub fn begin_main_drag_at(&self, index: usize, at: (f64, f64), start: (f64, f64)) {
        let mut state = self.imp().state.borrow_mut();
        state.folder_anim = None;
        state.mode = GridMode::Main;
        state.spec = state.main_spec;
        state.items = state.main_items.clone();
        state.filter.clear();
        state.folder_index = None;
        state.folder_id = None;
        state.icon_motions.clear();
        rebuild_visible(&mut state);
        if index >= state.visible.len() {
            drop(state);
            self.queue_draw();
            return;
        }
        let per_page = state.spec.per_page();
        state.page = (index / per_page).min(state.page_count().saturating_sub(1));
        state.main_page = state.page;
        state.position = state.page as f64;
        state.velocity = 0.0;
        state.selected = None;
        state.hovered = None;
        state.suppress_click = true;
        state.drag_generation = state.drag_generation.wrapping_add(1);
        state.drag = Some(Drag {
            mode: DragMode::Main,
            index,
            item: state.visible[index].clone(),
            start,
            current: at,
            target: None,
            merge: None,
            pending: None,
            moved: true,
            flip_side: None,
            flip_since: None,
        });
        drop(state);
        self.ensure_tick();
        self.queue_draw();
    }

    fn cancel_drag(&self) {
        debug_log("drag cancelled");
        if self.take_drag().is_none() {
            return;
        }
        let mut state = self.imp().state.borrow_mut();
        state.drag_generation = state.drag_generation.wrapping_add(1);
        state.icon_motions.clear();
        drop(state);
        self.queue_draw();
    }

    fn take_drag(&self) -> Option<Drag> {
        self.imp().state.borrow_mut().drag.take()
    }

    fn update_drag_target(&self, drag: &mut Drag) {
        match drag.mode {
            DragMode::Main => self.update_main_drag_target(drag),
            DragMode::Folder { .. } => self.update_folder_drag_target(drag),
        }
    }

    fn update_main_drag_target(&self, drag: &mut Drag) {
        let width = f64::from(self.width());
        let height = f64::from(self.height());
        if width <= 1.0 || height <= 1.0 {
            return;
        }
        let mut state = self.imp().state.borrow_mut();
        let metrics = metrics(width, height, state.spec);
        let page = state.page;
        let per_page = state.per_page();
        let page_start = page * per_page;
        let page_end = (page_start + per_page).min(state.visible.len());
        let item_count = state.visible.len();
        let grid_right = metrics.origin_x
            + f64::from(state.spec.columns) * (metrics.cell_w + metrics.gap_x)
            - metrics.gap_x;

        // A drop inside a cell targets that tile; only the gaps between cells
        // reorder. The tile therefore never dodges the pointer while merging.
        let hit = hit_test(&metrics, state.spec, drag.current.0, drag.current.1)
            .map(|offset| page_start + offset)
            .filter(|index| *index < page_end);
        let hover_index = hit.or_else(|| {
            if drag.current.0 <= metrics.origin_x {
                (page_end > page_start).then_some(page_start)
            } else if drag.current.0 >= grid_right {
                (page_end > page_start).then_some(page_end - 1)
            } else {
                slot_at_clamped(&metrics, state.spec, drag.current.0, drag.current.1)
                    .map(|offset| page_start + offset)
                    .filter(|index| *index < page_end)
            }
        });

        let dragged_is_app = matches!(drag.item, ResolvedItem::App(_));
        let merge = hit.filter(|index| *index != drag.index).filter(|index| {
            dragged_is_app
                && matches!(
                    state.visible.get(*index),
                    Some(ResolvedItem::App(_) | ResolvedItem::Folder(_))
                )
        });

        let candidate = if merge.is_some() {
            None
        } else {
            hover_index.and_then(|index| {
                insertion_index(
                    &metrics,
                    state.spec,
                    index,
                    page_start,
                    drag.index,
                    drag.current.0,
                    item_count,
                )
            })
        };

        let mut schedule = None;
        if merge.is_some() {
            drag.merge = merge;
            drag.target = None;
            drag.pending = None;
            state.drag_generation = state.drag_generation.wrapping_add(1);
        } else {
            drag.merge = None;
            match candidate {
                None => {
                    if drag.target.is_some() || drag.pending.is_some() {
                        drag.target = None;
                        drag.pending = None;
                        state.drag_generation = state.drag_generation.wrapping_add(1);
                    }
                }
                Some(candidate) => {
                    if drag.target == Some(candidate) {
                        drag.pending = None;
                    } else if drag.pending != Some(candidate) {
                        drag.pending = Some(candidate);
                        state.drag_generation = state.drag_generation.wrapping_add(1);
                        schedule = Some(state.drag_generation);
                    }
                }
            }
        }

        // Holding the pointer at the window edge flips one page every
        // DRAG_EDGE_FLIP_INTERVAL, like LaunchNext's auto page flip.
        let side = if drag.current.0 <= DRAG_EDGE_MARGIN {
            Some(-1)
        } else if drag.current.0 >= width - DRAG_EDGE_MARGIN {
            Some(1)
        } else {
            None
        };
        if side != drag.flip_side {
            drag.flip_side = side;
            drag.flip_since = side.map(|_| Instant::now());
        }

        let mut flipped = false;
        let flip_interval = Duration::from_millis(state.settings.drag.edge_flip_ms);
        let flip_due = drag
            .flip_since
            .is_some_and(|since| since.elapsed() >= flip_interval);
        if let (Some(direction), true) = (side, flip_due) {
            let page_count = state.page_count();
            let next =
                (state.page as i64 + i64::from(direction)).clamp(0, page_count as i64 - 1) as usize;
            if next != state.page {
                state.page = next;
                drag.flip_since = Some(Instant::now());
                drag.merge = None;
                drag.pending = None;

                let start = next * per_page;
                let end = (start + per_page).min(item_count);
                drag.target = if direction > 0 {
                    end.checked_sub(1)
                } else {
                    Some(start)
                }
                .filter(|index| *index != drag.index && *index < item_count);
                state.drag_generation = state.drag_generation.wrapping_add(1);
                flipped = true;
                schedule = None;
            }
        }

        drop(state);

        if let Some(generation) = schedule {
            self.schedule_drag_insertion(generation);
        }
        if flipped {
            self.ensure_tick();
            self.queue_draw();
        }
    }

    fn schedule_drag_insertion(&self, generation: u64) {
        let grid = self.clone();
        let delay = Duration::from_millis(self.imp().state.borrow().settings.drag.insert_delay_ms);
        glib::timeout_add_local_once(delay, move || {
            let mut state = grid.imp().state.borrow_mut();
            if state.drag_generation != generation {
                return;
            }
            let Some(drag) = state.drag.as_mut() else {
                return;
            };
            if drag.merge.is_some() {
                return;
            }
            if let Some(pending) = drag.pending.take() {
                drag.target = Some(pending);
            }
            drop(state);
            grid.ensure_tick();
            grid.queue_draw();
        });
    }

    fn update_folder_drag_target(&self, drag: &mut Drag) {
        let width = f64::from(self.width());
        let height = f64::from(self.height());
        if width <= 1.0 || height <= 1.0 {
            return;
        }
        let panel = panel_rect(width, height);
        let mut state = self.imp().state.borrow_mut();
        let metrics = folder_metrics(&panel);
        let page = state.page;
        let per_page = state.per_page();
        let page_start = page * per_page;
        let page_end = (page_start + per_page).min(state.visible.len());
        let item_count = state.visible.len();
        let area_right = metrics.origin_x
            + f64::from(state.spec.columns) * (metrics.cell_w + metrics.gap_x)
            - metrics.gap_x;

        if !panel.contains(drag.current.0, drag.current.1) {
            drag.target = None;
            drag.merge = None;
            drag.flip_side = None;
            drag.flip_since = None;
            return;
        }

        let hover = if drag.current.0 < metrics.origin_x {
            (page_end > page_start).then_some(page_start)
        } else if drag.current.0 > area_right {
            (page_end > page_start).then_some(page_end - 1)
        } else {
            hit_test(&metrics, state.spec, drag.current.0, drag.current.1)
                .map(|offset| page_start + offset)
                .filter(|index| *index < page_end)
        };
        let hover = hover.and_then(|index| {
            insertion_index(
                &metrics,
                state.spec,
                index,
                page_start,
                drag.index,
                drag.current.0,
                item_count,
            )
        });

        // Holding at the panel's inner edge flips the folder page, same as the
        // main grid's edge flip.
        let side = if drag.current.0 < metrics.origin_x {
            Some(-1)
        } else if drag.current.0 > area_right {
            Some(1)
        } else {
            None
        };
        if side != drag.flip_side {
            drag.flip_side = side;
            drag.flip_since = side.map(|_| Instant::now());
        }

        let flip_interval = Duration::from_millis(state.settings.drag.edge_flip_ms);
        let flip_due = drag
            .flip_since
            .is_some_and(|since| since.elapsed() >= flip_interval);
        if let (Some(direction), true) = (side, flip_due) {
            let page_count = state.page_count();
            let next =
                (page as i64 + i64::from(direction)).clamp(0, page_count as i64 - 1) as usize;
            if next != page {
                state.page = next;
                drag.flip_since = Some(Instant::now());
                let start = next * per_page;
                let end = (start + per_page).min(item_count);
                let flip_index = if direction > 0 {
                    end.saturating_sub(1)
                } else {
                    start
                };
                drag.target = insertion_index(
                    &metrics,
                    state.spec,
                    flip_index,
                    start,
                    drag.index,
                    drag.current.0,
                    item_count,
                );
                drag.merge = None;
                drop(state);
                self.ensure_tick();
                self.queue_draw();
                return;
            }
        }

        drag.target = hover;
        drag.merge = None;
        drop(state);
    }

    fn main_index_at(&self, x: f64, y: f64) -> Option<usize> {
        let state = self.imp().state.borrow();
        let width = f64::from(self.width());
        let height = f64::from(self.height());
        if width <= 1.0 || height <= 1.0 {
            return None;
        }
        let metrics = metrics(width, height, state.main_spec);
        slot_at_clamped(&metrics, state.main_spec, x, y)
            .map(|offset| state.main_page * state.main_spec.per_page() + offset)
            .filter(|index| *index < state.main_items.len())
    }

    // -----------------------------------------------------------------------
    // Drawing
    // -----------------------------------------------------------------------

    fn draw(&self, snapshot: &gtk::Snapshot) {
        let width = f64::from(self.width());
        let height = f64::from(self.height());
        if width <= 1.0 || height <= 1.0 {
            return;
        }

        let size = (self.width(), self.height());
        if self.imp().last_size.get() != size {
            self.imp().last_size.set(size);
            if std::env::var_os("PODIUM_DEBUG").is_some() {
                eprintln!("podium: grid size {size:?}");
            }
        }

        let state = self.imp().state.borrow();
        let Some(icons) = state.icons.as_ref() else {
            return;
        };

        snapshot.push_clip(&graphene::Rect::new(0.0, 0.0, width as f32, height as f32));
        if state.mode.is_main() {
            self.draw_main(snapshot, &state, icons, width, height);
        } else {
            self.draw_folder(snapshot, &state, icons, width, height);
        }
        if state.show_fps {
            self.draw_fps(snapshot, &state, width);
        }
        snapshot.pop();
        let icon_count = state.icons.as_ref().map(|icons| icons.len()).unwrap_or(0);
        drop(state);

        if self.imp().presented.get() && !self.imp().first_frame_logged.replace(true) {
            let process_ms = self
                .imp()
                .started
                .borrow()
                .as_ref()
                .map(|started| started.elapsed().as_millis())
                .unwrap_or(0);
            let show_ms = self
                .imp()
                .show_started
                .borrow()
                .as_ref()
                .map(|started| started.elapsed().as_millis())
                .unwrap_or(0);
            debug_log(&format!(
                "first frame: {process_ms} ms (show: {show_ms} ms, {icon_count} icons)"
            ));
        }
    }

    fn draw_main(
        &self,
        snapshot: &gtk::Snapshot,
        state: &State,
        icons: &IconCache,
        width: f64,
        height: f64,
    ) {
        let metrics = metrics(width, height, state.spec);
        let page_count = state.page_count();

        let display = match &state.drag {
            Some(drag) if drag.merge.is_none() => {
                reordered_while_dragging(&state.visible, drag.index, drag.target)
            }
            _ => state.visible.clone(),
        };

        let base = state.position.floor() as i64;
        let idle = (state.position - base as f64).abs() < 0.001;
        let pages = if idle { 1 } else { 2 };
        for offset in 0..pages {
            let page = base + offset;
            if page < 0 || page as usize >= page_count {
                continue;
            }
            let dx = (page as f64 - state.position) * width;
            snapshot.save();
            snapshot.translate(&graphene::Point::new(dx as f32, 0.0));
            self.draw_page(snapshot, state, icons, &metrics, &display, page as usize);
            snapshot.restore();
        }

        self.draw_page_dots(snapshot, state, width, height, page_count);

        if let Some(drag) = state.drag.as_ref().filter(|drag| drag.moved) {
            self.draw_drag(snapshot, state, icons, &metrics, drag);
        }
    }

    fn draw_folder(
        &self,
        snapshot: &gtk::Snapshot,
        state: &State,
        icons: &IconCache,
        width: f64,
        height: f64,
    ) {
        let panel = panel_rect(width, height);

        // Fade the root grid out while the folder zooms in, and back in while
        // it zooms out. With no animation the background stays the wallpaper.
        if let Some(anim) = state.folder_anim.as_ref() {
            let progress = (anim.started.elapsed().as_secs_f64()
                / Duration::from_millis(state.settings.animation.folder_zoom_ms).as_secs_f64())
            .clamp(0.0, 1.0);
            let eased = ease_out_cubic(progress);
            let opacity = if anim.opening { 1.0 - eased } else { eased };
            if opacity > 0.002 {
                snapshot.save();
                snapshot.push_opacity(opacity);
                self.draw_root_grid(snapshot, state, icons, width, height);
                snapshot.pop();
                snapshot.restore();
            }
        }

        let animation = state.folder_anim.as_ref().map(|anim| {
            let progress = (anim.started.elapsed().as_secs_f64()
                / Duration::from_millis(state.settings.animation.folder_zoom_ms).as_secs_f64())
            .clamp(0.0, 1.0);
            let eased = ease_out_cubic(progress);
            if anim.opening {
                (lerp_rect(&anim.tile, &panel, eased), 0.2 + 0.8 * eased)
            } else {
                (lerp_rect(&panel, &anim.tile, eased), 1.0 - 0.8 * eased)
            }
        });

        if let Some((rect, opacity)) = animation {
            snapshot.save();
            snapshot.push_opacity(opacity);
            snapshot.translate(&graphene::Point::new(rect.x as f32, rect.y as f32));
            snapshot.scale(
                (rect.w / panel.w.max(1.0)) as f32,
                (rect.h / panel.h.max(1.0)) as f32,
            );
            snapshot.translate(&graphene::Point::new(-panel.x as f32, -panel.y as f32));
        }

        let border = gdk::RGBA::new(1.0, 1.0, 1.0, 0.10);
        let radius = 28.0;
        let outline = gsk::RoundedRect::from_rect(
            graphene::Rect::new(
                panel.x as f32,
                panel.y as f32,
                panel.w as f32,
                panel.h as f32,
            ),
            radius as f32,
        );

        if let Some(wallpaper) = &state.wallpaper {
            // Frosted glass: the same blurred wallpaper behind a rounded clip,
            // so the panel reads as a sheet of glass over the desktop.
            snapshot.append_outset_shadow(
                &outline,
                &gdk::RGBA::new(0.0, 0.0, 0.0, 0.45),
                0.0,
                10.0,
                0.0,
                28.0,
            );
            snapshot.save();
            snapshot.push_rounded_clip(&outline);
            let texture_width = f64::from(wallpaper.width());
            let texture_height = f64::from(wallpaper.height());
            if texture_width > 0.0 && texture_height > 0.0 {
                let scale = (width / texture_width).max(height / texture_height);
                let dx = (width - texture_width * scale) / 2.0;
                let dy = (height - texture_height * scale) / 2.0;
                snapshot.save();
                snapshot.translate(&graphene::Point::new(dx as f32, dy as f32));
                snapshot.scale(scale as f32, scale as f32);
                snapshot.append_texture(
                    wallpaper,
                    &graphene::Rect::new(0.0, 0.0, texture_width as f32, texture_height as f32),
                );
                snapshot.restore();
            }
            snapshot.pop();
            snapshot.restore();
            draw_rounded_rect(
                snapshot,
                &panel,
                radius,
                (0.09, 0.09, 0.12, 0.42),
                Some((1.0, border)),
            );
        } else {
            draw_rounded_rect(
                snapshot,
                &panel,
                radius,
                (0.13, 0.13, 0.16, 0.96),
                Some((1.0, border)),
            );
        }

        if state.renaming_folder.is_none()
            && let GridMode::Folder { title } = &state.mode
        {
            let layout = self.title_layout(title);
            let (text_width, _) = layout.pixel_size();
            snapshot.save();
            snapshot.translate(&graphene::Point::new(
                (panel.x + (panel.w - f64::from(text_width)) / 2.0) as f32,
                (panel.y + 26.0) as f32,
            ));
            snapshot.append_layout(&layout, &gdk::RGBA::new(1.0, 1.0, 1.0, 0.92));
            snapshot.restore();
        }

        let metrics = folder_metrics(&panel);
        let page_count = state.page_count();
        let display = match state.drag.as_ref() {
            Some(drag) if drag.moved => {
                reordered_while_dragging(&state.visible, drag.index, drag.target)
            }
            _ => state.visible.clone(),
        };
        let base = state.position.floor() as i64;
        snapshot.save();
        snapshot.push_clip(&graphene::Rect::new(
            metrics.origin_x as f32,
            metrics.origin_y as f32,
            (panel.w - 2.0 * (metrics.origin_x - panel.x)) as f32,
            (panel.h - 2.0 * (metrics.origin_y - panel.y) - 20.0) as f32,
        ));
        for offset in 0..2 {
            let page = base + offset;
            if page < 0 || page as usize >= page_count {
                continue;
            }
            let dx = (page as f64 - state.position) * panel.w;
            snapshot.save();
            snapshot.translate(&graphene::Point::new(dx as f32, 0.0));
            self.draw_page(snapshot, state, icons, &metrics, &display, page as usize);
            snapshot.restore();
        }
        snapshot.pop();
        snapshot.restore();

        self.draw_page_dots_in(snapshot, state, &panel, page_count);

        if let Some(drag) = state.drag.as_ref().filter(|drag| drag.moved) {
            self.draw_drag(snapshot, state, icons, &metrics, drag);
        }

        if state.folder_anim.is_some() {
            snapshot.pop();
            snapshot.restore();
        }
    }

    fn draw_root_grid(
        &self,
        snapshot: &gtk::Snapshot,
        state: &State,
        icons: &IconCache,
        width: f64,
        height: f64,
    ) {
        let metrics = metrics(width, height, state.main_spec);
        let per_page = state.main_spec.per_page();
        let start = state.main_page * per_page;
        let end = (start + per_page).min(state.main_items.len());
        for (offset, item) in state.main_items[start..end].iter().enumerate() {
            let rect = cell_rect(&metrics, state.main_spec, offset);
            self.draw_cell(snapshot, item, &rect, &metrics, icons, false, false);
        }
    }

    fn draw_page(
        &self,
        snapshot: &gtk::Snapshot,
        state: &State,
        icons: &IconCache,
        metrics: &Metrics,
        items: &[ResolvedItem],
        page: usize,
    ) {
        let per_page = state.per_page();
        let start = page * per_page;
        let end = (start + per_page).min(items.len());
        if start >= end {
            return;
        }

        let now = Instant::now();
        let motion_duration = Duration::from_millis(state.settings.animation.icon_slide_ms);
        for (offset, item) in items[start..end].iter().enumerate() {
            let index = start + offset;
            let mut rect = cell_rect(metrics, state.spec, offset);
            if let Some(motion) = state.icon_motions.get(&item_key(item)) {
                let (x, y) = motion_position(motion, now, motion_duration);
                rect.x = x;
                rect.y = y;
            }
            let hovered = state.mode.is_main() && state.hovered == Some(index);
            let selected = state.selected == Some(index);
            // The dragged item is drawn under the cursor, so the cell it
            // currently occupies in the reordered list is left empty.
            let hidden = state.drag.as_ref().filter(|drag| drag.moved).map(|drag| {
                if drag.merge.is_some() {
                    drag.index
                } else {
                    drag.target.unwrap_or(drag.index)
                }
            });
            if hidden == Some(index) {
                continue;
            }
            self.draw_cell(snapshot, item, &rect, metrics, icons, hovered, selected);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_cell(
        &self,
        snapshot: &gtk::Snapshot,
        item: &ResolvedItem,
        rect: &Rect,
        metrics: &Metrics,
        icons: &IconCache,
        hovered: bool,
        selected: bool,
    ) {
        let icon_size = metrics.icon;
        let content_height = icon_size + LABEL_SPACING + LABEL_HEIGHT;
        let icon_x = rect.x + (rect.w - icon_size) / 2.0;
        let icon_y = rect.y + (rect.h - content_height) / 2.0;

        if hovered || selected {
            let alpha = if selected { 0.16 } else { 0.08 };
            draw_rounded_rect(
                snapshot,
                &Rect {
                    x: icon_x - 14.0,
                    y: icon_y - 10.0,
                    w: icon_size + 28.0,
                    h: icon_size + 24.0,
                },
                18.0,
                (1.0, 1.0, 1.0, alpha),
                if selected {
                    Some((1.5, gdk::RGBA::new(1.0, 1.0, 1.0, 0.30)))
                } else {
                    None
                },
            );
        }

        let icon_size_i = icon_size.round() as i32;
        match item {
            ResolvedItem::App(app) => {
                if let Some(node) = icons.node(&app.entry.icon, icon_size_i) {
                    self.draw_icon(
                        snapshot,
                        &node,
                        icon_x,
                        icon_y,
                        icon_size,
                        hovered || selected,
                        1.0,
                    );
                }
            }
            ResolvedItem::Missing(_) => {
                if let Some(node) = icons.missing(icon_size_i) {
                    self.draw_icon(snapshot, &node, icon_x, icon_y, icon_size, false, 0.55);
                }
            }
            ResolvedItem::Folder(folder) => {
                self.draw_folder_tile(
                    snapshot,
                    icons,
                    folder,
                    icon_x,
                    icon_y,
                    icon_size,
                    hovered || selected,
                );
            }
            ResolvedItem::Empty(_) => {}
        }

        let name = item.display_name();
        if name.is_empty() {
            return;
        }

        // The layout width is the cell minus 4 pt on each side, exactly like
        // LaunchNext's label frame. Centring the text inside that width (via
        // Pango alignment) keeps it under the icon; do not centre again with
        // pixel_size(), that shifts the label to the right.
        let Some(node) =
            self.label_node(name, rect.w - 8.0, matches!(item, ResolvedItem::Missing(_)))
        else {
            return;
        };
        let x = rect.x + 4.0;
        let y = icon_y + icon_size + LABEL_SPACING;

        snapshot.save();
        snapshot.translate(&graphene::Point::new(x as f32, y as f32));
        snapshot.append_node(&node);
        snapshot.restore();
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_icon(
        &self,
        snapshot: &gtk::Snapshot,
        node: &gsk::RenderNode,
        x: f64,
        y: f64,
        size: f64,
        grow: bool,
        opacity: f64,
    ) {
        snapshot.save();
        let scale: f64 = if grow { 1.05 } else { 1.0 };
        if (scale - 1.0).abs() > f64::EPSILON {
            let center_x = x + size / 2.0;
            let center_y = y + size / 2.0;
            snapshot.translate(&graphene::Point::new(center_x as f32, center_y as f32));
            snapshot.scale(scale as f32, scale as f32);
            snapshot.translate(&graphene::Point::new(-center_x as f32, -center_y as f32));
        }
        snapshot.translate(&graphene::Point::new(x as f32, y as f32));
        if opacity < 1.0 {
            snapshot.push_opacity(opacity);
            snapshot.append_node(node);
            snapshot.pop();
        } else {
            snapshot.append_node(node);
        }
        snapshot.restore();
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_folder_tile(
        &self,
        snapshot: &gtk::Snapshot,
        icons: &IconCache,
        folder: &ResolvedFolder,
        x: f64,
        y: f64,
        size: f64,
        grow: bool,
    ) {
        let scale: f64 = if grow { 1.04 } else { 1.0 };
        let size = size * scale;
        let x = x - (size - size / scale) / 2.0;
        let y = y - (size - size / scale) / 2.0;

        draw_rounded_rect(
            snapshot,
            &Rect {
                x,
                y,
                w: size,
                h: size,
            },
            size * 0.22,
            (1.0, 1.0, 1.0, 0.10),
            Some((1.0, gdk::RGBA::new(1.0, 1.0, 1.0, 0.12))),
        );

        let apps: Vec<_> = folder.apps().take(4).collect();
        let mini = size * 0.34;
        let gap = size * 0.06;
        // Look icons up at the full tile size, not at the mini size: the icon
        // theme has 24 px status variants (for example fcitx) that would
        // otherwise replace the application icons in the preview.
        let lookup = size.round().max(1.0) as i32;
        let mini_scale = (mini / size) as f32;
        let positions = [
            (x + size * 0.14, y + size * 0.14),
            (x + size * 0.52, y + size * 0.14),
            (x + size * 0.14, y + size * 0.52),
            (x + size * 0.52, y + size * 0.52),
        ];
        let _ = gap;
        for (app, (mx, my)) in apps.iter().zip(positions) {
            if let Some(node) = icons.node(&app.entry.icon, lookup) {
                snapshot.save();
                snapshot.translate(&graphene::Point::new(mx as f32, my as f32));
                snapshot.scale(mini_scale, mini_scale);
                snapshot.append_node(&node);
                snapshot.restore();
            }
        }
    }

    fn draw_drag(
        &self,
        snapshot: &gtk::Snapshot,
        state: &State,
        icons: &IconCache,
        metrics: &Metrics,
        drag: &Drag,
    ) {
        // Folder merge hint: outline the icon the drag would merge with.
        if let Some(merge) = drag.merge {
            let page = state.page;
            let offset = merge.saturating_sub(page * state.per_page());
            let rect = cell_rect(metrics, state.spec, offset);
            let icon_size = metrics.icon;
            let icon_x = rect.x + (rect.w - icon_size) / 2.0;
            let content_height = icon_size + LABEL_SPACING + LABEL_HEIGHT;
            let icon_y = rect.y + (rect.h - content_height) / 2.0;
            draw_rounded_rect(
                snapshot,
                &Rect {
                    x: icon_x - 18.0,
                    y: icon_y - 14.0,
                    w: icon_size + 36.0,
                    h: icon_size + 34.0,
                },
                22.0,
                (1.0, 1.0, 1.0, 0.10),
                Some((2.0, gdk::RGBA::new(0.55, 0.72, 1.0, 0.85))),
            );
        }

        let size = metrics.icon * 1.1;
        let x = drag.current.0 - size / 2.0;
        let y = drag.current.1 - size / 2.0;

        let shadow = gsk::RoundedRect::new(
            graphene::Rect::new(x as f32, (y + 6.0) as f32, size as f32, size as f32),
            graphene::Size::new(18.0, 18.0),
            graphene::Size::new(18.0, 18.0),
            graphene::Size::new(18.0, 18.0),
            graphene::Size::new(18.0, 18.0),
        );
        snapshot.append_outset_shadow(
            &shadow,
            &gdk::RGBA::new(0.0, 0.0, 0.0, 0.45),
            0.0,
            6.0,
            0.0,
            18.0,
        );

        match &drag.item {
            ResolvedItem::App(app) => {
                if let Some(node) = icons.node(&app.entry.icon, size.round() as i32) {
                    self.draw_icon(snapshot, &node, x, y, size, false, 1.0);
                }
            }
            ResolvedItem::Folder(folder) => {
                self.draw_folder_tile(snapshot, icons, folder, x, y, size, false);
            }
            _ => {}
        }
    }

    fn label_layout(&self, text: &str, max_width: f64) -> pango::Layout {
        self.cached_layout(text, max_width, false)
    }

    /// Drawable node for an application label: the cached layout converted to
    /// a `GskTextNode` once, then replayed every frame.
    fn label_node(&self, text: &str, max_width: f64, dimmed: bool) -> Option<gsk::RenderNode> {
        let key = (text.to_owned(), max_width.round() as i32, dimmed);
        if let Some(node) = self.imp().label_nodes.borrow().get(&key) {
            return Some(node.clone());
        }

        let layout = self.label_layout(text, max_width);
        let color = if dimmed {
            gdk::RGBA::new(1.0, 1.0, 1.0, 0.42)
        } else {
            gdk::RGBA::new(1.0, 1.0, 1.0, 0.94)
        };
        let snapshot = gtk::Snapshot::new();
        snapshot.append_layout(&layout, &color);
        let node = snapshot.to_node()?;
        self.imp()
            .label_nodes
            .borrow_mut()
            .insert(key, node.clone());
        Some(node)
    }

    fn title_layout(&self, text: &str) -> pango::Layout {
        self.cached_layout(text, -1.0, true)
    }

    fn cached_layout(&self, text: &str, max_width: f64, title: bool) -> pango::Layout {
        let width = max_width.round() as i32;
        let key = (text.to_owned(), width, title);
        if let Some(layout) = self.imp().labels.borrow().get(&key) {
            return layout.clone();
        }

        let layout = self.create_pango_layout(Some(text));
        layout.set_width(width * pango::SCALE);
        if width < 0 {
            layout.set_ellipsize(pango::EllipsizeMode::None);
        } else {
            layout.set_ellipsize(pango::EllipsizeMode::End);
        }
        layout.set_wrap(if width < 0 {
            pango::WrapMode::Char
        } else {
            pango::WrapMode::WordChar
        });
        // A single line, like LaunchNext (isWrapped = false).
        layout.set_height(-1);
        layout.set_alignment(pango::Alignment::Center);
        layout.set_auto_dir(true);
        let font = pango::FontDescription::from_string(if title { "Sans 15" } else { "Sans 11" });
        layout.set_font_description(Some(&font));

        self.imp().labels.borrow_mut().insert(key, layout.clone());
        layout
    }

    fn draw_page_dots(
        &self,
        snapshot: &gtk::Snapshot,
        state: &State,
        width: f64,
        height: f64,
        page_count: usize,
    ) {
        if page_count <= 1 {
            return;
        }
        self.draw_dots_at(snapshot, state, width / 2.0, height - 34.0, page_count);
    }

    fn draw_page_dots_in(
        &self,
        snapshot: &gtk::Snapshot,
        state: &State,
        panel: &Rect,
        page_count: usize,
    ) {
        if page_count <= 1 {
            return;
        }
        self.draw_dots_at(
            snapshot,
            state,
            panel.x + panel.w / 2.0,
            panel.y + panel.h - 26.0,
            page_count,
        );
    }

    fn draw_dots_at(
        &self,
        snapshot: &gtk::Snapshot,
        state: &State,
        center_x: f64,
        center_y: f64,
        page_count: usize,
    ) {
        let spacing = 18.0;
        let total = (page_count - 1) as f64 * spacing;
        let start_x = center_x - total / 2.0;

        for index in 0..page_count {
            let active = state.position.round() as i64 == index as i64;
            let alpha = if active { 0.92 } else { 0.28 };
            let color = gdk::RGBA::new(1.0, 1.0, 1.0, alpha);
            let builder = gsk::PathBuilder::new();
            builder.add_circle(
                &graphene::Point::new((start_x + index as f64 * spacing) as f32, center_y as f32),
                3.4,
            );
            let path = builder.to_path();
            snapshot.append_fill(&path, gsk::FillRule::Winding, &color);
        }
    }
}

fn menu_button(label: &str) -> gtk::Button {
    let text = gtk::Label::builder()
        .label(label)
        .halign(gtk::Align::Start)
        .build();
    gtk::Button::builder().child(&text).has_frame(false).build()
}

fn separator() -> gtk::Separator {
    gtk::Separator::new(gtk::Orientation::Horizontal)
}

impl PodiumGrid {
    fn draw_fps(&self, snapshot: &gtk::Snapshot, state: &State, width: f64) {
        let text = format!("{:.0} FPS   {:.1} ms", state.fps, state.frame_ms);
        let layout = self.create_pango_layout(Some(&text));
        let font = pango::FontDescription::from_string("Monospace 10");
        layout.set_font_description(Some(&font));
        let (text_width, text_height) = layout.pixel_size();
        let padding = 8.0;
        let rect = Rect {
            x: width - f64::from(text_width) - 2.0 * padding - 24.0,
            y: 20.0,
            w: f64::from(text_width) + 2.0 * padding,
            h: f64::from(text_height) + 2.0 * padding,
        };
        draw_rounded_rect(snapshot, &rect, 8.0, (0.0, 0.0, 0.0, 0.55), None);
        snapshot.save();
        snapshot.translate(&graphene::Point::new(
            (rect.x + padding) as f32,
            (rect.y + padding) as f32,
        ));
        snapshot.append_layout(&layout, &gdk::RGBA::new(1.0, 1.0, 1.0, 0.9));
        snapshot.restore();
    }
}

fn debug_log(message: &str) {
    if std::env::var_os("PODIUM_DEBUG").is_some() {
        eprintln!("podium: {message}");
    }
}

fn edge_resisted(
    position: f64,
    delta: f64,
    last_page: f64,
    minimum: f64,
    maximum: f64,
    resistance: f64,
) -> f64 {
    let at_first = position <= 0.0 && delta < 0.0;
    let at_last = position >= last_page && delta > 0.0;
    let delta = if at_first || at_last {
        delta * resistance
    } else {
        delta
    };
    (position + delta).clamp(minimum, maximum)
}

fn step_edge_bounce(state: &mut State, now: Instant) -> bool {
    let Some(bounce) = state.edge_bounce.as_ref() else {
        return false;
    };
    let duration = Duration::from_millis(state.settings.edge.bounce_ms);
    let progress = now.duration_since(bounce.started).as_secs_f64() / duration.as_secs_f64();
    if progress >= 1.0 {
        state.edge_bounce = None;
        state.position = state.page as f64;
        return false;
    }
    let direction = bounce.direction;
    let edge = state.page as f64;
    let amplitude = state.settings.edge.overshoot * (std::f64::consts::PI * progress).sin();
    state.position = edge + direction * amplitude;
    true
}

fn mark_drag_moved(drag: &mut Drag, threshold: f64) {
    if !drag.moved {
        let dx = drag.current.0 - drag.start.0;
        let dy = drag.current.1 - drag.start.1;
        if dx.hypot(dy) >= threshold {
            drag.moved = true;
        }
    }
}

fn shell_join(args: &[String]) -> String {
    args.iter()
        .map(|arg| shell_quote(arg))
        .collect::<Vec<_>>()
        .join(" ")
}

fn shell_quote(arg: &str) -> String {
    if !arg.is_empty()
        && arg
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_@%+=:,./-".contains(character))
    {
        return arg.to_owned();
    }
    format!("'{}'", arg.replace('\'', "'\\''"))
}

fn item_key(item: &ResolvedItem) -> String {
    match item {
        ResolvedItem::App(app) => format!("a:{}", app.entry.id),
        ResolvedItem::Folder(folder) => format!("f:{}", folder.slot.id),
        ResolvedItem::Missing(missing) => format!("m:{}", missing.slot.id),
        ResolvedItem::Empty(empty) => format!("e:{}", empty.id),
    }
}

fn motion_position(motion: &IconMotion, now: Instant, duration: Duration) -> (f64, f64) {
    let progress =
        (now.duration_since(motion.started).as_secs_f64() / duration.as_secs_f64()).clamp(0.0, 1.0);
    if progress >= 1.0 {
        return motion.to;
    }
    let eased = cubic_bezier_ease(progress);
    (
        motion.from.0 + (motion.to.0 - motion.from.0) * eased,
        motion.from.1 + (motion.to.1 - motion.from.1) * eased,
    )
}

/// cubic-bezier(0.25, 1.0, 0.35, 1.0), the curve LaunchNext uses for its
/// 0.45 s neighbour slide during a hover reorder.
fn cubic_bezier_ease(x: f64) -> f64 {
    const X1: f64 = 0.25;
    const Y1: f64 = 1.0;
    const X2: f64 = 0.35;
    const Y2: f64 = 1.0;

    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }

    let mut low = 0.0;
    let mut high = 1.0;
    for _ in 0..18 {
        let mid = (low + high) / 2.0;
        if bezier_component(mid, X1, X2) < x {
            low = mid;
        } else {
            high = mid;
        }
    }
    bezier_component((low + high) / 2.0, Y1, Y2)
}

fn bezier_component(t: f64, p1: f64, p2: f64) -> f64 {
    let u = 1.0 - t;
    3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t
}

fn step_icon_motions(
    state: &mut State,
    width: f64,
    height: f64,
    now: Instant,
    duration: Duration,
) -> bool {
    if width <= 1.0 || height <= 1.0 || state.icons.is_none() {
        return false;
    }
    let metrics = if state.mode.is_main() {
        metrics(width, height, state.spec)
    } else {
        folder_metrics(&panel_rect(width, height))
    };
    let display = match &state.drag {
        Some(drag) if drag.merge.is_none() => {
            reordered_while_dragging(&state.visible, drag.index, drag.target)
        }
        _ => state.visible.clone(),
    };
    let per_page = state.spec.per_page();
    let start = state.page * per_page;
    let end = (start + per_page).min(display.len());
    let mut seen: HashSet<String> = HashSet::new();

    for (offset, item) in display[start..end].iter().enumerate() {
        let key = item_key(item);
        seen.insert(key.clone());
        let rect = cell_rect(&metrics, state.spec, offset);
        let target = (rect.x, rect.y);
        match state.icon_motions.get_mut(&key) {
            Some(motion) => {
                let moved =
                    (motion.to.0 - target.0).abs() > 0.1 || (motion.to.1 - target.1).abs() > 0.1;
                if moved {
                    let current = motion_position(motion, now, duration);
                    motion.from = current;
                    motion.to = target;
                    motion.started = now;
                } else if now.duration_since(motion.started) >= duration {
                    motion.from = motion.to;
                }
            }
            None => {
                state.icon_motions.insert(
                    key,
                    IconMotion {
                        from: target,
                        to: target,
                        started: now,
                    },
                );
            }
        }
    }

    state.icon_motions.retain(|key, motion| {
        if !seen.contains(key) {
            return false;
        }
        motion.from != motion.to || now.duration_since(motion.started) < duration
    });

    state
        .icon_motions
        .values()
        .any(|motion| motion.from != motion.to && now.duration_since(motion.started) < duration)
}

fn step_page_animation(state: &mut State, dt: f64, page_width: f64, convergence: f64) -> bool {
    if state.following {
        state.velocity = 0.0;
        return true;
    }

    let (position, done) = advance_page_position(
        state.position,
        state.page as f64,
        dt,
        page_width,
        convergence,
    );
    state.position = position;
    state.velocity = 0.0;
    done
}

/// One frame of LaunchNext's page scroll animation: close 18% of the remaining
/// distance per 60 Hz frame, snapped when within half a pixel of the target.
fn advance_page_position(
    position: f64,
    target: f64,
    dt: f64,
    page_width: f64,
    convergence: f64,
) -> (f64, bool) {
    let difference = target - position;
    let snap = PAGE_SCROLL_SNAP_PX / page_width.max(1.0);
    if difference.abs() <= snap {
        return (target, true);
    }

    // Frame-rate independent version of "18% closer every 60 Hz frame".
    let frames = (dt * 60.0).max(0.0001);
    let remaining = (1.0 - convergence).powf(frames);
    (position + difference * (1.0 - remaining), false)
}

fn draw_rounded_rect(
    snapshot: &gtk::Snapshot,
    rect: &Rect,
    radius: f64,
    fill: (f64, f64, f64, f64),
    stroke: Option<(f64, gdk::RGBA)>,
) {
    let width = rect.w.max(1.0) as f32;
    let height = rect.h.max(1.0) as f32;
    let radius = radius
        .min(f64::from(width) / 2.0)
        .min(f64::from(height) / 2.0) as f32;

    let bounds = graphene::Rect::new(rect.x as f32, rect.y as f32, width, height);
    let corner = graphene::Size::new(radius, radius);
    let rounded = gsk::RoundedRect::new(bounds, corner, corner, corner, corner);

    let builder = gsk::PathBuilder::new();
    builder.add_rounded_rect(&rounded);
    let path = builder.to_path();

    let fill = gdk::RGBA::new(fill.0 as f32, fill.1 as f32, fill.2 as f32, fill.3 as f32);
    snapshot.append_fill(&path, gsk::FillRule::Winding, &fill);

    if let Some((line_width, color)) = stroke {
        let stroke_style = gsk::Stroke::new(line_width as f32);
        snapshot.append_stroke(&path, &stroke_style, &color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metrics_fit_the_grid() {
        let metrics = metrics(1920.0, 1080.0, GridSpec::LAUNCHPAD);
        assert!(metrics.icon >= 48.0 && metrics.icon <= 112.0);
        let last = cell_rect(&metrics, GridSpec::LAUNCHPAD, 34);
        assert!(last.x + last.w <= 1920.0);
        assert!(last.y + last.h <= 1080.0);
    }

    #[test]
    fn hit_test_maps_cells() {
        let spec = GridSpec::new(7, 5);
        let metrics = metrics(1400.0, 900.0, spec);

        let rect = cell_rect(&metrics, spec, 3);
        let hit = hit_test(&metrics, spec, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
        assert_eq!(hit, Some(3));
        assert_eq!(hit_test(&metrics, spec, 0.0, 0.0), None);
    }

    #[test]
    fn reorder_moves_the_dragged_item() {
        let items: Vec<ResolvedItem> = (0..5)
            .map(|index| {
                ResolvedItem::App(podium_core::ResolvedApp {
                    slot: podium_core::AppSlot::new(DesktopId::new(format!("{index}.desktop"))),
                    entry: Arc::new(AppEntry::stub(
                        &format!("{index}.desktop"),
                        &format!("App {index}"),
                    )),
                    display_name: format!("App {index}"),
                    pinyin: None,
                    pinyin_initials: None,
                    pinyin_alternatives: Vec::new(),
                })
            })
            .collect();

        let reordered = reordered_while_dragging(&items, 0, Some(2));
        let names: Vec<&str> = reordered.iter().map(ResolvedItem::display_name).collect();
        assert_eq!(names, ["App 1", "App 2", "App 0", "App 3", "App 4"]);

        let unchanged = reordered_while_dragging(&items, 0, None);
        assert_eq!(unchanged.len(), items.len());
    }

    #[test]
    fn page_snap_pacing_matches_launchnext() {
        // From half a page away, LaunchNext's 18%-per-60Hz-frame convergence
        // needs about 0.6 s to get within half a pixel.
        let mut position = 0.5;
        let mut frames = 0;
        loop {
            let (next, done) = advance_page_position(position, 1.0, 1.0 / 60.0, 1904.0, 0.14);
            position = next;
            frames += 1;
            if done {
                break;
            }
            assert!(frames < 600, "animation never settled");
        }
        assert!(
            (48..=70).contains(&frames),
            "settled after {frames} frames ({:.2} s), expected ~55",
            f64::from(frames) / 60.0
        );

        // Same wall-clock duration on a 120 Hz display.
        let mut position = 0.5;
        let mut frames = 0;
        loop {
            let (next, done) = advance_page_position(position, 1.0, 1.0 / 120.0, 1904.0, 0.14);
            position = next;
            frames += 1;
            if done {
                break;
            }
            assert!(frames < 1200, "animation never settled");
        }
        assert!(
            (95..=140).contains(&frames),
            "settled after {frames} frames ({:.2} s) at 120 Hz",
            f64::from(frames) / 120.0
        );
    }

    #[test]
    fn page_animation_never_overshoots() {
        let mut position = 0.3;
        for _ in 0..200 {
            let (next, done) = advance_page_position(position, 1.0, 1.0 / 60.0, 1904.0, 0.14);
            assert!(next <= 1.0 + f64::EPSILON);
            assert!(next >= position);
            position = next;
            if done {
                assert!((position - 1.0).abs() < f64::EPSILON);
                return;
            }
        }
        panic!("animation never settled");
    }

    #[test]
    fn clamped_slot_covers_cell_gaps() {
        let spec = GridSpec::new(7, 5);
        let metrics = metrics(1904.0, 962.0, spec);
        let first = cell_rect(&metrics, spec, 0);

        assert_eq!(
            slot_at_clamped(
                &metrics,
                spec,
                first.x + first.w / 2.0,
                first.y + first.h / 2.0
            ),
            Some(0)
        );
        // A pointer in the gap after the first cell still belongs to it.
        assert_eq!(
            slot_at_clamped(
                &metrics,
                spec,
                first.x + first.w + metrics.gap_x / 2.0,
                first.y + first.h / 2.0
            ),
            Some(0)
        );
        assert_eq!(slot_at_clamped(&metrics, spec, -100.0, -100.0), None);
    }

    #[test]
    fn cells_merge_and_gaps_reorder() {
        let spec = GridSpec::new(7, 5);
        let metrics = metrics(1904.0, 962.0, spec);
        let rect = cell_rect(&metrics, spec, 3);

        // Anywhere inside a tile is a hit, including the label area.
        assert_eq!(
            hit_test(&metrics, spec, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0),
            Some(3)
        );
        // The gap after the tile is not a cell, so it is an insertion target.
        assert_eq!(
            hit_test(
                &metrics,
                spec,
                rect.x + rect.w + metrics.gap_x / 2.0,
                rect.y + rect.h / 2.0
            ),
            None
        );
    }

    #[test]
    fn insertion_index_picks_the_side_of_the_icon() {
        let spec = GridSpec::new(7, 5);
        let metrics = metrics(1904.0, 962.0, spec);
        let cell = |index| cell_rect(&metrics, spec, index);
        let left = |index: usize| cell(index).x + 4.0;
        let right = |index: usize| cell(index).x + cell(index).w - 4.0;

        // Dragging A (0) onto B (1): left half is a no-op, right half is after B.
        assert_eq!(insertion_index(&metrics, spec, 1, 0, 0, left(1), 3), None);
        assert_eq!(
            insertion_index(&metrics, spec, 1, 0, 0, right(1), 3),
            Some(1)
        );
        // Dragging C (2) to the left of A (0).
        assert_eq!(
            insertion_index(&metrics, spec, 0, 0, 2, left(0), 3),
            Some(0)
        );
        // Hovering the dragged icon itself is never an insertion.
        assert_eq!(insertion_index(&metrics, spec, 2, 0, 2, left(2), 3), None);
        // Dragging A past C to the end.
        assert_eq!(
            insertion_index(&metrics, spec, 2, 0, 0, right(2), 3),
            Some(2)
        );
    }

    #[test]
    fn hover_motion_easing_is_smooth_and_complete() {
        assert!(cubic_bezier_ease(0.0).abs() < 1e-6);
        assert!((cubic_bezier_ease(1.0) - 1.0).abs() < 1e-6);

        let mut previous = 0.0;
        for step in 1..=20 {
            let value = cubic_bezier_ease(f64::from(step) / 20.0);
            assert!(value >= previous - 1e-9, "easing must not go backwards");
            previous = value;
        }
        // The curve is front-loaded: a quarter of the time covers most of it.
        assert!(cubic_bezier_ease(0.25) > 0.5);
    }

    #[test]
    fn folder_animation_eases_from_tile_to_panel() {
        let tile = Rect {
            x: 100.0,
            y: 200.0,
            w: 72.0,
            h: 72.0,
        };
        let panel = Rect {
            x: 400.0,
            y: 250.0,
            w: 900.0,
            h: 600.0,
        };
        let start = lerp_rect(&tile, &panel, ease_out_cubic(0.0));
        let end = lerp_rect(&tile, &panel, ease_out_cubic(1.0));
        assert!((start.x - tile.x).abs() < f64::EPSILON);
        assert!((start.w - tile.w).abs() < f64::EPSILON);
        assert!((end.x - panel.x).abs() < f64::EPSILON);
        assert!((end.w - panel.w).abs() < f64::EPSILON);
        assert!(ease_out_cubic(0.5) > 0.5);
    }

    #[test]
    fn edge_resistance_gives_a_little_at_both_ends() {
        let last = 3.0;
        let overshoot = 0.03;
        let resistance = 0.08;
        let first = edge_resisted(0.0, -0.1, last, -overshoot, 1.0, resistance);
        assert!(first < 0.0);
        assert!(first > -0.1);
        assert!(first >= -overshoot);

        // Pushing further at the edge stays clamped to the small overshoot.
        let clamped = edge_resisted(-overshoot, -0.5, last, -overshoot, 1.0, resistance);
        assert!((clamped + overshoot).abs() < 1e-9);

        let last_page = edge_resisted(last, 0.1, last, last - 1.0, last + overshoot, resistance);
        assert!(last_page > last);
        assert!(last_page < last + 0.1);
    }

    #[test]
    fn shell_commands_are_quoted_for_copying() {
        assert_eq!(shell_join(&["firefox".to_owned()]), "firefox");
        assert_eq!(
            shell_join(&["/usr/bin/app".to_owned(), "a b".to_owned()]),
            "/usr/bin/app 'a b'"
        );
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
    }

    #[test]
    fn panel_stays_inside_the_window() {
        let panel = panel_rect(1920.0, 1080.0);
        assert!(panel.x >= 0.0 && panel.y >= 0.0);
        assert!(panel.x + panel.w <= 1920.0);
        assert!(panel.y + panel.h <= 1080.0);

        let metrics = folder_metrics(&panel);
        assert!(metrics.icon >= 40.0);
        let last = cell_rect(&metrics, FOLDER_SPEC, 14);
        assert!(last.y + last.h <= panel.y + panel.h);
    }
}
