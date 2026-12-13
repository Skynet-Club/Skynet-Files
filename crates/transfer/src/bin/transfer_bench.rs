//! 搬运引擎的最小基准工具。
//!
//! 用法：
//!   transfer-bench --size-mb 1024
//!   transfer-bench --files 10000 --file-kb 4
//!   transfer-bench --files 100 --file-kb 1024 --mode verify
//!   transfer-bench --files 10000 --file-kb 4 --threads 0
//!   transfer-bench --size-mb 4096 --dir D:\bench
//!
//! `--threads 0` 表示按目标磁盘自动判断。`--dir` 用来指定真实磁盘，
//! 不再只看系统临时目录的页缓存。

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use skyarchive_transfer::{copy_path_parallel, resolved_parallelism, CopyMode, Options};

struct Args {
    size_mb: Option<u64>,
    files: Option<usize>,
    file_kb: u64,
    mode: CopyMode,
    buffer_mb: usize,
    threads: usize,
    dir: Option<PathBuf>,
    keep: bool,
}

fn parse() -> Result<Args, String> {
    let mut a = Args {
        size_mb: None,
        files: None,
        file_kb: 64,
        mode: CopyMode::Fast,
        buffer_mb: 4,
        threads: 0,
        dir: None,
        keep: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        match k.as_str() {
            "--size-mb" => {
                a.size_mb = Some(
                    it.next()
                        .ok_or("--size-mb 后面要数字")?
                        .parse()
                        .map_err(|_| "--size-mb 不是数字")?,
                )
            }
            "--files" => {
                a.files = Some(
                    it.next()
                        .ok_or("--files 后面要数字")?
                        .parse()
                        .map_err(|_| "--files 不是数字")?,
                )
            }
            "--file-kb" => {
                a.file_kb = it
                    .next()
                    .ok_or("--file-kb 后面要数字")?
                    .parse()
                    .map_err(|_| "--file-kb 不是数字")?
            }
            "--buffer-mb" => {
                a.buffer_mb = it
                    .next()
                    .ok_or("--buffer-mb 后面要数字")?
                    .parse()
                    .map_err(|_| "--buffer-mb 不是数字")?
            }
            "--threads" => {
                a.threads = it
                    .next()
                    .ok_or("--threads 后面要数字")?
                    .parse()
                    .map_err(|_| "--threads 不是数字")?
            }
            "--dir" => a.dir = Some(PathBuf::from(it.next().ok_or("--dir 后面要给路径")?)),
            "--mode" => {
                a.mode = match it.next().as_deref() {
                    Some("verify") => CopyMode::Verify,
                    Some("fast") | None => CopyMode::Fast,
                    Some(other) => return Err(format!("不认识的 mode：{other}")),
                }
            }
            "--keep" => a.keep = true,
            "-h" | "--help" => {
                return Err("用法：transfer-bench [--size-mb N | --files N --file-kb N] [--mode fast|verify] [--buffer-mb N] [--threads N] [--dir PATH] [--keep]".into())
            }
            other => return Err(format!("不认识的参数：{other}")),
        }
    }
    if a.size_mb.is_none() && a.files.is_none() {
        return Err("至少给 --size-mb 或 --files".into());
    }
    Ok(a)
}

fn main() {
    let a = match parse() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };

    let base = match &a.dir {
        Some(d) => d.join(format!("skyarc-bench-{}", std::process::id())),
        None => std::env::temp_dir().join(format!("skyarc-bench-{}", std::process::id())),
    };
    let src = base.join("src");
    let dst = base.join("dst");
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&dst).unwrap();

    let mut total = 0u64;
    let mut count = 0usize;
    if let Some(mb) = a.size_mb {
        let n = mb * 1024 * 1024;
        let p = src.join("big.bin");
        write_pattern(&p, n);
        total += n;
        count += 1;
    }
    if let Some(files) = a.files {
        let n = a.file_kb * 1024;
        for i in 0..files {
            let p = src.join(format!("f-{i:06}.bin"));
            write_pattern(&p, n);
            total += n;
            count += 1;
        }
    }

    let opts = Options {
        mode: a.mode,
        buffer_size: a.buffer_mb * 1024 * 1024,
        parallelism: a.threads,
        ..Options::default()
    };
    let resolved = resolved_parallelism(&dst, a.threads, count, total);
    let cancel = AtomicBool::new(false);
    let t0 = Instant::now();
    let r = copy_path_parallel(
        &src,
        &dst.join("out"),
        opts,
        &cancel,
        &|_| {},
        &|_| {},
        &|_| {},
    );
    let dt = t0.elapsed().as_secs_f64();

    match r {
        Ok(()) => {
            let mib = total as f64 / (1024.0 * 1024.0);
            println!(
                "mode={:?} threads={} (resolved {}) files={} bytes={} time={:.3}s speed={:.1} MiB/s files/s={:.0}",
                a.mode,
                a.threads,
                resolved,
                count,
                total,
                dt,
                if dt > 0.0 { mib / dt } else { 0.0 },
                if dt > 0.0 { count as f64 / dt } else { 0.0 }
            );
        }
        Err(e) => {
            eprintln!("失败：{e}");
            std::process::exit(1);
        }
    }

    if !a.keep {
        let _ = fs::remove_dir_all(&base);
    } else {
        println!("保留：{}", base.display());
    }
}

fn write_pattern(path: &PathBuf, n: u64) {
    use std::io::Write;
    let mut f = fs::File::create(path).unwrap();
    let buf = vec![0x5au8; 1 << 20];
    let mut left = n;
    while left > 0 {
        let take = left.min(buf.len() as u64) as usize;
        f.write_all(&buf[..take]).unwrap();
        left -= take as u64;
    }
}