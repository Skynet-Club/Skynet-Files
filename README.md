# 天网·文件管理器 / Skynet Files

**轻量、快速、键盘优先的双窗格文件管理器。**

不是安全软件，不做沙箱，不做全盘监控，也不记录“谁动过文件”。
目标只有三个：**打开快、操作快、搬运快。**

## 核心能力

- **单栏 / 双栏 / 三栏**：每栏独立地址、历史、选中项和视图模式，Tab 切换当前栏。
- **Windows 系统图标**：文件夹、图片、HTML、DOCX、PDF、压缩包等统一使用资源管理器图标。
- **资源管理器式地址栏**：逐级面包屑、系统图标、点击跳级、下拉最近路径，`Ctrl+L` / `Alt+D` 直接编辑。
- **完整文件操作**：复制、剪切、粘贴、拖拽、重命名、新建目录、回收站删除、永久删除、撤销。
- **多选**：`Ctrl+点击` 增减选择，`Shift+点击` 范围选择；所有选中的文件进入同一个搬运队列。
- **内嵌终端**：`F4` 打开，默认 PowerShell 7 / Windows PowerShell 5.1 / cmd；终端跟随当前窗格目录。
- **快速筛选与缩略图**：边输边筛；图片后台解码，目录枚举和缩略图不阻塞 UI。
- **精致进度条**：大文件复制/移动时，底部状态栏显示速度、剩余大小、ETA、百分比和取消按钮。

## 性能设计

搬运引擎在 `crates/transfer`，独立于 UI：

- Windows 优先使用 `CopyFileExW`，失败回退分块读写。
- 同卷复制优先尝试块克隆（`FSCTL_DUPLICATE_EXTENTS_TO_FILE`），不重复搬字节。
- 支持稀疏文件、长路径（`\\?\`）、跨卷移动。
- 目录内文件并发复制；并发度按介质自适应：HDD 1–2，SSD / NVMe 4–16，小文件有独立上限。
- 目录扫描、删除、撤销、复制/移动全部在后台线程执行，UI 主线程只轮询进度。
- `Fast` 模式只搬运；`Verify` 模式边搬边算 SHA-256，跨卷移动强制校验。
- 实测（本机 NVMe）：单文件约 1.9 GB/s，20 × 256 MB 约 2.3 GB/s，20000 × 4 KB 约 3000 files/s。

## 快捷键

作用于当前窗格：

```text
↑ / ↓              移动选中
Enter              打开 / 进入目录
Backspace          上一级
Tab                切换窗格
Alt+← / Alt+→      后退 / 前进
Ctrl+L / Alt+D     编辑地址栏
F2                 重命名
F4                 内嵌终端
F5                 复制到下一栏
F6                 移动到下一栏
F7                 新建目录
F8                 移入回收站
Shift+F8           永久删除
Delete             移入回收站
Ctrl+C / X / V     复制 / 剪切 / 粘贴
Ctrl+Z             撤销
Ctrl+A             全选
Ctrl+R             刷新
Ctrl+Shift+C       复制完整路径
Ctrl+Shift+T       管理员终端
```

终端内保留标准组合键：`Ctrl+C`、`Ctrl+D`、`Ctrl+L` 等直接发给 shell。

## 构建

Windows：

```powershell
cargo build --release -p skynet-files
cargo run --release -p skynet-files
```

Linux：

```bash
cargo build --release -p skynet-files
./scripts/run-gui.sh
```

测试：

```powershell
cargo test -p skynet-files
```

## 目录

```text
crates/gui       界面、窗格、地址栏、终端、系统图标
crates/transfer  复制/移动引擎、并发、校验、块克隆
crates/core      平台时间与基础模型
docs/            界面规范与使用说明
scripts/         构建、桌面安装、运行脚本
```

## 边界

- 不记录文件访问历史，不做 AI 审计，不维护账本。
- 不拦截、不隔离、不做安全防护。
- 不追求“替代资源管理器”的全部功能；只把日常文件管理做轻、做快、做顺手。