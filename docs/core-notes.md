# podium-core 设计笔记

面向接下来要改核心代码的人（很可能就是几周后的你）。

## 数据流

```
XDG roots ──walkdir──▶ .desktop 文件
                         │
                 entry::load()（解析 + 过滤 + 本地化）
                         │
                   ScanSnapshot（Arc<AppEntry>，按名字排序）
                         │
              reconcile(&mut Layout)          ← 用户的布局是真相
                         │
                   ResolvedLayout（App / Folder / Empty / Missing）
                         │
                      UI 渲染
```

`ScanSnapshot` 只读、可整体替换；`Layout` 是唯一会被写盘的东西；`ResolvedLayout`
是一次性视图，UI 不持有业务状态。

## 模块职责

| 模块 | 职责 | 不该做的事 |
|---|---|---|
| `xdg` | 解析 `XDG_*`、给出应用根目录列表（含 Flatpak/Snap 导出） | 不判断目录是否存在、不扫描 |
| `locale` | `LANG`/`LC_*`/`LANGUAGE` → 有序候选 locale 链 | 不读 desktop 文件 |
| `desktop_file` | 行级 INI 解析、转义、列表、本地化查找 | 不认识任何具体 key 的语义 |
| `exec` | `Exec` 分词与字段码展开 | 不启动进程（GUI 走 GIO） |
| `entry` | `.desktop` → `AppEntry`，含全部过滤规则 | 不做目录遍历 |
| `scan` | 遍历、desktop-id 推导、优先级去重、诊断聚合 | 不做布局决策 |
| `model` | `Layout`/`Slot`、`GridSpec`、分页、resolved 类型 | 不做 IO |
| `layout` | reconcile（合并布局与扫描）与 resolve | 不做 IO |
| `persist` | JSON 读写、schema 校验、原子写 | 不做迁移逻辑（见下） |
| `search` | 归一化与打分 | 不建索引（当前规模不需要） |

## 过滤规则（按顺序）

| 规则 | 默认行为 | 为什么 |
|---|---|---|
| `Type != Application` | 排除 | Link/Directory 不是应用 |
| `Hidden=true` | 排除 | 规范里表示「已删除」 |
| `NoDisplay=true` | 排除 | 桌面专用辅助项，不该出现在启动台 |
| `OnlyShowIn` / `NotShowIn` | **默认不生效** | 我们的启动器不绑定某个桌面；在 niri/Hyprland 下按 GNOME 规则隐藏反而是 bug。需要时用 `FilterOptions::filter_by_desktop` 打开 |
| `TryExec` 不存在/不可执行 | 排除 | 装了 desktop 文件但没装程序（残留包） |
| 没有 `Exec` 且非 `DBusActivatable` | 排除 | 无法启动 |

每条排除都会计入对应 root 的 `excluded` 统计，`podium-launcher scan -v` / `podium-launcher doctor`
会打印出来，这样「为什么某个应用不见了」有据可查。

## desktop-id 与优先级

- id = 相对应用根目录的路径，`/` 换成 `-`：`kde4/kate.desktop` → `kde4-kate.desktop`。
- 根目录顺序：`$XDG_DATA_HOME/applications` → 各 `$XDG_DATA_DIRS/*/applications`
  → Flatpak（用户、系统）→ Snap。
- 同一个 id 先到先得，后来者记入 `shadowed` 并可通过 `-v` 查看。
- 文件符号链接会被跟随（发行版大量使用），目录符号链接不会（避免环）。

## 布局不变量

1. **只持久化 desktop id**。名字、图标、命令行每次扫描重读；应用升级不需要迁移。
2. **卸载不删槽位**。`Missing` 占位保留位置，重装即恢复。这是 Launchpad 的手感来源，也是
   最容易写错的地方。
3. **不重排已有项**。新应用一律追加到末尾（扫描快照已按名称排序，所以新装的一批也是有
   序的）。
4. **全局唯一**。同一个应用不能同时出现在网格和文件夹里，reconcile 会去重。
5. **分页是派生的**。`per_page = columns * rows`，改网格大小不需要动数据。

## JSON 形状

```json
{
  "schema": 1,
  "items": [
    { "kind": "app", "id": "firefox.desktop" },
    { "kind": "app", "id": "org.gnome.Nautilus.desktop", "title": "文件" },
    { "kind": "folder", "id": "f18f2c3d", "name": "开发", "items": [
      { "kind": "app", "id": "org.gnome.Builder.desktop" }
    ]},
    { "kind": "empty", "id": 1 }
  ]
}
```

路径：`$XDG_CONFIG_HOME/podium/layout.json`。

写入流程：写 `<name>.json.tmp-<pid>-<n>` → `sync_all` → `rename`。任何时刻磁盘上要么是旧
版本、要么是新版本，不存在半个文件。读取时若 `schema` 比当前程序新，返回
`UnsupportedSchema` 而不是覆盖用户数据。

## 已知边界（有意为之）

- **没有做 pinyin 搜索**：`search.rs` 目前只有归一化/前缀/词首/首字母/子序列/包含。接口不
  变，后续加 `Transliteration` 通道即可。中文可以用汉字直接搜。
- **没有并发扫描**：108 个文件在本机 <10ms，等真的变成几百个再上 rayon。
- **没有文件监听**：当前由调用方决定何时重扫（GUI 显示时扫一次，后续接 inotify）。
- **`Exec` 解析是 fallback**：正常启动走 GIO 的 `AppInfo::launch`，`exec_args` 只在 GIO 找不到
  对应 id 时使用。
- **`Missing` 的显示名**来自最后一次标题或 id 推导，不做图标缓存（后续加灰色占位图）。

## 加一个新字段的步骤

以 `StartupWMClass` 为例：

1. `desktop_file` 不需要改（它是通用的）。
2. `AppEntry` 加字段；`entry::load` 里填值；`AppEntry::stub` 补默认值。
3. 需要持久化就加到 `AppSlot`，并升 `SCHEMA_VERSION` + 在 `persist::load` 写迁移
   （旧 `schema` 读进来补默认值）。
4. 加一个使用真实 `.desktop` 片段的单元测试（`entry.rs` 的 `Fixture`）。

## 测试约定

- 所有涉及文件系统的测试都用 `tempfile::TempDir`，不读真实 `/usr/share`。
- 测试 locale 时显式构造 `LocaleChain`，不依赖进程环境。
- 测试扫描时用 `ScanOptions { roots: Some(vec![...]) }` 隔离系统目录。
