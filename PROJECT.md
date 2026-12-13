# 天网档案 / Archive

- 仓库目录：`skynet-archive`
- 当前版本：0.7.8
- 当前提交：`dd7d48b`（分支 `main`）
- 工作树状态：工作树中有未跟踪的旧版本目录/备份，迁移包已排除
- 迁移包生成日期：2026-12-02

## 这是什么

记录“这台机器上的文件被谁动过”，并且能被独立复算；双窗格文件管理器、CLI、MCP、账本。

## 技术栈

Rust workspace；crates/core、probe、ledger、cli、traps、gui、mcp、scan；eframe/egui、portable-pty、vt100、SQLite；Windows 已有 trash/tray-icon/winresource 依赖和 app.manifest。

## 代码入口

- `crates/gui`: 双窗格 GUI、内嵌终端、托盘
- `crates/ledger`: 文件变更账本
- `crates/probe` / `crates/scan`: 采集/扫描
- `crates/cli`: 命令行
- `crates/mcp`: MCP 接口
- `scripts/build-windows.sh`、`scripts/install-*`、`systemd/`
- `fixtures/`: strace/文件操作测试样本

## 构建与测试

```bash
cargo test
cargo build --release
./scripts/run-gui.sh
./scripts/build-windows.sh   # 现有 Windows 构建入口，先验证
```

## 文档索引

- `README.md`：产品定位和 v0.0.2 能力
- `docs/collector.md`：采集器
- `docs/scan.md`：扫描
- `docs/manual.md`：使用手册
- `docs/blindspots.md`：已知盲区
- `docs/gui-style.md`、`docs/mcp.md`
- `fixtures/`：真实 strace 样本

## 当前上下文

- `git-history.bundle` 保留完整 git 历史；工作树源码是当前实际状态。
- 迁移包没有带 `target/`、`dist/`、`.venv/`、运行时数据库/密钥；第一次构建前按 README/MANUAL 生成本地配置。
- 详细 Windows 风险见同目录 `WINDOWS-MIGRATION.md`；未提交源码见 `WORKTREE*.patch`（如有）。

- `ENVIRONMENT.md`：自动扫描的环境变量清单
- `.github/workflows/windows-ci.yml`：Windows CI 基线
