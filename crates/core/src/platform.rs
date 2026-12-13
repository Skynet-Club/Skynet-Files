//! 能力探测：这台机器、这个平台，**能不能**做那件事。
//!
//! 刻意把两件事分开记，混在一起就没法说实话了：
//!
//!   1. `kernel`：平台本身有没有这个机制（内核支持、但可能要提权）
//!   2. `backend`：我们有没有针对它写实现
//!
//! 比如这台 Linux 上 fanotify 是 `NeedsPrivilege` 而 backend 还没写——
//! 这是一个准确的状态；如果只用一个 bool，要么谎称支持，要么谎称不支持。
//!
//! 换到 macOS/Windows 上跑，这个模块照样能给出答案：能，但是"未实现"。
//! 这就是跨平台预留的落点——不是让代码编过别的平台，是让**能力的差别如实可见**。

use serde::{Deserialize, Serialize};

use crate::model::Platform;

/// 平台层的支持程度。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Support {
    /// 有，普通身份就能用。
    Available,
    /// 有，但要特权（root / CAP_SYS_ADMIN / 管理员）。
    NeedsPrivilege,
    /// 这个平台没有这个机制。
    Absent,
    /// 没测出来（探测本身失败）。
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capability {
    /// 稳定的能力标识，与盲区表里 `capability` 字段同名。
    pub name: String,
    pub kernel: Support,
    /// 我们是否已经写了后端。
    pub backend: bool,
    /// 补充说明：为什么是这个状态。给人看的。
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub platform: Platform,
    pub items: Vec<Capability>,
}

impl Capabilities {
    pub fn get(&self, name: &str) -> Option<&Capability> {
        self.items.iter().find(|c| c.name == name)
    }
}

#[cfg(target_os = "linux")]
pub fn detect() -> Capabilities {
    let mut items = Vec::new();

    // fanotify：第一段的采集后端。需要 CAP_SYS_ADMIN，所以非 root 会 EPERM。
    items.push(Capability {
        name: "fanotify".into(),
        kernel: probe_fanotify(),
        // 后端代码已经写了（probe::fanotify），但**没有在真机上跑过**——
        // 不能因为"有代码"就写成"可用"。这里的 true 表示"存在实现"，
        // 真实状态写在 note 里，别让 doctor 替我们吹牛。
        //
        // 将来这个字段应该由 probe 层注册进来，而不是 core 硬编码——
        // 现在是第一版的偷懒，记在这里免得以后又说"当初为什么这么写"。
        backend: true,
        note: "挂在挂载点或文件系统上，能报 open/access/modify/create/delete/move。\
               非 root 会 EPERM，采集器必须提权。**代码完成但未真机验证**（缺 root）。"
            .into(),
    });

    // FUSE：真值层。dev/fuse 可读写即可，不需要 root。
    items.push(Capability {
        name: "fuse".into(),
        kernel: probe_fuse(),
        backend: false,
        note: "用来做地面真值：所有访问必经我们自己的文件系统，事件数就是标准答案。".into(),
    });

    // eBPF：第二段补盲区用。内核有 BTF 才谈得上。
    items.push(Capability {
        name: "ebpf".into(),
        kernel: probe_ebpf(),
        backend: false,
        note: "补 fanotify 的盲区（io_uring、零拷贝、mmap 细节）。".into(),
    });

    // cgroup v2：会话归属的唯一可靠来源。
    items.push(Capability {
        name: "cgroup_v2".into(),
        kernel: if std::path::Path::new("/sys/fs/cgroup/cgroup.controllers").exists() {
            Support::Available
        } else {
            Support::Absent
        },
        backend: false,
        note: "agent 会话归属靠它。没有它就只能靠进程树猜，而猜是不可采信的。".into(),
    });

    // /proc/pid/io：内核自己数的读写总量，独立于我们的账本，是最强的对账裁判。
    items.push(Capability {
        name: "proc_io".into(),
        kernel: if std::path::Path::new("/proc/self/io").exists() {
            Support::Available
        } else {
            Support::Absent
        },
        backend: false,
        note: "内核维护的 syscr/rchar，我们改不了——用来证明账本没有编数字。".into(),
    });

    // pid 启动时刻：pid 复用问题只有靠它。
    items.push(Capability {
        name: "pid_starttime".into(),
        kernel: if std::path::Path::new("/proc/self/stat").exists() {
            Support::Available
        } else {
            Support::Absent
        },
        backend: false,
        note: "pid 会被回收再分配，只有 pid + 启动时刻才能唯一定位一个进程。".into(),
    });

    Capabilities {
        platform: Platform::Linux,
        items,
    }
}

#[cfg(not(target_os = "linux"))]
pub fn detect() -> Capabilities {
    // 其他平台一律如实说「未实现」，不编造能力。
    // 这是预留的意义：账本格式和数据模型已经就位，缺的是采集后端，而缺什么一目了然。
    let platform = Platform::current();
    let planned = match platform {
        Platform::Macos => vec![
            ("endpoint_security", "计划中的采集后端。"),
            ("fsevents", "能报文件变化但拿不到发起进程，单独用无法回答「谁读的」。"),
        ],
        Platform::Windows => vec![
            ("etw_kernel_file", "计划中的采集后端，只给 pid，进程上下文需另采。"),
            ("minifilter", "更强但需要驱动签名。"),
        ],
        _ => vec![("none", "该平台没有任何采集计划。")],
    };

    Capabilities {
        platform,
        items: planned
            .into_iter()
            .map(|(name, note)| Capability {
                name: name.into(),
                kernel: Support::Unknown,
                backend: false,
                note: note.into(),
            })
            .collect(),
    }
}

#[cfg(target_os = "linux")]
fn probe_fanotify() -> Support {
    // FAN_CLASS_NOTIF | FAN_CLOEXEC
    const FAN_CLASS_NOTIF: u32 = 0;
    const FAN_CLOEXEC: u32 = 1;
    const O_RDONLY: i32 = 0;
    const O_LARGEFILE: i32 = 0o100000;

    let ret = unsafe {
        libc::syscall(
            libc::SYS_fanotify_init,
            FAN_CLASS_NOTIF | FAN_CLOEXEC,
            O_RDONLY | O_LARGEFILE,
        )
    };
    if ret >= 0 {
        unsafe { libc::close(ret as i32) };
        return Support::Available;
    }
    match std::io::Error::last_os_error().raw_os_error() {
        Some(libc::EPERM) => Support::NeedsPrivilege,
        Some(libc::ENOSYS) => Support::Absent,
        _ => Support::Unknown,
    }
}

#[cfg(target_os = "linux")]
fn probe_fuse() -> Support {
    let p = std::path::Path::new("/dev/fuse");
    if !p.exists() {
        return Support::Absent;
    }
    // 能打开就说明可用；打不开多半是权限或容器没透传。
    match std::fs::OpenOptions::new().read(true).write(true).open(p) {
        Ok(_) => Support::Available,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Support::NeedsPrivilege,
        Err(_) => Support::Unknown,
    }
}

#[cfg(target_os = "linux")]
fn probe_ebpf() -> Support {
    let btf = std::path::Path::new("/sys/kernel/btf/vmlinux").exists();
    if !btf {
        return Support::Absent;
    }
    // perf_event_paranoid > 2 时普通用户开不了 perf 事件，加载 eBPF 需要 root。
    let paranoid = std::fs::read_to_string("/proc/sys/kernel/perf_event_paranoid")
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .unwrap_or(4);
    if paranoid > 2 {
        Support::NeedsPrivilege
    } else {
        Support::Available
    }
}
