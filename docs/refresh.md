# 刷新应用与图标

Podium 启动时会扫描应用，**每次显示启动台前也会重新扫描一次**（约 6–7ms）。但图标渲染节点
（`GskRenderNode`）只缓存在当前进程里，没有磁盘缓存，所以不同改动需要的操作不一样。

## 新增 `.desktop`

不需要重启。关闭再打开启动台即可；如果新应用不在当前页，Podium 会自动跳到它所在的页。

## 删除 `.desktop`

关闭再打开启动台后，扫描会更新；但 Podium **有意保留缺失应用的槽位**，所以它会变成灰色占位图标，
而不是自动消失。重启也不会删除这个槽位。

如果希望它从布局中彻底移除：

```sh
podium-launcher quit
cp ~/.config/podium/layout.json ~/.config/podium/layout.json.bak
$EDITOR ~/.config/podium/layout.json
```

删除对应的 `{"kind":"app","id":"xxx.desktop"}`；如果它在文件夹里，也要从 `folder.items` 中删除。
保存后重新启动 Podium。直接删除整个 `layout.json` 会重置全部排列，只建议在愿意重新整理时使用。

## 修改图标

- `.desktop` 中的 `Icon=` 改成了**新的名字或路径**：关闭再打开启动台即可，新的缓存键会重新加载；
- 仍是**同一个名字/同一个文件**，只改了图片内容：必须重启 Podium 进程。图标缓存在进程内，
  没有缓存目录可以清；
- 如果重启后仍是旧图，可能是主题的图标缓存问题：

```sh
gtk-update-icon-cache -f -t ~/.local/share/icons/hicolor
gtk-update-icon-cache -f -t ~/.local/share/icons/WhiteSur-light
podium-launcher quit
```

## 重启 Podium

用户级安装（本仓库的 `install.sh`）：

```sh
~/.local/bin/podium-launcher quit
~/.local/bin/podium-launcher service >/dev/null 2>&1 &
```

如果不想预加载，执行 `podium-launcher quit` 后直接按快捷键/点应用菜单即可，下一次启动会重新扫描
并重新加载图标。

发行版包安装时，二进制通常在 `PATH` 中，直接运行 `podium-launcher` 即可。

## 诊断

```sh
podium-launcher doctor
```

会打印布局路径、设置路径、应用数量、扫描排除项和当前 overlay 策略。

## 以后

如果希望不退出进程就强制重扫并清空图标缓存，可以增加一个 `podium-launcher refresh` 的 IPC 命令；
当前版本没有这个命令，重启进程是可靠的做法。
