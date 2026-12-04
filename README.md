# podium

A macOS Launchpad (the pre-Tahoe one) style application launcher for Wayland desktops, written in Rust with GTK4.

> **Status: milestone 1.** The core is implemented and tested, and the launcher now runs as an on-demand overlay with single-instance toggle (`podium toggle` / `service` / `quit`) and layer-shell support. The icon grid is still a `GtkFlowBox`; the custom paged grid, folders and drag & drop are next.

## What works today

- **Application discovery** across `$XDG_DATA_HOME/applications`, every `$XDG_DATA_DIRS` entry, and the Flatpak/Snap export directories, with correct desktop-id precedence (`kde/foo.desktop` becomes `kde4-foo.desktop`, first root wins).
- **Desktop entry parsing** with localized `Name[zh_CN]` resolution, escapes, list values, `Exec` field code handling, and the filters that matter in practice (`Type`, `Hidden`, `NoDisplay`, `TryExec`, optional `OnlyShowIn`/`NotShowIn`).
- **Layout model** (`app | folder | empty` slots, one level of folders), derived pagination (7x5 classic grid, scaled down on small displays), reconciliation that never drops the position of an uninstalled app and never reorders the user's arrangement.
- **Persistence** to `$XDG_CONFIG_HOME/podium/layout.json` with atomic writes and schema versioning.
- **Search scoring** (exact / prefix / word prefix / acronym / subsequence / substring, multi-word queries).
- **Wayland session detection** (niri, Hyprland, Sway, KDE, GNOME) and the overlay strategy decision (layer-shell vs fullscreen fallback).
- **On-demand overlay**: a decorationless window anchored to every edge on the layer-shell overlay layer with exclusive keyboard focus (niri/sway/Hyprland/KWin), or a fullscreen toplevel where layer-shell is unavailable (GNOME/Pantheon). Escape, the compositor close button and focus loss hide it; launching an app closes it.
- **Single instance**: `podium toggle` toggles the running instance through `GtkApplication` activation, `podium service` preloads the window without showing it, `podium quit` stops it. No pid files.

## Build

Requires GTK4 development files (4.14 or newer for the upcoming renderer) and Rust 1.88+.

```sh
# Arch / CachyOS
sudo pacman -S --needed base-devel gtk4

# Debian / Ubuntu
sudo apt install build-essential libgtk-4-dev

cargo build
cargo test

# Optional: overlay layer instead of a fullscreen window (needs libgtk4-layer-shell)
sudo pacman -S gtk4-layer-shell
cargo build --release -p podium --features layer-shell
```

See [docs/hotkey.md](docs/hotkey.md) for binding a key and for autostart.

## Run

```sh
# Show / hide the overlay (starts the launcher if it is not running)
cargo run -p podium --

# Toggle the running instance, preload for autostart, or stop it
cargo run -p podium -- toggle
cargo run -p podium -- service
cargo run -p podium -- quit

# List what was discovered
cargo run -p podium -- scan

# Explain what was filtered out and why
cargo run -p podium -- scan --verbose

# Machine readable snapshot
cargo run -p podium -- scan --json | jq '.entries[0]'

# Session, paths, counts and layout status
cargo run -p podium -- doctor

# Resolved pages, without a window
cargo run -p podium -- layout
```

## Layout

```
crates/
  podium-core/      pure Rust: XDG paths, desktop entries, exec parsing, scanner,
                    layout model, reconcile/resolve, persistence, search
  podium-platform/  Wayland session and compositor detection
  podium-ui/        GTK4 (debug shell today, custom grid next)
  podium/           CLI and binary
docs/
  launchnext-research.md   how LaunchNext does it, and what is worth copying
  tech-route.md            the platform constraints and the chosen architecture
```

The UI depends on the core, never the other way around. `podium-core` has no GTK dependency and its test suite runs headless.

## Design decisions

- **Wayland only.** No XWayland fallback, no X11 code paths. On compositors without `zwlr_layer_shell_v1` (GNOME) podium falls back to a plain fullscreen toplevel.
- **The wallpaper is drawn, not captured.** A launcher cannot read the desktop on Wayland; a cached, blurred wallpaper plus a scrim is visually equivalent to Launchpad and works everywhere.
- **Only the desktop id is persisted.** Names, icons and commands are re-read on every scan, so an application update never needs a migration.
- **Missing applications keep their slot.** Removing them would silently destroy the user's arrangement; they render as greyed-out placeholders instead.

## Roadmap

1. ~~Layer-shell overlay + `podium toggle` + single instance~~ (done; `GlobalShortcuts` portal registration still pending, compositor keybinds work today).
2. Custom paged grid widget (Gsk snapshot, spring physics, rubber-band paging).
3. Folders, drag & drop, icon texture cache.
4. Wallpaper blur + folder backdrop blur.
5. Pinyin search, icon theming polish, packaging (Flatpak, AUR, deb).

See [docs/tech-route.md](docs/tech-route.md) for the reasoning behind these choices.
