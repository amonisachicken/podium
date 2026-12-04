# LaunchNext 实现拆解（podium 调研样本）

> 调研对象：https://github.com/RoversX/LaunchNext（clone 于 2026-12-04，`main` 分支）
> 规模：107 个 Swift 文件、约 57,000 行；SwiftUI + AppKit + Core Animation，Xcode 工程
> 许可证：**GPL-3.0**（继承自 LaunchNow）。podium 可以学习架构与交互参数，**不要复制代码**，否则整个项目被迫 GPL。

---

## 1. 它解决的是什么问题

macOS 26 (Tahoe) 删掉了经典 Launchpad，换成了不可定制、不支持文件夹、按分类强制的「应用程序」视图。LaunchNext 把旧 Launchpad 整页网格 + 文件夹 + 拖拽排序 + 搜索的行为完整复刻回来，并且：

- 能直接读系统 Launchpad 的 SQLite 数据库，一键迁回文件夹/位置/顺序；
- 支持自定义图标尺寸、隐藏标签、模糊搜索、CLI/TUI、热角、触控板手势、Dock 拖放；
- 内核是「Core Animation 渲染 + 自有物理」，而不是纯 SwiftUI 布局。

对 podium 来说，它的价值不在 UI 代码，而在于**把「启动器」这个产品的数据模型、发现逻辑、渲染与交互分层拆得很清楚**——这三块在 Linux 上会以完全不同的方式重写，但分层可以照搬。

---

## 2. 模块地图

| 模块 | 文件 | 职责 | 对 podium 的参考价值 |
|---|---|---|---|
| 数据模型 | `AppInfo.swift` `FolderInfo.swift` | App/Folder/Empty/Missing 四种 item；文件夹内嵌有序应用列表 | ★★★ 直接可用 |
| 状态中心 | `AppStore.swift`（7,649 行） | 单例 `ObservableObject`：扫描、排序、持久化、偏好、主题、恢复 | ★★☆ 设计可学，体量是反例 |
| 应用发现 | `ApplicationDiscovery.swift`（569 行） | 同步扫描器 + 索引（别名/软链/卷 UUID/离线保护） | ★★★★ 最值得抄 |
| 网格渲染 | `CAGridView*.swift`（≈4,000 行） | CALayer 网格、翻页、拖拽、文件夹合并 | ★★★★ 思路可抄 |
| 文件夹 | `FolderView.swift` `CAFolderPresentation.swift` `FolderGlassOverlay.swift` | 文件夹展开、玻璃背景、翻页 | ★★★ |
| 主界面 | `LaunchpadView.swift`（4,083 行） | 搜索栏、页指示器、背景、快捷键 | ★★ |
| 窗口 | `LaunchpadApp.swift`（1,869 行） | 无边框浮动窗口、热键、热角、手势、CLI 启动 | ★★ |
| 搜索 | `Search/*`（4 个文件） | 索引、CJK 转写、模糊打分 | ★★★★ 算法可移植 |
| 原生导入 | `NativeLaunchpadImporter.swift` | 读 `com.apple.dock.launchpad/db/db` | ✗ macOS 专属 |
| 壁纸 | `BackgroundImageController.swift` `WallpaperScreenCapture.swift` | ScreenCaptureKit 抓桌面 + 模糊 | ★★ 换 Linux 思路 |
| 设置 | `SettingsView.swift`（6,504 行） | 巨量偏好 | ✗ 先不做 |

架构本质上就是：**单例 Store（唯一真相）+ 事件驱动的重算 + 声明式视图 + 命令式渲染引擎 + 偏好全量落 UserDefaults**。没有用 SwiftUI 的列表/网格布局，也没有用任何状态管理框架。

---

## 3. 数据模型（这是最该照搬的一层）

```swift
struct AppInfo { let name: String; let icon: NSImage; let url: URL }   // id == url.path
struct FolderInfo { let id: String; var name: String; var apps: [AppInfo];
                    var pinnedAppPaths: [String]; let createdAt: Date }
enum LaunchpadItem { case app(AppInfo), folder(FolderInfo), empty(String), missingApp(MissingAppPlaceholder) }
```

关键决策：

1. **布局是一维有序数组** `[LaunchpadItem]`，分页是派生量：`pageCount = ceil(items.count / (columns*rows))`。改列数/行数不需要迁移数据。
2. **App 的唯一主键是路径**（不是 bundle id），因为同一个 app 可能有多份拷贝、可能在外置卷里。
3. **缺失应用不删除，降级成 `missingApp` 占位**（路径 + 显示名 + 可移除来源），重新出现时自动恢复。这是启动器里最容易出 bug 的地方，它处理得比较稳。
4. **文件夹内的应用同样有序**，并额外有 `pinnedAppPaths`（文件夹「速览」置顶）。
5. `empty` 是显式占位，用来表达「用户刻意留空」。

持久化：`~/Library/Application Support/LaunchNext/Data.store`（SwiftData/SQLite）+ `UserDefaults` 放布局顺序与几百个偏好键；带版本化的偏好迁移与「导出备份」能力。

---

## 4. 应用发现：全项目最成熟的一块

`ApplicationDiscoveryScanner.scan(...)` 是纯同步函数（调用方丢到后台队列），输入是「源目录集合 + 已保存路径 + 上一次索引」，输出一份快照。它的设计目标就一句话：**任何一次扫描失败都不能导致用户布局被清空**。

处理的不变量：

- **源目录**：`/Applications`、`/System/Applications`、`/System/Cryptexes/...`，外加用户自定义目录；对每个源记录「已见条目」与「不可用前缀」。
- **别名/软链**：`originsByTarget[target] = { (sourcePath, entryPath, sourceRootPath) }`，同一目标的多条来源边全部记录，互相独立；最终按 target 合并成唯一 app。
- **卷标识**：离线前记住 `(mountPath, volumeUUID)`，同一挂载点换了盘也能区分——外置盘拔插后布局不会错乱。
- **离线保护**：源根不存在/不可枚举（EACCES、EIO）时把整棵前缀标记为 unavailable，其下保存的路径**不做删除判定**，只保留并置灰；只有「根可枚举且确实缺失」才算删除。
- **重试**：把 `shouldRetry` 抛回上层，稍后再扫，而不是把瞬时 IO 错误当删除。
- **顺序保持**：reconcile 时按「旧顺序优先、新项追加」的严格规则重建；`rebuildItemsWithStrictOrderPreservation` 与 `mergeCurrentOrderWithPersistedData` 是两套路径，专门防止 UI 抖动。
- **防抖**：窗口显示时触发一次 reconcile、目录事件触发延迟 reconcile、同一原因集合合并。

这套「索引 + 快照 + 严格顺序保持 + 离线保护」是直接可以翻译成 Rust 的，而且比 macOS 更需要的场景（Linux 上 Flatpak/Snap/多前缀）只会更多。

---

## 5. 渲染引擎：为什么不用 SwiftUI 网格

`CAGridView` 是 `NSView` + `CALayer` 手写网格：

- `containerLayer → pageContainerLayer → iconLayers[page][item]`，每页一层容器，每项一个 layer；
- `CADisplayLink` 驱动 120Hz，动画自己算（不走 Core Animation 隐式动画）；
- `items` 变化时 `rebuildLayers(reusing:)`，尽量复用旧 layer 与旧位图（文件夹预览图会跨重建保留）；
- 三档性能引擎（`PerformanceEngineSelector`/`PerformanceMode`），SwiftUI 版本（`LaunchpadView` 的网格分支）作为兼容降级；
- 每页固定 `columns×rows`，图标 72pt、列距 24、行距 36、标签 12pt 为默认值。

**结论**：他们踩过的坑说明「系统 UI 框架做不出 Launchpad 的顺滑」，最终都走向自绘 + 自算物理。podium 一开始就应该自绘网格，别指望 GtkGridView/ListView。

---

## 6. 交互与物理（可直接复用的参数）

- **翻页**：精确触控板优先；`rubberBand` 回弹系数按场景 0.15 / 0.2 / 0.3，越界量随距离衰减；松手速度阈值 30pt/s 决定是否翻页；动量滚动后 `finishWheelScroll` 吸附到最近页。
- **弹簧**：`springEaseOut(t, damping: 0.78, frequency: 1.4)`，约 2% 过冲，是「有弹性但不夸张」的甜点区。实现就是标准二阶系统 `exp(-ζωt)·cos(ω_d t)`。
- **拖拽重排**：拖起后原位置留空、邻居按目标格做位移插值；拖到另一个图标上并停留 → 触发建文件夹（`FolderCreation`），邻居做「让位—聚合」两段动画；拖出文件夹 → `FolderDissolve`。
- **按压/悬停**：`activePressScale`（按下缩小）、`hoverMagnification`（悬停放大，默认关闭）。
- **窗口**：无边框 `borderless + fullSizeContentView`、`level = .floating`、透明背景、`alphaValue` 淡入淡出、可选「紧凑模式」（更像一个居中面板，而不是全屏）。

---

## 7. 文件夹与「玻璃」

`FolderGlassOverlay` 的做法值得注意：

- 展开文件夹时，把**页面上的图标区域快照**作为背景，套 `NSGlassEffectView`（macOS 26 的 Liquid Glass），图标本体隐藏、用玻璃内容层重建；
- 玻璃层只接收绘制、不接收输入，输入仍归网格；
- 打开/关闭用一个 `PresentationHandoff(startTime, duration, opening)` 做透明度交接，避免两套渲染在过渡期打架；
- 创建文件夹时有专门的 `creationGlass`：目标格保持原尺寸，只有背板「长大」。

对 podium 的启示：**文件夹的「背景模糊」不需要真的去模糊屏幕，只需要模糊「自己已经画出来的那一页」**。这个降级让 Wayland 下完全可行。

---

## 8. 背景

三种来源：`.glass`（系统材质）、`.desktopWallpaper`（ScreenCaptureKit 截当前桌面再模糊）、自定义图片；外加可选遮罩色、标签对比度采样（`BackgroundLabelContrast` 根据背景亮度自动决定文字色/阴影）。

LaunchNext 抓的是**桌面壁纸的截图**，不是窗口内容——因为它要的本来就是「壁纸 + 模糊 + 压暗」的观感。Linux 上没有 ScreenCaptureKit，但壁纸文件本身可读，这条路径几乎无损。

---

## 9. 搜索

- `LaunchpadSearchEngine`：名字集合变化才重建索引，CJK 转写在后台队列预计算，`generation` 防过期结果回写；
- `CJKTransliterator`：用 `CFStringTransform` 做汉字→拼音、假名→罗马字，并生成声母首字母串（「微信」→ `weixin` / `wx`）；
- 非 CJK 走 acronym + subsequence；
- `FuzzyMatcher` 打分梯度：完全相等 1000 → 前缀 700（按长度差扣）→ token 前缀 520 → 首字母 470 → 子序列 → 包含 180；转写命中单独一条通道；
- 防抖可配（默认几十毫秒），空查询直接返回网格。

这套打分规则很简单，但排序结果很「像 Launchpad」，值得原样翻译成 Rust。

---

## 10. 系统集成（macOS 侧做法，Linux 要整体替换）

| 能力 | LaunchNext 的做法 |
|---|---|
| 全局热键 | Carbon `RegisterEventHotKey`（不支持组合键高级场景） |
| 热角 | `NSEvent.addGlobalMonitorForEvents` 全局鼠标监听 + `HotCornerTracker` 延时判定 |
| 触控板手势 | 包装私有 `MultiTouchSupport` 框架（`OpenMultitouchSupport`），4/5 指 |
| 单实例/自动化 | 自带 CLI（`LaunchNextCLI`）+ Unix socket IPC，TUI 模式 |
| 开机启动 | `SMAppService` |
| 自更新 | 内置 updater + 下载 GitHub Release |
| 菜单栏/前台策略 | 无 Dock 图标、`LSUIElement` 式后台常驻 |

热键用 Carbon 是历史包袱（macOS 14+ 有 `NSEvent` 注册全局快捷键的新 API 与系统设置入口）。**Linux 上的对应问题更硬**，见技术路线文档第 2 节。

---

## 11. 工程质量上的教训

1. **巨型文件**：`AppStore` 7.6k 行、`SettingsView` 6.5k 行、`LaunchpadView` 4k 行。功能堆上去之后基本不可维护，podium 必须从一开始就按 crate/模块切分。
2. **两套渲染引擎并存**（SwiftUI 网格 + CA 网格）导致大量 `useCAGridRenderer` 分支和「取消拖拽」补丁式代码。podium 只留一套。
3. **本地化字符串表生成出 8k 行 `Localization.swift`**——用 gettext/fluent 这类标准方案，不要生成大枚举。
4. **偏好项爆炸**（几百个 key）。podium 先定 10 个以内核心偏好，其余等有人要再加。
5. 顺序保持/缺失占位/卷离线这三件事上，他们写了两三千行防御代码——说明**这部分才是启动器的真实复杂度**，UI 反而是工作量最小的。

---

## 12. 对 podium 的可迁移清单

**直接迁移（换语言重写）**
- `LaunchpadItem` 四态模型 + 一维有序布局 + 派生分页
- 发现器的索引/快照/离线保护/严格顺序保持
- 模糊打分梯度 + 拼音/首字母转写
- 弹簧与回弹参数、翻页阈值
- 「截自己画的页面 → 模糊 → 当文件夹背景」的降级思路
- 布局 JSON 可导出/导入（比 SQLite 更适合 Linux 的 dotfile 文化）

**必须重写**
- 应用发现（`.desktop` + Flatpak/Snap 前缀 + icon theme）
- 启动（GIO/DBus vs NSWorkspace）
- 覆盖层与全局热键（Wayland portal / layer-shell）
- 背景（壁纸文件 + 自绘模糊）
- 设置界面与 i18n 基础设施

**不要做**
- 追赶 macOS 26 的 Liquid Glass 私有 API
- 一上来就做 CLI/TUI/更新器/多语言
