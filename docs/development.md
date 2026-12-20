# 开发指南

本文面向从源码运行或修改 RE4x 的开发者。普通发行包用户只需阅读 [使用说明](usage.md)。

## 技术栈

- Native Shell（NSH）0.10.1，运行 TSX 原生界面；`app/nsh.json` 约束版本范围为 `>=0.10.1, <0.11`。
- Rust 原生模块 `app/ext/re4x-native`，通过 nshm 暴露业务 API。
- 独立 Rust 工具 `xtask/`，统一封装检查、测试、版本、打包与冒烟。
- 自构建 FFmpeg 9.0，内嵌 Real-ESRGAN · ncnn-Vulkan 的 `realesrgan` 滤镜。

界面不使用 React、Vue、DOM、HTML 或 WebView，应用运行时也不需要 Node 或 Python。

## 构建环境

### Windows

- NSH 0.10.1。xtask 依次查找 `NSH` 环境变量、`%LOCALAPPDATA%\nsh\bin\nsh.exe`，再查找 PATH 中的 `nsh.exe` 或 `nsh`。
- Rust MSVC 工具链、Visual Studio Build Tools（C++）与 Windows SDK。
- 每次打开会调用 NSH 的 PowerShell 会话，先确保 Cargo 在 PATH 中：

```powershell
$env:Path = (Join-Path $env:USERPROFILE '.cargo\bin') + ';' + $env:Path
```

- 自行构建带滤镜的 FFmpeg 还需要 MSYS2 ucrt64、x264、nasm、pkgconf、Vulkan headers/loader、glslang 与 CMake。准备与构建入口见源码仓库中的 `ffmpeg-realesrgan/README.md`；完整 configure 白名单以 `ffmpeg-realesrgan/build_filter.sh` 和 `ffmpeg-realesrgan/linux/build-linux.sh` 为准。

### Linux / WSL2

- NSH 0.10.1 与 Rust 稳定版工具链，`cargo`、`rustc` 需在 PATH 中。
- GTK 4.14+ 开发包与 Clang，Ubuntu/Debian 通常使用 `libgtk-4-dev clang`。
- NSH 官方通用构建清单还列出 Pango 和 WebKitGTK 6.0 开发包；RE4x 不使用 WebView，实际 runner 不链接 WebKitGTK。
- 构建 Linux FFmpeg 需要 Clang、CMake、nasm、pkg-config、Vulkan 开发包和 glslang 等。构建脚本会准备部分私有依赖，无需 root。

## 准备 tools/

Git 仓库不跟踪 FFmpeg、模型等大型二进制。从源码运行前，需要准备以下布局：

```text
tools/
├── ffmpeg.exe              # Windows 自构建 FFmpeg，含 realesrgan 滤镜
├── linux/ffmpeg            # Linux 构建暂存；打包时映射为 tools/ffmpeg
└── models/
    ├── realesrgan-x4plus-anime.param / .bin
    ├── realesrgan-x4plus.param / .bin
    ├── spanv2.param / .bin
    └── realesr-animevideov3-x4.param / .bin
```

模型可直接从完整发行包复制，两平台共用。`.param` 与 `.bin` 必须成对；应用会自动发现 `tools/models/*.param`。可选的 `ffprobe` 用于视频信息探测，缺失时会回退到 `ffmpeg -i`，不属于启动必需项。

### Windows FFmpeg

在 MSYS2 ucrt64 环境中按源码仓库的滤镜构建说明执行：

```bash
RE4X_REPO="$PWD" bash ffmpeg-realesrgan/build_filter.sh
```

将构建产物放为 `tools/ffmpeg.exe`。请使用包含当前滤镜补丁的源码，不要用普通 FFmpeg 替代。

### Linux FFmpeg

在 Linux 或 WSL2 Ubuntu 24.04 的仓库根目录执行：

```bash
bash ffmpeg-realesrgan/linux/build-linux.sh --rebuild-ncnn --stage
```

- 默认产物位于 `~/re4x-linux-build/out/ffmpeg`。
- `--stage` 将产物及校验文件暂存到 `tools/linux/`。
- `--rebuild-ncnn` 重新构建静态 ncnn 与 glslang。
- 在 Linux 上运行 `ffmpeg-realesrgan/build_filter.sh` 会自动转调 Linux 构建脚本。

详细构建输入和脚本参数以源码仓库中的 `ffmpeg-realesrgan/linux/build-linux.sh` 头注释为准。

## 常用命令

所有命令均在仓库根目录执行。下文将 `cargo run --manifest-path xtask/Cargo.toml -- <命令>` 简写为 `xtask <命令>`。

```powershell
cargo run --manifest-path xtask/Cargo.toml -- check
cargo run --manifest-path xtask/Cargo.toml -- test
cargo run --manifest-path xtask/Cargo.toml -- package
cargo run --manifest-path xtask/Cargo.toml -- smoke
```

| 命令 | 用途 |
| --- | --- |
| `xtask check` | 调用 `nsh check app`，执行 Rust 检查与 TSX 类型检查 |
| `xtask test` | 调用 `nsh test app`，执行 Rust 测试与 TSX 无头 UI 测试 |
| `xtask package` | 构建并组装当前宿主平台的发行目录与归档 |
| `xtask smoke` | 解压当前平台归档，在精简环境中启动并检查端口 |

`package` 和 `smoke` 可用 `--target windows` 或 `--target linux` 指定平台。完整应用构建必须在对应平台进行；`package --skip-build` 只复用已有 NSH 输出进行组装。

也可以直接调用 NSH：

```powershell
nsh run app --target windows
nsh check app
nsh test app
nsh package app --target linux --out release/.nsh-out-linux
```

## 本地路径与开发资产

- 应用根目录默认是主程序所在目录；开发和测试可用非空 `RE4X_HOME` 显式指定含 `tools/` 的根目录。
- `release/`、`PLAN/`、构建产物和大型 `tools/` 载荷不进入 Git。
- `test-data/` 与 `design/` 是只读资产，不要在测试或构建过程中改写。
- 工具与模型的 SHA-256 基线由 `PLAN/tools-baseline.sha256` 和 `xtask/tools-baseline.sha256` 维护，打包不会绕过校验。

下一步可阅读 [技术架构](architecture.md)、[测试与验证](testing.md) 和 [打包与发布](releasing.md)。
