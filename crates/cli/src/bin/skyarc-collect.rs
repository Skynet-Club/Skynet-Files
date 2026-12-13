//! `skyarc-collect` —— 采集守护。
//!
//! 跑 root（fanotify 要 CAP_SYS_ADMIN）。两种模式：
//!
//!   常驻（默认）  一直跑，收到 SIGTERM / Ctrl-C 才停。这是正常形态。
//!   定时          `--seconds N` 只在 N 秒内采，给自检脚本用。
//!
//! 用法：
//!     sudo skyarc-collect <挂载点> [--ledger <目录>] [--paths a:b:c] [--seconds N] [--open]
//!
//! ## 为什么必须给挂载点
//!
//! FAN_MARK_MOUNT 只对整个挂载点生效。给一个普通目录会只盯住它自身、
//! 不含子文件——那正是「看起来在采集、其实什么都没收到」的经典陷阱。
//!
//! ## 为什么要路径白名单
//!
//! 盯着 `/` 会把系统噪音全记下来（库、缓存、字体，每秒几百条）。
//! 挂载点绕不开，就在**过滤器**这一层挡：不在白名单里的直接丢。
//! 这不是优化，是能不能常驻的差别——全盘记一天几百 MB，一周撑爆。
//!
//! ## 为什么按天分卷
//!
//! 单个文件长到 1 GB 时，`Ledger::open` 要先验完整条链才肯追加，启动越来越慢。
//! 按天一个文件，每个文件是一条独立的链：打开快、删一天就是删一整条链、
//! 不伤别的天。
//!
//! ## 为什么账本在这里写，而不是 `collect | 另一个进程` 接力
//!
//! 账本是带哈希链的 append-only 文件，中间断一次，链就断在那一环，
//! 而「链为什么断」事后分不清是采集中断还是文件被动过。
//! 一个进程读完就写，语义干净。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// 去重窗口：同一个进程、同一个文件、同一个动作，这么多秒内只记第一次。
///
/// 为什么必须做：实测 9300 条记录里，`.hermes/.env` 被同一个进程打开了 1701 次，
/// `hermes` 二进制被打开 995 次。一个进程在一分钟内反复 open 同一个文件，
/// 对「谁碰过它」这个问题没有任何新增信息，只是把账本撑大、把真正的事淹掉。
///
/// 代价说清楚：账本不再逐次记录「读了几次」，只记「这段时间里 X 读过 Y」。
/// 要精确次数就调大窗口或关掉去重（`SKYARC_NO_DEDUP=1`）。
const DEDUP_WINDOW_SECS: u64 = 60;

/// 去重键：进程身份 + 路径 + 动作。带 start_time 而不是只用 pid——
/// pid 会被回收，只按 pid 去重会把两个不同进程当成同一个。
/// action 用字符串而不是 `Action`：那个枚举没有派生 Hash。
type DedupKey = (u32, u64, String, &'static str);

struct Dedup {
    seen: std::collections::HashMap<DedupKey, Instant>,
    enabled: bool,
}

impl Dedup {
    fn new() -> Self {
        Self {
            seen: std::collections::HashMap::new(),
            enabled: std::env::var("SKYARC_NO_DEDUP").is_err(),
        }
    }

    /// 这一条该不该写进账本。
    fn keep(&mut self, e: &skyarchive::Observed) -> bool {
        if !self.enabled {
            return true;
        }
        let Some(path) = e.path.clone() else {
            // 拿不到路径的事件一律保留：那是「有东西被动了但说不清是什么」，
            // 恰恰是最该留下的一类。
            return true;
        };
        // 写事件不去重：改一次文件就是一次改动，次数有意义（「改了 5 次」）。
        // 只去重 open —— 那是同一进程反复打开同一文件刷出来的。
        if !matches!(e.action, skyarchive::Action::Open | skyarchive::Action::Read) {
            return true;
        }
        let act = match e.action {
            skyarchive::Action::Open => "open",
            _ => "read",
        };
        let key: DedupKey = (
            e.actor.pid,
            e.actor.start_time.unwrap_or(0),
            path,
            act,
        );
        let now = Instant::now();
        let window = Duration::from_secs(DEDUP_WINDOW_SECS);
        match self.seen.get(&key) {
            Some(t) if now.duration_since(*t) < window => false,
            _ => {
                self.seen.insert(key, now);
                true
            }
        }
    }

    /// 定期清掉过期的键，防止表无限长。
    fn sweep(&mut self) {
        let window = Duration::from_secs(DEDUP_WINDOW_SECS * 2);
        let now = Instant::now();
        self.seen.retain(|_, t| now.duration_since(*t) < window);
    }
}

/// SIGTERM / SIGINT 收到后置真，主循环下一轮就退。
/// 常驻进程被 `systemctl stop` 杀的时候要走干净收尾，不能硬断。
static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_sig: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

fn usage() {
    eprintln!(
        "用法：sudo skyarc-collect <挂载点> [选项]\n\
         \n\
         选项：\n\
           --ledger <目录>   账本目录（按天分卷 ledger-YYYY-MM-DD.ndjson）\n\
           --paths a:b:c     只记这些前缀下的路径（默认整个主目录）\n\
           --seconds N       只采 N 秒（自检用）；不给就一直跑\n\
           --open            连「打开/读取」也记（量大约 10 倍，默认只记写入）\n\
         \n\
         例：sudo skyarc-collect / --ledger /home/me/.local/share/skynet-archive \\\n\
               --paths /home/me/文档:/home/me/项目"
    );
}

/// 今天这卷账本叫什么。
fn daily_ledger(dir: &Path, day: &str) -> PathBuf {
    dir.join(format!("ledger-{day}.ndjson"))
}

/// 当前本地日期 YYYY-MM-DD，用来分卷。
///
/// 走 skyarchive::time，不要在这里直接调 libc——`localtime_r` 在 Windows 上
/// 根本不存在（那边叫 `localtime_s`，参数顺序还反着），
/// 交叉编译时是链接错误，本机永远发现不了。
fn today() -> String {
    skyarchive::time::now().ymd()
}

/// 路径里任意一级叫这些名字，就不是「用户的文件」。
///
/// 按**组件**比，不用字符串包含：`my-target-notes.txt` 不该被误杀。
fn has_noise_component(p: &Path) -> bool {
    const NOISE: &[&str] = &[
        "target",        // cargo
        "node_modules",  // npm
        ".git",          // git 对象库
        "__pycache__",   // python
        ".cache",
        ".venv",
        "venv",
        "dist",          // 前端构建产物
        "build",         // cmake / gradle
    ];
    p.components().any(|c| match c {
        std::path::Component::Normal(s) => s
            .to_str()
            .map(|s| NOISE.contains(&s))
            .unwrap_or(false),
        _ => false,
    })
}

/// 把「不是今天」的卷压成 `.zst`。今天那卷还在写，不能动。
///
/// 两个时机都调它：启动时（补上半夜关机漏掉的那次翻滚）、换卷时。
/// 压完校验一致才删原文件——见 `Ledger::compress_volume` 的注释。
fn compress_old_volumes(dir: &Path, today_str: &str) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        // 只处理还没压的明文卷
        if !name.starts_with("ledger-") || !name.ends_with(".ndjson") {
            continue;
        }
        if skyarchive_ledger::volume_day(&p).as_deref() == Some(today_str) {
            continue;
        }
        // 大小要在压缩**之前**取。第一版在压完之后才去读原文件，
        // 那时它已经被删了，metadata 失败 → 日志写成「0.0 MB → 42.6 MB」，
        // 看上去像压缩把文件变大了。日志说假话比没日志更坏。
        let before = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        match skyarchive_ledger::compress_volume(&p) {
            Ok(out) => {
                let after = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
                eprintln!(
                    "压缩旧卷：{} → {}（{:.1} MB → {:.1} MB）",
                    name,
                    out.file_name().and_then(|n| n.to_str()).unwrap_or("?"),
                    before as f64 / 1048576.0,
                    after as f64 / 1048576.0
                );
            }
            Err(err) => eprintln!("压缩失败（原文件保留）：{name}：{err}"),
        }
    }
}

/// SQLite 的伴生文件：`库名.db-wal` / `-shm` / `-journal`。
///
/// 为什么必须排除：这三个是 SQLite 的内存映射伴生文件，一个正在被写的库
/// 每秒能让它们变几十次。实测一天里 39% 的记录是它们——而它们的
/// 「内容变化」不表达任何「有人改了我的文件」，没人会去查一个 -wal 的历史。
///
/// 判据要够精确，不能只看 `-wal` 结尾：用户完全可能有个文件叫 `笔记-wal`。
/// 所以要求分隔符前面是数据库后缀（`.db` / `.sqlite` / `.sqlite3`），
/// 这正是 SQLite 的命名规则（伴生文件名 = 库文件名 + `-wal`）。
fn is_sqlite_sidecar(p: &Path) -> bool {
    let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    for suffix in ["-wal", "-shm", "-journal"] {
        if let Some(base) = name.strip_suffix(suffix) {
            if base.ends_with(".db") || base.ends_with(".sqlite") || base.ends_with(".sqlite3") {
                return true;
            }
        }
    }
    false
}

fn main() -> std::process::ExitCode {
    let mut args = std::env::args().skip(1);
    let mut root: Option<PathBuf> = None;
    let mut seconds: Option<u64> = None;
    let mut ledger_dir: Option<PathBuf> = None;
    let mut prefixes: Vec<PathBuf> = Vec::new();
    let mut excludes: Vec<PathBuf> = Vec::new();
    let mut record_open = false;

    while let Some(a) = args.next() {
        match a.as_str() {
            "--seconds" => seconds = args.next().and_then(|s| s.parse().ok()),
            "--ledger" => match args.next() {
                Some(p) => ledger_dir = Some(PathBuf::from(p)),
                None => {
                    eprintln!("--ledger 后面要给一个目录");
                    return std::process::ExitCode::from(2);
                }
            },
            "--paths" => match args.next() {
                Some(s) => {
                    prefixes = s
                        .split(':')
                        .map(str::trim)
                        .filter(|x| !x.is_empty())
                        .map(PathBuf::from)
                        .collect();
                }
                None => {
                    eprintln!("--paths 后面要给冒号分隔的路径");
                    return std::process::ExitCode::from(2);
                }
            },
            "--open" => record_open = true,
            "-h" | "--help" => {
                usage();
                return std::process::ExitCode::SUCCESS;
            }
            other => root = Some(PathBuf::from(other)),
        }
    }

    let Some(root) = root else {
        usage();
        return std::process::ExitCode::from(2);
    };

    // systemctl stop / Ctrl-C 都要能干净退出
    unsafe {
        // 先转成裸指针再转 sighandler_t：直接把函数项 cast 成整数是不安全的
        // （函数项不是地址），编译器会拒
        let h = on_signal as extern "C" fn(libc::c_int) as *const () as libc::sighandler_t;
        libc::signal(libc::SIGTERM, h);
        libc::signal(libc::SIGINT, h);
    }

    let ledger_dir = ledger_dir.unwrap_or_else(|| PathBuf::from("/var/lib/skynet-archive"));

    // 白名单来源，优先级从高到低：
    //   1. 命令行 --paths（临时调试用）
    //   2. 账本目录里的 scope 文件（界面能改的就是这个）
    //   3. 主目录
    //
    // 走文件而不是每次重启改 systemd 单元：改单元要 daemon-reload、
    // 要碰 /etc 一样的东西，而「记哪些目录」是日常会改的偏好，不是部署配置。
    if prefixes.is_empty() {
        let scope = ledger_dir.join("scope");
        if let Ok(text) = std::fs::read_to_string(&scope) {
            for line in text.lines() {
                let l = line.trim();
                if l.is_empty() || l.starts_with('#') {
                    continue;
                }
                // `!` 开头是**排除**。有了它才敢把整个主目录划进来：
                // 一个 cargo 仓库的 target/ 编译一次就是几万条事件，
                // 而那些字节对「谁改了什么」毫无信息量。
                if let Some(rest) = l.strip_prefix('!') {
                    let rest = rest.trim();
                    if !rest.is_empty() {
                        excludes.push(PathBuf::from(rest));
                    }
                    continue;
                }
                prefixes.push(PathBuf::from(l));
            }
            if !excludes.is_empty() {
                eprintln!("排除 {excludes:?}");
            }
            if !prefixes.is_empty() {
                eprintln!("白名单来自 {}", scope.display());
            }
        }
    }
    if prefixes.is_empty() {
        if let Ok(h) = std::env::var("HOME") {
            prefixes.push(PathBuf::from(h));
        }
    }
    if let Err(e) = std::fs::create_dir_all(&ledger_dir) {
        eprintln!("建不了账本目录 {}：{e}", ledger_dir.display());
        return std::process::ExitCode::from(1);
    }

    // 开机就补一次：这台机器半夜可能是关着的，那天没人换卷，
    // 旧卷就一直以明文躺着。压它不着急，但如果只在换卷时压，
    // 一台从不跨天开机的机器永远压不到。
    compress_old_volumes(&ledger_dir, &today());

    let mut obs = match skyarchive_probe::open() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("打不开采集后端：{e}");
            return std::process::ExitCode::from(1);
        }
    };
    if let Err(e) = obs.start(std::slice::from_ref(&root)) {
        eprintln!("挂不上 {root:?}：{e}");
        eprintln!("提示：FAN_MARK_MOUNT 要求传入一个真实挂载点（可以临时 mount -t tmpfs）。");
        return std::process::ExitCode::from(1);
    }

    // 账本先开一次：路径写错、链已经坏了，都该在开始采之前失败。
    // 反过来的话采一堆事件才发现写不进去，白丢。
    let mut day = today();
    let mut ledger = match skyarchive_ledger::Ledger::open(daily_ledger(&ledger_dir, &day)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!(
                "打不开账本 {}：{e}",
                daily_ledger(&ledger_dir, &day).display()
            );
            return std::process::ExitCode::from(1);
        }
    };

    eprintln!(
        "采集开始：后端={} 挂载点={} 账本={}（已有 {} 条）白名单={:?} 记录打开={} 模式={}",
        obs.name(),
        root.display(),
        daily_ledger(&ledger_dir, &day).display(),
        ledger.len(),
        prefixes,
        record_open,
        match seconds {
            Some(n) => format!("定时 {n}s"),
            None => "常驻".into(),
        }
    );

    let deadline = seconds.map(|n| Instant::now() + Duration::from_secs(n));
    let mut total = 0usize;
    let mut written = 0usize;
    let mut dropped = 0usize;
    let mut deduped = 0usize;
    let mut dedup = Dedup::new();
    let mut last_sweep = Instant::now();

    // 暂停标记：界面往账本目录里放一个 paused 文件就是「别记了」。
    // 不走 systemctl 是因为那需要多一层权限和进程启动时间；
    // 一个文件的出现与消失，是这个场景里最轻的开关。
    //
    // 暂停期间照样读事件（只是不写）：fanotify 的队列是有界的，
    // 不读就会溢出，溢出之后恢复的第一秒全是丢失。
    let pause_flag = ledger_dir.join("paused");
    let mut paused = pause_flag.exists();
    if paused {
        eprintln!("启动时处于暂停状态（{} 存在）", pause_flag.display());
    }

    loop {
        if STOP.load(Ordering::Relaxed) {
            eprintln!("收到停止信号，收尾退出");
            break;
        }
        if let Some(dl) = deadline {
            if Instant::now() >= dl {
                break;
            }
        }

        // 每 30 秒清一次去重表，不然它会跟着文件数一直长
        if last_sweep.elapsed() > Duration::from_secs(30) {
            dedup.sweep();
            last_sweep = Instant::now();
        }

        // 跨天换卷。0.2 秒才检查一次，最多晚 0.2 秒切——不重要。
        let now_day = today();
        if now_day != day {
            match skyarchive_ledger::Ledger::open(daily_ledger(&ledger_dir, &now_day)) {
                Ok(l) => {
                    eprintln!("换卷：{}", daily_ledger(&ledger_dir, &now_day).display());
                    ledger = l;   // 旧句柄在这里被 drop，缓冲会落盘
                    day = now_day.clone();
                    // 换完再压：要等旧句柄放掉，否则压的是半个文件。
                    // 基准传「新的今天」，于是所有历史卷（含刚翻过去的昨天）都压。
                    compress_old_volumes(&ledger_dir, &day);
                }
                Err(e) => {
                    // 换卷失败就继续写上一卷：丢事件比「今天和昨天混在一卷」更糟
                    eprintln!("换卷失败：{e}——继续写上一卷");
                }
            }
        }

        // 暂停/恢复的切换本身要记进账：否则中间那段空白，
        // 事后分不清是「没人在动文件」还是「没在记」。
        let now_paused = pause_flag.exists();
        if now_paused != paused {
            let body = if now_paused {
                skyarchive_ledger::Body::SessionStop {
                    events: written as u64,
                    lost: dropped as u64,
                }
            } else {
                skyarchive_ledger::Body::SessionStart {
                    backend: format!("paused-until-{}", today()),
                    roots: prefixes.iter().map(|p| p.display().to_string()).collect(),
                }
            };
            match ledger.append(body) {
                Ok(_) => {
                    eprintln!("{}", if now_paused { "记账暂停" } else { "记账恢复" });
                    paused = now_paused;
                }
                Err(e) => eprintln!("写暂停标记失败：{e}"),
            }
        }

        let batch = match obs.next_batch(Duration::from_millis(200)) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("采集出错：{e}");
                break;
            }
        };

        for e in &batch {
            total += 1;

            // 暂停期间的事件直接丢，但计数——恢复时要能说清「这段时间漏了 N 条」
            if paused {
                dropped += 1;
                continue;
            }

            // 「读」默认不记：量是写入的十倍，而且是最敏感的那一类
            if matches!(e.action, skyarchive::Action::Read) && !record_open {
                dropped += 1;
                continue;
            }
            // 白名单过滤。路径拿不到（删除后、权限不足）就保留——
            // 宁可多记一条没路径的，也别丢掉「有人动了东西」这个事实。
            if let Some(p) = &e.path {
                let path = Path::new(p);
                // 内置排除先判。
                //
                // 这几个目录名放在任何地方都不表达「有人改了我的文件」：
                // target/ 是编译产物、node_modules/ 是依赖、.git/ 是对象库、
                // .cache/ .local/share/ 是别人写的临时数据。
                // 写死在代码里而不是让用户去 scope 里逐个列——
                // 每个新仓库都会带来新的 target/，没人会记得补。
                // scope 里的 `!` 是给「我这个目录不想记」用的，不是用来清理通用噪音的。
                if has_noise_component(path) || is_sqlite_sidecar(path) {
                    dropped += 1;
                    continue;
                }
                if excludes.iter().any(|ex| path.starts_with(ex)) {
                    dropped += 1;
                    continue;
                }
                if !prefixes.iter().any(|pre| path.starts_with(pre)) {
                    dropped += 1;
                    continue;
                }
            }

            // 去重：同一进程 60 秒内反复 open 同一文件，只记第一次
            if !dedup.keep(e) {
                deduped += 1;
                continue;
            }

            if let Err(err) = ledger.event(e.clone()) {
                // 写不进去就停。带着「一半」的账本比没有更危险：
                // 看账的人会以为只发生了这些。
                eprintln!("写账本失败：{err}——停止采集");
                obs.stop();
                return std::process::ExitCode::from(1);
            }
            written += 1;
        }
    }

    obs.stop();
    eprintln!(
        "采集结束：收到 {total} 条，写入 {written} 条，过滤 {dropped} 条，去重 {deduped} 条"
    );
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod noise_tests {
    use super::*;

    #[test]
    fn sqlite_sidecars_are_noise() {
        for p in [
            "/home/u/.hermes/state.db-wal",
            "/home/u/.hermes/kanban.db-shm",
            "/home/u/a.db-journal",
            "/home/u/x.sqlite-wal",
            "/home/u/y.sqlite3-shm",
        ] {
            assert!(is_sqlite_sidecar(Path::new(p)), "应当排除：{p}");
        }
    }

    #[test]
    fn real_files_are_not_noise() {
        // 用户真可能叫这些名字。判据必须精确到「库文件名 + 伴生后缀」，
        // 不能只看 `-wal` 结尾，否则会把正经文件一并吞掉。
        for p in [
            "/home/u/notes-wal",
            "/home/u/state.db",
            "/home/u/state.db.backup",
            "/home/u/wal",
            "/home/u/a.db-wal.bak",
            "/home/u/项目/会议记录.db",
        ] {
            assert!(!is_sqlite_sidecar(Path::new(p)), "不应排除：{p}");
        }
    }
}
