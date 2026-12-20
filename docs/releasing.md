# 打包与发布

`xtask/` 是独立 Rust 二进制，不依赖应用 crate，统一处理版本、NSH 构建、工具校验、发行目录组装、归档回读和冒烟检查。

## 命令总览

在仓库根目录执行。下文将 `cargo run --manifest-path xtask/Cargo.toml -- <命令>` 简写为 `xtask <命令>`。

```powershell
cargo run --manifest-path xtask/Cargo.toml -- check [ARGS...]
cargo run --manifest-path xtask/Cargo.toml -- test [ARGS...]
cargo run --manifest-path xtask/Cargo.toml -- package [--target windows|linux] [--skip-build] [--extreme] [--upx <upx.exe>]
cargo run --manifest-path xtask/Cargo.toml -- smoke [--target windows|linux] [--archive <file>|--zip <zip>] [--wait 4] [--keep]
cargo run --manifest-path xtask/Cargo.toml -- version [X.Y.Z] [--build N]
```

`--target` 省略时使用宿主平台。`--extreme` 和 `--upx` 仅适用于 Windows。

## 版本号

`app/nsh.json` 的顶层 `version` 与 `build` 是唯一真源。Rust `build.rs` 在编译时读取版本，应用关于页和侧栏从后端 `AppInfo.version` 获取版本，不在界面中另写一份。

| 命令 | 作用 |
| --- | --- |
| `xtask version` | 打印当前版本 |
| `xtask version X.Y.Z` | 设置版本并自动将 build 加 1 |
| `xtask version --build N` | 只设置 build |
| `xtask version X.Y.Z --build N` | 同时设置版本与 build |

版本号只接受三段数字。修改版本后，还需手动同步 `RELEASE_INFO.txt`、`CHANGELOG.md` 和发布说明。

## 发行产物

| 目标 | 发行目录 | 归档 | NSH 输出目录 |
| --- | --- | --- | --- |
| Windows | `release/RE4x-SD-Enhance-v<版本>-windows-<架构>/` | 同名 `.zip` | `release/.nsh-out` |
| Linux | `release/RE4x-SD-Enhance-v<版本>-linux-<架构>/` | 同名 `.tar.gz` | `release/.nsh-out-linux` |

归档顶层目录与发行目录同名。Linux 主程序为 NSH 生成的无扩展名 `RE4xSDEnhance`，不会由 xtask 重命名。

## package 流程

### 1. 构建或复用应用

默认清空对应目标的 NSH 输出目录并运行 `nsh package`。完整构建必须在对应宿主执行：Windows 包在 Windows 构建，Linux 包在 Linux 或合适的 WSL2 环境构建。

`--skip-build` 不调用 NSH，直接复用已有输出，适合只改文档后的重新组装或跨宿主组装。它会检查 NSH 输出中的应用版本并在不一致时警告；代码变更后不应使用此选项。

Windows 构建会为该次子进程设置 runner 的 panic=abort 和 opt-level=z，以减小 release runner。其代价是原生模块 panic 会直接结束进程，而不是转换为 Promise 拒绝；debug check/test 不受该设置影响。

### 2. 校验并复制 tools

- 优先读取 `PLAN/tools-baseline.sha256`，缺失时使用内置的 `xtask/tools-baseline.sha256`；两者不一致时以 PLAN 为准并警告需要同步。
- Windows 只收集 `tools/ffmpeg.exe` 与 `tools/models/`；Linux 将 `tools/linux/ffmpeg` 映射为发行包中的 `tools/ffmpeg`，并收集相同模型。
- 源文件与落盘文件都按 SHA-256 校验，缺失或不匹配会停止打包。
- 另一平台或已退役工具的基线条目不会混入当前发行包。

### 3. 组装并审计发行目录

- 复制 NSH 应用目录、本目标工具、模型、`README.md`、`LICENSE`、`RELEASE_INFO.txt`、存在时的 `CHANGELOG.md`，以及存在时的整个 `docs/` 目录。
- Windows 剔除本应用未使用的 shader compiler 文件；若以后引入 shader，必须同步调整这项排除列表。
- 审计会拒绝 Windows 包中的 Linux 暂存工具和旧独立引擎，也会拒绝 Linux 包中的 `.exe`、`.dll` 与 `tools/linux/`。
- `RELEASE_INFO.txt` 未包含当前版本时只警告，发布维护者需手动修正。

### 4. 写归档并回读

- Windows 使用 deflate ZIP；条目必须位于唯一顶层目录，且路径合法。
- Linux 使用 tar + gzip，只写普通文件，不写链接或特殊文件。
- Linux 主程序与 `tools/ffmpeg` 固定为 0755，其他普通文件固定为 0644，避免继承 WSL DrvFS 的 0777。
- 写出后回读条目、类型、路径和内容，与组装目录核对，并打印归档大小和 SHA-256。

## Windows 可选体积优化

```powershell
cargo run --manifest-path xtask/Cargo.toml -- package --target windows --extreme --upx "<已核验的 upx.exe 路径>"
```

- `--extreme` 生成仅保留当前应用所需能力的本地 runner，并复制图标、版本和清单资源；不能与 `--skip-build` 同用。以后加入网络、SVG 或 shader 功能时必须重新评估裁剪列表。
- `--upx` 使用 `--ultra-brute --lzma --compress-icons=2`，通过 UPX 自检且确认体积变小后才原子替换主程序。不要使用会丢失首组图标的 `--compress-icons=3`。
- 压缩可能增加启动解压内存或触发安全软件误报，必须对最终 ZIP 解出的程序重新做真机验收。

## smoke 自动冒烟

```powershell
cargo run --manifest-path xtask/Cargo.toml -- smoke --target windows --wait 4
cargo run --manifest-path xtask/Cargo.toml -- smoke --target linux --wait 4
```

冒烟流程：

1. 将归档解压到新的临时目录，校验条目路径与文件类型。
2. 以解压根为工作目录，使用精简 PATH 启动主程序，并移除开发用环境变量。
3. 默认观察 4 秒，进程提前退出即失败；`--wait` 可设置为 1–120 秒。
4. Windows 通过 netstat、Linux 通过 `/proc` 检查该进程是否监听 TCP 端口。
5. 报告日志是否生成，结束进程及进程组，并清理临时目录；`--keep` 可保留现场。

`[smoke] PASS` 只代表启动、观察期存活和无监听端口，不代表图片/视频功能、对话框或桌面集成已验收。

## 发布流程

1. **更新说明**：维护 `CHANGELOG.md` 顶部的未发布小节，并按源码仓库中的 `release-template.md` 准备 `release/vX.Y.Z-notes.md`，替换 `{{TAG}}`、`{{PREV_TAG}}`、`{{FIXES}}`，不要写虚假日期。
2. **确定版本**：运行 `xtask version X.Y.Z`，同步根 README 的发布状态、`RELEASE_INFO.txt` 与更新日志。
3. **检查与测试**：在对应平台运行 `xtask check`、`xtask test`、必要的 Rust/滤镜专项测试，全部通过后再打包。
4. **构建发行包**：分别在 Windows 和 Linux 宿主运行 `xtask package --target <平台>`，记录最终归档大小与 SHA-256。
5. **自动冒烟**：分别运行 `xtask smoke --target <平台>`；失败时可用 `--keep` 保留现场。
6. **人工验收**：Windows 覆盖四种任务模式、图片双模型与尺寸模式、真实对话框和关闭清理；Linux 在真实 GTK 桌面覆盖窗口、Portal 对话框、拖放、`xdg-open`、主题和子进程清理。
7. **提交并发布**：由维护者提交、创建并推送 `vX.Y.Z` 标签，再上传对应平台归档和发布说明。

GitHub CLI 示例：

```powershell
gh release create vX.Y.Z release/RE4x-SD-Enhance-vX.Y.Z-windows-x86_64.zip release/RE4x-SD-Enhance-vX.Y.Z-linux-x86_64.tar.gz --repo hu568/RE4x --title "RE4x SD Enhance vX.Y.Z" --notes-file release/vX.Y.Z-notes.md
```

当前 v3.1.0 仍处于本地验收阶段；除非维护者明确决定发布，否则不要提交、推送或创建 GitHub Release。
