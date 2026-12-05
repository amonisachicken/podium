# Podium

<img src="assets/podium-256.png" width="96" align="right" alt="Podium icon">

Podium is a macOS Launchpad-style (pre-Tahoe) application launcher for Wayland desktops, written in
Rust with GTK4.

![podium showing the first page of the grid](docs/screenshot.png)

![an open folder](docs/screenshot-folder.png)

![renaming a folder inline](docs/screenshot-rename.png)

> **Status: feature-complete for daily use.** The launcher runs as an on-demand overlay with search
> (including Chinese pinyin), folders, drag and drop, cross-page dragging, a GPU-blurred wallpaper,
> a frosted-glass folder panel and a settings file. Development notes, debug aids and the roadmap
> live in [docs/devlog.md](docs/devlog.md).

## Features

- **Launchpad-style grid**: seven columns per page, page dots, smooth spring paging and a live
  search field.
- **Search that understands Chinese**: full pinyin and initials, including heteronym readings, so
  `wyyy`, `wangyiyunyinyue` or `yinyue` find 网易云音乐.
- **Folders**: click a folder to open it, drag icons in or out, and rename the folder inline by
  clicking its title.
- **Drag and drop**: reorder icons, drop onto another icon to create a folder, and drag across pages
  by holding at the screen edge.
- **Keyboard support**: arrows, PageUp/PageDown, Enter, Escape and type-to-search.
- **Real desktop wallpaper**: Podium finds your wallpaper and blurs it behind the grid, with a
  frosted-glass folder panel.
- **Wayland native**: layer-shell overlay on niri/sway/Hyprland/KWin, fullscreen fallback on
  GNOME/Pantheon. No X11 code paths.
- **Application menu**: Open, Show in Files, Copy Launch Command, and Keep in Dock on Pantheon.
- **English and Simplified Chinese** UI, following the session locale.
- **Bottom return strip**: a 120 px empty strip at the bottom; click it to return to the desktop.
- **Single instance**: `podium-launcher toggle` shows or hides the running launcher;
  `podium-launcher service` preloads it at login.

## Install

One command, user-local, no sudo:

```sh
curl -fsSL https://raw.githubusercontent.com/amonisachicken/podium/main/install.sh | sh
```

This installs `~/.local/bin/podium-launcher`, an application-menu entry, icons, AppStream metadata
and an autostart preload. Pass `--no-autostart` to skip the preload, or `--uninstall` to remove it:

```sh
curl -fsSL https://raw.githubusercontent.com/amonisachicken/podium/main/install.sh | sh -s -- --uninstall
```

The prebuilt release targets GTK 4.14+ and is built **without** the optional `layer-shell` feature
(so it works across distributions); it falls back to a fullscreen window. Build with
`--features layer-shell` for the overlay layer on niri/sway/Hyprland.

See [docs/install.md](docs/install.md) for the installed file layout, source installation and
removal.

## Build from source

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

## Usage

```sh
podium-launcher toggle    # show or hide the launcher (starts it if needed)
podium-launcher service   # preload without showing (for autostart)
podium-launcher quit      # stop the running instance
podium-launcher scan      # list discovered applications
podium-launcher doctor    # print session, paths and diagnostics
podium-launcher layout    # print resolved pages
```

When Podium is installed by `install.sh`, the binary lives in `~/.local/bin`, which may not be on
your `PATH`; use `~/.local/bin/podium-launcher` or add that directory to `PATH`.

Bind a key to `~/.local/bin/podium-launcher toggle` in your desktop settings (for example
Super+Space). See [docs/hotkey.md](docs/hotkey.md) for compositor-specific examples.

After changing a `.desktop` file or an icon image, see [docs/refresh.md](docs/refresh.md) for when a
rescan is enough and when Podium needs a restart.

## Configuration

Settings live in `$XDG_CONFIG_HOME/podium/settings.toml` (usually `~/.config/podium/settings.toml`).
The file is created on first run with a comment above every key; every key is optional and
out-of-range values are clamped. Restart the launcher after editing.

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

## Documentation

- [Installation and source build](docs/install.md)
- [Global hotkey and autostart](docs/hotkey.md)
- [Refreshing applications and icons](docs/refresh.md)
- [Development log: implementation notes, debug aids, roadmap](docs/devlog.md)
- [Architecture and platform constraints](docs/tech-route.md)
- [Layout file format](docs/layout-format.md)
