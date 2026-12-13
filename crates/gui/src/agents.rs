//! 认出「这是哪个 agent」。
//!
//! 为什么需要这一层：账本里存的是事实（某个 pid 在某个 cgroup 下、某个 exe
//! 创建了这个文件），但人看的是名字（「这是 Hermes 建的」还是「这是 OpenCode 建的」）。
//! 这一层就是那张对照表，只做一件事：把事实翻译成名字。
//!
//! 判据的顺序不是随便排的：
//!   1. **cgroup 优先**——它是内核强制的归属，进程改不了自己的 cgroup 名字。
//!      机库启动 agent 时会把它放进 `skynet/<任务名>`，这是最可信的信号。
//!   2. **exe 次之**——只能说明「哪个二进制」，同一个二进制可能是人跑的也可能是 agent
//!      跑的，但至少能说出名字。
//!   3. 都认不出时不做猜测，如实说出 exe 的文件名，或者干脆说不知道。

/// 一个已知的 agent。
pub struct Agent {
    /// 界面上显示的名字。
    pub label: &'static str,
    /// 出现在 cgroup 或 exe 路径里的关键字，全部小写比对。
    pub hints: &'static [&'static str],
}

/// 对照表。加新 agent 只加一行，不要动匹配逻辑。
///
/// 关键字要够「长」：`pi` 这种两个字母的词会误伤 `/usr/bin/pip`、`/opt/pinentry`，
/// 所以 Pi 用的是 `/.pi/` 和 `pi-agent`。
const KNOWN: &[Agent] = &[
    Agent {
        label: "Hermes",
        hints: &["hermes"],
    },
    Agent {
        label: "OpenCode",
        hints: &["opencode"],
    },
    Agent {
        label: "Claude Code",
        hints: &["claude"],
    },
    Agent {
        label: "Codex",
        hints: &["codex"],
    },
    Agent {
        label: "Pi",
        hints: &["/.pi/", "pi-agent"],
    },
    Agent {
        label: "Cursor",
        hints: &["cursor-agent", "/cursor/"],
    },
    Agent {
        label: "Aider",
        hints: &["aider"],
    },
    Agent {
        label: "Gemini CLI",
        hints: &["gemini-cli", "/gemini"],
    },
    Agent {
        label: "Qwen Code",
        hints: &["qwen"],
    },
    Agent {
        label: "Copilot",
        hints: &["copilot"],
    },
];

/// 从 cgroup / exe 里认出 agent。认不出返回 None。
pub fn identify(cgroup: Option<&str>, exe: Option<&str>) -> Option<&'static str> {
    for src in [cgroup, exe].into_iter().flatten() {
        if src.is_empty() {
            continue;
        }
        let s = src.to_ascii_lowercase();
        for a in KNOWN {
            if a.hints.iter().any(|h| s.contains(h)) {
                return Some(a.label);
            }
        }
    }
    None
}

/// 给人看的一句话：谁动了它。
///
/// 认得出 agent 就说 agent 名；认不出就退回 exe 的文件名（`python3`、`cp`）——
/// 说「python3 创建的」比说「未知」有用得多，而且它没有撒谎：
/// 我们确实只知道是那个二进制。
pub fn actor_label(cgroup: Option<&str>, exe: Option<&str>) -> Option<String> {
    if let Some(a) = identify(cgroup, exe) {
        return Some(a.to_string());
    }
    exe.map(|e| e.rsplit('/').next().unwrap_or(e).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_known_agents() {
        assert_eq!(
            identify(None, Some("/home/skynet/.opencode/bin/opencode")),
            Some("OpenCode")
        );
        assert_eq!(identify(None, Some("/usr/local/bin/hermes")), Some("Hermes"));
        assert_eq!(identify(None, Some("/home/x/.pi/agent/pi")), Some("Pi"));
    }

    /// cgroup 比 exe 可信：同一个 python3 二进制，cgroup 能区分是谁在跑它。
    #[test]
    fn cgroup_wins_over_exe() {
        assert_eq!(
            identify(Some("/system.slice/skynet/opencode-session"), Some("/usr/bin/python3")),
            Some("OpenCode")
        );
    }

    /// `pi` 不能误伤 pip：两个字母的关键字必须带边界。
    #[test]
    fn does_not_match_pip() {
        assert_eq!(identify(None, Some("/usr/bin/pip3")), None);
        assert_eq!(identify(None, Some("/usr/bin/pinentry")), None);
    }

    #[test]
    fn falls_back_to_exe_basename() {
        assert_eq!(
            actor_label(None, Some("/usr/bin/python3")),
            Some("python3".to_string())
        );
        assert_eq!(actor_label(None, None), None);
    }
}
