//! 事件模型：账本里的一条记录长什么样。
//!
//! 这一层刻意平台无关。判据只有一条：**账本是要长期保存的资产**。
//! 一旦把 Linux 的概念（dev/inode、cgroup 路径、uid）写死进格式，
//! 将来换平台就得重写整本账，而整本账是不能重写的。
//!
//! 所以凡是某平台没有的东西就是 `None`，缺席就是缺席，不拿 0 或空串糊过去——
//! 取证最忌讳的就是用一个看着像值的假值把"我不知道"掩盖掉。

use serde::{Deserialize, Serialize};

/// 平台标识。写进每一条事件，因为同一份账本可能由多台机器合并而来。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Linux,
    Macos,
    Windows,
    Other,
}

impl Platform {
    pub fn current() -> Self {
        #[cfg(target_os = "linux")]
        {
            Platform::Linux
        }
        #[cfg(target_os = "macos")]
        {
            Platform::Macos
        }
        #[cfg(target_os = "windows")]
        {
            Platform::Windows
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            Platform::Other
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Platform::Linux => "linux",
            Platform::Macos => "macos",
            Platform::Windows => "windows",
            Platform::Other => "other",
        }
    }
}

/// 文件身份：**不是路径**。
///
/// 路径会骗人——软链接、硬链接、改名、容器里的路径漂移，同一个文件能有五个路径，
/// 两个不同文件在两个命名空间里能长得一模一样。身份只有卷 + 文件号这一对。
///
/// | 平台 | volume | id |
/// |---|---|---|
/// | Linux / macOS | `st_dev` | `st_ino` |
/// | Windows | 卷序列号 | 文件索引号（FILE_ID_INFO） |
///
/// 路径仍然记，但只作为**线索**，永远不作为身份。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FileKey {
    pub volume: u64,
    pub id: u64,
}

/// 谁干的。
///
/// 单机单用户下 `uid` 恒等于你，因此它几乎没有信息量——真正有信息量的是
/// `exe` + `start_time` + `cgroup` 这三件套：哪个程序、哪一次启动、哪个会话。
///
/// `start_time` 不是可选的讲究：pid 会被回收再分配，只用 pid 当身份，
/// 账本会说谎（今天的 pid 1024 和昨天的 1024 是两个进程）。
/// 所以事件落盘时必须把上下文一起抄下来——进程退出后 /proc 就没了，事后再查是查不到的。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Actor {
    pub pid: u32,
    /// 进程启动时刻（Linux: /proc/pid/stat 第 22 字段，单位 clock tick）。
    /// 与 pid 组成复合身份。缺失时账本必须显式标注，不能当 0 用。
    pub start_time: Option<u64>,
    pub exe: Option<String>,
    /// Linux/macOS 有，Windows 没有。
    pub uid: Option<u32>,
    /// cgroup v2 路径。会话归属的唯一可靠来源——命令行里满是 `python3 -c`，
    /// 靠 cmdline 猜"这是哪个 agent"是胡猜，cgroup 是内核强制的。
    /// Windows 上对应的东西是 Job Object，暂缺。
    pub cgroup: Option<String>,
}

/// 动作。刻意把「改动」排在前面：一次删除比一百万次读取严重得多。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    // —— 不可逆或难以安全撤销的改动：账本的主指标 ——
    Create,
    Write,
    Truncate,
    Rename,
    Unlink,
    Chmod,
    Chown,
    Symlink,
    Hardlink,
    Mount,
    // —— 读取：只作为背景信息，且只记「首次」 ——
    Open,
    Read,
    /// 建立内存映射。能做到「记下谁映射了」，做不到「读了几次」——见盲区表。
    Mmap,
    /// 零拷贝搬运，没有 read 事件，必须单独挂。
    Sendfile,
}

impl Action {
    /// 是否属于「改动」。查询时用来把主指标和背景信息分开。
    pub fn is_mutation(self) -> bool {
        !matches!(
            self,
            Action::Open | Action::Read | Action::Mmap | Action::Sendfile
        )
    }
}

/// 时间戳三件套。
///
/// 只有墙钟是不够的：跨重启、跨休眠、时钟被 NTP 校正过之后，
/// 墙钟会跳，而事件之间的**间隔**不能跳。所以两者都记，并把它们锚在同一次开机上。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timestamp {
    /// 本次开机标识（Linux: /proc/sys/kernel/random/boot_id）。
    /// 换机器、换开机，这个值就变，用来判断「这条事件属于哪一次开机」。
    pub boot_id: Option<String>,
    /// 单调时钟纳秒。间隔用它算。
    pub mono_ns: u64,
    /// 墙钟纳秒（UTC）。给人看用它。
    pub wall_ns: i64,
}

/// 一条观测到的事件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Observed {
    pub platform: Platform,
    pub at: Timestamp,
    /// 谁干的。
    pub actor: Actor,
    /// 对谁干的（身份）。
    pub key: FileKey,
    /// 线索，不是身份。可能拿不到（删除后、容器内、权限不足）。
    pub path: Option<String>,
    pub action: Action,
    /// 字节数。未知用 None，不用 0。
    pub bytes: Option<u64>,
}
