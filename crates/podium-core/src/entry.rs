//! Turning a `.desktop` file into an [`AppEntry`], including the filtering
//! rules that decide whether an entry belongs in the launcher.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::desktop_file::Group;
use crate::exec::{self, ExecContext};
use crate::locale::LocaleChain;

/// A desktop file id: the file name relative to an application root, with `/`
/// replaced by `-` (for example `org.gnome.Nautilus.desktop`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DesktopId(String);

impl DesktopId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Build an id from a path relative to an application root.
    pub fn from_relative_path(relative: &Path) -> Self {
        let mut id = String::new();
        for component in relative.components() {
            if !id.is_empty() {
                id.push('-');
            }
            id.push_str(&component.as_os_str().to_string_lossy());
        }
        Self(id)
    }

    /// A human readable name for an entry that is no longer installed.
    ///
    /// `org.gnome.Nautilus.desktop` becomes `Nautilus`; `my-app.desktop`
    /// becomes `my app`.
    pub fn display_fallback(&self) -> String {
        let stem = self.0.strip_suffix(".desktop").unwrap_or(&self.0);
        let last = stem.rsplit('.').next().unwrap_or(stem);
        let spaced = last.replace(['-', '_'], " ");
        let spaced = spaced.trim();
        if spaced.is_empty() {
            self.0.clone()
        } else {
            spaced.to_owned()
        }
    }
}

impl std::fmt::Display for DesktopId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Where the icon of an entry lives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum IconSpec {
    /// An icon theme name such as `org.gnome.Nautilus`.
    Named(String),
    /// An absolute path to an image.
    Path(PathBuf),
    /// The entry has no usable icon.
    None,
}

impl AppEntry {
    /// A synthetic entry with no executable and no icon.
    ///
    /// Used by tests and by offline previews of a saved layout; scanning never
    /// produces a stub.
    pub fn stub(id: &str, name: &str) -> Self {
        Self {
            id: DesktopId::new(id),
            name: name.to_owned(),
            generic_name: None,
            comment: None,
            icon: IconSpec::None,
            exec: String::new(),
            exec_args: Vec::new(),
            working_dir: None,
            terminal: false,
            keywords: Vec::new(),
            categories: Vec::new(),
            only_show_in: Vec::new(),
            not_show_in: Vec::new(),
            no_display: false,
            hidden: false,
            source: PathBuf::new(),
            root: PathBuf::new(),
            modified_secs: None,
        }
    }
}

impl IconSpec {
    pub fn from_raw(raw: Option<&str>) -> Self {
        let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
            return Self::None;
        };
        if raw.len() > 1 && Path::new(raw).is_absolute() {
            Self::Path(PathBuf::from(raw))
        } else {
            Self::Named(raw.to_owned())
        }
    }
}

/// A desktop entry that is eligible to appear in the launcher.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppEntry {
    pub id: DesktopId,
    /// Localized display name.
    pub name: String,
    pub generic_name: Option<String>,
    pub comment: Option<String>,
    pub icon: IconSpec,
    /// Raw `Exec` value.
    pub exec: String,
    /// Best-effort argv with field codes expanded.
    pub exec_args: Vec<String>,
    pub working_dir: Option<PathBuf>,
    pub terminal: bool,
    pub keywords: Vec<String>,
    pub categories: Vec<String>,
    pub only_show_in: Vec<String>,
    pub not_show_in: Vec<String>,
    pub no_display: bool,
    pub hidden: bool,
    /// The `.desktop` file this entry was read from.
    pub source: PathBuf,
    /// The application root the entry was found under.
    pub root: PathBuf,
    /// Modification time of the `.desktop` file, in seconds since the epoch.
    pub modified_secs: Option<u64>,
}

/// Why an entry was left out of the snapshot. Kept so `podium doctor` can
/// explain a missing application instead of leaving the user guessing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExclusionReason {
    NotApplication,
    Hidden,
    NoDisplay,
    DesktopMismatch,
    NotShowInMatch,
    TryExecMissing,
    MissingExec,
}

impl ExclusionReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotApplication => "not an application",
            Self::Hidden => "hidden",
            Self::NoDisplay => "no display",
            Self::DesktopMismatch => "only shows in another desktop",
            Self::NotShowInMatch => "hidden on this desktop",
            Self::TryExecMissing => "TryExec binary missing",
            Self::MissingExec => "missing Exec",
        }
    }
}

/// Policy switches applied while reading entries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilterOptions {
    /// Include `NoDisplay=true` entries (normally used for desktop-specific
    /// helpers that should not appear in a launcher).
    pub include_no_display: bool,
    /// Include `Hidden=true` entries.
    pub include_hidden: bool,
    /// Desktop names used for `OnlyShowIn`/`NotShowIn`, typically the value of
    /// `XDG_CURRENT_DESKTOP` split on `:`.
    pub desktops: Vec<String>,
    /// Apply `OnlyShowIn`/`NotShowIn` at all. Off by default: podium runs on
    /// Wayland compositors that often do not identify as any major desktop, and
    /// hiding otherwise usable applications is worse than showing a few extras.
    pub filter_by_desktop: bool,
}

impl FilterOptions {
    fn desktop_matches(&self) -> bool {
        self.filter_by_desktop && !self.desktops.is_empty()
    }

    fn matches_any(&self, names: &[String]) -> bool {
        names.iter().any(|name| {
            self.desktops
                .iter()
                .any(|desktop| desktop.eq_ignore_ascii_case(name))
        })
    }
}

/// Options for [`load`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadOptions {
    pub locales: LocaleChain,
    pub filter: FilterOptions,
}

/// Result of reading one desktop file.
#[derive(Debug)]
pub enum LoadOutcome {
    Included(Box<AppEntry>),
    Excluded {
        id: DesktopId,
        reason: ExclusionReason,
    },
}

#[derive(Debug, Error)]
pub enum EntryError {
    #[error("failed to read {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("missing [Desktop Entry] group")]
    MissingDesktopEntryGroup,
}

/// Read and filter one desktop file.
pub fn load(path: &Path, root: &Path, options: &LoadOptions) -> Result<LoadOutcome, EntryError> {
    let bytes = fs::read(path).map_err(|source| EntryError::Io {
        path: path.to_owned(),
        source,
    })?;
    let text = String::from_utf8_lossy(&bytes);
    let file = crate::desktop_file::DesktopFile::parse(&text);
    let entry = file
        .group("Desktop Entry")
        .ok_or(EntryError::MissingDesktopEntryGroup)?;

    let relative = path.strip_prefix(root).map_or_else(
        |_| path.file_name().map(PathBuf::from).unwrap_or_default(),
        Path::to_owned,
    );
    let id = DesktopId::from_relative_path(&relative);

    let entry_type = entry.get("Type").unwrap_or("Application");
    if entry_type != "Application" {
        return Ok(LoadOutcome::Excluded {
            id,
            reason: ExclusionReason::NotApplication,
        });
    }

    if entry.boolean("Hidden") && !options.filter.include_hidden {
        return Ok(LoadOutcome::Excluded {
            id,
            reason: ExclusionReason::Hidden,
        });
    }

    if entry.boolean("NoDisplay") && !options.filter.include_no_display {
        return Ok(LoadOutcome::Excluded {
            id,
            reason: ExclusionReason::NoDisplay,
        });
    }

    if options.filter.desktop_matches() {
        let only_show_in = entry.strings("OnlyShowIn");
        if !only_show_in.is_empty() && !options.filter.matches_any(&only_show_in) {
            return Ok(LoadOutcome::Excluded {
                id,
                reason: ExclusionReason::DesktopMismatch,
            });
        }
        let not_show_in = entry.strings("NotShowIn");
        if !not_show_in.is_empty() && options.filter.matches_any(&not_show_in) {
            return Ok(LoadOutcome::Excluded {
                id,
                reason: ExclusionReason::NotShowInMatch,
            });
        }
    }

    if let Some(try_exec) = entry
        .get("TryExec")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        && !command_exists(try_exec)
    {
        return Ok(LoadOutcome::Excluded {
            id,
            reason: ExclusionReason::TryExecMissing,
        });
    }

    let exec = entry.get("Exec").unwrap_or_default().trim().to_owned();
    let dbus_activatable = entry.boolean("DBusActivatable");
    if exec.is_empty() && !dbus_activatable {
        return Ok(LoadOutcome::Excluded {
            id,
            reason: ExclusionReason::MissingExec,
        });
    }

    let name = entry
        .localized("Name", &options.locales)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map_or_else(|| id.display_fallback(), ToOwned::to_owned);

    let icon = IconSpec::from_raw(entry.get("Icon"));
    let icon_name = match &icon {
        IconSpec::Named(name) => Some(name.as_str()),
        _ => None,
    };
    let context = ExecContext {
        name: &name,
        icon: icon_name,
        desktop_file: Some(path),
    };
    let exec_args = exec::parse(&exec, &context).unwrap_or_default();

    let modified_secs = fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs());

    Ok(LoadOutcome::Included(Box::new(AppEntry {
        id,
        name,
        generic_name: entry
            .localized("GenericName", &options.locales)
            .map(ToOwned::to_owned),
        comment: entry
            .localized("Comment", &options.locales)
            .map(ToOwned::to_owned),
        icon,
        exec,
        exec_args,
        working_dir: entry.get("Path").map(PathBuf::from),
        terminal: entry.boolean("Terminal"),
        keywords: entry.strings("Keywords"),
        categories: entry.strings("Categories"),
        only_show_in: entry.strings("OnlyShowIn"),
        not_show_in: entry.strings("NotShowIn"),
        no_display: entry.boolean("NoDisplay"),
        hidden: entry.boolean("Hidden"),
        source: path.to_owned(),
        root: root.to_owned(),
        modified_secs,
    })))
}

/// Whether `command` can be executed, following the `TryExec` semantics: an
/// absolute path must exist and be executable, a bare name is looked up on
/// `PATH`.
pub fn command_exists(command: &str) -> bool {
    let path = Path::new(command);
    if path.is_absolute() || command.contains('/') {
        return is_executable(path);
    }
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| is_executable(&dir.join(command)))
}

fn is_executable(path: &Path) -> bool {
    fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

/// Helper for tests and for `podium doctor`: read only the display name of a
/// desktop file without applying filters.
pub fn peek_name(group: &Group, locales: &LocaleChain) -> Option<String> {
    group.localized("Name", locales).map(ToOwned::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    struct Fixture {
        dir: tempfile::TempDir,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                dir: tempfile::tempdir().unwrap(),
            }
        }

        fn root(&self) -> &Path {
            self.dir.path()
        }

        fn write(&self, relative: &str, contents: &str) -> PathBuf {
            let path = self.dir.path().join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            let mut file = fs::File::create(&path).unwrap();
            file.write_all(contents.as_bytes()).unwrap();
            path
        }
    }

    fn options(locale: &str) -> LoadOptions {
        LoadOptions {
            locales: LocaleChain::from_locale(locale),
            filter: FilterOptions::default(),
        }
    }

    fn load_ok(path: &Path, root: &Path, locale: &str) -> AppEntry {
        match load(path, root, &options(locale)).unwrap() {
            LoadOutcome::Included(entry) => *entry,
            LoadOutcome::Excluded { reason, .. } => panic!("filtered out: {reason:?}"),
        }
    }

    #[test]
    fn builds_an_entry_with_localized_name() {
        let fixture = Fixture::new();
        let path = fixture.write(
            "org.gnome.Nautilus.desktop",
            "[Desktop Entry]\nType=Application\nName=Files\nName[zh_CN]=文件\n\
             GenericName=File Manager\nComment=Browse files\nIcon=org.gnome.Nautilus\n\
             Exec=nautilus --new-window %U\nTerminal=false\n\
             Categories=GNOME;Utility;\nKeywords=folder;manager;\n",
        );

        let entry = load_ok(&path, fixture.root(), "zh_CN.UTF-8");
        assert_eq!(entry.id.as_str(), "org.gnome.Nautilus.desktop");
        assert_eq!(entry.name, "文件");
        assert_eq!(entry.generic_name.as_deref(), Some("File Manager"));
        assert_eq!(entry.icon, IconSpec::Named("org.gnome.Nautilus".to_owned()));
        assert_eq!(entry.exec_args, ["nautilus", "--new-window"]);
        assert_eq!(entry.categories, ["GNOME", "Utility"]);
        assert!(!entry.terminal);
    }

    #[test]
    fn uses_id_fallback_when_name_is_missing() {
        let fixture = Fixture::new();
        let path = fixture.write(
            "org.example.Fancy-App.desktop",
            "[Desktop Entry]\nType=Application\nExec=fancy\n",
        );
        let entry = load_ok(&path, fixture.root(), "C");
        assert_eq!(entry.name, "Fancy App");
    }

    #[test]
    fn filters_hidden_and_nodisplay_entries() {
        let fixture = Fixture::new();
        let hidden = fixture.write(
            "hidden.desktop",
            "[Desktop Entry]\nType=Application\nName=Hidden\nExec=h\nHidden=true\n",
        );
        let no_display = fixture.write(
            "nodisplay.desktop",
            "[Desktop Entry]\nType=Application\nName=NoDisplay\nExec=n\nNoDisplay=true\n",
        );

        for (path, reason) in [
            (hidden, ExclusionReason::Hidden),
            (no_display, ExclusionReason::NoDisplay),
        ] {
            let outcome = load(&path, fixture.root(), &options("C")).unwrap();
            match outcome {
                LoadOutcome::Excluded { reason: actual, .. } => assert_eq!(actual, reason),
                LoadOutcome::Included(_) => panic!("entry should have been excluded"),
            }
        }
    }

    #[test]
    fn filters_non_application_types() {
        let fixture = Fixture::new();
        let path = fixture.write(
            "link.desktop",
            "[Desktop Entry]\nType=Link\nName=Link\nURL=https://example.com\n",
        );
        match load(&path, fixture.root(), &options("C")).unwrap() {
            LoadOutcome::Excluded { reason, .. } => {
                assert_eq!(reason, ExclusionReason::NotApplication);
            }
            LoadOutcome::Included(_) => panic!("link entries are not applications"),
        }
    }

    #[test]
    fn filters_missing_try_exec() {
        let fixture = Fixture::new();
        let path = fixture.write(
            "gone.desktop",
            "[Desktop Entry]\nType=Application\nName=Gone\n\
             Exec=/nonexistent/podium-test-binary\nTryExec=podium-does-not-exist-xyz\n",
        );
        match load(&path, fixture.root(), &options("C")).unwrap() {
            LoadOutcome::Excluded { reason, .. } => {
                assert_eq!(reason, ExclusionReason::TryExecMissing);
            }
            LoadOutcome::Included(_) => panic!("TryExec must be honoured"),
        }
    }

    #[test]
    fn filters_missing_exec() {
        let fixture = Fixture::new();
        let path = fixture.write(
            "noexec.desktop",
            "[Desktop Entry]\nType=Application\nName=NoExec\n",
        );
        match load(&path, fixture.root(), &options("C")).unwrap() {
            LoadOutcome::Excluded { reason, .. } => {
                assert_eq!(reason, ExclusionReason::MissingExec);
            }
            LoadOutcome::Included(_) => panic!("entries without Exec must be skipped"),
        }
    }

    #[test]
    fn dbus_activatable_entries_survive_without_exec() {
        let fixture = Fixture::new();
        let path = fixture.write(
            "dbus.desktop",
            "[Desktop Entry]\nType=Application\nName=DBus\nDBusActivatable=true\n",
        );
        let entry = load_ok(&path, fixture.root(), "C");
        assert_eq!(entry.name, "DBus");
    }

    #[test]
    fn desktop_filters_are_opt_in() {
        let fixture = Fixture::new();
        let path = fixture.write(
            "gnome-only.desktop",
            "[Desktop Entry]\nType=Application\nName=GNOME Only\nExec=x\nOnlyShowIn=GNOME;\n",
        );

        let entry = load_ok(&path, fixture.root(), "C");
        assert_eq!(entry.name, "GNOME Only");

        let strict = LoadOptions {
            locales: LocaleChain::from_locale("C"),
            filter: FilterOptions {
                desktops: vec!["KDE".to_owned()],
                filter_by_desktop: true,
                ..FilterOptions::default()
            },
        };
        match load(&path, fixture.root(), &strict).unwrap() {
            LoadOutcome::Excluded { reason, .. } => {
                assert_eq!(reason, ExclusionReason::DesktopMismatch);
            }
            LoadOutcome::Included(_) => panic!("OnlyShowIn should have excluded the entry"),
        }
    }

    #[test]
    fn subdirectories_become_dashed_ids() {
        let fixture = Fixture::new();
        let path = fixture.write(
            "kde4/kate.desktop",
            "[Desktop Entry]\nType=Application\nName=Kate\nExec=kate\n",
        );
        let entry = load_ok(&path, fixture.root(), "C");
        assert_eq!(entry.id.as_str(), "kde4-kate.desktop");
    }

    #[test]
    fn missing_group_is_an_error() {
        let fixture = Fixture::new();
        let path = fixture.write("broken.desktop", "[Other]\nName=Nope\n");
        assert!(matches!(
            load(&path, fixture.root(), &options("C")),
            Err(EntryError::MissingDesktopEntryGroup)
        ));
    }

    #[test]
    fn command_exists_finds_shell() {
        assert!(command_exists("sh"));
        assert!(!command_exists("podium-definitely-not-a-command"));
    }
}
