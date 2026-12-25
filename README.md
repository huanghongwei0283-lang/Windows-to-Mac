# SilkDock v0.3 (`Windows-to-Mac`)

基于 **Rust + Win32 + `Windows.UI.Composition` + Direct2D 1.1** 的轻量级 Windows 11 macOS 风格桌面套件。

全部显示器与浮窗（多屏底栏 Dock、多屏顶部菜单栏、控制中心、实时缩略图预览、Genie 与打开缩放动画层、Spotlight 搜索、桌面时钟日历组件）共享**同一个 `GraphicsCore` GPU 实例与图标缓存**，无 WebView / 无浏览器内核 / 无 GC，静止时阻塞于消息队列保持极低内存占用与近乎 **0% CPU**。

## v0.3.0 重点升级

1. **桌面文件夹与全局窗口丝滑动画**：关闭生硬的 Windows 默认最小化动画（退出/崩溃自动还原）；从桌面双击打开文件夹或启动新窗口时触发 **220ms macOS Finder 缩放光晕动画**；通过窗口标题栏 `—` 最小化同样触发 **Genie 漏斗飞入 Dock 动效**。
2. **Apple 级图标设计哲学**：彻底移除浑浊底板与雾面椭圆眩光。为 **开始按钮**、**访达（Explorer）**、**备忘录（Notepad）**、**终端 / PowerShell** 内置精绘 Apple 风格矢量圆角方片图标；其余第三方图标自动裁剪多余透明留白并按全铺满 / 瓷白底板 / 深曜石底板自适应排布，仅保留细腻的顶部 1px 高光倒角边。
3. **Apple 风格控制中心 + USB 安全弹出 + 后台任务**：顶部菜单栏右侧新增双滑块控制中心图标。插入 U 盘时自动出现 `⏏` 安全弹出图标（基于 `FSCTL_LOCK_VOLUME` + `FSCTL_DISMOUNT_VOLUME` + `IOCTL_STORAGE_EJECT_MEDIA`，并附带 Windows 安全删除硬件兜底）；控制中心内汇总常见后台驻留应用（微信、QQ、Steam、网易云、Clash 等）与快捷入口（系统托盘 `Win+B`、快捷设置 `Win+A`）。
4. **修复屏幕底部图标点击失效 Bug**：为所有 `WS_EX_NOREDIRECTIONBITMAP` 透明叠层正确配合 `WS_EX_LAYERED | WS_EX_TRANSPARENT`（不调用 `SetLayeredWindowAttributes`），并应用菲茨定律将 Dock 命中区域向下延伸至屏幕最底像素。
5. **完整多显示器支持**：所有已连接的主屏/扩展屏均拥有独立响应的 Dock 与顶部菜单栏，热插拔/改分辨率时自动重建，全屏隐藏按显示器独立生效。
6. **窗口最大化填满全屏 + 底栏自动淡化**：隐藏原生任务栏时同步扩展各显示器工作区（`SPI_SETWORKAREA`），消除底部 48px 空白；有窗口最大化时底栏 Dock 平滑淡化并完全穿透点击，鼠标触碰底边缘瞬间唤醒。
7. **窗口最大化时顶部菜单栏自动淡化**：有窗口最大化时顶部菜单栏自动淡化并完全穿透，绝不遮挡右上角最小化 / 最大化 / 关闭按钮；鼠标轻触顶边缘立刻浮现。
8. **QQ / 微信新消息提醒**：综合监听任务栏闪烁事件（`HSHELL_FLASH`）与窗口标题未读数（如 `(3) 微信`、`QQ (12)`、`[5条新消息]`），提供三重提示：**Dock 图标右上角 `#FF3B30` 红点/数字角标**、**柔和两连跳动画**、以及**顶部菜单栏红色消息胶囊**（点击直达对应窗口）。

## 快捷键与安全恢复

- **`Alt + Space`**：打开 / 关闭 Spotlight 搜索
- **`Ctrl + Alt + Shift + T`**：随时紧急切换 Windows 原生任务栏显隐（同步恢复显示器工作区）
- **命令行强制恢复**：`silkdock.exe --restore-taskbar --restore-desktop`
- **异常保护**：退出、注销或 panic 时自动恢复被隐藏的原生任务栏、显示器工作区、系统动画设置与桌面图标。

## 下载与使用

1. 打开仓库 **Actions** 页面，进入最新成功的 **Build & Test SilkDock** 运行记录。
2. 下载 **`SilkDock-windows-x86_64`** 压缩包并解压运行 `silkdock.exe`。
3. 配置文件位于 `%APPDATA%\SilkDock\config.toml`（完全兼容 v0.1 / v0.2 旧配置）。

## 工程结构

- `crates/dock-core`：跨平台核心库（弹簧引擎、注意力弹跳、布局/菲茨定律命中、未读数标题解析、日历、Spotlight 搜索与计算器、主题色板、TOML 配置及 25 项单元测试）
- `crates/dock-win`：Windows 11 原生宿主（共享 `GraphicsCore`、多屏 Dock/菜单栏、控制中心、USB 弹出与后台进程枚举、Apple 矢量图标、Genie/OpenZoom 动画、实时预览、Spotlight、Hot Corners、桌面组件与安全守卫）
