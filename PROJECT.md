# 天网·文件管理器 / Skynet Files

- 产品名：天网·文件管理器
- 英文名：Skynet Files
- 可执行文件：`skynet-files.exe`
- 当前版本：0.7.15

## 这是什么

轻量、快速、键盘优先的双窗格文件管理器。支持单栏/双栏/三栏、Windows 系统图标、
资源管理器式地址栏、拖拽与多选、撤销、内嵌 PowerShell 终端，以及带进度/速度/ETA 的后台搬运。

## 技术栈

Rust workspace；GUI 使用 eframe/egui，终端使用 portable-pty + vt100，
Windows 图标通过 Shell API 获取，搬运引擎位于 `crates/transfer`。

## 代码入口

- `crates/gui`：界面、窗格、地址栏、终端、托盘
- `crates/transfer`：复制/移动、并发、校验、块克隆
- `crates/core`：平台时间与基础模型
- `scripts/build-windows.sh`、`scripts/run-gui.sh`、`scripts/install-desktop.sh`

## 构建与测试

```powershell
cargo build --release -p skynet-files
cargo test -p skynet-files
```

## 产品边界

不做账本、不做 AI 审计、不做采集器、不做安全拦截、不做沙箱。