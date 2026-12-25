# SilkDock v0.2 (`Windows-to-Mac`)

基于 **Rust + Win32 + `Windows.UI.Composition` + Direct2D 1.1** 的轻量级 Windows 11 macOS 风格桌面套件。

全部窗口（底栏 Dock、顶部菜单栏、实时缩略图预览、Genie 动画层、Spotlight 搜索、桌面时钟日历组件）共享**同一个 `GraphicsCore` GPU 实例**，无 WebView / 无浏览器内核 / 无 GC，静止时阻塞于消息队列保持极低内存占用与近乎 **0% CPU**。

## v0.2.0 新特性

- **macOS Sonoma 光泽感圆角图标**：优先采用 Windows 11 `IShellItemImageFactory` 256×256 高清图标提取，自动采样主色调生成渐变圆角方片底座，叠加**几何裁切的曲面顶部镜面高光（Specular Sheen）**、**1px 渐变内发光描边**与**多层柔和阴影**（可在 `config.toml` 中通过 `icon_style = "raw"` 切换原图模式）。
- **内置光泽感「开始」按钮**：固定在 Dock 最左侧，同样参与鱼眼放大与弹簧跳动——左键呼出 Windows 11 开始菜单，右键打开 Win+X 快捷菜单。
- **顶部仿 Mac 毛玻璃菜单栏**：左侧圆球系统菜单 + 当前活跃应用名；右侧 Spotlight 搜索图标、一键隐藏/显示桌面图标、电量图标与实时中文时钟；全屏应用自动滑出隐藏。
- **悬停实时窗口缩略图预览**：基于 `DwmRegisterThumbnail` 的 GPU 实时卡片，独立标题栏与 `×` 关闭按钮位于缩略图上方不遮挡，点击直接切换或通过 Genie 动效恢复窗口。
- **macOS Genie 最小化 / 恢复飞入动画**：24 条带曲面漏斗变形（`PrintWindow` 快照 + 透明玻璃兜底），窗口顺滑吸入或弹出对应的 Dock 图标位置。
- **Spotlight 居中毛玻璃搜索（`Alt + Space`）**：模糊搜索开始菜单 `.lnk` 应用、固定应用、已打开窗口与系统命令，内置实时算式计算器（按 `Enter` 复制结果），完整支持中文输入法。
- **屏幕触发角（Hot Corners）**：默认左上角多任务视图（Mission Control）、右上角 Spotlight、右下角显示桌面，支持驻留延迟与全屏游戏防误触。
- **桌面视觉焕新**：一键安全隐藏/恢复桌面图标 + 位于桌面壁纸层（`HWND_BOTTOM`）可拖动的**毛玻璃时钟与月历小组件**（自动记忆位置）。

## 快捷键与安全恢复

- **`Alt + Space`**：打开 / 关闭 Spotlight 搜索
- **`Ctrl + Alt + Shift + T`**：随时紧急切换 Windows 原生任务栏显隐
- **命令行强制恢复**：`silkdock.exe --restore-taskbar --restore-desktop`
- **异常保护**：退出、注销或 panic 时自动恢复被隐藏的原生任务栏与桌面图标。

## 下载与使用

1. 打开仓库 **Actions** 页面，进入最新成功的 **Build & Test SilkDock** 运行记录。
2. 下载 **`SilkDock-windows-x86_64`** 压缩包并解压运行 `silkdock.exe`。
3. 配置文件位于 `%APPDATA%\SilkDock\config.toml`（完全兼容 v0.1.0 旧配置）。

## 工程结构

- `crates/dock-core`：跨平台核心库（弹簧引擎、布局/鱼眼、日历计算、Spotlight 搜索与计算器、主题色板、TOML 配置及单元测试）
- `crates/dock-win`：Windows 11 原生宿主（共享 `GraphicsCore`、质感 Dock、顶部菜单栏、实时预览、Genie 动画、Spotlight、Hot Corners、桌面组件、图标提取与安全守卫）
