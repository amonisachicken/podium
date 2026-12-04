# 布局存储格式建议

podium 现在把布局写在 `$XDG_CONFIG_HOME/podium/layout.json`。下面是为什么这么选，以及将来如果要换格式该换什么。

## 先决定「存什么」，再决定「用什么格式」

**不要存像素坐标。** 这是启动器里最容易踩的坑：`{x: 412, y: 268}` 在换分辨率、改列数、换缩放、旋转屏幕之后全部失效，用户会觉得"布局丢了"。存的是**逻辑结构**：

1. 一个**有序、扁平**的 slot 列表（顺序就是视觉顺序）；
2. 每个 slot 是 `app`（desktop id）、`folder`（内含有序 app 列表）或 `empty`；
3. 分页是派生量：`per_page = columns * rows`，`page = index / per_page`。

这样改 7×5 → 6×4 不需要迁移任何数据，文件夹也不会因为换屏而错位。桌面图标厂商（GNOME/KDE）几十年来都是这个模型，不要发明坐标网格。

## 格式对比

| 格式 | 有序数组 | 注释 | 手改体验 | 工具生态 | 结论 |
|---|---|---|---|---|---|
| **JSON**（当前） | ✅ | ❌ | 一般（括号、引号） | 极好（jq、编辑器、语言支持） | **布局首选**：机器拥有、原子写、可 diff |
| TOML | ✅ | ✅ | 好 | 好（Rust 一等公民） | **设置文件首选** |
| KDL | ✅（节点顺序） | ✅ | **最好** | 一般（`kdl` crate 可用） | 想让人手改布局时首选 |
| RON | ✅ | ✅ | 好（Rust 语法） | 一般 | Rust-only 项目可考虑 |
| YAML | ✅ | ✅ | 好 | 差（serde_yaml 已停止维护） | **避免** |
| SQLite | ✅（ORDER BY） | — | 差 | 好 | 数据量大/需要查询时才用；不适合手改与 diff |

## 建议

**保持 JSON 作为布局格式，把 TOML 留给设置。** 理由：

- 布局是**机器写、偶尔人读**的数据：每次 reconcile 都可能重写，JSON 的严格性和原子写最省心；
- `jq` 一行就能查："第三个文件夹里有什么"；
- serde 的 `#[serde(default)]` 让新增字段对旧文件完全向后兼容，不需要写迁移代码；
- 文本 diff 对 git 管理 dotfiles 友好（前提是**一项一行**，见下）。

**如果将来你想让人频繁手改布局**，换 **KDL**。它天生适合这种结构，注释、节点、顺序都对：

```kdl
layout version=1 {
    app "firefox.desktop"
    app "org.gnome.Nautilus.desktop" title="文件"
    folder "开发" {
        app "org.gnome.Builder.desktop"
        app "code.desktop"
    }
    gap
}
```

最不推荐 YAML：规范复杂、缩进陷阱多、Rust 生态里没有维护良好的解析器（`serde_yaml` 已归档）。

## 无论用哪种格式，守住这几条

1. **一项一行**。JSON 关闭紧凑模式，用 `serde_json::to_string_pretty` 并保证数组换行（当前实现即如此），这样 git diff 只显示变化的那一项。
2. **schema 版本放文件里**，读取时拒绝比程序新的版本（不覆盖用户数据），旧版本走迁移函数。
3. **未知字段容忍**：`#[serde(default)]` + 不 `deny_unknown_fields`，这样降级运行不会毁掉文件。
4. **原子写**：临时文件 → `fsync` → `rename`（已实现）。
5. **id 是唯一真相**：只存 desktop id，名称/图标/命令每次扫描重读；应用升级不需要迁移。
6. **可导出/导入**：`podium-launcher layout export` / `import`，给用户一个"换机器带走布局"的逃生口；也方便你写测试。
7. **不要把运行时状态混进布局**：当前页、搜索词、窗口位置放 `state.json` 或直接不持久化。布局是"用户的安排"，状态是"这一刻的样子"。

## 页面要不要显式存？

不要。显式分页（`pages: [[...], [...]]`）会让"改列数"变成一次数据迁移，而且用户其实不关心第几页，只关心顺序。真要做"固定某页"，那是一个独立的「锁定分页」功能，应该存每页的断点索引（`page_breaks: [35, 70]`），而不是重构成二维数组。

## 如果将来换格式

`podium-core::persist` 已经把读写隔离在两个函数里：

```rust
pub fn load(path: &Path) -> Result<Option<Layout>, PersistError>;
pub fn save(path: &Path, layout: &Layout) -> Result<(), PersistError>;
```

换格式只需要改这两个函数 + 加一个 `layout.kdl` 的探测（存在就用它，否则读 `layout.json` 并写回新格式），UI 和模型完全不用动。
