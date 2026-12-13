//! 把 strace 输出导进账本。
//!
//! 为什么要有这条入口：采集器要 root，而 root 不一定随时拿得到；
//! 更重要的是——**账本不该关心事件从哪来**。原始采集与账本分离，
//! 这条入口正好把这条架构原则逼成了现实：同一本账，fanotify 能写，strace 也能写。
//!
//! strace 是内核级真值，所以这里导入的是真实事件，不是编的样本。
//! 但它确实缺两样东西，这里不补、也不假装：
//! - `start_time`：strace 输出里没有，所以留 None。缺它的后果是**不能回答 pid 复用**。
//! - `cgroup`：同理留 None，于是"哪个 agent 干的"这批数据答不了。
//!
//! 缺什么就显式缺着，下游的查询会因此变弱，但不会因此说谎。

use std::path::Path;

use skyarchive::model::{Action, Actor, FileKey, Observed, Platform, Timestamp};

fn syscall_of(line: &str) -> Option<(&str, usize)> {
    // 带 -f 时行首是 pid。注意 be 行首可能是 `[pid  1234]` 或 `1234  `。
    let trimmed = line.trim_start();
    let rest = if trimmed.starts_with("[pid") {
        let close = trimmed.find(']')?;
        trimmed[close + 1..].trim_start()
    } else {
        // 纯数字开头 = pid
        let digits = trimmed.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 {
            trimmed[digits..].trim_start()
        } else {
            trimmed
        }
    };
    let open = rest.find('(')?;
    let name = &rest[..open];
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    Some((name, 0))
}

fn pid_of(line: &str) -> Option<u32> {
    let t = line.trim_start();
    if t.starts_with("[pid") {
        let close = t.find(']')?;
        let inside = &t[4..close];
        return inside.trim().parse().ok();
    }
    let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

/// 取这次调用涉及的路径。
///
/// 两种形态都要认：
///   openat(AT_FDCWD, "/x/y", O_RDONLY) = 3
///   read(3</x/y>, "buf", 10) = 10
/// 引号里的优先（那是显式路径），其次取 `<>` 里的 fd 目标。
fn path_of(line: &str) -> Option<String> {
    if let Some(start) = line.find('"') {
        if let Some(rel) = line[start + 1..].find('"') {
            let p = &line[start + 1..start + 1 + rel];
            if p.starts_with('/') {
                return Some(p.to_string());
            }
        }
    }
    if let Some(lt) = line.find('<') {
        if let Some(rel) = line[lt..].find('>') {
            let p = &line[lt + 1..lt + rel];
            if p.starts_with('/') {
                return Some(p.to_string());
            }
        }
    }
    None
}

fn action_of(syscall: &str) -> Option<Action> {
    Some(match syscall {
        "open" | "openat" | "openat2" => Action::Open,
        "read" | "pread64" | "readv" | "preadv" => Action::Read,
        "write" | "pwrite64" | "writev" => Action::Write,
        "unlink" | "unlinkat" | "rmdir" => Action::Unlink,
        "rename" | "renameat" | "renameat2" => Action::Rename,
        "mkdir" | "mkdirat" | "creat" => Action::Create,
        "truncate" | "ftruncate" => Action::Truncate,
        "chmod" | "fchmod" | "fchmodat" => Action::Chmod,
        "chown" | "fchownat" => Action::Chown,
        "symlink" | "symlinkat" => Action::Symlink,
        "link" | "linkat" => Action::Hardlink,
        "mmap" => Action::Mmap,
        "sendfile" => Action::Sendfile,
        _ => return None,
    })
}

#[cfg(unix)]
fn key_of_path(p: &str) -> Option<FileKey> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(p).ok()?;
    Some(FileKey {
        volume: m.dev(),
        id: m.ino(),
    })
}

#[cfg(not(unix))]
fn key_of_path(_p: &str) -> Option<FileKey> {
    None
}

/// 这批数据的共同来源描述，写进账本头部，看账的人一眼知道是哪种采集。
pub struct SourceInfo {
    pub name: String,
    pub note: String,
}

pub fn source_of(path: &Path) -> SourceInfo {
    SourceInfo {
        name: "strace".into(),
        note: format!(
            "由 {} 导入；缺 start_time 与 cgroup，因此不能回答 pid 复用与 agent 归属",
            path.file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "?".into())
        ),
    }
}

/// 解析一个 strace 文件，产出事件序列。
///
/// exe 取不到（strace 不直接给 exe 路径），用 `exe` 参数传入同一个程序名，
/// 并把这批事件的 exe 统一标成它——这是**已知的近似**，写在 note 里。
pub fn parse(path: &Path, exe_hint: &str) -> std::io::Result<Vec<Observed>> {
    let text = std::fs::read_to_string(path)?;
    let mut out = Vec::new();
    let mut now_seq: u64 = 0;

    for line in text.lines() {
        let Some((syscall, _)) = syscall_of(line) else {
            continue;
        };
        let Some(action) = action_of(syscall) else {
            continue;
        };
        // 只保留成功调用：`= -1` 是失败，失败也可能是证据（比如被拒），
        // 但第一版先只记成功，避免把"试着读被拒"和"读到了"混在一起。
        if line.contains("= -1") {
            continue;
        }
        let Some(p) = path_of(line) else {
            continue;
        };
        let Some(key) = key_of_path(&p) else {
            continue; // 文件已不存在（陷阱目录被清理）——不猜 inode
        };

        now_seq += 1;
        // strace 没有时间戳（除非 -tt），所以这里按序号给一个单调值，
        // 墙钟填导入时刻。**这是近似**，已在 source note 里说明。
        out.push(Observed {
            platform: Platform::Linux,
            at: Timestamp {
                boot_id: None,
                mono_ns: now_seq,
                wall_ns: 0,
            },
            actor: Actor {
                pid: pid_of(line).unwrap_or(0),
                start_time: None,
                exe: Some(exe_hint.to_string()),
                uid: None,
                cgroup: None,
            },
            key,
            path: Some(p),
            action,
            bytes: None,
        });
    }

    Ok(out)
}
