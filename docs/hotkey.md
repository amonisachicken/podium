# 全局唤起（hotkey）

podium 自己**不抓键盘**：由合成器或桌面把快捷键映射到 `podium-launcher toggle`。这不是偷懒，是 Wayland 的现实：

- 没有跨合成器的全局热键协议；
- `org.freedesktop.portal.GlobalShortcuts` 在 GNOME 48+、KDE 6+ 可用，但在 niri / Hyprland / sway 上通常仍要求用户在合成器配置里确认一次；
- Pantheon、旧版 GNOME、以及大部分轻量合成器根本没有可用的 portal 后端。

把绑定交给合成器，行为最可预测、权限最小，也不会因为 portal 后端缺失而失效。

## 三种进程状态

| 命令 | 行为 |
|---|---|
| `podium-launcher service` | 预加载：创建窗口但不显示，进程常驻。放进登录自启动，第一次按快捷键就没有冷启动延迟 |
| `podium-launcher toggle` | 显示 / 隐藏（转发给已运行的实例；没有实例时会自己启动） |
| `podium-launcher quit` | 让运行中的实例退出 |

单实例由 `GtkApplication`（D-Bus 名 `dev.podium.Podium`）保证，不需要 pid 文件或锁。

> 如果按 [install.md](install.md) 做用户级安装，`~/.local/bin` 可能不在 `PATH` 里；自定义快捷键的
> 命令请写绝对路径，例如 `/home/你的用户名/.local/bin/podium-launcher toggle`；系统包安装时把路径换成 `/usr/bin/podium-launcher`。

## 绑定示例

### niri（`~/.config/niri/config.kdl`）

```kdl
binds {
    Mod+Space { spawn "podium" "toggle"; }
}
```

### Hyprland（`~/.config/hypr/hyprland.conf`）

```ini
bind = SUPER, Space, exec, podium-launcher toggle
```

### Sway / labwc / river（`~/.config/sway/config`）

```
bindsym $mod+space exec podium-launcher toggle
```

### KDE Plasma

系统设置 → 快捷键 → 添加命令 → 命令填 `podium-launcher toggle`，绑定任意键。

### GNOME / Pantheon / 其他 GNOME 系

设置 → 键盘 → 自定义快捷键 → 命令填 `podium-launcher toggle`。

> GNOME 没有 layer-shell，podium 会退化成全屏窗口（见下文）。

## 登录自启动（可选）

冷启动（扫描 + 创建窗口）大约几百毫秒；想做到「按下即出」，让 podium 常驻：

```ini
# ~/.config/systemd/user/podium-launcher.service
[Unit]
Description=podium launcher
PartOf=graphical-session.target
After=graphical-session.target

[Service]
ExecStart=%h/.local/bin/podium-launcher service
Restart=on-failure

[Install]
WantedBy=graphical-session.target
```

```sh
systemctl --user daemon-reload
systemctl --user enable --now podium-launcher.service
```

或者直接写进合成器的 autostart：

```sh
podium-launcher service &
```

## 验证

```sh
PODIUM_DEBUG=1 podium-launcher service &   # 后台
PODIUM_DEBUG=1 podium-launcher toggle      # 显示
podium-launcher toggle                     # 隐藏
podium-launcher quit                       # 退出
```

`PODIUM_DEBUG=1` 会把 overlay 模式（`LayerShell` / `Fullscreen`）和显隐事件打到 stderr。

## layer-shell

在支持 `zwlr_layer_shell_v1` 的合成器（niri、sway、Hyprland、river、labwc、KWin 6）上，podium 会使用 overlay 层 + 独占键盘焦点，而不是全屏窗口：

```sh
# 1. 安装 C 库
sudo pacman -S gtk4-layer-shell     # Arch
sudo apt install libgtk4-layer-shell0  # Debian/Ubuntu（包名可能不同）

# 2. 带 feature 构建
cargo build --release -p podium --features layer-shell
```

运行时如果合成器不支持该协议（GNOME、Pantheon），会自动退回全屏 toplevel，**不需要重新编译**。没有安装 C 库的用户可以用默认构建，功能不受影响（除了没有 overlay 层）。
