# SilkDock v0.4 (`Windows-to-Mac`)

基于 **Rust + Win32 + `Windows.UI.Composition` + Direct2D 1.1** 的轻量级 Windows 11 macOS 风格桌面套件。

全部显示器与浮窗（多屏底栏 Dock、多屏顶部菜单栏、Apple 风格桌面图标层、控制中心、实时缩略图预览、Genie / 关闭淡出 / 桌面图标打开弹出动画层、Spotlight 搜索、桌面时钟日历组件）共享**同一个 `GraphicsCore` GPU 实例与图标缓存**，无 WebView / 无浏览器内核 / 无 GC，静止时阻塞于消息队列保持极低内存占用与近乎 **0% CPU**。

## v0.4.0 重点修复与升级

1. **自动同步 Windows 原生固定任务栏应用**：读取 `%APPDATA%\...\User Pinned\TaskBar` 与注册表 `Taskband\Favorites` 二进制顺序，按完全相同的先后顺序将你固定在 Windows 11 任务栏上的应用（包括 Antigravity 等 UWP / Electron / 传统桌面应用）自动显示在 Dock 中；同时支持 **Dock 右键「固定到 Dock / 从 Dock 取消固定」** 并记忆排除列表。
2. **全面升级丝滑开关窗口动画**：
   - 保留 Windows 11 原生 GPU DWM 窗口打开/最大化过渡（不再全局关闭 `SPI_SETANIMATION`）。
   - **48 条带高清 Genie 漏斗变形**（`HIGH_QUALITY_CUBIC` 插值）：先截屏后计时、先渲染第 0 帧再隐藏原窗口，彻底消除跳帧与闪烁；恢复时增加 **65ms 柔和交叉淡入淡出**。
   - 预览卡片 `×` 或右键关闭窗口时播放 **190ms macOS 缩放淡出（`CloseFade`）**。
3. **点击后台 QQ / 微信直接唤醒已登录窗口**：扫描同一 exe 下所有进程（兼容多进程 QQNT / 新版微信 `Weixin.exe` / 旧版 `WeChat.exe` / Steam / 网易云等）的隐藏主窗口，通过 `AllowSetForegroundWindow` + `AttachThreadInput` 可靠置顶唤醒，绝不误开第二个登录窗口。
4. **彻底根治原生任务栏闪烁**：隐藏原生任务栏时叠加 `WS_EX_LAYERED | WS_EX_TRANSPARENT`、`LWA_ALPHA = 0` 与空区域 `SetWindowRgn(0,0,0,0)`，并在 `EVENT_OBJECT_SHOW`、点击「开始」按钮与 `TaskbarCreated` 时毫秒级重隐，退出/崩溃/`--restore-taskbar` 时无损还原。
5. **全新 Apple 风格桌面图标与打开动画**：
   - 接管桌面壁纸层（`HWND_BOTTOM`）：**天蓝渐变 macOS 文件夹**、**去快捷方式箭头的圆角方片应用图标**、**带折角与彩色格式标签的文档卡片（PDF/DOC/XLS/PPT/ZIP/图片/视频等）**。
   - 支持悬停弹簧微放大、选中毛玻璃底框与蓝色标题胶囊、拖动网格吸附并持久化位置、双击触发 **260ms macOS 图标放大弹出光环动画（`IconLaunchBurst`）**，以及完整右键菜单（打开、打开位置、固定到 Dock、属性、移到废纸篓、新建文件夹、自动整理、一键切换回 Windows 原生桌面）。

## v0.3.0 核心功能保留

- Apple 精绘内置 Dock 图标（开始按钮、访达、备忘录、终端/PowerShell）与透明留白裁剪
- 右上角控制中心（系统托盘 `Win+B`、快捷设置 `Win+A`、U 盘安全弹出与后台任务列表）
- 多显示器独立 Dock 与菜单栏、热插拔自动重建
- 隐藏原生任务栏后扩展工作区至 100% 高度，窗口最大化时顶/底栏平滑淡化并穿透点击
- QQ / 微信等新消息角标（`#FF3B30`）、柔和两连跳与顶部红色消息胶囊

## 快捷键与安全恢复

- **`Alt + Space`**：打开 / 关闭 Spotlight 搜索
- **`Ctrl + Alt + Shift + T`**：随时紧急切换 Windows 原生任务栏显隐（同步恢复工作区）
- **命令行强制恢复**：`silkdock.exe --restore-taskbar --restore-desktop`（同时还原原生任务栏、工作区、系统动画开关与桌面图标）
