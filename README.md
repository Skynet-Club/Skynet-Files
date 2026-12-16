<p align="center">
  <img src="docs/icon.png" width="96" height="96" alt="Skynet · Files icon">
</p>

<h1 align="center">Skynet · Files / 天网·文件管理器</h1>

<p align="center">
  <strong>Windows 10 / 11 · 中英双语 · 双窗格文件管理器</strong><br>
  <strong>A bilingual, dual-pane file manager for Windows 10 / 11.</strong>
</p>

<p align="center">
  <img alt="Platform" src="https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0078D4">
  <img alt="UI" src="https://img.shields.io/badge/UI-%E4%B8%AD%E6%96%87%20%2F%20English-2ea44f">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-2021-f74c00">
  <img alt="License" src="https://img.shields.io/badge/license-MIT-blue">
</p>

> **Platform / 平台：Windows 10 / 11**
> 本项目面向 Windows 桌面文件管理，不追求跨平台文件管理器的功能对齐。
> This project targets Windows desktop file management.

---

## 中文

**天网·文件管理器 / Skynet · Files** 是一个轻量、快速、键盘优先的双窗格文件管理器。内容层图标全部来自 Windows Shell，右键菜单使用资源管理器原生菜单，常用操作尽量与资源管理器保持一致。

### 功能

- **单栏 / 双栏 / 三栏**：每栏独立地址、历史、选中项和视图模式。
- **Windows 系统图标**：文件夹、图片、HTML、DOCX、PDF、压缩包等统一使用资源管理器图标；内容层不再内置自定义文件图标。
- **资源管理器式地址栏**：逐级面包屑、系统图标、点击跳级；下拉列表与资源管理器导航窗格同序（C/D 盘在最上面，分隔线下依次是主文件夹、图库、视频、图片、文档、下载、音乐、桌面、用户），每项带系统图标，列表本身不弹悬停提示；下拉宽度与地址栏一致并左右对齐。
- **完整文件操作**：复制、剪切、粘贴、拖拽、重命名、回收站删除、永久删除、撤销。背景右键菜单里的「新建」按系统 `ShellNew` 模板生成（文件夹、文本文档及已安装程序的模板），新建完直接进入就地改名，和资源管理器一致。
- **系统剪贴板**：Windows `CF_HDROP`，可从资源管理器复制文件后直接粘进来，也可复制到资源管理器 / 微信 / 聊天工具。
- **详情列表**：名称 / 大小 / 修改时间列头可点击排序，目录始终在文件前面。
- **中 / En 切换**：标题栏右上角语言按钮，界面主文案与快捷键说明中英切换。
- **快捷键帮助**：`F1` 或工具栏键盘图标，弹窗按分组列出全部快捷键。
- **双击 / 回车打开**：文件和目录都走系统默认动作；没有关联时直接弹「打开方式」。
- **内嵌终端**：`Ctrl + 反引号` 打开，跟随当前窗格目录。
- **进度与速度**：大文件或文件夹搬运时显示百分比、速度、剩余大小、ETA 和取消。
- **就地重命名**：F2（或新建完）直接选中文件名主干就地编辑，回车或失焦提交，Esc 取消；改名后光标仍停在那一项。
- **权限提醒**：搬运被系统拒绝时，提示是否以管理员身份重启；选“否”则保持原状态，下次拖动再提示。
- **双渲染后端**：默认 wgpu / DX12（Windows 11 兼容性优先）；设置 `SKYNET_RENDERER=glow` 或使用低内存启动器可切到 OpenGL，简单目录下专用工作集约 **56 MB**。系统图标与缩略图都有 LRU 上限。

### 截图

<p align="center">
  <img src="docs/screenshots/main-zh.png" width="49%" alt="中文界面">
  <img src="docs/screenshots/main-en.png" width="49%" alt="English UI">
</p>

| 快捷键帮助 / Shortcuts | 搬运进度 / Progress |
|---|---|
| <img src="docs/screenshots/shortcuts-zh.png" width="100%" alt="快捷键"> | <img src="docs/screenshots/progress.png" width="100%" alt="进度"> |

<p align="center">
  <img src="docs/screenshots/address-bar.png" width="72%" alt="地址栏下拉">
</p>

### 构建

要求：Windows 10/11、Rust stable、Visual Studio Build Tools（MSVC）。

```powershell
cargo build --release -p skynet-files
.\target\release\skynet-files.exe
```

发布包与更新：

- https://github.com/Skynet-Club/Skynet-Files/releases

### 快捷键

| 按键 | 操作 |
|---|---|
| `Enter` | 打开文件 / 进入目录 |
| `Backspace` / `Alt+↑` | 上一级 |
| `Alt+←` / `Alt+→` | 后退 / 前进 |
| `F4` | 聚焦地址栏 |
| `F5` / `Ctrl+R` | 刷新 |
| `F6` / `Tab` | 切换窗格 |
| `F1` | 快捷键帮助 |
| `F11` | 全屏 |
| `F2` | 重命名 |
| `Ctrl+Shift+N` | 新建文件夹 |
| `Ctrl+C` / `X` / `V` | 复制 / 剪切 / 粘贴 |
| `Ctrl+A` / `Ctrl+Z` | 全选 / 撤销 |
| `Delete` / `Shift+Delete` | 回收站 / 永久删除 |
| `Alt+Enter` | 属性 |
| `Ctrl+Shift+C` | 复制完整路径 |
| `Ctrl + 反引号` | 内嵌终端 |
| `Ctrl+F5` / `Ctrl+F6` | 复制 / 移动到下一栏 |

---

## English

**Skynet · Files** is a lightweight, fast, keyboard-first dual-pane file manager for Windows 10/11. File icons come from the Windows Shell, the context menu is the native Explorer menu, and common interactions follow Explorer conventions.

### Features

- **One / two / three panes**: independent path, history, selection and view mode per pane.
- **Windows shell icons**: folders, images, HTML, DOCX, PDF and archives use Explorer icons. No custom file-type icons in the content layer.
- **Explorer-style address bar**: breadcrumbs, shell icons, click-to-jump; the dropdown follows the Explorer navigation pane (drives on top, then below a divider: Home, Gallery, Videos, Pictures, Documents, Downloads, Music, Desktop, user) with system icons and no hover tooltips, at the same width and edges as the address bar.
- **Complete file operations**: copy, cut, paste, drag & drop, rename, recycle bin, permanent delete and undo. The background right-click **New** submenu is built from the system `ShellNew` templates (folder, text document, installed apps) and starts inline rename right after creation, matching Explorer.
- **System clipboard**: writes Windows `CF_HDROP`; paste files copied in Explorer, or copy files into Explorer / WeChat / chat apps.
- **Details list**: sortable Name / Size / Modified headers, directories first.
- **中 / En switch**: language button at the top-right; main UI and shortcut help switch between Chinese and English.
- **Shortcut help**: `F1` or the keyboard icon in the toolbar.
- **Double-click / Enter**: opens files and enters folders via the system default action; no association opens the “Open with” dialog.
- **Embedded terminal**: `Ctrl + backtick`; follows the active pane.
- **Progress and speed**: percentage, throughput, remaining size, ETA and cancel for large transfers.
- **Inline rename**: F2 (or right after New) selects the name stem and edits in place; Enter or focus loss commits, Esc cancels. The selection survives the refresh.
- **Elevation prompt**: when a transfer is denied by the system, asks whether to restart as administrator; choosing No keeps the current state and the prompt returns on the next drag.
- **Two renderer backends**: wgpu / DX12 by default (prioritizing Windows 11 compatibility); set `SKYNET_RENDERER=glow` or use the low-memory launcher for OpenGL, about **56 MB** private working set on a simple directory. Shell icons and thumbnails use bounded LRU caches.

### Screenshots

<p align="center">
  <img src="docs/screenshots/main-en.png" width="49%" alt="English UI">
  <img src="docs/screenshots/main-zh.png" width="49%" alt="Chinese UI">
</p>

| Shortcuts | Progress |
|---|---|
| <img src="docs/screenshots/shortcuts-en.png" width="100%" alt="Keyboard shortcuts"> | <img src="docs/screenshots/progress.png" width="100%" alt="Transfer progress"> |

### Build

Requirements: Windows 10/11, Rust stable, Visual Studio Build Tools (MSVC).

```powershell
cargo build --release -p skynet-files
.\target\release\skynet-files.exe
```

Releases:

- https://github.com/Skynet-Club/Skynet-Files/releases

### Keyboard shortcuts

| Key | Action |
|---|---|
| `Enter` | Open file / enter folder |
| `Backspace` / `Alt+↑` | Up one level |
| `Alt+←` / `Alt+→` | Back / forward |
| `F4` | Focus address bar |
| `F5` / `Ctrl+R` | Refresh |
| `F6` / `Tab` | Switch pane |
| `F1` | Keyboard shortcuts |
| `F11` | Fullscreen |
| `F2` | Rename |
| `Ctrl+Shift+N` | New folder |
| `Ctrl+C` / `X` / `V` | Copy / cut / paste |
| `Ctrl+A` / `Ctrl+Z` | Select all / undo |
| `Delete` / `Shift+Delete` | Recycle bin / delete permanently |
| `Alt+Enter` | Properties |
| `Ctrl+Shift+C` | Copy full path |
| `Ctrl + backtick` | Embedded terminal |
| `Ctrl+F5` / `Ctrl+F6` | Copy / move to next pane |

---

## License

MIT