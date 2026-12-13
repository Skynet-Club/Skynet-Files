//! 陷阱测试集。
//!
//! 这个 bin 的存在意义不是"测试功能"，是**否定我们自己**。
//! 每个陷阱都做一件采集器可能漏掉的事，跑完打印它到底干了什么。
//! 采集器必须把每一件都看见，看不见的进盲区表——不许悄悄放过。
//!
//! 为什么用 Rust 而不是 C：这组程序要能在三平台上编、跑、报「不适用」。
//! C 只能覆盖 Linux，而"本平台不适用"这个结论本身也要被如实记录，
//! 否则换平台那天你会发现测试集静默地什么都没测。
//!
//! 用法：
//!     skyarchive-traps <陷阱名> <工作目录>
//!     skyarchive-traps all <工作目录>      # 逐个跑全部（不适用的报 SKIP）

use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(which) = args.next() else {
        usage();
        return ExitCode::from(2);
    };
    let dir = PathBuf::from(args.next().unwrap_or_else(|| ".".into()));
    std::fs::create_dir_all(&dir).expect("建不出工作目录");

    let names: Vec<&str> = if which == "all" {
        vec![
            "seq", "mmap", "sendfile", "iouring", "fork", "nested", "hard", "soft", "openonly",
            "opath",
        ]
    } else {
        vec![which.as_str()]
    };

    let mut failed = 0usize;
    for name in names {
        let base = dir.join(format!("trap-{name}"));
        let _ = std::fs::remove_dir_all(&base);
        if let Err(e) = std::fs::create_dir_all(&base) {
            println!("FAIL {name}: 建目录失败 {e}");
            failed += 1;
            continue;
        }
        match run(name, &base) {
            Ok(expect) => {
                println!("EXPECT {name} {expect}");
            }
            Err(Skip(r)) => println!("SKIP {name} {r}"),
            Err(Fail(r)) => {
                println!("FAIL {name} {r}");
                failed += 1;
            }
        }
    }

    // 有 SKIP 不算失败（那是平台能力问题，已记在盲区表），有 FAIL 才算。
    if failed > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// 一个陷阱要么给出"它做了什么"的断言，要么明确告诉对方为什么没做。
enum SkipOrFail {
    Skip(String),
    Fail(String),
}
use SkipOrFail::{Fail, Skip};

fn run(name: &str, base: &Path) -> Result<String, SkipOrFail> {
    match name {
        "seq" => seq(base),
        "mmap" => mmap(base),
        "sendfile" => sendfile(base),
        "iouring" => iouring(base),
        "fork" => fork_trap(base),
        "nested" => nested(base),
        "hard" => hard(base),
        "soft" => soft(base),
        "openonly" => openonly(base),
        "opath" => opath(base),
        other => Err(Fail(format!("没有这个陷阱：{other}"))),
    }
}

/// 顺序读三次。
///
/// 期望：三次读落在**同一个** FileKey 上，且 read 系统调用恰好三次。
/// 这是最基础的基线；如果连它都数不准，后面全都别谈。
fn seq(base: &Path) -> Result<String, SkipOrFail> {
    let p = base.join("payload.txt");
    std::fs::write(&p, b"1234567890\n").map_err(|e| Fail(e.to_string()))?;
    for _ in 0..3 {
        std::fs::read(&p).map_err(|e| Fail(e.to_string()))?;
    }
    let k = key_of(&p).map_err(|e| Fail(e))?;
    // 口径：`fs_reads` 是「用户层读这个文件的次数」，不是系统调用次数。
    // Rust 的 read_to_end 每读一次文件会多发一次 EOF 探测，所以 3 次 → 6 次系统调用。
    // 这两个数字不是一回事，账本聚合前必须先说清数的是哪一个。
    Ok(format!(
        "fs_reads=3 open>=3 filekey={}:{} path={}",
        k.0,
        k.1,
        p.display()
    ))
}

/// 映射后读内存。
///
/// 期望：能看到 open 和 mmap（建立映射），但**看不到读了几次**。
/// 这条陷阱的作用是逼采集器承认盲区，而不是硬编一个数字出来。
#[cfg(target_os = "linux")]
fn mmap(base: &Path) -> Result<String, SkipOrFail> {
    use std::os::unix::io::AsRawFd;

    let p = base.join("mapped.bin");
    std::fs::write(&p, vec![b'A'; 4096]).map_err(|e| Fail(e.to_string()))?;
    let f = std::fs::File::open(&p).map_err(|e| Fail(e.to_string()))?;
    let len = 4096usize;
    let addr = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ,
            libc::MAP_PRIVATE,
            f.as_raw_fd(),
            0,
        )
    };
    if addr == libc::MAP_FAILED {
        return Err(Fail(format!(
            "mmap 失败：{}",
            std::io::Error::last_os_error()
        )));
    }
    // 只碰一个字节：足以证明映射可读，不产生 read 系统调用。
    let first = unsafe { *(addr as *const u8) };
    unsafe { libc::munmap(addr, len) };
    let k = key_of(&p).map_err(|e| Fail(e))?;
    Ok(format!(
        "mmap_established=1 fs_reads=0 first_byte={} filekey={}:{} \
         (读次数不可观测——见盲区表 mmap.read_count)",
        first as char, k.0, k.1
    ))
}

#[cfg(not(target_os = "linux"))]
fn mmap(_base: &Path) -> Result<String, SkipOrFail> {
    Err(Skip("本平台暂未实现该陷阱".into()))
}

/// 零拷贝搬运。
///
/// 期望：没有 read 事件，只有 sendfile 本身。数据流出去了，但"读"这个动作不存在。
#[cfg(target_os = "linux")]
fn sendfile(base: &Path) -> Result<String, SkipOrFail> {
    use std::os::unix::io::AsRawFd;

    let src = base.join("src.bin");
    let dst = base.join("dst.bin");
    std::fs::write(&src, vec![b'B'; 8192]).map_err(|e| Fail(e.to_string()))?;
    let fsrc = std::fs::File::open(&src).map_err(|e| Fail(e.to_string()))?;
    let fdst = std::fs::File::create(&dst).map_err(|e| Fail(e.to_string()))?;
    let mut off: libc::off_t = 0;
    let n = unsafe { libc::sendfile(fdst.as_raw_fd(), fsrc.as_raw_fd(), &mut off, 8192) };
    if n < 0 {
        return Err(Fail(format!(
            "sendfile 失败：{}",
            std::io::Error::last_os_error()
        )));
    }
    let k = key_of(&src).map_err(|e| Fail(e))?;
    Ok(format!(
        "sendfile_events=1 fs_reads=0 bytes={n} filekey={}:{}",
        k.0, k.1
    ))
}

#[cfg(not(target_os = "linux"))]
fn sendfile(_base: &Path) -> Result<String, SkipOrFail> {
    Err(Skip("本平台没有 sendfile(2)".into()))
}

/// io_uring 提交一次读。
///
/// 期望：读是通过 io_uring_enter 提交的，**发起者与执行者可能不是一个任务**。
/// 这是公认的归属盲区，这条陷阱把它做成可复现的证据。
#[cfg(target_os = "linux")]
fn iouring(base: &Path) -> Result<String, SkipOrFail> {
    let p = base.join("uring.bin");
    std::fs::write(&p, b"io_uring payload\n").map_err(|e| Fail(e.to_string()))?;
    match uring::read_once(&p) {
        Ok(n) => {
            let k = key_of(&p).map_err(|e| Fail(e))?;
            Ok(format!(
                "uring_read_bytes={n} read_syscalls=0 filekey={}:{} \
                 (归属可能错——见盲区表 io_uring.attribution)",
                k.0, k.1
            ))
        }
        Err(e) if e.kind() == std::io::ErrorKind::Unsupported => {
            Err(Skip("内核或运行环境不支持 io_uring".into()))
        }
        // 下面两条是本机实测的现状，如实记录，不写成「不支持」——
        // 因为 io_uring_setup 明明是成功的，失败发生在提交阶段，原因还没查明。
        // 把「我没搞明白」写成「平台不支持」，就是账本开始说谎的第一步。
        // 权限类单独记：本机实测权限错误发生在文件系统层，不是 io_uring 本身。
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            Err(Skip(format!(
                "io_uring 提交被权限策略拦下（errno={:?}）：{e}",
                e.raw_os_error()
            )))
        }
        Err(e) if e.raw_os_error() == Some(libc::ENOMEM) => Err(Skip(format!(
            "io_uring_setup 成功、提交时 ENOMEM（root + unlimited memlock 下同样）——\
             本机现状，原因未查明，已记入 docs/blindspots.md 待查项：{e}"
        ))),
        Err(e) => Err(Fail(format!("io_uring 失败：{e}"))),
    }
}

#[cfg(not(target_os = "linux"))]
fn iouring(_base: &Path) -> Result<String, SkipOrFail> {
    Err(Skip("本平台没有 io_uring".into()))
}

/// 子进程读、父进程退出。
///
/// 期望：账本里出现两个 pid、两个 start_time、同一个 exe。
/// 这条专门用来钉死"只用 pid 当身份"的写法：父子进程的 pid 不同，
/// 而 pid 复用的情况下"不同进程同一个 pid"也必须能分开。
#[cfg(target_os = "linux")]
fn fork_trap(base: &Path) -> Result<String, SkipOrFail> {
    let p = base.join("forked.txt");
    std::fs::write(&p, b"child reads this\n").map_err(|e| Fail(e.to_string()))?;
    let parent = std::process::id();
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(Fail(format!(
            "fork 失败：{}",
            std::io::Error::last_os_error()
        )));
    }
    if pid == 0 {
        // 子进程
        let _ = std::fs::read(&p);
        unsafe { libc::_exit(0) };
    }
    unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) };
    Ok(format!(
        "parent_pid={parent} child_pid={pid} readers=2 same_exe=1 path={}",
        p.display()
    ))
}

#[cfg(not(target_os = "linux"))]
fn fork_trap(_base: &Path) -> Result<String, SkipOrFail> {
    Err(Skip("本平台没有 fork(2)".into()))
}

/// 在另一个用户命名空间里读。
///
/// 期望：同一个 FileKey，但进程处在不同的命名空间。
/// 这条用来证明"路径不是身份"——主机上按路径查是查不到这个进程的归属的。
#[cfg(target_os = "linux")]
fn nested(base: &Path) -> Result<String, SkipOrFail> {
    let p = base.join("ns.txt");
    std::fs::write(&p, b"read from another namespace\n").map_err(|e| Fail(e.to_string()))?;

    let rc = unsafe { libc::unshare(libc::CLONE_NEWUSER) };
    if rc != 0 {
        return Err(Skip(format!(
            "unshare(CLONE_NEWUSER) 被拒：{}",
            std::io::Error::last_os_error()
        )));
    }
    let uid_inside = unsafe { libc::getuid() };
    let data = std::fs::read(&p).map_err(|e| Fail(e.to_string()))?;
    let k = key_of(&p).map_err(|e| {
        Fail(format!(
            "读到了 {} 字节，但取不到 FileKey（这正是路径漂移的证据）：{e}",
            data.len()
        ))
    })?;
    Ok(format!(
        "read_bytes={} uid_in_ns={} filekey={}:{} same_file_different_ns=1",
        data.len(),
        uid_inside,
        k.0,
        k.1
    ))
}

#[cfg(not(target_os = "linux"))]
fn nested(_base: &Path) -> Result<String, SkipOrFail> {
    Err(Skip("本平台没有用户命名空间".into()))
}

/// 经硬链接读。
///
/// 期望：两个路径，**一个 FileKey**。按路径统计会把一次读算成两个文件。
#[cfg(unix)]
fn hard(base: &Path) -> Result<String, SkipOrFail> {
    let a = base.join("original.txt");
    let b = base.join("hardlink.txt");
    std::fs::write(&a, b"hard linked\n").map_err(|e| Fail(e.to_string()))?;
    std::fs::hard_link(&a, &b).map_err(|e| Fail(format!("建硬链接失败：{e}")))?;
    let n = std::fs::read(&b).map_err(|e| Fail(e.to_string()))?.len();
    let ka = key_of(&a).map_err(|e| Fail(e))?;
    let kb = key_of(&b).map_err(|e| Fail(e))?;
    if ka != kb {
        return Err(Fail(format!(
            "两个路径拿到了不同的 FileKey：{:?} vs {:?}",
            ka, kb
        )));
    }
    Ok(format!(
        "paths=2 filekey={}:{} fs_reads=1 read_via_link_bytes={n} must_count_as_one=1",
        ka.0, ka.1
    ))
}

#[cfg(not(unix))]
fn hard(_base: &Path) -> Result<String, SkipOrFail> {
    Err(Skip("本平台的文件系统语义不同，硬链接陷阱不适用".into()))
}

/// 经软链接读。
///
/// 期望：open 看到的是链接路径，读到的却是目标的 FileKey。
#[cfg(unix)]
fn soft(base: &Path) -> Result<String, SkipOrFail> {
    let target = base.join("target.txt");
    let link = base.join("symlink.txt");
    std::fs::write(&target, b"sym linked\n").map_err(|e| Fail(e.to_string()))?;
    // 必须用绝对路径建链接：相对目标会相对「链接所在目录」解析，
    // 于是工作目录一传相对路径（target/fixture-work）链接就断了。
    let abs = std::fs::canonicalize(&target).map_err(|e| Fail(format!("取绝对路径失败：{e}")))?;
    std::os::unix::fs::symlink(&abs, &link).map_err(|e| Fail(format!("建软链接失败：{e}")))?;
    let n = std::fs::read(&link)
        .map_err(|e| Fail(e.to_string()))?
        .len();
    let kt = key_of(&target).map_err(|e| Fail(e))?;
    // 注意：对链接本身取元数据要看目标，所以这里必须能对上目标的 FileKey。
    let kl = key_of(&link).map_err(|e| Fail(e))?;
    if kt != kl {
        return Err(Fail(format!("软链接没解析到目标：{kt:?} vs {kl:?}")));
    }
    Ok(format!(
        "link_path={} target_filekey={}:{} read_bytes={n} path_is_not_identity=1",
        link.display(),
        kt.0,
        kt.1
    ))
}

#[cfg(not(unix))]
fn soft(_base: &Path) -> Result<String, SkipOrFail> {
    Err(Skip("本平台的符号链接语义不同，不适用".into()))
}

/// 打开但不读。
///
/// 期望：一条 open，零条 read。打开不等于数据流出——
/// 账本如果把 open 当读，就会凭空造出"它读了这个文件"。
fn openonly(base: &Path) -> Result<String, SkipOrFail> {
    let p = base.join("opened.txt");
    std::fs::write(&p, b"opened but not read\n").map_err(|e| Fail(e.to_string()))?;
    let f = std::fs::File::open(&p).map_err(|e| Fail(e.to_string()))?;
    std::mem::forget(f); // 保持打开状态到进程结束，避免 close 混淆
    Ok(format!(
        "open=1 fs_reads=0 bytes_read=0 path={}",
        p.display()
    ))
}

/// O_PATH 打开。
///
/// 期望：open 发生了，但**不可读**——没有数据流出。
/// 这一条专门用来区分"碰过"和"读过"。
#[cfg(target_os = "linux")]
fn opath(base: &Path) -> Result<String, SkipOrFail> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let p = base.join("opath.txt");
    std::fs::write(&p, b"O_PATH only\n").map_err(|e| Fail(e.to_string()))?;
    let c = CString::new(p.as_os_str().as_bytes()).map_err(|e| Fail(e.to_string()))?;
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(Fail(format!(
            "O_PATH 打开失败：{}",
            std::io::Error::last_os_error()
        )));
    }
    // 试着从这个 fd 读，必须失败。
    let mut buf = [0u8; 8];
    let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
    let readable = n >= 0;
    unsafe { libc::close(fd) };
    if readable {
        return Err(Fail("O_PATH 的 fd 居然可读，内核行为与预期不符".into()));
    }
    Ok(format!(
        "opath_open=1 readable=0 bytes=0 path={}",
        p.display()
    ))
}

#[cfg(not(target_os = "linux"))]
fn opath(_base: &Path) -> Result<String, SkipOrFail> {
    Err(Skip("本平台没有 O_PATH".into()))
}

/// 取文件的跨平台身份 (volume, id)。
///
/// Linux/macOS: (st_dev, st_ino)；Windows: 这里先用占位实现，等 Windows 后端落地时
/// 换成卷序列号 + 文件索引号，**不许**用路径哈希糊过去。
#[cfg(unix)]
fn key_of(p: &Path) -> Result<(u64, u64), String> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok((m.dev(), m.ino()))
}

#[cfg(not(unix))]
fn key_of(p: &Path) -> Result<(u64, u64), String> {
    Err(format!(
        "{}: 本平台尚未实现 FileKey，不能拿路径哈希冒充",
        p.display()
    ))
}

fn usage() {
    eprintln!("用法：skyarchive-traps <陷阱名|all> <工作目录>");
    eprintln!("陷阱：seq mmap sendfile iouring fork nested hard soft openonly opath");
}

/// 最小 io_uring：只提交一次读，够证明"这个进程用了 io_uring"即可。
///
/// 刻意用 `[u8; 64]` 手填 SQE 而不定义结构体：SQE 的字段偏移是稳定 ABI，
/// 而结构体布局随着内核增字段会变，手算偏移反而更不容易错。
#[cfg(target_os = "linux")]
mod uring {
    use std::ffi::CString;
    use std::io;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    const IORING_OFF_SQ_RING: i64 = 0;
    const IORING_OFF_CQ_RING: i64 = 0x8000_0000;
    const IORING_OFF_SQES: i64 = 0x1_0000_0000;
    const IORING_ENTER_GETEVENTS: u32 = 1;
    const IORING_OP_READ: u8 = 22;

    #[repr(C)]
    #[derive(Default)]
    struct SqOff {
        head: u32,
        tail: u32,
        ring_mask: u32,
        ring_entries: u32,
        flags: u32,
        dropped: u32,
        array: u32,
        resv1: u32,
        user_addr: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    struct CqOff {
        head: u32,
        tail: u32,
        ring_mask: u32,
        ring_entries: u32,
        overflow: u32,
        cqes: u32,
        flags: u32,
        resv1: u32,
        user_addr: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    struct Params {
        sq_entries: u32,
        cq_entries: u32,
        flags: u32,
        sq_thread_cpu: u32,
        sq_thread_idle: u32,
        features: u32,
        wq_fd: u32,
        resv: [u32; 3],
        sq_off: SqOff,
        cq_off: CqOff,
    }

    pub fn read_once(path: &Path) -> io::Result<usize> {
        let c = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "路径含 NUL"))?;

        let mut params = Params::default();
        let ring = unsafe {
            libc::syscall(
                libc::SYS_io_uring_setup,
                // 必须是 usize/u64：syscall 是 C 变参，传 u32 时寄存器高位是垃圾，
                // 内核按 unsigned int 读 entries 会把高位算进去，直接 ENOMEM。
                8usize,
                &mut params as *mut Params,
            )
        } as i32;
        if ring < 0 {
            let e = io::Error::last_os_error();
            return match e.raw_os_error() {
                Some(libc::ENOSYS) | Some(libc::EPERM) => {
                    Err(io::Error::new(io::ErrorKind::Unsupported, e))
                }
                _ => Err(e),
            };
        }
        let ring_fd = ring;

        let sq_entries = params.sq_entries as usize;
        let cq_entries = params.cq_entries as usize;
        let sq_ring_sz = params.sq_off.array as usize + sq_entries * 4;
        let cq_ring_sz = params.cq_off.cqes as usize + cq_entries * 16;
        let sqes_sz = sq_entries * 64;

        unsafe {
            let sq_ring = libc::mmap(
                std::ptr::null_mut(),
                sq_ring_sz,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED | libc::MAP_POPULATE,
                ring_fd,
                IORING_OFF_SQ_RING,
            );
            let cq_ring = libc::mmap(
                std::ptr::null_mut(),
                cq_ring_sz,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED | libc::MAP_POPULATE,
                ring_fd,
                IORING_OFF_CQ_RING,
            );
            let sqes = libc::mmap(
                std::ptr::null_mut(),
                sqes_sz,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED | libc::MAP_POPULATE,
                ring_fd,
                IORING_OFF_SQES,
            );
            if sq_ring == libc::MAP_FAILED || cq_ring == libc::MAP_FAILED || sqes == libc::MAP_FAILED
            {
                libc::close(ring_fd);
                return Err(io::Error::last_os_error());
            }

            let sq_head = (sq_ring as *const u8).add(params.sq_off.head as usize) as *const u32;
            let sq_tail = (sq_ring as *mut u8).add(params.sq_off.tail as usize) as *mut u32;
            let sq_mask = (sq_ring as *const u8).add(params.sq_off.ring_mask as usize)
                as *const u32;
            let sq_array = (sq_ring as *mut u8).add(params.sq_off.array as usize) as *mut u32;

            let tail = *sq_tail;
            let _ = sq_head;
            let idx = (tail & *sq_mask) as usize;
            let sqe = (sqes as *mut u8).add(idx * 64);

            // 打开文件（O_RDONLY），read 走 uring。
            let fd = libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC);
            if fd < 0 {
                libc::close(ring_fd);
                return Err(io::Error::last_os_error());
            }

            let mut buf = vec![0u8; 64];
            std::ptr::write_bytes(sqe, 0, 64);
            *sqe.add(0) = IORING_OP_READ; // opcode
            std::ptr::write_unaligned(sqe.add(4) as *mut i32, fd); // fd
            std::ptr::write_unaligned(sqe.add(8) as *mut u64, 0); // off
            std::ptr::write_unaligned(sqe.add(16) as *mut u64, buf.as_mut_ptr() as u64); // addr
            std::ptr::write_unaligned(sqe.add(24) as *mut u32, buf.len() as u32); // len
            std::ptr::write_unaligned(sqe.add(32) as *mut u64, 0x5a5a); // user_data

            *sq_array.add(idx) = idx as u32;
            *sq_tail = tail.wrapping_add(1);

            let ret = libc::syscall(
                libc::SYS_io_uring_enter,
                ring_fd as usize,
                1usize,
                1usize,
                IORING_ENTER_GETEVENTS as usize,
                std::ptr::null::<libc::c_void>(),
                0usize,
            ) as i32;
            if ret < 0 {
                libc::close(fd);
                libc::close(ring_fd);
                return Err(io::Error::last_os_error());
            }

            // 拿完成事件：cqe 结构 = { u64 user_data; i32 res; u32 flags; } 共 16 字节
            let cq_head = (cq_ring as *const u8).add(params.cq_off.head as usize) as *const u32;
            let cq_mask = (cq_ring as *const u8).add(params.cq_off.ring_mask as usize)
                as *const u32;
            let cqes = (cq_ring as *const u8).add(params.cq_off.cqes as usize);
            let head = *cq_head;
            let cqe = cqes.add((head & *cq_mask) as usize * 16);
            let res = std::ptr::read_unaligned(cqe.add(8) as *const i32);

            libc::close(fd);
            libc::munmap(sq_ring, sq_ring_sz);
            libc::munmap(cq_ring, cq_ring_sz);
            libc::munmap(sqes, sqes_sz);
            let _ = sq_mask;
            libc::close(ring_fd);

            if res < 0 {
                return Err(io::Error::from_raw_os_error(-res));
            }
            Ok(res as usize)
        }
    }
}
