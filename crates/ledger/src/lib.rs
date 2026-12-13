//! 账本：只追加、每行带前一行哈希。
//!
//! 三条设计决定，都是为了"能被别人验"而不是"我们说自己对"：
//!
//! 1. **append-only + 哈希链。** 普通 SQLite 表谁都能 UPDATE，那不叫黑匣子。
//!    每行的哈希覆盖 `prev || 本行内容`，改任何一行都会让后面全对不上。
//! 2. **断链要能被发现，而不是被修好。** 校验只报告"第 N 行断了"，绝不自动修复——
//!    自动修复等于帮篡改者抹平痕迹。
//! 3. **丢事件记在自己头上。** 采集层报的 overflow 写成一条正经记录，
//!    看起来"内容少但完整"的账最危险。
//!
//! 第一版刻意没做的事（写在这里，不假装有）：
//! - 路径表去重：路径按原文存。省空间是优化项，等量上来再说。
//! - 加密：账本目前是明文。它记着你的密钥被谁碰过，这本身是最敏感的资产，
//!   加密与保留期是必须补的，但不能靠"第一版就有"来假装安全。

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use skyarchive::Observed;

/// 账本里的一行。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub seq: u64,
    /// 上一行的哈希；第一行是 64 个 0。
    pub prev: String,
    /// 本行哈希。
    pub hash: String,
    /// 负载。要么是真事件，要么是账本自己的一条自述（丢事件、开停）。
    pub body: Body,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Body {
    Event { event: Box<Observed> },
    /// 采集器自述：这段时间丢了 N 个事件。
    Lost { count: u64, reason: String },
    /// 采集器开停，属于证据链的处置记录。
    SessionStart { backend: String, roots: Vec<String> },
    SessionStop { events: u64, lost: u64 },
}

pub struct Ledger {
    path: PathBuf,
    seq: u64,
    last_hash: String,
}

pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

fn hash_of(prev: &str, body: &Body, seq: u64) -> String {
    // 用 serde_json 的确定性序列化（字段顺序由结构体声明固定）作为规范形式。
    // 注意：这不是通用的 canonical JSON，但对同一版本的程序是稳定的；
    // 跨版本校验要先把 body 升级路径定下来，见 README 的兼容性说明。
    let payload = serde_json::to_string(body).unwrap_or_default();
    let mut h = Sha256::new();
    h.update(prev.as_bytes());
    h.update(seq.to_le_bytes());
    h.update(payload.as_bytes());
    format!("{:x}", h.finalize())
}

impl Ledger {
    /// 打开或新建账本。已存在时接着最后一行写。
    pub fn open(path: impl AsRef<Path>) -> std::io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let (seq, last_hash) = if path.exists() {
            let (n, h, _) = verify(&path)?;
            (n, h)
        } else {
            (0, GENESIS.to_string())
        };
        Ok(Self {
            path,
            seq,
            last_hash,
        })
    }

    pub fn append(&mut self, body: Body) -> std::io::Result<String> {
        let seq = self.seq;
        let hash = hash_of(&self.last_hash, &body, seq);
        let rec = Record {
            seq,
            prev: self.last_hash.clone(),
            hash: hash.clone(),
            body,
        };
        let line = serde_json::to_string(&rec)?;
        let mut f = OpenOptions::new().create(true).append(true).open(&self.path)?;
        writeln!(f, "{line}")?;
        f.flush()?;
        // 只在这之后才推进游标：写失败时账本状态不变，不会出现"内存以为写了、盘上没有"。
        self.seq += 1;
        self.last_hash = hash.clone();
        Ok(hash)
    }

    pub fn event(&mut self, e: Observed) -> std::io::Result<String> {
        self.append(Body::Event {
            event: Box::new(e),
        })
    }

    pub fn len(&self) -> u64 {
        self.seq
    }

    pub fn is_empty(&self) -> bool {
        self.seq == 0
    }
}

/// 校验结果：行数、最后一行哈希、以及第一处断链（如果有）。
pub struct VerifyReport {
    pub lines: u64,
    pub last_hash: String,
    pub broken_at: Option<(u64, String)>,
}

/// 逐行校验哈希链。
///
/// 只报告，不修复。断链说明有人改过或删过——那是要给人看的事实，不是要清理的故障。
pub fn verify(path: impl AsRef<Path>) -> std::io::Result<(u64, String, Option<(u64, String)>)> {
    let report = verify_full(path)?;
    Ok((report.lines, report.last_hash, report.broken_at))
}

/// 打开一卷。`.zst` 结尾的透明解压，调用方不用关心它压没压。
///
/// 为什么读取端要懂压缩：旧卷压了之后，界面的历史查询、CLI 的 who/verify、
/// MCP 的 who_touched 全都要照样能读。让「压过的卷」在读取层消失，
/// 比在每个调用点各判一次更可靠——漏掉一处就是「半年前的记录查不到」。
fn open_volume(path: &Path) -> std::io::Result<Box<dyn std::io::BufRead>> {
    let f = File::open(path)?;
    if path.to_string_lossy().ends_with(".zst") {
        let dec = zstd::stream::read::Decoder::new(f)?;
        Ok(Box::new(BufReader::new(dec)))
    } else {
        Ok(Box::new(BufReader::new(f)))
    }
}

pub fn verify_full(path: impl AsRef<Path>) -> std::io::Result<VerifyReport> {
    let reader = open_volume(path.as_ref())?;
    let mut expect_seq = 0u64;
    let mut prev = GENESIS.to_string();
    let mut lines = 0u64;
    let mut broken = None;

    for (idx, line) in reader.lines().enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let rec: Record = match serde_json::from_str(&line) {
            Ok(r) => r,
            Err(e) => {
                broken = Some((idx as u64, format!("不是合法记录：{e}")));
                break;
            }
        };
        let want = hash_of(&prev, &rec.body, expect_seq);
        if rec.seq != expect_seq {
            broken = Some((idx as u64, format!("序号跳了：期望 {expect_seq}，实际 {}", rec.seq)));
            break;
        }
        if rec.prev != prev {
            broken = Some((idx as u64, "prev 哈希对不上上一行".into()));
            break;
        }
        if rec.hash != want {
            broken = Some((idx as u64, "本行哈希与内容不符（内容被改过）".into()));
            break;
        }
        prev = rec.hash;
        expect_seq += 1;
        lines += 1;
    }

    Ok(VerifyReport {
        lines,
        last_hash: prev,
        broken_at: broken,
    })
}

/// 读出全部记录（校验不做，调用方自行决定要不要先 verify）。
pub fn read_all(path: impl AsRef<Path>) -> std::io::Result<Vec<Record>> {
    let mut out = Vec::new();
    for line in open_volume(path.as_ref())?.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(rec) = serde_json::from_str::<Record>(&line) {
            out.push(rec);
        }
    }
    Ok(out)
}

/// 聚合键：程序 + 文件 + 动作。这是账本从"流水"变成"计数器"的地方。
///
/// 同一个程序对同一个文件在时间窗内的重复动作合并成一条带计数的记录。
/// 10 万次写同一份日志 → 一条记录 + 一个次数，人看的东西不变，体积差两个数量级。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AggKey {
    pub exe: String,
    pub path: String,
    pub action: String,
}

#[derive(Debug, Clone)]
pub struct AggRow {
    pub key: AggKey,
    pub count: u64,
    pub first_wall_ns: i64,
    pub last_wall_ns: i64,
    /// 出现过的会话（cgroup），用来回答"哪个 agent 干的"。
    pub sessions: Vec<String>,
    pub volume: u64,
    pub id: u64,
}

pub fn aggregate(records: &[Record]) -> Vec<AggRow> {
    use std::collections::HashMap;
    let mut m: HashMap<AggKey, AggRow> = HashMap::new();
    for r in records {
        let Body::Event { event } = &r.body else {
            continue;
        };
        let key = AggKey {
            exe: event
                .actor
                .exe
                .clone()
                .unwrap_or_else(|| "?".into()),
            path: event.path.clone().unwrap_or_else(|| "?".into()),
            action: format!("{:?}", event.action).to_lowercase(),
        };
        let e = m.entry(key.clone()).or_insert(AggRow {
            key,
            count: 0,
            first_wall_ns: event.at.wall_ns,
            last_wall_ns: event.at.wall_ns,
            sessions: Vec::new(),
            volume: event.key.volume,
            id: event.key.id,
        });
        e.count += 1;
        e.first_wall_ns = e.first_wall_ns.min(event.at.wall_ns);
        e.last_wall_ns = e.last_wall_ns.max(event.at.wall_ns);
        if let Some(cg) = &event.actor.cgroup {
            if !e.sessions.iter().any(|s| s == cg) {
                e.sessions.push(cg.clone());
            }
        }
    }
    let mut v: Vec<AggRow> = m.into_values().collect();
    // 改动优先，其次按次数。跟"读不是危险动作，改才是"同一个取向。
    v.sort_by(|a, b| {
        let am = !is_read(&a.key.action);
        let bm = !is_read(&b.key.action);
        bm.cmp(&am)
            .then(b.count.cmp(&a.count))
            .then(a.key.path.cmp(&b.key.path))
    });
    v
}

fn is_read(action: &str) -> bool {
    matches!(action, "open" | "read" | "mmap" | "sendfile")
}

/// 把一卷压成 `<卷>.zst`，**校验一致之后**才删原文件。
///
/// 顺序是刻意这样排的：
///   1. 压缩到 `.zst.tmp`（不碰原文件）
///   2. 把 tmp 解压回来算 sha256，和原文件比
///   3. 一致才原子改名成 `.zst`，然后删原文件
///
/// 任何一步失败都不删原文件——宁可多占一份空间，也不能因为压缩出错
/// 把唯一的一份历史弄没。这也正是「先验证再删」和「压完就删」的区别。
pub fn compress_volume(path: impl AsRef<Path>) -> std::io::Result<PathBuf> {
    let path = path.as_ref();
    if path.to_string_lossy().ends_with(".zst") {
        return Ok(path.to_path_buf());
    }
    let out = PathBuf::from(format!("{}.zst", path.display()));
    let tmp = PathBuf::from(format!("{}.zst.tmp", path.display()));

    let digest_of_file = |p: &Path| -> std::io::Result<[u8; 32]> {
        let mut f = File::open(p)?;
        let mut h = Sha256::new();
        std::io::copy(&mut f, &mut h)?;
        Ok(h.finalize().into())
    };

    let want = digest_of_file(path)?;

    // 压缩：流式，不把 400 MB 读进内存
    {
        let mut src = BufReader::new(File::open(path)?);
        let dst = File::create(&tmp)?;
        let mut enc = zstd::stream::write::Encoder::new(dst, 3)?;
        std::io::copy(&mut src, &mut enc)?;
        let mut dst = enc.finish()?;
        use std::io::Write;
        dst.flush()?;
        dst.sync_all()?;
    }

    // 比的是「解压回来之后」的摘要，不是压缩文件的摘要。
    // 第一版就在这里写错了：拿 .zst 的 sha 去和原文件比，永远不等，
    // 于是压缩永远失败、永远不删原文件——功能静默失效，而日志只说明失败。
    let got: [u8; 32] = {
        let mut dec = zstd::stream::read::Decoder::new(File::open(&tmp)?)?;
        let mut h = Sha256::new();
        std::io::copy(&mut dec, &mut h)?;
        h.finalize().into()
    };
    if got != want {
        let _ = std::fs::remove_file(&tmp);
        return Err(std::io::Error::other(
            "压缩后内容对不上原文件，已放弃（原文件未动）",
        ));
    }

    if out.exists() {
        // 已经压过一次了：原文件是重复的，删原文件
        std::fs::remove_file(path)?;
        let _ = std::fs::remove_file(&tmp);
        return Ok(out);
    }
    std::fs::rename(&tmp, &out)?;
    std::fs::remove_file(path)?;
    Ok(out)
}

/// 这一卷是不是已经压过了（`.zst` 结尾）。
pub fn is_compressed(path: impl AsRef<Path>) -> bool {
    path.as_ref().to_string_lossy().ends_with(".zst")
}

/// 一个卷对应的「日期标签」，用来判断是不是今天那卷。
/// 文件名形如 `ledger-2026-10-29.ndjson[.zst]`。
pub fn volume_day(path: impl AsRef<Path>) -> Option<String> {
    let name = path.as_ref().file_name()?.to_str()?;
    let rest = name.strip_prefix("ledger-")?;
    Some(rest.chars().take(10).collect())
}

#[cfg(test)]
mod volume_tests {
    use super::*;

    /// 压 → 解压 → 逐字节比。链哈希也要仍然验得过。
    ///
    /// 这条比「压缩成功」重要得多：压缩写错一个块，文件大小看着正常、
    /// 内容却变了，而那是唯一的一份历史。所以判据是「解压后跟原文件
    /// 完全一致 + 链还能验通」，不是「函数没报错」。
    #[test]
    fn compress_roundtrip_is_byte_identical() {
        let dir = std::env::temp_dir().join(format!("skyarc-zst-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let plain = dir.join("ledger-2026-01-01.ndjson");

        // 造一卷真账本（链是自洽的）
        let mut l = Ledger::open(&plain).unwrap();
        for i in 0..200u64 {
            let path = format!("/home/u/文件-{}.txt", i % 7);
            l.event(skyarchive::Observed {
                platform: skyarchive::Platform::Linux,
                at: skyarchive::Timestamp {
                    boot_id: Some("b".into()),
                    mono_ns: i,
                    wall_ns: 1_700_000_000_000_000_000 + i as i64,
                },
                actor: skyarchive::Actor {
                    pid: 1,
                    start_time: Some(1),
                    exe: Some("/usr/bin/vim".into()),
                    uid: Some(1000),
                    cgroup: None,
                },
                key: skyarchive::FileKey { volume: 1, id: i },
                path: Some(path),
                action: skyarchive::Action::Write,
                bytes: Some(i),
            })
            .unwrap();
        }
        drop(l);

        let before = std::fs::read(&plain).unwrap();
        let before_verify = verify_full(&plain).unwrap();
        assert_eq!(before_verify.broken_at, None, "造出来的账本本身要合法");

        let out = compress_volume(&plain).unwrap();
        assert!(out.exists(), "压缩产物不在");
        assert!(!plain.exists(), "原文件应当被删掉");
        assert!(is_compressed(&out));

        // 读回来的字节必须和原来一模一样
        use std::io::Read;
        let mut dec = Vec::new();
        zstd::stream::read::Decoder::new(std::fs::File::open(&out).unwrap())
            .unwrap()
            .read_to_end(&mut dec)
            .unwrap();
        assert_eq!(dec, before, "解压后的内容必须与原文件逐字节相同");

        // 读取层要能透明读压过的卷
        let after_verify = verify_full(&out).unwrap();
        assert_eq!(after_verify.lines, before_verify.lines);
        assert_eq!(after_verify.last_hash, before_verify.last_hash);
        assert_eq!(after_verify.broken_at, None);

        let recs = read_all(&out).unwrap();
        assert_eq!(recs.len() as u64, before_verify.lines);

        std::fs::remove_dir_all(&dir).ok();
    }

    /// 卷名的日期标签，用来判断「是不是今天那卷」。
    #[test]
    fn volume_day_reads_the_date() {
        assert_eq!(
            volume_day("/x/ledger-2026-10-29.ndjson").as_deref(),
            Some("2026-10-29")
        );
        assert_eq!(
            volume_day("/x/ledger-2026-10-29.ndjson.zst").as_deref(),
            Some("2026-10-29")
        );
        assert_eq!(volume_day("/x/scope"), None);
    }
}
