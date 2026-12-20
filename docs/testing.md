# 测试与验证

本文区分可重复执行的测试入口、一次版本验收的结果和仍未覆盖的平台边界。临时日志、完整哈希与证据文件保存在本地 `PLAN/`，不作为稳定文档维护。

## 应用检查与测试

在仓库根目录执行：

```powershell
cargo run --manifest-path xtask/Cargo.toml -- check
cargo run --manifest-path xtask/Cargo.toml -- test
```

- `check` 调用 `nsh check app`，执行 Rust cargo check 和 TSX 类型检查。
- `test` 调用 `nsh test app`，先运行 `re4x-native` 的 Rust 测试，再运行 TSX 无头 UI 测试。
- Rust 集成测试使用真实 FFmpeg、模型和测试素材，不以 mock 代替滤镜推理；缺少必要资产时会明确失败。

Rust 测试可以分别执行：

```powershell
cargo test --manifest-path app/ext/re4x-native/Cargo.toml --no-fail-fast
cargo test --manifest-path app/ext/re4x-native/Cargo.toml --lib
cargo test --manifest-path app/ext/re4x-native/Cargo.toml --test real_assets -- --test-threads=1
cargo test --manifest-path xtask/Cargo.toml
```

`--lib` 只运行纯逻辑单元测试；`--test real_assets` 运行真实滤镜与 FFmpeg 集成测试。真实资产测试建议串行执行，避免并发争用 GPU。

## 滤镜专项回归

需要 Python、Pillow、numpy，以及包含当前补丁的 FFmpeg：

```bash
python ffmpeg-realesrgan/tests/test_filter_alpha.py --ffmpeg <ffmpeg> --models tools/models --json <report.json>
python ffmpeg-realesrgan/tests/test_small_input.py --ffmpeg <ffmpeg> --models tools/models --json <report.json>
```

- `test_filter_alpha.py`：18 个 alpha 与像素格式端到端用例。
- `test_small_input.py`：16 个极小或退化输入用例。
- 详细参数和证据格式见源码仓库中的 `ffmpeg-realesrgan/tests/README.md`。

## 主要覆盖范围

- 单图比例放大、目标尺寸 contain/cover、双模型混合及极值比例。
- 批量命名、目录输出、缺文件和空目录处理。
- 视频 MP4/GIF、音频保留、尺寸裁剪、进度和首帧有效性。
- 缺 FFmpeg、缺滤镜时失败，不创建结果目录、不进入旧管线。
- UI 页面切换、输入校验、任务状态、结果动作、缓存清理、主题与拖拽路径。
- xtask 的基线校验、平台文件筛选、归档回读、Linux 权限与干净环境冒烟。

## v3.1.0 本地验收快照

以下是 2026-12-20 的验收结果摘要，不代表其他硬件、驱动或发行版也已通过。

| 平台 | 已通过项目 |
| --- | --- |
| Windows | NSH 检查；xtask test 217 项中 215 passed、0 failed、2 skipped；xtask unit 16 + CLI 16；滤镜专项 18/18 与 16/16；最终 ZIP 冒烟 |
| Linux / WSL2 lavapipe | NSH 检查；Rust lib 142 passed、1 ignored；真实资产 31/31；xtask unit 16 + CLI 19；滤镜专项 18/18 与 16/16；最终 tar.gz 冒烟 |

双平台还对两张真实 128×128 RGBA PNG 验证了 2x 与 4x 输出，透明角和主体均保留。Windows 最终发行包另做了真实 UI 文件选择与 4x 处理检查。

## 已知边界与人工验收

- **Linux 硬件 Vulkan 未通过**：Dozen 硬件后端虽能得到正确推理数值，但退出阶段仍出现 SIGSEGV/core dump；不能把 lavapipe 的结果写成硬件驱动通过。
- **Linux 真实桌面仍需人工验收**：Portal 文件对话框、拖放、`xdg-open`、剪贴板、外链打开、主题与字体需要在真实 GTK 桌面会话检查。
- Xvfb/WSLg 冒烟只能证明特定启动与渲染路径，不能替代完整桌面交互。Xvfb 原生测试驱动末尾仍出现 `host left`，不宣称全部原生 GUI 用例通过。
- `xtask smoke` 只检查干净环境启动、观察期存活和 TCP 监听端口，不验证实际放大质量。
- 其他 Linux 发行版、驱动和硬件性能尚未验证。

发行包的自动冒烟命令与发布前人工检查见 [打包与发布](releasing.md)。
