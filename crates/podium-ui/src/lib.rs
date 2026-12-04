//! GTK4 user interface for podium.
//!
//! The window is an on-demand overlay, not a regular application window:
//!
//! * the process stays alive while hidden, so a second `podium` invocation only
//!   toggles the existing window through `GApplication` activation;
//! * on compositors that implement `zwlr_layer_shell_v1` the window is anchored
//!   to every edge on the overlay layer with exclusive keyboard focus;
//! * everywhere else (GNOME, Pantheon, ...) it falls back to a fullscreen
//!   toplevel.
//!
//! The icon grid is the custom [`grid::PodiumGrid`] widget.

mod dock;
mod grid;
mod i18n;
mod icons;
mod search;
mod settings;
mod wallpaper;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{gdk, gio, glib, graphene};

use podium_core::{AppEntry, GridSpec, Layout, ScanSnapshot, XdgPaths, layout_path, resolve, save};

use grid::{GridChange, PodiumGrid};
use icons::IconCache;

const APP_ID: &str = "dev.podium.Podium";

/// Minimum time the overlay stays visible before focus loss can hide it.
const MIN_VISIBLE: Duration = Duration::from_millis(600);

/// Focus must be held this long before losing it closes the overlay. A freshly
/// mapped fullscreen window can receive and lose focus while the compositor is
/// still settling; without this guard the launcher would flash and disappear.
const MIN_ACTIVE: Duration = Duration::from_millis(400);

const CSS: &str = r"
window,
window.background,
window.csd,
.podium-root {
    background-image: none;
    background-color: transparent;
}
.search-shell {
    background: none;
    border: none;
    padding: 0;
}
";

/// The wallpaper podium would use in this session, for `podium doctor`.
pub fn detected_wallpaper() -> Option<std::path::PathBuf> {
    wallpaper::detect()
}

/// Whether the elementary/Pantheon dock schema is available.
pub fn pantheon_dock_available() -> bool {
    dock::Dock::detect().is_some()
}

/// Context-menu styling. This must be a display provider: a provider attached
/// to the popover widget does not reach its `contents` child node, where user
/// themes draw their white background and black border/shadow.
const MENU_CSS: &str = r"
popover,
popover.background {
    background-image: none;
    background-color: transparent;
    border: none;
    box-shadow: none;
}
popover > contents {
    background-image: none;
    background-color: #23232b;
    color: #f2f2f4;
    border: 1px solid rgba(255, 255, 255, 0.12);
    border-radius: 12px;
    box-shadow: none;
}
popover * {
    background-image: none;
    color: #f2f2f4;
}
popover button {
    background-color: transparent;
    border: none;
    box-shadow: none;
    padding: 6px 14px;
}
popover button:hover {
    background-color: rgba(255, 255, 255, 0.10);
}
popover separator {
    background-color: rgba(255, 255, 255, 0.10);
}
";

/// What the process was asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiCommand {
    /// Show the overlay, or hide it when it is already visible.
    Toggle,
    /// Build the window without showing it, so the first toggle is instant.
    Preload,
    /// Ask the running instance to exit.
    Quit,
}

struct WallpaperState {
    path: std::path::PathBuf,
    modified: Option<std::time::SystemTime>,
    size: (i32, i32),
    blur_radius: f64,
}

struct UiState {
    window: RefCell<Option<gtk::ApplicationWindow>>,
    search: RefCell<Option<gtk::Entry>>,
    grid: RefCell<Option<PodiumGrid>>,
    backdrop: RefCell<Option<wallpaper::Backdrop>>,
    wallpaper_started: Cell<bool>,
    wallpaper_state: RefCell<Option<WallpaperState>>,
    wallpaper_faded: Cell<bool>,
    layout: RefCell<Layout>,
    settings: settings::Settings,
    messages: i18n::Messages,
    started: std::time::Instant,
    snapshot: ScanSnapshot,
    spec: Cell<GridSpec>,
    layout_path: PathBuf,
    overlay_mode: Cell<OverlayMode>,
    modal_open: Cell<u32>,
    was_active: Cell<bool>,
    shown_at: Cell<Option<Instant>>,
    active_since: Cell<Option<Instant>>,
}

/// Run the launcher and block until it exits.
///
/// Returns the process exit code.
pub fn run(
    layout: Layout,
    snapshot: ScanSnapshot,
    command: UiCommand,
    started: std::time::Instant,
) -> i32 {
    let xdg = XdgPaths::from_env();
    let settings = settings::Settings::load(&xdg);
    let messages = i18n::Messages::from_env();
    let state = Rc::new(UiState {
        window: RefCell::new(None),
        search: RefCell::new(None),
        grid: RefCell::new(None),
        backdrop: RefCell::new(None),
        wallpaper_started: Cell::new(false),
        wallpaper_state: RefCell::new(None),
        wallpaper_faded: Cell::new(false),
        layout: RefCell::new(layout),
        settings,
        messages,
        started,
        snapshot,
        spec: Cell::new(GridSpec::LAUNCHPAD),
        layout_path: layout_path(&xdg),
        overlay_mode: Cell::new(OverlayMode::Fullscreen),
        modal_open: Cell::new(0),
        was_active: Cell::new(false),
        shown_at: Cell::new(None),
        active_since: Cell::new(None),
    });

    let application = gtk::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();

    application.connect_command_line({
        let state = Rc::clone(&state);
        move |application, command_line| handle_command_line(application, command_line, &state)
    });

    let code = application.run_with_args(&["podium", command.argument()]);
    i32::from(code)
}

impl UiCommand {
    fn argument(self) -> &'static str {
        match self {
            Self::Toggle => "--toggle",
            Self::Preload => "--preload",
            Self::Quit => "--quit",
        }
    }
}

fn handle_command_line(
    application: &gtk::Application,
    command_line: &gio::ApplicationCommandLine,
    state: &Rc<UiState>,
) -> glib::ExitCode {
    let arguments = command_line.arguments();
    let quit = arguments.iter().any(|argument| argument == "--quit");
    let preload = arguments.iter().any(|argument| argument == "--preload");

    if quit {
        debug("quit requested");
        application.quit();
        return glib::ExitCode::SUCCESS;
    }

    if preload {
        debug("preloading overlay");
        ensure_window(application, state);
        return glib::ExitCode::SUCCESS;
    }

    toggle(application, state);
    glib::ExitCode::SUCCESS
}

fn ensure_window(application: &gtk::Application, state: &Rc<UiState>) -> gtk::ApplicationWindow {
    if let Some(window) = state.window.borrow().clone() {
        return window;
    }
    let window = build_window(application, state);
    debug(&format!(
        "window built: {} ms",
        state.started.elapsed().as_millis()
    ));
    state.window.replace(Some(window.clone()));
    window
}

fn toggle(application: &gtk::Application, state: &Rc<UiState>) {
    let window = ensure_window(application, state);
    if window.is_visible() {
        debug("hiding overlay");
        hide_window(&window, state);
    } else {
        debug("showing overlay");
        show_window(&window, state);
    }
}

fn hide_window(window: &gtk::ApplicationWindow, state: &Rc<UiState>) {
    if let Some(grid) = state.grid.borrow().as_ref() {
        grid.close_folder();
    }
    window.set_visible(false);
}

fn show_window(window: &gtk::ApplicationWindow, state: &Rc<UiState>) {
    state.was_active.set(false);
    state.active_since.set(None);
    state.shown_at.set(Some(Instant::now()));
    window.present();
    if let Some(grid) = state.grid.borrow().as_ref() {
        grid.mark_presented(Instant::now());
    }
    debug(&format!(
        "presented: {} ms",
        state.started.elapsed().as_millis()
    ));
    if let Some(search) = state.search.borrow().as_ref() {
        search.grab_focus();
    }

    if !state.wallpaper_started.replace(true) {
        let initial_window = window.clone();
        let initial_state = Rc::downgrade(state);
        glib::timeout_add_local_once(Duration::from_millis(250), move || {
            if let Some(state) = initial_state.upgrade() {
                install_wallpaper(&initial_window, &state);
            }
        });

        // Rebuild the blurred texture when the wallpaper file changes or the
        // window size (monitor/resolution) changes.
        let watch_window = window.clone();
        let watch_state = Rc::downgrade(state);
        glib::timeout_add_seconds_local(2, move || {
            if let Some(state) = watch_state.upgrade() {
                install_wallpaper(&watch_window, &state);
            }
            glib::ControlFlow::Continue
        });
    }

    if std::env::var_os("PODIUM_DEBUG").is_some()
        && let Some(renderer) = window.native().and_then(|native| native.renderer())
    {
        eprintln!("podium: gsk renderer {}", renderer.type_().name());
    }

    // Debug aid for screenshots on compositors where external tools are not
    // available: render the window to a PNG and exit.
    if let Some(path) = std::env::var_os("PODIUM_SCREENSHOT") {
        let window = window.clone();
        glib::timeout_add_local_once(Duration::from_millis(1200), move || {
            capture_window(&window, std::path::Path::new(&path));
            if let Some(application) = window.application() {
                application.quit();
            }
        });
    }
}

/// Render the window into a PNG using the widget paintable and the Gsk
/// renderer. Used by `PODIUM_SCREENSHOT` for visual checks without an external
/// screenshot tool.
fn capture_window(window: &gtk::ApplicationWindow, path: &std::path::Path) {
    capture_widget(window, path);
}

pub(crate) fn capture_widget(widget: &impl IsA<gtk::Widget>, path: &std::path::Path) {
    let paintable = gtk::WidgetPaintable::new(Some(widget));
    let width = f64::from(widget.width().max(1));
    let height = f64::from(widget.height().max(1));

    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, width, height);
    let Some(node) = snapshot.to_node() else {
        eprintln!("podium: could not snapshot the widget");
        return;
    };
    let Some(renderer) = widget.native().and_then(|native| native.renderer()) else {
        eprintln!("podium: widget has no renderer");
        return;
    };

    let texture = renderer.render_texture(&node, None::<&graphene::Rect>);
    match texture.save_to_png(path) {
        Ok(()) => debug(&format!("screenshot saved to {}", path.display())),
        Err(error) => eprintln!("podium: failed to save screenshot: {error}"),
    }
}

fn build_window(application: &gtk::Application, state: &Rc<UiState>) -> gtk::ApplicationWindow {
    let window = gtk::ApplicationWindow::builder()
        .application(application)
        .title("Podium")
        .decorated(false)
        .default_width(1280)
        .default_height(800)
        .build();
    window.add_css_class("podium-overlay");

    // Must happen before the window is realized.
    let mode = setup_overlay(&window);
    state.overlay_mode.set(mode);
    debug(&format!("overlay mode: {mode:?}"));
    debug(&format!("language: {:?}", state.messages.language()));

    let display = gdk::Display::default().expect("a display");
    let monitor = primary_monitor(&display);
    let spec = monitor.as_ref().map_or(GridSpec::LAUNCHPAD, |monitor| {
        let geometry = monitor.geometry();
        GridSpec::for_logical_size(f64::from(geometry.width()), f64::from(geometry.height()))
    });
    let scale = monitor.as_ref().map_or(2, gdk::Monitor::scale_factor);

    let provider = gtk::CssProvider::new();
    provider.connect_parsing_error(|_, section, error| {
        eprintln!(
            "podium: CSS error at {}: {error}",
            section.start_location().lines()
        );
    });
    provider.load_from_string(CSS);
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    // User themes in ~/.local/share/themes load at USER priority; search
    // chrome rules must sit above them to win over their entry styling. This
    // has to be a display provider: a provider attached to the entry widget
    // does not reach its text/placeholder/selection nodes.
    let search_provider = gtk::CssProvider::new();
    search_provider.load_from_string(
        "entry.podium-search,
         entry.podium-search:focus,
         entry.podium-search:focus-within,
         entry.podium-search:hover {
            background-image: none;
            background-color: transparent;
            border: none;
            box-shadow: none;
            outline-style: none;
            outline-width: 0;
            min-height: 0;
            padding: 0;
            color: #ffffff;
            caret-color: #ffffff;
            font-size: 15px;
            transition: none;
        }
        entry.podium-search > text {
            background: transparent;
            color: #ffffff;
        }
        entry.podium-search placeholder {
            color: rgba(255, 255, 255, 0.55);
            opacity: 1;
        }
        entry.podium-search selection,
        entry.podium-search > text > selection {
            background-color: rgba(255, 255, 255, 0.22);
            color: #ffffff;
        }",
    );
    gtk::style_context_add_provider_for_display(
        &display,
        &search_provider,
        gtk::STYLE_PROVIDER_PRIORITY_USER + 100,
    );

    let menu_provider = gtk::CssProvider::new();
    menu_provider.load_from_string(MENU_CSS);
    gtk::style_context_add_provider_for_display(
        &display,
        &menu_provider,
        gtk::STYLE_PROVIDER_PRIORITY_USER + 100,
    );

    let (search_chrome, search) =
        search::bar(&state.settings.search, state.messages.search_placeholder());

    let search_shell = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    search_shell.add_css_class("search-shell");
    search_shell.set_halign(gtk::Align::Center);
    search_shell.set_margin_top(20);
    search_shell.set_margin_bottom(6);
    search_shell.append(&search_chrome);

    let grid = PodiumGrid::new();
    grid.set_settings(state.settings.clone());
    grid.set_messages(state.messages);
    grid.set_started(state.started);
    grid.set_margin_start(8);
    grid.set_margin_end(8);

    let entries: HashMap<_, _> = state
        .snapshot
        .entries
        .iter()
        .map(|entry| (entry.id.clone(), entry.clone()))
        .collect();
    let icons = Rc::new(IconCache::new(gtk::IconTheme::for_display(&display), scale));
    state.spec.set(spec);
    let resolved = resolve(&state.layout.borrow(), &state.snapshot, spec);
    grid.set_data(resolved.items.clone(), entries, spec, icons);

    // Development aid: open a folder at startup for visual checks.
    if let Ok(value) = std::env::var("PODIUM_OPEN_FOLDER")
        && let Ok(index) = value.parse::<usize>()
        && let Some(podium_core::ResolvedItem::Folder(folder)) = resolved.items.get(index)
    {
        grid.open_folder(folder, index);
    }

    let launchers: Rc<HashMap<String, gio::AppInfo>> = Rc::new(
        gio::AppInfo::all()
            .into_iter()
            .filter_map(|app| app.id().map(|id| (id.to_string(), app)))
            .collect(),
    );
    {
        let launchers = Rc::clone(&launchers);
        let weak_state = Rc::downgrade(state);
        grid.set_activate_callback(move |entry| {
            launch(&entry, &launchers);
            if let Some(state) = weak_state.upgrade()
                && let Some(window) = state.window.borrow().as_ref()
            {
                hide_window(window, &state);
            }
        });
    }

    {
        let weak_state = Rc::downgrade(state);
        let grid_for_change = grid.clone();
        grid.set_change_callback(move |change| {
            let Some(state) = weak_state.upgrade() else {
                return;
            };
            let mut layout = state.layout.borrow_mut();
            let mut drag_out = None;
            match change {
                GridChange::Move { from, to } => {
                    layout.move_item(from, to);
                }
                GridChange::MakeFolder { target, dragged } => {
                    if let Some(folder) = layout.merge_into_folder(target, dragged)
                        && let Some(index) = layout.folder_position(&folder.id)
                    {
                        layout.rename_folder(index, state.messages.new_folder());
                    }
                }
                GridChange::AddToFolder { folder, dragged } => {
                    layout.add_to_folder(folder, dragged);
                }
                GridChange::RemoveFolder { folder_index } => {
                    layout.remove_folder(folder_index);
                }
                GridChange::ReorderFolder {
                    folder_index,
                    from,
                    to,
                } => {
                    layout.move_folder_item(folder_index, from, to);
                }
                GridChange::EjectFromFolder {
                    folder_index,
                    from,
                    to,
                } => {
                    layout.eject_folder_item(folder_index, from, to);
                }
                GridChange::EjectToRootAndDrag {
                    folder_index,
                    from,
                    to,
                    at,
                    start,
                } => {
                    let ejected = match layout.items.get(folder_index) {
                        Some(podium_core::Slot::Folder(folder)) => {
                            folder.items.get(from).map(|app| app.id.clone())
                        }
                        _ => None,
                    };
                    if ejected.is_some() {
                        layout.eject_folder_item(folder_index, from, to);
                    }
                    drag_out = ejected.map(|id| (id, at, start));
                }
            }
            let resolved = resolve(&layout, &state.snapshot, state.spec.get());
            grid_for_change.set_items(resolved.items.clone());
            if let Some((id, at, start)) = drag_out
                && let Some(index) = resolved.items.iter().position(
                    |item| matches!(item, podium_core::ResolvedItem::App(app) if app.entry.id == id),
                )
            {
                grid_for_change.begin_main_drag_at(index, at, start);
            }
            if let Err(error) = save(&state.layout_path, &layout) {
                eprintln!("podium: failed to save layout: {error}");
            }
        });
    }

    {
        let weak_state = Rc::downgrade(state);
        grid.set_dismiss_callback(move || {
            if let Some(state) = weak_state.upgrade()
                && let Some(window) = state.window.borrow().as_ref()
            {
                hide_window(window, &state);
            }
        });
    }

    {
        let weak_state = Rc::downgrade(state);
        grid.set_rename_callback(move |folder_index, current_name| {
            if let Some(state) = weak_state.upgrade() {
                prompt_rename(&state, folder_index, &current_name);
            }
        });
    }

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.add_css_class("podium-root");
    content.append(&search_shell);
    content.append(&grid);

    let backdrop = wallpaper::Backdrop::new();
    backdrop.set_scrim(state.settings.wallpaper.scrim_alpha);
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&backdrop));
    overlay.add_overlay(&content);
    window.set_child(Some(&overlay));
    *state.backdrop.borrow_mut() = Some(backdrop);

    connect_search(&search, &grid);
    connect_keyboard(&window, &search, &grid);
    connect_focus(&window, state);

    *state.search.borrow_mut() = Some(search);
    *state.grid.borrow_mut() = Some(grid);

    window
}

fn primary_monitor(display: &gdk::Display) -> Option<gdk::Monitor> {
    display
        .monitors()
        .item(0)
        .and_then(|object| object.downcast::<gdk::Monitor>().ok())
}

fn apply_rename(state: &Rc<UiState>, grid: &PodiumGrid, folder_index: usize, name: String) {
    let mut layout = state.layout.borrow_mut();
    if !layout.rename_folder(folder_index, name) {
        return;
    }
    let resolved = resolve(&layout, &state.snapshot, state.spec.get());
    grid.set_items(resolved.items);
    if let Err(error) = save(&state.layout_path, &layout) {
        eprintln!("podium: failed to save layout: {error}");
    }
}

fn prompt_rename(state: &Rc<UiState>, folder_index: usize, current_name: &str) {
    let Some(window) = state.window.borrow().clone() else {
        return;
    };
    let Some(grid) = state.grid.borrow().clone() else {
        return;
    };

    let messages = state.messages;
    let dialog = gtk::Window::builder()
        .title(messages.rename_folder_title())
        .modal(true)
        .transient_for(&window)
        .default_width(360)
        .build();
    dialog.set_decorated(false);

    let entry = gtk::Entry::builder()
        .text(current_name)
        .activates_default(true)
        .margin_top(18)
        .margin_bottom(12)
        .margin_start(18)
        .margin_end(18)
        .build();

    let cancel = gtk::Button::with_label(messages.cancel());
    let save_button = gtk::Button::with_label(messages.save());
    save_button.add_css_class("suggested-action");

    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    actions.set_halign(gtk::Align::End);
    actions.set_margin_bottom(14);
    actions.set_margin_start(18);
    actions.set_margin_end(18);
    actions.append(&cancel);
    actions.append(&save_button);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&entry);
    content.append(&actions);
    dialog.set_child(Some(&content));
    dialog.set_default_widget(Some(&save_button));

    state.modal_open.set(state.modal_open.get() + 1);

    {
        let dialog = dialog.clone();
        let state = Rc::clone(state);
        cancel.connect_clicked(move |_| {
            state
                .modal_open
                .set(state.modal_open.get().saturating_sub(1));
            dialog.close();
        });
    }
    {
        let dialog = dialog.clone();
        let state = Rc::clone(state);
        let grid = grid.clone();
        let entry = entry.clone();
        save_button.connect_clicked(move |_| {
            state
                .modal_open
                .set(state.modal_open.get().saturating_sub(1));
            dialog.close();
            let name = entry.text().trim().to_owned();
            if !name.is_empty() {
                apply_rename(&state, &grid, folder_index, name);
            }
        });
    }

    let escape = gtk::EventControllerKey::new();
    let dialog_for_escape = dialog.clone();
    let state_for_escape = Rc::clone(state);
    escape.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            state_for_escape
                .modal_open
                .set(state_for_escape.modal_open.get().saturating_sub(1));
            dialog_for_escape.close();
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    dialog.add_controller(escape);

    dialog.present();
    entry.grab_focus();
    entry.select_region(0, -1);
}

fn install_wallpaper(window: &gtk::ApplicationWindow, state: &Rc<UiState>) {
    let Some(path) = wallpaper::detect() else {
        return;
    };
    let width = f64::from(window.width());
    let height = f64::from(window.height());
    if width <= 1.0 || height <= 1.0 {
        return;
    }

    let modified = std::fs::metadata(&path)
        .and_then(|metadata| metadata.modified())
        .ok();
    let size = (window.width(), window.height());
    {
        let current = state.wallpaper_state.borrow();
        if let Some(current) = current.as_ref()
            && current.path == path
            && current.modified == modified
            && current.size == size
            && current.blur_radius == state.settings.wallpaper.blur_radius
        {
            return;
        }
    }

    let source = match gdk::Texture::from_filename(&path) {
        Ok(texture) => texture,
        Err(error) => {
            eprintln!(
                "podium: failed to load wallpaper {}: {error}",
                path.display()
            );
            return;
        }
    };

    let mut blurred = false;
    let texture = if let Some(renderer) = window.native().and_then(|native| native.renderer()) {
        match wallpaper::blurred_texture(
            &renderer,
            &source,
            width,
            height,
            state.settings.wallpaper.blur_radius,
        ) {
            Some(texture) => {
                blurred = true;
                texture
            }
            None => source,
        }
    } else {
        source
    };

    if let Some(grid) = state.grid.borrow().as_ref() {
        grid.set_wallpaper(Some(texture.clone()));
    }
    if let Some(backdrop) = state.backdrop.borrow().as_ref() {
        backdrop.set_texture(Some(texture));
        if !state.wallpaper_faded.replace(true) {
            // Fade the first wallpaper in so it does not pop after startup.
            backdrop.set_opacity(0.0);
            let started = std::time::Instant::now();
            backdrop.add_tick_callback(move |widget, _| {
                let progress = (started.elapsed().as_secs_f64() / 0.35).clamp(0.0, 1.0);
                widget.set_opacity(progress);
                if progress >= 1.0 {
                    glib::ControlFlow::Break
                } else {
                    glib::ControlFlow::Continue
                }
            });
        } else {
            backdrop.set_opacity(1.0);
        }
    }
    *state.wallpaper_state.borrow_mut() = Some(WallpaperState {
        path: path.clone(),
        modified,
        size,
        blur_radius: state.settings.wallpaper.blur_radius,
    });
    debug(&format!(
        "wallpaper: {} ({}x{}, blurred: {blurred})",
        path.display(),
        width,
        height
    ));
}

fn connect_search(search: &gtk::Entry, grid: &PodiumGrid) {
    let grid = grid.clone();
    search.connect_changed(move |search| {
        grid.set_filter(search.text().as_str());
    });
}

fn connect_keyboard(window: &gtk::ApplicationWindow, search: &gtk::Entry, grid: &PodiumGrid) {
    let controller = gtk::EventControllerKey::new();
    // Capture: the grid must see arrows and Enter before the search entry does.
    controller.set_propagation_phase(gtk::PropagationPhase::Capture);

    let window_for_keys = window.clone();
    let search = search.clone();
    let grid = grid.clone();

    controller.connect_key_pressed(move |_, key, _, _| {
        let search_empty = search.text().is_empty();

        match key {
            gdk::Key::Escape => {
                if !search.text().is_empty() {
                    search.set_text("");
                } else if !grid.escape() {
                    debug("escape pressed");
                    window_for_keys.set_visible(false);
                }
                glib::Propagation::Stop
            }
            gdk::Key::Left if search_empty => {
                grid.move_selection(-1, 0);
                glib::Propagation::Stop
            }
            gdk::Key::Right if search_empty => {
                grid.move_selection(1, 0);
                glib::Propagation::Stop
            }
            gdk::Key::Up => {
                grid.move_selection(0, -1);
                glib::Propagation::Stop
            }
            gdk::Key::Down => {
                grid.move_selection(0, 1);
                glib::Propagation::Stop
            }
            gdk::Key::Page_Up => {
                grid.previous_page();
                glib::Propagation::Stop
            }
            gdk::Key::Page_Down => {
                grid.next_page();
                glib::Propagation::Stop
            }
            gdk::Key::Return | gdk::Key::KP_Enter => {
                if grid.activate_selected() {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
            _ => glib::Propagation::Proceed,
        }
    });

    window.add_controller(controller);
}

fn connect_focus(window: &gtk::ApplicationWindow, state: &Rc<UiState>) {
    // Focus-loss auto-hide only makes sense when the compositor guarantees an
    // exclusive keyboard grab (layer shell). With the fullscreen fallback the
    // focus hand-off is unreliable (the window can lose focus right after being
    // mapped, or when the pointer is over another window), which made the
    // launcher flash and disappear when started from a terminal.
    let force_keep_open = std::env::var_os("PODIUM_NO_AUTO_HIDE").is_some();
    let layer_shell = state.overlay_mode.get() == OverlayMode::LayerShell;
    if force_keep_open || !layer_shell {
        debug("focus-loss auto-hide disabled for this overlay mode");
        let close_state = Rc::clone(state);
        window.connect_close_request(move |window| {
            hide_window(window, &close_state);
            glib::Propagation::Stop
        });
        return;
    }

    let close_state = Rc::clone(state);
    let state = Rc::clone(state);
    window.connect_notify_local(Some("is-active"), move |window, _| {
        if window.is_active() {
            state.was_active.set(true);
            if state.active_since.get().is_none() {
                state.active_since.set(Some(Instant::now()));
            }
            return;
        }

        let active_for = state.active_since.get().map(|at| at.elapsed());
        state.active_since.set(None);

        if !window.is_visible() || !state.was_active.get() || state.modal_open.get() > 0 {
            return;
        }
        // Ignore the focus flap that happens while a fullscreen window is being
        // mapped: treat it as "never really focused" and keep the launcher up.
        if active_for.is_none_or(|duration| duration < MIN_ACTIVE) {
            debug(&format!(
                "focus lost after {} ms, keeping the overlay open",
                active_for.unwrap_or_default().as_millis()
            ));
            return;
        }
        debug(&format!(
            "focus lost after {} ms",
            active_for.unwrap_or_default().as_millis()
        ));

        let elapsed = state.shown_at.get().map_or(MIN_VISIBLE, |at| at.elapsed());
        let delay = if elapsed < MIN_VISIBLE {
            MIN_VISIBLE - elapsed + Duration::from_millis(60)
        } else {
            Duration::from_millis(140)
        };

        let window = window.clone();
        let state = Rc::clone(&state);
        glib::timeout_add_local_once(delay, move || {
            if !window.is_active() && window.is_visible() && state.was_active.get() {
                debug("focus lost, hiding");
                hide_window(&window, &state);
            }
        });
    });

    window.connect_close_request(move |window| {
        hide_window(window, &close_state);
        glib::Propagation::Stop
    });
}

/// Launch through GIO when possible so `DBusActivatable`, `Terminal=true` and
/// field codes are handled by the platform, and fall back to the parsed argv.
fn launch(entry: &AppEntry, launchers: &HashMap<String, gio::AppInfo>) {
    if let Some(info) = launchers.get(entry.id.as_str()) {
        let files: &[gio::File] = &[];
        match info.launch(files, None::<&gio::AppLaunchContext>) {
            Ok(()) => return,
            Err(error) => {
                eprintln!("podium: GIO failed to launch {}: {error}", entry.id);
            }
        }
    }

    let Some((program, arguments)) = entry.exec_args.split_first() else {
        eprintln!("podium: {} has no command to run", entry.id);
        return;
    };

    if let Err(error) = std::process::Command::new(program).args(arguments).spawn() {
        eprintln!("podium: failed to spawn {program}: {error}");
    }
}

#[cfg(all(feature = "layer-shell", target_os = "linux"))]
fn setup_overlay(window: &gtk::ApplicationWindow) -> OverlayMode {
    use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

    if gtk4_layer_shell::is_supported() {
        window.init_layer_shell();
        window.set_namespace(Some("podium"));
        window.set_layer(Layer::Overlay);
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        window.set_exclusive_zone(-1);
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        return OverlayMode::LayerShell;
    }
    window.fullscreen();
    OverlayMode::Fullscreen
}

#[cfg(not(all(feature = "layer-shell", target_os = "linux")))]
fn setup_overlay(window: &gtk::ApplicationWindow) -> OverlayMode {
    window.fullscreen();
    OverlayMode::Fullscreen
}

/// How the overlay surface was created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(all(feature = "layer-shell", target_os = "linux")),
    allow(dead_code)
)]
enum OverlayMode {
    LayerShell,
    Fullscreen,
}

fn debug(message: &str) {
    if std::env::var_os("PODIUM_DEBUG").is_some() {
        eprintln!("podium: {message}");
    }
}

/// Version of the GTK4 runtime podium was linked against, for `podium doctor`.
pub fn gtk_version() -> String {
    format!(
        "{}.{}.{}",
        gtk::major_version(),
        gtk::minor_version(),
        gtk::micro_version()
    )
}
