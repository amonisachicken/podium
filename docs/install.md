# 安装 Podium

## 一键安装（推荐，无需 sudo）

```sh
curl -fsSL https://raw.githubusercontent.com/amonisachicken/podium/main/install.sh | sh
```

脚本会从最新的 GitHub Release 下载压缩包，校验 SHA-256，然后安装到当前用户：

| 内容 | 路径 |
|---|---|
| 可执行文件 | `~/.local/bin/podium-launcher` |
| 应用菜单项 | `~/.local/share/applications/dev.podium.Podium.desktop` |
| 图标 | `~/.local/share/icons/hicolor/*/apps/dev.podium.Podium.*` |
| AppStream 元数据 | `~/.local/share/metainfo/dev.podium.Podium.metainfo.xml` |
| 登录自启动 | `~/.config/autostart/dev.podium.Podium.desktop`（预加载 `podium-launcher service`） |

可选参数：

```sh
# 不安装登录自启动
curl -fsSL https://raw.githubusercontent.com/amonisachicken/podium/main/install.sh | sh -s -- --no-autostart

# 卸载
curl -fsSL https://raw.githubusercontent.com/amonisachicken/podium/main/install.sh | sh -s -- --uninstall
```

预编译版本要求 GTK 4.14+，为了让更多发行版能直接运行，**没有编译可选的 layer-shell 特性**：
在 niri/sway/Hyprland 等支持 layer-shell 的合成器上会退回全屏窗口。想要 overlay 层，请从源码构建：

```sh
git clone https://github.com/amonisachicken/podium
cd podium
cargo build --release --features layer-shell
install -m 755 target/release/podium-launcher ~/.local/bin/podium-launcher
```

## 使用

- 应用菜单里搜索 “Podium” 或「启动台」；
- 命令行：`~/.local/bin/podium-launcher toggle`（`~/.local/bin` 不在 PATH 时可写绝对路径）；
- 全局快捷键：系统设置 → 键盘 → 自定义快捷键，命令填
  `/home/你的用户名/.local/bin/podium-launcher toggle`，例如绑定 `Super+Space`；
- 登录自启动已默认安装；不需要时删除 `~/.config/autostart/dev.podium.Podium.desktop`。

## 验证

```sh
~/.local/bin/podium-launcher doctor
desktop-file-validate ~/.local/share/applications/dev.podium.Podium.desktop
```

## 升级

重新执行一键安装即可；脚本会先让旧实例退出，再替换二进制。

## 历史说明

旧版本的用户级安装使用 `~/.local/bin/podium`。如果仍保留该文件，可以删除它，并把快捷键命令改为
`~/.local/bin/podium-launcher`。
