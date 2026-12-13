//! `skyarc copies` / `skyarc versions` / `skyarc junk`
//!
//! 这三条和 MCP 那三个工具是同一份实现（`skyarchive-scan`）。
//! 命令行这一面服务人和脚本：一行一个结果，能直接接管道。
//!
//! 输出格式的规矩：
//!   - 给终端看的时候是人话（带标题、带说明）
//!   - 加 `--plain` 只输出路径，一行一个，能 `xargs` / `while read`
//!
//! 为什么要 `--plain`：一旦用户想「把这些副本都删了」，
//! 他需要的是一个干净的路径列表，而不是一段带缩进的说明文字。

use std::path::PathBuf;
use std::process::ExitCode;

fn home() -> Vec<PathBuf> {
    std::env::var("HOME")
        .ok()
        .or_else(|| std::env::var("USERPROFILE").ok())
        .map(|h| vec![PathBuf::from(h)])
        .unwrap_or_default()
}

/// 解析 `--in a:b`、`--in a --in b`、`--plain`。
struct Opts {
    target: Option<PathBuf>,
    roots: Vec<PathBuf>,
    plain: bool,
    max_files: usize,
    min_similarity: f64,
    min_idle_days: u64,
    min_bytes: u64,
}

fn parse(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts {
        target: None,
        roots: Vec::new(),
        plain: false,
        max_files: 200_000,
        min_similarity: 0.5,
        min_idle_days: 30,
        min_bytes: 1024,
    };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--plain" => o.plain = true,
            // --ledger 由 ledger_cmds 解析，这里只跳过它的值；
            // 不跳过的话那个路径会被当成「要查的文件」
            "--ledger" => i += 1,
            "--in" => {
                i += 1;
                let v = args.get(i).ok_or("--in 后面要给路径")?;
                o.roots.extend(
                    v.split(':')
                        .map(str::trim)
                        .filter(|x| !x.is_empty())
                        .map(PathBuf::from),
                );
            }
            "--max-files" => {
                i += 1;
                o.max_files = args
                    .get(i)
                    .and_then(|s| s.parse().ok())
                    .ok_or("--max-files 要给一个数字")?;
            }
            "--min-similarity" => {
                i += 1;
                o.min_similarity = args
                    .get(i)
                    .and_then(|s| s.parse().ok())
                    .ok_or("--min-similarity 要给 0~1 的数")?;
            }
            "--idle-days" => {
                i += 1;
                o.min_idle_days = args
                    .get(i)
                    .and_then(|s| s.parse().ok())
                    .ok_or("--idle-days 要给天数")?;
            }
            "--min-bytes" => {
                i += 1;
                o.min_bytes = args
                    .get(i)
                    .and_then(|s| s.parse().ok())
                    .ok_or("--min-bytes 要给字节数")?;
            }
            other if other.starts_with("--") => {
                return Err(format!("不认识的选项：{other}"));
            }
            other => o.target = Some(PathBuf::from(other)),
        }
        i += 1;
    }
    Ok(o)
}

pub fn copies_cmd(args: &[String]) -> ExitCode {
    let o = match parse(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("skyarc copies: {e}");
            return ExitCode::from(2);
        }
    };
    let Some(target) = o.target.clone() else {
        eprintln!("用法：skyarc copies <文件> [--in a:b] [--plain]");
        return ExitCode::from(2);
    };
    if !target.is_file() {
        eprintln!("skyarc copies: {} 不是文件", target.display());
        return ExitCode::from(2);
    }
    let roots = if o.roots.is_empty() { home() } else { o.roots };

    let r = match skyarchive_scan::find_copies(&target, &roots, o.max_files) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("skyarc copies: {e}");
            return ExitCode::FAILURE;
        }
    };

    if o.plain {
        for p in &r.identical {
            println!("{}", p.display());
        }
        return ExitCode::SUCCESS;
    }

    println!(
        "{}  {}  指纹 {}",
        r.target.display(),
        skyarchive_scan::human_size(r.size),
        &r.hash[..16]
    );
    if r.identical.is_empty() {
        println!("  没有内容完全相同的副本");
    } else {
        println!("  逐字节相同的 {} 处：", r.identical.len());
        for p in &r.identical {
            println!("    {}", p.display());
        }
    }
    if !r.same_name.is_empty() {
        let mut sn = r.same_name.clone();
        sn.sort_by_key(|(_, n)| *n);
        println!(
            "  同名不同内容 {} 个（线索，不是结论）：",
            sn.len()
        );
        for (p, n) in sn.iter().take(10) {
            println!("    {}  {}", p.display(), skyarchive_scan::human_size(*n));
        }
        if sn.len() > 10 {
            println!("    ……还有 {} 个", sn.len() - 10);
        }
    }
    println!(
        "  检查 {} 个文件{}",
        r.scanned,
        if r.truncated { "（到上限就停了）" } else { "" }
    );
    ExitCode::SUCCESS
}

pub fn versions_cmd(args: &[String]) -> ExitCode {
    let o = match parse(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("skyarc versions: {e}");
            return ExitCode::from(2);
        }
    };
    let Some(target) = o.target.clone() else {
        eprintln!("用法：skyarc versions <文件> [--in a:b] [--min-similarity 0.5] [--plain]");
        return ExitCode::from(2);
    };
    if !target.is_file() {
        eprintln!("skyarc versions: {} 不是文件", target.display());
        return ExitCode::from(2);
    }
    let roots = if o.roots.is_empty() {
        target
            .parent()
            .map(|p| vec![p.to_path_buf()])
            .unwrap_or_else(home)
    } else {
        o.roots
    };

    let r = match skyarchive_scan::find_versions(
        &target,
        &roots,
        o.min_similarity,
        o.max_files,
    ) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("skyarc versions: {}：{e}", target.display());
            return ExitCode::FAILURE;
        }
    };

    if o.plain {
        for h in &r.hits {
            println!("{}", h.path.display());
        }
        return ExitCode::SUCCESS;
    }

    println!(
        "{}  {}  取样 {} 个特征",
        r.target.display(),
        skyarchive_scan::human_size(r.size),
        r.features
    );
    if r.hits.is_empty() {
        println!(
            "  没有相似度 ≥ {:.0}% 的文本文件",
            o.min_similarity * 100.0
        );
    } else {
        println!("  内容相似（≥ {:.0}%）：", o.min_similarity * 100.0);
        for h in r.hits.iter().take(20) {
            println!(
                "   {:>5.1}%  {}  {}",
                h.similarity * 100.0,
                h.path.display(),
                skyarchive_scan::human_size(h.size)
            );
        }
        if r.hits.len() > 20 {
            println!("   ……还有 {} 个", r.hits.len() - 20);
        }
        println!("  注意：相似度是估计值，不是血缘证明");
    }
    println!(
        "  检查 {} 个文本文件{}",
        r.scanned,
        if r.truncated { "（到上限就停了）" } else { "" }
    );
    ExitCode::SUCCESS
}

pub fn junk_cmd(args: &[String]) -> ExitCode {
    let o = match parse(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("skyarc junk: {e}");
            return ExitCode::from(2);
        }
    };
    let roots = if o.roots.is_empty() { home() } else { o.roots };

    let facts = match super::ledger_cmds::facts_for_junk(args) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("skyarc junk: {e}");
            return ExitCode::FAILURE;
        }
    };
    if facts.is_empty() {
        eprintln!(
            "skyarc junk: 账本里还没有记录，无法判断哪些文件是谁建的。\n\
             这不代表没有垃圾，只代表现在没有依据去判断。"
        );
        return ExitCode::FAILURE;
    }

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let r = skyarchive_scan::junk(
        &roots,
        &facts,
        o.min_idle_days,
        o.min_bytes,
        o.max_files,
        now,
    );

    if o.plain {
        for it in &r.items {
            println!("{}", it.path.display());
        }
        return ExitCode::SUCCESS;
    }

    println!(
        "agent 造的、{} 天以上没碰过：{} 个，共 {}",
        o.min_idle_days,
        r.items.len(),
        skyarchive_scan::human_size(r.total_bytes)
    );
    for it in r.items.iter().take(30) {
        println!(
            "  {:>9}  {}  建于 {} 天前，{} 天没动",
            skyarchive_scan::human_size(it.size),
            it.path.display(),
            it.age_days,
            it.idle_days
        );
    }
    if r.items.len() > 30 {
        println!("  ……还有 {} 个", r.items.len() - 30);
    }
    println!(
        "  检查 {} 个文件，{} 个账本里没有记录（不参与判断）",
        r.scanned, r.unrecorded
    );
    println!("  这些是候选，不是判决：账本只说明谁建的、多久没动，不说明还有没有用");
    ExitCode::SUCCESS
}
