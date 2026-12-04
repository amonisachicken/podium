//! The custom paged grid: a `GtkWidget` that draws icons with Gsk and animates
//! page changes with a spring.
//!
//! The widget owns no business state beyond the resolved layout it was given:
//! filtering, paging and selection are view concerns and live here, while the
//! saved layout stays in `podium-core`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gtk::gdk;
use gtk::gsk;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{glib, graphene, pango};

use podium_core::{AppEntry, DesktopId, GridSpec, Paging, ResolvedItem, score};

use crate::icons::IconCache;

/// Minimum delay before re-checking the scroll accumulator (seconds).
const SCROLL_PAGE_STEP: f64 = 1.0;

/// Spring parameters for page snapping: slightly underdamped, ~300 ms.
const SPRING_STIFFNESS: f64 = 320.0;
const SPRING_DAMPING: f64 = 28.0;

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

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub cell_w: f64,
    pub cell_h: f64,
    pub icon: f64,
    pub left: f64,
    pub top: f64,
}

pub fn metrics(width: f64, height: f64, spec: GridSpec) -> Metrics {
    let left = (width * 0.06).clamp(32.0, 96.0);
    let top = (height * 0.055).clamp(20.0, 72.0);
    let bottom = 72.0;
    let available_w = (width - 2.0 * left).max(1.0);
    let available_h = (height - top - bottom).max(1.0);

    let cell_w = available_w / f64::from(spec.columns);
    let cell_h = available_h / f64::from(spec.rows);
    let icon = (cell_w.min(cell_h) * 0.58).clamp(48.0, 112.0);

    Metrics {
        cell_w,
        cell_h,
        icon,
        left,
        top,
    }
}

pub fn cell_rect(metrics: &Metrics, spec: GridSpec, index_in_page: usize) -> Rect {
    let columns = spec.columns.max(1) as usize;
    let row = index_in_page / columns;
    let column = index_in_page % columns;
    Rect {
        x: metrics.left + column as f64 * metrics.cell_w,
        y: metrics.top + row as f64 * metrics.cell_h,
        w: metrics.cell_w,
        h: metrics.cell_h,
    }
}

pub fn hit_test(metrics: &Metrics, spec: GridSpec, x: f64, y: f64) -> Option<usize> {
    if x < metrics.left || y < metrics.top {
        return None;
    }
    let column = ((x - metrics.left) / metrics.cell_w).floor();
    let row = ((y - metrics.top) / metrics.cell_h).floor();
    if column < 0.0 || row < 0.0 {
        return None;
    }
    let column = column as usize;
    let row = row as usize;
    if column >= spec.columns as usize || row >= spec.rows as usize {
        return None;
    }
    Some(row * spec.columns as usize + column)
}

// ---------------------------------------------------------------------------
// Widget state
// ---------------------------------------------------------------------------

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
    selected: Option<usize>,
    hovered: Option<usize>,
    on_activate: Option<Rc<dyn Fn(Arc<AppEntry>)>>,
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
            selected: None,
            hovered: None,
            on_activate: None,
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
                if let Some(score) = score(query, &app.display_name) {
                    matches.push((score, item.clone()));
                }
            }
            ResolvedItem::Missing(missing) => {
                if let Some(score) = score(query, &missing.display_name) {
                    matches.push((score, item.clone()));
                }
            }
            ResolvedItem::Folder(folder) => {
                if let Some(score) = score(query, &folder.slot.name) {
                    matches.push((score, item.clone()));
                }
                for child in &folder.items {
                    if let ResolvedItem::App(app) = child
                        && let Some(score) = score(query, &app.display_name)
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
        pub(super) labels: RefCell<HashMap<(String, i32), pango::Layout>>,
        pub(super) ticking: Cell<bool>,
        pub(super) last_size: Cell<(i32, i32)>,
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
            click.connect_released(move |_, _, x, y| grid.handle_click(x, y));
            widget.add_controller(click);

            let motion = gtk::EventControllerMotion::new();
            let grid = widget.clone();
            motion.connect_motion(move |_, x, y| grid.handle_motion(x, y));
            let grid = widget.clone();
            motion.connect_leave(move |_| grid.clear_hover());
            widget.add_controller(motion);

            let scroll =
                gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
            let grid = widget.clone();
            scroll.connect_scroll(move |_, dx, dy| {
                if grid.handle_scroll(dx, dy) {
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
        state.items = items;
        state.entries = entries;
        state.spec = spec;
        state.icons = Some(icons);
        state.filter.clear();
        state.page = 0;
        state.position = 0.0;
        state.velocity = 0.0;
        state.selected = None;
        state.hovered = None;
        state.scroll_accumulator = 0.0;
        rebuild_visible(&mut state);
        if std::env::var_os("PODIUM_DEBUG").is_some() {
            eprintln!(
                "podium: grid set_data spec={}x{} items={} visible={} pages={}",
                state.spec.columns,
                state.spec.rows,
                state.items.len(),
                state.visible.len(),
                state.page_count()
            );
        }
        drop(state);
        self.queue_draw();
    }

    pub fn set_activate_callback(&self, callback: impl Fn(Arc<AppEntry>) + 'static) {
        self.imp().state.borrow_mut().on_activate = Some(Rc::new(callback));
    }

    /// Apply a search query. An empty query restores the saved layout.
    pub fn set_filter(&self, query: &str) {
        {
            let state = self.imp().state.borrow();
            if state.filter == query {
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
            state.scroll_accumulator = 0.0;
        }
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

    /// Launch the selected application. Falls back to the first result.
    pub fn activate_selected(&self) -> bool {
        let (entry, callback) = {
            let state = self.imp().state.borrow();
            let index = match state.selected {
                Some(index) => Some(index),
                None if !state.visible.is_empty() => Some(0),
                None => None,
            };
            let Some(item) = index.and_then(|index| state.visible.get(index)) else {
                return false;
            };
            let entry = match item {
                ResolvedItem::App(app) => Some(app.entry.clone()),
                _ => None,
            };
            (entry, state.on_activate.clone())
        };

        match (entry, callback) {
            (Some(entry), Some(callback)) => {
                callback(entry);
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
        if std::env::var_os("PODIUM_DEBUG").is_some() {
            eprintln!("podium: grid page -> {page}");
        }
        drop(state);
        self.ensure_tick();
    }

    fn ensure_tick(&self) {
        if self.imp().ticking.get() {
            return;
        }
        self.imp().ticking.set(true);

        let grid = self.clone();
        self.add_tick_callback(move |_, clock| {
            let now = clock.frame_time();
            let imp = grid.imp();
            let mut state = imp.state.borrow_mut();
            let last = state.last_frame_us;
            state.last_frame_us = now;
            let dt = if last == 0 {
                1.0 / 60.0
            } else {
                ((now - last) as f64 / 1_000_000.0).clamp(0.001, 0.05)
            };
            let done = step_spring(&mut state, dt);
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

    fn handle_click(&self, x: f64, y: f64) {
        let width = f64::from(self.width());
        if width <= 1.0 {
            return;
        }

        let (entry, callback) = {
            let state = self.imp().state.borrow();
            let metrics = metrics(width, f64::from(self.height()), state.spec);
            let page = (state.position + x / width).floor().max(0.0) as usize;
            let local_x = x - (page as f64 - state.position) * width;
            let Some(offset) = hit_test(&metrics, state.spec, local_x, y) else {
                return;
            };
            let index = page * state.per_page() + offset;
            let Some(item) = state.visible.get(index) else {
                return;
            };
            let entry = match item {
                ResolvedItem::App(app) => Some(app.entry.clone()),
                _ => None,
            };
            (entry, state.on_activate.clone())
        };

        if let (Some(entry), Some(callback)) = (entry, callback) {
            callback(entry);
        }
    }

    fn handle_motion(&self, x: f64, y: f64) {
        let width = f64::from(self.width());
        if width <= 1.0 {
            return;
        }

        let mut state = self.imp().state.borrow_mut();
        let metrics = metrics(width, f64::from(self.height()), state.spec);
        let page = (state.position + x / width).floor().max(0.0) as usize;
        let local_x = x - (page as f64 - state.position) * width;
        let hovered = hit_test(&metrics, state.spec, local_x, y)
            .map(|offset| page * state.per_page() + offset)
            .filter(|index| *index < state.visible.len());

        if hovered != state.hovered {
            state.hovered = hovered;
            drop(state);
            self.queue_draw();
        }
    }

    fn clear_hover(&self) {
        let mut state = self.imp().state.borrow_mut();
        if state.hovered.is_some() {
            state.hovered = None;
            drop(state);
            self.queue_draw();
        }
    }

    fn handle_scroll(&self, dx: f64, dy: f64) -> bool {
        let delta = if dx.abs() > dy.abs() { dx } else { dy };
        if delta.abs() < f64::EPSILON {
            return false;
        }

        let mut state = self.imp().state.borrow_mut();
        state.scroll_accumulator += delta;
        let count = state.page_count();
        let mut handled = false;

        while state.scroll_accumulator >= SCROLL_PAGE_STEP {
            state.scroll_accumulator -= SCROLL_PAGE_STEP;
            if state.page + 1 < count {
                state.page += 1;
                handled = true;
            } else {
                state.scroll_accumulator = 0.0;
                break;
            }
        }
        while state.scroll_accumulator <= -SCROLL_PAGE_STEP {
            state.scroll_accumulator += SCROLL_PAGE_STEP;
            if state.page > 0 {
                state.page -= 1;
                handled = true;
            } else {
                state.scroll_accumulator = 0.0;
                break;
            }
        }
        drop(state);

        if handled {
            self.ensure_tick();
        }
        handled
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

        let metrics = metrics(width, height, state.spec);
        let page_count = state.page_count();

        snapshot.push_clip(&graphene::Rect::new(0.0, 0.0, width as f32, height as f32));

        let base = state.position.floor() as i64;
        for offset in 0..2 {
            let page = base + offset;
            if page < 0 || page as usize >= page_count {
                continue;
            }
            let dx = (page as f64 - state.position) * width;
            snapshot.save();
            snapshot.translate(&graphene::Point::new(dx as f32, 0.0));
            self.draw_page(snapshot, &state, icons, &metrics, page as usize);
            snapshot.restore();
        }

        self.draw_page_dots(snapshot, &state, width, height, page_count);
        snapshot.pop();
    }

    fn draw_page(
        &self,
        snapshot: &gtk::Snapshot,
        state: &State,
        icons: &IconCache,
        metrics: &Metrics,
        page: usize,
    ) {
        let per_page = state.per_page();
        let start = page * per_page;
        let end = (start + per_page).min(state.visible.len());
        if start >= end {
            return;
        }

        for (offset, item) in state.visible[start..end].iter().enumerate() {
            let index = start + offset;
            let rect = cell_rect(metrics, state.spec, offset);
            let hovered = state.hovered == Some(index);
            let selected = state.selected == Some(index);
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
        let content_height = icon_size + 8.0 + 38.0;
        let icon_x = rect.x + (rect.w - icon_size) / 2.0;
        let icon_y = rect.y + (rect.h - content_height) / 2.0 + 6.0;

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
                    Some((1.5, (1.0, 1.0, 1.0, 0.30)))
                } else {
                    None
                },
            );
        }

        let icon_size_i = icon_size.round() as i32;
        let node = match item {
            ResolvedItem::App(app) => icons.node(&app.entry.icon, icon_size_i),
            ResolvedItem::Missing(_) => icons.missing(icon_size_i),
            ResolvedItem::Folder(_) => icons.folder(icon_size_i),
            ResolvedItem::Empty(_) => None,
        };

        if let Some(node) = node {
            snapshot.save();
            let scale: f64 = if hovered || selected { 1.05 } else { 1.0 };
            if (scale - 1.0).abs() > f64::EPSILON {
                let center_x = icon_x + icon_size / 2.0;
                let center_y = icon_y + icon_size / 2.0;
                snapshot.translate(&graphene::Point::new(center_x as f32, center_y as f32));
                snapshot.scale(scale as f32, scale as f32);
                snapshot.translate(&graphene::Point::new(-center_x as f32, -center_y as f32));
            }
            snapshot.translate(&graphene::Point::new(icon_x as f32, icon_y as f32));
            if matches!(item, ResolvedItem::Missing(_)) {
                snapshot.push_opacity(0.55);
                snapshot.append_node(&node);
                snapshot.pop();
            } else {
                snapshot.append_node(&node);
            }
            snapshot.restore();
        }

        let name = item.display_name();
        if name.is_empty() {
            return;
        }

        let layout = self.label_layout(name, rect.w - 20.0);
        let (text_width, _) = layout.pixel_size();
        let x = rect.x + (rect.w - f64::from(text_width)) / 2.0;
        let y = icon_y + icon_size + 6.0;
        let color = if matches!(item, ResolvedItem::Missing(_)) {
            gdk::RGBA::new(1.0, 1.0, 1.0, 0.42)
        } else {
            gdk::RGBA::new(1.0, 1.0, 1.0, 0.94)
        };

        snapshot.save();
        snapshot.translate(&graphene::Point::new(x as f32, y as f32));
        snapshot.append_layout(&layout, &color);
        snapshot.restore();
    }

    fn label_layout(&self, text: &str, max_width: f64) -> pango::Layout {
        let width = max_width.round().max(1.0) as i32;
        let key = (text.to_owned(), width);
        if let Some(layout) = self.imp().labels.borrow().get(&key) {
            return layout.clone();
        }

        let layout = self.create_pango_layout(Some(text));
        layout.set_width(width * pango::SCALE);
        layout.set_wrap(pango::WrapMode::WordChar);
        layout.set_ellipsize(pango::EllipsizeMode::End);
        // Negative height means "at most N lines" for Pango.
        layout.set_height(-2);
        layout.set_alignment(pango::Alignment::Center);
        layout.set_auto_dir(true);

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

        let spacing = 18.0;
        let total = (page_count - 1) as f64 * spacing;
        let start_x = (width - total) / 2.0;
        let center_y = height - 34.0;

        for index in 0..page_count {
            let active = (state.position - index as f64).abs() < 0.5;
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

fn step_spring(state: &mut State, dt: f64) -> bool {
    let target = state.page as f64;
    let mut position = state.position;
    let mut velocity = state.velocity;

    if (position - target).abs() < 1e-4 && velocity.abs() < 1e-3 {
        state.position = target;
        state.velocity = 0.0;
        return true;
    }

    let acceleration = -SPRING_STIFFNESS * (position - target) - SPRING_DAMPING * velocity;
    velocity += acceleration * dt;
    position += velocity * dt;

    if (position - target).abs() < 1e-3 && velocity.abs() < 1e-2 {
        state.position = target;
        state.velocity = 0.0;
        true
    } else {
        state.position = position;
        state.velocity = velocity;
        false
    }
}

fn draw_rounded_rect(
    snapshot: &gtk::Snapshot,
    rect: &Rect,
    radius: f64,
    fill: (f64, f64, f64, f64),
    stroke: Option<(f64, (f64, f64, f64, f64))>,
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
        let color = gdk::RGBA::new(
            color.0 as f32,
            color.1 as f32,
            color.2 as f32,
            color.3 as f32,
        );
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
        assert_eq!(hit_test(&metrics, spec, 1399.0, 899.0), None);
    }

    #[test]
    fn hit_test_never_exceeds_the_grid() {
        let spec = GridSpec::new(3, 2);
        let metrics = metrics(800.0, 600.0, spec);
        for index in 0..6 {
            let rect = cell_rect(&metrics, spec, index);
            assert_eq!(
                hit_test(&metrics, spec, rect.x + rect.w * 0.5, rect.y + rect.h * 0.5),
                Some(index)
            );
        }
        assert_eq!(hit_test(&metrics, spec, 10_000.0, 10_000.0), None);
    }
}
