#!/usr/bin/env bash
# 装一次，之后就再也不用管记账了。
#
# 这个脚本要做两件事，都要 root：
#   1. 给采集器二进制挂上 cap_sys_admin（fanotify 的 FAN_MARK_MOUNT 需要它）
#   2. 装一个 systemd user 服务，开机自启、挂了自愈
#
# 之后「启不启用记账」就不再是权限问题了——是界面上的一个开关。
set -euo pipefail

BIN="$HOME/.local/bin/skyarc-collect"
LEDGER="$HOME/.local/share/skynet-archive"
UNIT_DIR="$HOME/.config/systemd/user"
# 必须 readlink -f：这个脚本被软链成 ~/.local/bin/skyarc-setup 来跑，
# 而 BASH_SOURCE[0] 只给软链本身，dirname 不会跟过去——
# 于是 REPO 会算成 ~/.local，单元文件就找不到了。
SELF="$(readlink -f "${BASH_SOURCE[0]}")"
REPO="$(cd "$(dirname "$SELF")/.." && pwd)"

say() { printf '\n\033[1m%s\033[0m\n' "$*"; }
die() { printf '\n\033[31m%s\033[0m\n' "$*" >&2; exit 1; }

# 提权跑一条命令。
#
# 为什么优先 pkexec 而不是 sudo：这台机器（以及 Ubuntu 25.10 之后）
# 用的是 **sudo-rs**，Rust 重写的 sudo。它对 `cap_sys_admin+ep` 这种
# 带加号的参数解析不对，setcap 收到的第一个参数变成了 "setcap" 自己，
# 于是报「Invalid file 'setcap' for capability operation」。
#
# pkexec 走 polkit，和 sudo 的参数解析完全无关，桌面上会弹图形密码框。
run_root() {
    # 不检测 DISPLAY：pkexec 自己会找 polkit agent。
    # 检测了反而会把「终端里没有 DISPLAY 但桌面在跑」的情况判错。
    if command -v pkexec >/dev/null 2>&1; then
        echo "  \$ pkexec $*"
        pkexec "$@"
        return $?
    fi
    echo "  \$ sudo $*"
    sudo "$@"
}

[ -x "$BIN" ] || die "找不到 $BIN。先 cargo build --release --bin skyarc-collect 并软链过来。"

# 记账范围：只记用户自己的东西。系统目录不在里面——
# 那些一秒几百条，记下来只会把账本撑爆，还淹掉真正关心的事。
PATHS=()
# 不含 ~/.hermes：那里 99.8% 是 agent 自己的运行时噪音（见 default_scope 的注释）
for d in "$HOME/文档" "$HOME/项目" "$HOME/下载" "$HOME/桌面" "$HOME/Documents" "$HOME/Downloads" "$HOME/Desktop"; do
    [ -d "$d" ] && PATHS+=("$d")
done
[ ${#PATHS[@]} -gt 0 ] || die "一个要记的目录都没有，先建一个（比如 ~/文档）"
JOINED="$(IFS=:; echo "${PATHS[*]}")"

# 已经有 scope 文件就以它为准：用户可能在界面里改过。
# 不用它的话，界面里改的范围会被这个脚本默默覆盖回默认值。
SCOPE_FILE="$LEDGER/scope"
mkdir -p "$LEDGER"
if [ -s "$SCOPE_FILE" ]; then
    SAVED="$(grep -v '^[[:space:]]*#' "$SCOPE_FILE" | grep -v '^[[:space:]]*$' | paste -sd:)"
    if [ -n "$SAVED" ]; then
        echo "用界面里保存的范围：$SAVED"
        JOINED="$SAVED"
    fi
else
    echo "记账范围（默认）：$JOINED"
    printf '%s\n' "${PATHS[@]}" > "$SCOPE_FILE"
fi

say "一、给采集器挂权限"
echo "  需要 cap_sys_admin。它只让程序监听文件事件，不给别的权利。"
echo "  挂在**文件**上：文件被替换，能力就没了（这是好事）。"
REAL_BIN="$(readlink -f "$BIN")"
[ -x "$REAL_BIN" ] || die "$BIN 指向的 $REAL_BIN 不可执行"
if getcap "$REAL_BIN" 2>/dev/null | grep -q cap_sys_admin; then
    echo "  已经挂过了，跳过（不用再输密码）"
elif ! run_root /usr/sbin/setcap cap_sys_admin+ep "$REAL_BIN"; then
    cat <<EOF

setcap 没成功。按顺序试：

  1. 手动跑一次，看真实报错：
       pkexec /usr/sbin/setcap cap_sys_admin+ep '$REAL_BIN'

  2. 还报「Invalid file 'setcap'」，说明提权工具把参数弄乱了。
     绕开它们，直接用 root shell：
       su -c "/usr/sbin/setcap cap_sys_admin+ep '$REAL_BIN'"

  3. 确认能力挂上了：
       getcap '$REAL_BIN'
     应该看到：cap_sys_admin=ep
EOF
    die "停下来，别继续"
fi
echo "  当前：$(getcap "$REAL_BIN" 2>/dev/null || echo '（getcap 没读到，但 setcap 成功了）')"

say "二、装 user 服务"
mkdir -p "$UNIT_DIR" "$LEDGER"
sed -e "s#%h/文档:%h/项目:%h/下载:%h/桌面:%h/.hermes#$JOINED#" \
    "$REPO/systemd/skyarc-collect.service" > "$UNIT_DIR/skyarc-collect.service"
echo "  写到 $UNIT_DIR/skyarc-collect.service"
echo "  记账范围：$JOINED"

systemctl --user daemon-reload
systemctl --user enable --now skyarc-collect.service

# 用户没登录时也要跑：记账不该因为「没打开终端」就停。
# 这一步要 root，不想开可以 SKIP_LINGER=1。
if [ "${SKIP_LINGER:-0}" != "1" ]; then
    say "三、允许未登录时也记账"
    run_root loginctl enable-linger "$USER" || echo "  跳过（登录后才开始记）"
fi

sleep 2
say "四、现状"
systemctl --user --no-pager status skyarc-collect.service || true
echo
echo "账本目录：$LEDGER"
ls -la "$LEDGER" 2>/dev/null || true
echo
echo "日志：journalctl --user -u skyarc-collect -f"
echo "停止：systemctl --user stop skyarc-collect"
echo "开机也不启动：systemctl --user disable skyarc-collect"
