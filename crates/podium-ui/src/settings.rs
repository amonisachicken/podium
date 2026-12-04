//! User-visible tuning knobs, stored in `~/.config/podium/settings.toml`.
//!
//! The defaults reproduce the values that were previously hard-coded, so an
//! absent file changes nothing. Out-of-range values are clamped instead of
//! refused, which keeps a typo from breaking the launcher.

use std::path::{Path, PathBuf};

use podium_core::XdgPaths;
use serde::{Deserialize, Serialize};

pub const FILE_NAME: &str = "settings.toml";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub scroll: ScrollSettings,
    pub animation: AnimationSettings,
    pub edge: EdgeSettings,
    pub drag: DragSettings,
    pub search: SearchSettings,
    pub wallpaper: WallpaperSettings,
    pub window: WindowSettings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ScrollSettings {
    /// Scroll units that move exactly one page during a touchpad gesture.
    pub units_per_page: f64,
    /// Fraction of a page after which releasing snaps to the neighbour.
    pub snap_threshold: f64,
    /// Smoothed page units per event that count as a flick.
    pub flick_velocity: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AnimationSettings {
    /// Fraction of the remaining distance closed per 60 Hz frame.
    pub page_convergence: f64,
    /// Duration of a neighbour sliding to its new cell, in milliseconds.
    pub icon_slide_ms: u64,
    /// Folder open/close zoom, in milliseconds.
    pub folder_zoom_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EdgeSettings {
    /// Maximum overscroll past the first/last page, in page fractions.
    pub overshoot: f64,
    /// Resistance while pushing past the edge (0..=1).
    pub resistance: f64,
    /// Bounce-back animation at the edges, in milliseconds.
    pub bounce_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DragSettings {
    /// Pointer movement in pixels below which a press counts as a click.
    pub move_threshold: f64,
    /// Stable hover time before an insertion preview moves neighbours.
    pub insert_delay_ms: u64,
    /// Hold time at the window/panel edge before flipping a page.
    pub edge_flip_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchSettings {
    pub width: i32,
    pub height: i32,
    pub radius: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowSettings {
    /// Empty strip at the bottom of the launcher, in logical pixels. It keeps
    /// the page dots clear of the edge and clicking it hides the launcher.
    pub bottom_inset: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WallpaperSettings {
    /// Blur radius in pixels for the cached wallpaper texture.
    pub blur_radius: f64,
    /// Opacity of the dark scrim drawn over the wallpaper (0..=1).
    pub scrim_alpha: f64,
}

impl Default for ScrollSettings {
    fn default() -> Self {
        Self {
            units_per_page: 3000.0,
            snap_threshold: 0.05,
            flick_velocity: 0.05,
        }
    }
}

impl Default for AnimationSettings {
    fn default() -> Self {
        Self {
            page_convergence: 0.14,
            icon_slide_ms: 450,
            folder_zoom_ms: 240,
        }
    }
}

impl Default for EdgeSettings {
    fn default() -> Self {
        Self {
            overshoot: 0.03,
            resistance: 0.08,
            bounce_ms: 480,
        }
    }
}

impl Default for DragSettings {
    fn default() -> Self {
        Self {
            move_threshold: 6.0,
            insert_delay_ms: 150,
            edge_flip_ms: 800,
        }
    }
}

impl Default for SearchSettings {
    fn default() -> Self {
        Self {
            width: 420,
            height: 40,
            radius: 16.0,
        }
    }
}

impl Default for WindowSettings {
    fn default() -> Self {
        Self { bottom_inset: 120 }
    }
}

impl Default for WallpaperSettings {
    fn default() -> Self {
        Self {
            blur_radius: 64.0,
            scrim_alpha: 0.55,
        }
    }
}

impl Settings {
    pub fn path(xdg: &XdgPaths) -> PathBuf {
        xdg.config_home().join("podium").join(FILE_NAME)
    }

    /// Load the settings file, falling back to defaults. Creates a default
    /// file on first run so the available knobs are discoverable.
    pub fn load(xdg: &XdgPaths) -> Self {
        let path = Self::path(xdg);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let settings = Self::default();
                write_default(&path, &settings);
                return settings;
            }
            Err(error) => {
                eprintln!("podium: cannot read {}: {error}", path.display());
                return Self::default();
            }
        };

        match toml::from_str::<Self>(&text) {
            Ok(settings) => settings.sanitized(),
            Err(error) => {
                eprintln!("podium: {}: {error}; using defaults", path.display());
                Self::default()
            }
        }
    }

    fn sanitized(self) -> Self {
        let mut settings = self;
        settings.scroll.units_per_page = settings.scroll.units_per_page.clamp(10.0, 100_000.0);
        settings.scroll.snap_threshold = settings.scroll.snap_threshold.clamp(0.0, 1.0);
        settings.scroll.flick_velocity = settings.scroll.flick_velocity.clamp(0.0, 10.0);
        settings.animation.page_convergence = settings.animation.page_convergence.clamp(0.02, 0.6);
        settings.animation.icon_slide_ms = settings.animation.icon_slide_ms.clamp(0, 2000);
        settings.animation.folder_zoom_ms = settings.animation.folder_zoom_ms.clamp(0, 2000);
        settings.edge.overshoot = settings.edge.overshoot.clamp(0.0, 0.5);
        settings.edge.resistance = settings.edge.resistance.clamp(0.0, 1.0);
        settings.edge.bounce_ms = settings.edge.bounce_ms.clamp(0, 2000);
        settings.drag.move_threshold = settings.drag.move_threshold.clamp(0.0, 100.0);
        settings.drag.insert_delay_ms = settings.drag.insert_delay_ms.clamp(0, 5000);
        settings.drag.edge_flip_ms = settings.drag.edge_flip_ms.clamp(0, 5000);
        settings.search.width = settings.search.width.clamp(200, 1200);
        settings.search.height = settings.search.height.clamp(24, 96);
        settings.search.radius = settings.search.radius.clamp(0.0, 48.0);
        settings.wallpaper.blur_radius = settings.wallpaper.blur_radius.clamp(0.0, 400.0);
        settings.wallpaper.scrim_alpha = settings.wallpaper.scrim_alpha.clamp(0.0, 1.0);
        settings.window.bottom_inset = settings.window.bottom_inset.clamp(0, 600);
        settings
    }
}

fn number(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.1}")
    } else {
        value.to_string()
    }
}

/// Default file with a readable comment for every key. Values come from
/// `Settings::default()` so the file cannot drift from the real defaults.
fn commented_defaults(settings: &Settings) -> String {
    format!(
        "# Podium settings. Every key is optional; out-of-range values are clamped.
# Restart the launcher (podium-launcher quit, then start it again) after editing.

[scroll]
# Scroll units that move exactly one page during a touchpad gesture.
units_per_page = {units_per_page}
# Release past this fraction of a page snaps to the neighbour.
snap_threshold = {snap_threshold}
# Smoothed page units per event that count as a flick.
flick_velocity = {flick_velocity}

[animation]
# Fraction of the remaining page distance closed per 60 Hz frame.
page_convergence = {page_convergence}
# Duration of a neighbour sliding to its new cell, in milliseconds.
icon_slide_ms = {icon_slide_ms}
# Folder open/close zoom duration, in milliseconds.
folder_zoom_ms = {folder_zoom_ms}

[edge]
# Maximum overscroll past the first/last page, in page fractions.
overshoot = {overshoot}
# Resistance while pushing past the edge (0..=1).
resistance = {resistance}
# Bounce-back animation at the edges, in milliseconds.
bounce_ms = {bounce_ms}

[drag]
# Pointer movement in pixels below which a press counts as a click.
move_threshold = {move_threshold}
# Stable hover time before an insertion preview moves neighbours, in ms.
insert_delay_ms = {insert_delay_ms}
# Hold time at the window edge before flipping a page, in ms.
edge_flip_ms = {edge_flip_ms}

[search]
# Search field width in logical pixels.
width = {width}
# Search field height in logical pixels.
height = {height}
# Search field corner radius in logical pixels.
radius = {radius}

[wallpaper]
# Blur radius in pixels for the cached wallpaper texture.
blur_radius = {blur_radius}
# Opacity of the dark scrim over the wallpaper (0..=1).
scrim_alpha = {scrim_alpha}

[window]
# Empty strip at the bottom of the launcher, in logical pixels. It keeps the
# page dots clear of the edge, and clicking it hides the launcher. 0 disables it.
bottom_inset = {bottom_inset}
",
        units_per_page = number(settings.scroll.units_per_page),
        snap_threshold = number(settings.scroll.snap_threshold),
        flick_velocity = number(settings.scroll.flick_velocity),
        page_convergence = number(settings.animation.page_convergence),
        icon_slide_ms = settings.animation.icon_slide_ms,
        folder_zoom_ms = settings.animation.folder_zoom_ms,
        overshoot = number(settings.edge.overshoot),
        resistance = number(settings.edge.resistance),
        bounce_ms = settings.edge.bounce_ms,
        move_threshold = number(settings.drag.move_threshold),
        insert_delay_ms = settings.drag.insert_delay_ms,
        edge_flip_ms = settings.drag.edge_flip_ms,
        width = settings.search.width,
        height = settings.search.height,
        radius = number(settings.search.radius),
        blur_radius = number(settings.wallpaper.blur_radius),
        scrim_alpha = number(settings.wallpaper.scrim_alpha),
        bottom_inset = settings.window.bottom_inset,
    )
}

fn write_default(path: &Path, settings: &Settings) {
    let Some(parent) = path.parent() else {
        return;
    };
    if let Err(error) = std::fs::create_dir_all(parent) {
        eprintln!("podium: cannot create {}: {error}", parent.display());
        return;
    }
    let text = commented_defaults(settings);
    if let Err(error) = std::fs::write(path, text) {
        eprintln!("podium: cannot write {}: {error}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_tuned_values() {
        let settings = Settings::default();
        assert_eq!(settings.scroll.units_per_page, 3000.0);
        assert_eq!(settings.scroll.snap_threshold, 0.05);
        assert_eq!(settings.animation.page_convergence, 0.14);
        assert_eq!(settings.animation.folder_zoom_ms, 240);
        assert_eq!(settings.edge.overshoot, 0.03);
        assert_eq!(settings.drag.edge_flip_ms, 800);
        assert_eq!(settings.search.width, 420);
        assert_eq!(settings.wallpaper.blur_radius, 64.0);
        assert_eq!(settings.window.bottom_inset, 120);
    }

    #[test]
    fn partial_files_keep_defaults() {
        let settings: Settings = toml::from_str(
            "[scroll]\nunits_per_page = 1200.0\n\n[animation]\nfolder_zoom_ms = 400\n",
        )
        .expect("parse");
        let settings = settings.sanitized();
        assert_eq!(settings.scroll.units_per_page, 1200.0);
        assert_eq!(settings.animation.folder_zoom_ms, 400);
        assert_eq!(settings.animation.icon_slide_ms, 450);
        assert_eq!(settings.scroll.snap_threshold, 0.05);
    }

    #[test]
    fn absurd_values_are_clamped() {
        let settings: Settings = toml::from_str(
            "[scroll]\nunits_per_page = 0.0\n\n[animation]\npage_convergence = 99.0\n\n[search]\nwidth = 10\n\n[wallpaper]\nblur_radius = -5.0\n",
        )
        .expect("parse");
        let settings = settings.sanitized();
        assert_eq!(settings.scroll.units_per_page, 10.0);
        assert_eq!(settings.animation.page_convergence, 0.6);
        assert_eq!(settings.search.width, 200);
        assert_eq!(settings.wallpaper.blur_radius, 0.0);
        let settings = toml::from_str::<Settings>("[window]\nbottom_inset = 999\n")
            .expect("parse")
            .sanitized();
        assert_eq!(settings.window.bottom_inset, 600);
    }

    #[test]
    fn default_file_comments_every_key() {
        let text = commented_defaults(&Settings::default());
        let parsed: Settings = toml::from_str(&text).expect("default file must parse");
        assert_eq!(parsed.window.bottom_inset, 120);
        assert_eq!(parsed.scroll.units_per_page, 3000.0);

        let mut previous = "";
        let mut keys = 0;
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('[') {
                previous = trimmed;
                continue;
            }
            if trimmed.contains('=') {
                keys += 1;
                assert!(
                    previous.starts_with('#'),
                    "key without a comment above it: {trimmed}"
                );
            }
            previous = trimmed;
        }
        assert_eq!(keys, 18, "every documented setting needs a comment");
    }

    #[test]
    fn defaults_round_trip_through_toml() {
        let text = toml::to_string_pretty(&Settings::default()).expect("serialize");
        let parsed: Settings = toml::from_str(&text).expect("parse");
        assert_eq!(parsed.scroll.units_per_page, 3000.0);
        assert_eq!(parsed.search.height, 40);
    }
}
