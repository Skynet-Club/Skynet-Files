//! 内嵌终端。
//!
//! 为什么不做「打开新窗口」：文件管理器最常用的动作就是「在这个目录干点活」，
//! 弹一个新窗口会让人在两个窗口之间来回切，而且新窗口完全不知道你刚才选中了什么。
//! 内嵌的终端能跟着窗格走——你在左边进到哪个目录，它就 cd 到哪个目录。
//!
//! 只用两个依赖，都不重：`portable-pty` 开伪终端，`vt100` 把 ANSI 流喂成屏幕网格。
//! 不引 alacritty_terminal：它是完整的终端仿真器（滚动回看、超链接、六el），
//! 我们只要「能把命令打进去、能看见输出」，多引的那几十个依赖全是负担。
//!
//! 第一版刻意没做（写在这里，不假装有）：ANSI 颜色渲染、鼠标选中复制、滚动回看。
//! 现在所有文字同色，`ls --color` 的颜色会丢——能用，但不好看，下一步补。

use std::io::{Read, Write};

/// 终端诊断日志。**必须写文件，不能只用 eprintln!**
///
/// 这个程序是 GUI 子系统（`windows_subsystem = "windows"`），
/// Windows 上根本没有控制台——`eprintln!` 的输出**直接丢弃**。
/// 于是「终端不能用」这件事在那边完全无法排查：用户看不到原因，
/// 我也拿不到日志。这一层就是补这个洞的。
///
/// 位置：数据目录下的 `term.log`（和账本、state.json 放一起）。
/// 只追加、每次启动写一行分隔，不清空——出问题时要看的是上一次。
pub fn log(msg: &str) {
    use std::io::Write as _;
    let dir = data_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("term.log"))
    {
        let t = skyarchive::time::now();
        let _ = writeln!(f, "[{} {}] {}", t.short(), t.second, msg);
    }
    // 调试构建里也照旧打到 stderr（Linux 上方便）
    if cfg!(debug_assertions) {
        eprintln!("[term] {msg}");
    }
}

/// 安装 panic 日志钩子。
///
/// Windows GUI 子系统没有控制台，panic 默认什么都不留下。把它写进 term.log，
/// 至少用户还能从界面上的「打开日志」拿到现场。
pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "未知 panic".to_string()
        };
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "?".into());
        let bt = std::backtrace::Backtrace::force_capture();
        log(&format!(
            "PANIC {msg} @ {loc}\nrenderer={:?}\n{bt}",
            std::env::var("SKYNET_RENDERER")
        ));
    }));
}
/// 数据目录，和 main.rs 的 data_dir() 同一个语义。
fn data_dir() -> std::path::PathBuf {
    #[cfg(windows)]
    {
        if let Ok(d) = std::env::var("LOCALAPPDATA") {
            return std::path::PathBuf::from(d).join("skynet-files");
        }
    }
    if let Ok(d) = std::env::var("HOME") {
        return std::path::PathBuf::from(d).join(".local/share/skynet-files");
    }
    std::path::PathBuf::from(".")
}

/// 日志文件路径，给界面显示用。
pub fn log_path() -> String {
    data_dir().join("term.log").display().to_string()
}
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};

use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};

fn find_in_path(name: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p.to_string_lossy().into_owned());
        }
    }
    None
}
/// 该起哪个 shell。
///
/// Unix 认 `$SHELL`；Windows 认不到那个变量，只能按「装了哪个就用哪个」的顺序试。
/// 判据是文件存在而不是版本号——PowerShell 7 装在 `%ProgramFiles%\PowerShell\7`，
/// 系统自带的 5.1 在 `System32\WindowsPowerShell`，位置是固定的。
fn default_shell(override_shell: Option<&str>) -> String {
    // 显式指定优先：界面上选了哪个就用哪个，其次看环境变量。
    // 自动探测猜错时（一台机器装了三种 PowerShell、或者 shell 在非常规位置），
    // 用户得有一条不用等我们改代码的路。
    if let Some(s) = override_shell {
        if !s.trim().is_empty() {
            log(&format!("界面指定了 shell：{s}"));
            return s.to_string();
        }
    }
    if let Ok(s) = std::env::var("SKYARC_TERM_SHELL") {
        if !s.trim().is_empty() {
            log(&format!("SKYARC_TERM_SHELL 指定了：{s}"));
            return s;
        }
    }
    #[cfg(windows)]
    {
        // Windows 默认用 PowerShell：优先 PowerShell 7，其次系统自带 5.1，
        // 最后才退到 cmd.exe。用户按 F4 想要的是「能干活」，不是「最保险」。
        let sep = std::path::MAIN_SEPARATOR;
        let mut cands: Vec<String> = Vec::new();
        if let Ok(pf) = std::env::var("ProgramFiles") {
            cands.push(format!("{pf}{sep}PowerShell{sep}7{sep}pwsh.exe"));
        }
        if let Ok(la) = std::env::var("LOCALAPPDATA") {
            cands.push(format!(
                "{la}{sep}Microsoft{sep}WindowsApps{sep}pwsh.exe"
            ));
        }
        let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:".to_string());
        cands.push(format!(
            "{sys_root}{sep}System32{sep}WindowsPowerShell{sep}v1.0{sep}powershell.exe"
        ));
        if let Some(p) = find_in_path("pwsh.exe") {
            cands.push(p);
        }
        if let Some(p) = find_in_path("powershell.exe") {
            cands.push(p);
        }
        if let Ok(c) = std::env::var("COMSPEC") {
            cands.push(c);
        }
        cands.push("cmd.exe".to_string());

        log("── 这台机器上的 shell ──");
        for c in &cands {
            let has_path = c.contains(sep);
            let exists = !has_path || std::path::Path::new(c).exists();
            log(&format!("  {}  {}", if exists { "有" } else { "无" }, c));
        }
        let chosen = cands
            .iter()
            .find(|c| !c.contains(sep) || std::path::Path::new(c).exists())
            .cloned()
            .unwrap_or_else(|| std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into()));
        log(&format!("选定：{chosen}"));
        return chosen;
    }
    
#[cfg(not(windows))]
    {
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into())
    }
}

pub struct Term {
    pub parser: vt100::Parser,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    rx: Receiver<Vec<u8>>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    pub open: bool,
    /// 终端当前所在目录。用于在标题条上告诉人「这个终端在哪」。
    pub dir: PathBuf,
    /// 上一次同步给 pty 的尺寸，避免每帧都 resize。
    size: (u16, u16),
    /// 当前 shell 是不是 PowerShell。
    is_powershell: bool,
    /// 跨 chunk 的 DSR/DA 探测尾巴。
    probe_tail: Vec<u8>,
}

impl Term {
    pub fn spawn(dir: &Path, rows: u16, cols: u16) -> Result<Self, String> {
        Self::spawn_with(dir, rows, cols, None)
    }

    /// 指定用哪个 shell 起。`None` = 按平台默认。
    pub fn spawn_with(
        dir: &Path,
        rows: u16,
        cols: u16,
        shell: Option<String>,
    ) -> Result<Self, String> {
        // 整个开终端过程包在 catch_unwind 里。
        //
        // 为什么必须：`portable-pty` 的 Windows 后端在 ConPTY 不可用时
        // 是 `expect()` **panic**，不是返回 Err（见它的 win/psuedocon.rs
        // 的 load_conpty）。我们在 Result 上做的所有错误处理都拦不住，
        // 后果是整个程序在那一帧炸掉。
        let sh = shell.clone();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            Self::spawn_inner(dir, rows, cols, sh.as_deref())
        }));
        match r {
            Ok(v) => v,
            Err(p) => {
                let msg = panic_msg(&p);
                log(&format!("spawn 发生 panic：{msg}"));
                Err(format!(
                    "开终端时程序内部出错（不是你的问题）：\n  {msg}\n\
                     这通常是 Windows 缺少 ConPTY 支持（需要 Windows 10 1809 或更新）。\n\
                     详细日志：{}",
                    log_path()
                ))
            }
        }
    }

    fn spawn_inner(
        dir: &Path,
        rows: u16,
        cols: u16,
        shell: Option<&str>,
    ) -> Result<Self, String> {
        log(&format!(
            "启动终端：dir={} size={rows}x{cols}",
            dir.display()
        ));
        let pty = native_pty_system();
        let pair = pty
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| {
                log(&format!("openpty 失败：{e}"));
                format!("开伪终端失败：{e}\n详细日志：{}", log_path())
            })?;
        log("openpty 成功");

        let shell = default_shell(shell);
        log(&format!("选定的 shell：{shell}"));
        let is_powershell = {
            let s = shell.to_ascii_lowercase();
            s.contains("powershell") || s.contains("pwsh")
        };
        let mut cmd = CommandBuilder::new(&shell);
        if is_powershell {
            // 不要横幅；提示符立刻可用。
            cmd.arg("-NoLogo");
        }
        cmd.cwd(dir);
        // 告诉对方自己有 256 色能力；程序会因此少吐一些降级控制序列。
        cmd.env("TERM", "xterm-256color");

        let child = pair.slave.spawn_command(cmd).map_err(|e| {
            // 报错要带上「试图起什么、在哪个目录」——这两个是排查的全部信息。
            log(&format!("spawn_command 失败：{e}（shell={shell}）"));
            format!(
                "起 shell 失败：{e}\n  shell: {shell}\n  目录: {}\n详细日志：{}",
                dir.display(),
                log_path()
            )
        })?;
        log("spawn_command 成功");
        // 必须把 slave 放掉：留着它，pty 的对端永远等不到 EOF。
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader().map_err(|e| {
            log(&format!("try_clone_reader 失败：{e}"));
            format!("接不了输出：{e}\n详细日志：{}", log_path())
        })?;
        let writer = pair.master.take_writer().map_err(|e| {
            log(&format!("take_writer 失败：{e}"));
            format!("接不了输入：{e}\n详细日志：{}", log_path())
        })?;
        log("拿到了读写端");

        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            let mut total = 0usize;
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => {
                        log(&format!("读线程 EOF（共读到 {total} 字节），shell 已退出"));
                        break;
                    }
                    Ok(n) => {
                        if total == 0 {
                            log(&format!("读到第一批输出：{n} 字节"));
                        }
                        total += n;
                        if tx.send(buf[..n].to_vec()).is_err() {
                            log("界面那边已经不要了，读线程退出");
                            break;
                        }
                    }
                    Err(e) => {
                        // 以前这里是静默 break：读失败 → 线程退出 → 界面永远空白，
                        // 看起来就是「终端不能用」，而原因一个字都没留下。
                        log(&format!("读线程退出：{e}（已读 {total} 字节）"));
                        break;
                    }
                }
            }
        });

        Ok(Self {
            parser: vt100::Parser::new(rows, cols, 2000),
            master: pair.master,
            writer,
            rx,
            child,
            open: true,
            dir: dir.to_path_buf(),
            size: (rows, cols),
            is_powershell,
            probe_tail: Vec::new(),
        })
    }

    /// 每帧调用：把这段时间收到的输出喂给解析器。非阻塞。
    pub fn pump(&mut self) {
        let mut want_dsr = false;
        let mut want_status = false;
        while let Ok(chunk) = self.rx.try_recv() {
            let mut probe = std::mem::take(&mut self.probe_tail);
            probe.extend_from_slice(&chunk);
            if probe.windows(4).any(|w| w == b"\x1b[6n") {
                want_dsr = true;
            }
            if probe.windows(4).any(|w| w == b"\x1b[5n") {
                want_status = true;
            }
            let keep = probe.len().saturating_sub(3);
            self.probe_tail = probe[keep..].to_vec();
            self.parser.process(&chunk);
        }
        if want_status {
            self.send(b"\x1b[0n");
        }
        if want_dsr {
            // Windows PowerShell 5.1 启动时会发 ESC[6n 等光标位置；
            // 不回它，PowerShell 就一直等，界面看起来就是空终端。
            let (row, col) = self.parser.screen().cursor_position();
            self.send(format!("\x1b[{};{}R", row + 1, col + 1).as_bytes());
        }
    }

    pub fn send(&mut self, bytes: &[u8]) {
        if self.writer.write_all(bytes).is_err() {
            return;
        }
        let _ = self.writer.flush();
    }

    /// 让终端进入某个目录。只发 `cd`，不重启 shell —— 重启会丢掉历史和环境变量。
    pub fn cd(&mut self, dir: &Path) {
        let s = dir.to_string_lossy();
        let line = {
            #[cfg(windows)]
            {
                if self.is_powershell {
                    // PowerShell：Set-Location -LiteralPath 把整串当字面路径。
                    format!("Set-Location -LiteralPath '{}'\r", s.replace('\'', "''"))
                } else {
                    // cmd.exe：cd /d 才能跨盘符。
                    format!("cd /d \"{}\"\r", s)
                }
            }
            #[cfg(not(windows))]
            {
                format!("cd '{}'\r", s.replace('\'', r"'\''"))
            }
        };
        self.send(line.as_bytes());
        self.dir = dir.to_path_buf();
    }
    pub fn resize(&mut self, rows: u16, cols: u16) {
        let rows = rows.max(3);
        let cols = cols.max(20);
        if self.size == (rows, cols) {
            return;
        }
        if self
            .master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .is_ok()
        {
            self.parser.set_size(rows, cols);
            self.size = (rows, cols);
        }
    }

    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Term {
    fn drop(&mut self) {
        // 界面上关掉终端面板时，别把 shell 留成孤儿进程。
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// 从 catch_unwind 拿到的东西里掏出一句人能读的话。
fn panic_msg(p: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "未知的 panic".to_string()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn default_shell_is_powershell() {
        let s = default_shell(None).to_ascii_lowercase();
        assert!(
            s.contains("powershell") || s.contains("pwsh"),
            "默认 shell 仍然是 {s}"
        );
    }

    #[test]
    fn powershell_terminal_runs_command() {
        let mut t = Term::spawn(&std::env::temp_dir(), 24, 80).expect("起不了终端");
        t.send(b"Write-Output SKYARC_TERM_OK\r");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            t.pump();
            let screen = t.parser.screen().contents();
            if screen.contains("SKYARC_TERM_OK") {
                return;
            }
            if Instant::now() >= deadline {
                panic!("PowerShell 没有回显；屏幕内容：{screen:?}");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}