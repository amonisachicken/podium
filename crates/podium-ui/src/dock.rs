//! Pinning applications into the elementary/Pantheon dock (`io.elementary.dock`).
//!
//! The dock stores pinned applications as desktop IDs in the GSettings
//! `launchers` string array and watches the key, so appending an ID pins the
//! icon live.

use gtk::gio;
use gtk::glib::prelude::ToVariant;
use gtk::prelude::SettingsExtManual;

const SCHEMA: &str = "io.elementary.dock";
const LAUNCHERS: &str = "launchers";
const DBUS_NAME: &str = "io.elementary.dock";
const DBUS_PATH: &str = "/io/elementary/dock";
const DBUS_INTERFACE: &str = "io.elementary.dock.items";

#[derive(Clone, Debug)]
pub struct Dock {
    settings: gio::Settings,
}

impl Dock {
    /// Available when the Pantheon dock's GSettings schema is installed.
    pub fn detect() -> Option<Self> {
        let schema = gio::SettingsSchemaSource::default()?.lookup(SCHEMA, true)?;
        if !schema.has_key(LAUNCHERS) {
            return None;
        }
        Some(Self {
            settings: gio::Settings::new(SCHEMA),
        })
    }

    pub fn is_pinned(&self, desktop_id: &str) -> bool {
        self.launchers().iter().any(|id| id == desktop_id)
    }

    /// Pins the desktop ID. The running dock only reads `launchers` at startup
    /// and does not watch the key, so the live `AddLauncher` D-Bus call is
    /// preferred; writing GSettings is the fallback for when the dock is not
    /// running (the next start picks it up).
    pub fn pin(&self, desktop_id: &str) -> Result<(), String> {
        if add_launcher_via_dbus(desktop_id).is_ok() {
            return Ok(());
        }

        let mut launchers = self.launchers();
        if push_launcher(&mut launchers, desktop_id) {
            self.settings
                .set_strv(LAUNCHERS, launchers)
                .map_err(|error| format!("update {SCHEMA} {LAUNCHERS}: {error}"))?;
        }
        Ok(())
    }

    fn launchers(&self) -> Vec<String> {
        self.settings
            .strv(LAUNCHERS)
            .iter()
            .map(|launcher| launcher.to_string())
            .collect()
    }
}

fn add_launcher_via_dbus(desktop_id: &str) -> Result<(), gtk::glib::Error> {
    let connection = gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>)?;
    connection.call_sync(
        Some(DBUS_NAME),
        DBUS_PATH,
        DBUS_INTERFACE,
        "AddLauncher",
        Some(&(desktop_id,).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        2000,
        None::<&gio::Cancellable>,
    )?;
    Ok(())
}

/// Adds the ID at the end unless it is already pinned. Returns whether the
/// list changed.
fn push_launcher(launchers: &mut Vec<String>, desktop_id: &str) -> bool {
    if launchers.iter().any(|launcher| launcher == desktop_id) {
        return false;
    }
    launchers.push(desktop_id.to_owned());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launchers_are_appended_once() {
        let mut launchers = vec!["firefox.desktop".to_owned()];
        assert!(push_launcher(&mut launchers, "Alacritty.desktop"));
        assert_eq!(launchers, ["firefox.desktop", "Alacritty.desktop"]);

        assert!(!push_launcher(&mut launchers, "firefox.desktop"));
        assert_eq!(launchers.len(), 2);
    }
}
