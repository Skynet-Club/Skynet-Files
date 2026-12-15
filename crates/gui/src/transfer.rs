//! 后台传输：把复制/移动挪到工作线程上。
//!
//! 之前是在界面线程里直接搬的。复制一个 4 GB 的文件，窗口就冻十几秒，
//! Windows 上会直接糊上一层「未响应」——用户唯一能得出的结论是「这软件卡死了」。
//!
//! 设计上只做三件必要的事，不引异步运行时（tokio 那套在这里是纯负担）：
//!
//! 1. **一个任务线程**，从 channel 收任务；多次用户操作自然排队。
//!    单个目录内部由 skyarchive-transfer 按 SKYARC_COPY_THREADS（默认 4）
//!    并发搬文件；单个大文件仍然只有一个 worker，不切片并行。
//! 2. **进度用一把锁共享**。worker 每搬一块（默认 4 MiB）写一次，界面每帧读一次。
//!    锁只在加一个数字时持有，不会被 IO 拖住。
//! 3. **取消用原子标志**，合作式：每块检查一次。取消时把写了半个的目标文件删掉，
//!    不留残骸在别人的目录里。
//!
//! 搬完之后把「真的动过的每一对 (原位置, 新位置)」交回来——撤销靠这张单子。
//! 这条没变，只是从同步返回变成了下一帧取。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::platform;
use crate::unique_path;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Copy,
    Move,
}

impl Kind {
    pub fn verb(self) -> &'static str {
        match self {
            Kind::Copy => "复制",
            Kind::Move => "移动",
        }
    }
}

/// 这次搬运是怎么发起的。用来说人话：拖过去是「迁移」，粘贴是「写入」。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Via {
    Drag,
    Paste,
}

pub struct Job {
    pub paths: Vec<PathBuf>,
    pub dest: PathBuf,
    /// 搬到哪一栏。进度就显示在那一栏的状态条上——文件正往那儿写。
    pub dest_pane: usize,
    pub kind: Kind,
    /// 快速 / 校验。默认快速，`SKYARC_VERIFY=1` 可切校验。
    pub mode: platform::CopyMode,
    pub via: Via,
}

/// 一次传输的进度。UI 读，worker 写。
#[derive(Default, Clone)]
pub struct Snapshot {
    pub active: bool,
    pub queued: usize,
    pub items_total: usize,
    pub items_done: usize,
    pub cur_name: String,
    pub bytes_total: u64,
    pub bytes_done: u64,
    pub speed: f64,
    /// 正在写盘还是正在核对
    pub phase: platform::Phase,
    /// 校验阶段已经读了这么多字节（和 bytes_done 分开算，
    /// 否则「写入 4 GB + 校验 4 GB」会让百分比冲到 200%）
    pub verify_done: u64,
    pub dest_pane: usize,
    pub via: Option<Via>,
    pub started: Option<Instant>,
}

/// 搬完的结果。
pub struct Outcome {
    pub kind: Kind,
    pub moved: Vec<(PathBuf, PathBuf)>,
    pub problems: Vec<String>,
    pub cancelled: bool,
    /// 至少有一个问题是权限拒绝。用来决定要不要提醒“以管理员身份重启”。
    pub permission_denied: bool,
}

fn is_permission_problem(msg: &str) -> bool {
    msg.contains("拒绝访问")
        || msg.contains("os error 5")
        || msg.contains("Access is denied")
        || msg.contains("Permission denied")
}

struct Shared {
    snap: Snapshot,
    outcome: Option<Outcome>,
    cancel: Arc<AtomicBool>,
}

pub struct Tx {
    shared: Arc<Mutex<Shared>>,
    tx: Sender<Job>,
}

impl Tx {
    pub fn new() -> Self {
        let shared = Arc::new(Mutex::new(Shared {
            snap: Snapshot::default(),
            outcome: None,
            cancel: Arc::new(AtomicBool::new(false)),
        }));
        let (tx, rx) = channel::<Job>();

        let s = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("skyarc-transfer".into())
            .spawn(move || worker(rx, s))
            .expect("起不了传输线程");

        Self { shared, tx }
    }

    /// 交一个任务。正在跑的时候它就排在后面。
    pub fn submit(&self, job: Job) {
        if let Ok(mut g) = self.shared.lock() {
            g.snap.queued += 1;
        }
        let _ = self.tx.send(job);
    }

    pub fn cancel(&self) {
        if let Ok(g) = self.shared.lock() {
            g.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        self.shared
            .lock()
            .map(|g| g.snap.clone())
            .unwrap_or_default()
    }

    /// 取走已完成的结果（只给一次）。
    pub fn take_outcome(&self) -> Option<Outcome> {
        self.shared.lock().ok().and_then(|mut g| g.outcome.take())
    }
}

/// 搬一串路径。同步执行——工作线程和单元测试跑的是同一段代码。
///
/// 分成两份（一份「生产的异步版」一份「测试的同步版」）是这类重构最容易出的错：
/// 两边慢慢长歪，测试一直绿，而真实操作走的是另一条路。
///
/// 返回（真的动过的配对表, 问题描述, 是否被取消）。
pub fn run_job(
    paths: &[PathBuf],
    dest: &Path,
    kind: Kind,
    via: Via,
    mode: platform::CopyMode,
    phase: &(dyn Fn(platform::Phase) + Sync),
    progress: &(dyn Fn(u64) + Sync),
    verify_progress: &(dyn Fn(u64) + Sync),
    cancel: &AtomicBool,
    on_item: impl FnMut(usize, &str) + Send,
) -> (Vec<(PathBuf, PathBuf)>, Vec<String>, bool) {
    // 先把「真正要处理的项 + 最终目标名」定下来。
    // 同名不覆盖的检查必须在并发之前做，否则两个 worker 会抢同一个名字。
    let mut jobs: Vec<(usize, PathBuf, PathBuf, String)> = Vec::new();
    for (i, src) in paths.iter().enumerate() {
        // 拖回原目录、以及「剪切」后粘回原目录：跳过（等于没动）。
        // 但「复制」后粘在原目录要生成副本——资源管理器就是这么做的。
        if src.parent() == Some(dest) && (kind == Kind::Move || matches!(via, Via::Drag)) {
            continue;
        }
        let Some(name) = src.file_name().map(|s| s.to_os_string()) else {
            continue;
        };
        let name_str = name.to_string_lossy().into_owned();
        let mut target = dest.join(&name);
        if target.exists() {
            target = unique_path(&target);
        }
        jobs.push((i, src.clone(), target, name_str));
    }
    if jobs.is_empty() {
        return (Vec::new(), Vec::new(), false);
    }

    let all_files = jobs.iter().all(|(_, src, _, _)| {
        std::fs::symlink_metadata(src)
            .map(|m| m.is_file())
            .unwrap_or(false)
    });

    let on_item = Mutex::new(on_item);
    if all_files && jobs.len() > 1 {
        return run_parallel(
            &jobs,
            kind,
            mode,
            phase,
            progress,
            verify_progress,
            cancel,
            &on_item,
        );
    }

    let mut moved = Vec::new();
    let mut problems = Vec::new();
    let mut cancelled = false;
    for (i, src, target, name_str) in jobs {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        if let Ok(mut f) = on_item.lock() {
            f(i, &name_str);
        }
        match copy_one(&src, &target, kind, mode, phase, progress, verify_progress, cancel) {
            Ok(()) => moved.push((src, target)),
            Err(e) => {
                if e.kind() == std::io::ErrorKind::Interrupted {
                    cancelled = true;
                    break;
                }
                problems.push(format!("{} → {}：{e}", src.display(), target.display()));
            }
        }
    }
    (moved, problems, cancelled)
}

#[allow(clippy::too_many_arguments)]
fn run_parallel<F>(
    jobs: &[(usize, PathBuf, PathBuf, String)],
    kind: Kind,
    mode: platform::CopyMode,
    phase: &(dyn Fn(platform::Phase) + Sync),
    progress: &(dyn Fn(u64) + Sync),
    verify_progress: &(dyn Fn(u64) + Sync),
    cancel: &AtomicBool,
    on_item: &Mutex<F>,
) -> (Vec<(PathBuf, PathBuf)>, Vec<String>, bool)
where
    F: FnMut(usize, &str) + Send,
{
    use std::collections::VecDeque;
    use std::sync::atomic::AtomicUsize;

    let queue = Mutex::new((0..jobs.len()).collect::<VecDeque<usize>>());
    let ok: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    let errs: Mutex<Vec<(usize, String)>> = Mutex::new(Vec::new());
    let done = AtomicUsize::new(0);

    let env_threads = std::env::var("SKYARC_COPY_THREADS")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    let wanted = if env_threads == 0 {
        platform::auto_parallelism(
            jobs.first()
                .and_then(|(_, _, dst, _)| dst.parent())
                .unwrap_or_else(|| std::path::Path::new(".")),
        )
    } else {
        env_threads
    };
    let threads = wanted.max(1).min(jobs.len());

    std::thread::scope(|scope| {
        for _ in 0..threads {
            let _ = scope.spawn(|| loop {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let idx = {
                    let Ok(mut q) = queue.lock() else { break };
                    q.pop_front()
                };
                let Some(idx) = idx else { break };
                let (_, src, target, name) = &jobs[idx];

                let n = done.fetch_add(1, Ordering::Relaxed);
                if let Ok(mut f) = on_item.lock() {
                    f(n, name);
                }

                match copy_one(
                    src,
                    target,
                    kind,
                    mode,
                    phase,
                    progress,
                    verify_progress,
                    cancel,
                ) {
                    Ok(()) => {
                        if let Ok(mut v) = ok.lock() {
                            v.push(idx);
                        }
                    }
                    Err(e) => {
                        if e.kind() == std::io::ErrorKind::Interrupted {
                            cancel.store(true, Ordering::Relaxed);
                            break;
                        }
                        if let Ok(mut v) = errs.lock() {
                            v.push((idx, format!("{name}：{e}")));
                        }
                    }
                }
            });
        }
    });

    let cancelled = cancel.load(Ordering::Relaxed);
    let mut done_idx = ok.into_inner().unwrap_or_default();
    done_idx.sort_unstable();
    let moved = done_idx
        .into_iter()
        .map(|i| (jobs[i].1.clone(), jobs[i].2.clone()))
        .collect();
    let mut errors = errs.into_inner().unwrap_or_default();
    errors.sort_by_key(|(i, _)| *i);
    let problems = errors.into_iter().map(|(_, e)| e).collect();
    (moved, problems, cancelled)
}

#[allow(clippy::too_many_arguments)]
fn copy_one(
    src: &Path,
    target: &Path,
    kind: Kind,
    mode: platform::CopyMode,
    phase: &(dyn Fn(platform::Phase) + Sync),
    progress: &(dyn Fn(u64) + Sync),
    verify_progress: &(dyn Fn(u64) + Sync),
    cancel: &AtomicBool,
) -> std::io::Result<()> {
    match kind {
        Kind::Copy => {
            platform::copy_path_paced(src, target, mode, phase, progress, verify_progress, cancel)
        }
        Kind::Move => move_paced(src, target, mode, phase, progress, verify_progress, cancel),
    }
}
/// 统计一个文件或整棵目录的字节数（不计符号链接）。
/// 进度条需要分母；文件夹不给分母就只能一直 0%。
#[cfg(windows)]
fn is_reparse_point(md: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse_point(_md: &std::fs::Metadata) -> bool {
    false
}

fn path_bytes(p: &Path) -> u64 {
    path_bytes_at(p, 0)
}

fn path_bytes_at(p: &Path, depth: u32) -> u64 {
    if depth > 64 {
        return 0;
    }
    let Ok(md) = std::fs::symlink_metadata(p) else {
        return 0;
    };
    if md.file_type().is_symlink() || is_reparse_point(&md) {
        return 0;
    }
    if md.is_file() {
        return md.len();
    }
    if md.is_dir() {
        let mut total = 0u64;
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                total = total.saturating_add(path_bytes_at(&e.path(), depth + 1));
            }
        }
        return total;
    }
    0
}

fn worker(rx: Receiver<Job>, shared: Arc<Mutex<Shared>>) {
    while let Ok(job) = rx.recv() {
        let kind = job.kind;
        let cancel = shared
            .lock()
            .map(|g| Arc::clone(&g.cancel))
            .unwrap_or_else(|_| Arc::new(AtomicBool::new(false)));
        cancel.store(false, Ordering::Relaxed);

        // 得把目录里的文件也算进总量：否则拖一个文件夹进来时
        // bytes_total = 0，进度条只能看 items_done，而 items_total = 1，
        // 于是一直 0%，直到整个文件夹搬完才跳到 100%。
        let mut bytes_total = 0u64;
        for p in &job.paths {
            bytes_total += path_bytes(p);
        }

        if let Ok(mut g) = shared.lock() {
            g.snap = Snapshot {
                active: true,
                queued: g.snap.queued.saturating_sub(1),
                items_total: job.paths.len(),
                items_done: 0,
                cur_name: String::new(),
                bytes_total,
                bytes_done: 0,
                speed: 0.0,
                phase: platform::Phase::Writing,
                verify_done: 0,
                dest_pane: job.dest_pane,
                via: Some(job.via),
                started: Some(Instant::now()),
            };
            g.outcome = None;
        }

        let sh = Arc::clone(&shared);
        let cb = move |n: u64| {
            if let Ok(mut g) = sh.lock() {
                g.snap.bytes_done += n;
                if let Some(t0) = g.snap.started {
                    let dt = t0.elapsed().as_secs_f64();
                    if dt > 0.15 {
                        g.snap.speed = g.snap.bytes_done as f64 / dt;
                    }
                }
            }
        };
        // 阶段切换：进入校验时把 verify_done 清零，否则两条进度会串
        let sh_p = Arc::clone(&shared);
        let phase_cb = move |p: platform::Phase| {
            if let Ok(mut g) = sh_p.lock() {
                if p == platform::Phase::Verifying && g.snap.phase == platform::Phase::Writing {
                    g.snap.verify_done = 0;
                }
                g.snap.phase = p;
            }
        };
        let sh_v = Arc::clone(&shared);
        let verify_cb = move |n: u64| {
            if let Ok(mut g) = sh_v.lock() {
                g.snap.verify_done += n;
            }
        };
        let sh2 = Arc::clone(&shared);
        let (moved, problems, cancelled) = run_job(
            &job.paths,
            &job.dest,
            kind,
            job.via,
            job.mode,
            &phase_cb,
            &cb,
            &verify_cb,
            &cancel,
            |i, name| {
                if let Ok(mut g) = sh2.lock() {
                    g.snap.items_done = i;
                    g.snap.cur_name = name.to_string();
                    // 换文件时回到「写入」阶段
                    g.snap.phase = platform::Phase::Writing;
                    g.snap.verify_done = 0;
                }
            },
        );

        if std::env::var("SKYARC_DEBUG_TX").is_ok() {
            eprintln!(
                "[tx] {:?} 完成：搬成 {} 个，问题 {} 个，取消 {}",
                kind,
                moved.len(),
                problems.len(),
                cancelled
            );
            for p in &problems {
                eprintln!("[tx]   失败：{p}");
            }
        }

        if let Ok(mut g) = shared.lock() {
            g.snap.items_done = if cancelled { g.snap.items_done } else { job.paths.len() };
            g.snap.active = false;
            g.snap.cur_name.clear();
            let permission_denied = problems.iter().any(|p| is_permission_problem(p));
            g.outcome = Some(Outcome {
                kind,
                moved,
                problems,
                cancelled,
                permission_denied,
            });
        }
    }
}

/// 移动。同一卷上就是改名（瞬间完成，不报进度）；跨卷退回复制 + 删除，
/// 这时才有进度可报——而且必须报，跨卷搬 4 GB 是真正会卡的那种。
fn move_paced(
    src: &Path,
    dst: &Path,
    mode: platform::CopyMode,
    phase: &(dyn Fn(platform::Phase) + Sync),
    progress: &(dyn Fn(u64) + Sync),
    verify_progress: &(dyn Fn(u64) + Sync),
    cancel: &AtomicBool,
) -> std::io::Result<()> {
    match std::fs::rename(src, dst) {
        Ok(()) => {
            if let Ok(md) = std::fs::metadata(dst) {
                progress(md.len());
            }
            Ok(())
        }
        Err(_) => {
            // 跨卷：「复制 + 删源」如果不加保护，第 80% 断电就会两头都不是东西。
            //
            // 所以先写到 `xxx.part`，复制内部已经校验通过，再原子改名成正式名，
            // 最后才删源。任何一步失败，源文件都完好无损——用户最多多出一个
            // .part 残片，而不是丢一个文件。
            let tmp = part_path(dst);
            let _ = std::fs::remove_file(&tmp);
            platform::copy_path_paced(src, &tmp, mode, phase, progress, verify_progress, cancel)?;
            if let Err(e) = std::fs::rename(&tmp, dst) {
                let _ = std::fs::remove_file(&tmp);
                return Err(e);
            }
            platform::remove_path(src)
        }
    }
}

/// 跨卷搬运时的临时文件名。
///
/// 带 pid 是为了两个进程同时搬同一个目标时不会互相踩。
fn part_path(dst: &Path) -> PathBuf {
    let mut s = dst.as_os_str().to_os_string();
    s.push(format!(".part-{}", std::process::id()));
    PathBuf::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::AtomicU64;

    fn tmpdir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("skyarc-xfer-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[cfg(windows)]
    #[test]
    fn path_bytes_skips_junctions() {
        let d = tmpdir("junction-bytes");
        let target = d.join("target");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("a.bin"), vec![0u8; 100]).unwrap();
        let link = d.join("loop");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .status();
        if !status.map(|s| s.success()).unwrap_or(false) {
            // 没权限建 junction 就跳过这条环境相关用例。
            let _ = std::fs::remove_dir_all(&d);
            return;
        }
        assert_eq!(path_bytes(&d), 100, "junction must be skipped, target counted once");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn permission_problem_matches_common_messages() {
        assert!(is_permission_problem("E:\\a → D:\\a：拒绝访问 (os error 5)"));
        assert!(is_permission_problem("Access is denied. (os error 5)"));
        assert!(is_permission_problem("Permission denied (os error 13)"));
        assert!(!is_permission_problem("file not found"));
    }

    #[test]
    fn directory_total_bytes_counts_nested_files() {
        let d = tmpdir("path-bytes");
        let sub = d.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(d.join("a.bin"), vec![0u8; 100]).unwrap();
        std::fs::write(sub.join("b.bin"), vec![0u8; 200]).unwrap();
        std::fs::write(sub.join("c.bin"), vec![0u8; 300]).unwrap();
        assert_eq!(path_bytes(&d), 600, "directory bytes must include nested files");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 大文件走的是分块那条路（不是 fs::copy），内容必须一字节不差。
    ///
    /// 这条比截图重要：分块复制写错一个偏移，文件大小对、内容错，
    /// 而截图里看不出来。
    #[test]
    fn big_file_copies_byte_for_byte_and_reports_progress() {
        let base = tmpdir("big");
        let src_dir = base.join("a");
        let dst_dir = base.join("b");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::create_dir_all(&dst_dir).unwrap();

        // 比 PACED_ABOVE 大，保证走分块分支；内容带可校验的模式
        let n = (crate::platform::PACED_ABOVE + 3 * (1 << 20)) as usize;
        let mut f = std::fs::File::create(src_dir.join("big.bin")).unwrap();
        let mut want = Vec::with_capacity(n);
        for i in 0..n {
            let b = ((i * 31 + 7) % 251) as u8;
            want.push(b);
        }
        f.write_all(&want).unwrap();
        f.sync_all().unwrap();
        drop(f);

        let seen = Arc::new(AtomicU64::new(0));
        let s2 = Arc::clone(&seen);
        let cancel = AtomicBool::new(false);
        let (moved, problems, cancelled) = run_job(
            &[src_dir.join("big.bin")],
            &dst_dir,
            Kind::Copy,
            Via::Drag,
            platform::CopyMode::Fast,
            &|_| {},
            &|n| {
                s2.fetch_add(n, Ordering::Relaxed);
            },
            &|_| {},
            &cancel,
            |_, _| {},
        );
        assert!(problems.is_empty(), "{problems:?}");
        assert!(!cancelled);
        assert_eq!(moved.len(), 1);

        let got = std::fs::read(dst_dir.join("big.bin")).unwrap();
        assert_eq!(got.len(), want.len(), "大小不对");
        assert_eq!(got, want, "内容不一致（分块复制写错了）");
        // 进度必须报满：报的字节数 == 文件大小
        assert_eq!(
            seen.load(Ordering::Relaxed),
            want.len() as u64,
            "进度没报满，界面上的百分比会永远停在半路"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 取消必须真的停下，而且**不留半个文件**在目标目录里。
    #[test]
    fn cancel_leaves_no_half_file() {
        let base = tmpdir("cancel");
        let src_dir = base.join("a");
        let dst_dir = base.join("b");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::create_dir_all(&dst_dir).unwrap();

        let n = (crate::platform::PACED_ABOVE * 3) as usize;
        std::fs::write(src_dir.join("huge.bin"), vec![7u8; n]).unwrap();

        let cancel = AtomicBool::new(true); // 一开始就是取消状态
        let (moved, _problems, cancelled) = run_job(
            &[src_dir.join("huge.bin")],
            &dst_dir,
            Kind::Copy,
            Via::Drag,
            platform::CopyMode::Fast,
            &|_| {},
            &|_| {},
            &|_| {},
            &cancel,
            |_, _| {},
        );
        assert!(cancelled, "标志是关的，应该立刻取消");
        assert!(moved.is_empty());
        assert!(
            !dst_dir.join("huge.bin").exists(),
            "取消之后目标目录里留了半个文件"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 同名不覆盖：目标已有同名文件时另起一个「副本」。
    #[test]
    fn never_overwrites_when_name_taken() {
        let base = tmpdir("overwrite");
        let a = base.join("a");
        let b = base.join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("x.txt"), b"new").unwrap();
        std::fs::write(b.join("x.txt"), b"old").unwrap();

        let cancel = AtomicBool::new(false);
        let (moved, problems, _) = run_job(
            &[a.join("x.txt")],
            &b,
            Kind::Copy,
            Via::Drag,
            platform::CopyMode::Fast,
            &|_| {},
            &|_| {},
            &|_| {},
            &cancel,
            |_, _| {},
        );
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(moved.len(), 1);
        assert_eq!(std::fs::read(b.join("x.txt")).unwrap(), b"old", "原文被覆盖了");
        assert_eq!(
            std::fs::read(&moved[0].1).unwrap(),
            b"new",
            "副本内容不对"
        );
        assert_ne!(moved[0].1, b.join("x.txt"), "不该写到原名上");

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 搬完的字节和源逐字节相同——这是「可信」的最基本一条。
    ///
    /// 用平台层的 hash_file 两边各算一遍对比：不是看「函数返回 Ok」，
    /// 而是看「磁盘上那两份东西是不是同一份」。
    #[test]
    fn copied_bytes_hash_equal_to_source() {
        let base = tmpdir("hash");
        let a = base.join("a");
        let b = base.join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();

        // 一个走小文件路径、一个走分块路径
        std::fs::write(a.join("small.txt"), b"hello world").unwrap();
        let big = (crate::platform::PACED_ABOVE + 1024) as usize;
        std::fs::write(a.join("big.bin"), vec![3u8; big]).unwrap();

        let cancel = AtomicBool::new(false);
        let (moved, problems, _) = run_job(
            &[a.join("small.txt"), a.join("big.bin")],
            &b,
            Kind::Copy,
            Via::Drag,
            platform::CopyMode::Fast,
            &|_| {},
            &|_| {},
            &|_| {},
            &cancel,
            |_, _| {},
        );
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(moved.len(), 2);

        for (from, to) in &moved {
            let (h1, n1) = platform::hash_file(from, &cancel, &|_| {}).unwrap();
            let (h2, n2) = platform::hash_file(to, &cancel, &|_| {}).unwrap();
            assert_eq!(n1, n2, "{} 大小不一致", from.display());
            assert_eq!(h1, h2, "{} 内容不一致", from.display());
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 写入失败时不能留半个文件在目标目录里。
    ///
    /// 用只读目录造一个必然失败的写：这是真实场景（权限不足、U 盘只读）。
    #[test]
    fn failed_write_leaves_nothing_behind() {
        let base = tmpdir("readonly");
        let a = base.join("a");
        let b = base.join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("x.txt"), b"data").unwrap();

        // 目标目录设成只读
        let mut perm = std::fs::metadata(&b).unwrap().permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            perm.set_mode(0o555);
        }
        #[cfg(not(unix))]
        perm.set_readonly(true);
        std::fs::set_permissions(&b, perm).unwrap();

        let cancel = AtomicBool::new(false);
        let (moved, problems, _) = run_job(
            &[a.join("x.txt")],
            &b,
            Kind::Copy,
            Via::Drag,
            platform::CopyMode::Fast,
            &|_| {},
            &|_| {},
            &|_| {},
            &cancel,
            |_, _| {},
        );

        // 恢复权限，才能删掉这个临时目录
        let mut perm2 = std::fs::metadata(&b).unwrap().permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            perm2.set_mode(0o755);
        }
        #[cfg(not(unix))]
        perm2.set_readonly(false);
        std::fs::set_permissions(&b, perm2).unwrap();

        // 以 root 跑测试时只读目录挡不住写入，那种情况下这条断言不成立
        if !moved.is_empty() {
            eprintln!("跳过：当前用户能写只读目录（大概在以 root 跑）");
            let _ = std::fs::remove_dir_all(&base);
            return;
        }
        assert!(!problems.is_empty(), "写不进去必须报错");
        assert!(!b.join("x.txt").exists(), "失败了却留下了文件");

        let _ = std::fs::remove_dir_all(&base);
    }
}
