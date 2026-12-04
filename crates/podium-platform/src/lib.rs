//! Wayland session detection for podium.
//!
//! podium is Wayland only by design. The overlay strategy depends on whether
//! the compositor implements `zwlr_layer_shell_v1`; everything else is a
//! fullscreen toplevel fallback.

pub mod session;

pub use session::{Compositor, OverlayStrategy, SessionError, SessionInfo, SessionKind};
