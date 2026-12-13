//! 按**内容**看文件，而不是按名字。
//!
//! 三件事：
//!
//! - [`find_copies`]   同一份内容还在哪儿（SHA-256 逐字节比对）
//! - [`find_versions`] 哪些像是从这份改出来的（n-gram bottom-k 相似度）
//! - [`junk`]          agent 造过、很久没人碰的东西，占了多少地方
//!
//! 为什么单独一个 crate：命令行和 MCP 服务要用同一份实现。
//! 各写一遍的话，同一个问题会给出两个答案——而这个产品全部的信用
//! 都建立在「答案是可复算的」上面。

use std::path::{Path, PathBuf};

/// 遍历时跳过的目录。
///
/// 这些不是用户的「文件」，是机器的工作现场：几万个 .o、node_modules、缓存。
/// 算进来一次查询要跑几分钟，答案里还全是噪音。
pub const SKIP_DIRS: &[&str] = &[
    ".git", "node_modules", "target", ".cache", "__pycache__", ".venv", "venv",
    ".cargo", ".rustup", ".npm", ".gradle", ".m2", ".tox", ".local/share/Trash",
    "snap", ".thumbnails",
];

pub fn should_skip(p: &Path) -> bool {
    let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
        return true;
    };
    SKIP_DIRS.iter().any(|s| {
        if s.contains('/') {
            p.to_string_lossy().ends_with(s)
        } else {
            name == *s
        }
    })
}

/// 只对这些扩展名做相似度比较。
///
/// 不用「内容探测」判断是不是文本：那要读每个文件的前几 KB，
/// 十万个文件就是几百 MB 的读。扩展名白名单是免费的。
pub const TEXT_EXT: &[&str] = &[
    "md", "markdown", "txt", "text", "rst", "org", "adoc", "rs", "py", "js", "ts", "tsx",
    "jsx", "go", "c", "h", "cc", "cpp", "hpp", "java", "kt", "swift", "rb", "php", "lua",
    "sh", "bash", "zsh", "fish", "sql", "html", "htm", "css", "scss", "less", "vue",
    "svelte", "json", "yaml", "yml", "toml", "ini", "conf", "cfg", "env", "xml", "csv",
    "tsv", "log", "tex", "bib", "diff", "patch",
];

pub fn is_text_file(p: &Path) -> bool {
    let Some(ext) = p.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let e = ext.to_ascii_lowercase();
    TEXT_EXT.contains(&e.as_str())
}

/// SHA-256 整个文件。
pub fn hash_file(p: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = std::fs::File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// 走一遍目录树，对每个普通文件回调。不跟随符号链接。
fn walk(roots: &[PathBuf], max_files: usize, mut f: impl FnMut(&Path, &std::fs::Metadata)) -> (usize, bool) {
    let mut n = 0usize;
    let mut truncated = false;
    let mut stack: Vec<PathBuf> = roots.to_vec();
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for ent in rd.flatten() {
            let p = ent.path();
            // 不跟随符号链接：跟了会掉进环，同一个文件还会被算两次
            let Ok(md) = ent.metadata() else { continue };
            if md.is_dir() {
                if !should_skip(&p) {
                    stack.push(p);
                }
                continue;
            }
            if !md.is_file() {
                continue;
            }
            n += 1;
            if n > max_files {
                truncated = true;
                return (n, truncated);
            }
            f(&p, &md);
        }
    }
    (n, truncated)
}

// ————————————————————— 副本 —————————————————————

pub struct CopyReport {
    pub target: PathBuf,
    pub size: u64,
    pub hash: String,
    /// 内容逐字节相同的其他位置
    pub identical: Vec<PathBuf>,
    /// 同名但内容不同的（线索，不是结论）
    pub same_name: Vec<(PathBuf, u64)>,
    pub scanned: usize,
    pub truncated: bool,
}

/// 同一份内容还在哪儿。
///
/// 先按大小分组再算哈希：内容相同必然大小相同，所以只有大小相同的
/// 才值得读。这一条把要读的数据量砍掉 99%。
pub fn find_copies(target: &Path, roots: &[PathBuf], max_files: usize) -> std::io::Result<CopyReport> {
    let md = std::fs::metadata(target)?;
    let tsize = md.len();
    let thash = hash_file(target)?;
    let tname = target.file_name().map(|n| n.to_os_string());

    let mut same_size: Vec<PathBuf> = Vec::new();
    let mut same_name: Vec<(PathBuf, u64)> = Vec::new();

    let (scanned, truncated) = walk(roots, max_files, |p, md| {
        if p == target {
            return;
        }
        if md.len() == tsize {
            same_size.push(p.to_path_buf());
        } else if p.file_name() == tname.as_deref() {
            same_name.push((p.to_path_buf(), md.len()));
        }
    });

    let mut identical = Vec::new();
    for p in &same_size {
        if let Ok(h) = hash_file(p) {
            if h == thash {
                identical.push(p.clone());
            }
        }
    }
    identical.sort();

    Ok(CopyReport {
        target: target.to_path_buf(),
        size: tsize,
        hash: thash,
        identical,
        same_name,
        scanned,
        truncated,
    })
}

// ————————————————————— 旧稿 —————————————————————

/// 取样规模。全文 Jaccard 要存下每个 n-gram，1 MB 文档就是 100 万条。
/// 只留哈希值最小的 256 个：内存从「跟文件大小成正比」变成常数。
pub const SKETCH_K: usize = 256;
pub const GRAM: usize = 3;
/// 超过这个大小不比：纯文本到这个尺寸基本是日志或数据，不是「稿子」。
pub const MAX_TEXT: u64 = 4 << 20;

/// n-gram 的 bottom-k 取样。
pub fn sketch(bytes: &[u8]) -> Vec<u64> {
    use std::collections::BinaryHeap;
    if bytes.len() < GRAM {
        return Vec::new();
    }
    let mut heap: BinaryHeap<u64> = BinaryHeap::with_capacity(SKETCH_K + 1);
    for w in bytes.windows(GRAM) {
        let mut h: u64 = 0xcbf29ce484222325;
        for &b in w {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        if heap.len() < SKETCH_K {
            heap.push(h);
        } else if let Some(&top) = heap.peek() {
            if h < top {
                heap.pop();
                heap.push(h);
            }
        }
    }
    let mut v: Vec<u64> = heap.into_vec();
    v.sort_unstable();
    v
}

pub fn jaccard(a: &[u64], b: &[u64]) -> f64 {
    let (mut i, mut j, mut inter) = (0usize, 0usize, 0usize);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Equal => {
                inter += 1;
                i += 1;
                j += 1;
            }
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
        }
    }
    let union = a.len() + b.len() - inter;
    if union == 0 {
        0.0
    } else {
        inter as f64 / union as f64
    }
}

pub struct VersionHit {
    pub path: PathBuf,
    pub similarity: f64,
    pub size: u64,
}

pub struct VersionReport {
    pub target: PathBuf,
    pub size: u64,
    pub features: usize,
    pub hits: Vec<VersionHit>,
    pub scanned: usize,
    pub truncated: bool,
}

/// 哪些像是从这份改出来的。
pub fn find_versions(
    target: &Path,
    roots: &[PathBuf],
    min_similarity: f64,
    max_files: usize,
) -> std::io::Result<VersionReport> {
    let md = std::fs::metadata(target)?;
    if md.len() > MAX_TEXT {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "文件太大，不做文本比较",
        ));
    }
    let bytes = std::fs::read(target)?;
    if bytes.iter().take(4096).any(|b| *b == 0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "看着是二进制文件",
        ));
    }
    let tsk = sketch(&bytes);
    if tsk.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "文件太短，取不到特征",
        ));
    }

    let mut hits: Vec<VersionHit> = Vec::new();
    let (scanned, truncated) = walk(roots, max_files, |p, md| {
        if p == target || !is_text_file(p) || md.len() > MAX_TEXT || md.len() == 0 {
            return;
        }
        let Ok(b) = std::fs::read(p) else { return };
        if b.iter().take(4096).any(|x| *x == 0) {
            return;
        }
        let sk = sketch(&b);
        if sk.is_empty() {
            return;
        }
        let sim = jaccard(&tsk, &sk);
        if sim >= min_similarity {
            hits.push(VersionHit {
                path: p.to_path_buf(),
                similarity: sim,
                size: md.len(),
            });
        }
    });

    hits.sort_by(|a, b| {
        b.similarity
            .partial_cmp(&a.similarity)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    Ok(VersionReport {
        target: target.to_path_buf(),
        size: md.len(),
        features: tsk.len(),
        hits,
        scanned,
        truncated,
    })
}

// ————————————————————— 垃圾盘点 —————————————————————

/// 一条「可能是垃圾」的记录。**它是候选，不是判决。**
///
/// 判断只用了两个可观测事实：谁建的、多久没被碰过。
/// 不猜内容、不猜重要性——那两件事猜错一次，用户就会永久关掉这个功能。
pub struct JunkItem {
    pub path: PathBuf,
    pub size: u64,
    /// 创建它的程序名（账本里的 actor 标签）
    pub creator: String,
    /// 最后一次被任何事件触及，距今多少天
    pub idle_days: u64,
    /// 创建时间距今多少天
    pub age_days: u64,
}

pub struct JunkReport {
    pub items: Vec<JunkItem>,
    pub total_bytes: u64,
    /// 账本里根本没有记录的文件数——它们不参与判断
    pub unrecorded: usize,
    pub scanned: usize,
    pub truncated: bool,
}

/// 谁建的、多久没碰、占多大。
///
/// `facts` 由调用方从账本聚合好传进来：(路径 → (创建者, 最后触及秒, 创建秒))。
/// 这里只负责扫描和排序，不读账本——扫描器不该知道账本的格式。
pub fn junk(
    roots: &[PathBuf],
    facts: &std::collections::HashMap<String, (String, i64, i64)>,
    min_idle_days: u64,
    min_bytes: u64,
    max_files: usize,
    now: i64,
) -> JunkReport {
    let mut items = Vec::new();
    let mut unrecorded = 0usize;

    let (scanned, truncated) = walk(roots, max_files, |p, md| {
        if md.len() < min_bytes {
            return;
        }
        let key = p.to_string_lossy().to_string();
        let Some((creator, last, created)) = facts.get(&key) else {
            unrecorded += 1;
            return;
        };
        let idle_days = ((now - last).max(0) / 86400) as u64;
        if idle_days < min_idle_days {
            return;
        }
        items.push(JunkItem {
            path: p.to_path_buf(),
            size: md.len(),
            creator: creator.clone(),
            idle_days,
            age_days: ((now - created).max(0) / 86400) as u64,
        });
    });

    items.sort_by(|a, b| b.size.cmp(&a.size));
    let total_bytes = items.iter().map(|i| i.size).sum();

    JunkReport {
        items,
        total_bytes,
        unrecorded,
        scanned,
        truncated,
    }
}

pub fn human_size(n: u64) -> String {
    const K: f64 = 1024.0;
    let f = n as f64;
    if f < K {
        format!("{n} B")
    } else if f < K * K {
        format!("{:.1} KB", f / K)
    } else if f < K * K * K {
        format!("{:.1} MB", f / (K * K))
    } else {
        format!("{:.1} GB", f / (K * K * K))
    }
}
