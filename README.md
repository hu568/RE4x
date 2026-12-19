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

> 为了少打字，下文把在仓库根目录执行 `cargo run --manifest-path xtask/Cargo.toml -- <命令>` 简写成 `xtask <命令>`。

#### 版本号：只改 `app/nsh.json`

`app/nsh.json` 的 `version` 和 `build` 是版本号的唯一真源，程序里其他地方不写死版本号。

- Rust 侧 `build.rs` 在编译时读取 `version`，生成 `RE4X_VERSION`。
- 界面「关于」和侧栏显示的版本来自 `AppInfo.version`。
- 改版本用 `xtask version`，只接受 `X.Y.Z` 三段数字，每段最多 6 位。它只替换 `app/nsh.json` 顶层的 `version`、`build` 字段，其余内容和格式保持不变：

| 命令 | 作用 |
| --- | --- |
| `xtask version` | 打印当前版本，不改文件 |
| `xtask version 3.1.0` | 把 `version` 改成 `3.1.0`，`build` 自动加 1 |
| `xtask version --build 7` | 只把 `build` 改成 7 |
| `xtask version 3.1.0 --build 7` | 两者都指定 |

`xtask version` 只管 `app/nsh.json`。`CHANGELOG.md`、按模板写的发行说明和 `RELEASE_INFO.txt` 的版本行，按下面「发版流程」手动同步。

#### `xtask package`：生成发行目录和 zip

一条命令完成构建、组装和打包。产物是 `release/RE4x-SD-Enhance-v<version>/` 目录和同名 `.zip`，版本取自 `app/nsh.json`。

1. **构建应用。**
   - 读 `app/nsh.json` 的 `name` 和 `version`，删掉旧的 `release/.nsh-out/`，运行 `nsh package app --target windows --out release/.nsh-out`。NSH 会在里面生成 `<name>/` 应用目录（含 `.exe` 和 `nsh/`）。NSH 自己顺带生成的精简 zip、`.iss` 和安装器一律不用。
   - 只为这次 `nsh package` 子进程设置两个 Cargo 环境变量（覆盖 `runner` profile），让 release 构建出的 runner（最终运行的 exe）更小。终端会打印 `[xtask] 仅本次构建: ...`：
     - `CARGO_PROFILE_RUNNER_PANIC=abort`：panic 时直接终止，省掉 unwind 表和 landing pad。
     - `CARGO_PROFILE_RUNNER_OPT_LEVEL=z`：优先压缩机器码；比 `s` 更慢，但同源码实测把 exe 从 19,366,912 B 降到 17,226,240 B。
   - 代价：native Rust 模块里发生 panic 时会直接终止进程，而不再被 NSH 的 `catch_unwind` 变成 Promise 拒绝。`xtask check` / `test`（debug 构建）不受影响；构建失败时照旧返回 NSH 的退出码（见本节末尾「出错时」）。

2. **校验源 `tools/`。**
   - sha256 是文件内容的指纹：内容哪怕只改一个字节，算出的值也不一样。基线文件 `tools-baseline.sha256` 记录了每个官方工具和模型应有的 sha256。
   - 组装前按基线逐个重算仓库 `tools/` 里的文件。缺失或哈希对不上就立即失败，不会把被改坏或漏掉的工具打进包里。
   - 基线优先读 `PLAN/tools-baseline.sha256`；没有这个文件时，用编进 xtask 的 `xtask/tools-baseline.sha256`。
   - 两份都有但不一致时，以 PLAN 为准并警告，这时请同步更新 `xtask/tools-baseline.sha256`。
   - 确实要升级工具时，先改好 `tools/`、同步两份基线再打包，不要绕过校验。

3. **组装发行目录。** 清空旧发行目录，然后复制：
   - NSH 应用目录（`RE4x SD Enhance.exe`、`nsh/` 等）放到发行目录根下。
   - 工具只复制固定的 3 个文件：`ffmpeg.exe`、`realesrgan-ncnn-vulkan.exe`、`vcomp140.dll` → 发行目录的 `tools/`；再把整个 `tools/models/` 原样复制过去。
   - 只有 `tools/models/` 下基线之外的文件（例如自己加的模型）会被顺带复制并打印 `note`，它们不在基线校验范围。`tools/` 下其他额外文件不会复制。
   - `README.md`、`LICENSE`、`RELEASE_INFO.txt` 放到发行目录根下；`CHANGELOG.md` 存在也复制。

4. **剔除不用的 NSH 运行时文件。** 组装后，从发行目录删掉 NSH 总会随带的 `dxcompiler.dll` 和 3 个 `dxcompiler.LICENSE-*.txt`：
   - 为什么用不到：NSH 0.10.1 对带 Rust UI set 的 runner 总会保留 shader 特性，所以 exe 旁会带上 DirectX Shader Compiler（`dxcompiler.dll`，约 22 MB）及许可证。RE4x 没有挂任何 Shader、ScreenEffect 或转场 shader，运行时不会创建 GPU 渲染器，因此用不到这个 DLL。
   - 只从组装好的发行目录和随后的 zip 里删。NSH 自己的 `release/.nsh-out/` 输出保持原样，不删。终端会打印 `[package] 剔除本应用不用的 NSH 运行时文件: dxcompiler.dll`（3 个许可证同理）。
   - **以后只要加了任何 shader 用法，就必须撤销这一步**：把对应文件从 xtask 的 `UNUSED_NSH_RUNTIME_FILES` 列表里去掉，否则程序会缺文件。

5. **核对组装结果。** 再按基线核对一遍发行目录里的 `tools/`。`RELEASE_INFO.txt` 没提到 `v<version>` 时只会警告，记得手动改。

6. **出清单、写 zip、回读校验。**
   - 终端列出非 `nsh/` 文件的大小和 sha256、`nsh/` 的汇总，以及总文件数和字节数。
   - 用 zip crate（deflate）写出 `release/RE4x-SD-Enhance-v<version>.zip`，所有条目都在顶层目录 `RE4x-SD-Enhance-v<version>/` 下。
   - 写完重新打开 zip，核对条目与组装目录一一对应，路径不能有反斜杠、空路径段、`.` 或 `..`。
   - 最后打印 zip 的大小和 sha256。

7. **只想重新组装时用 `xtask package --skip-build`。**
   - 不调用 NSH、不清空 `release/.nsh-out/`，直接复用上次构建的应用目录；其后的基线校验、组装、剔除、写 zip 和回读照常做。适合只改文档时重打 zip。
   - 版本检查读的是 `<NSH 应用目录>/nsh/app.json`，例如 `release/.nsh-out/RE4x SD Enhance/nsh/app.json`。这里和 `app/nsh.json` 的版本对不上时会警告可能复用了旧构建；代码改过就不要用 `--skip-build`。
   - `release/.nsh-out/` 或其中的 NSH 应用目录不存在时会报错，提示你先完整跑一次 `xtask package`。

8. **可选：把主 exe 压到当前极限（Windows）。** 普通 `xtask package` 保持完整 NSH 自动裁剪；需要发布单文件极限尺寸时显式加选项：

   ```powershell
   cargo run --manifest-path xtask/Cargo.toml -- package --extreme --upx "<upx.exe 的完整路径>"
   ```

   - `--extreme` 用已固定的 NSH 0.10.1 生成工作区再编一个只含 `js,webp` 的本地 runner。它去掉本应用不用的 `net/svg/shader`（不联网、不接受 SVG、没有 Shader 视图），保留 WebP 预览；从 NSH 原始打包 exe 复制图标、版本和清单资源。若以后加入远程图片、`fetch`、SVG 图片或 Shader，必须同步恢复 `EXTREME_RUNNER_FEATURES` 并重验。它与 `--skip-build` 互斥。
   - `--upx` 接受本机已核验的 UPX 可执行文件路径且可单独使用。先对暂存的 exe 执行 `--ultra-brute --lzma --compress-icons=2`，用 `upx -t` 自检且确认变小后才原子替换；失败保留原 exe。UPX 5.3.1 实测把带资源的精简 runner 10,626,048 B 压到 3,987,968 B（约 3.80 MiB）。必须保留首组图标：`--compress-icons=3` 会让资源管理器丢失应用图标（虽然窗口仍从 `nsh/icon.ico` 显示图标）；发布前应从最终 zip 解出的 exe 核验内嵌图标像素。压缩会增加启动解压内存，也可能触发杀软误报；压缩后要做真机验收。下载或用其他版本 UPX 前先确认来源与摘要。

   压缩只改主 exe，不改 `tools/` 或模型。`xtask smoke` 验证进程存活、无监听端口；体验验收还必须覆盖真实图片/视频任务、对话框和关闭清理。

出错时：`nsh package` 失败，xtask 会把 NSH 的退出码原样返回，不会继续组装；xtask 自己的错误（哈希不符、缺文件、zip 校验失败等）会打印 `xtask: error: ...`，退出码为 1。`release/` 已在 `.gitignore` 里，不用提交。

#### `xtask smoke`：解压 zip，在干净环境里直接启动

打包成功不等于包能跑。`xtask smoke` 模拟用户第一次运行：把 zip 解压到一个全新的临时目录，只用系统环境直接启动 exe，观察它会不会马上退出、会不会占端口。默认检查刚打出的 `release/RE4x-SD-Enhance-v<version>.zip`。

1. **解压到临时目录。** 目标是 `%TEMP%\re4x-smoke-<pid>-<...>/`。解压时逐个校验条目路径：不能有反斜杠、盘符或冒号、空路径段、`.`、`..`，且只能有一个顶层目录。不合规直接失败。
2. **启动 exe。**
   - 在解压出的顶层目录找 `<AppName>.exe`（`AppName` 取 `app/nsh.json` 的 `name`）。找不到同名 exe 时，如果根目录下只有一个 `.exe`，就用它；没有或有多个都算失败。
   - 工作目录设为解压根。
   - 子进程 `PATH` 只有 `%SystemRoot%\System32;%SystemRoot%`（不含 Python/Node）。同时移除开发用的环境变量 `RE4X_HOME`、`RE4X_ROOT`。
3. **观察。**
   - 默认观察 4 秒（`--wait <秒>` 可改，范围 1–120）。进程在观察期内提前退出即失败。
   - 之后用 `netstat -ano -p tcp` 检查：没有这个 pid 的 `LISTENING` 端口才算通过。
   - 报告 `logs/sd-enhance.log` 有没有生成；日志只报告，不是判定条件。
4. **收尾与结果。**
   - 结束测试进程并删临时目录。`--keep` 保留解压现场（排查用）；`--zip <zip>` 换一个 zip 测。
   - 打印 `[smoke] PASS` 且退出码为 0 表示通过。它只覆盖「干净环境能启动、存活、不监听端口」，不代替人工试用功能。

#### xtask 去哪儿找 nsh、从哪儿找仓库根

- **nsh 在哪。** `xtask check`、`test`、`package` 要调用 NSH 0.10.1，按顺序找：
  - 环境变量 `NSH`（填 `nsh.exe` 的完整路径）；
  - `%LOCALAPPDATA%\nsh\bin\nsh.exe`；
  - `PATH`。

  `NSH` 为空串时当作没设；指向不存在的文件会直接报错，不再往后找。找到后，xtask 继承当前环境、输出直通终端，并把 NSH 的退出码传回来。

- **仓库根在哪。** 判断标准是目录下有 `app/nsh.json`。按顺序找：
  - 写在子命令前的全局选项 `--root <目录>`（如 `xtask --root D:\RE4x package`）；
  - 环境变量 `RE4X_ROOT`（空串当作没设）；
  - xtask 编译时所在的仓库；
  - 从当前目录逐级往上；
  - 从 xtask 可执行文件所在目录逐级往上。

  前两项由你指定，目录里没有 `app/nsh.json` 就直接报错。平常在仓库根目录执行，不用设。

### 发版流程

以下命令都在仓库根目录执行（`xtask <命令>` 的简写同上一节）。

1. **写更新说明。** 在 `CHANGELOG.md` 顶部加上 `X.Y.Z` 小节。按 [release-template.md](release-template.md) 写 `release/vX.Y.Z-notes.md`：复制模板正文，替换占位符 `{{TAG}}`、`{{PREV_TAG}}`、`{{FIXES}}`，固定三小节「新特性 / 使用方法 / 许可」原样保留。`release/` 不进 git，这份 notes 只给 Release 用。
2. **定版本号。** 运行 `xtask version X.Y.Z`（`build` 会自动加 1）。再运行 `xtask version`，确认输出是 `X.Y.Z`。把 `RELEASE_INFO.txt` 的版本行和目录结构改成与实际发行包一致。
3. **检查、测试。**
   - 运行 `xtask check`：Rust 编译检查和 TSX 类型检查。
   - 运行 `xtask test`：先跑 `re4x-native` 的 `cargo test`（纯逻辑单元测试 + 真实引擎/ffmpeg 集成测试），再跑 TSX 无头 UI 测试（不开窗口，用假后端驱动界面）。
   - 有失败先修，不过关不要打包。Rust 测试也可单独运行：`cargo test --manifest-path app/ext/re4x-native/Cargo.toml --no-fail-fast`。
4. **打包。** 运行 `xtask package`。开头的 `[xtask] 仅本次构建: ...` 和中间的 `[package] 剔除本应用不用的 NSH 运行时文件: ...` 都是正常输出。源 tools 与发行目录 tools 的基线校验都通过、最后打印 `[package] 完成: ...` 即成功。确认 `release/RE4x-SD-Enhance-vX.Y.Z/` 和同名 `.zip` 都在，记下终端输出的 zip 大小和 sha256。
5. **自动冒烟。** 运行 `xtask smoke`。看到 `[smoke] PASS`、退出码 0 即通过；需要多等几秒用 `xtask smoke --wait 10`。失败时加 `--keep` 再跑一遍，可保留现场。
6. **人工冒烟。** 解压新 zip，在真实的 Windows 桌面上试：单张图片、批量、目录批量、视频四种模式，双模型混合、尺寸模式，以及真实的文件选择/另存对话框。
7. **提交并发布。** 提交改动，打 tag `vX.Y.Z` 并推送（tag 也要推）。然后用 zip 和 notes 创建 GitHub Release：

   ```powershell
   gh release create vX.Y.Z release/RE4x-SD-Enhance-vX.Y.Z.zip --repo hu568/RE4x --title "RE4x SD Enhance vX.Y.Z" --notes-file release/vX.Y.Z-notes.md
   ```

## 许可

本项目源码基于 **GNU General Public License v3.0 (GPL-3.0)** 开源。详见 [LICENSE](LICENSE) 文件。

第三方组件遵循各自许可协议：Real-ESRGAN（BSD-3-Clause）、FFmpeg（LGPL/GPL）、ncnn（BSD-3-Clause）、glslang（BSD-3-Clause）、Native Shell / NSH（Apache-2.0，https://nsh.dev）、RE+SPANV2（NTIRE2026，见 `engine-src/LICENSE`）。

> v2.x 的 Python / pywebview 实现已在 v3.0.0 中移除，完整历史见 [CHANGELOG.md](CHANGELOG.md)。
