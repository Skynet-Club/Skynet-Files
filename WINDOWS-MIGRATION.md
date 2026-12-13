# 天网·文件管理器 — Windows 迁移

## 结论

**已有基础**：Windows 资源/manifest、`trash`（IFileOperation）、`tray-icon`、`portable-pty` 的 ConPTY 路径、`build-windows.sh` 都已经存在。

**主要缺口**：
1. Linux 采集后端依赖 strace/`/proc`；Windows 要改用 USN Journal、ReadDirectoryChangesW 或 ETW。先确定“谁动过文件”在 NTFS 上能做到什么粒度。
2. 路径大小写、长路径、文件 ID、硬链接/符号链接、回收站语义。
3. SQLite 账本在 Windows 的文件锁/WAL 行为要重测。
4. 终端/PTY 的退出、尺寸、清理；`portable-pty` 走 ConPTY。
5. 托盘在 Windows 主线程消息循环中的生命周期。
6. 安装包/升级/服务（如采集器作为服务）。

**第一步**：跑通现有 Windows build；用 ReadDirectoryChangesW 做最小采集 PoC，再决定是否上 USN/ETW。

## 通用前提

先读顶层 `WINDOWS-MIGRATION.md` 和 `RESTORE.md`。所有项目共同要处理：
路径/编码、PTY/进程、Unix socket/服务化、托盘、安装包与代码签名、Windows CI。

## 本项目的验收

- 干净 Windows 机器按 `PROJECT.md` 能构建；
- 原有测试通过，或明确列出 `#[cfg(windows)]` 跳过项；
- 至少一个真实任务端到端可用；
- 安装/卸载/升级不破坏用户数据；
- 不把 token、数据库、用户配置带进安装包。
