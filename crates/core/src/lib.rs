//! # skyarchive
//!
//! 天网·文件管理器的内核：事件模型、能力探测、盲区表。**不含任何采集实现**。
//!
//! 三层切分，跨平台预留就落在这道缝上：
//!
//! ```text
//!   core   事件模型 / 账本 / 盲区表       ← 平台无关，这是要长期保存的资产
//!   probe  采集后端（fanotify / eBPF / …） ← 平台相关，一个平台一份
//!   cli    查询                            ← 平台无关
//! ```
//!
//! 判断标准：**账本格式里不允许出现任何一个平台特有的概念。**
//! dev/inode、cgroup 路径、uid 都是 Option，Windows 上就是 None，
//! 不是 0，也不是空串——"不知道"必须长得像"不知道"。

pub mod blindspot;
pub mod model;
pub mod platform;
pub mod time;

pub use blindspot::{known as known_blind_spots, BlindSpot, Severity};
pub use model::{Action, Actor, FileKey, Observed, Platform, Timestamp};
pub use platform::{Capabilities, Capability, Support};

/// 这个平台的全部盲区，以及一份能力自检。给 CLI 的 `skyarc doctor` 用。
pub fn doctor() -> (Capabilities, Vec<BlindSpot>) {
    let platform = Platform::current();
    (platform::detect(), blindspot::known(platform))
}
