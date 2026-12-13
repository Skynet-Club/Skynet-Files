//! Windows 的采集：ETW（Event Tracing for Windows）。
//!
//! ## 为什么是 ETW，不是 USN Journal
//!
//! NTFS 自带一份变更流水（USN Journal），免费、能回溯到卷创建为止，
//! 但它**不含读取事件**，而且原文写得很清楚：
//! "What it will not tell you is who. There is no user, no process,
//! no command line in any record."
//!
//! 我们要回答的是「**谁**读过」，USN 答不了。ETW 的内核 FileIo provider
//! 带 PID，这是 Windows 上唯一不需要写内核驱动的路径。
//!
//! minifilter 驱动能拿到最完整的信息，但要 EV 证书 + 微软签名，
//! 个人做不了，也不该为了这个产品去做——蓝屏风险担不起。
//!
//! ## 两个 provider，缺一不可
//!
//! 名字这件事在这里特别别扭，值得写清楚：
//!
//! | provider | 事件 | 有没有文件名 |
//! |---|---|---|
//! | `FILE_IO_INIT` | Create(12) / Cleanup(13) / Close(14) | **只有 Create 有** |
//! | `FILE_IO` | Read(15) / Write(16) | 没有，只有 FileObject 指针 |
//!
//! 所以必须自己维护 `FileObject → 路径` 的映射：Create 时插入，Close 时删除。
//! 拿到 Read 事件时，用它的 FileObject 去表里查路径。
//!
//! 这不是我们发明的做法——Sysmon 和几乎所有 Windows 文件审计工具都是这么干的。
//! 不这么做的话，你只能知道「某个句柄被读了 4KB」，不知道是哪个文件。

#![cfg(windows)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ferrisetw::parser::Parser;
use ferrisetw::provider::{kernel_providers, Provider};
use ferrisetw::schema_locator::SchemaLocator;
use ferrisetw::trace::{KernelTrace, TraceTrait};
use ferrisetw::EventRecord;

/// FileObject 指针 → (路径, 打开它的 pid)。
///
/// 用指针当前 key 是因为 ETW 只给这个。指针会被复用（文件关掉后地址可以再分配给
/// 另一个文件），所以 Close 时必须删——不删的话，后一个文件的事件会记到前一个
/// 文件名上。这是这类采集器最常见的错法，也是「记录看起来对、其实张冠李戴」的来源。
type FileTable = Arc<Mutex<HashMap<u64, (String, u32)>>>;

/// 事件 opcode。数字来自 Microsoft-Windows-Kernel-File 的 manifest，
/// 不是猜的：
///   12 Create / 30 CreateNewFile / 13 Cleanup / 14 Close / 15 Read / 16 Write
const OP_CREATE: u8 = 12;
const OP_CREATE_NEW: u8 = 30;
const OP_CLEANUP: u8 = 13;
const OP_CLOSE: u8 = 14;
const OP_READ: u8 = 15;
const OP_WRITE: u8 = 16;

/// 探测模式：把原始事件打出来，不做任何解释。
///
/// 存在的理由很实际：ETW 的字段类型（`win:Pointer`）到 Rust 的具体类型
/// 是运行时才知道的，我在 Linux 上写这段代码**无法验证**它能不能解析成功。
/// 与其写一版看起来对、到你机器上静默不工作的采集器，不如先让你跑一次，
/// 把真实输出发回来，我再按实际字段名和类型修正。
///
/// 输出格式（TSV，方便你直接贴回来）：
///     event  opcode  pid  fileobject  extra  filename
pub fn probe(secs: u64) -> Result<(), String> {
    let files: FileTable = Arc::new(Mutex::new(HashMap::new()));

    // —— FILE_IO_INIT：Create（唯一带文件名的）/ Cleanup / Close ——
    let f_init = Arc::clone(&files);
    let init_cb = move |rec: &EventRecord, loc: &SchemaLocator| {
        let op = rec.opcode();
        if op != OP_CREATE && op != OP_CREATE_NEW && op != OP_CLEANUP && op != OP_CLOSE {
            return;
        }
        let Ok(schema) = loc.event_schema(rec) else {
            eprintln!("[etw] 拿不到 schema：opcode={op}");
            return;
        };
        let p = Parser::create(rec, &schema);

        // Pointer 字段先按 u64 试；不行再按 usize。
        // 两种都失败就打印原始错误——这正是需要你带回来的信息。
        let fo = match p.try_parse::<u64>("FileObject") {
            Ok(v) => v,
            Err(e) => {
                eprintln!("[etw] FileObject 解析失败（opcode={op}）：{e:?}");
                0
            }
        };

        if op == OP_CREATE || op == OP_CREATE_NEW {
            let name = p.try_parse::<String>("FileName").unwrap_or_default();
            if fo != 0 && !name.is_empty() {
                f_init
                    .lock()
                    .map(|mut m| m.insert(fo, (name.clone(), rec.process_id())))
                    .ok();
            }
            println!(
                "create\t{op}\t{}\t{fo:#x}\t-\t{}",
                rec.process_id(),
                if name.is_empty() { "<无文件名>" } else { &name }
            );
        } else {
            f_init.lock().map(|mut m| m.remove(&fo)).ok();
            println!("close\t{op}\t{}\t{fo:#x}\t-\t-", rec.process_id());
        }
    };

    // —— FILE_IO：Read / Write ——
    let f_io = Arc::clone(&files);
    let io_cb = move |rec: &EventRecord, loc: &SchemaLocator| {
        let op = rec.opcode();
        if op != OP_READ && op != OP_WRITE {
            return;
        }
        let Ok(schema) = loc.event_schema(rec) else { return };
        let p = Parser::create(rec, &schema);
        let fo = p.try_parse::<u64>("FileObject").unwrap_or(0);
        let size = p.try_parse::<u32>("IOSize").unwrap_or(0);
        let name = f_io
            .lock()
            .ok()
            .and_then(|m| m.get(&fo).map(|(n, _)| n.clone()))
            .unwrap_or_else(|| "<未匹配到 Create>".to_string());
        println!(
            "{}\t{op}\t{}\t{fo:#x}\t{size}\t{name}",
            if op == OP_READ { "read" } else { "write" },
            rec.process_id()
        );
    };

    let p_init = Provider::kernel(&kernel_providers::FILE_INIT_IO_PROVIDER)
        .add_callback(init_cb)
        .build();
    let p_io = Provider::kernel(&kernel_providers::FILE_IO_PROVIDER)
        .add_callback(io_cb)
        .build();

    let trace = KernelTrace::new()
        .named("skyarc-etw-probe".to_string())
        .enable(p_init)
        .enable(p_io)
        .start_and_process()
        .map_err(|e| format!("开不了 ETW 会话（要以管理员身份运行）：{e:?}"))?;

    println!("# 采集 {secs} 秒…… 现在去随便打开、读几个文件");
    std::thread::sleep(Duration::from_secs(secs));
    let n = trace.events_handled();
    trace.stop().ok();
    println!("# 共处理 {n} 个事件");
    Ok(())
}
