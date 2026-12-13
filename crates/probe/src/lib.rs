//! 采集后端。这是整个产品里**唯一**允许出现平台特有代码的地方。
//!
//! 契约只有三个动作：开始、取一批、停。账本和查询完全不知道事件是从哪来的。
//!
//! 为什么这个 trait 只有一个实现还要存在：
//! 不是为了"以后好扩展"，是为了把平台相关的代码**关进一个笼子**，
//! 让 core 里那一层能永远保持平台无关。一个笼子只有一个住户是合理的，
//! 但如果没有笼子，平台特有代码会渗进账本格式，那才是不可逆的错。
//!
//! 非 Linux 上这个 crate 照样能编、能跑，只是 `Open` 会返回 `Unsupported`——
//! 如实说"我没有"，而不是假装有。

use std::path::PathBuf;
use std::time::Duration;

use skyarchive::Observed;

#[derive(Debug)]
pub enum ProbeError {
    /// 这个平台没有实现后端。带着原因，不是一句话"不支持"。
    Unsupported(String),
    /// 需要特权。
    NeedsPrivilege(String),
    Io(std::io::Error),
}

impl std::fmt::Display for ProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProbeError::Unsupported(s) => write!(f, "本平台没有采集后端：{s}"),
            ProbeError::NeedsPrivilege(s) => write!(f, "需要提权：{s}"),
            ProbeError::Io(e) => write!(f, "采集失败：{e}"),
        }
    }
}

impl std::error::Error for ProbeError {}

impl From<std::io::Error> for ProbeError {
    fn from(e: std::io::Error) -> Self {
        ProbeError::Io(e)
    }
}

/// 采集器的契约。
pub trait Observer {
    /// 后端名字，写进账本头部，好让以后看账的人知道这份数据是哪个后端产的。
    fn name(&self) -> &'static str;

    /// 开始观测这些根路径。
    fn start(&mut self, roots: &[PathBuf]) -> Result<(), ProbeError>;

    /// 取一批事件。超时没有事件就返回空 vec，不算错误——
    /// "这段时间什么都没发生"和"采集坏了"必须分得开。
    fn next_batch(&mut self, timeout: Duration) -> Result<Vec<Observed>, ProbeError>;

    /// 停。必须幂等，且必须能在信号处理里安全调用。
    fn stop(&mut self);
}

/// 打开本平台的采集后端。
#[cfg(target_os = "linux")]
pub fn open() -> Result<Box<dyn Observer>, ProbeError> {
    Ok(Box::new(fanotify::Fanotify::new()?))
}

#[cfg(not(target_os = "linux"))]
pub fn open() -> Result<Box<dyn Observer>, ProbeError> {
    Err(ProbeError::Unsupported(format!(
        "平台 {} 的后端尚未实现；已在 core::blindspot 中登记",
        skyarchive::Platform::current().as_str()
    )))
}

#[cfg(target_os = "linux")]
pub mod fanotify;

/// Windows 的 ETW 采集。
///
/// 现在只有探测模式（把原始事件打出来），还没接成 `Observer`——
/// 接之前得先在你机器上看一眼真实字段，见 `etw::probe` 的注释。
#[cfg(windows)]
pub mod etw;
