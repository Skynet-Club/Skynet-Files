//! `skyarc` —— 天网·文件管理器的命令行。
//!
//! 第一版只有两个命令，故意这么少：
//!
//!   `doctor`  这台机器能做什么、看不到什么（能力和盲区一起报）
//!   `traps`   列出陷阱测试集，并说明本平台哪些陷阱不适用
//!
//! 查询账本的命令等账本写出来再加。现在加就是空壳。

use std::process::ExitCode;

use skyarchive::{doctor, Platform, Support};

mod ledger_cmds;
mod scan_cmds;
mod strace_import;

use ledger_cmds::{import_cmd, verify_cmd, who_cmd};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(|s| s.as_str()) {
        Some("doctor") => doctor_cmd(),
        Some("traps") => traps_cmd(),
        Some("import") => import_cmd(&args[1..]),
        Some("verify") => verify_cmd(&args[1..]),
        Some("who") => who_cmd(&args[1..]),
        // 按内容看文件，不是按名字
        Some("copies") => scan_cmds::copies_cmd(&args[1..]),
        Some("versions") => scan_cmds::versions_cmd(&args[1..]),
        Some("junk") => scan_cmds::junk_cmd(&args[1..]),
        // Windows 专用：把 ETW 的原始事件打出来。
        // 不是正式采集，是「先看看这台机器实际给什么」的探针。
        #[cfg(windows)]
        Some("etw-probe") => {
            let secs = args
                .get(1)
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(10);
            match skyarchive_probe::etw::probe(secs) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("skyarc: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("--version") | Some("-V") => {
            println!("skyarc {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("skyarc: 未知命令 `{other}`");
            usage();
            ExitCode::from(2)
        }
        None => {
            usage();
            ExitCode::from(2)
        }
    }
}

fn usage() {
    eprintln!("用法：");
    eprintln!("  skyarc doctor     这台机器能做什么、看不到什么");
    eprintln!("  skyarc traps      列出陷阱测试集");
    eprintln!("  skyarc import <strace 文件...> [--ledger 路径]   导入事件");
    eprintln!("  skyarc verify [--ledger 路径]                   校验哈希链");
    eprintln!("  skyarc who <路径片段> [--ledger 路径]           谁碰过这个文件");
    #[cfg(windows)]
    eprintln!("  skyarc etw-probe [秒数]                        过一遍 ETW 原始事件（要管理员）");
    eprintln!("  skyarc --version");
}

/// 能力自检。
///
/// 关键设计：把「内核有没有这个机制」和「我们有没有写后端」分成两列。
/// 只用一个支持/不支持，就会在两个方向上都说谎。
fn doctor_cmd() -> ExitCode {
    let (caps, spots) = doctor();

    println!("平台  {}", caps.platform.as_str());
    println!();
    println!("{:<20} {:<16} {:<8} 说明", "能力", "平台支持", "后端");
    println!("{}", "-".repeat(96));
    for c in &caps.items {
        println!(
            "{:<20} {:<16} {:<8} {}",
            c.name,
            support_str(c.kernel),
            if c.backend { "有" } else { "无" },
            c.note
        );
    }

    println!();
    println!("已知盲区 {}", spots.len());
    for s in &spots {
        println!(
            "  [{}] {:<24} {}",
            match s.severity {
                skyarchive::Severity::High => "高",
                skyarchive::Severity::Low => "低",
            },
            s.capability,
            s.reason
        );
    }

    // 退出码不用来表示"能力齐全"——那样脚本会把"没装后端"当成失败。
    // 自检是信息，不是判据。
    ExitCode::SUCCESS
}

fn support_str(s: Support) -> &'static str {
    match s {
        Support::Available => "可用",
        Support::NeedsPrivilege => "需提权",
        Support::Absent => "没有",
        Support::Unknown => "未测出",
    }
}

/// 陷阱清单。与 crates/traps 里的子命令一一对应。
/// 这里写死而不是自动发现，是为了让"漏了一个"在代码审查时看得见。
const TRAPS: &[(&str, &str, bool)] = &[
    ("seq", "顺序 read 三次", true),
    ("mmap", "映射后读内存", false),
    ("sendfile", "零拷贝搬运", false),
    ("iouring", "io_uring 提交读", false),
    ("fork", "子进程读、父进程退出", true),
    ("nested", "另一个命名空间里读", false),
    ("hard", "经硬链接读", true),
    ("soft", "经软链接读", true),
    ("openonly", "打开但不读", true),
    ("opath", "O_PATH 打开", false),
];

fn traps_cmd() -> ExitCode {
    let platform = Platform::current();
    println!("陷阱测试集（平台 {}）", platform.as_str());
    println!();
    println!("{:<12} {:<24} {}", "名字", "做什么", "本平台");
    println!("{}", "-".repeat(64));
    for (name, what, portable) in TRAPS {
        // portable=false 的陷阱依赖 Linux 特有机制；其他平台上它们是"不适用"，
        // 不是"通过"。这一栏不能空着——空着就成了假装覆盖。
        let applicable = *portable || platform == Platform::Linux;
        println!("{:<12} {:<24} {}", name, what, if applicable { "适用" } else { "不适用" });
    }
    ExitCode::SUCCESS
}
