# RE4x SD Enhance

便携式 AI 图片/视频放大工具包 —— **桌面应用版 v3.0.0**（Native Shell + Rust）。

无需安装、无需 CUDA/PyTorch、无需 Python/Node、无需浏览器或 WebView2：解压后双击 `RE4x SD Enhance.exe` 即用。界面由 [Native Shell（NSH）](https://nsh.dev) 的原生窗口（Win32 + Direct2D）渲染，业务核心是随应用打包的 Rust 原生模块 `re4x-native`。全部处理都在本地完成，不上传、不联网。

## 功能

- **图片放大**：基于 Real-ESRGAN ncnn Vulkan 引擎 + ffmpeg 两步管线（模型固定 4x → 缩放到目标），支持 1–8x 比例或精确目标尺寸（contain 适应 / cover 裁剪）
- **双模型混合**：两个模型的结果经 ffmpeg blend 按比例混合，兼顾清晰度与观感
- **批量处理**：单张、多文件、整个目录
- **视频放大**：FFmpeg 滤镜链内嵌 Real-ESRGAN（ncnn-Vulkan），**一条命令走完**——不抽取中间帧，零临时帧、零二次磁盘 IO（保留原音频，支持 MP4/MOV/GIF 输出）；旧版 ffmpeg 无滤镜时自动回退「提取帧 → AI 放大 → 合成」两步管线
- **原生桌面 GUI**：四个功能页（单张图片 / 批量处理 / 目录批量 / 视频处理）；原生文件选择/保存对话框；支持拖拽文件与图片预览；结果卡片一键「打开 / 所在文件夹 / 另存为…」
- **深浅主题**：跟随系统，也可用侧栏开关手动切换，选择持久化保存
- **启动自检与清理缓存**：启动时检查引擎、ffmpeg、模型并给出可操作的中文提示；确认后清空 `TMP/` 缓存（有任务运行时拒绝）
- **运行日志**：每次使用自动写入 `logs/sd-enhance.log`（每日轮转保留 7 天）；「关于」弹窗只显示相对路径并提供「打开日志文件夹」按钮，出问题附上日志即可排查

## 快速开始（发行包）

1. 从 GitHub Releases 下载 `RE4x-SD-Enhance-v3.0.0.zip`，解压到任意目录（路径可含空格）。
2. 双击根目录的 **`RE4x SD Enhance.exe`**。
3. 选择图片/视频 → 选模型与放大模式（1–8x 比例或目标尺寸）→ 点「开始」；完成后在结果卡片上打开、定位或另存。

```text
RE4x-SD-Enhance-v3.0.0/
├── RE4x SD Enhance.exe        # 主程序（双击即用）
├── nsh/                       # NSH 运行时、应用 bundle 与资源（勿删）
├── tools/
│   ├── ffmpeg.exe
│   ├── realesrgan-ncnn-vulkan.exe
│   ├── vcomp140.dll
│   └── models/                # 模型 .param + .bin
├── README.md
├── LICENSE
├── RELEASE_INFO.txt
└── CHANGELOG.md
```

> **系统要求**：Windows 10/11 x64。不需要 .NET Framework、WebView2、Python 或 Node。
> 首次运行会在程序目录旁生成 `TMP/`（缓存与结果）和 `logs/`（运行日志）；整个文件夹可以随意移动，程序按 exe 所在目录定位 `tools/`。

## 来源与自行构建

Git 仓库不包含大型二进制文件（`tools/` 下的引擎、ffmpeg、模型均被 gitignore），克隆后需自行放入，见下文「准备 tools/」。构建需要：

- [Native Shell](https://nsh.dev) **0.10.1**（`nsh` 不在 PATH 时，xtask 依次查找 `NSH` 环境变量、`%LOCALAPPDATA%\nsh\bin\nsh.exe`、`PATH`）
- Rust **1.97.0**（MSVC 工具链）+ Visual Studio Build Tools（C++）与 Windows SDK
- `cargo` 在 PATH 中（NSH 构建 Rust 扩展时会调用它）

```powershell
# 在仓库根目录执行；首次构建会编译 nsh-core 等依赖，耗时数分钟
cargo run --manifest-path xtask/Cargo.toml -- check     # nsh check app：Rust + TSX 类型检查
cargo run --manifest-path xtask/Cargo.toml -- test      # nsh test app：re4x-native 的 cargo 测试 + TSX 无头 UI 测试
cargo run --manifest-path xtask/Cargo.toml -- package   # 构建并组装完整便携包 release/
```

直接调用 NSH 也可以：

```powershell
nsh run app --target windows      # 开发窗口（热重载）
nsh check app                     # Rust + TSX 类型检查
nsh test app                      # re4x-native 的 cargo 测试 + 无头 UI 测试
nsh package app --target windows --out release/.nsh-out
```

`nsh test app`（即 `xtask test`）会先运行 `re4x-native` 的 `cargo test`（纯逻辑单元测试 + `tests/real_assets.rs` 的真实引擎/ffmpeg 集成测试，需要 `tools/` 与 `test-data/`，不使用 mock），再运行 TSX 无头 UI 测试。Rust 侧测试也可以单独运行：

```powershell
cargo test --manifest-path app/ext/re4x-native/Cargo.toml --no-fail-fast
```

### 准备 tools/

发行 zip 已包含完整的 `tools/`。从源码运行时，按以下说明准备同名文件到仓库的 `tools/` 目录。

#### Real-ESRGAN 引擎 + 模型

**方案 A（推荐，支持 spanv2）**：按 [engine-src/README.md](engine-src/README.md) 自构建 SPANV2 版引擎（Real-ESRGAN-ncnn-vulkan 改造，启用 depthwise + prepadding=16），编译出的 `realesrgan-ncnn-vulkan.exe` 放入 `tools/`。

**方案 B（原版）**：从 [Real-ESRGAN Releases](https://github.com/xinntao/Real-ESRGAN/releases) 下载最新 Windows 包，解压后复制（不含 spanv2 支持）：

```text
tools/
├── realesrgan-ncnn-vulkan.exe    # 引擎主程序
├── vcomp140.dll                  # VC++ 运行库
└── models/                       # 模型文件（自动探测）
    ├── realesrgan-x4plus.bin
    ├── realesrgan-x4plus.param
    ├── realesrgan-x4plus-anime.bin
    ├── realesrgan-x4plus-anime.param
    ├── spanv2.bin                # 可选：需 SPANV2 版引擎
    └── spanv2.param
```

> 模型自动探测：`tools/models/` 下任意 `.param` 文件都会出现在模型下拉框中，可自行增删。

#### FFmpeg（自构建最小版，含 realesrgan 滤镜）

推荐按 [ffmpeg-features.md](tools/ffmpeg-features.md) + [ffmpeg-realesrgan/README.md](ffmpeg-realesrgan/README.md) 自构建：ffmpeg 9.0 白名单 + 全静态，**内嵌 ncnn-Vulkan 的 `realesrgan` 滤镜**（视频放大单命令完成）。备选：从 [gyan.dev FFmpeg Builds](https://www.gyan.dev/ffmpeg/builds/) 下载 `ffmpeg-release-essentials.zip`，解压后复制 **`bin\ffmpeg.exe`**（约 103 MB，不含 realesrgan 滤镜，视频任务自动回退旧两步管线）：

```text
tools/
└── ffmpeg.exe
```

## 可用模型

| 模型 | 适用场景 | 倍率 |
|------|---------|------|
| `realesrgan-x4plus-anime` | 动漫图片（默认推荐） | 4x |
| `realesrgan-x4plus` | 通用图片 | 4x |
| `spanv2` | 高效细节增强，速度极快（NTIRE2026 Efficient SR，仅 0.5MB） | 4x |
| `realesr-animevideov3-x4` | 通用视频超分模型，速度快 | 4x |

> 统一管线：引擎固定跑 4x，再由 ffmpeg 缩放到用户目标（0.1–8x），任意倍率都能精确输出。
> `spanv2` 需配套 SPANV2 版引擎（见 [TOOLS.md](tools/TOOLS.md)）；引擎源码在 `engine-src/`。
> 默认模型的唯一真源是 Rust 侧 `app/ext/re4x-native/src/models.rs` 的 `DEFAULT_MODEL`（`realesrgan-x4plus-anime`，显示名「R-ESRGAN 4x+ Anime」）：`models()` 返回的 `default` 与参数校验的兜底都读它；未安装该模型时回退到第一个可用模型。

## 技术架构（开发）

```text
app/                              NSH 应用工程（NSH 0.10.1）
├── nsh.json                      应用元数据：name "RE4x SD Enhance"、id com.hu568.re4x、version 3.0.0、build 1、icon、re4x-native 依赖
├── App.tsx                       入口：Window + AppShell（TSX，由 NSH 内嵌 QuickJS 执行）
├── src/                          TSX 页面（单图/批量/目录/视频）、共享设置、结果卡片、对话框、主题
│   └── backend.ts                唯一 import re4x-native 的地方（Backend 窄接口，UI 测试可替换）
├── ext/re4x-native/              Rust 业务核心（nshm，nsh-core 0.10.1）
│   ├── src/api_types.rs          Rust ↔ TSX 的 DTO、TaskStatus / Stage 枚举
│   ├── src/api.rs                #[module] Re4x：提交任务、查询任务、清理缓存、对话框、结果操作
│   ├── src/models.rs params.rs naming.rs task.rs cache.rs      纯逻辑（带单元测试）
│   ├── src/process.rs engine.rs ffmpeg.rs pipeline.rs          子进程、引擎/ffmpeg 适配与统一管线
│   ├── src/paths.rs logging.rs dialogs.rs system.rs            路径、日志、rfd 对话框、系统集成
│   ├── tests/real_assets.rs      真实引擎 + ffmpeg 集成测试
│   └── build.rs                  读取 app/nsh.json 的 version 写入 RE4X_VERSION
xtask/                            独立的 Rust 构建/发版工具（见下）
├── Cargo.toml src/main.rs tests/cli.rs
└── tools-baseline.sha256         内置 tools 哈希基线（与 PLAN/tools-baseline.sha256 一致）
tools/                            引擎、ffmpeg、模型（gitignored，发行包原样携带）
engine-src/                       SPANV2 引擎源码（NTIRE2026）
ffmpeg-realesrgan/                内嵌 Real-ESRGAN 滤镜的 ffmpeg 源码与构建脚本
test-data/                        测试素材
design/icon/                      应用图标「像素重生」设计源（app/icon.png 由此而来）
release/                          打包输出（gitignored）
README.md  CHANGELOG.md  RELEASE_INFO.txt  release-template.md  AGENTS.md
```

### 工作方式

- **界面层**：TSX 使用 NSH 的 signal/effect 与原生基元（View / Text / Scroll / Image / Input / Slider / Switch / Combobox / Dialog 等），不引入 React / Vue / DOM / HTML，也不使用 WebView 或本地端口。四页共享放大设置；任务期间约 500ms 轮询（上一次返回后再排下一次）。
- **原生桥**：`app/src/backend.ts` 只从 `re4x-native` 导入生成的 `Re4x` 模块；Rust `#[module] impl Re4x` 的 `async fn` 在 TS 侧是返回 Promise 的 camelCase 方法（如 `submit_single` → `submitSingle`）。失败以字符串返回（中文优先）。
- **统一放大管线**（语义与 v2.x 一致）：所有图片先由模型固定 4x，再由 ffmpeg lanczos 缩放到目标倍率或精确尺寸（尺寸模式 contain/cover，最终宽高取偶数且不小于 2）；可选第二模型经 ffmpeg `blend` 按比例混合。
- **视频**：探测到 ffmpeg 内嵌 `realesrgan` 滤镜时走单命令、零中间帧（`-progress pipe:1` 驱动进度）；否则自动回退「抽帧 → 引擎逐帧放大 → 缩放 → 合成」，保留原音频，支持 mp4 / mov / gif。
- **子进程**：参数数组直接启动（不经 shell）、`CREATE_NO_WINDOW`，同时排空 stdout/stderr；超时或退出时用 Windows Job Object 结束整棵进程树；所有引擎调用共用一把全局 GPU 串行锁。
- **任务与缓存**：任务状态为 `queued | running | succeeded | failed`，进度阶段用 `Stage` 枚举；最多保留 100 个任务，超限只淘汰最早完成的；结果在 `TMP/single` 或 `TMP/results/<task_id>/`。清理缓存只清 `TMP/` 的内容、不跟随链接，有任务运行时拒绝（`tasks-running`）。
- **日志**：`<程序目录>/logs/sd-enhance.log`，格式 `YYYY-MM-DD HH:MM:SS | LEVEL | name | message`，每日轮转保留 7 天；记录启动、任务生命周期、子进程命令行与失败 stderr 尾段。
- **路径**：打包后根目录 = exe 所在目录；开发/测试可用 `RE4X_HOME` 显式指向含 `tools/` 的根目录。模型从 `tools/models/*.param` 自动发现（显示名/描述映射、`-x4` / 最高倍率真实文件干解析）。
- **无网络**：应用不发网络请求；只有「关于」里的 GitHub 仓库链接经 NSH `openUrl` 交给系统默认浏览器打开。不启动 HTTP 服务，不占用端口。

### xtask（构建 / 测试 / 发版）

`xtask` 是独立的 Rust 二进制（`xtask/` 自带 `[workspace]`，不依赖 app crate；zip 用 `zip` crate 的 deflate）。在仓库根目录：

```powershell
cargo run --manifest-path xtask/Cargo.toml -- check [ARGS...]    # -> nsh check app（多余参数原样传给 nsh）
cargo run --manifest-path xtask/Cargo.toml -- test  [ARGS...]    # -> nsh test app（cargo 测试 + TSX 无头测试）
cargo run --manifest-path xtask/Cargo.toml -- package [--skip-build]
cargo run --manifest-path xtask/Cargo.toml -- smoke [--wait 4] [--keep]   # 解压到干净临时目录并启动冒烟，随后自动结束进程
cargo run --manifest-path xtask/Cargo.toml -- version              # 打印 app/nsh.json 的 version
cargo run --manifest-path xtask/Cargo.toml -- version 3.1.0       # 写 version，并把 build +1
cargo run --manifest-path xtask/Cargo.toml -- version --build 7   # 只设 build（也可 version 3.1.0 --build 7）
```

- **版本唯一真源**是 `app/nsh.json` 的 `version`（Rust 经 build.rs 读入为 `RE4X_VERSION`；界面的「关于」与侧栏版本从 `AppInfo.version` 读取）。`xtask version` 原地改写 `version` / `build` 字段并保留文件其余内容与格式；校验三段式数字 `X.Y.Z`。设 version 时 `build` 自增，`--build N` 可显式指定。
- **`xtask package`**：读取版本 → 清空并运行 `nsh package app --target windows --out release/.nsh-out` → 把 NSH 应用目录（`RE4x SD Enhance.exe` + `nsh/`）放到 `release/RE4x-SD-Enhance-v<version>/` 根 → 原样复制 `tools/ffmpeg.exe`、`tools/realesrgan-ncnn-vulkan.exe`、`tools/vcomp140.dll`、`tools/models/` 以及 `README.md`、`LICENSE`、`RELEASE_INFO.txt`、`CHANGELOG.md` → 用 zip crate（deflate）写成 `release/RE4x-SD-Enhance-v<version>.zip`，所有条目位于顶层 `RE4x-SD-Enhance-v<version>/` 下。**不使用 NSH 自己生成的精简 zip 或安装器**。
- **完整性校验**：读取 `PLAN/tools-baseline.sha256`（若缺失则用内置的 `xtask/tools-baseline.sha256`；两者都在且不一致时以 PLAN 为准并警告，提醒同步内置基线）。源 `tools/` 与发行目录 `tools/` 中的每个工具/模型文件都核对 sha256，缺失或不一致立即失败；随后打印各文件大小与 sha256、总大小、zip 大小与 sha256，并回读 zip 核对条目名与组装目录一一对应。`--skip-build` 复用 `release/.nsh-out/` 中已有的 NSH 输出（不重新构建）。
- **`xtask smoke`（干净解压冒烟）**：把发行 zip 解压到系统临时目录下的全新文件夹（校验条目路径不得含反斜杠、盘符/冒号、空段、`.`、`..`，且只有一个顶层目录），以 `PATH=C:\Windows\System32;C:\Windows`（不含 Python/Node）并移除 `RE4X_HOME`/`RE4X_ROOT` 的环境启动 `RE4x-SD-Enhance-v<version>/RE4x SD Enhance.exe`；默认观察 4 秒（`--wait <秒>` 可调 1–120），确认进程未提前退出、`netstat` 中没有该 pid 的 LISTENING TCP 端口、报告是否已生成 `logs/sd-enhance.log`，随后结束进程并删除临时目录（`--keep` 保留解压现场；`--zip <路径>` 指定其他 zip）。退出码 0 表示通过。
- **nsh 定位**：环境变量 `NSH` → `%LOCALAPPDATA%\nsh\bin\nsh.exe` → `PATH`；继承环境，输出直通终端，失败时以子进程退出码退出。
- **仓库根**：`--root <dir>` 或 `RE4X_ROOT`（默认按 xtask 的编译时位置 / 当前目录上溯找到含 `app/nsh.json` 的目录）。

### 发版流程

1. 更新 `CHANGELOG.md`；按 [release-template.md](release-template.md) 写发行说明（替换占位符，保留固定三小节「新特性 / 使用方法 / 许可」）。
2. `cargo run --manifest-path xtask/Cargo.toml -- version X.Y.Z`（同时 bump build）；核对 `RELEASE_INFO.txt` 的版本行。
3. `xtask check`、`xtask test`（已包含 `re4x-native` 的 cargo 测试与 TSX 无头 UI 测试；也可单独 `cargo test --manifest-path app/ext/re4x-native/Cargo.toml --no-fail-fast`）。
4. `xtask package` → 检查 `release/RE4x-SD-Enhance-vX.Y.Z.zip` 的大小/哈希 → `cargo run --manifest-path xtask/Cargo.toml -- smoke`（解压干净目录、直接启动 exe、确认存活且不监听端口后自动结束）→ 再人工冒烟四种模式/双模型/尺寸/真实对话框。
5. 提交、打 tag `vX.Y.Z`、推送，并用 `release/RE4x-SD-Enhance-vX.Y.Z.zip` 创建 GitHub Release（说明用 `release-template.md` 的模板）。

## 许可

本项目源码基于 **GNU General Public License v3.0 (GPL-3.0)** 开源。详见 [LICENSE](LICENSE) 文件。

第三方组件遵循各自许可协议：Real-ESRGAN（BSD-3-Clause）、FFmpeg（LGPL/GPL）、ncnn（BSD-3-Clause）、glslang（BSD-3-Clause）、Native Shell / NSH（Apache-2.0，https://nsh.dev）、RE+SPANV2（NTIRE2026，见 `engine-src/LICENSE`）。

> v2.x 的 Python / pywebview 实现已在 v3.0.0 中移除，完整历史见 [CHANGELOG.md](CHANGELOG.md)。
