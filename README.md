# SilkDock v0.7 (`Windows-to-Mac`)

基于 **Rust + Win32 + `Windows.UI.Composition` + Direct2D 1.1** 的轻量级 Windows 11 macOS 风格桌面套件。

全部显示器与浮窗（多屏底栏 Dock、多屏右侧悬浮状态栏、Apple 启动台 Launchpad、Apple 风格桌面图标层、控制中心、实时缩略图预览、零拷贝 GPU DWM 窗口过渡动画层、Spotlight 搜索、桌面时钟日历组件）共享**同一个 `GraphicsCore` GPU 实例与图标缓存**，无 WebView / 无浏览器内核 / 无 GC，静止时阻塞于消息队列保持极低内存占用与近乎 **0% CPU**。

## v0.7.0 重点修复与升级

1. **彻底修复微信 / QQ 从状态栏控制中心与底部 Dock 均无法唤起的问题**：
   - 深入枚举 Windows 11 XAML Island 子窗口 **`Windows.UI.Composition.DesktopWindowContentBridge`**（同时覆盖主任务栏 `Shell_TrayWnd` 与溢出面板 `TopLevelWindowForOverflowXamlIsland`），结合 `ShowWindowAsync` + `alpha=1` 静默激活 XAML 树、放宽非 `Button` 控件类型匹配并支持 `CurrentHelpText` 与 `IUIAutomationLegacyIAccessiblePattern::DoDefaultAction` 兜底，同时严格过滤 `Appid:` / `TaskListButton` 应用按钮。
   - 增加 `wechat.exe ↔ weixin.exe`、`qq.exe ↔ qqsclauncher.exe` 别名匹配；最小化但仍可见的 IM 窗口直接走异步 `WM_SYSCOMMAND(SC_RESTORE)` 恢复；全部 UIA 路径未命中的极端情况自动降级为经典 IM 主窗体恢复与全局热键兜底（微信 `Ctrl+Alt+W` / QQ `Ctrl+Alt+Z`），杜绝重复启动第二个登录窗口。
2. **全新 Apple 风格磨砂启动台（Launchpad）替代生硬的 Windows 原生开始菜单**：
   - 左键点击 Dock「开始」图标弹出居中圆角毛玻璃启动台（`6×4` 应用网格、弹簧弹性翻页与页面指示圆点、实时搜索过滤、悬停缩放、右键固定到 Dock / 打开文件所在位置）。
   - 底部集成「设置」「访达」「锁定」「电源（睡眠 / 重启 / 关机）」与「原生开始」兜底入口；右键 Dock「开始」图标也可快速切换 Launchpad、原生开始菜单或 `Win+X` 快捷菜单。
3. **状态栏默认移至屏幕右侧（悬浮竖向毛玻璃胶囊栏）**：
   - 新增 `[menubar] position = "right"`（默认）与 `side_width = 46.0`，保留 `"top"` 选项并支持在圆球菜单或托盘菜单一键切换右侧 / 顶部。
   - 竖向胶囊依次集成圆球系统菜单、控制中心、Spotlight、桌面图标开关、动态 U 盘弹出、未读消息角标、电量与竖排 Apple 时钟；窗口最大化时自动淡化穿透不挡滚动条，贴右边缘即刻唤醒；控制中心、桌面图标区与时钟日历小组件均自动避让右侧状态栏。

## v0.6.0 重点修复与升级

1. **打通 Windows 11 任务栏固定应用 ↔ SilkDock 实时联动**：
   - 新增后台 [`TaskbarPinWatcher`](crates/dock-win/src/win_util.rs)，同时监听 `User Pinned\TaskBar` 目录与注册表 `HKCU\...\Explorer\Taskband`（`Favorites` / `FavoritesChanges`），配合 `2.5s` 轻量指纹兜底，在 Windows 中固定、取消固定或拖动排序后约 `0.2s` 内自动同步至 Dock。
   - 使用差异同步（`reconcile_windows_pin_diff`）：新固定应用自动清除旧 `unpinned_keys` 记录并立刻上栏；取消固定同步清理旧快照，同时保留你在 Dock 单独自定义的固定项。托盘右键菜单新增「**立即同步 Windows 任务栏固定应用**」可一键刷新并重载图标缓存。
2. **彻底修复点击 Dock 应用时右下角误弹系统托盘溢出浮窗**：
   - 修复 Windows 11 UIA 按钮匹配中误把任意 `SystemTrayIcon` 图标当作展开箭头（`^`）的 Bug，改为严格匹配溢出箭头控件，并在后台唤起时通过 `SilentOverflowCloakGuard` 保持溢出浮窗 `alpha=0` 并在退出时自动隐藏。
   - 普通 Dock / 桌面 / Spotlight 点击不再无条件触发系统托盘扫描或 `Win+B + Space`，仅控制中心后台面板、消息提醒及需防多开的 IM 应用（微信 / 企微 / QQ / TIM）才允许静默唤起托盘图标。
3. **优化未适配小图标（如 Avantage）的显示比例与清晰度**：
   - 自动识别 Windows Shell 256×256 灰框白底包裹的旧版小图标（中间留白大、主体 ≤ 48%），依次尝试直接读取原始资源的 `PrivateExtractIconsW(64×64)`、`IShellItemImageFactory(48)`、`SHIL_EXTRALARGE` 以及自动去框裁切，告别白框里只剩一个小点。
   - 收紧透明留白裁剪阈值（`0.78 → 0.86`）并将 Dock / 桌面 Squircle 非满铺图标内边距从 `11%` 优化至 `7.5%`（图标占比提升至 `85%`）。

## v0.5.0 重点修复与升级

1. **彻底解决从顶部控制中心打开微信 / QQ 卡死与白屏问题**：
   - 移除易引发跨进程死锁的 `AttachThreadInput` 与同步 `ShowWindow` / `BringWindowToTop`，全面改为异步 `ShowWindowAsync` + `SWP_ASYNCWINDOWPOS`。
   - 禁止对隐藏在托盘的 **Qt（微信 4.x `Weixin.exe`）** / **Electron（QQ NT `QQ.exe`）** 壳窗口强行 `ShowWindow`；改为在后台线程中通过 **Windows 11 UI Automation** 在任务栏保持 `alpha=0` 完全隐身状态下精准触发真实托盘图标（并支持系统托盘溢出浮窗自动唤起），零卡死、零白屏、零任务栏闪烁、零重复登录。
   - 过滤 QQ NT 停放在屏幕外（`-21333, -21333`）的空壳窗口与最小化托盘 Qt 窗口，不再误显示假运行状态。
2. **消除 Dock 打开/还原应用「先虚闪烁」并全面提速动画流畅度**：
   - 移除会造成灰框/虚影闪烁的 `PrintWindow` 截图回退与 CPU 48 条带贴图变形，升级为 **零拷贝 GPU DWM 实时缩略图过渡（`DwmRegisterThumbnail` + `DWMWA_TRANSITIONS_FORCEDISABLED`）**；若目标窗口无法绑定真实缩略图则直接平滑回退原生切换，杜绝虚影闪屏。
   - 主循环空闲轮询降至 `12ms`、首帧唤醒 `dt` 钳制为 `1/120s`，并缓存各屏幕的全屏/最大化检测结果（不再在 120Hz 动画每帧全量 `EnumWindows`），缩放与过渡丝滑跟手。
   - 窗口关闭回归原生 Windows 11 丝滑淡出，避免叠加遮罩抢帧。
3. **全面提升桌面图标与全套界面字体质感**：
   - 为所有透明 DirectComposition 表面强制启用 **`D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE`**（解决预乘 Alpha 下 ClearType 发虚/彩边锯齿）。
   - 自动探测并优先选用 **`PingFang SC` → `HarmonyOS Sans SC` → `MiSans` → `Noto Sans SC` → `Segoe UI Variable Text` → `Microsoft YaHei UI`**。
   - 桌面文件标签改用 **`IDWriteTextLayout` 精确排版与测量**：`400` 常规字重、`12px`、统一行高 `15.5`、长名自动 `…` 省略号、选中蓝底胶囊紧贴单/双行真实文字宽度，未选中改用 3 层柔和 Finder 环境阴影（告别生硬重影）。
4. **Windows 11 系统冲突全面排查与修复**：
   - **OneDrive 重定向桌面兼容**：改用 `SHGetKnownFolderPath(FOLDERID_Desktop / FOLDERID_PublicDesktop)` 读取真实桌面路径。
   - **最大化窗口误判全屏修复**：`is_foreground_fullscreen` 排除 `QUNS_BUSY` 与带标准窗口边框的 `IsZoomed` 最大化应用，仅对真实 D3D/演示全屏自动隐藏。
   - **防误触触发角**：默认关闭右上角触发角（避免悬停最大化窗口 `×` 误开 Spotlight），并在拖拽鼠标期间及双屏共享接缝边缘禁用触发角。
   - **原生任务栏与资源管理器崩溃恢复**：`SetWinEventHook` 回调改为异步隐藏杜绝拖死 `explorer.exe`；监听 `TaskbarCreated` 自动补回系统托盘图标；显示器拓扑变化后退出自动走兜底工作区还原。
   - **窗口交互与光标**：为全部浮窗补齐 `IDC_ARROW` 标准光标，桌面层支持 `WM_NCHITTEST` 自动穿透时钟/日历小组件区域，属性/回收站弹窗改用无主句柄确保始终置前；退出时调用 `DeregisterShellHookWindow`。

## 快捷键与安全恢复

- **`Alt + Space`**：打开 / 关闭 Spotlight 搜索
- **`Ctrl + Alt + Shift + T`**：随时紧急切换 Windows 原生任务栏显隐（同步恢复工作区）
- **命令行强制恢复**：`silkdock.exe --restore-taskbar --restore-desktop`（同时还原原生任务栏、工作区、系统动画开关与桌面图标）
