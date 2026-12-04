//! GTK4 user interface for podium.
//!
//! This is a *debug shell*: it shows the scan result in a flow box so the core
//! can be exercised end to end. The real launcher surface -- a custom paged
//! grid, folder overlays and the Wayland layer-shell window -- replaces this
//! module next; the core API is already shaped for it.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use podium_core::{AppEntry, IconSpec, score};

const APP_ID: &str = "dev.podium.Podium";
const ICON_SIZE: i32 = 64;

/// Run the debug shell and block until the window is closed.
///
/// Returns the process exit code.
pub fn run(entries: Vec<Arc<AppEntry>>) -> i32 {
    let application = gtk::Application::builder().application_id(APP_ID).build();

    application.connect_activate(move |application| {
        build_window(application, &entries);
    });

    // clap has already parsed argv; do not hand subcommands to GtkApplication.
    let code = application.run_with_args(&["podium"]);
    i32::from(code)
}

fn build_window(application: &gtk::Application, entries: &[Arc<AppEntry>]) {
    let window = gtk::ApplicationWindow::builder()
        .application(application)
        .title("podium")
        .default_width(1280)
        .default_height(800)
        .build();

    let search = gtk::SearchEntry::builder()
        .placeholder_text("Search applications")
        .width_chars(28)
        .build();

    let header = gtk::HeaderBar::new();
    header.set_title_widget(Some(&search));
    window.set_titlebar(Some(&header));

    let icon_theme = gtk::IconTheme::for_display(&gdk::Display::default().expect("a display"));

    // gio 0.22 does not expose DesktopAppInfo, so resolve the launchable
    // AppInfo objects once per window and key them by desktop id.
    let launchers: Rc<HashMap<String, gio::AppInfo>> = Rc::new(
        gio::AppInfo::all()
            .into_iter()
            .filter_map(|app| app.id().map(|id| (id.to_string(), app)))
            .collect(),
    );

    let flow = gtk::FlowBox::builder()
        .max_children_per_line(9)
        .min_children_per_line(4)
        .row_spacing(18)
        .column_spacing(18)
        .homogeneous(true)
        .selection_mode(gtk::SelectionMode::None)
        .valign(gtk::Align::Start)
        .margin_top(24)
        .margin_bottom(24)
        .margin_start(24)
        .margin_end(24)
        .build();

    for entry in entries {
        let tile = app_tile(entry, &icon_theme, &launchers);
        // The filter runs over widget names, so store the searchable name.
        tile.set_widget_name(&entry.name);
        flow.append(&tile);
    }

    let scrolled = gtk::ScrolledWindow::builder()
        .child(&flow)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();

    let status = gtk::Label::new(Some(&format!(
        "{} applications · debug shell, the paged grid replaces this next",
        entries.len()
    )));
    status.set_margin_top(6);
    status.set_margin_bottom(10);
    status.add_css_class("dim-label");

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&scrolled);
    content.append(&status);
    window.set_child(Some(&content));

    // Filtering is a linear visibility toggle: plenty fast for a few hundred
    // tiles, and it avoids depending on FlowBox's filter plumbing.
    let flow_clone = flow.clone();
    search.connect_search_changed(move |search| {
        let query = search.text();
        let query = query.trim();
        let mut child = flow_clone.first_child();
        while let Some(widget) = child {
            let next = widget.next_sibling();
            let visible = query.is_empty() || score(query, &widget.widget_name()).is_some();
            widget.set_visible(visible);
            child = next;
        }
    });

    let escape = gtk::EventControllerKey::new();
    let window_clone = window.clone();
    escape.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            window_clone.close();
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    window.add_controller(escape);

    window.present();
    search.grab_focus();
}

fn app_tile(
    entry: &AppEntry,
    icon_theme: &gtk::IconTheme,
    launchers: &Rc<HashMap<String, gio::AppInfo>>,
) -> gtk::Button {
    let image = app_icon(entry, icon_theme);
    image.set_pixel_size(ICON_SIZE);

    let label = gtk::Label::builder()
        .label(&entry.name)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(16)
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
    button.connect_clicked(move |_| launch(&entry, &launchers));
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

/// Version of the GTK4 runtime podium was linked against, for `podium doctor`.
pub fn gtk_version() -> String {
    format!(
        "{}.{}.{}",
        gtk::major_version(),
        gtk::minor_version(),
        gtk::micro_version()
    )
}
