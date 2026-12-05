# Podium

<img src="assets/podium-256.png" width="96" align="right" alt="Podium icon">

Podium is a macOS Launchpad-style (pre-Tahoe) application launcher for Wayland desktops, written in Rust with GTK4.

![podium showing the first page of the grid](docs/screenshot.png)

![an open folder](docs/screenshot-folder.png)

![renaming a folder inline](docs/screenshot-rename.png)

> **Status: feature-complete for daily use.** The launcher runs as an on-demand overlay with search (including Chinese pinyin), folders, drag and drop, cross-page dragging, GPU-blurred wallpaper, a frosted-glass folder panel, Pantheon dock integration and a settings file. Remaining work is platform coverage and packaging (see the roadmap).

## What works today

- **Application discovery** across `$XDG_DATA_HOME/applications`, every `$XDG_DATA_DIRS` entry, and the Flatpak/Snap export directories, with correct desktop-id precedence (`kde/foo.desktop` becomes `kde4-foo.desktop`, first root wins).
- **Desktop entry parsing** with localized `Name[zh_CN]` resolution, escapes, list values, `Exec` field code handling, and the filters that matter in practice (`Type`, `Hidden`, `NoDisplay`, `TryExec`, optional `OnlyShowIn`/`NotShowIn`).
- **Layout model** (`app | folder | empty` slots, one level of folders), derived pagination (7x5 classic grid, scaled down on small displays), reconciliation that never drops the position of an uninstalled app and never reorders the user's arrangement.
- **Persistence** to `$XDG_CONFIG_HOME/podium/layout.json` with atomic writes and schema versioning.
- **Search scoring** (exact / prefix / word prefix / acronym / subsequence / substring, multi-word queries). Chinese names also match through full pinyin and initials, including heteronym readings (乐 → le/yue), so `wyyy`, `wangyiyunyinyue` or `yinyue` find 网易云音乐; direct name matches rank above transliterations.
- **Wayland session detection** (niri, Hyprland, Sway, KDE, GNOME) and the overlay strategy decision (layer-shell vs fullscreen fallback).
- **Wallpaper backdrop**: finds the session wallpaper (`PODIUM_WALLPAPER`, then GNOME/Pantheon gsettings, KDE's appletsrc, sway/i3 `bg`), blurs it once into a texture with a `GskBlurNode` (GPU: Vulkan or NGL) and draws it cover-cropped under a dark scrim, fading in on show. The texture is rebuilt when the wallpaper file or the window size changes. With no wallpaper the launcher keeps its dark backdrop.
- **On-demand overlay**: a decorationless window anchored to every edge on the layer-shell overlay layer with exclusive keyboard focus (niri/sway/Hyprland/KWin), or a fullscreen toplevel where layer-shell is unavailable (GNOME/Pantheon). Escape, the compositor close button and launching an app hide it; on layer-shell it also hides when it loses focus, while the fullscreen fallback stays open (the focus hand-off is unreliable there).
- **Single instance**: `podium-launcher toggle` toggles the running instance through `GtkApplication` activation, `podium-launcher service` preloads the window without showing it, `podium-launcher quit` stops it. No pid files.
- **Custom paged grid**: a `GtkWidget` that paints icons and labels with Gsk render nodes (cached per size), a 7x5 grid from the monitor size, exponential page snapping, page dots, hover and keyboard selection, and a search filter that flattens folders into ranked results. Touchpad scrolling follows the fingers so the transition between pages is visible, then snaps at 15% of a page (or on a flick); a mouse wheel is one notch per page. Swiping past the first or last page gives a small resisted overshoot (the wheel nudges the edge and bounces back), so the ends feel like they cannot move further. Page changes ease out with LaunchNext's exponential decay (14% per 60 Hz frame, ~0.9 s from half a page), and the page dots below the grid are clickable for jumping straight to a page. While dragging, holding the pointer at the window edge for 0.8 s flips a page so an icon can be moved across pages.
- **Application menu**: right-clicking an application (also in search results) offers **Open**, **Show in Files**, **Copy Launch Command**, and **Keep in Dock** when the Pantheon dock is available. Folder menus offer open, rename and dissolve.
- **Localization**: the UI follows the session locale and ships English and Simplified Chinese; override it with `PODIUM_LANG=en` or `PODIUM_LANG=zh`.
- **Bottom return strip**: a 120 px empty band at the bottom keeps the page dots clear of the edge; clicking anywhere in it hides the launcher and returns to the desktop.
- **Pantheon dock integration**: right-clicking an application offers **Keep in Dock** when the Pantheon dock is available. It calls the dock's `io.elementary.dock.items.AddLauncher` D-Bus method, which adds the icon live and lets the dock persist its own `launchers` list (writing that GSettings key directly is only a fallback for when the dock is not running, because the dock reads it at startup and never watches it). Unpinning from podium is intentionally left out. (Plank pinning for X11 is archived in `docs/archive/plank.rs` for a future podium-x11.)
- **Custom search field**: a Gsk-drawn translucent rounded chrome with a stroked magnifier and a transparent `GtkEntry` on top, so the field looks like macOS 11-15 Launchpad instead of a themed GTK entry. Its styling sits in a widget provider above user-theme priority, which also removes the accent focus ring that user themes like WhiteSur draw.
- **Keyboard driven**: arrows move the selection (and flip pages at the edges), PageUp/PageDown flip pages, Enter launches, Escape clears the search, then closes an open folder, then hides. Typing goes straight to the search field. Clicking empty space closes the launcher; releasing a drag never launches the dragged icon.
- **Drag and drop**: pick up an icon and the other tiles make room; drop anywhere on another icon's tile to merge both into a folder (the tile stays put, so it cannot dodge the pointer), drop onto a folder to add to it, or drop in the gaps between tiles to reorder (the insertion preview appears after 150 ms of rest). Displaced neighbours slide to their new cell with LaunchNext's 0.45 s cubic-bezier motion. Every change is written to the layout immediately.
- **Folders**: a folder tile previews up to four applications; clicking it opens a panel with its own 5x3 grid, page dots and keyboard navigation. Right-click a folder to open, rename or dissolve it; renaming (also by clicking the folder title) switches to an inline editor that commits on Enter or a click outside. Dissolving returns its applications to the grid. Drag applications inside a folder to reorder them; dragging one past the panel closes the folder and keeps it under the pointer, so it can be reordered or merged into a new folder at the top level without letting go. Right-click a folder to open, rename or dissolve it (the applications return to the grid); a folder that loses its last application disappears. Escape or a click outside closes the panel with the zoom animation.

## Build

Requires GTK4 development files (4.14 or newer) and Rust 1.88+.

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

The binary is `target/release/podium-launcher`.

See [docs/hotkey.md](docs/hotkey.md) for binding a key and for autostart.

## Install

One command, user-local, no sudo:

```sh
curl -fsSL https://raw.githubusercontent.com/amonisachicken/podium/main/install.sh | sh
```

It installs `~/.local/bin/podium-launcher`, an application-menu entry, icons and an autostart
preload. Pass `--no-autostart` to skip the preload, or `--uninstall` to remove it:

```sh
curl -fsSL https://raw.githubusercontent.com/amonisachicken/podium/main/install.sh | sh -s -- --uninstall
```

The prebuilt release targets GTK 4.14+ and is built **without** the optional `layer-shell` feature
(portable across distributions), so it falls back to a fullscreen window. Build with
`--features layer-shell` for the overlay layer on niri/sway/Hyprland.

For the installed file layout, source build, hotkey setup, verification and removal, see
[docs/install.md](docs/install.md).

## Configuration

After changing a `.desktop` file or an icon image, see [docs/refresh.md](docs/refresh.md) for
what needs a rescan and what needs a process restart.

Settings live in `$XDG_CONFIG_HOME/podium/settings.toml` (usually `~/.config/podium/settings.toml`).
The file is created with the defaults on first run; every key is optional and out-of-range values are
clamped. Restart the launcher (`podium-launcher quit`, then start it again) after editing. `podium-launcher doctor`
prints the path.

```toml
[scroll]
units_per_page = 3000.0   # scroll units per page during a touchpad gesture
snap_threshold = 0.05     # release past this fraction of a page snaps over
flick_velocity = 0.05

[animation]
page_convergence = 0.14   # fraction of the remaining distance per 60 Hz frame
icon_slide_ms = 450       # neighbours sliding to their new cell
folder_zoom_ms = 240      # folder open/close zoom

[edge]
overshoot = 0.03          # give past the first/last page (page fractions)
resistance = 0.08         # resistance while pushing past the edge
bounce_ms = 480           # wheel bounce at the edges

[drag]
move_threshold = 6.0      # below this a press is a click
insert_delay_ms = 150     # stable hover before neighbours make room
edge_flip_ms = 800        # hold time at the edge before flipping a page

[search]
width = 420
height = 40
radius = 16.0

[wallpaper]
blur_radius = 64.0
scrim_alpha = 0.55

[window]
bottom_inset = 120       # empty click-to-return strip at the bottom (logical px)
```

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

> The launcher is a daemon: hiding the overlay (Escape, focus loss) keeps the
> process alive so the next toggle is instant. Run `podium-launcher quit` or press
> `Ctrl+C` to stop a `cargo run` session.
>
> If a `podium` instance is already running, `cargo run` toggles that instance
> instead of starting a new one — run `pkill -x podium` after rebuilding if you
> want to be sure you are looking at fresh code.

### Debug aids

| Variable | Effect |
|---|---|
| `PODIUM_LANG=zh` / `PODIUM_LANG=en` | force the UI language instead of following the locale |
| `PODIUM_DEBUG=1` | print overlay mode, GSK renderer, wallpaper path, grid size, page changes and startup timings (scan → window → first frame) |
| `PODIUM_FPS=1` | draw a live FPS / frame-time overlay in the top-right corner |
| `PODIUM_WALLPAPER=/path.jpg` | use this image instead of the detected wallpaper |
| `PODIUM_NO_AUTO_HIDE=1` | keep the overlay open when it loses focus (test environments) |
| `PODIUM_SCREENSHOT=/tmp/podium.png` | render the window to a PNG after showing and exit |
| `PODIUM_OPEN_FOLDER=<index>` | open the folder at that top-level index on startup (visual checks) |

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
  layout-format.md         why the layout is a flat JSON list and what to use if that changes
  hotkey.md                binding a key and starting podium at login
  refresh.md               refreshing apps and icons after desktop/theme changes
```

The UI depends on the core, never the other way around. `podium-core` has no GTK dependency and its test suite runs headless.

## Design decisions

- **Wayland only.** No XWayland fallback, no X11 code paths. On compositors without `zwlr_layer_shell_v1` (GNOME) podium falls back to a plain fullscreen toplevel.
- **The wallpaper is drawn, not captured.** A launcher cannot read the desktop on Wayland; a cached, blurred wallpaper plus a scrim is visually equivalent to Launchpad and works everywhere.
- **Only the desktop id is persisted.** Names, icons and commands are re-read on every scan, so an application update never needs a migration.
- **Missing applications keep their slot.** Removing them would silently destroy the user's arrangement; they render as greyed-out placeholders instead.

## Roadmap

1. ~~Layer-shell overlay + `podium-launcher toggle` + single instance~~ (done; `GlobalShortcuts` portal registration still pending, compositor keybinds work today).
2. ~~Custom paged grid widget (Gsk render nodes, spring page snapping, search)~~ (done).
3. ~~Folders and drag & drop~~ (done, including rename/delete, in-folder reordering, dragging out and cross-page drag in the main grid).
4. ~~Wallpaper blur + folder glass backdrop~~ (done: GPU `GskBlurNode` for the wallpaper, the same texture behind a rounded clip for the folder panel).
5. ~~Settings file~~ (done: `settings.toml` with every tuned constant).
6. ~~Pinyin search~~ (done), ~~application menu + Chinese i18n~~ (done), ~~GitHub release + curl installer~~ (done), ~~Pantheon dock experiment~~ (archived in `docs/archive/pantheon-dock.md`); multi-monitor, AUR (registration paused), Flatpak and deb/rpm remain.

See [docs/tech-route.md](docs/tech-route.md) for the reasoning behind these choices.
