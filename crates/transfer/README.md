# skyarchive-transfer

天网·文件管理器的搬运引擎。只做文件复制/移动，不依赖界面。

## 两条路径

| 模式 | 行为 | 用途 |
|---|---|---|
| `Fast`（默认） | 系统原生复制 / 块克隆 / 稀疏复制；只核对大小 | 日常复制/移动 |
| `Verify` | 复制完逐字节比较源和目标 | 需要证明搬对了 |

环境变量：

- `SKYARC_VERIFY=1`：界面里的搬运切到校验模式
- `SKYARC_COPY_THREADS=N`：并发线程数。`0`/不设 = 自动判断，范围 1～64

自动并发：

- 机械盘 / 移动盘 / 网络盘：2
- SSD / NVMe：8
- 大量小文件（平均 < 1 MiB）：最多 4
- 单个大文件：1（不切片并行）

## 已实现

- Windows `CopyFileExW`，保留进度/取消，失败回退手写循环
- Windows 长路径（`\\?\`）
- Windows 稀疏文件：只复制已分配区段，避免把洞写成实心零
- 同卷块克隆：Windows `FSCTL_DUPLICATE_EXTENTS_TO_FILE`，Linux `FICLONE`
- 跨卷移动强制校验，避免删源后才发现目标坏了
- 目录内多文件有界并发
- 目标已存在不覆盖
- 只读源文件的校验模式

## 基准

```bash
cargo run --release --bin transfer-bench -- --size-mb 2048 --threads 0
cargo run --release --bin transfer-bench -- --files 20000 --file-kb 4 --threads 0
cargo run --release --bin transfer-bench -- --files 20 --file-kb 262144 --threads 0
cargo run --release --bin transfer-bench -- --size-mb 1024 --dir D:\bench --keep
```

`--dir` 用来指定真实磁盘；`--keep` 保留测试文件。

本机（Windows，临时/真实路径，页缓存参与）实测：

| 场景 | 线程 | 结果 |
|---|---:|---:|
| 5000 × 4 KB，Fast | 4 | ~2900 files/s |
| 5000 × 4 KB，Verify | 4 | ~1050 files/s |
| 20000 × 4 KB，Fast | 4 | ~3040 files/s |
| 20 × 256 MB，Fast | 8 | ~2297 MiB/s |
| 1 × 1 GB，Fast | 1 | ~1030 MiB/s |
| 1 × 2 GB，Fast | 1 | ~1888 MiB/s |
| 1 × 1 GB，Verify | 1 | ~1135 MiB/s |

注意：这些数字仍受页缓存影响；真正的冷缓存测试需要 `EmptyStandbyList`/RAMMap 或重启后运行，当前环境没有管理员权限。

## 尚未验证

- 网络共享（SMB）上的 `CopyFileExW` 与块克隆回退
- ReFS 上的块克隆成功率
- 完整 GUI 构建（当前离线依赖缓存不完整）