//! GTK4 user interface for podium.
//!
//! The window is an on-demand overlay, not a regular application window:
//!
//! * the process stays alive while hidden (the app holds itself), so a second
//!   `podium` invocation only toggles the existing window through
//!   `GApplication` activation;
//! * on compositors that implement `zwlr_layer_shell_v1` the window is anchored
//!   to every edge on the overlay layer with exclusive keyboard focus;
//! * everywhere else (GNOME, Pantheon, ...) it falls back to a fullscreen
//!   toplevel.
//!
//! The icon grid is still a `GtkFlowBox`. Replacing it with the custom paged
//! grid is the next milestone; everything above that (window strategy,
//! activation, focus handling) stays.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use podium_core::{AppEntry, IconSpec, score};

const APP_ID: &str = "dev.podium.Podium";
const ICON_SIZE: i32 = 72;

/// Minimum time the overlay stays visible before focus loss can hide it.
const MIN_VISIBLE: Duration = Duration::from_millis(350);

const CSS: &str = r"
window.podium-overlay {
    background-color: #14141a;
}
entry.podium-search {
    font-size: 15px;
    padding: 6px 12px;
    border-radius: 10px;
}
flowboxchild {
    padding: 6px;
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

/// How the overlay surface was created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayMode {
    LayerShell,
    Fullscreen,
}

struct UiState {
    window: RefCell<Option<gtk::ApplicationWindow>>,
    search: RefCell<Option<gtk::SearchEntry>>,
    launchers: RefCell<Option<Rc<HashMap<String, gio::AppInfo>>>>,
    entries: Vec<Arc<AppEntry>>,
    /// Whether the overlay has received focus since it was last shown. Hiding
    /// on focus loss before that would make it flash on compositors that focus
    /// new surfaces slowly.
    was_active: Cell<bool>,
    shown_at: Cell<Option<Instant>>,
}

/// Run the launcher and block until it exits.
///
/// Returns the process exit code.
pub fn run(entries: Vec<Arc<AppEntry>>, command: UiCommand) -> i32 {
    let state = Rc::new(UiState {
        window: RefCell::new(None),
        search: RefCell::new(None),
        launchers: RefCell::new(None),
        entries,
        was_active: Cell::new(false),
        shown_at: Cell::new(None),
    });

    let application = gtk::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();

    application.connect_command_line({
        let state = Rc::clone(&state);
        move |application, command_line| handle_command_line(application, command_line, &state)
    });

    // No `hold()`: GtkApplication already keeps the process alive while a
    // window exists, and holding here would also keep *secondary* instances
    // alive after they forward their command line to the primary.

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
    state.window.replace(Some(window.clone()));
    window
}

fn toggle(application: &gtk::Application, state: &Rc<UiState>) {
    if let Some(window) = state.window.borrow().clone() {
        if window.is_visible() {
            debug("hiding overlay");
            window.set_visible(false);
        } else {
            debug("showing overlay");
            show_window(&window, state);
        }
        return;
    }

    let window = ensure_window(application, state);
    show_window(&window, state);
}

fn show_window(window: &gtk::ApplicationWindow, state: &Rc<UiState>) {
    state.was_active.set(false);
    state.shown_at.set(Some(Instant::now()));
    window.present();
    if let Some(search) = state.search.borrow().as_ref() {
        search.grab_focus();
    }
}

fn build_window(application: &gtk::Application, state: &Rc<UiState>) -> gtk::ApplicationWindow {
    let window = gtk::ApplicationWindow::builder()
        .application(application)
        .title("podium")
        .decorated(false)
        .default_width(1280)
        .default_height(800)
        .build();
    window.add_css_class("podium-overlay");

    // Must happen before the window is realized.
    let mode = setup_overlay(&window);
    debug(&format!("overlay mode: {mode:?}"));

    if let Some(display) = gdk::Display::default() {
        let provider = gtk::CssProvider::new();
        provider.load_from_string(CSS);
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }

    let search = gtk::SearchEntry::builder()
        .placeholder_text("Search applications")
        .width_chars(36)
        .halign(gtk::Align::Center)
        .margin_top(72)
        .margin_bottom(28)
        .build();
    search.add_css_class("podium-search");

    let flow = gtk::FlowBox::builder()
        .max_children_per_line(9)
        .min_children_per_line(4)
        .row_spacing(18)
        .column_spacing(18)
        .homogeneous(true)
        .selection_mode(gtk::SelectionMode::None)
        .valign(gtk::Align::Start)
        .margin_top(12)
        .margin_bottom(48)
        .margin_start(48)
        .margin_end(48)
        .build();

    let icon_theme = gtk::IconTheme::for_display(&gdk::Display::default().expect("a display"));
    let launchers: Rc<HashMap<String, gio::AppInfo>> = Rc::new(
        gio::AppInfo::all()
            .into_iter()
            .filter_map(|app| app.id().map(|id| (id.to_string(), app)))
            .collect(),
    );
    *state.launchers.borrow_mut() = Some(Rc::clone(&launchers));

    for entry in &state.entries {
        let tile = app_tile(entry, &icon_theme, &launchers, state);
        tile.set_widget_name(&entry.name);
        flow.append(&tile);
    }

    let scrolled = gtk::ScrolledWindow::builder()
        .child(&flow)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&search);
    content.append(&scrolled);
    window.set_child(Some(&content));

    connect_search(&search, &flow);
    connect_keyboard(&window);
    connect_focus(&window, state);

    *state.search.borrow_mut() = Some(search);

    window
}

fn connect_search(search: &gtk::SearchEntry, flow: &gtk::FlowBox) {
    let flow = flow.clone();
    search.connect_search_changed(move |search| {
        let query = search.text();
        let query = query.trim();
        let mut child = flow.first_child();
        while let Some(widget) = child {
            let next = widget.next_sibling();
            widget.set_visible(query.is_empty() || score(query, &widget.widget_name()).is_some());
            child = next;
        }
    });
}

fn connect_keyboard(window: &gtk::ApplicationWindow) {
    let escape = gtk::EventControllerKey::new();
    let window_clone = window.clone();
    escape.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            debug("escape pressed");
            window_clone.set_visible(false);
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    window.add_controller(escape);
}

fn connect_focus(window: &gtk::ApplicationWindow, state: &Rc<UiState>) {
    let state = Rc::clone(state);
    window.connect_notify_local(Some("is-active"), move |window, _| {
        if window.is_active() {
            state.was_active.set(true);
            return;
        }
        if !window.is_visible() || !state.was_active.get() {
            return;
        }
        // Give the compositor time to finish focusing a freshly mapped surface,
        // and a moment to hand focus back when the pointer leaves.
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
                window.set_visible(false);
            }
        });
    });

    window.connect_close_request(|window| {
        // Closing the overlay from the compositor hides it; the launcher keeps
        // running so the next activation is instant.
        window.set_visible(false);
        glib::Propagation::Stop
    });
}

fn app_tile(
    entry: &AppEntry,
    icon_theme: &gtk::IconTheme,
    launchers: &Rc<HashMap<String, gio::AppInfo>>,
    state: &Rc<UiState>,
) -> gtk::Button {
    let image = app_icon(entry, icon_theme);
    image.set_pixel_size(ICON_SIZE);

    let label = gtk::Label::builder()
        .label(&entry.name)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(14)
        .lines(2)
        .justify(gtk::Justification::Center)
        .build();

    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.append(&image);
    content.append(&label);

    let button = gtk::Button::builder()
        .has_frame(false)
        .child(&content)
        .tooltip_text(if entry.comment.is_some() {
            entry.comment.as_deref().unwrap_or_default()
        } else {
            entry.exec.as_str()
        })
        .build();

    let entry = entry.clone();
    let launchers = Rc::clone(launchers);
    let state = Rc::clone(state);
    button.connect_clicked(move |_| {
        launch(&entry, &launchers);
        // Launching closes the overlay, like Launchpad.
        if let Some(window) = state.window.borrow().as_ref() {
            window.set_visible(false);
        }
    });
    button
}

fn app_icon(entry: &AppEntry, icon_theme: &gtk::IconTheme) -> gtk::Image {
    match &entry.icon {
        IconSpec::Named(name) if icon_theme.has_icon(name) => {
            gtk::Image::from_gicon(&gio::ThemedIcon::new(name.as_str()))
        }
        IconSpec::Path(path) if path.exists() => gtk::Image::from_file(path),
        _ => gtk::Image::from_icon_name("application-x-executable"),
    }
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
