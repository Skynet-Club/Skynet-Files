//! 账本相关的三个子命令：导入、校验、查询。
//!
//! 它们之间只有一条纪律：**查询永远不写账本**。
//! 原始与分析分离，所以 verify 只报告断链、不修复；who 只读、不改。

use std::path::PathBuf;

use skyarchive_ledger::{aggregate, read_all, verify_full, Body, Ledger};

use crate::strace_import;

fn ledger_path(args: &[String]) -> PathBuf {
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--ledger" {
            if let Some(p) = args.get(i + 1) {
                return PathBuf::from(p);
            }
        }
        i += 1;
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".local/share/skynet-archive/ledger.ndjson")
}

/// 账本目录。和界面、MCP 用同一套约定——三方必须看同一本账。
pub fn ledger_dir(args: &[String]) -> PathBuf {
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--ledger" {
            if let Some(p) = args.get(i + 1) {
                let p = PathBuf::from(p);
                // 兼容旧用法：给了文件就当它的目录
                return if p.extension().is_some() {
                    p.parent().map(|x| x.to_path_buf()).unwrap_or(p)
                } else {
                    p
                };
            }
        }
        i += 1;
    }
    if let Ok(d) = std::env::var("SKYARC_LEDGER_DIR") {
        return PathBuf::from(d);
    }
    if let Ok(d) = std::env::var("XDG_DATA_HOME") {
        return PathBuf::from(d).join("skynet-archive");
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".local/share/skynet-archive")
}

/// 目录里所有分卷，按日期升序。
pub fn volumes(args: &[String]) -> Vec<PathBuf> {
    let dir = ledger_dir(args);
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                // 旧卷按天压成 .ndjson.zst，两样都要认
                .map(|n| {
                    n.starts_with("ledger") && (n.ends_with(".ndjson") || n.ends_with(".ndjson.zst"))
                })
                .unwrap_or(false)
        })
        .collect();
    v.sort();
    v
}

/// 把「谁建的、多久没动」聚合出来，给 `skyarc junk` 用。
///
/// 某卷坏了就跳过它——不因为一天读不了就答「什么都没有」。
pub fn facts_for_junk(
    args: &[String],
) -> Result<std::collections::HashMap<String, (String, i64, i64)>, String> {
    let mut m: std::collections::HashMap<String, (String, i64, i64)> =
        std::collections::HashMap::new();
    let vols = volumes(args);
    if vols.is_empty() {
        return Ok(m);
    }
    let mut read_any = false;
    for v in &vols {
        let Ok(records) = read_all(v) else { continue };
        read_any = true;
        for r in records {
            let Body::Event { event } = r.body else { continue };
            let Some(path) = &event.path else { continue };
            let t = event.at.wall_ns / 1_000_000_000;
            let who = actor_label(event.actor.cgroup.as_deref(), event.actor.exe.as_deref(), event.actor.pid);
            m.entry(path.clone())
                .and_modify(|v| {
                    if t > v.1 { v.1 = t; }
                    if t < v.2 { v.2 = t; }
                })
                .or_insert((who, t, t));
        }
    }
    if !read_any {
        return Err("账本读不出来（每一卷都失败了）".into());
    }
    Ok(m)
}

/// 认得出的 agent 说名字，认不出说 exe 文件名，再不行说 pid。**不猜。**
fn actor_label(cgroup: Option<&str>, exe: Option<&str>, pid: u32) -> String {
    const KNOWN: &[(&str, &[&str])] = &[
        ("Hermes", &["hermes"]),
        ("OpenCode", &["opencode"]),
        ("Claude Code", &["claude"]),
        ("Codex", &["codex"]),
        ("Pi", &["/.pi/", "pi-agent"]),
        ("Cursor", &["cursor-agent", "/cursor/"]),
        ("Aider", &["aider"]),
        ("Gemini CLI", &["gemini-cli", "/gemini"]),
        ("Qwen Code", &["qwen"]),
        ("Copilot", &["copilot"]),
    ];
    for src in [cgroup, exe].into_iter().flatten() {
        if src.is_empty() { continue; }
        let s = src.to_ascii_lowercase();
        for (label, hints) in KNOWN {
            if hints.iter().any(|h| s.contains(h)) {
                return (*label).to_string();
            }
        }
    }
    if let Some(x) = exe {
        if let Some(n) = std::path::Path::new(x).file_name() {
            return n.to_string_lossy().into_owned();
        }
    }
    format!("pid {pid}")
}

fn positional(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--ledger" {
            i += 2;
            continue;
        }
        out.push(args[i].clone());
        i += 1;
    }
    out
}

pub fn import_cmd(args: &[String]) -> std::process::ExitCode {
    let files = positional(args);
    if files.is_empty() {
        eprintln!("用法：skyarc import <strace 文件...> [--ledger 路径]");
        return std::process::ExitCode::from(2);
    }

    let lp = ledger_path(args);
    let mut ledger = match Ledger::open(&lp) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("打开账本失败 {}：{e}", lp.display());
            return std::process::ExitCode::from(1);
        }
    };

    println!("账本 {}", lp.display());
    println!("已有 {} 行", ledger.len());

    let mut total = 0u64;
    for f in &files {
        let p = PathBuf::from(f);
        let src = strace_import::source_of(&p);
        if let Err(e) = ledger.append(Body::SessionStart {
            backend: src.name.clone(),
            roots: vec![f.clone()],
        }) {
            eprintln!("写账本失败：{e}");
            return std::process::ExitCode::from(1);
        }
        println!("  {f}  ({})", src.note);

        let events = match strace_import::parse(&p, "skyarchive-traps") {
            Ok(v) => v,
            Err(e) => {
                eprintln!("  解析失败：{e}");
                continue;
            }
        };
        let n = events.len() as u64;
        for e in events {
            if let Err(err) = ledger.event(e) {
                eprintln!("写账本失败：{err}");
                return std::process::ExitCode::from(1);
            }
        }
        // 这批数据明确缺什么，写进账本，不留给读者猜。
        if let Err(e) = ledger.append(Body::Lost {
            count: 0,
            reason: format!("{}；（本批缺 start_time 与 cgroup，不能用于 pid 复用与归属判定）", src.note),
        }) {
            eprintln!("写账本失败：{e}");
            return std::process::ExitCode::from(1);
        }
        if let Err(e) = ledger.append(Body::SessionStop { events: n, lost: 0 }) {
            eprintln!("写账本失败：{e}");
            return std::process::ExitCode::from(1);
        }
        println!("    导入 {n} 条");
        total += n;
    }

    println!("合计 {total} 条，账本现在 {} 行", ledger.len());
    std::process::ExitCode::SUCCESS
}

pub fn verify_cmd(args: &[String]) -> std::process::ExitCode {
    let lp = ledger_path(args);
    if !lp.exists() {
        eprintln!("账本不存在：{}", lp.display());
        return std::process::ExitCode::from(1);
    }
    match verify_full(&lp) {
        Ok(rep) => {
            println!("账本 {}", lp.display());
            println!("行数 {}", rep.lines);
            println!("末行哈希 {}", rep.last_hash);
            match rep.broken_at {
                None => {
                    println!("链完整：从第一行到末行，每一行的哈希都能对上。");
                    std::process::ExitCode::SUCCESS
                }
                Some((at, why)) => {
                    // 断链是事实，不是要清理的故障。报告它，然后以非零退出。
                    println!("断链：第 {at} 行（{why}）");
                    println!("注意：断链说明账本被改过或删过，本工具不会尝试修复。");
                    std::process::ExitCode::from(1)
                }
            }
        }
        Err(e) => {
            eprintln!("校验失败：{e}");
            std::process::ExitCode::from(1)
        }
    }
}

pub fn who_cmd(args: &[String]) -> std::process::ExitCode {
    let needle = positional(args).join(" ");
    if needle.is_empty() {
        eprintln!("用法：skyarc who <路径片段> [--ledger 路径]");
        return std::process::ExitCode::from(2);
    }
    // 账本按天分卷：把所有卷合起来看。某一卷读不了就跳过并说明，
    // 不因为一天坏了就答「没有匹配」。
    let vols = volumes(args);
    if vols.is_empty() {
        println!("账本目录 {} 里没有分卷。", ledger_dir(args).display());
        return std::process::ExitCode::SUCCESS;
    }
    let mut records = Vec::new();
    let mut bad = Vec::new();
    for v in &vols {
        match read_all(v) {
            Ok(mut r) => records.append(&mut r),
            Err(e) => bad.push(format!("{}：{e}", v.display())),
        }
    }
    if !bad.is_empty() {
        eprintln!("读不了这些卷（结果可能不全）：{}", bad.join("；"));
    }

    let hits: Vec<_> = records
        .into_iter()
        .filter(|r| match &r.body {
            Body::Event { event } => event
                .path
                .as_ref()
                .map(|p| p.contains(&needle))
                .unwrap_or(false),
            _ => false,
        })
        .collect();

    if hits.is_empty() {
        println!("账本里没有匹配「{needle}」的事件。");
        return std::process::ExitCode::SUCCESS;
    }

    // 注意：这里按 exe + 路径聚合，避免把 6 次 read 摊成 6 行。
    // 但**不合并不同 inode**——路径相同、inode 不同就是两个不同的文件（改名、重建）。
    for row in aggregate(&hits).iter().take(40) {
        let exe = row.key.exe.rsplit('/').next().unwrap_or(&row.key.exe);
        println!(
            "{:<10} {:<10} {:>4} 次  {:<10} {}",
            row.key.action,
            exe,
            row.count,
            format!("{}:{}", row.volume, row.id),
            row.key.path
        );
    }
    println!();
    println!("共 {} 条相关事件，{} 个聚合行", hits.len(), aggregate(&hits).len());
    std::process::ExitCode::SUCCESS
}
