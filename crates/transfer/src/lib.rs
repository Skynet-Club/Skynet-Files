//! 天网·文件管理器的搬运引擎。
//!
//! 这一层只做文件搬运，不关心界面，也不关心账本。目标只有一个：**快，并且
//! 在用户要求时能证明搬对了**。
//!
//! 两条路径刻意分开：
//!
//! - [`CopyMode::Fast`]：默认。大文件自己分块读写（为了进度和取消），
//!   小文件交给 `std::fs::copy`（Windows 上是系统复制，Linux 上可能走
//!   `copy_file_range`）。不逐文件 fsync，不做全量哈希，只核对最终大小。
//! - [`CopyMode::Verify`]：复制完再逐字节比一遍源和目标。慢，但能回答
//!   「目标上的字节是不是和源完全一样」。
//!
//! 为什么不默认哈希：哈希要额外读源和目标，小文件路径会变成「复制一次 +
//! 读三次」，多文件时纯属灾难。校验是用户的选择，不是默认税。

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// 多大的文件才值得自己分块搬。小文件走系统复制，省掉用户态循环和 syscall。
pub const PACED_ABOVE: u64 = 8 << 20;

/// 默认块大小。4 MiB 在 NVMe 上足够大，又不会让单次读写占用太多内存。
pub const DEFAULT_BUFFER: usize = 4 << 20;

/// 块克隆/CoW 的最低文件大小。小文件克隆的系统调用开销不划算。
pub const CLONE_ABOVE: u64 = 1 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CopyMode {
    /// 快速模式：只核对大小，不逐字节比较。
    #[default]
    Fast,
    /// 校验模式：复制完逐字节比较源和目标。
    Verify,
}

impl CopyMode {
    /// 环境变量 `SKYARC_VERIFY=1` 时切到校验模式。
    /// 这是给测试和高级用户留的开关，界面上以后可以做成设置项。
    pub fn from_env() -> Self {
        match std::env::var("SKYARC_VERIFY").ok().as_deref() {
            Some("1") | Some("true") | Some("yes") => CopyMode::Verify,
            _ => CopyMode::Fast,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Phase {
    #[default]
    Writing,
    Verifying,
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub mode: CopyMode,
    /// 分块大文件时每块多少字节。小文件走系统复制，不用这个值。
    pub buffer_size: usize,
    /// 大文件复制前是否先把目标长度设好，减少边写边扩的元数据开销。
    pub preallocate: bool,
    /// 是否在复制结束、校验之前强制落盘。`Verify` 模式会自动打开。
    pub sync: bool,
    /// 目录并行复制时的工作线程数。0 = 按目标磁盘自动判断。
    pub parallelism: usize,
    /// 同卷复制是否尝试块克隆 / reflink。
    pub clone: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            mode: CopyMode::Fast,
            buffer_size: DEFAULT_BUFFER,
            preallocate: true,
            sync: false,
            parallelism: 0,
            clone: true,
        }
    }
}

impl Options {
    pub fn fast() -> Self {
        Self::default()
    }

    pub fn verify() -> Self {
        Self {
            mode: CopyMode::Verify,
            ..Self::default()
        }
    }

    fn normalized(self) -> Self {
        Self {
            buffer_size: self.buffer_size.max(64 << 10),
            parallelism: self.parallelism.min(64),
            ..self
        }
    }
}

fn interrupted() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "已取消")
}

fn remove_quiet(p: &Path) {
    let _ = fs::remove_file(p);
}

/// 复制一个文件或整个目录。
///
/// `src` 是符号链接时：Unix 上复制链接本身，Windows 上退回复制目标内容。
/// 不跟随目录里面的符号链接，避免环和重复计数。
#[allow(clippy::too_many_arguments)]
pub fn copy_path(
    src: &Path,
    dst: &Path,
    opts: Options,
    cancel: &AtomicBool,
    phase: &dyn Fn(Phase),
    progress: &dyn Fn(u64),
    verify_progress: &dyn Fn(u64),
) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(interrupted());
    }
    let opts = opts.normalized();
    let smd = fs::symlink_metadata(src)?;

    if smd.file_type().is_symlink() {
        #[cfg(unix)]
        {
            let target = fs::read_link(src)?;
            let _ = fs::remove_file(dst);
            std::os::unix::fs::symlink(target, dst)?;
            progress(0);
            return Ok(());
        }
        #[cfg(not(unix))]
        {
            // Windows 上创建符号链接通常要额外权限；这里保守地复制目标内容。
            fs::copy(src, dst)?;
            progress(smd.len());
            return Ok(());
        }
    }

    if smd.is_dir() {
        // junction / reparse point 不追内容：它本身就是一个链。
        if is_reparse_point(&smd) {
            return Ok(());
        }
        fs::create_dir_all(dst)?;
        for entry in fs::read_dir(src)? {
            if cancel.load(Ordering::Relaxed) {
                return Err(interrupted());
            }
            let entry = entry?;
            let child_dst = dst.join(entry.file_name());
            copy_path(
                &entry.path(),
                &child_dst,
                opts,
                cancel,
                phase,
                progress,
                verify_progress,
            )?;
        }
        return Ok(());
    }

    copy_file(src, dst, smd.len(), opts, cancel, phase, progress, verify_progress)
}

fn try_clone_file(src: &Path, dst: &Path, size: u64) -> io::Result<bool> {
    #[cfg(windows)]
    {
        native::clone_file(src, dst, size)
    }
    #[cfg(target_os = "linux")]
    {
        linux::clone_file(src, dst, size)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (src, dst, size);
        Ok(false)
    }
}
/// 目标盘的推荐并发度。0 表示让引擎自动判断。
pub fn auto_parallelism(path: &Path) -> usize {
    #[cfg(windows)]
    {
        native::recommended_parallelism(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        4
    }
}

/// 把「用户请求/自动判断」折算成最终线程数，同时也给基准工具显示真实值。
pub fn resolved_parallelism(
    dst: &Path,
    requested: usize,
    file_count: usize,
    total_size: u64,
) -> usize {
    let wanted = if requested == 0 {
        let auto = auto_parallelism(dst);
        let avg_size = total_size / file_count.max(1) as u64;
        if avg_size < (1 << 20) {
            auto.min(4)
        } else {
            auto
        }
    } else {
        requested
    };
    wanted.max(1).min(file_count.max(1))
}

#[cfg(target_os = "linux")]
mod linux {
    use std::io;
    use std::os::unix::io::AsRawFd;
    use std::path::Path;

    // FICLONE = _IOW(0x94, 9, int)
    const FICLONE: libc::c_ulong = 0x4004_9409;

    pub(super) fn clone_file(src: &Path, dst: &Path, size: u64) -> io::Result<bool> {
        let source = std::fs::File::open(src)?;
        let dest = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dst)?;
        dest.set_len(size)?;
        let r = unsafe { libc::ioctl(dest.as_raw_fd(), FICLONE, source.as_raw_fd()) };
        drop(dest);
        if r != 0 {
            let _ = std::fs::remove_file(dst);
            return Ok(false);
        }
        Ok(true)
    }
}
#[allow(clippy::too_many_arguments)]
fn copy_file(
    src: &Path,
    dst: &Path,
    size: u64,
    opts: Options,
    cancel: &AtomicBool,
    phase: &dyn Fn(Phase),
    progress: &dyn Fn(u64),
    verify_progress: &dyn Fn(u64),
) -> io::Result<()> {
    phase(Phase::Writing);

    let mut cloned = false;
    // 稀疏文件必须走专门路径：CopyFileExW 会把洞写成实心零，
    // 实测 128 KB 分配的文件复制成 64 MB。
    #[cfg(windows)]
    if opts.clone && size >= CLONE_ABOVE && native::looks_sparse(src, size) {
        match native::copy_sparse(src, dst, size, cancel, progress) {
            Ok(true) => {
                cloned = true;
                let _ = fs::set_permissions(dst, fs::metadata(src)?.permissions());
            }
            Ok(false) => {}
            Err(e) => {
                remove_quiet(dst);
                return Err(e);
            }
        }
    }
    // 同卷复制再试块克隆：成功时数据块根本不搬，快得多。
    // 失败就静默回退，不能因为文件系统不支持 CoW 就不复制。
    if !cloned && opts.clone && size >= CLONE_ABOVE {
        match try_clone_file(src, dst, size) {
            Ok(true) => {
                cloned = true;
                progress(size);
                let _ = fs::set_permissions(dst, fs::metadata(src)?.permissions());
            }
            Ok(false) => {}
            Err(e) => {
                remove_quiet(dst);
                return Err(e);
            }
        }
    }

    if !cloned {
        if size < PACED_ABOVE {
            // 小文件：系统复制通常比用户态循环快，也顺手带走权限/时间戳。
            fs::copy(src, dst)?;
            progress(size);
        } else {
            copy_large(src, dst, size, &opts, cancel, phase, progress)?;
        }
    }

    let got = fs::metadata(dst)?.len();
    if got != size {
        remove_quiet(dst);
        return Err(io::Error::other(format!(
            "复制后大小不一致：源 {size} 字节，目标 {got} 字节"
        )));
    }

    if opts.mode == CopyMode::Verify {
        phase(Phase::Verifying);
        if !verify_files_equal(src, dst, cancel, verify_progress)? {
            remove_quiet(dst);
            return Err(io::Error::other("复制后逐字节校验不通过，目标已删除"));
        }
    }

    Ok(())
}
#[allow(clippy::too_many_arguments)]
fn copy_large(
    src: &Path,
    dst: &Path,
    size: u64,
    opts: &Options,
    cancel: &AtomicBool,
    phase: &dyn Fn(Phase),
    progress: &dyn Fn(u64),
) -> io::Result<()> {
    phase(Phase::Writing);

    // Windows 上先交给系统复制引擎。它通常比用户态 read/write 循环快，
    // 并且会保留更多文件元数据；失败且不是致命错误时再回退到手写循环。
    #[cfg(windows)]
    {
        match native::copy_file_ex(src, dst, size, cancel, progress) {
            Ok(true) => {
                if opts.sync || opts.mode == CopyMode::Verify {
                    native::sync_file(dst)?;
                }
                let _ = fs::set_permissions(dst, fs::metadata(src)?.permissions());
                return Ok(());
            }
            Ok(false) => {}
            Err(e) => {
                remove_quiet(dst);
                return Err(e);
            }
        }
    }

    manual_copy_large(src, dst, size, opts, cancel, progress)
}

fn manual_copy_large(
    src: &Path,
    dst: &Path,
    size: u64,
    opts: &Options,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64),
) -> io::Result<()> {
    let mut r = File::open(src)?;
    let mut w = File::create(dst)?;

    // 先把长度设好。它不会立刻写满数据，但能减少边写边扩的元数据开销。
    // 失败不致命，继续复制即可。
    if opts.preallocate {
        let _ = w.set_len(size);
    }

    let mut buf = vec![0u8; opts.buffer_size];
    let mut moved = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(w);
            remove_quiet(dst);
            return Err(interrupted());
        }
        let n = match r.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                drop(w);
                remove_quiet(dst);
                return Err(e);
            }
        };
        if let Err(e) = w.write_all(&buf[..n]) {
            drop(w);
            remove_quiet(dst);
            return Err(e);
        }
        moved += n as u64;
        progress(n as u64);
    }

    if moved != size {
        drop(w);
        remove_quiet(dst);
        return Err(io::Error::other(format!(
            "复制过程中源文件大小变了：期望 {size}，实际读到 {moved}"
        )));
    }

    if let Err(e) = w.flush() {
        drop(w);
        remove_quiet(dst);
        return Err(e);
    }
    // 校验模式必须先把数据推到盘上再读回来比；快速模式默认不逐文件 fsync。
    if opts.sync || opts.mode == CopyMode::Verify {
        if let Err(e) = w.sync_all() {
            drop(w);
            remove_quiet(dst);
            return Err(e);
        }
    }
    drop(w);

    let _ = fs::set_permissions(dst, fs::metadata(src)?.permissions());
    Ok(())
}

#[cfg(windows)]
mod native {
    use super::{interrupted, AtomicBool, Ordering};
    use std::cell::Cell;
    use std::ffi::c_void;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::{Path, PathBuf};

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CopyFileExW, CreateFileW, GetCompressedFileSizeW, GetDriveTypeW, GetVolumeNameForVolumeMountPointW,
        GetVolumePathNameW, COPY_FILE_FAIL_IF_EXISTS, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_EXISTING, PROGRESS_CANCEL, PROGRESS_CONTINUE,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::{
        StorageDeviceSeekPenaltyProperty, DEVICE_SEEK_PENALTY_DESCRIPTOR,
        DUPLICATE_EXTENTS_DATA, FILE_ALLOCATED_RANGE_BUFFER, FSCTL_DUPLICATE_EXTENTS_TO_FILE, FSCTL_QUERY_ALLOCATED_RANGES, FSCTL_SET_SPARSE, IOCTL_STORAGE_QUERY_PROPERTY,
        PropertyStandardQuery, STORAGE_PROPERTY_QUERY,
    };

    struct Ctx<'a> {
        cancel: &'a AtomicBool,
        progress: &'a dyn Fn(u64),
        last: Cell<u64>,
    }

    unsafe extern "system" fn progress_cb(
        _total: i64,
        transferred: i64,
        _stream_size: i64,
        _stream_transferred: i64,
        _stream_no: u32,
        _reason: u32,
        _src: HANDLE,
        _dst: HANDLE,
        data: *const c_void,
    ) -> u32 {
        // 回调跨 FFI 边界，任何 panic 都不能向外跑。
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let ctx = &*(data as *const Ctx<'_>);
            if ctx.cancel.load(Ordering::Relaxed) {
                return PROGRESS_CANCEL;
            }
            let done = transferred.max(0) as u64;
            if done > ctx.last.get() {
                let delta = done - ctx.last.get();
                ctx.last.set(done);
                (ctx.progress)(delta);
            }
            PROGRESS_CONTINUE
        }));
        r.unwrap_or(PROGRESS_CANCEL)
    }

    /// Windows 原生长路径：绝对路径统一加 `\\?\`，否则超过 MAX_PATH 的
    /// 路径会在 CopyFileExW 这一层失败，而 std::fs 那边可能已经能处理。
    fn wide_path(path: &Path) -> Vec<u16> {
        let mut w: Vec<u16> = path.as_os_str().encode_wide().collect();
        if path.is_absolute()
            && !w.starts_with(&[b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16])
        {
            let mut out = vec![b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
            if w.starts_with(&[b'\\' as u16, b'\\' as u16]) {
                // UNC：\\server\share -> \\?\UNC\server\share
                out.extend([b'U' as u16, b'N' as u16, b'C' as u16, b'\\' as u16]);
                out.extend_from_slice(&w[2..]);
            } else {
                out.extend_from_slice(&w);
            }
            w = out;
        }
        w.push(0);
        w
    }

    /// 返回 Ok(true) 表示系统复制成功；Ok(false) 表示当前文件系统不支持，
    /// 调用方应回退到手写循环。真正的错误（权限、目标已存在等）直接返回 Err。
    pub(super) fn copy_file_ex(
        src: &Path,
        dst: &Path,
        size: u64,
        cancel: &AtomicBool,
        progress: &dyn Fn(u64),
    ) -> io::Result<bool> {
        let sw = wide_path(src);
        let dw = wide_path(dst);
        let ctx = Ctx {
            cancel,
            progress,
            last: Cell::new(0),
        };
        let ok = unsafe {
            CopyFileExW(
                sw.as_ptr(),
                dw.as_ptr(),
                Some(progress_cb),
                &ctx as *const Ctx<'_> as *const c_void,
                std::ptr::null_mut(),
                COPY_FILE_FAIL_IF_EXISTS,
            )
        };
        if ok != 0 {
            let done = ctx.last.get();
            if done < size {
                (progress)(size - done);
            }
            return Ok(true);
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(interrupted());
        }
        let e = io::Error::last_os_error();
        match e.raw_os_error() {
            // ERROR_INVALID_FUNCTION / ERROR_NOT_SUPPORTED / ERROR_CALL_NOT_IMPLEMENTED
            Some(1) | Some(50) | Some(120) => Ok(false),
            _ => Err(e),
        }
    }

    #[allow(clippy::permissions_set_readonly_false)]
    pub(super) fn sync_file(path: &Path) -> io::Result<()> {
        // CopyFileExW 会把源文件的只读属性一起带过来。只读目标不能用
        // write 句柄打开；临时摘掉只读、flush、再恢复，避免校验模式
        // 在只读源文件上直接失败。
        match std::fs::OpenOptions::new().write(true).open(path) {
            Ok(f) => f.sync_all(),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                let original = std::fs::metadata(path)?.permissions();
                let mut writable = original.clone();
                writable.set_readonly(false);
                std::fs::set_permissions(path, writable)?;
                let r = std::fs::OpenOptions::new()
                    .write(true)
                    .open(path)
                    .and_then(|f| f.sync_all());
                let _ = std::fs::set_permissions(path, original);
                r
            }
            Err(e) => Err(e),
        }
    }

    pub(super) fn looks_sparse(path: &Path, size: u64) -> bool {
        allocated_size(path)
            .map(|allocated| allocated.saturating_add(64 << 10) < size)
            .unwrap_or(false)
    }

    /// 只复制已分配的区段，让目标继续保持稀疏。
    ///
    /// CopyFileExW 会把稀疏文件复制成实心文件（实测 128 KB 分配变成 64 MB），
    /// 所以稀疏源必须自己走这条路。
    pub(super) fn copy_sparse(
        src: &Path,
        dst: &Path,
        size: u64,
        cancel: &AtomicBool,
        progress: &dyn Fn(u64),
    ) -> io::Result<bool> {
        use std::io::{Read, Seek, SeekFrom, Write};

        let mut source = std::fs::File::open(src)?;
        let mut dest = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dst)?;

        let mut returned = 0u32;
        let sparse_ok = unsafe {
            DeviceIoControl(
                dest.as_raw_handle() as HANDLE,
                FSCTL_SET_SPARSE,
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if sparse_ok == 0 {
            drop(dest);
            let _ = std::fs::remove_file(dst);
            return Ok(false);
        }
        dest.set_len(size)?;

        let mut ranges = vec![FILE_ALLOCATED_RANGE_BUFFER::default(); 1024];
        let mut start = 0i64;
        let mut buf = vec![0u8; 4 << 20];
        let mut reported = 0u64;
        loop {
            if start >= size as i64 {
                break;
            }
            let query = FILE_ALLOCATED_RANGE_BUFFER {
                FileOffset: start,
                Length: size as i64 - start,
            };
            let mut got = 0u32;
            let ok = unsafe {
                DeviceIoControl(
                    source.as_raw_handle() as HANDLE,
                    FSCTL_QUERY_ALLOCATED_RANGES,
                    &query as *const _ as *const c_void,
                    std::mem::size_of::<FILE_ALLOCATED_RANGE_BUFFER>() as u32,
                    ranges.as_mut_ptr() as *mut c_void,
                    (ranges.len() * std::mem::size_of::<FILE_ALLOCATED_RANGE_BUFFER>()) as u32,
                    &mut got,
                    std::ptr::null_mut(),
                )
            };
            let err = io::Error::last_os_error();
            if ok == 0 && err.raw_os_error() != Some(234) {
                // ERROR_MORE_DATA = 234；其余错误就回退到普通复制。
                drop(dest);
                let _ = std::fs::remove_file(dst);
                return Ok(false);
            }
            let n = (got as usize) / std::mem::size_of::<FILE_ALLOCATED_RANGE_BUFFER>();
            if n == 0 {
                break;
            }
            for range in ranges.iter().take(n) {
                let off = range.FileOffset.max(0) as u64;
                let len = range.Length.max(0) as u64;
                source.seek(SeekFrom::Start(off))?;
                dest.seek(SeekFrom::Start(off))?;
                let mut left = len;
                while left > 0 {
                    if cancel.load(Ordering::Relaxed) {
                        drop(dest);
                        let _ = std::fs::remove_file(dst);
                        return Err(super::interrupted());
                    }
                    let take = left.min(buf.len() as u64) as usize;
                    let read = source.read(&mut buf[..take])?;
                    if read == 0 {
                        drop(dest);
                        let _ = std::fs::remove_file(dst);
                        return Ok(false);
                    }
                    dest.write_all(&buf[..read])?;
                    left -= read as u64;
                    reported += read as u64;
                    progress(read as u64);
                }
            }
            let last = ranges[n - 1];
            let next = last.FileOffset + last.Length;
            if next <= start {
                break;
            }
            start = next;
            if ok != 0 {
                break;
            }
        }
        drop(dest);
        if reported < size {
            // 空洞也算进度，否则进度条永远到不了 100%。
            progress(size - reported);
        }
        Ok(true)
    }

    #[cfg(test)]
    pub(super) fn set_sparse(path: &Path) -> io::Result<()> {
        let f = std::fs::OpenOptions::new().write(true).open(path)?;
        let mut returned = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                f.as_raw_handle() as HANDLE,
                FSCTL_SET_SPARSE,
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub(super) fn allocated_size(path: &Path) -> io::Result<u64> {
        let w = wide_path(path);
        let mut high = 0u32;
        let low = unsafe { GetCompressedFileSizeW(w.as_ptr(), &mut high) };
        if low == 0xFFFF_FFFF {
            let e = io::Error::last_os_error();
            if e.raw_os_error().unwrap_or(0) != 0 {
                return Err(e);
            }
        }
        Ok(((high as u64) << 32) | low as u64)
    }

    /// 同卷块克隆。成功时目标数据块直接指向源，不搬字节。
    /// 失败返回 Ok(false)，调用方回退到系统复制。
    pub(super) fn clone_file(src: &Path, dst: &Path, size: u64) -> io::Result<bool> {
        let source = std::fs::File::open(src)?;
        let dest = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dst)?;
        dest.set_len(size)?;
        let data = DUPLICATE_EXTENTS_DATA {
            FileHandle: source.as_raw_handle() as HANDLE,
            SourceFileOffset: 0,
            TargetFileOffset: 0,
            ByteCount: size as i64,
        };
        let mut returned = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                dest.as_raw_handle() as HANDLE,
                FSCTL_DUPLICATE_EXTENTS_TO_FILE,
                &data as *const _ as *const c_void,
                std::mem::size_of::<DUPLICATE_EXTENTS_DATA>() as u32,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        drop(dest);
        if ok == 0 {
            let _ = std::fs::remove_file(dst);
            return Ok(false);
        }
        Ok(true)
    }

    fn nearest_existing(path: &Path) -> PathBuf {
        let mut p = path.to_path_buf();
        loop {
            if p.exists() {
                return p;
            }
            if !p.pop() {
                return PathBuf::from(".");
            }
        }
    }

    fn volume_root(path: &Path) -> Option<Vec<u16>> {
        let existing = nearest_existing(path);
        let w: Vec<u16> = existing
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut buf = vec![0u16; 1024];
        let ok = unsafe { GetVolumePathNameW(w.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
        if ok == 0 {
            None
        } else {
            Some(buf)
        }
    }

    fn seek_penalty(path: &Path) -> Option<bool> {
        let root = volume_root(path)?;
        let mut vol = vec![0u16; 1024];
        let ok = unsafe {
            GetVolumeNameForVolumeMountPointW(root.as_ptr(), vol.as_mut_ptr(), vol.len() as u32)
        };
        if ok == 0 {
            return None;
        }
        let len = vol.iter().position(|&c| c == 0).unwrap_or(vol.len());
        vol.truncate(len);
        while vol.last() == Some(&(b'\\' as u16)) {
            vol.pop();
        }
        vol.push(0);

        let h = unsafe {
            CreateFileW(
                vol.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return None;
        }
        let query = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceSeekPenaltyProperty,
            QueryType: PropertyStandardQuery,
            AdditionalParameters: [0],
        };
        let mut desc = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
        let mut returned = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                h,
                IOCTL_STORAGE_QUERY_PROPERTY,
                &query as *const _ as *const c_void,
                std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
                &mut desc as *mut _ as *mut c_void,
                std::mem::size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        unsafe { CloseHandle(h) };
        if ok == 0 {
            None
        } else {
            Some(desc.IncursSeekPenalty)
        }
    }

    /// 目标盘并发度：机械盘少开线程，SSD/NVMe 多开。
    pub(super) fn recommended_parallelism(path: &Path) -> usize {
        if let Some(root) = volume_root(path) {
            let dt = unsafe { GetDriveTypeW(root.as_ptr()) };
            match dt {
                2 | 4 | 5 => return 2, // removable / remote / cdrom
                6 => return 8,         // ramdisk
                _ => {}
            }
        }
        match seek_penalty(path) {
            Some(true) => 2,
            Some(false) => 8,
            None => 4,
        }
    }
}
/// 逐字节比较两个文件。完全相等返回 true；长度不同直接 false。
pub fn verify_files_equal(
    a: &Path,
    b: &Path,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64),
) -> io::Result<bool> {
    let ma = fs::metadata(a)?;
    let mb = fs::metadata(b)?;
    if ma.len() != mb.len() {
        return Ok(false);
    }
    let mut ra = File::open(a)?;
    let mut rb = File::open(b)?;
    let mut ba = vec![0u8; DEFAULT_BUFFER];
    let mut bb = vec![0u8; DEFAULT_BUFFER];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(interrupted());
        }
        let na = ra.read(&mut ba)?;
        let nb = rb.read(&mut bb)?;
        if na != nb {
            return Ok(false);
        }
        if na == 0 {
            return Ok(true);
        }
        if ba[..na] != bb[..nb] {
            return Ok(false);
        }
        progress(na as u64);
    }
}

#[derive(Default)]
struct Plan {
    dirs: Vec<PathBuf>,
    files: Vec<FileJob>,
    links: Vec<(PathBuf, PathBuf)>,
}

struct FileJob {
    src: PathBuf,
    dst: PathBuf,
    size: u64,
}

/// 扫描一棵树，得到「要建哪些目录、要复制哪些文件、要处理哪些链接」。
/// 只为并行复制准备；单文件复制不需要这一步。
#[cfg(windows)]
fn is_reparse_point(md: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse_point(_md: &fs::Metadata) -> bool {
    false
}

fn build_plan(src: &Path, dst: &Path, plan: &mut Plan, cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(interrupted());
    }
    let smd = fs::symlink_metadata(src)?;
    if smd.file_type().is_symlink() {
        plan.links.push((src.to_path_buf(), dst.to_path_buf()));
        return Ok(());
    }
    // 跳过 junction / reparse point：否则会跟着循环链一直往下走。
    if is_reparse_point(&smd) {
        return Ok(());
    }
    if smd.is_dir() {
        plan.dirs.push(dst.to_path_buf());
        let rd = fs::read_dir(src).map_err(|e| {
            io::Error::new(e.kind(), format!("读取目录 {} 失败：{e}", src.display()))
        })?;
        for entry in rd {
            let entry = entry?;
            build_plan(&entry.path(), &dst.join(entry.file_name()), plan, cancel)?;
        }
    } else {
        plan.files.push(FileJob {
            src: src.to_path_buf(),
            dst: dst.to_path_buf(),
            size: smd.len(),
        });
    }
    Ok(())
}

/// 目录并行复制。
///
/// 多文件场景的瓶颈是每个文件的元数据/系统调用，而不是单块缓冲区大小。
/// 所以先扫一遍建计划，再让多个 worker 各搬一个文件。注意：
///
/// - 单个大文件仍然只用一个 worker，不会切片并行。
/// - 机械硬盘上线程太多会互相抢磁头；默认 4，可按设备调整。
/// - 某个文件失败不会终止整批；最后汇总错误。
pub fn copy_path_parallel(
    src: &Path,
    dst: &Path,
    opts: Options,
    cancel: &AtomicBool,
    phase: &(dyn Fn(Phase) + Sync),
    progress: &(dyn Fn(u64) + Sync),
    verify_progress: &(dyn Fn(u64) + Sync),
) -> io::Result<()> {
    let opts = opts.normalized();
    let mut plan = Plan::default();
    build_plan(src, dst, &mut plan, cancel)?;

    let Plan { dirs, files, links } = plan;
    for d in &dirs {
        fs::create_dir_all(d).map_err(|e| {
            io::Error::new(e.kind(), format!("创建目录 {} 失败：{e}", d.display()))
        })?;
    }

    let total_size: u64 = files.iter().map(|f| f.size).sum();
    let threads = resolved_parallelism(dst, opts.parallelism, files.len(), total_size);
    let queue = Mutex::new(files.into_iter().collect::<VecDeque<FileJob>>());
    let errors: Mutex<Vec<String>> = Mutex::new(Vec::new());

    std::thread::scope(|scope| {
        for _ in 0..threads {
            let _ = scope.spawn(|| loop {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let job = {
                    let Ok(mut q) = queue.lock() else { break };
                    q.pop_front()
                };
                let Some(job) = job else { break };
                let ph = |p| phase(p);
                let cb = |n| progress(n);
                let vcb = |n| verify_progress(n);
                if let Err(e) = copy_file(
                    &job.src,
                    &job.dst,
                    job.size,
                    opts,
                    cancel,
                    &ph,
                    &cb,
                    &vcb,
                ) {
                    if e.kind() == io::ErrorKind::Interrupted {
                        cancel.store(true, Ordering::Relaxed);
                        break;
                    }
                    if let Ok(mut errs) = errors.lock() {
                        errs.push(format!("{}：{e}", job.src.display()));
                    }
                }
            });
        }
    });

    if cancel.load(Ordering::Relaxed) {
        return Err(interrupted());
    }
    // 链接很少，串行处理即可。
    for (s, d) in links {
        let ph = |p| phase(p);
        let cb = |n| progress(n);
        let vcb = |n| verify_progress(n);
        copy_path(&s, &d, opts, cancel, &ph, &cb, &vcb)?;
    }

    if let Ok(errs) = errors.into_inner() {
        if !errs.is_empty() {
            return Err(io::Error::other(format!(
                "{} 个文件失败，首个：{}",
                errs.len(),
                errs[0]
            )));
        }
    }
    Ok(())
}
/// 移动一个文件或目录。同卷是改名；跨卷退回复制到 `.part` + 改名 + 删源。
#[allow(clippy::too_many_arguments)]
pub fn move_path(
    src: &Path,
    dst: &Path,
    opts: Options,
    cancel: &AtomicBool,
    phase: &dyn Fn(Phase),
    progress: &dyn Fn(u64),
    verify_progress: &dyn Fn(u64),
) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(interrupted());
    }
    match fs::rename(src, dst) {
        Ok(()) => {
            if let Ok(md) = fs::metadata(dst) {
                if md.is_file() {
                    progress(md.len());
                }
            }
            Ok(())
        }
        Err(e) if is_cross_device(&e) => {
            // 先写到目标卷上的 .part，复制成功后再原子改名，最后才删源。
            // 这样第 80% 断电时，源仍然完好。
            //
            // 跨卷移动是破坏性操作：这里强制走校验模式。用户看到的「快速」
            // 可以接受复制不逐字节比，但不能接受「源已经删了，目标却坏了」。
            let opts = if opts.mode == CopyMode::Fast {
                Options {
                    mode: CopyMode::Verify,
                    ..opts
                }
            } else {
                opts
            };
            let tmp = part_path(dst);
            let _ = fs::remove_file(&tmp);
            copy_path(src, &tmp, opts, cancel, phase, progress, verify_progress)?;
            if let Err(e) = fs::rename(&tmp, dst) {
                let _ = remove_path(&tmp);
                return Err(e);
            }
            remove_path(src)
        }
        Err(e) => Err(e),
    }
}

fn is_cross_device(e: &io::Error) -> bool {
    #[cfg(unix)]
    {
        // EXDEV
        e.raw_os_error() == Some(18)
    }
    #[cfg(windows)]
    {
        // ERROR_NOT_SAME_DEVICE
        e.raw_os_error() == Some(17)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = e;
        false
    }
}

fn part_path(dst: &Path) -> PathBuf {
    let mut s = dst.as_os_str().to_os_string();
    s.push(format!(".part-{}", std::process::id()));
    PathBuf::from(s)
}

/// 删除文件或整个目录。
pub fn remove_path(p: &Path) -> io::Result<()> {
    let md = fs::symlink_metadata(p)?;
    if md.is_dir() {
        fs::remove_dir_all(p)
    } else {
        fs::remove_file(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "skyarc-transfer-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn copy(src: &Path, dst: &Path, opts: Options) -> (u64, bool) {
        let cancel = AtomicBool::new(false);
        let seen = AtomicU64::new(0);
        let seen2 = &seen;
        let r = copy_path(
            src,
            dst,
            opts,
            &cancel,
            &|_| {},
            &|n| {
                seen2.fetch_add(n, Ordering::Relaxed);
            },
            &|_| {},
        );
        (seen.load(Ordering::Relaxed), r.is_ok())
    }

    #[test]
    fn large_file_fast_mode_is_byte_identical() {
        let d = scratch("large");
        let src = d.join("big.bin");
        let dst = d.join("big-copy.bin");
        let n = (PACED_ABOVE + (1 << 20)) as usize;
        let data: Vec<u8> = (0..n).map(|i| ((i * 31 + 7) % 251) as u8).collect();
        fs::write(&src, &data).unwrap();

        let (seen, ok) = copy(&src, &dst, Options::fast());
        assert!(ok);
        assert_eq!(seen, n as u64);
        assert_eq!(fs::read(&dst).unwrap(), data);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn verify_mode_works_for_small_and_large() {
        let d = scratch("verify");
        for (name, n) in [("small.txt", 123usize), ("big.bin", (PACED_ABOVE + 1024) as usize)] {
            let src = d.join(name);
            let dst = d.join(format!("{name}.copy"));
            fs::write(&src, vec![7u8; n]).unwrap();
            let (seen, ok) = copy(&src, &dst, Options::verify());
            assert!(ok, "{name} 复制/校验失败");
            assert_eq!(seen, n as u64);
            assert!(verify_files_equal(&src, &dst, &AtomicBool::new(false), &|_| {}).unwrap());
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn directory_copy_is_recursive() {
        let d = scratch("dir");
        let src = d.join("src");
        let dst = d.join("dst");
        fs::create_dir_all(src.join("nested")).unwrap();
        fs::write(src.join("a.txt"), b"A").unwrap();
        fs::write(src.join("nested/b.txt"), b"B").unwrap();

        let (_, ok) = copy(&src, &dst, Options::fast());
        assert!(ok);
        assert_eq!(fs::read(dst.join("a.txt")).unwrap(), b"A");
        assert_eq!(fs::read(dst.join("nested/b.txt")).unwrap(), b"B");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn cancel_leaves_nothing_behind() {
        let d = scratch("cancel");
        let src = d.join("big.bin");
        let dst = d.join("big-copy.bin");
        fs::write(&src, vec![3u8; (PACED_ABOVE + 1024) as usize]).unwrap();

        let cancel = AtomicBool::new(true);
        let r = copy_path(
            &src,
            &dst,
            Options::fast(),
            &cancel,
            &|_| {},
            &|_| {},
            &|_| {},
        );
        assert!(r.is_err());
        assert!(!dst.exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn move_same_volume_removes_source() {
        let d = scratch("move");
        let a = d.join("a.txt");
        let b = d.join("b.txt");
        fs::write(&a, b"X").unwrap();
        let cancel = AtomicBool::new(false);
        move_path(
            &a,
            &b,
            Options::fast(),
            &cancel,
            &|_| {},
            &|_| {},
            &|_| {},
        )
        .unwrap();
        assert!(!a.exists());
        assert_eq!(fs::read(&b).unwrap(), b"X");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn verify_detects_difference() {
        let d = scratch("diff");
        let a = d.join("a");
        let b = d.join("b");
        fs::write(&a, b"abc").unwrap();
        fs::write(&b, b"abd").unwrap();
        assert!(!verify_files_equal(&a, &b, &AtomicBool::new(false), &|_| {}).unwrap());
        let _ = fs::remove_dir_all(&d);
    }
    #[test]
    fn parallel_directory_copy_copies_all_files() {
        let d = scratch("parallel");
        let src = d.join("src");
        let dst = d.join("dst");
        fs::create_dir_all(&src).unwrap();
        for i in 0..100u32 {
            fs::write(src.join(format!("f-{i:03}.bin")), vec![(i % 251) as u8; 64 * 1024]).unwrap();
        }
        let cancel = AtomicBool::new(false);
        let opts = Options {
            parallelism: 4,
            ..Options::fast()
        };
        copy_path_parallel(
            &src,
            &dst,
            opts,
            &cancel,
            &|_| {},
            &|_| {},
            &|_| {},
        )
        .unwrap();
        for i in 0..100u32 {
            let got = fs::read(dst.join(format!("f-{i:03}.bin"))).unwrap();
            assert_eq!(got, vec![(i % 251) as u8; 64 * 1024]);
        }
        let _ = fs::remove_dir_all(&d);
    }
    #[test]
    fn verify_mode_handles_readonly_source() {
        let d = scratch("readonly");
        let src = d.join("ro.bin");
        let dst = d.join("ro-copy.bin");
        fs::write(&src, vec![9u8; (PACED_ABOVE + 1024) as usize]).unwrap();
        let mut p = fs::metadata(&src).unwrap().permissions();
        p.set_readonly(true);
        fs::set_permissions(&src, p).unwrap();

        let cancel = AtomicBool::new(false);
        let r = copy_path(
            &src,
            &dst,
            Options::verify(),
            &cancel,
            &|_| {},
            &|_| {},
            &|_| {},
        );
        let _ = fs::remove_dir_all(&d);
        assert!(r.is_ok(), "{r:?}");
    }
    #[test]
    fn auto_parallelism_is_sane() {
        let n = auto_parallelism(&std::env::temp_dir());
        assert!((1..=16).contains(&n), "auto_parallelism={n}");
    }
    #[test]
    #[cfg(windows)]
    fn long_path_copy_works() {
        let d = scratch("longpath");
        let mut src_dir = d.join("src");
        let mut dst_dir = d.join("dst");
        for i in 0..6 {
            let seg = format!("long-component-{i}-0123456789abcdef0123456789abcdef");
            src_dir = src_dir.join(&seg);
            dst_dir = dst_dir.join(&seg);
        }
        assert!(src_dir.to_string_lossy().len() > 300, "测试路径不够长");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();
        let src = src_dir.join("payload.bin");
        let dst = dst_dir.join("payload.bin");
        fs::write(&src, vec![5u8; 2 << 20]).unwrap();
        let cancel = AtomicBool::new(false);
        copy_path(
            &src,
            &dst,
            Options::fast(),
            &cancel,
            &|_| {},
            &|_| {},
            &|_| {},
        )
        .unwrap();
        assert_eq!(fs::read(&dst).unwrap().len(), 2 << 20);
        let _ = fs::remove_dir_all(&d);
    }
    #[test]
    #[cfg(windows)]
    fn sparse_file_copy_keeps_data_and_reports_sizes() {
        use std::io::{Seek, SeekFrom, Write};
        let d = scratch("sparse");
        let src = d.join("sparse.bin");
        let dst = d.join("copy.bin");
        fs::write(&src, b"").unwrap();
        native::set_sparse(&src).unwrap();
        {
            let mut f = std::fs::OpenOptions::new().write(true).open(&src).unwrap();
            f.write_all(&[1u8]).unwrap();
            f.seek(SeekFrom::Start(64 << 20)).unwrap();
            f.write_all(&[2u8]).unwrap();
            f.sync_all().unwrap();
        }
        let logical = (64 << 20) + 1;
        let src_alloc = native::allocated_size(&src).unwrap();
        let cancel = AtomicBool::new(false);
        copy_path(&src, &dst, Options::fast(), &cancel, &|_| {}, &|_| {}, &|_| {}).unwrap();
        let dst_alloc = native::allocated_size(&dst).unwrap();
        eprintln!("logical={logical} src_alloc={src_alloc} dst_alloc={dst_alloc}");
        let got = fs::read(&dst).unwrap();
        assert_eq!(got.len() as u64, logical);
        assert_eq!(got[0], 1);
        assert_eq!(got[64 << 20], 2);
        let _ = fs::remove_dir_all(&d);
    }
}