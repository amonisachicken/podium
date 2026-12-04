# 安装到本机（用户级）

本机采用**用户级安装**，不需要 root：二进制放在 `~/.local/bin`，桌面项、图标和自启动项都放在
XDG 用户目录里。

## 文件布局

| 用途 | 路径 |
|---|---|
| 可执行文件 | `~/.local/bin/podium` |
| 桌面项（应用菜单/启动器） | `~/.local/share/applications/dev.podium.Podium.desktop` |
| 图标 | `~/.local/share/icons/hicolor/{32x32,64x64,128x128,256x256,512x512}/apps/dev.podium.Podium.png`、`scalable/apps/dev.podium.Podium.svg` |
| 登录自启动 | `~/.config/autostart/dev.podium.Podium.desktop`（执行 `podium service`，静默预加载） |
| 配置/布局 | `~/.config/podium/settings.toml`、`layout.json` |

## 重新安装 / 升级

```sh
cd ~/deve/podium
cargo build --release -p podium --features layer-shell
install -m 755 target/release/podium ~/.local/bin/podium

# 图标（版本更新后重跑）
for size in 32 64 128 256 512; do
  cp assets/podium-$size.png ~/.local/share/icons/hicolor/${size}x${size}/apps/dev.podium.Podium.png
done
cp assets/podium.svg ~/.local/share/icons/hicolor/scalable/apps/dev.podium.Podium.svg
gtk-update-icon-cache -f -t ~/.local/share/icons/hicolor || true
update-desktop-database ~/.local/share/applications 2>/dev/null || true
```

`--features layer-shell` 在支持的合成器（niri/sway/Hyprland 等）上使用 overlay 层；在不支持
layer-shell 的会话（本机 Pantheon）会自动退化为全屏窗口。

## 使用

- **应用菜单**：搜索 “Podium” 或「启动台」，点击图标即可显示（`podium toggle`）。
- **命令行**：`~/.local/bin/podium toggle`（本机 `~/.local/bin` 不在 PATH 中，所以用绝对路径，
  或自行把它加入 PATH）。
- **全局快捷键**：系统设置 → 键盘 → 自定义快捷键 → 命令填
  `/home/amon/.local/bin/podium toggle`，绑定例如 `Super+Space`。
  （podium 不抓键盘，快捷键完全交给桌面环境，详见 `docs/hotkey.md`。）
- **登录自启动**：已安装 `~/.config/autostart/dev.podium.Podium.desktop`，登录时执行
  `podium service` 预加载，第一次按快捷键无冷启动延迟。不需要的话直接删除该文件即可。

## 验证

```sh
~/.local/bin/podium doctor
desktop-file-validate ~/.local/share/applications/dev.podium.Podium.desktop
~/.local/bin/podium service &      # 预加载
~/.local/bin/podium toggle         # 显示
~/.local/bin/podium quit           # 退出
```

图标查找可用：

```sh
python3 - <<'EOF'
import gi; gi.require_version("Gtk","4.0")
from gi.repository import Gtk, Gdk
Gtk.init()
print(Gtk.IconTheme.get_for_display(Gdk.Display.get_default()).has_icon("dev.podium.Podium"))
EOF
```

## 卸载

```sh
rm -f ~/.local/bin/podium
rm -f ~/.local/share/applications/dev.podium.Podium.desktop
rm -f ~/.config/autostart/dev.podium.Podium.desktop
rm -f ~/.local/share/icons/hicolor/*/apps/dev.podium.Podium.*
gtk-update-icon-cache -f -t ~/.local/share/icons/hicolor || true
# 可选：删掉配置与布局
# rm -rf ~/.config/podium
```
