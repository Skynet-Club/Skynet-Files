//! 后台任务：目录枚举、删除、撤销。
//!
//! 这些操作都可能碰到几千上万个文件。放在 UI 线程里做，窗口就会冻住；
//! 放到这里之后，UI 每帧只做一次 `try_recv`。

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::SystemTime;

/// 目录扫描的原始结果。不带账本 facts，那些由 UI 线程在应用结果时补，
/// 避免把整个 facts 表拷进后台线程。
pub struct RawEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub hidden: bool,
}

pub struct DirScan {
    pub side: usize,
    pub gen: u64,
    pub cwd: PathBuf,
    pub entries: Vec<RawEntry>,
    pub err: Option<String>,
}

pub enum Msg {
    Dir(DirScan),
    Notice {
        text: String,
        error: bool,
        /// 任务改变了文件系统，主线程收到后要刷新目录。
        refresh: bool,
    },
}

type Job = Box<dyn FnOnce() -> Msg + Send>;

pub struct Bg {
    tx: Sender<Job>,
    rx: Receiver<Msg>,
}

impl Bg {
    pub fn new() -> Self {
        let (tx, job_rx) = channel::<Job>();
        let (msg_tx, rx) = channel::<Msg>();
        std::thread::Builder::new()
            .name("skyarc-bg".into())
            .spawn(move || {
                while let Ok(job) = job_rx.recv() {
                    if msg_tx.send(job()).is_err() {
                        break;
                    }
                }
            })
            .expect("起不了后台任务线程");
        Self { tx, rx }
    }

    pub fn submit(&self, f: impl FnOnce() -> Msg + Send + 'static) {
        let _ = self.tx.send(Box::new(f));
    }

    pub fn poll(&self) -> Option<Msg> {
        self.rx.try_recv().ok()
    }
}

/// 后台读目录。只读元数据，不碰账本。
pub fn scan_dir(side: usize, gen: u64, cwd: PathBuf) -> Msg {
    let mut entries = Vec::new();
    let mut err = None;
    match std::fs::read_dir(&cwd) {
        Ok(rd) => {
            for e in rd.flatten() {
                let path = e.path();
                let md = e.metadata().ok();
                let name = e.file_name().to_string_lossy().into_owned();
                entries.push(RawEntry {
                    path,
                    hidden: name.starts_with('.'),
                    is_dir: md.as_ref().map(|m| m.is_dir()).unwrap_or(false),
                    is_link: e.file_type().map(|t| t.is_symlink()).unwrap_or(false),
                    size: md.as_ref().map(|m| m.len()).unwrap_or(0),
                    modified: md.as_ref().and_then(|m| m.modified().ok()),
                    name,
                });
            }
        }
        Err(e) => {
            // 权限拒绝在 Windows 上很常见：用户点进系统目录、恢复的旧路径
            // 被 ACL 改过、或者网络盘暂时不可用。底栏是操作反馈区，不是
            // 错误日志；这种「进不去」不需要每次启动都喊一遍。
            // 其它错误仍然上报，避免把真正的磁盘故障吞掉。
            if e.kind() != std::io::ErrorKind::PermissionDenied {
                err = Some(format!("读目录失败 {}：{e}", cwd.display()));
            }
        }
    }
    Msg::Dir(DirScan {
        side,
        gen,
        cwd,
        entries,
        err,
    })
}

/// 后台删除。`permanent=false` 走回收站。
pub fn delete_paths(paths: Vec<PathBuf>, permanent: bool) -> Msg {
    let mut done = 0usize;
    let mut first_err: Option<String> = None;
    for p in &paths {
        let r = if permanent {
            crate::platform::remove_path(p)
        } else {
            crate::platform::trash(p)
        };
        match r {
            Ok(()) => done += 1,
            Err(e) => {
                if first_err.is_none() {
                    first_err = Some(e.to_string());
                }
            }
        }
    }
    let verb = if permanent { "永久删除" } else { "移入回收站" };
    let (text, error) = match first_err {
        Some(e) => (format!("{verb} {done} 项，另有失败：{e}"), true),
        None => (format!("{verb} {done} 项"), false),
    };
    Msg::Notice {
        text,
        error,
        refresh: true,
    }
}
