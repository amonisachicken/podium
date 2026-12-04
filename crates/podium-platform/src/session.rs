//! Session and compositor detection.
//!
//! Detection is env-var based on purpose: probing protocols happens later, in
//! the UI layer, once a `GdkDisplay` exists. This module answers the cheap
//! questions that decide packaging, hotkey strategy and fallback behaviour.

use thiserror::Error;

/// Which display server the process is talking to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    Wayland,
    X11,
    Unknown,
}

/// A compositor worth special-casing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compositor {
    Niri,
    Hyprland,
    Sway,
    Kde,
    Gnome,
    /// Another Wayland compositor, most likely wlroots based.
    OtherWayland,
    Unknown,
}

/// How the launcher surface should be created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayStrategy {
    /// `zwlr_layer_shell_v1` with an exclusive keyboard focus surface.
    LayerShell,
    /// Plain fullscreen `xdg_toplevel`; GNOME has no layer shell.
    FullscreenFallback,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub kind: SessionKind,
    pub compositor: Compositor,
    /// XDG_CURRENT_DESKTOP split on `:`.
    pub desktops: Vec<String>,
}

impl SessionInfo {
    pub fn detect() -> Self {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    /// Build session info from an arbitrary variable lookup (testable).
    pub fn from_lookup(mut lookup: impl FnMut(&str) -> Option<String>) -> Self {
        let get = |key: &str, lookup: &mut dyn FnMut(&str) -> Option<String>| {
            lookup(key).filter(|value| !value.is_empty())
        };

        let wayland = get("WAYLAND_DISPLAY", &mut lookup).is_some();
        let session_type = get("XDG_SESSION_TYPE", &mut lookup);
        let display = get("DISPLAY", &mut lookup);

        let kind = match session_type.as_deref() {
            Some("wayland") => SessionKind::Wayland,
            Some("x11") => SessionKind::X11,
            _ if wayland => SessionKind::Wayland,
            _ if display.is_some() => SessionKind::X11,
            _ => SessionKind::Unknown,
        };

        let desktops: Vec<String> = get("XDG_CURRENT_DESKTOP", &mut lookup)
            .map(|value| {
                value
                    .split(':')
                    .map(str::trim)
                    .filter(|part| !part.is_empty())
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_default();

        let compositor = if get("NIRI_SOCKET", &mut lookup).is_some() {
            Compositor::Niri
        } else if get("HYPRLAND_INSTANCE_SIGNATURE", &mut lookup).is_some() {
            Compositor::Hyprland
        } else if get("SWAYSOCK", &mut lookup).is_some() {
            Compositor::Sway
        } else if desktops.iter().any(|name| name.eq_ignore_ascii_case("KDE")) {
            Compositor::Kde
        } else if desktops
            .iter()
            .any(|name| name.eq_ignore_ascii_case("GNOME"))
        {
            Compositor::Gnome
        } else if kind == SessionKind::Wayland {
            Compositor::OtherWayland
        } else {
            Compositor::Unknown
        };

        Self {
            kind,
            compositor,
            desktops,
        }
    }

    pub fn overlay_strategy(&self) -> OverlayStrategy {
        match self.compositor {
            Compositor::Gnome => OverlayStrategy::FullscreenFallback,
            Compositor::Niri
            | Compositor::Hyprland
            | Compositor::Sway
            | Compositor::Kde
            | Compositor::OtherWayland => OverlayStrategy::LayerShell,
            Compositor::Unknown => OverlayStrategy::FullscreenFallback,
        }
    }

    /// Fail when the session is not Wayland, with an error that tells the user
    /// what to do instead of silently rendering with XWayland.
    pub fn require_wayland(&self) -> Result<(), SessionError> {
        match self.kind {
            SessionKind::Wayland => Ok(()),
            SessionKind::X11 => Err(SessionError::X11),
            SessionKind::Unknown => Err(SessionError::Unknown),
        }
    }
}

#[derive(Debug, Error)]
pub enum SessionError {
    #[error("podium requires a Wayland session (X11 is not supported)")]
    X11,
    #[error("could not detect a Wayland session; is WAYLAND_DISPLAY set?")]
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(vars: &[(&str, &str)]) -> SessionInfo {
        let owned: Vec<(String, String)> = vars
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        SessionInfo::from_lookup(|key| {
            owned
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
        })
    }

    #[test]
    fn detects_wayland() {
        let session = info(&[("WAYLAND_DISPLAY", "wayland-1")]);
        assert_eq!(session.kind, SessionKind::Wayland);
        assert_eq!(session.overlay_strategy(), OverlayStrategy::LayerShell);
    }

    #[test]
    fn detects_niri() {
        let session = info(&[
            ("WAYLAND_DISPLAY", "wayland-1"),
            ("NIRI_SOCKET", "/run/user/1000/niri.wayland-1.sock"),
            ("XDG_CURRENT_DESKTOP", "niri"),
        ]);
        assert_eq!(session.compositor, Compositor::Niri);
        assert_eq!(session.overlay_strategy(), OverlayStrategy::LayerShell);
    }

    #[test]
    fn gnome_falls_back_to_a_fullscreen_window() {
        let session = info(&[
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("XDG_CURRENT_DESKTOP", "GNOME"),
        ]);
        assert_eq!(session.compositor, Compositor::Gnome);
        assert_eq!(
            session.overlay_strategy(),
            OverlayStrategy::FullscreenFallback
        );
    }

    #[test]
    fn x11_is_rejected() {
        let session = info(&[("DISPLAY", ":0"), ("XDG_SESSION_TYPE", "x11")]);
        assert_eq!(session.kind, SessionKind::X11);
        assert!(matches!(session.require_wayland(), Err(SessionError::X11)));
    }

    #[test]
    fn unknown_session_is_rejected() {
        let session = info(&[]);
        assert_eq!(session.kind, SessionKind::Unknown);
        assert!(session.require_wayland().is_err());
    }
}
