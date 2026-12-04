# Pantheon 保留 dock 模式（已归档）

## 目标

在 Pantheon 会话里让启动台打开时 dock 仍然可见，并让模糊背景铺到 dock 下方。

## 尝试过的方案

1. **最大化窗口**：Gala 把窗口限制在 workarea（本机 `1920×961`），dock 可见，但模糊背景停在
   dock 上方。
2. **普通 monitor 尺寸窗口**：仍被限制到 workarea。
3. **把最小尺寸设为 monitor 尺寸**：窗口可以铺到 dock 下方，dock 仍由 Gala 叠在上方；这是唯一
   能让模糊背景真正延伸到 dock 下面的做法。
4. **dock 点击**：dock 是独立 Wayland surface，应用收不到它的点击；点击 dock 空白不会改变键盘
   焦点。只能通过指针进入 dock 区域的 `leave` 事件近似判断，再叠加 `GtkApplication::activate`
   处理 Podium 图标点击。

## 为什么放弃

- 依赖 Gala 对“最小尺寸大于 workarea”的具体处理，属于未文档化行为，换 Gala 版本可能失效；
- 点击 dock 只能用指针离开 + 定时器模拟，不是真实点击，边界情况多；
- 与 500ms 激活竞态保护、焦点自动隐藏互相牵连，维护成本高；
- 收益只是 dock 区域背景，真正的解决方式应该是 layer-shell 或 dock 提供点击/激活接口。

## 相关提交

- `6c3da9e` feat: keep the Pantheon dock visible above the launcher
- `27ed266` fix: extend the Pantheon blur under the dock
- `f975121` fix: remove the backdrop feather and close on the dock icon
- `bc07060` fix: handle dock activation and dock-area pointer leave

其中 `f975121` 的模糊 overscan 修复与 dock 无关，已保留。

## 现在的行为

回到普通全屏 / layer-shell 模式，dock 不参与布局；底部固定留出 120px 空白条，点击它返回桌面。
