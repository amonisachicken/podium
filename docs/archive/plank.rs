// ARCHIVED: Plank (the X11 dock) pinning, kept for a future podium-x11 build.
// Plank only runs under X11, while podium targets Wayland, so this module is
// not compiled. The Pantheon dock integration (io.elementary.dock) lives in
// crates/podium-ui/src/dock.rs.
//
//! Pinning applications into a running Plank dock.
//!
//! Modern Plank keeps its dock item list in GSettings
//! (`net.launchpad.plank.dock.settings`, path `/net/launchpad/plank/docks/<dock>/`,
//! key `dock-items`), and each item is a `.dockitem` keyfile under
//! `$XDG_CONFIG_HOME/plank/<dock>/launchers/`. Older builds stored the list in
//! a `settings` keyfile instead, so both are supported.

use std::path::{Path, PathBuf};

use gtk::gio;
use gtk::prelude::SettingsExtManual;

const SCHEMA: &str = "net.launchpad.plank.dock.settings";
const SCHEMA_PATH: &str = "/net/launchpad/plank/docks/dock1/";
const ITEMS_KEY: &str = "dock-items";
const DOCK: &str = "dock1";
const DOCKITEM_HEADER: &str = "[PlankDockItemPreferences]";

#[derive(Clone, Debug)]
pub struct Plank {
    dock_dir: PathBuf,
    /// Resolved once so tests can exercise the legacy keyfile path without
    /// accidentally writing to the user's dconf.
    settings: Option<gio::Settings>,
}

impl Plank {
    /// Detect Plank: its GSettings schema, a keyfile dock config, or the
    /// binary in `PATH`.
    pub fn detect() -> Option<Self> {
        let dock_dir = config_home().join("plank").join(DOCK);
        let installed = schema_available()
            || dock_dir.join("settings").is_file()
            || dock_dir.join("launchers").is_dir()
            || binary_in_path("plank");
        installed.then(|| Self {
            dock_dir,
            settings: dock_settings(),
        })
    }

    pub fn is_pinned(&self, desktop: &Path) -> bool {
        let desktop = absolute(desktop);
        let uri = path_to_uri(&desktop);
        self.find_existing(&uri).is_some()
    }

    /// Create the `.dockitem` and add it to the dock's item list. Returns the
    /// launcher file that was written.
    pub fn pin(&self, desktop: &Path) -> Result<PathBuf, String> {
        let desktop = absolute(desktop);
        let uri = path_to_uri(&desktop);
        if let Some(existing) = self.find_existing(&uri) {
            let name = existing
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| "invalid Plank launcher name".to_owned())?;
            self.add_item(name)?;
            return Ok(existing);
        }

        let launchers = self.dock_dir.join("launchers");
        std::fs::create_dir_all(&launchers)
            .map_err(|error| format!("create {}: {error}", launchers.display()))?;
        let name = unique_name(&launchers, &desktop);
        let path = launchers.join(&name);
        let content = format!("{DOCKITEM_HEADER}\nLauncher={uri}\n");
        std::fs::write(&path, content)
            .map_err(|error| format!("write {}: {error}", path.display()))?;
        self.add_item(&name)?;
        Ok(path)
    }

    fn find_existing(&self, uri: &str) -> Option<PathBuf> {
        let launchers = self.dock_dir.join("launchers");
        let entries = std::fs::read_dir(&launchers).ok()?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("dockitem") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            if launcher_uri(&text) == Some(uri) {
                return Some(path);
            }
        }
        None
    }

    fn add_item(&self, name: &str) -> Result<(), String> {
        if let Some(settings) = self.settings.as_ref() {
            let mut items: Vec<String> = settings
                .strv(ITEMS_KEY)
                .iter()
                .map(|item| item.to_string())
                .collect();
            if !items.iter().any(|item| item == name) {
                items.push(name.to_owned());
                settings
                    .set_strv(ITEMS_KEY, items)
                    .map_err(|error| format!("update Plank dock items: {error}"))?;
            }
            return Ok(());
        }

        let settings_path = self.dock_dir.join("settings");
        let Ok(text) = std::fs::read_to_string(&settings_path) else {
            return Err(
                "Plank is installed but has no dock configuration yet; run Plank once".to_owned(),
            );
        };
        let updated = append_keyfile_item(&text, name);
        std::fs::write(&settings_path, updated)
            .map_err(|error| format!("write {}: {error}", settings_path.display()))?;
        Ok(())
    }
}

fn schema_available() -> bool {
    gio::SettingsSchemaSource::default().is_some_and(|source| source.lookup(SCHEMA, true).is_some())
}

fn dock_settings() -> Option<gio::Settings> {
    schema_available().then(|| gio::Settings::with_path(SCHEMA, SCHEMA_PATH))
}

fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(|| PathBuf::from(".config"))
}

fn binary_in_path(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| {
        let candidate = dir.join(name);
        let Ok(metadata) = candidate.metadata() else {
            return false;
        };
        if !metadata.is_file() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            metadata.permissions().mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        {
            true
        }
    })
}

fn absolute(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn unique_name(launchers: &Path, desktop: &Path) -> String {
    let stem = desktop
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("application");
    let stem: String = stem
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
                character
            } else {
                '-'
            }
        })
        .collect();
    let base = if stem.is_empty() {
        "application".to_owned()
    } else {
        stem
    };

    let mut name = format!("{base}.dockitem");
    let mut suffix = 2;
    while launchers.join(&name).exists() {
        name = format!("{base}-{suffix}.dockitem");
        suffix += 1;
    }
    name
}

fn launcher_uri(text: &str) -> Option<&str> {
    text.lines()
        .find_map(|line| line.strip_prefix("Launcher="))
        .map(str::trim)
}

/// Add `name` to the `DockItems=` list of a legacy Plank settings file.
fn append_keyfile_item(text: &str, name: &str) -> String {
    let mut found = false;
    let mut lines: Vec<String> = Vec::new();
    for line in text.lines() {
        let key = if let Some(rest) = line.strip_prefix("DockItems=") {
            Some(("DockItems", rest))
        } else {
            line.strip_prefix("Items=").map(|rest| ("Items", rest))
        };
        if let Some((key, rest)) = key {
            found = true;
            let mut items: Vec<&str> = rest
                .split(';')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .collect();
            if !items.contains(&name) {
                items.push(name);
            }
            lines.push(format!("{key}={}", items.join(";")));
        } else {
            lines.push(line.to_owned());
        }
    }
    if !found {
        lines.push("[PlankDockPreferences]".to_owned());
        lines.push(format!("DockItems={name};"));
    }
    let mut text = lines.join("\n");
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

/// RFC 3986 file URI; keeps `/` and unreserved characters.
fn path_to_uri(path: &Path) -> String {
    let text = path.to_string_lossy();
    let mut uri = String::from("file://");
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~') {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("podium-plank-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn dockitem_name_is_sanitized_and_unique() {
        let dir = temp_dir("names");
        let desktop = dir.join("Visual Studio Code.desktop");
        let launchers = dir.join("launchers");
        std::fs::create_dir_all(&launchers).expect("launchers");

        let name = unique_name(&launchers, &desktop);
        assert_eq!(name, "Visual-Studio-Code.dockitem");
        std::fs::write(launchers.join(&name), "[PlankDockItemPreferences]\n").expect("write");
        assert_eq!(
            unique_name(&launchers, &desktop),
            "Visual-Studio-Code-2.dockitem"
        );
    }

    #[test]
    fn path_uri_encodes_spaces() {
        assert_eq!(
            path_to_uri(Path::new("/tmp/My App/app.desktop")),
            "file:///tmp/My%20App/app.desktop"
        );
        assert_eq!(
            path_to_uri(Path::new("/usr/share/applications/firefox.desktop")),
            "file:///usr/share/applications/firefox.desktop"
        );
    }

    #[test]
    fn keyfile_items_are_appended_once() {
        let text =
            "[PlankDockPreferences]\nDockItems=firefox.dockitem;code.dockitem;\nPosition=3\n";
        let updated = append_keyfile_item(text, "gimp.dockitem");
        assert!(updated.contains("DockItems=firefox.dockitem;code.dockitem;gimp.dockitem"));
        assert!(updated.contains("Position=3"));
        let again = append_keyfile_item(&updated, "gimp.dockitem");
        assert_eq!(again.matches("gimp.dockitem").count(), 1);
    }

    #[test]
    fn pins_into_a_legacy_keyfile_dock_without_duplicates() {
        let dir = temp_dir("pin");
        let dock = dir.join("dock1");
        let launchers = dock.join("launchers");
        std::fs::create_dir_all(&launchers).expect("launchers");
        std::fs::write(
            dock.join("settings"),
            "[PlankDockPreferences]\nDockItems=old.dockitem;\nPosition=3\n",
        )
        .expect("settings");
        std::fs::write(
            launchers.join("old.dockitem"),
            "[PlankDockItemPreferences]\nLauncher=file:///tmp/old.desktop\n",
        )
        .expect("old dockitem");

        let desktop = dir.join("Firefox.desktop");
        std::fs::write(&desktop, "[Desktop Entry]\n").expect("desktop");
        let plank = Plank {
            dock_dir: dock.clone(),
            settings: None,
        };

        let path = plank.pin(&desktop).expect("pin");
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("Firefox.dockitem")
        );
        let item = std::fs::read_to_string(&path).expect("read dockitem");
        assert!(item.contains("[PlankDockItemPreferences]"));
        assert!(item.contains("Launcher=file://"));
        assert!(item.ends_with("Firefox.desktop\n"));

        let settings = std::fs::read_to_string(dock.join("settings")).expect("settings");
        assert!(settings.contains("DockItems=old.dockitem;Firefox.dockitem"));
        assert!(settings.contains("Position=3"));
        assert!(plank.is_pinned(&desktop));

        // Pinning again reuses the same launcher and does not duplicate it.
        let again = plank.pin(&desktop).expect("pin again");
        assert_eq!(again, path);
        let settings = std::fs::read_to_string(dock.join("settings")).expect("settings");
        assert_eq!(settings.matches("Firefox.dockitem").count(), 1);
    }

    #[test]
    fn keyfile_gets_a_section_when_missing() {
        let updated = append_keyfile_item("", "firefox.dockitem");
        assert!(updated.contains("[PlankDockPreferences]"));
        assert!(updated.contains("DockItems=firefox.dockitem;"));
    }

    #[test]
    fn launcher_uri_is_read_from_the_keyfile() {
        let text = "[PlankDockItemPreferences]\n# comment\nLauncher=file:///tmp/app.desktop\n";
        assert_eq!(launcher_uri(text), Some("file:///tmp/app.desktop"));
    }
}
