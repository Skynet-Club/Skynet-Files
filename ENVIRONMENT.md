# skynet-archive — Environment variables

自动扫描源码得到的变量清单；不含变量值，也不是完整配置文档。
Windows 上迁移时逐个确认默认值、路径语义和是否需要改为 `%APPDATA%`/`%LOCALAPPDATA%`。

| Variable | 出现文件（示例） |
|---|---|
| `CARGO_CFG_TARGET_OS` | crates/gui/build.rs |
| `CARGO_PKG_VERSION` | crates/cli/src/main.rs, crates/mcp/src/main.rs |
| `COMSPEC` | crates/gui/src/term.rs |
| `HOME` | crates/cli/src/bin/skyarc-collect.rs, crates/cli/src/ledger_cmds.rs, crates/cli/src/scan_cmds.rs … |
| `LOCALAPPDATA` | crates/gui/src/main.rs, crates/gui/src/term.rs, crates/mcp/src/main.rs |
| `LOGNAME` | crates/gui/src/main.rs |
| `SHELL` | crates/gui/src/term.rs |
| `SKYARC_ADDR_DROP` | crates/gui/src/main.rs |
| `SKYARC_CONFIRM_CLOSE` | crates/gui/src/main.rs |
| `SKYARC_COPY_THREADS` | crates/gui/src/platform.rs, crates/gui/src/transfer.rs |
| `SKYARC_VERIFY` | crates/transfer/src/lib.rs, crates/gui/src/main.rs |
| `SKYARC_CRUMB_HOVER` | crates/gui/src/main.rs |
| `SKYARC_CTX` | crates/gui/src/main.rs |
| `SKYARC_DEBUG_BOOT` | crates/gui/src/main.rs |
| `SKYARC_DEBUG_DPI` | crates/gui/src/main.rs |
| `SKYARC_DEBUG_DRAG` | crates/gui/src/main.rs |
| `SKYARC_DEBUG_FACTS` | crates/gui/src/main.rs |
| `SKYARC_DEBUG_FID` | crates/probe/src/fanotify.rs |
| `SKYARC_DEBUG_FOOT` | crates/gui/src/main.rs |
| `SKYARC_DEBUG_ORIGIN` | crates/gui/src/main.rs |
| `SKYARC_DEBUG_TX` | crates/gui/src/transfer.rs |
| `SKYARC_FILTER` | crates/gui/src/main.rs |
| `SKYARC_FRAME_LOG` | crates/gui/src/main.rs |
| `SKYARC_LAYOUT` | crates/gui/src/main.rs |
| `SKYARC_LEDGER` | crates/gui/src/main.rs, crates/mcp/src/main.rs |
| `SKYARC_LEDGER_DIR` | crates/cli/src/ledger_cmds.rs, crates/gui/src/main.rs, crates/mcp/src/main.rs |
| `SKYARC_MARKS` | crates/gui/src/main.rs |
| `SKYARC_MARQUEE` | crates/gui/src/main.rs |
| `SKYARC_NO_DEDUP` | crates/cli/src/bin/skyarc-collect.rs |
| `SKYARC_QA_KEY` | crates/gui/src/main.rs |
| `SKYARC_QA_XFER` | crates/gui/src/main.rs |
| `SKYARC_QUERY` | crates/gui/src/main.rs |
| `SKYARC_REC_PANEL` | crates/gui/src/main.rs |
| `SKYARC_REC_SCOPE_EDIT` | crates/gui/src/main.rs |
| `SKYARC_SCREENSHOT` | crates/gui/src/main.rs |
| `SKYARC_SELECT` | crates/gui/src/main.rs |
| `SKYARC_SHOT_FRAMES` | crates/gui/src/main.rs |
| `SKYARC_START` | crates/gui/src/main.rs |
| `SKYARC_START_RIGHT` | crates/gui/src/main.rs |
| `SKYARC_TERM` | crates/gui/src/main.rs |
| `SKYARC_TERM_2` | crates/gui/src/main.rs |
| `SKYARC_TERM_2_DIR` | crates/gui/src/main.rs |
| `SKYARC_TERM_CMD` | crates/gui/src/main.rs |
| `SKYARC_TERM_SHELL` | crates/gui/src/term.rs |
| `SKYARC_TERM_SPLIT` | crates/gui/src/main.rs |
| `SKYARC_THUMB_DEBUG` | crates/gui/src/main.rs |
| `SKYARC_TRAY_HIDE` | crates/gui/src/main.rs |
| `SKYARC_VIEW` | crates/gui/src/main.rs |
| `SKYARC_WATCH` | crates/probe/src/fanotify.rs |
| `USER` | crates/gui/src/main.rs |
| `USERNAME` | crates/gui/src/main.rs |
| `USERPROFILE` | crates/cli/src/scan_cmds.rs, crates/gui/src/main.rs, crates/mcp/src/main.rs |
| `WAYLAND_DISPLAY` | crates/gui/src/platform.rs |
| `XDG_DATA_HOME` | crates/cli/src/ledger_cmds.rs, crates/gui/src/main.rs, crates/mcp/src/main.rs |
