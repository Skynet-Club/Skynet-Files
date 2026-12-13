//! fanotify 采集后端。
//!
//! 为什么第一段选它而不是 eBPF：零额外工具链（只要 libc），一次挂载就能覆盖
//! open / modify / create / delete / move 这几类我们最关心的动作，
//! 而且它的盲区（io_uring、零拷贝）恰好就是我们要写进盲区表的东西。
//! eBPF 留给第二段，判据是「盲区表里哪一条挡住了要回答的问题」，不是一开始就上。
//!
//! 三条纪律：
//! 1. 只读地看，不改任何文件系统状态；唯一的写是账本自己。
//! 2. 事件必须**当场**补齐进程上下文——进程退出后 /proc/<pid> 就没了，事后再查是查不到的。
//! 3. 队列溢出（FAN_Q_OVERFLOW）必须当成一条事件记下来，不许悄悄丢。

use std::collections::HashMap;
use std::os::unix::io::RawFd;
use std::path::{Path, PathBuf};
use std::time::Duration;

use skyarchive::model::{Action, Actor, FileKey, Observed, Platform, Timestamp};

use crate::{Observer, ProbeError};

/// fanotify_event_metadata，24 字节，内核 ABI。
#[repr(C)]
#[derive(Default)]
struct EventMetadata {
    event_len: u32,
    vers: u8,
    reserved: u8,
    metadata_len: u16,
    mask: u64,
    fd: i32,
    pid: i32,
}

const FAN_CLASS_NOTIF: u32 = 0x0000_0000;
const FAN_CLOEXEC: u32 = 0x0000_0001;
const FAN_NONBLOCK: u32 = 0x0000_0002;
const FAN_UNLIMITED_QUEUE: u32 = 0x0000_0010;

const FAN_MARK_ADD: u32 = 0x0000_0001;
const FAN_MARK_MOUNT: u32 = 0x0000_0010;
/// 标记整个文件系统，而不是一个挂载点。
///
/// **create / delete / rename 只能用它**：`FAN_MARK_MOUNT` 配上那几个 mask
/// 会直接 EINVAL（实测：报「挂不上 /」，看着像路径问题，其实是 mark 类型不被支持）。
/// 它比 MOUNT 更宽——覆盖整个文件系统而不只是某个挂载点，对「根分区就是 /」
/// 的桌面机来说没差别。
const FAN_MARK_FILESYSTEM: u32 = 0x0000_0100;

/// 事件里带文件句柄，而不是给一个打开的 fd。
///
/// **rename / create / delete 只能用这一套。** 那几个事件发生时内核手里
/// 没有可打开的 fd（文件可能已经不存在，或者刚被改名），所以它只给
/// file_handle，路径要靠 `open_by_handle_at` 自己反解。
///
/// 为什么必须修：实测 `echo > f` 能被记到（open+write），
/// 但 `mv tmp f`（改名）一条记录都没有——而 vim、sed -i、绝大多数编辑器
/// 保存文件走的都是 rename。不做这个，最常见的编辑场景在账本里是空的。
const FAN_REPORT_FID: u32 = 0x0000_0200;
/// 目录事件里连**文件名**一起给。
///
/// 只用 FAN_REPORT_FID 的话，create/rename/delete 事件只带父目录的句柄——
/// 账本里会写成 `rename /home/skynet/项目`，等于只说「这个目录里有东西改名了」，
/// 说不出是谁。这正是「只能回答一半」的那种半成品。
///
/// DFID_NAME = DIR_FID | NAME，事件里会多一个 info 段，
/// 句柄后面跟 NUL 结尾的文件名，拼上父目录就是完整路径。
const FAN_REPORT_DIR_FID: u32 = 0x0000_0400;
const FAN_REPORT_NAME: u32 = 0x0000_0800;

const FAN_ACCESS: u64 = 0x0000_0001;
const FAN_MODIFY: u64 = 0x0000_0002;
const FAN_OPEN: u64 = 0x0000_0020;
const FAN_OPEN_EXEC: u64 = 0x0000_0800;
const FAN_Q_OVERFLOW: u64 = 0x0000_4000;
const FAN_CREATE: u64 = 0x0000_0100;
const FAN_DELETE: u64 = 0x0000_0200;
const FAN_MOVED_FROM: u64 = 0x0000_0040;
const FAN_MOVED_TO: u64 = 0x0000_0080;
// FAN_ONDIR 曾经在 mask 里，用来让目录事件也上报。
// 现在 mask 里没有目录事件了（它们要 FAN_REPORT_FID），这个常量先不留。

/// 第一版的观测面。
///
/// **刻意不含 FAN_ACCESS**：每次 read 之后都会产生一个 access 事件，
/// 在编译、npm install 这种场景下能把队列打爆，而且它连"读了几次"都数不准
/// （内核会合并）。读取用 FAN_OPEN 计"打开了几次"，口径在账本里写明。
fn watch_mask() -> u64 {
    // 这里**不能**放 FAN_CREATE / FAN_DELETE / FAN_MOVED_* 那一组。
    //
    // 那几个是「目录事件」，内核要求 fanotify_init 带 FAN_REPORT_FID 才能用；
    // 我们的 init 只开了 FAN_CLASS_NOTIF 这一套，于是 fanotify_mark 直接
    // 返回 EINVAL(22) —— 表现就是「挂不上 <挂载点>：Invalid argument」，
    // 而错误信息里完全看不出是 mask 的问题（第一次真机跑就撞在这上面）。
    //
    // 现在只订阅「看得见文件内容」的那几个：打开、执行、写入、关闭写。
    // FAN_ACCESS 是「读过」——这是本产品的核心问题，必须有。
    // 创建/删除/改名要等换成 FAN_REPORT_FID + 文件句柄解析那一套再加，
    // 那是另一块工程，不该拖住「谁读过」这条主线。
    // 诊断用：SKYARC_WATCH=open,modify 只订阅指定的那几位。
    // 出 EINVAL 时二分出是哪一位，比猜 man page 快。
    if let Ok(spec) = std::env::var("SKYARC_WATCH") {
        let mut m = 0u64;
        for part in spec.split(',') {
            m |= match part.trim() {
                "open" => FAN_OPEN,
                "open_exec" => FAN_OPEN_EXEC,
                "modify" => FAN_MODIFY,
                "access" => FAN_ACCESS,
                other => {
                    eprintln!("不认识的 watch 项：{other}");
                    0
                }
            };
        }
        return m;
    }
    // **不能放 FAN_OPEN_EXEC。**
    //
    // 实测（以 root、在 `/` 上逐个二分）：
    //   只带 FAN_OPEN_EXEC          → FAN_MARK_MOUNT 返回 EINVAL
    //   去掉它、其余全带             → 正常挂上
    // 它要求 fanotify_init 带 FAN_REPORT_FID 那一套（我们的 init 只有
    // FAN_CLASS_NOTIF），而这个限制 man page 里没有任何一处说全——
    // 只会得到一句 "Invalid argument"，完全指不到 mask。
    //
    // 损失可接受：执行一个程序必然先 open，FAN_OPEN 已经把「谁打开过它」
    // 记下来了。要精确到「打开是为了执行」得换 init 的 class 和
    // 文件句柄解析，那是另一块工程，不该拖住「谁碰过」这条主线。
    // **不要 FAN_CLOSE_WRITE。**
    // 它和 FAN_MODIFY 都映射成 Write，同一次保存会被记两条，
    // 「改过 N 次」虚高（实测 100 次写 → 104 条）。
    // modify 已经表达了「文件被改了」，close_write 只是同一件事的收尾信号。
    FAN_OPEN | FAN_MODIFY | FAN_ACCESS
        // 这三个以前加不了：它们要求 init 带 FAN_REPORT_FID。
        // 现在带了，所以能订阅——rename 是编辑器保存文件的标准动作，
        // 不订阅等于「用 vim 改的东西账本里没有」。
        | FAN_CREATE
        | FAN_DELETE
        | FAN_MOVED_FROM
        | FAN_MOVED_TO
}

/// 进程上下文缓存：同一次开机内 pid+starttime 不变，可以少读几次 /proc。
///
/// 缓存键必须带 starttime——只按 pid 缓存，pid 一被回收就会张冠李戴。
struct ContextCache {
    map: HashMap<(u32, u64), Actor>,
}

impl ContextCache {
    fn new() -> Self {
        Self {
            map: HashMap::new(),
        }
    }

    fn get(&mut self, pid: i32) -> Actor {
        if pid <= 0 {
            return Actor {
                pid: 0,
                start_time: None,
                exe: None,
                uid: None,
                cgroup: None,
            };
        }
        let pid = pid as u32;
        let start = read_starttime(pid);
        let key = (pid, start.unwrap_or(0));
        if let Some(a) = self.map.get(&key) {
            return a.clone();
        }
        let actor = Actor {
            pid,
            start_time: start,
            exe: read_exe(pid),
            uid: read_uid(pid),
            cgroup: read_cgroup(pid),
        };
        // 缓存只保留最近的一批，避免长时间运行后无限增长。
        if self.map.len() > 4096 {
            self.map.clear();
        }
        self.map.insert(key, actor.clone());
        actor
    }
}

fn read_starttime(pid: u32) -> Option<u64> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // comm 字段里可能有空格和括号，所以从最后一个 ')' 之后开始切。
    let tail = s.rsplit_once(')')?.1;
    // 第 22 字段 = tail 的第 20 个（'(' 之后第 1 个是 state）
    tail.split_whitespace().nth(19)?.parse().ok()
}

fn read_exe(pid: u32) -> Option<String> {
    std::fs::read_link(format!("/proc/{pid}/exe"))
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
}

fn read_uid(pid: u32) -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(format!("/proc/{pid}"))
        .ok()
        .map(|m| m.uid())
}

fn read_cgroup(pid: u32) -> Option<String> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    // cgroup v2 只有一行 `0::/path`
    for line in s.lines() {
        if let Some(rest) = line.strip_prefix("0::") {
            return Some(rest.to_string());
        }
    }
    None
}

fn boot_id() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .ok()
        .map(|s| s.trim().to_string())
}

fn now() -> Timestamp {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    let mono_ns = (ts.tv_sec as u64) * 1_000_000_000 + ts.tv_nsec as u64;

    let mut rt = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    unsafe { libc::clock_gettime(libc::CLOCK_REALTIME, &mut rt) };
    let wall_ns = (rt.tv_sec as i64) * 1_000_000_000 + rt.tv_nsec as i64;

    Timestamp {
        boot_id: boot_id(),
        mono_ns,
        wall_ns,
    }
}

/// 从 fd 取身份。**这是全部归属的基础**：fd 指向的是真实 inode，不是路径。
fn key_of_fd(fd: RawFd) -> Option<FileKey> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut st) } != 0 {
        return None;
    }
    Some(FileKey {
        volume: st.st_dev,
        id: st.st_ino,
    })
}

fn path_of_fd(fd: RawFd) -> Option<String> {
    std::fs::read_link(format!("/proc/self/fd/{fd}"))
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
}

/// mask → 动作。一个事件可能同时带多个位（比如 CREATE|OPEN），优先取更有信息量的那个。
fn action_of(mask: u64) -> Option<Action> {
    if mask & FAN_Q_OVERFLOW != 0 {
        return None; // 溢出单独处理
    }
    if mask & FAN_MOVED_FROM != 0 {
        return Some(Action::Rename);
    }
    if mask & FAN_MOVED_TO != 0 {
        return Some(Action::Rename);
    }
    if mask & FAN_DELETE != 0 {
        return Some(Action::Unlink);
    }
    if mask & FAN_CREATE != 0 {
        return Some(Action::Create);
    }
    if mask & FAN_MODIFY != 0 {
        return Some(Action::Write);
    }
    if mask & FAN_OPEN_EXEC != 0 {
        return Some(Action::Open);
    }
    if mask & FAN_OPEN != 0 {
        return Some(Action::Open);
    }
    if mask & FAN_ACCESS != 0 {
        return Some(Action::Read);
    }
    None
}

/// `FAN_EVENT_INFO_TYPE_FID`。事件里跟在 metadata 后面的那段信息类型。
const FAN_EVENT_INFO_TYPE_FID: u8 = 1;
/// 父目录句柄 + 文件名。create / rename / delete 走这个。
const FAN_EVENT_INFO_TYPE_DFID_NAME: u8 = 2;

/// x86_64 的 `open_by_handle_at`。libc crate 没给这个号，直接写。
const SYS_OPEN_BY_HANDLE_AT: i64 = 304;

/// 从一条 fanotify 事件里把 `file_handle` 抠出来。
///
/// 布局（**fsid 在 handle 前面**）：
/// ```text
/// struct fanotify_event_info_fid {
///     struct fanotify_event_info_header hdr;  // u8 type, u8 pad, u16 len   (0..4)
///     __kernel_fsid_t fsid;                   //                                   (4..12)
///     struct file_handle handle;              // u32 bytes, i32 type, u8 f_handle[]
/// };
/// ```
///
/// 第一次按「hdr → handle → fsid」解析，把 fsid 的前 4 个字节当成了
/// handle_bytes，得到 0xa2634f09 这种荒谬的长度，于是每个事件都解析失败、
/// 整条链路一条记录都写不出来——而日志里只有「没有记录」，看不出是布局错。
///
/// 实测一条 28 字节的 info 段：
/// `01 00 1c 00 | 09 4f 63 a2 d5 c4 63 f2 | 08 00 00 00 | 01 00 00 00 | 41 0a …`
///   hdr        fsid                       bytes=8      type=1       f_handle
///
/// 带 `FAN_REPORT_NAME` 时 type 是 2（`FAN_EVENT_INFO_TYPE_DFID_NAME`），
/// 句柄后面还跟一段 NUL 结尾的文件名——**那是拼完整路径的唯一来源**。
fn extract_name(ev: &[u8], info_len: usize, fh_end: usize) -> Option<String> {
    if fh_end >= info_len {
        return None;
    }
    let name = &ev[fh_end..info_len];
    let end = name.iter().position(|b| *b == 0).unwrap_or(name.len());
    if end == 0 {
        return None;
    }
    Some(String::from_utf8_lossy(&name[..end]).into_owned())
}

fn extract_handle(ev: &[u8]) -> Option<(u32, i32, Vec<u8>)> {
    const HDR: usize = 4;
    const FSID: usize = 8;
    const OFF: usize = HDR + FSID; // 12
    if ev.len() < OFF + 8 {
        return None;
    }
    let info_type = ev[0];
    let info_len = u16::from_ne_bytes([ev[2], ev[3]]) as usize;
    // **type 1 和 2 都要认。**
    //
    // 1 = FID（文件本身），2 = DFID_NAME（父目录 + 文件名）。
    // 只认 1 的话，create / rename / delete 这三类事件全部解析失败——
    // 而它们正是 vim、sed -i、几乎所有编辑器保存文件时走的路径。
    if (info_type != FAN_EVENT_INFO_TYPE_FID
        && info_type != FAN_EVENT_INFO_TYPE_DFID_NAME)
        || info_len < OFF + 8
        || info_len > ev.len()
    {
        return None;
    }
    let bytes = u32::from_ne_bytes([ev[OFF], ev[OFF + 1], ev[OFF + 2], ev[OFF + 3]]);
    let htype = i32::from_ne_bytes([
        ev[OFF + 4], ev[OFF + 5], ev[OFF + 6], ev[OFF + 7],
    ]);
    let n = bytes as usize;
    if OFF + 8 + n > info_len {
        return None;
    }
    Some((bytes, htype, ev[OFF + 8..OFF + 8 + n].to_vec()))
}

pub struct Fanotify {
    fd: RawFd,
    /// FID 模式下反解路径要用：`open_by_handle_at` 的第一个参数必须是
    /// 某个挂载点的 fd。我们挂在 `/` 上，就用 `/`。
    mount_fd: RawFd,
    /// init 有没有带 FAN_REPORT_FID。
    ///
    /// 老内核（< 5.0）不支持，会退回旧模式：open/write 照记，
    /// 但 create/delete/rename 拿不到——那时 `fid_mode=false`，
    /// 采集器应当在启动日志里说出来，不能让用户以为记全了。
    fid_mode: bool,
    ctx: ContextCache,
    /// 队列溢出次数。账本会把它写成一条「我漏了」的记录，而不是让它消失。
    pub overflow: u64,
}

impl Fanotify {
    /// 开一个 fanotify 组。**优先带 FAN_REPORT_FID**，不支持就退回旧模式。
    ///
    /// 退回不是失败：旧模式下 open/write 照记，只是 rename/create/delete 收不到。
    /// 采集起来之后要在日志里说清楚退回了——「记了但记不全」和「记全了」
    /// 对用户是两件事。
    pub fn new() -> Result<Self, ProbeError> {
        let base = FAN_CLASS_NOTIF | FAN_CLOEXEC | FAN_NONBLOCK | FAN_UNLIMITED_QUEUE;

        let try_init = |extra: u32| -> RawFd {
            (unsafe {
                libc::syscall(
                    libc::SYS_fanotify_init,
                    (base | extra) as usize,
                    (libc::O_RDONLY | libc::O_LARGEFILE) as usize,
                )
            }) as RawFd
        };

        let extra = FAN_REPORT_FID | FAN_REPORT_DIR_FID | FAN_REPORT_NAME;
        let (fd, fid_mode) = {
            let f = try_init(extra);
            if f >= 0 {
                (f, true)
            } else {
                let e = std::io::Error::last_os_error();
                // 只有「不支持」才退回；权限问题要如实报，别拿降级掩盖
                if matches!(e.raw_os_error(), Some(libc::EINVAL)) {
                    let f2 = try_init(0);
                    if f2 < 0 {
                        return Err(Self::init_err(std::io::Error::last_os_error()));
                    }
                    (f2, false)
                } else {
                    return Err(Self::init_err(e));
                }
            }
        };

        // mount fd：open_by_handle_at 要一个挂载点 fd。
        //
        // 先试 O_PATH（最轻，不需要读权限），失败退回 O_RDONLY|O_DIRECTORY。
        // 这个 fd 拿不到的话后端还能启动，但所有事件都会打不开句柄——
        // 表现为「服务 running、账本不涨」，极难查。所以失败要当场说出来。
        let c = std::ffi::CString::new("/").unwrap();
        // **必须用 O_RDONLY，不能用 O_PATH。**
        // O_PATH 的 fd 交给 open_by_handle_at 会被拒（EBADF），
        // 而 EBADF 读起来像「mount_fd 是 -1」，害我以为是 open 失败——
        // 实际 open 成功了，是内核不接受 O_PATH 那一类 fd。
        let mount_fd = unsafe {
            libc::open(
                c.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        if std::env::var("SKYARC_DEBUG_FID").is_ok() {
            eprintln!("[fid] mount_fd = {mount_fd}");
        }

        Ok(Self {
            fd,
            mount_fd,
            fid_mode,
            ctx: ContextCache::new(),
            overflow: 0,
        })
    }

    fn init_err(e: std::io::Error) -> ProbeError {
        match e.raw_os_error() {
            Some(libc::EPERM) => ProbeError::NeedsPrivilege(
                "fanotify_init 需要 CAP_SYS_ADMIN（用 sudo 跑采集器）".into(),
            ),
            Some(libc::ENOSYS) => ProbeError::Unsupported("内核没有 fanotify".into()),
            _ => ProbeError::Io(e),
        }
    }

    /// 有没有拿到 rename/create/delete 的能力。
    pub fn has_dir_events(&self) -> bool {
        self.fid_mode
    }

    fn mark(&self, root: &Path) -> Result<(), ProbeError> {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let c = CString::new(root.as_os_str().as_bytes())
            .map_err(|_| ProbeError::Unsupported("路径里有 NUL".into()))?;
        // 有目录事件时必须用 FILESYSTEM；没有时才退回 MOUNT（兼容老内核）。
        let mark_type = if self.fid_mode {
            FAN_MARK_ADD | FAN_MARK_FILESYSTEM
        } else {
            FAN_MARK_ADD | FAN_MARK_MOUNT
        };
        let ret = unsafe {
            libc::syscall(
                libc::SYS_fanotify_mark,
                self.fd as usize,
                mark_type as usize,
                watch_mask() as usize,
                libc::AT_FDCWD,
                c.as_ptr(),
            )
        };
        if ret < 0 {
            return Err(ProbeError::Io(std::io::Error::last_os_error()));
        }
        Ok(())
    }
}

impl Observer for Fanotify {
    fn name(&self) -> &'static str {
        "fanotify"
    }

    fn start(&mut self, roots: &[PathBuf]) -> Result<(), ProbeError> {
        if roots.is_empty() {
            return Err(ProbeError::Unsupported("没有给要观测的挂载点".into()));
        }
        for r in roots {
            self.mark(r)?;
        }
        Ok(())
    }

    fn next_batch(&mut self, timeout: Duration) -> Result<Vec<Observed>, ProbeError> {
        // 用 poll 等到有事件或超时；超时返回空 vec（"这段时间什么都没发生"不是错）。
        let mut pfd = libc::pollfd {
            fd: self.fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let ms = timeout.as_millis().min(60_000) as i32;
        let pr = unsafe { libc::poll(&mut pfd, 1, ms) };
        if pr < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                return Ok(Vec::new());
            }
            return Err(ProbeError::Io(e));
        }
        if pr == 0 {
            return Ok(Vec::new());
        }

        let mut buf = vec![0u8; 64 * 1024];
        let n = unsafe { libc::read(self.fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::WouldBlock {
                return Ok(Vec::new());
            }
            return Err(ProbeError::Io(e));
        }
        if n == 0 {
            return Ok(Vec::new());
        }

        let mut out = Vec::new();
        let total = n as usize;
        let mut off = 0usize;
        while off + std::mem::size_of::<EventMetadata>() <= total {
            let ev = unsafe { std::ptr::read_unaligned(buf.as_ptr().add(off) as *const EventMetadata) };
            let len = ev.event_len as usize;
            if len < std::mem::size_of::<EventMetadata>() || off + len > total {
                break;
            }

            // FID 模式下每个事件可能要自己开一个 fd 反解句柄，
            // 声明放在这里，才能在这一轮结束时关掉它
            let mut owned_fd: RawFd = -1;

            if ev.mask & FAN_Q_OVERFLOW != 0 {
                self.overflow += 1;
                off += len;
                continue;
            }

            if let Some(action) = action_of(ev.mask) {
                // 拿到这个事件对应的 fd。两条路：
                //   FID 模式：事件自带 file_handle，用 open_by_handle_at 反解
                //   旧模式：  事件直接给了一个 fd
                let mut handle_path: Option<String> = None;

                let dbg = std::env::var("SKYARC_DEBUG_FID").is_ok();
                let mut dir_name: Option<String> = None;

                if self.fid_mode {
                    // 一段事件里可能有多个 info 段，要挨个走：
                    //   type 1 = FID        文件本身的句柄（open / write / close）
                    //   type 2 = DFID_NAME  父目录句柄 + 文件名（create / rename / delete）
                    // 只读第一段（以前的做法）会漏掉文件名，账本里就写成
                    // 「rename /home/skynet/项目」——说了有人在改名，说不出是谁。
                    let mut q = off + ev.metadata_len as usize;
                    let end = off + len;
                    while q + 4 <= end {
                        let itype = buf[q];
                        let ilen = u16::from_ne_bytes([buf[q + 2], buf[q + 3]]) as usize;
                        if ilen < 4 || q + ilen > end {
                            break;
                        }
                        let seg = &buf[q..q + ilen];
                        if dbg {
                            eprintln!(
                                "[fid] info type={itype} len={ilen} mask={:#x}",
                                ev.mask
                            );
                        }
                        if (itype == FAN_EVENT_INFO_TYPE_FID
                            || itype == FAN_EVENT_INFO_TYPE_DFID_NAME)
                            && owned_fd < 0
                        {
                            let parsed = extract_handle(seg);
                            if dbg && parsed.is_none() {
                                eprintln!(
                                    "[fid]   extract_handle None, type={itype} len={ilen} 字节={:02x?}",
                                    seg
                                );
                            }
                            if let Some((bytes, htype, fh)) = parsed {
                                let mut raw = vec![0u8; 8 + fh.len()];
                                raw[0..4].copy_from_slice(&bytes.to_ne_bytes());
                                raw[4..8].copy_from_slice(&htype.to_ne_bytes());
                                raw[8..].copy_from_slice(&fh);
                                let f = unsafe {
                                    libc::syscall(
                                        SYS_OPEN_BY_HANDLE_AT,
                                        self.mount_fd as i64,
                                        raw.as_ptr() as i64,
                                        (libc::O_RDONLY | libc::O_CLOEXEC) as i64,
                                    )
                                } as RawFd;
                                if f >= 0 {
                                    owned_fd = f;
                                    // DFID_NAME 的句柄后面跟着文件名
                                    if itype == FAN_EVENT_INFO_TYPE_DFID_NAME {
                                        // 名字紧跟在 f_handle 后面。
                                        // f_handle 起于第 20 字节：
                                        //   hdr 4 + fsid 8 + handle_bytes 4 + handle_type 4 = 20
                                        // 算成 16 会多吃 f_handle 尾巴上 4 个字节，
                                        // 路径变成 `/home/skynet/项目/\x09\x00\x1c\x00fid_a.txt` 这种。
                                        dir_name = extract_name(seg, ilen, 20 + fh.len());
                                    }
                                } else if dbg {
                                    eprintln!(
                                        "[fid]   open_by_handle_at 失败：{}",
                                        std::io::Error::last_os_error()
                                    );
                                }
                            }
                        }
                        q += ilen;
                    }
                }

                let use_fd = if self.fid_mode { owned_fd } else { ev.fd };
                let key = if use_fd >= 0 { key_of_fd(use_fd) } else { None };
                if dbg && key.is_none() {
                    eprintln!(
                        "[fid] key=None 丢弃：mask={:#x} use_fd={use_fd} name={:?}",
                        ev.mask, dir_name
                    );
                }
                if let Some(key) = key {
                    // 有文件名时，事件给的是**父目录**的句柄，
                    // 完整路径要拼：/home/skynet/项目 + "/" + 文件名。
                    // 没有文件名（open/write 这类）时，句柄就是文件本身。
                    let dn_dbg = dir_name.clone();
                    let path = match (dir_name.take(), use_fd >= 0) {
                        (Some(n), true) => path_of_fd(use_fd).map(|d| {
                            format!("{}/{}", d.trim_end_matches('/'), n)
                        }),
                        (None, true) => handle_path.take().or_else(|| path_of_fd(use_fd)),
                        _ => None,
                    };
                    if dbg {
                        eprintln!(
                            "[fid] → mask={:#x} action={:?} name={:?} path={:?}",
                            ev.mask, action, dn_dbg, path
                        );
                    }
                    let actor = self.ctx.get(ev.pid);
                    out.push(Observed {
                        platform: Platform::Linux,
                        at: now(),
                        actor,
                        key,
                        path,
                        action,
                        // fanotify 不给字节数。留 None，不填 0——
                        // 0 会被下游当成"确定没写东西"。
                        bytes: None,
                    });
                }
            }

            if ev.fd >= 0 {
                unsafe { libc::close(ev.fd) };
            }
            if owned_fd >= 0 {
                unsafe { libc::close(owned_fd) };
            }
            off += len;
        }

        Ok(out)
    }

    fn stop(&mut self) {
        if self.mount_fd >= 0 {
            unsafe { libc::close(self.mount_fd) };
            self.mount_fd = -1;
        }
        if self.fd >= 0 {
            unsafe { libc::close(self.fd) };
            self.fd = -1;
        }
    }
}

impl Drop for Fanotify {
    fn drop(&mut self) {
        self.stop();
    }
}
