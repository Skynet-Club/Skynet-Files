//! 本地时间。不引 chrono——这里只需要六个数字。
//!
//! 为什么单独一个模块：`localtime_r` 是 POSIX 的，Windows 上叫 `localtime_s`
//! 而且**参数顺序是反的**（先给输出、再给时间）。直接调 libc::localtime_r
//! 在 Windows 上不是「行为不同」，是链接期找不到符号——交叉编译才发现。
//!
//! 另外别自己声明 `struct tm`：glibc 的那个在标准 9 个字段之后还有
//! `tm_gmtoff` / `tm_zone`，只声明 9 个字段交给 C 库去写就是缓冲区溢出。
//! 用 libc crate 给的那个，各平台各自完整。

/// 本地时间的六个数字。只到秒——账本里存的是纳秒，格式化给人看不需要。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

/// 把 unix 秒换成**本地**时间。
///
/// 本地而不是 UTC：文件名按天分卷、界面写「10-26 14:32」，用户看的是自己的钟。
/// 用 UTC 的话，中国时区凌晨 0 点到 8 点之间记的东西会落在前一天的卷里。
pub fn localtime(secs: i64) -> LocalTime {
    unsafe {
        let t = secs as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();

        #[cfg(unix)]
        {
            libc::localtime_r(&t, &mut tm);
        }
        #[cfg(windows)]
        {
            // 注意参数顺序：localtime_s(输出, 输入)，和 POSIX 的正好相反。
            libc::localtime_s(&mut tm, &t);
        }
        #[cfg(not(any(unix, windows)))]
        {
            // 其它平台没验证过，退回 UTC —— 时间会偏，但不会崩。
            // 写在这里而不是留个未实现的 panic：账本分卷错一天，
            // 比程序直接退出好查得多。
            libc::gmtime_r(&t, &mut tm);
        }

        LocalTime {
            year: tm.tm_year + 1900,
            month: (tm.tm_mon + 1) as u32,
            day: tm.tm_mday as u32,
            hour: tm.tm_hour as u32,
            minute: tm.tm_min as u32,
            second: tm.tm_sec as u32,
        }
    }
}

/// 当前本地时间。
pub fn now() -> LocalTime {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    localtime(secs)
}

impl LocalTime {
    /// `YYYY-MM-DD`，给按天分卷用。
    pub fn ymd(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// `MM-DD HH:MM`，给人看。
    pub fn short(&self) -> String {
        format!("{:02}-{:02} {:02}:{:02}", self.month, self.day, self.hour, self.minute)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_is_1970_in_every_timezone() {
        // 1970-01-01 00:00 UTC 在东八区是当天 08:00，在西半球可能还是前一天。
        // 所以不能断言年月日，只能断言「拿得到且不离谱」。
        let t = localtime(0);
        assert!((1969..=1970).contains(&t.year), "year={}", t.year);
        assert!((1..=12).contains(&t.month));
        assert!((1..=31).contains(&t.day));
    }

    #[test]
    fn formats_are_zero_padded() {
        let t = LocalTime {
            year: 2026,
            month: 3,
            day: 7,
            hour: 9,
            minute: 5,
            second: 0,
        };
        assert_eq!(t.ymd(), "2026-03-07");
        assert_eq!(t.short(), "03-07 09:05");
    }

    #[test]
    fn now_is_sane() {
        let t = now();
        assert!(t.year >= 2024, "系统时间明显不对：{}", t.year);
    }
}
