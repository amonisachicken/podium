# podium：Linux 平台技术路线建议

> 目标：复刻 macOS 15 之前（非 Tahoe）的经典 Launchpad —— 全屏壁纸模糊背景、7×5 图标页、翻页、拖拽排序、拖拽成文件夹、模糊搜索、一键唤起。
> 前提：优先 Rust；允许「Rust 为核心 + 其他技术做外壳」的混合方案。
> 本文结论基于 2026-12 的软件版本（GTK 4.24 / libadwaita 1.10 / niri 26.04 / KWin 6.6）。

---

## 0. 结论先行

**推荐路线：Rust 为核心 + GTK4/libadwaita 做外壳与自绘网格。**

理由不是「GTK 好看」，而是这个产品真正难的三件事恰好都在 GTK 的舒适区：

1. **中文/日文输入法**（搜索框）——Wayland 下走 `text-input-v3`，GTK 是目前除 Qt 外唯一「开箱即用且生态完整」的选择；纯 Rust 框架（iced/egui/slint）在这一项上仍是短板。
2. **图标与应用发现**——`GIO` 的 `DesktopAppInfo` + `GtkIconTheme` 直接覆盖 `.desktop` 规范、本地化 Name、`DBusActivatable`、`Terminal=true`、icon theme 查找、Flatpak/Snap 导出目录的全部边角；纯 Rust 要自己实现一套 freedesktop 规范（能做，但没必要一次踩完）。
3. **覆盖层**——`gtk4-layer-shell` 是 Wayland overlay 的成熟方案（anyrun 就是这么做的），GTK4 的 frame clock 也能稳定跑 120Hz 自绘。

代价是：**模糊、弹簧、玻璃这些「视觉溢价」在 GTK 里没有现成组件，必须自己写**。这部分工作量是可控的（见 §5），而且这正是「高仿」的分水岭——反正用哪个框架都得自己调，GTK 只是少了现成的 `backdrop-filter`。

> 如果你更看重「动画与模糊的上限」而不是 Rust 纯度，**用 Qt6/QML 做外壳、Rust 做核心**会明显更省力（QML 的 `SpringAnimation` / `MultiEffect` / `ShaderEffectSource` 几乎是为这类 UI 生的）。但 Rust↔QML 的桥接（cxx-qt）会引入第三种语言与构建系统，长期维护成本更高。见 §3 的取舍。

**明确不建议**：Tauri/Web 前端、Flutter。理由见 §3。

---

## 1. 先把产品边界钉死

| 优先级 | 能力 | 说明 |
|---|---|---|
| **P0** | 扫描所有已安装应用（含 Flatpak/Snap） | 含本地化名称、去重、NoDisplay 过滤 |
| P0 | 全屏网格 + 分页 + 键盘/滚轮翻页 | 列行数自适应屏幕，7×5@1440p |
| P0 | 启动应用 | GIO 优先，终端应用要能起终端 |
| P0 | 全局唤起（热键）+ 单实例 toggle | 这是启动器的生命线 |
| P0 | 拖拽排序 + 布局持久化 | JSON 落盘，可导出/导入 |
| P0 | 文件夹：创建/重命名/解散/内部排序 | 拖到图标上停留 = 建文件夹 |
| P0 | 搜索：模糊 + 拼音/首字母 | 中文用户刚需 |
| P1 | 壁纸背景 + 模糊 + 压暗 | 决定「像不像」 |
| P1 | 多显示器 | 每屏独立 surface |
| P1 | 隐藏应用 / 自定义标题 / 自定义图标尺寸 | |
| P2 | 紧凑面板模式（非全屏） | LaunchNext 也有 |
| P2 | 触控板手势 / 热角 / CLI / TUI / 插件 | 后置 |
| P3 | 全局菜单、Dock 拖放、语音 | 不做 |

**不要**在第一版做：内置更新器、多语言、TUI、插件系统、设置界面全量（有 10 个开关足够）。

---

## 2. Linux 平台约束矩阵（决定架构的部分）

| 能力 | X11 | Wayland（wlroots 系：sway/Hyprland/niri/river/labwc） | KWin (Plasma 6) | GNOME (Mutter) |
|---|---|---|---|---|
| 全屏覆盖层 | 普通/override-redirect 窗口 | `zwlr_layer_shell_v1`（overlay 层） | 支持 layer-shell v5（实测） | **无 layer-shell** → 只能 fullscreen `xdg_toplevel` |
| 窗口定位/置顶 | 完全可控 | 客户端不能自定位（layer-shell 或全屏二选一） | 同左 | 同左 |
| 全局热键 | `XGrabKey` | GlobalShortcuts portal（wlroots 需在合成器配置里绑定一次） | portal（Plasma 6+） | portal（**GNOME 48+**） |
| 读取桌面内容 | 可以 | **不可以** | 不可以 | 不可以 |
| 键盘独占 | XGrabKeyboard | layer-shell `keyboard_interactivity=exclusive` | 同左 | 普通窗口焦点 |

由此推出三条硬约束：

1. **背景不能靠截屏**。不要做「截当前桌面 → 模糊」。改为「读壁纸文件 → 自己模糊 → 全屏铺底」。macOS 的观感本来就是「壁纸 + 强模糊 + 压暗」，这条降级几乎无损，而且顺带解决了多屏壁纸/动态壁纸（`org.gnome.desktop.background` / Plasma `~/.config/plasma-org.kde.plasma.desktop-appletsrc` / `swww`·`hyprpaper` 的缓存目录；再兜底是用户手动选图）。
2. **热键必须有三层兜底**：portal → 合成器 keybind 调 `podium-launcher toggle` → 托盘/菜单点开。wlroots 用户已经习惯在 `binds` 里写一行，给他们现成片段即可。
3. **GNOME 是一等公民但不是「完整体验」**：全屏 toplevel 可以做到视觉正确，但没有 layer-shell 的「浮在所有窗口之上、不占工作区」语义。可选方案是附带一个极薄的 GNOME Shell 扩展（仅做热键 + 唤起），把扩展做成可选安装项，不做硬依赖。

> 本机是 niri（Wayland + layer-shell），可以先把 niri/sway/Hyprland 跑通，再补 KDE，最后处理 GNOME。

---

## 3. UI 技术选型对比

| 方案 | 视觉上限 | 中文 IME | Wayland 覆盖层 | 应用发现/图标 | 打包体积/依赖 | 结论 |
|---|---|---|---|---|---|---|
| **Rust + gtk4-rs + libadwaita** | 高（自绘，需自己写模糊/弹簧） | ★★★★★ | ★★★★★（gtk4-layer-shell） | ★★★★★（GIO + IconTheme 现成） | 中（GTK 运行时） | **推荐** |
| Rust core + Qt6/QML | **最高**（`SpringAnimation`/`MultiEffect`/`ShaderEffectSource` 原生支持） | ★★★★★ | ★★★★★（layer-shell-qt） | ★★★★（QStandardPaths 手动，或 Rust 侧做） | 大（Qt 运行时） | 次选，视觉最省力 |
| iced + iced_layershell（纯 Rust） | 高（wgpu，着色器自由） | ★★☆（0.13 起有 IME，仍不成熟） | ★★★（iced_layershell） | ★★★（需自己实现 icon theme/desktop 解析） | 小-中 | 长期可考虑，MVP 不建议 |
| egui / eframe | 中高（好写，不好精修） | ★★（IME 有但不稳，候选窗定位差） | ★★★ | ★★ | 小 | 适合原型，不适合交付 |
| slint | 中（声明式，特效受限） | ★★★ | ★★★ | ★★ | 小 | 动画/模糊表达力不足 |
| **Quickshell（QML/JS）** | **最高**（`SpringAnimation`/`MultiEffect`/`ShaderEffectSource` 原生）；但语言不是 Rust | ★★★★★（QtWayland text-input） | ★★★★★（内建 layer-shell） | ★★★（`DesktopEntries` 现成，Flatpak/Snap 前缀需确认） | 大（Qt6 + quickshell 常驻进程） | 个人/rice 最优，**产品化最差**，见 §3.1 |
| Tauri（Web 前端） | 中高（CSS `backdrop-filter` 很好写） | ★★★★ | ★★★（需自建 layer-shell 桥） | ★★★★（Rust 侧） | 大（WebKitGTK） | 原型最快，长期不推荐：WebKitGTK 动画/合成一致性差、内存高、系统级常驻不可靠 |
| Flutter | 高 | ★★★★ | ★★ | ★★ | 大 | 偏离 Rust 且系统集成弱 |

**关键判断**：这个项目的 UI 不是「表单 + 列表」，而是「一帧一帧算出来的网格」。所以框架的「组件丰富度」几乎无用，真正要比的是 **自绘 API + 输入法 + 合成器集成 + 文本排版**。GTK4 在前三项都强，弱项（模糊、弹簧）各框架都一样弱，而它的 `GskRenderer::render_texture`（4.14+）和 `AdwSpringAnimation`（libadwaita 1.6+）刚好补上了离屏快照与弹簧这两块。

### 3.1 Quickshell 专项评估

Quickshell（v0.3.2，**LGPL-3.0**，Qt6/QML）确实是这个项目最「顺手」的工具：它内建 layer-shell 窗口（锚点、`keyboardFocus: Exclusive`、多屏）、`DesktopEntries` 单例（已过滤 Hidden/NoDisplay，给出 `command` 解析结果与 icon 名）、热重载、`qs ipc call` 远程调用。视觉上 Qt Quick 直接给了 `SpringAnimation`（spring/damping/velocity）、`MultiEffect`（模糊/阴影）、`ShaderEffectSource`（把任意子树渲染成纹理再模糊）——**恰好覆盖 Launchpad 最难的三个视觉点：弹性翻页、文件夹玻璃、实时背景模糊**，而且比 GTK 那条「render_texture + CPU box blur」的路子更自然。

所以它不是「不值一试」，而是**和 podium 的产品定位冲突**：

| 维度 | Quickshell 的现实 |
|---|---|
| 语言 | QML + JavaScript，**没有 Rust 绑定**；Rust 只能退到「外部常驻 daemon + IPC」，而拖拽/翻页这类高频交互必须留在 QML 侧 |
| 进程模型 | 设计上是「整场会话常驻的 shell」，不是被拉起的应用。为启动器做冷启动不现实（QML+Qt 初始化数百 ms），所以必须常驻；估算常驻内存 150–300MB，显著高于 GTK 版 |
| 交付形态 | 你交付的是「一份 QML 配置 + 一个 quickshell 进程」，不是二进制的 podium。没有单文件分发、没有常规 `.desktop` 集成、Flatpak 打包要把 quickshell 和 Qt 一起塞进去 |
| 依赖 | 对新 Qt 6 依赖较重（0.3.x 的发行版打包普遍要求 Qt 6.8+），旧发行版（如 Qt 6.4 的 Ubuntu 24.04）跑不起来；发行版包版本滞后，用户环境碎片化 |
| 生态稳定性 | 0.1 → 0.3.x 约两年，API 仍在快速演进；适合 ricing 圈，不适合承诺「装了就长期可用」的产品 |
| 平台覆盖 | Wayland 好、X11 可用；GNOME 无 layer-shell，同 GTK 一样只能全屏兜底 |
| 工程性 | 逻辑在 JS 里，**无类型、无可单测的核心**；200 个图标项用 QML 绑定要非常小心（`required property` + 不可变模型），否则会出现绑定风暴 |
| 它没省掉的工作 | 应用发现（Flatpak/Snap 前缀、去重、离线保护）、布局模型与持久化、拖拽建文件夹的语义、物理参数调校、搜索排序——全都要自己写，和 GTK 路线一模一样 |

**判断规则**：

- 如果 podium 的第一身份是「我的 niri/Hyprland 桌面上一个极致好看的启动台」，Quickshell 是**合理甚至更优**的选择，能省掉约一半的视觉工程量。
- 如果第一身份是「一个别人能装、能长期用、我想用 Rust 维护的 Linux 应用」，**不要**把它做成 Quickshell 配置。省下的只是窗口与动画样板，赔掉的是语言、进程模型和交付形态。

**如果仍然想用 Quickshell**，把风险控制在这三条上：

1. **逻辑外置**：`podium-core` 仍然是独立的 Rust daemon/CLI，拥有 layout、索引、搜索、持久化；QML 只做渲染 + 交互 + 乐观更新，动作通过本地 socket 提交。这样将来换壳（GTK/Qt/iced）时业务不用重写。
2. **锁定版本**：pin 住 quickshell 版本与 Qt 版本，别把热重载当发布路径；用 `quickshell ipc -p <config> call podium-launcher toggle` 做唤起。
3. **先做 2 天 spike**：7×5 网格 + 翻页 + 文件夹模糊 + 200 图标，量 fps / 内存 / 首次显示延迟；同时用 GTK 做同样的 spike。用数字而不是感觉来选。

---

## 4. 推荐架构

```
podium/
├── crates/
│   ├── podium-core/        # 纯 Rust，无 GTK 依赖，可单测
│   │   ├── entry.rs        # .desktop 扫描/解析/过滤/本地化/去重
│   │   ├── icon.rs         # Icon= 解析、icon theme 查找策略、缓存键
│   │   ├── model.rs        # Item{App,Folder,Empty,Missing}、Layout、分页
│   │   ├── discover.rs     # 快照式扫描 + 索引 + 离线保护 + 顺序保持
│   │   ├── search.rs       # 归一化/拼音/首字母/打分
│   │   ├── launch.rs       # LaunchSpec（Exec 展开、Terminal、DBus 激活）
│   │   ├── persist.rs      # layout.json + schema 版本 + 原子写
│   │   └── physics.rs      # 弹簧/回弹/动量（与 UI 无关的纯函数）
│   ├── podium-platform/    # 与桌面环境打交道
│   │   ├── session.rs      # 检测 X11/Wayland/DE、layer-shell 可用性
│   │   ├── hotkey/         # portal / X11 / compositor-bind 三层
│   │   ├── portal.rs       # ashpd: GlobalShortcuts, Background, Wallpaper
│   │   ├── wallpaper.rs    # 各 DE 的壁纸文件定位
│   │   └── single_instance.rs
│   ├── podium-ui/          # GTK4
│   │   ├── shell.rs        # gtk::Application、窗口/层表面、生命周期
│   │   ├── grid.rs         # 自绘网格 widget（核心，~1500 行）
│   │   ├── folder.rs       # 文件夹展开层
│   │   ├── searchbar.rs    # GtkEntry（IME 走这里）
│   │   ├── backdrop.rs     # 壁纸模糊 + 文件夹背景快照
│   │   └── settings.rs     # 最小设置页
│   └── podium/             # bin：参数解析、CLI 子命令、D-Bus 接口
└── data/                   # .desktop fixtures、壁纸、桌面环境配置片段
```

**数据流**（刻意做成 Elm 式，便于测试）：

```
扫描(后台线程) ──Snapshot──▶ core::discover 合并 ──▶ Layout(不可变快照)
                                                        │
                     UI 事件(拖拽/搜索/翻页) ──▶ Action ──┤
                                                        ▼
                                                  store.apply(Action) -> Layout'
                                                        │
                                             ui 只做 render(Layout')
```

- `podium-core` 里没有任何 GTK 类型，`cargo test` 可以直接覆盖扫描、排序、搜索、物理。
- UI 层只读 `Layout` 快照 + 发送 `Action`，不持有业务状态，避免 LaunchNext 那种 7k 行 Store 的泥潭。
- 不要在 UI 层做 `Rc<RefCell<...>>` 满天飞；一个 `Store` 足够，且只在主线程改。

---

## 5. 关键技术点怎么做

### 5.1 应用发现（Linux 版，比 macOS 复杂）

扫描根（按优先级去重，同名 desktop-id 先到先得）：

```
$XDG_DATA_HOME/applications
$XDG_DATA_DIRS/*/applications            # 通常 /usr/local/share, /usr/share
$XDG_DATA_HOME/flatpak/exports/share/applications
/var/lib/flatpak/exports/share/applications
/var/lib/snapd/desktop/applications
```

- 过滤：`Type != Application`、`Hidden=true`、`NoDisplay=true`、`OnlyShowIn`/`NotShowIn` 不匹配 `$XDG_CURRENT_DESKTOP`、`TryExec` 不可执行、`X-GNOME-Autostart-*`。
- 名称：`Name[zh_CN]` → `Name[zh]` → `Name`（按 `LANG` 解析）；`GenericName` 作为副标题进搜索。
- 解析建议：core 用 `freedesktop-desktop-entry` crate（纯 Rust、可测）；**启动**时再交给 GIO 的 `DesktopAppInfo`（只有它会正确处理 `DBusActivatable`、`Exec` 字段码、`Terminal=true`、`StartupNotify`）。这是「核心纯 Rust + 边界用系统库」的典型取舍，别为了纯度自己实现 Exec 展开。
- 去重键：`desktop-id`（文件名去 `.desktop`）；同一 app 的 Flatpak/native 双份是**两个不同 entry**，不要合并（用户可能都想要）。
- 监听：`inotify` 监听上述目录（`notify` crate），500ms 防抖后做一次「快照式重扫」；再加一个 30s 的兜底定时重扫（Flatpak 安装不一定会触发 inotify）。

**照搬 LaunchNext 的三条不变量**：路径是主键；扫描失败只降级不删除；顺序保持要单独写逻辑并写测试。

### 5.2 图标

- `Icon=` 是绝对路径 → 直接加载（注意 SVG）；否则 `GtkIconTheme::lookup_texture(name, size=128, scale)`，`flags=NONE`（不要 `USE_BUILTIN`），找不到就退 `application-x-executable`。
- 加载在后台线程做文件 IO，**纹理创建必须在主线程**（GTK 对象线程约束）。
- 缓存到 `$XDG_CACHE_HOME/podium/icons/<hash>.png`，key = (desktop-id, mtime, theme name, size, scale)。200 个 app 冷启动从 ~1.5s 降到 ~100ms。
- 只加载 128px（显示 72pt，2x=144 够用），别一次吃 256px×200。

### 5.3 网格渲染（核心工作量）

自定义 `gtk::Widget` 子类，`snapshot()` 里自己画：

```rust
fn snapshot(&self, snapshot: &gtk::Snapshot) {
    // 背景：预模糊壁纸纹理（整张，慢路径只做一次）
    snapshot.append_texture(&self.backdrop, &bounds);
    for (i, item) in layout.page(self.page).enumerate() {
        let r = self.cell_rect(i);                 // 含弹簧位移/缩放
        snapshot.save();
        snapshot.translate(&r.origin());
        snapshot.append_texture(&item.texture, &tex_bounds);   // 图标
        snapshot.append_layout(&item.label, &fg_color);        // pango 两行省略
        snapshot.restore();
    }
}
```

- 命中测试自己做（`pick` 在 4.16 才有且语义受限），指针事件统一进 `GestureDrag`/`GestureClick`/`EventControllerMotion`，和 CAGridView 一样集中在一个状态机里。
- 动画用 `widget.add_tick_callback()`，从 `FrameClock` 拿 `frame_time` 算 `dt`，跑自己的弹簧积分，然后 `queue_draw()`。这样 60/120/144Hz 都自适应。
- 文本用 `pango::Layout` 建一次、缓存、只改颜色，别每帧重建。
- 分页：一维 `items` + `per_page = cols*rows` 派生，翻页偏移是一个 `f64` 像素值，用物理量驱动，**不要用 `GtkStack` 切页**（切页做不出跟随手指的视差）。

### 5.4 物理参数（直接沿用 LaunchNext 调好的值）

| 场景 | 参数 |
|---|---|
| 松手吸附 | 速度阈值 30 px/s；用阻尼弹簧 `ζ=0.78, f=1.4`（≈2% 过冲） |
| 越界回弹 | `rubberBand(overscroll, limit = width*0.15~0.3)`，即 `d*(1 - 1/(d/limit*k+1))` 形式 |
| 拖拽换位 | 邻居位移用短弹簧（ζ≈0.9, 120–160ms） |
| 图标提拉 | 放大 1.08 + 投影增强 + 轻微跟随延迟（lerp 0.35） |
| 文件夹开合 | 320–360ms，先慢后快（`cubic-bezier(.32,.72,0,1)`），图标从格子位置飞到文件夹中心 |

### 5.5 背景模糊 + 文件夹「玻璃」

这是唯一需要一点图形技巧的地方，但**不需要 GL**：

1. **壁纸模糊（静态）**：读壁纸 → 缩到 1/6 → 3 遍 box blur（等价高斯）→ 生成 `GdkMemoryTexture` 并缓存。4K 图在 CPU 上约 10–20ms，只在换壁纸/换分辨率时做一次。再加一层 20–40% 不透明度的暗色 scrim，观感就和 macOS 一致。
2. **文件夹背景（动态，模糊的是网格自己）**：
   - `widget.snapshot()` 拿到 `RenderNode` → `renderer.render_texture(node, None)`（GTK 4.14+，本机 4.24 可用）得到当前页纹理；
   - 缩到 1/4 → box blur → 作为文件夹层背景；
   - 在打开动画期间每 2–3 帧刷新一次（反正已经糊了，1–2 帧延迟不可见），静止后停止刷新。实测成本 <1ms/次。
3. 可选增强：`GtkGLArea` + 双 Kawase 模糊做实时视差（拖页时背景跟着轻微位移），但这会引入 GL 与 GTK 渲染器混排的坑，**放到 P2**。

### 5.6 搜索

- 归一化：NFKD + 小写 + 去空白；
- 索引项：`name` 直接匹配，加 `pinyin`（空格分隔音节）、`pinyin_initials` 和
  `pinyin_alternatives`。转换用 `pinyin` crate（关闭 tone/compat，只开 plain + heteronym），
  多音字对每个歧义字生成一个替换变体（乐 → le/yue），最多 16 个；pinyin 命中扣 150 分、
  首字母扣 300 分，保证直接名字匹配优先；
- 打分照搬 LaunchNext 的梯度（1000 / 700 / 520 / 470 / 子序列 / 180），实测排序手感接近 Spotlight；
- 搜索框用 `GtkEntry`（IME、候选窗、选区、无障碍全部现成），**不要自绘输入框**；
- 结果用同一套网格渲染（只是换数据源），这样搜索态和网格态视觉连续，正是 Launchpad 的做法。

### 5.7 覆盖层与热键

```rust
// 伪代码
if gtk4_layer_shell::is_supported() {
    init_layer_shell();
    window.set_layer(Layer::Overlay);
    window.set_anchor(Edge::Top | Edge::Bottom | Edge::Left | Edge::Right);
    window.set_exclusive_zone(-1);
    window.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
} else {
    window.fullscreen();   // GNOME 兜底
}
```

- 热键优先级：`ashpd` GlobalShortcuts portal → `XGrabKey`（X11，用 `global-hotkey` crate）→ 提示用户把 `podium-launcher toggle` 绑到合成器（附 niri/sway/Hyprland/KDE/GNOME 片段）。
- 单实例：`GtkApplication` + `HANDLES_COMMAND_LINE`，命令行 `podium-launcher toggle` 通过 `g_application_activate` 或 D-Bus 通知已存在实例，保证「再按一次热键 = 关闭」。
- 关闭时机：`Esc`、焦点丢失（`notify::is-active` 为 false 延时 80ms 关闭）、点击空白处。

### 5.8 多显示器与缩放

- layer-shell 下每个 output 一个 surface，跟随鼠标所在屏；图标像素按 `GdkSurface::scale()` 生成纹理。
- 纯 toplevel 兜底时 Wayland 无法指定屏，接受「上次所在屏」的限制，并在设置里提供「固定显示器」。
- 列行数按可用逻辑尺寸算：`cols = clamp(width/160, 5, 8)`，默认目标 7×5；1080p 下退化为 6×4，避免图标被压得过小。

---

## 6. 里程碑（单人估算）

| 阶段 | 内容 | 工期 |
|---|---|---|
| M0 | workspace 骨架 + 扫描器 + 静态网格渲染 + 点击启动（普通窗口） | 1 周 |
| M1 | 分页/滚轮/键盘导航 + 搜索（含拼音与 IME） | 1 周 |
| M2 | 拖拽排序 + 布局持久化 + 文件夹（建/改名/解散/内部排序） | 1.5 周 |
| M3 | 覆盖层 + 热键三层兜底 + 单实例 + 多屏 | 1 周 |
| M4 | 视觉打磨：壁纸模糊、弹簧曲线、页指示器、文件夹玻璃、开合动画 | 1.5 周 |
| M5 | 打包（Flatpak/AUR/deb）、设置页、崩溃恢复、文档 | 1 周 |

≈ 6–7 周做出「能日常用」的 MVP；M4 之后才是真正决定口碑的部分，建议预留 2 倍时间。

---

## 7. 风险与对策

| 风险 | 概率 | 对策 |
|---|---|---|
| GNOME 无 layer-shell，体验有落差 | 高 | 全屏兜底 + 可选 Shell 扩展；文档写清楚 |
| wlroots 下 portal 热键需手动绑定 | 高 | 只绑定一次即可；安装向导里自动检测并给出配置片段 |
| GTK4 自绘网格性能不达标 | 中 | 先做 200 icons/120Hz 的 spike；纹理缓存 + 只重绘脏区 |
| 文件夹玻璃的实现走偏 | 中 | 用 `render_texture` 的离线方案，不做实时 GL；实在不行退化为「模糊壁纸 + 半透明」 |
| 图标加载冷启动慢 | 中 | PNG 缓存 + 渐进加载（先占位再替换，不需要动画） |
| `.desktop` 边角情况 | 中 | 用 GIO 兜底；建立真实 fixture 测试集 |
| 覆盖层抢焦点失败 / 输入不进来 | 中 | layer-shell `keyboard_interactivity` + `present()` + `grab_focus()`；GNOME 下 `set_focusable(true)` |
| 与合成器动画冲突（打开时窗口缩放） | 低 | 用自身动画；窗口本身保持无动画显示 |
| 启动器常驻内存过大 | 低 | 空闲时卸载图标纹理，只留布局与元数据 |

---

## 8. 如果改主意：三条备选路线

- **视觉优先（要 Rust）**：Rust 核心（`podium-core` 原样复用）+ Qt6/QML 外壳。QML 的 `SpringAnimation`、`MultiEffect`（自带 blur/shadow）、`ShaderEffectSource` 能把 M4 的工作量砍掉一半，`layer-shell-qt` 也成熟。代价：Rust↔QML 绑定（cxx-qt）与 Qt 打包体积。
- **视觉优先（不要 Rust）**：Quickshell 全栈 QML。见 §3.1——窗口、焦点、多屏、模糊、弹簧全部现成，迭代最快；代价是丢掉 Rust、变成常驻 shell 配置、交付形态受限。
- **纯 Rust 实验**：iced 0.13+ 配 `iced_layershell`。wgpu 直接写着色器模糊、120Hz 无压力，核心代码 100% Rust。代价：IME、无障碍、icon theme、字体回退都要自己补，MVP 大概多 2–3 周。

无论走哪条，**`podium-core` 的划分方式不变**——先把它写出来（纯 Rust、可测试），UI 换框架时不用重写业务。这也是为什么我建议「先定 core，再选壳」：core 一旦写成独立 daemon/库，Quickshell、GTK、QML 都只是可替换的前端。

---

## 9. 实施状态（M0 完成，2026-12-04）

```
crates/
  podium-core/      xdg · locale · desktop_file · exec · entry · scan
                    model · layout · persist · search          （70 个单元测试 + 2 个集成测试）
  podium-platform/  session（Wayland 检测、合成器识别、覆盖层策略）
  podium-ui/        GTK4 调试壳（GtkFlowBox 图标网格 + 搜索框 + GIO 启动）
  podium/           CLI：gui / scan / doctor / layout
```

**本机实测**（CachyOS，Wayland，`LANG=zh_CN.UTF-8`，GTK 4.24.2，GTK4 crate 0.11.5）：

| 指标 | 结果 |
|---|---|
| 扫描文件 | 256 个 `.desktop`（`/usr/share` 203 + `~/.local/share` 53） |
| 可见应用 | 130 |
| 排除 | 124（121 `NoDisplay`、3 `Hidden`） |
| 解析错误 | 0 |
| 扫描耗时 | < 10 ms（debug 构建，单线程） |
| 本地化 | 正确取到 `Name[zh_CN]`（如「文件」「Avahi SSH 服务器的浏览器」） |
| 分页 | 130 项 → 4 页（7×5） |

**已验证的行为**：desktop-id 多根优先级、子目录 id（`kde4/kate.desktop` → `kde4-kate.desktop`）、
符号链接跟随、`TryExec`/`Hidden`/`NoDisplay`/`Type` 过滤、布局 reconcile 不丢缺失应用、
JSON 原子写与 schema 拒绝、`podium-launcher scan | head` 不 panic。

**M1 已完成（2026-12-04）**：覆盖层窗口（layer-shell overlay + 全屏兜底）、`podium-launcher toggle` /
`service` / `quit`、`GtkApplication` 单实例、Escape/失焦/启动应用后自动隐藏、可选的
`layer-shell` Cargo feature。

**M2 已完成（2026-12-04）**：自绘分页网格 `PodiumGrid`（`GtkWidget` + `snapshot()` + 缓存的
`GskRenderNode`）、弹簧翻页、页指示点、鼠标悬停/键盘选中高亮、方向键/PageUp/Down/Enter、
实时搜索过滤（文件夹内容展平并按分数排序）、启动时 reconcile 后落盘。渲染验证走
`PODIUM_SCREENSHOT` 内部截图（本机 Gala 不支持 layer-shell，overlay 走全屏兜底）。

实现踩到的坑（都已修）：

- `gtk_icon_theme_lookup_icon` 传 fallback 列表时，若 fallback 图标存在于当前主题、而目标图标
  只存在于继承主题（Papirus），GTK 会优先返回 fallback——变成"所有图标都是齿轮"。改为
  `has_icon` 判断 + 不传 fallbacks。
- GTK4 的 `GtkSnapshot::append_cairo` 节点在本机渲染器上不出现，圆点/高亮改用
  `gsk::PathBuilder` + `append_fill` / `append_stroke`。
- `GtkSearchEntry`/`GtkEntry` 的白色底由内部 `text` 节点（及 elementary 主题的图标底）绘制，
  且 `rgba(0,0,0,0)` 会被主题的 baseline 盖住；只能用不透明色覆盖，并把搜索框换成无边框
  `GtkEntry`。搜索框的焦点描边与图标仍是主题行为，M4 换成自绘。

**M3 已完成（2026-12-04）**：拖拽排序（`GestureDrag`，拖动时邻居按目标位置重排）、拖到应用上
停留 450ms 合并成文件夹、拖到文件夹上加入、文件夹磁贴（最多 4 个迷你图标）、点击打开文件夹
面板（5×3 分页、Esc/点击面板外关闭）、每次改动立即落盘；core 增加 `move_item` /
`merge_into_folder` / `add_to_folder`。

网格几何按 LaunchNext 对齐：72pt 图标、11pt 标签（行高 = 字号 + 8）、图标与标签间距 6pt、
单元格间距 20/14、标签宽度 = 单元格 − 8 且单行截断。之前的标签偏移是「Pango 已按布局宽度居中，
又用 `pixel_size()` 二次居中」造成的，现在只靠布局宽度居中。

M3 的两个实现细节：

- 拖动中"空位"的索引要按 `merge ? 原索引 : 目标索引` 计算——否则重排后会用错位把相邻图标
  一起隐藏。
- `GestureDrag` 会抢占手势，用 `GestureClick` 的 `pressed` 清标志、`drag_begin` 置标志来
  区分"点击启动"和"拖动"。

**M3.1 文件夹补全（2026-12-04）**：右键文件夹菜单（打开/重命名/删除）、重命名对话框、
删除后应用按顺序回到网格、文件夹内拖拽排序、拖出面板回到网格（落在哪个格子就插到哪里，
否则追加）、空文件夹自动消失；core 增加 `rename_folder` / `remove_folder` /
`move_folder_item` / `eject_folder_item`，folder 面板按 id 跟踪而不是索引。

**焦点与自动隐藏（2026-12-04 修正）**：只在 `LayerShell` 模式下启用「失焦即隐藏」；全屏兜底下
焦点交接不可靠（窗口 map 时会先 active 再立刻失焦，或指针在别的窗口上就被抢走），会导致启动台
一闪而过。全屏模式改用 Escape / 关闭按钮 / `podium-launcher toggle` 隐藏。另外要求焦点至少保持 400ms
才允许触发隐藏，避免合成器配图过程中的抖动。

**翻页与跨页拖拽（2026-12-04）**：按 LaunchNext 的交互对齐——
- 滚动：跟手翻页。触摸板（`GDK_SCROLL_UNIT_SURFACE`）事件直接推进连续页位置（12 个滚动单位
  ≈ 一页，且限制在手势起始页 ±1 页以内），松手（150ms 无事件视为手势结束）时按 15% 页宽或
  甩动速度吸附到相邻页；滚轮（`GDK_SCROLL_UNIT_WHEEL`）一格一页。GTK 没有 NSEvent 的 phase，
  所以用手势静默超时近似结束点。
- 拖拽：指针停在窗口边缘 15pt 内，每隔 0.8s 翻一页（对应 LaunchNext 的 `edgeFlipMargin` /
  `autoFlipInterval`），翻页后目标格自动落在新页的首/末格；跨页松手用全局索引提交移动。

**翻页动画（2026-12-04）**：照搬 LaunchNext 的页面滚动动画——每 60Hz 帧按指数收敛剩余距离，
距目标不足 0.5px 时吸附（`PAGE_SCROLL_CONVERGENCE`、`PAGE_SCROLL_SNAP_PX = 0.5`），用 `dt` 做
帧率归一化。LaunchNext 原始值是 0.18/帧，在 120Hz 屏幕上实际只有约 0.3s；这里用 0.14（半页
约 0.9s）并把起步放缓。另外修了一个起步跳变：动画停止后 `last_frame_us` 可能是很久以前的，
重启时会按 50ms 上限积分，第一帧就吃掉 45% 的距离；现在启动动画时重置帧时钟、首帧按 1/120s
积分。页点可点击跳页（主网格与文件夹面板，命中区域是点所在那条约 28px 高的横条）。

**合并与排序的冲突（2026-12-04）**：按 macOS 启动台的行为区分——
- 指针落在**任意一个格子内**（图标、标签或格子留白）= 合并预览，**不重排**，目标原地不动并显示
  描边。格子内不再有插入预览，所以目标不会在指针下面滑动，这也是修复「拖到图标上建不了文件夹」
  的关键；
- 只有指针落在**格子之间的空隙**（列间距 20pt / 行间距 14pt）或网格外侧时才是插入预览，按指针
  在目标格左/右半边决定插在它之前还是之后；插入预览要**稳定停留 150ms** 才生效（对应 LaunchNext
  的 `hoverUpdateDelay`），快速划过不会让邻居疯狂让位；合并预览是即时的。
- 松手提交当前显示的预览（挂起的插入预览还没生效就松手，按当前显示的位置落点），不做二次命中。

**点击语义（2026-12-04）**：拖动结束后的 200ms 内忽略点击（同时保留 `suppress_click` 标志），
避免松手被当成点击启动图标——合成器/GTK 可能把点击的 released 排在 drag_end 之后。主网格空白
处点击通过 `on_dismiss` 回调关闭启动台；文件夹模式点面板外仍然是关闭文件夹，点面板内的空隙
不做任何事。

**壁纸与探针（2026-12-04）**：壁纸定位顺序为 `PODIUM_WALLPAPER` → GNOME/Pantheon gsettings
（`picture-uri-dark` / `picture-uri`）→ KDE `plasma-org.kde.plasma.desktop-appletsrc` 的
`Image=file://` → sway/i3 的 `output … bg`。加载后用 `GtkSnapshot::push_blur`（即 `GskBlurNode`）
在 GPU 上离屏渲染成纹理（本机实测走 `GskVulkanRenderer`，NGL 也有 blur shader），按 cover 裁剪
绘制并叠 55% 暗色遮罩，显示后 0.35s 淡入（截图辅助会等 1.2s 再截，避免拍到淡入中途）；没有壁纸时回退为纯暗色。纹理在启动时生成一次，
尺寸变化暂不重建。`PODIUM_FPS=1` 在右上角画 FPS/帧时间浮层，`PODIUM_DEBUG=1` 额外打印渲染器
类型和壁纸路径。

**邻居位移动画（2026-12-04）**：拖拽让位不再瞬移——每个图标按 key（app id / folder id）维护
动画状态，目标格变化后以 LaunchNext 的 0.45s `cubic-bezier(0.25, 1.0, 0.35, 1.0)` 滑到新位置；
拖拽期间 tick 持续运行，松手后动画自然收敛。

**文件夹面板跨页拖拽（2026-12-04）**：文件夹面板内拖拽时，指针停在面板网格区域的左右内缘
（图标区域之外的 36pt 内边距）0.8s 翻一页，目标自动落在新页首/末格；拖出面板仍然是移回主网格。
主网格和文件夹面板共用同一套边缘翻页计时。

**文件夹玻璃面板（2026-12-04）**：壁纸纹理生成后同时交给网格（`set_wallpaper`）。文件夹面板
不再是纯色遮罩，而是把同一张已模糊的壁纸按 cover 画进 `push_rounded_clip` 的圆角区域，叠
`append_outset_shadow` 的柔和投影和 10% 白色描边，再盖一层 42% 暗色 tint。因为纹理本身已经
在 GPU 上模糊过，面板每帧只是裁切贴图，没有额外的全屏模糊开销；没有壁纸时回退到原来的纯色面板。

**文件夹创建的刷新与拖拽预览（2026-12-04）**：`set_items` 之前只更新 `main_items`，主模式下
`rebuild_visible` 读的还是旧的 `state.items`，所以新建的文件夹要等打开/关闭另一个文件夹才出现；
现在主模式下同步更新 `items`。文件夹内拖拽也改成和主网格同一套：用 `reordered_while_dragging`
生成重排后的显示列表、隐藏插入位置、并在光标处绘制拖拽中的图标（之前 `draw_folder` 既没传重排
列表也没调用 `draw_drag`，图标会直接隐身）；插入位置同样换算成移除被拖项后的索引。

**内联重命名（2026-12-04）**：打开文件夹后单击标题，或从右键菜单选 Rename，都会进入同一个
内联编辑器：文件夹先打开（菜单路径会等缩放动画结束），标题隐藏，在标题位置弹出一个透明 popover，
里面是一个 `GtkEntry`（样式走 USER+100 的 display provider）。Enter 或点击编辑器外（popover
autohide）提交，Escape 取消；提交调用 `on_rename` → lib 的 `apply_rename` 写布局并刷新。旧的
独立重命名对话框、`modal_open` 计数和对应文案已删除。右键菜单打开文件夹时，folder 索引会用
stable id 在主布局中重新定位，避免搜索过滤后的索引错位。

**文件夹进出动画（2026-12-04）**：打开时面板从文件夹图标的矩形缩放展开到面板矩形（240ms
`ease-out-cubic`，同时淡入），关闭时反向缩回图标；根网格在动画期间按进度淡出/淡入（打开时
1→0，关闭时 0→1），动画结束后静止态背景仍是模糊壁纸。动画通过 tick 驱动，关闭动画期间保持
folder 模式但忽略点击，结束后才切回主网格。测试覆盖了 `lerp_rect`/`ease_out_cubic` 的端点与缓动。

**拖出文件夹继续拖拽（2026-12-04）**：文件夹内拖拽越过面板边界时，网格发出
`EjectToRootAndDrag`，lib 先把该应用从文件夹取出（插到指针所在的主网格位置），刷新数据，再让
网格以同一个指针位置开始一次主网格拖拽；因此可以在根层级继续排序或合并成新文件夹，松手即提交。
文件夹空掉时自动解散。转换时必须保留**按下点**（`start`），否则后续 GestureDrag 的相对 offset
会被加到已经偏移的起点上，图标会偏离指针约一个图标距离。

**自绘搜索栏（2026-12-04）**：用自定义 `SearchChrome`（Gsk 圆角矩形 + 描边 + 放大镜）做背景，
上面叠一个透明的 `GtkEntry` 负责输入/IME；相比直接给 Entry 套 CSS，这能精确控制 macOS 11-15 的
圆角、尺寸、占位符和图标位置。注意本机会话的主题 `WhiteSur-Light` 安装在
`~/.local/share/themes`，GTK 以 **USER** 优先级加载它，普通 APPLICATION 优先级的 display CSS
会被它覆盖（表现为输入框上仍有主题的蓝色 inset focus ring）；因此 Entry 的样式改用**挂在控件上的
widget provider**、优先级 `USER + 100`，去掉主题的边框/背景/焦点环，只保留文字、光标和选区。
CSS 解析错误会通过 `connect_parsing_error` 打印。搜索文字用 `#ffffff`、占位符 55% 白：Entry 的样式必须放在
**display provider** 上（而不是 widget provider），因为 widget provider 不会作用到 Entry 的
`text`/`placeholder`/`selection` 子节点，之前文字仍是主题的深色，只有显示层 provider 能盖住。

**Pantheon dock 集成（2026-12-04）**：原 Plank 集成已归档到 `docs/archive/plank.rs`（Plank 只支持
X11，留给以后的 podium-x11）。现在对接 elementary OS 8 / Pantheon 的 Wayland 版 dock。

关键点：dock 的 `AppSystem.load()` 只在**启动时**读一次 GSettings `io.elementary.dock` 的
`launchers`，之后并不监听该键，而且它自己的 `save_pinned` 会用内存模型覆盖这个键。所以直接写
GSettings 不会让运行中的 dock 更新，还会被下一次保存抹掉。正确做法是调用 dock 暴露的 D-Bus：

```
bus name:  io.elementary.dock
path:      /io/elementary/dock
interface: io.elementary.dock.items
method:    AddLauncher(s desktop_id)   # Vala 的 add_launcher 在总线上是 CamelCase
```

podium 右键菜单的 "Keep in Dock" 先走 `AddLauncher`（dock 即时加入图标并自己持久化
`launchers`）；只有 D-Bus 不可用（dock 没运行）时才回退到直接写 GSettings，等 dock 下次启动
读取。检测仍以 schema `io.elementary.dock` 为准；不做取消固定。

排障记录：最初只写 GSettings，用户固定多个应用后 dock 无变化——正是因为 dock 不监听该键。
用临时 `.desktop` 走 D-Bus 验证：调用返回空、dock 随后把 `launchers` 重写为包含测试 ID 的列表，
确认图标是实时加入的。

**首尾页的回弹（2026-12-04）**：触摸板滑到第一页再往左 / 最后一页再往右时，位置允许越过边界
（默认 `edge.overshoot = 0.03` 页），超出部分按 `edge.resistance = 0.08` 衰减，松手后弹回边界；
滚轮在边界处触发 `edge.bounce_ms = 480` 的 `sin` 曲线小回弹（`step_edge_bounce`），看起来像
"划不动"。这些值都可在 `settings.toml` 调整。绘制时页位置小于 0 或大于 last 会在对应侧露出
壁纸缝隙；`edge_resisted` 有单测覆盖。

**上下文菜单（2026-12-04）**：右键菜单里的「Delete Folder」改为「Dissolve Folder」，与应用
回到主网格的语义一致。

**设置文件（2026-12-04）**：`~/.config/podium/settings.toml`（`settings.rs`）覆盖所有原先写死的
常量：滚动灵敏度/翻页阈值、页面收敛、图标滑动与文件夹缩放时长、边缘回弹、拖拽阈值/插入延迟/
边缘翻页、搜索栏尺寸与圆角、壁纸模糊半径与遮罩。首次运行自动生成默认文件；解析失败回退默认并
打印错误；数值统一 clamp 到安全范围，避免手滑把启动台弄坏。`podium-launcher doctor` 会打印路径和是否存在。

**应用右键菜单与搜索右键（2026-12-04）**：主网格和搜索结果的右键都走同一个
`handle_secondary_click` → `show_app_menu`：Open（走 on_activate，和左键一致）、Show in Files
（`gio::File::for_path(parent)` + `AppInfo::launch_default_for_uri`）、Copy Launch Command
（`exec_args` 做 shell quoting 后写剪贴板）、以及检测到 dock 时的 Keep in Dock。Popover 的
dark 样式和文件夹菜单共用 `menu_popover`。

**简单 i18n（2026-12-04）**：`i18n.rs` 提供 `Language`（English/Chinese）和 `Messages` 文案表；
语言从 `LocaleChain`（LANGUAGE/LC_ALL/LC_MESSAGES/LANG）判断，`PODIUM_LANG` 可强制覆盖。已翻译
搜索占位符、文件夹/应用菜单、内联重命名、默认文件夹名（新建时写入「新建文件夹」而非
"New Folder"）。`Messages` 在启动时加载，传给网格和对话框；测试覆盖语言判断和文案差异。

**启动性能（2026-12-04）**：release + `PODIUM_DEBUG=1` 实测（5 次，ms）：扫描 6–7、布局 6–7、
窗口构建 102–107、present 147–167、首帧 176–197。扫描只占约 3%，所以**不做**扫描并发或扫描
结果落盘缓存。真正的热点是首帧图标光栅化：原来每次固定画“当前页 + 右侧邻页”，首帧要渲染 66 个
图标（33 个完全在屏幕外），present→首帧 90ms。改成**只在翻页动画/过冲时画两页，静止时只画当前页**
后，首帧图标 33 个、present→首帧 28–29ms，冷启动约 180ms，预加载后 toggle 约 30ms。`PODIUM_DEBUG`
会打印各阶段耗时和图标数，便于以后回归。

![右键菜单](context-menu.png)

**右键菜单黑边（2026-12-04）**：根因是菜单样式挂在 `popover` 控件的 provider（APPLICATION+1），
而 WhiteSur 这类用户主题以 **USER 优先级**加载，其 `popover > arrow, popover > contents` 规则带
`1px alpha(black,0.2)` 边框和黑色阴影；控件级 provider 也不会作用到 `contents` 子节点。修复：
菜单样式改为**display provider，优先级 USER+100**，直接命中 `popover > contents`，同时去掉箭头，
深色面板 + 12% 白色细边 + 无阴影。

**运行时应用刷新（2026-12-04）**：`podium-launcher service` 常驻时原本只在启动扫描一次，之后用 pacman
安装的新应用不会出现（即使 `podium-launcher toggle` 的新进程会先扫描并写回 layout，常驻实例的内存仍是旧的）。
现在 `show_window` 前会重新扫描（约 6–7 ms）、`reconcile` 布局并在有新增时保存，然后 `set_items`
刷新网格；如果快照里出现了启动时没有的 desktop id，会直接跳到该应用所在页，保证新装应用立即可见。
隐藏窗口时搜索框清空、文件夹立即收起（关闭动画在隐藏后无法继续），保证下次打开从主网格刷新。
`PODIUM_DEBUG` 会打印 `refresh: N apps (M new)`。

**Pantheon dock 预留（2026-12-04）**：只在 Pantheon 且 `io.elementary.dock autohide-mode=never`
时启用。Gala 会把 fullscreen 窗口叠在 dock 之上；改用一个 **monitor 尺寸的普通无边框窗口** 后，
dock 保持在窗口上方，模糊背景可以铺到 dock 下面。网格底部预留固定 `120px`（按最大 dock 尺寸），
页面圆点/文件夹面板随网格高度上移。注意 Gala 会把普通窗口限制在 workarea（dock 上方）内；这里通过
把窗口的**最小尺寸**设为显示器尺寸，让窗口实际铺到 dock 下面，同时 Gala 仍把 dock 叠在窗口之上。
该模式下重新启用焦点丢失自动隐藏：点击 dock 应用后启动台自动关闭。模糊纹理在生成时会向外
overscan（1.5×blur radius）再只渲染窗口视口，避免模糊采样到图像外得到一圈半透明羽化边缘。
另外，隐藏后 500ms 内到达的 toggle 会被忽略，防止点击 dock 上的 Podium 图标时「焦点丢失先隐藏、
dock 激活又立刻显示」的竞态。dock 是独立 surface，应用收不到它的点击事件；因此监听指针离开窗口
底部（进入 dock 区域）并在 180ms 后关闭，覆盖「点击 dock 空白处」和「点击 dock 图标」两种情况。
同时补上 `GtkApplication::activate`：dock 通过 app id 激活运行中的实例时不再是无操作，启动台会
toggle，也避免了 Gala 的无效激活摇晃。条件不满足时保持原全屏逻辑（dock 会被盖住）。该条件在启动时读取，修改 dock 的
`autohide-mode` 后需要重启启动台。多显示器暂按主屏处理。

**未实现（按下一步顺序）**：

1. 多显示器：在指针所在屏打开，每屏独立网格（目前只按主屏计算、窗口只开在主屏）
3. layer-shell 在 niri/sway/Hyprland 真机验证；GlobalShortcuts portal 自动注册
4. 打包（Flatpak / AUR / deb）、CI、AppStream metainfo
5. 图标磁盘缓存与启动性能（当前每次启动重新扫描/渲染纹理）
6. 应用右键菜单扩展（Open、显示 .desktop、复制启动命令）
7. 可访问性与界面国际化（目前 UI 文案为硬编码英文）

**已知取舍**：`AppSlot` 只存 desktop id，因此未安装应用的占位名由 id 推导
（`org.gnome.Nautilus.desktop` → `Nautilus`），不保留最后一次的真实名称；需要的话加一个
`last_name` 字段并升 schema 即可。

**应用图标（2026-12-04）**：`assets/podium.svg` 是矢量源文件，另导出
`podium-{32,64,128,256,512,1024}.png`。尺寸按 **WhiteSur 图标主题**的规格：1024px 画布、896×896
主体（四周各 64px 留白）、圆角半径 208（对应 WhiteSur 的 56.002/64 主体与 13.002 圆角比例），
内部 3×3 格子与主体同风格。设计沿用参考 `AppIcon.icns` 的圆角方形 + 3×3 彩色启动格结构，换成
偏冷色的渐变和紫色中心格作为品牌区分；32px 下仍能辨认。打包时安装到 `hicolor` 即可（当前还没有
安装脚本）。
