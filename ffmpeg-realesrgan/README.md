# ffmpeg-realesrgan — FFmpeg 内嵌 Real-ESRGAN 滤镜（filter-only）

把 Real-ESRGAN（ncnn-Vulkan）作为 **ffmpeg 进程内滤镜** 编入自构建的 FFmpeg 9.0。当前版本是 **filter-only**：

- **图片与视频的模型放大统一走 ffmpeg 内嵌的 `realesrgan` 滤镜**（Real-ESRGAN · ncnn-Vulkan）：模型固定 4x 输出，再由后续 ffmpeg 滤镜（`scale`/`crop`，或双模型的 `blend`）缩放到目标倍率/尺寸。
- 帧在滤镜链内以 AVFrame 指针传递：视频**单进程单命令**、零中间帧文件、零二次磁盘 IO，不反复拉起独立引擎子进程。
- **不再有独立引擎，也没有回退路径**：旧的 `realesrgan-ncnn-vulkan` 引擎程序及其 `vcomp140.dll` 不再随包；滤镜缺失或 ffmpeg 不可用时，应用直接给出可操作错误（「缺少内置的 realesrgan 放大滤镜…请使用 RE4x 发行包自带的 ffmpeg」）。

```bash
# 图片 4x（模型固定 4x 输出；目标 2x 等再加 scale 滤镜）
ffmpeg -i input.png -vf "realesrgan=model=realesrgan-x4plus-anime:model_path=models" -y out.png
# 视频单命令（4x → lanczos 2x → libx264，保留原音频）
ffmpeg -i input.mp4 -vf "realesrgan=model=realesrgan-x4plus-anime:model_path=models,scale=trunc(iw*2/8)*2:trunc(ih*2/8)*2:flags=lanczos" \
  -map 0:v:0 -map 0:a:0? -c:a copy -c:v libx264 -pix_fmt yuv420p out.mp4
```

`model_path` 相对于 ffmpeg 进程的 cwd（应用以 `tools/` 为基准传正斜杠相对路径，并按 ffmpeg 两层规则转义：选项层 `\`、`'`、`:`，滤镜图层再加 `\`、`'`、`[`、`]`、`,`、`;`）。

## 目录结构

| 文件 | 说明 |
|------|------|
| `vf_realesrgan.c` | FFmpeg 滤镜（C）：检测/协商像素格式；不透明 3 通道 BGR24 路径与带 alpha 的 RGBA 路径（行对齐 swscale staging → 逐行打包紧致 RGBA，输出按协商的 `outlink->format` 构建 sws）+ 帧调度 |
| `realesrgan_capi.h/.cpp` | `extern "C"` 桥接层：模型加载/推理/ncnn 全局生命周期；`realesrgan_process`（各平台统一 BGR24）与 `realesrgan_process_rgba`（统一 RGBA，含 R/B 适配） |
| `realesrgan.h/.cpp` | Real-ESRGAN 引擎实现（复制自 RE+SPANV2 的 Real-ESRGAN-ncnn-vulkan fork，删除 tile 进度打印）；4 通道路径中 RGB 走模型、alpha 走 GPU bicubic 4x |
| `realesrgan_*.spv.hex.h` | 预编译 SPIR-V 预处理/后处理 shader（离线产物） |
| `build_filter.sh` | Windows（MSYS2 ucrt64）一键构建：复制源码 → 幂等注册滤镜 → configure → make → 安装 `tools/ffmpeg.exe`（旧二进制备份为 `.bak`）。在 Linux 上运行会自动转调 `linux/build-linux.sh` |
| `linux/build-linux.sh` | Linux（x86_64）可复现构建：私有 sysroot 取依赖、静态构建 ncnn+glslang、取 pristine FFmpeg n9.0、构建并校验/暂存 Linux `ffmpeg` |
| `tests/test_filter_alpha.py`、`tests/README.md`、`tests/evidence/` | 18 个 alpha/像素格式端到端回归及实测证据（不随发行包） |
| `tests/test_small_input.py` | 极小/退化尺寸回归（16 例：1x1、1xN/Nx1、阈值上下、spanv2 阈值），断言非全黑/4x 尺寸/alpha，可对达标尺寸做逐字节参考对照（不随发行包） |

## 滤镜参数

| 参数 | 默认 | 说明 |
|------|------|------|
| `model` | `realesrgan-x4plus-anime` | 模型基名（由应用解析为真实 `.param/.bin` 文件干后传入） |
| `model_path` | `models` | 模型目录（相对 ffmpeg 进程 cwd 或绝对路径） |
| `gpuid` | `-1` | Vulkan 设备索引，`-1` = 自动 |
| `tilesize` | `0` | 分块尺寸，`0` = 按 GPU 显存自动（200/100/64/32） |
| `tta` | `0` | 测试时增强（8 次推理，更稳但 8 倍计算） |

模型固定 4x 输出；目标倍率由后续 `scale` 滤镜完成（项目统一语义：模型输出 4x → lanczos 缩放到目标 1–8x 或精确尺寸；尺寸模式 contain/cover 的裁剪/填充由其他滤镜与应用完成）。`spanv2` 模型自动使用 prepadding=16（感受野 33），其余模型为 10。

## 透明通道与像素格式

- **alpha**：滤镜检测输入协商格式是否带 alpha（`pix_fmts` 现列 YUV420/422/444、YUVA420/422/444、NV12/NV21、GRAY8、RGB24/BGR24、ARGB/ABGR/RGBA/BGRA）。带 alpha 的输入先经 swscale 转成**按行对齐的 RGBA staging 缓冲**（行 stride 向上取整到 64 字节；swscale 的 SIMD 转换可能写过紧致行末尾，不能直接写入模型输入），再**逐行 memcpy 打包**为 stride == w×4 的紧致 RGBA，交给 CAPI `realesrgan_process_rgba` 复用引擎 4 通道路径（RGB 走模型，**alpha 由引擎内置 GPU bicubic 4x 单独放大**，与旧独立引擎行为等价）。**输出侧** swscale 上下文按协商后的 `outlink->format`（不再用 `in->format`）构建，写入 `ff_get_video_buffer(outlink, …)` 分配的帧再转回带 alpha 的协商输出格式。不透明格式仍走 3 通道 BGR24 原路径（中间帧 `align=1`，stride == w×3）。`realesrgan_process` 统一为各平台 BGR24，`realesrgan_process_rgba` 统一为 RGBA（R/B 适配在 CAPI 内完成），修复 Linux 与 Windows 间的红蓝交换风险。
- **16-bit**：滤镜/引擎只做 8-bit；FFmpeg 在滤镜前自动降位（`rgb48be→rgb24`、`rgba64be→rgba` 且保留 alpha、`gray16be→gray`），输出 8-bit。
- **调色板 PNG**：`pal8` 不在滤镜格式列表，FFmpeg 在滤镜前自动 `pal8→rgb24`，原 PNG 的 tRNS 透明被丢弃。旧独立引擎对同一文件也输出不透明 RGB（行为一致）；如未来要保留 tRNS 可在链前显式 `format=rgba`，但会偏离旧行为，需另行决策。
- **灰度/LA**：`gray` 走原路径；`ya8`（LA PNG）自动转 `rgba` 并保留/放大 alpha，输出 RGBA。
- **BMP/TIFF/WebP/JPEG**：BMP（`bgr24/bgra`）、TIFF（`rgb24/rgba`）、WebP（`argb` 或 `yuva420p`）、JPEG（`yuvj420p→yuv420p`）均由 FFmpeg 自动协商，管线无需额外 `format=` 前缀。新滤镜对 BMP RGBA 与 16-bit RGBA PNG 保留 alpha（旧引擎经 WIC 会丢，属超集）。有损 RGBA WebP 的颜色差异来自 FFmpeg 与 libwebp 解码器差异（旧滤镜同样存在，alpha 与旧引擎 max diff=1）。
- **极小输入**：任一维 < `prepadding+1`（默认 11、spanv2 17）时，`realesrgan_capi.cpp` 在 `realesrgan_process_native` 里按边缘复制 pad 到阈值跑模型后裁回原区域，修掉上游镜像公式在极小维度越界导致的 1x1 全黑与颜色垃圾值；两维达标走原快路径、输出与修复前逐字节一致。<8px 颜色受模型固有语义限制，不承诺“正确”（旧独立引擎亦同）。

完整 18 个 alpha/像素格式用例与 16 个极小输入用例、逐像素对照数据与复跑方法见 [tests/README.md](tests/README.md) 与 `tests/evidence/`（其中的 Windows 数字为早先临时重编快照；当前正式 Windows 候选的复验见 `PLAN/final-candidates/filter-alpha-windows.json`，Linux 最终暂存的 lavapipe 结果见 `PLAN/final-candidates/filter-alpha-linux.json` 与 `PLAN/linux-build-report.md`）。

## Windows 构建（MSYS2 ucrt64）

前置条件（详见 `tools/ffmpeg-features.md`）：MSYS2 ucrt64 工具链、x264、nasm、pkgconf、Vulkan headers/loader、glslang、CMake，以及 `tools/ncnn-src`（Tencent/ncnn，含 glslang 子模块）、`tools/ffmpeg-src`（FFmpeg n9.0 源码树）。

```bash
# 1) 构建 ncnn 静态库（Vulkan 后端，MSYS2 ucrt64 MinGW）
bash tools/build_ncnn.sh            # 产出 tools/ncnn-build/src/libncnn.a
# 2) 构建带 realesrgan 滤镜的 ffmpeg（在仓库根；脚本会切到 /e/RE4x，可用 RE4X_REPO 覆盖）
bash ffmpeg-realesrgan/build_filter.sh   # 产出 tools/ffmpeg.exe（旧版备份 .bak）
```

- 脚本把本目录的滤镜源（`vf_realesrgan.c realesrgan_capi.* realesrgan.* *.spv.hex.h`）覆盖进 `tools/ffmpeg-src/libavfilter/`，幂等修改 `allfilters.c`、`Makefile`、`configure`（`realesrgan_filter_deps="swscale"`），然后 `make distclean` + 白名单 configure + `make`。
- 链接要点：`--extra-libs` 含 `-lstdc++` 触发 ffmpeg 用 C++ 链接器；`-static` 与 MinGW import lib 冲突，改用 `-static-libgcc -static-libstdc++`（`vulkan-1.dll` 为 Windows 系统库）。
- Windows 实测（2026-12-20）：早先 MSYS2 ucrt64 `make -j8 all` 的临时重编版 18/18 PASS（`tests/evidence/windows-report.json`，历史快照）。当前**最终候选** `tools/ffmpeg.exe` = **20,944,384 B**，SHA-256 `7f7eb12d872c6895ac9c4940f627634ead76abc8baf419cc171589aae9124063`（FFmpeg 9.0 同一白名单 configure；增加 alpha 输入的 stride staging + 逐行 packed、输出链接格式按协商处理，以及极小输入边缘复制 pad 后裁回的修复），集成后 `PLAN/final-candidates/filter-alpha-windows.json`（2026-12-20 18:10 复验）滤镜 alpha/像素格式 **18/18 PASS**（与旧独立引擎逐像素对照）、`test_small_input.py` **16/16 PASS**。此前各版构建均已淘汰（上一版已归档到 `PLAN/pre-smallfix/`），不随包；两份 tools 基线由 lead 同步。

## Linux 构建（Ubuntu 24.04 / WSL2 x86_64）

```bash
# 在仓库根目录（Linux 文件系统上执行，无需 root）
bash ffmpeg-realesrgan/linux/build-linux.sh [--rebuild-ncnn] [--stage]
# 或：bash ffmpeg-realesrgan/build_filter.sh   （检测到 Linux 后自动转调上面脚本）
```

- **已测试环境**：Ubuntu 24.04.3 LTS（WSL2，x86_64）、gcc/g++ 13.3、cmake 3.28.3、FFmpeg n9.0（`tools/ffmpeg-src` HEAD `d32b387`）、ncnn 源码快照含 bundled glslang 11.0.0。脚本仅测试 x86_64 Linux。
- **首次依赖**：Ubuntu 基础工具 `gcc g++ cmake make pkg-config git tar curl`、已 populate 的 apt 包列表、可访问 Ubuntu 镜像的网络、系统已有 `libvulkan1`（`/usr/lib/x86_64-linux-gnu/libvulkan.so.1`）。脚本用 `apt-get download` 获取 `nasm`、`libvulkan-dev`、`libx264-dev`、`zlib1g-dev` 并 `dpkg-deb -x` 到 `$RE4X_LINUX_BUILD/prefix/sysroot`，**不需要 root**。实测下载版本：nasm 2.16.01-1build1、libvulkan-dev 1.3.275.0-1build1、libx264-dev 2:0.164.3108+git31e19f9-1、zlib1g-dev 1:1.3.dfsg-3.1ubuntu2.3（pkg-config：x264 0.164.3108、zlib 1.3、vulkan 1.3.275）。
- **ncnn / glslang**：从仓库 `tools/ncnn-src` 复制到构建目录，CMake `Unix Makefiles`、Release、`NCNN_VULKAN=ON`、`NCNN_SYSTEM_GLSLANG=OFF`、`NCNN_BUILD_TOOLS/EXAMPLES/BENCHMARK/TESTS/PYTHON=OFF`、`NCNN_SHARED_LIB=OFF`、`NCNN_OPENMP=OFF`，产出静态 `libncnn.a` 与 glslang 静态库。
- **FFmpeg**：从 `tools/ffmpeg-src` 执行 `git archive HEAD` 取 pristine n9.0 到 `$BUILD/src/ffmpeg`（若该目录无 git 仓库，脚本回退用 `curl` 下载 GitHub `n9.0.tar.gz`）。configure 白名单与 Windows 同构（`--disable-everything --disable-network … --enable-gpl --enable-libx264 --enable-zlib --enable-swscale --pkg-config-flags=--static --enable-protocol=file,pipe`，demuxer/muxer/decoder/encoder/filter/parser 同第 3 节清单），静态链接 ncnn/glslang/libx264/zlib；运行时动态依赖仅系统 `libvulkan.so.1`、libc、libm 等。
- **产物**：`$RE4X_LINUX_OUT/ffmpeg`（默认 `~/re4x-linux-build/out/ffmpeg`）+ `ffmpeg.sha256`；`--stage` 另安装到仓库 `tools/linux/ffmpeg` 与 `tools/linux/ffmpeg.sha256`。脚本绝不触碰 Windows 的 `tools/`。可用环境变量：`RE4X_REPO`、`RE4X_LINUX_BUILD`、`RE4X_FFMPEG_SRC`、`RE4X_NCNN_SRC`、`RE4X_NCNN_BUILD`、`RE4X_DEBS_DIR`、`RE4X_LINUX_OUT`、`JOBS`。
- **构建内校验**：脚本断言 `ffmpeg -hide_banner -filters` 含 `realesrgan`，打印大小、sha256 与 `ldd`，并写 `ffmpeg.sha256`。日志/依赖版本记录在 `~/re4x-linux-build/logs/`。

- **Linux 构建/实测当前状态（2026-12-20 最终暂存）**：`tools/linux/ffmpeg` 已用含 stride staging + 逐行打包与极小/退化输入修复的源码在 WSL2 Ubuntu 24.04.3 / gcc 13.3 上实际跑 `build-linux.sh --rebuild-ncnn --stage` 构建并暂存为 **20,847,024 B**，SHA-256 `7974daf9502ec65ab1bca32d90b7fd20c580934b11f9a291041f397ed6adfbb8`（与 lead 同步的 tools 基线一致）；`ffmpeg version 9.0` / `built with gcc 13 (Ubuntu 13.3.0-6ubuntu2~24.04.2)`；ELF 64-bit PIE x86-64 stripped；`-hide_banner -filters` 含 `realesrgan`；`ldd` 实测仅 `linux-vdso`、`libm`、`libvulkan.so.1`、`libmvec`、`libc`、`ld-linux`。在 lavapipe 软件 Vulkan 上 `test_filter_alpha.py` **18/18 PASS**、`test_small_input.py` **16/16 PASS**（`PLAN/final-candidates/filter-alpha-linux.log`、`PLAN/final-candidates/filter-alpha-linux.json`，18:11；所有带 alpha 用例含唯一曾失败的 `webp_yuva420p_lossy_alpha` 均通过）。**Dozen 硬件后端推理数值正确但退出阶段仍 SIGSEGV/core dump（rc=139）**，不能写成硬件通过；硬件后端与 Linux 最终冻结版结论以 `PLAN/linux-build-report.md` 为准；Linux 侧真实资产 31/31、完整打包与 WSLg 冒烟已通过；真实桌面交互仍未验收；早先 13:02 的 17/18 属已由 staging 修复的旧二进制问题。

## 验证

```bash
# 滤镜是否注册
tools/ffmpeg.exe -hide_banner -filters | grep realesrgan                 # Windows / MSYS2
~/re4x-linux-build/out/ffmpeg -hide_banner -filters | grep realesrgan   # Linux / WSL

# 真实滤镜 alpha / 像素格式回归（18 用例；需含 alpha 补丁的 ffmpeg，旧构建会失败）
python ffmpeg-realesrgan/tests/test_filter_alpha.py \
  --ffmpeg <含补丁的 ffmpeg> --models tools/models \
  --baseline-engine <旧引擎路径，可选> --json <report.json>

# 图片 4x
ffmpeg -y -i test-data/input.jpg -vf "realesrgan=model=realesrgan-x4plus-anime:model_path=tools/models" TMP/filter_4x.png
# 视频单命令（2x：4x → lanczos 2x，保留音频）
ffmpeg -y -i test-data/onepiece_demo.mp4 \
  -vf "realesrgan=model=realesrgan-x4plus-anime:model_path=tools/models,scale=trunc(iw*2/8)*2:trunc(ih*2/8)*2:flags=lanczos" \
  -map 0:v:0 -map 0:a:0? -c:a copy -c:v libx264 -pix_fmt yuv420p TMP/out_filter.mp4
```

- 滤镜专项测试：**Windows 最终候选**（20,944,384 B / `7f7eb12d…` 的 `tools/ffmpeg.exe`）`test_filter_alpha.py` **18/18 PASS**（`PLAN/final-candidates/filter-alpha-windows.json` 18:10；早先临时重编版 `tests/evidence/windows-report.json` 也是 18/18，为历史快照）、`test_small_input.py` **16/16 PASS**。**Linux 最终暂存**（`7974daf9…` 的 `tools/linux/ffmpeg` 在 lavapipe 上：`PLAN/final-candidates/filter-alpha-linux.log`，2026-12-20 18:11）`test_filter_alpha.py` **18/18 PASS**、`test_small_input.py` **16/16 PASS**；Dozen 硬件后端推理数值正确但退出阶段仍 SIGSEGV/core dump（rc=139），不能写成硬件通过；硬件后端与 Linux 最终结论以 `PLAN/linux-build-report.md` 为准，Linux 侧真实资产 31/31、完整打包与 WSLg 冒烟已通过，真实桌面交互仍未验收，不把 lavapipe 候选结果等同于最终桌面验收。
- 应用层测试：`cargo test --manifest-path app/ext/re4x-native/Cargo.toml --no-fail-fast`（真实滤镜 + ffmpeg 集成测试，含 filter-only 专项）；详见仓库根 README 与 `PLAN/docs-linux-report.md`。
- 说明：lavapipe 是 CPU 软件 Vulkan，无硬件 GPU；其上的正确性通过不代表性能数据代表真实 GPU。

## 许可

- `vf_realesrgan.c` / `realesrgan_capi.*`：随 RE4x 项目许可分发（GPL-3.0）
- `realesrgan.cpp/h`：Real-ESRGAN-ncnn-vulkan（BSD-3-Clause，见文件头）
- ncnn / glslang：BSD 系许可，静态链接进 ffmpeg（ffmpeg 本体 GPLv2+；随包源码获取途径见 `tools/ffmpeg-features.md` 第 8 节）
- 本目录的测试脚本/证据只用于开发验证，不随发行包分发
