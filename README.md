# SilkDock (`Windows-to-Mac`)

基于 **Rust + Win32 + `Windows.UI.Composition` + Direct2D 1.1** 的轻量级 Windows 11 macOS 风格桌面 Dock。

无 WebView / 无浏览器内核 / 无 GC，目标常驻内存 **约 10–25 MB**，空闲时 **0% CPU**，鼠标滑动、放大与弹跳由 **60–240Hz `DwmFlush()` VSync 物理弹簧引擎** 驱动。

## 阶段 1（MVP）特性

- **毛玻璃圆角悬浮胶囊**：使用 `Windows.UI.Composition` 的 `HostBackdropBrush` + GPU 圆角几何裁切，宽度随鱼眼放大动态伸缩且**全程零窗口 Resize**，自适应 Windows 明暗主题与高光描边。
- **物理弹簧动画引擎**：
  - 鼠标滑过 raised-cosine 鱼眼波浪放大与间距平滑重排
  - 启动应用弹性跳动（窗口出现后自动收止）与切换轻跳
  - 运行中指示圆点（当前激活窗口高亮圆胶囊）
  - 悬停应用名称毛玻璃气泡
- **低占用与事件驱动**：基于 `SetWinEventHook` + `RegisterShellHookWindow` 监听窗口变化，静止时阻塞于消息队列实现 **0% CPU** 休眠；仅在动画或悬停期间锁定显示器刷新率渲染。
- **智能避让与点击穿透**：动态切换 `WS_EX_TRANSPARENT`（拖拽选区时自动穿透），检测全屏游戏/视频自动隐藏，支持边缘唤醒。
- **安全可逆的原生任务栏隐藏**：
  - 退出时自动恢复（`Drop` 守卫 + `WM_ENDSESSION` + `panic = "unwind"` 钩子）
  - 全局紧急切换快捷键：**`Ctrl + Alt + Shift + T`**
  - 命令行强制恢复：**`silkdock.exe --restore-taskbar`**
- **高清图标与配置**：`SHIL_JUMBO` 高清图标提取与旧版图标左上角裁切、有界 LRU 缓存、`%APPDATA%\SilkDock\config.toml` 自动生成与热重载。

## 快速使用（下载预编译版）

1. 打开仓库 **Actions** 页面，点击最新一次成功的 **Build & Test SilkDock** 运行记录。
2. 下载 **`SilkDock-windows-x86_64`** 压缩包并解压。
3. 运行 `silkdock.exe`。首次启动会自动检测常用应用并生成配置 `%APPDATA%\SilkDock\config.toml`。
4. 右键点击系统托盘的 **SilkDock** 图标，可随时切换原生任务栏显隐、开关自动隐藏、打开配置目录、重载配置或安全退出。

## 本地编译（Windows）

```powershell
cargo test --workspace
cargo build --release -p dock-win
# 产物位于 target\release\silkdock.exe
```

## 工程结构

- `crates/dock-core`：跨平台核心库（物理弹簧、鱼眼布局、窗口分组、主题色板、TOML 配置及单元测试）
- `crates/dock-win`：Windows 11 原生宿主（`Windows.UI.Composition` 合成、Direct2D 渲染、WinEvent 监听、高清图标缓存、托盘菜单与安全守卫）
