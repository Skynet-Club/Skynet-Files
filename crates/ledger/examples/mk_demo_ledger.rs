//! 造一本演示账本：里面有几个 agent 创建的文件。
//!
//! 为什么需要它：真实的 fanotify 采集器要 root，而演示/截图/回归测试
//! 不能等 root。这个 example 用同样的 `Ledger::event` 写真实格式的事件，
//! 只是把 actor 换成几个 agent 的 exe 和 cgroup——**路径与身份照抄真实目录**，
//! 所以界面上看到的东西和真跑一次是一回事，不是画上去的假数据。
//!
//! 用法：
//!     cargo run -p skyarchive-ledger --example mk_demo_ledger -- /tmp/demo.ndjson

use skyarchive::model::{Action, Actor, FileKey, Observed, Platform, Timestamp};
use skyarchive_ledger::Ledger;

struct Who {
    pid: u32,
    exe: &'static str,
    cgroup: &'static str,
}

const HERMES: Who = Who {
    pid: 4102,
    exe: "/home/skynet/.local/bin/hermes",
    cgroup: "/user.slice/hermes-agent",
};
const OPENCODE: Who = Who {
    pid: 5231,
    exe: "/home/skynet/.opencode/bin/opencode",
    cgroup: "/user.slice/skynet/opencode-session",
};
const CLAUDE: Who = Who {
    pid: 6644,
    exe: "/home/skynet/.local/bin/claude",
    cgroup: "/user.slice/claude-code",
};
const VSCODE: Who = Who {
    pid: 2210,
    exe: "/usr/share/code/code",
    cgroup: "/user.slice/app-gnome-code.scope",
};

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/tmp/skynet-archive-demo.ndjson".to_string());
    let _ = std::fs::remove_file(&out);
    let mut led = Ledger::open(&out).expect("打不开账本");

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0);

    // (谁, 动作, 路径, 第几秒)
    let script: &[(Who, Action, &str, i64)] = &[
        // Hermes 新建并写入的一份周报
        (HERMES, Action::Create, "/home/skynet/项目/周报-2026-W43.md", 0),
        (HERMES, Action::Write, "/home/skynet/项目/周报-2026-W43.md", 1),
        (HERMES, Action::Read, "/home/skynet/项目/周报-2026-W43.md", 2),
        // OpenCode 生成的图片
        (OPENCODE, Action::Create, "/home/skynet/图片/skynet-club-files-logo.svg", 10),
        (OPENCODE, Action::Write, "/home/skynet/图片/skynet-club-files-logo.svg", 11),
        (OPENCODE, Action::Read, "/home/skynet/图片/skynet-club-files-logo.svg", 12),
        // Claude Code 改了一份已有的代码
        (CLAUDE, Action::Write, "/home/skynet/skynet-archive/README.md", 30),
        (CLAUDE, Action::Read, "/home/skynet/skynet-archive/README.md", 31),
        // 人自己用 VSCode 存的文件——同样要能看出「不是 agent 干的」
        (VSCODE, Action::Create, "/home/skynet/笔记/随手记.md", 60),
        (VSCODE, Action::Write, "/home/skynet/笔记/随手记.md", 61),
    ];

    for (i, (who, action, path, secs)) in script.iter().enumerate() {
        let ev = Observed {
            platform: Platform::Linux,
            at: Timestamp {
                boot_id: Some("demo-boot".into()),
                mono_ns: (secs * 1_000_000_000) as u64,
                wall_ns: now + secs * 1_000_000_000,
            },
            actor: Actor {
                pid: who.pid,
                start_time: Some(880_000 + who.pid as u64),
                exe: Some(who.exe.to_string()),
                uid: Some(1000),
                cgroup: Some(who.cgroup.to_string()),
            },
            key: FileKey {
                volume: 64768,
                id: 2_000_000 + i as u64,
            },
            path: Some(path.to_string()),
            action: *action,
            bytes: Some(1024 + i as u64 * 37),
        };
        led.event(ev).expect("写入失败");
    }

    println!("已生成演示账本：{out}（{} 条事件）", script.len());
    println!("用界面打开：");
    println!("  SKYARC_LEDGER={out} SKYARC_START=/home/skynet/项目 ./scripts/run-gui.sh");
}
