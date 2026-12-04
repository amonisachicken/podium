//! `podium-launcher` command line entry point.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};

use podium_core::{
    GridSpec, IconSpec, Layout, ScanOptions, ScanSnapshot, Scanner, XdgPaths, layout_path,
    load_or_default, resolve, save,
};
use podium_platform::SessionInfo;
use podium_ui::UiCommand;

#[derive(Debug, Parser)]
#[command(
    name = "podium-launcher",
    version,
    about = "A macOS Launchpad style application launcher for Wayland",
    long_about = None
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Show the overlay, or hide it when it is already visible (the default).
    Gui,
    /// Alias of `gui`: toggle the overlay of the running instance.
    Toggle,
    /// Preload the launcher without showing it (wire this into autostart).
    Service,
    /// Ask the running instance to exit.
    Quit,
    /// List the applications found on this system.
    Scan {
        /// Emit the scan snapshot as JSON.
        #[arg(long)]
        json: bool,
        /// Include per-root statistics, exclusions and scan issues.
        #[arg(short, long)]
        verbose: bool,
        /// Scan only these directories instead of the XDG roots.
        #[arg(long = "root", value_name = "DIR")]
        roots: Vec<PathBuf>,
    },
    /// Print session, paths and scan statistics.
    Doctor,
    /// Print the resolved layout pages without opening a window.
    Layout,
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("podium: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<ExitCode> {
    let started = Instant::now();
    let cli = Cli::parse();

    match cli.command.unwrap_or(Command::Gui) {
        Command::Gui | Command::Toggle => run_gui(UiCommand::Toggle, started),
        Command::Service => run_gui(UiCommand::Preload, started),
        Command::Quit => run_gui(UiCommand::Quit, started),
        Command::Scan {
            json,
            verbose,
            roots,
        } => run_scan(json, verbose, roots),
        Command::Doctor => run_doctor(),
        Command::Layout => run_layout(),
    }
}

fn debug(message: &str) {
    if std::env::var_os("PODIUM_DEBUG").is_some() {
        eprintln!("podium: {message}");
    }
}

fn scan_options(roots: Vec<PathBuf>) -> ScanOptions {
    let mut options = ScanOptions::from_env();
    if !roots.is_empty() {
        options.roots = Some(roots);
    }
    options
}

fn run_gui(command: UiCommand, started: Instant) -> Result<ExitCode> {
    let session = SessionInfo::detect();
    session
        .require_wayland()
        .context("podium needs a Wayland session")?;

    // A quit request is forwarded to the running instance; it does not need a
    // fresh scan in this process.
    let (layout, snapshot) = if command == UiCommand::Quit {
        (Layout::default(), ScanSnapshot::empty())
    } else {
        let xdg = XdgPaths::from_env();
        let path = layout_path(&xdg);
        let (mut layout, error) = load_or_default(&path);
        if let Some(error) = error {
            eprintln!("podium: warning: {error}");
        }

        let snapshot = Scanner::new(scan_options(Vec::new())).scan();
        debug(&format!("scan: {} ms", started.elapsed().as_millis()));
        if snapshot.is_empty() {
            eprintln!("podium: warning: no applications found");
        }

        let report = layout.reconcile(&snapshot);
        if !report.added.is_empty()
            && let Err(error) = save(&path, &layout)
        {
            eprintln!("podium: failed to save layout: {error}");
        }

        debug(&format!(
            "layout ready: {} ms ({} items)",
            started.elapsed().as_millis(),
            layout.len()
        ));
        (layout, snapshot)
    };

    let code = podium_ui::run(layout, snapshot, command, started);
    Ok(ExitCode::from(u8::try_from(code).unwrap_or(1)))
}

fn run_scan(json: bool, verbose: bool, roots: Vec<PathBuf>) -> Result<ExitCode> {
    let snapshot = Scanner::new(scan_options(roots)).scan();

    if json {
        write_stdout(&format!("{}\n", serde_json::to_string_pretty(&snapshot)?))?;
        return Ok(ExitCode::SUCCESS);
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "{} applications from {} roots\n",
        snapshot.len(),
        snapshot.roots.iter().filter(|root| root.exists).count()
    );

    for entry in &snapshot.entries {
        let _ = writeln!(
            out,
            "{}  {}  {}",
            pad(entry.id.as_str(), 46),
            pad(&entry.name, 32),
            icon_label(&entry.icon)
        );
    }

    if verbose {
        print_details(&snapshot, &mut out);
    }

    write_stdout(&out)?;
    Ok(ExitCode::SUCCESS)
}

fn run_doctor() -> Result<ExitCode> {
    let session = SessionInfo::detect();
    let xdg = XdgPaths::from_env();
    let snapshot = Scanner::new(scan_options(Vec::new())).scan();
    let layout_file = layout_path(&xdg);
    let (layout, layout_error) = load_or_default(&layout_file);
    let locale = podium_core::LocaleChain::from_env();

    let mut out = String::new();
    let _ = writeln!(out, "Podium {}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(out, "gtk: {}", podium_ui::gtk_version());
    let pantheon = session
        .desktops
        .iter()
        .any(|desktop| desktop.eq_ignore_ascii_case("Pantheon"));
    let overlay = if let Some(reserve) = podium_ui::pantheon_dock_reserve() {
        format!("Pantheon windowed (dock reserve {reserve}px)")
    } else if pantheon {
        "Fullscreen (Pantheon dock autohides or is unavailable)".to_owned()
    } else if podium_ui::layer_shell_compiled() {
        format!("{:?}", session.overlay_strategy())
    } else {
        "Fullscreen (layer-shell feature not compiled)".to_owned()
    };
    let _ = writeln!(
        out,
        "session: {:?} ({:?}), overlay: {}",
        session.kind, session.compositor, overlay
    );
    let _ = writeln!(out, "desktops: {}", session.desktops.join(", "));
    let _ = writeln!(
        out,
        "locale: {}",
        if locale.is_c() {
            "C (no localization)".to_owned()
        } else {
            locale.candidates().join(", ")
        }
    );
    let _ = writeln!(out, "data home: {}", xdg.data_home().display());
    let _ = writeln!(out, "config home: {}", xdg.config_home().display());
    let _ = writeln!(out);
    let _ = writeln!(out, "applications: {}", snapshot.len());
    let _ = writeln!(out, "excluded: {}", snapshot.total_excluded());
    let _ = writeln!(out, "issues: {}", snapshot.issues.len());
    let _ = writeln!(out, "shadowed by precedence: {}", snapshot.shadowed.len());
    let _ = writeln!(
        out,
        "layout: {} ({} items, {} apps)",
        layout_file.display(),
        layout.len(),
        layout.app_count()
    );
    if let Some(error) = layout_error {
        let _ = writeln!(out, "layout warning: {error}");
    }

    let settings_file = xdg.config_home().join("podium").join("settings.toml");
    let _ = writeln!(
        out,
        "settings: {} ({})",
        settings_file.display(),
        if settings_file.is_file() {
            "present"
        } else {
            "defaults"
        }
    );
    let _ = writeln!(
        out,
        "wallpaper: {}",
        podium_ui::detected_wallpaper()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "none detected".to_owned())
    );
    let _ = writeln!(
        out,
        "dock: {}",
        if podium_ui::pantheon_dock_available() {
            "io.elementary.dock (Pantheon)"
        } else {
            "not detected"
        }
    );

    print_details(&snapshot, &mut out);
    write_stdout(&out)?;
    Ok(ExitCode::SUCCESS)
}

fn run_layout() -> Result<ExitCode> {
    let xdg = XdgPaths::from_env();
    let path = layout_path(&xdg);
    let (mut layout, error) = load_or_default(&path);
    if let Some(error) = error {
        eprintln!("podium: warning: {error}");
    }

    let snapshot = Scanner::new(scan_options(Vec::new())).scan();
    let report = layout.reconcile(&snapshot);
    let resolved = resolve(&layout, &snapshot, GridSpec::LAUNCHPAD);

    let mut out = String::new();
    let _ = writeln!(
        out,
        "layout: {} ({} items, {} pages, grid {}x{})",
        path.display(),
        resolved.len(),
        resolved.page_count,
        resolved.grid.columns,
        resolved.grid.rows
    );
    let _ = writeln!(
        out,
        "reconcile: {} added, {} missing, {} duplicates",
        report.added.len(),
        report.missing.len(),
        report.duplicates.len()
    );

    for page in 0..resolved.page_count {
        let _ = writeln!(out, "\npage {}", page + 1);
        for (offset, item) in resolved.page(page).iter().enumerate() {
            let index = page * resolved.pagination.per_page() + offset;
            let kind = match item {
                podium_core::ResolvedItem::App(_) => "app",
                podium_core::ResolvedItem::Folder(_) => "folder",
                podium_core::ResolvedItem::Empty(_) => "empty",
                podium_core::ResolvedItem::Missing(_) => "missing",
            };
            let _ = writeln!(
                out,
                "  {index:>3}  {}  [{kind}]",
                pad(item.display_name(), 40)
            );
        }
    }

    write_stdout(&out)?;
    Ok(ExitCode::SUCCESS)
}

fn print_details(snapshot: &ScanSnapshot, out: &mut String) {
    let _ = writeln!(out, "\nroots:");
    for root in &snapshot.roots {
        let state = if !root.exists {
            "missing"
        } else if !root.readable {
            "unreadable"
        } else {
            "ok"
        };
        let _ = writeln!(
            out,
            "  {}  {} apps, {} excluded, {} issues ({state})",
            pad(&root.path.display().to_string(), 56),
            root.included,
            root.excluded.values().sum::<usize>(),
            root.issues
        );
        for (reason, count) in &root.excluded {
            let _ = writeln!(out, "      {}: {count}", reason.as_str());
        }
    }

    if !snapshot.shadowed.is_empty() {
        let _ = writeln!(out, "\nshadowed entries:");
        for shadowed in &snapshot.shadowed {
            let _ = writeln!(
                out,
                "  {}  wins over {}",
                pad(shadowed.id.as_str(), 40),
                shadowed.shadowed.display()
            );
        }
    }

    if !snapshot.issues.is_empty() {
        let _ = writeln!(out, "\nissues:");
        for issue in &snapshot.issues {
            let _ = writeln!(out, "  {}: {}", issue.path.display(), issue.message);
        }
    }
}

/// Write collected output, treating a closed pipe (`podium scan | head`) as a
/// normal end of output instead of panicking inside `println!`.
fn write_stdout(text: &str) -> Result<()> {
    let mut stdout = std::io::stdout().lock();
    match stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
    {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn icon_label(icon: &IconSpec) -> String {
    match icon {
        IconSpec::Named(name) => name.clone(),
        IconSpec::Path(path) => path.display().to_string(),
        IconSpec::None => "-".to_owned(),
    }
}

fn pad(value: &str, width: usize) -> String {
    let mut out = String::with_capacity(width);
    let mut count = 0;
    for ch in value.chars() {
        if count >= width {
            break;
        }
        out.push(ch);
        count += 1;
    }
    while count < width {
        out.push(' ');
        count += 1;
    }
    out
}
