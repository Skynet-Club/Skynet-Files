//! 盲区表：这个平台**证明不到**的地方，写死在代码里，和 docs/blindspots.md 同步。
//!
//! 为什么要有这个模块，而不是写在文档里就算了：
//! 一本假装完整的账比一本残缺的账更坏。盲区必须是程序的一部分——
//! 查询结果要能带上"这一段我漏掉了什么"，而不是等人去翻文档。
//!
//! 纪律：任何一条盲区**不允许**通过放宽验收标准而消失。
//! 要让它消失，只能是补上采集能力，然后改这里。

use serde::{Deserialize, Serialize};

use crate::model::Platform;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlindSpot {
    /// 能力名，与 probe 层的能力标识一致。
    pub capability: String,
    /// 为什么看不到。给人看的，要具体到机制，不能是"不支持"。
    pub reason: String,
    /// 严重度：high = 影响主指标（改动）；low = 只影响背景信息（读取）。
    pub severity: Severity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    High,
    Low,
}

/// 该平台已知的盲区。随实现进展**只减不增**（减少意味着补上了能力）。
pub fn known(platform: Platform) -> Vec<BlindSpot> {
    match platform {
        Platform::Linux => vec![
            BlindSpot {
                capability: "mmap.read_count".into(),
                reason: "文件映射后读的是内存，内核里不留逐次痕迹。能记「谁建立了映射」，\
                         数不出「读了几次」。"
                    .into(),
                severity: Severity::Low,
            },
            BlindSpot {
                capability: "io_uring.attribution".into(),
                reason: "提交者与执行者在核内可能不是同一个任务，tracepoint 报的 pid 归属不可靠。"
                    .into(),
                severity: Severity::Low,
            },
            BlindSpot {
                capability: "namespace.path_drift".into(),
                reason: "容器内路径与主机路径不是同一个字符串。只有按 FileKey 才能对齐，\
                         按路径查会漏。"
                    .into(),
                severity: Severity::High,
            },
        ],
        // 下面两张表是**预留**，不是现状：实现之前它们如实写明「未实现」，
        // 而不是留空让人觉得 macOS/Windows 已经能用。
        Platform::Macos => vec![BlindSpot {
            capability: "backend".into(),
            reason: "采集后端未实现。计划走 EndpointSecurity；注意 FSEvents 拿不到发起进程，\
                     单独用它无法回答「谁读的」。"
                .into(),
            severity: Severity::High,
        }],
        Platform::Windows => vec![BlindSpot {
            capability: "backend".into(),
            reason: "采集后端未实现。计划走 ETW（Kernel-File）+ 文件系统微过滤驱动；\
                     前者只能给出 pid，进程上下文需另采。"
                .into(),
            severity: Severity::High,
        }],
        Platform::Other => vec![BlindSpot {
            capability: "all".into(),
            reason: "该平台没有任何采集后端。账本格式可用，但不会有事件。".into(),
            severity: Severity::High,
        }],
    }
}
