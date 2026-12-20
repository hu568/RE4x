# ffmpeg-realesrgan：FFmpeg 内嵌 Real-ESRGAN 滤镜

本目录将 Real-ESRGAN（ncnn-Vulkan）编入 FFmpeg 9.0，提供 `realesrgan` 滤镜。它是 RE4x 图片与视频超分的**唯一推理路径**。

## 工作方式

```text
输入 → FFmpeg 解码与格式协商 → realesrgan（固定 4x） → scale / crop / blend → 编码输出
```

- **进程内推理**：帧以 AVFrame 在滤镜链内传递。视频只需一个 FFmpeg 进程和一条命令，不写中间帧文件，也不反复启动独立引擎。
- **固定 4x，再缩放到目标**：模型始终输出 4x。后续 `scale` 负责 1–8x 或精确尺寸，`crop`、`pad`、`blend` 等滤镜负责裁剪、填充和双模型混合。
- **没有独立引擎或回退路径**：发行包不再携带 `realesrgan-ncnn-vulkan` 和 `vcomp140.dll`。FFmpeg 或滤镜缺失时，应用直接报错，不退回抽帧方案。

## 快速使用

以下命令均在仓库根目录执行。先准备包含当前滤镜的 FFmpeg，以及 `tools/models/` 中成对的 `.param`、`.bin` 模型文件。

```bash
# 按平台选择一个二进制：
FFMPEG=tools/ffmpeg.exe        # Windows / MSYS2
# FFMPEG=tools/linux/ffmpeg    # Linux / WSL2

# 确认滤镜已注册
"$FFMPEG" -hide_banner -filters | grep realesrgan

# 图片：直接输出模型的 4x 结果
"$FFMPEG" -y -i input.png \
  -vf "realesrgan=model=realesrgan-x4plus-anime:model_path=tools/models" \
  output-4x.png

# 视频：模型 4x → lanczos 2x，保留原音频
"$FFMPEG" -y -i input.mp4 \
  -vf "realesrgan=model=realesrgan-x4plus-anime:model_path=tools/models,scale=trunc(iw*2/8)*2:trunc(ih*2/8)*2:flags=lanczos" \
  -map 0:v:0 -map 0:a:0? -c:a copy \
  -c:v libx264 -pix_fmt yuv420p output-2x.mp4
```

`model_path` 相对于 **FFmpeg 进程的工作目录**解析，因此上面的示例使用 `tools/models`。应用内部以 `tools/` 为基准构造正斜杠相对路径。

手工传入含特殊字符的路径时，需要处理 FFmpeg 的两层转义：

| 层级 | 需要转义的字符 |
| --- | --- |
| 选项层 | `\`、`'`、`:` |
| 滤镜图层 | 再处理 `\`、`'`、`[`、`]`、`,`、`;` |

日常使用优先选择不含这些字符的相对路径，避免双重转义带来的错误。

## 滤镜参数

| 参数 | 默认值 | 说明 |
| --- | --- | --- |
| `model` | `realesrgan-x4plus-anime` | 模型基名，不带 `.param`、`.bin` 后缀 |
| `model_path` | `models` | 模型目录，可使用相对路径或绝对路径 |
| `gpuid` | `-1` | Vulkan 设备索引；`-1` 表示自动选择 |
| `tilesize` | `0` | 分块尺寸；`0` 表示按显存自动选择 200、100、64 或 32 |
| `tta` | `0` | 测试时增强；开启后执行 8 次推理，更稳定，但计算量约为 8 倍 |

模型倍率不由这些参数修改。需要 2x、其他比例或精确尺寸时，在 `realesrgan` 后串联 `scale`。

## 像素格式与边界行为

### 格式协商

FFmpeg 会在滤镜前自动完成大多数格式转换，通常不需要额外添加 `format=`。

| 输入或场景 | 当前行为 |
| --- | --- |
| 不透明格式 | 使用 3 通道 BGR24 路径，RGB 整体经过模型推理 |
| 带 alpha 的格式 | 转为 RGBA；RGB 经过模型，alpha 由 GPU bicubic 单独放大 4x |
| 16-bit RGB、RGBA、灰度 | 自动降为 8-bit；RGBA 的 alpha 保留 |
| `pal8` 调色板 PNG | 自动转为 `rgb24`；tRNS 透明丢失，与旧独立引擎行为一致 |
| `gray` / `ya8` | 灰度走原路径；灰度加 alpha 的 `ya8` 自动转 RGBA 并保留 alpha |
| BMP、TIFF、WebP、JPEG | 由 FFmpeg 自动协商输入格式，无需在应用管线中统一加 `format=` |

有损 RGBA WebP 与旧独立引擎之间的颜色差异，来自 FFmpeg 与 libwebp 的解码路径差异，不是 alpha 处理回归。

如未来必须保留调色板 PNG 的 tRNS，可在滤镜前显式使用 `format=rgba`。这会改变沿用旧引擎的历史行为，需要另行决策，不是当前默认行为。

### 透明通道的实现要点

带 alpha 的输入使用以下路径：

1. swscale 将协商格式转换为**行 stride 对齐到 64 字节**的 RGBA staging 缓冲。
2. 滤镜逐行复制并打包为 `stride == width × 4` 的紧致 RGBA，避免 swscale SIMD 转换写过紧致行尾。
3. `realesrgan_process_rgba` 调用引擎的 4 通道路径：RGB 走模型，alpha 走 GPU bicubic。
4. 输出侧按协商后的 `outlink->format` 创建 swscale 上下文，再写回输出帧。

不透明输入继续使用 `align=1`、`stride == width × 3` 的 BGR24 路径。CAPI 统一约定 `realesrgan_process` 接收 BGR24、`realesrgan_process_rgba` 接收 RGBA，并在桥接层处理 R/B 适配，避免平台间红蓝通道交换。

### 极小或退化尺寸

任一维小于 `prepadding + 1` 时，滤镜先按边缘复制补边，推理后再裁回原区域：

- 普通模型的最小原始维度为 11，对应 `prepadding = 10`。
- 名称包含 `spanv2` 的模型最小原始维度为 17，对应 `prepadding = 16`。
- 两个维度都达到阈值时仍走原快路径，输出与修复前逐字节一致。

补边可以修复 1×1 等输入的全黑和越界问题，但小于 8 px 的颜色仍受模型语义限制，不承诺视觉上“正确”。

## Windows 构建

### 准备环境

在 **MSYS2 UCRT64** 终端中操作，并准备：

| 路径 | 内容 |
| --- | --- |
| `tools/ncnn-src/` | Tencent/ncnn 源码，包含 bundled glslang 子模块 |
| `tools/ffmpeg-src/` | FFmpeg n9.0 源码树 |
| `tools/ncnn-build/` | 静态 ncnn 构建目录，由下一步生成 |

安装构建依赖：

```bash
pacman -S --needed base-devel mingw-w64-ucrt-x86_64-toolchain \
  mingw-w64-ucrt-x86_64-x264 mingw-w64-ucrt-x86_64-nasm \
  mingw-w64-ucrt-x86_64-pkgconf \
  mingw-w64-ucrt-x86_64-vulkan-headers mingw-w64-ucrt-x86_64-vulkan-loader \
  mingw-w64-ucrt-x86_64-glslang cmake
```

### 构建并安装

> **先检查路径**：`tools/build_ncnn.sh` 当前仍含 `/e/RE4x` 和 `/e/RE+SPANV2` 的历史路径，也不读取 `RE4X_REPO`。使用其他 checkout 时，先适配该脚本，或准备等效的 `tools/ncnn-build/src/libncnn.a`。

```bash
# 1. 构建静态 ncnn；确认脚本路径已适配当前环境
bash tools/build_ncnn.sh

# 2. 从仓库根目录构建 FFmpeg，并显式指定当前 checkout
RE4X_REPO="$PWD" bash ffmpeg-realesrgan/build_filter.sh
```

`build_filter.sh` 自己的默认仓库路径也是 `/e/RE4x`，所以其他 checkout 不应省略 `RE4X_REPO`。

构建脚本会依次执行：

1. 将本目录的滤镜、CAPI、引擎和 shader 头文件复制到 `tools/ffmpeg-src/libavfilter/`。
2. 幂等修改 `allfilters.c`、`Makefile` 和 `configure`，注册滤镜并声明 `swscale` 依赖。
3. 按白名单 configure，再执行 `make`。完整参数以脚本为准，本文不维护第二份副本。
4. 将产物安装为 `tools/ffmpeg.exe`；已有文件先备份为 `tools/ffmpeg.exe.bak`。

> 构建会改写本地 FFmpeg 源码树并替换 `tools/ffmpeg.exe`，不要在包含未保存修改的源码树中直接运行。

链接上使用 `-static-libgcc -static-libstdc++`，并将 x264、zlib、winpthread 固定到静态归档，避免额外 DLL 依赖。`vulkan-1.dll` 仍由 Windows 系统提供。

## Linux 构建

支持环境为 **Ubuntu 24.04 x86_64（含 WSL2）**。其他发行版和架构尚未验证。

首次构建需要：

- 基础工具：`gcc`、`g++`、`cmake`、`make`、`pkg-config`、`git`、`tar`、`curl`。
- 可用的 apt 软件包索引和 Ubuntu 镜像网络访问。
- 系统 Vulkan loader：`/usr/lib/x86_64-linux-gnu/libvulkan.so.1`，通常由 `libvulkan1` 提供。
- 仓库中的 `tools/ncnn-src/`，包含 bundled glslang。

在仓库根目录执行：

```bash
bash ffmpeg-realesrgan/linux/build-linux.sh --rebuild-ncnn --stage
```

| 选项 | 作用 |
| --- | --- |
| `--rebuild-ncnn` | 强制干净重建静态 ncnn 与 glslang；已有构建可省略 |
| `--stage` | 额外安装到 `tools/linux/ffmpeg`，并生成、校验 `ffmpeg.sha256` |

在 Linux 上运行 `ffmpeg-realesrgan/build_filter.sh` 也会自动转调上述脚本。

### 脚本行为与产物

1. 用 `apt-get download` 下载 nasm、Vulkan 开发文件、libx264 和 zlib，再用 `dpkg-deb -x` 解压到私有 sysroot。构建本身不需要 root。
2. 从 `tools/ncnn-src/` 复制源码，静态构建 ncnn 和 bundled glslang；关闭 OpenMP、工具、示例、benchmark、测试和 Python 绑定。
3. 优先通过 `git archive HEAD` 从 `tools/ffmpeg-src/` 获取 pristine n9.0；该目录不是 Git 仓库时，回退为下载 FFmpeg `n9.0.tar.gz`。
4. 构建 FFmpeg，检查 `realesrgan` 是否注册，并输出文件大小、SHA-256 和 `ldd` 结果。

默认产物为 `~/re4x-linux-build/out/ffmpeg` 和同目录的 `ffmpeg.sha256`。日志与依赖版本记录位于 `~/re4x-linux-build/logs/`。脚本不会触碰 Windows 的 `tools/ffmpeg.exe`。

### 可覆盖的环境变量

| 变量 | 默认值或用途 |
| --- | --- |
| `RE4X_REPO` | 仓库根目录；默认按脚本位置推导 |
| `RE4X_LINUX_BUILD` | 构建根目录，默认 `~/re4x-linux-build` |
| `RE4X_FFMPEG_SRC` | FFmpeg 源码目录，默认 `$RE4X_LINUX_BUILD/src/ffmpeg` |
| `RE4X_NCNN_SRC` | ncnn 源码目录，默认 `$RE4X_LINUX_BUILD/src/ncnn` |
| `RE4X_NCNN_BUILD` | ncnn 构建目录，默认 `$RE4X_LINUX_BUILD/ncnn-build` |
| `RE4X_DEBS_DIR` | 下载的 deb 缓存目录，默认 `$RE4X_LINUX_BUILD/debs` |
| `RE4X_LINUX_OUT` | 输出目录，默认 `$RE4X_LINUX_BUILD/out` |
| `JOBS` | 并行任务数，默认 `nproc` |

## 构建后的必要更新

更新任一平台的 FFmpeg 或模型后，必须：

1. 同步 `PLAN/tools-baseline.sha256` 与 `xtask/tools-baseline.sha256`。
2. 运行下方的滤镜专项测试和应用集成测试。
3. 保留 SHA-256 校验，不要绕过打包基线。

运行时布局、默认模型和工具准备方式另见 [tools/ 目录说明](../tools/TOOLS.md)。

## 验证

### 滤镜专项回归

需要 Python 3.9+、Pillow 和 numpy。以下示例使用 Windows 工具路径；Linux 可改为 `python3` 和 `tools/linux/ffmpeg`。

```bash
# alpha 与像素格式
python ffmpeg-realesrgan/tests/test_filter_alpha.py \
  --ffmpeg tools/ffmpeg.exe --models tools/models \
  --json ffmpeg-realesrgan/tests/evidence/alpha-report.json

# 极小或退化尺寸
python ffmpeg-realesrgan/tests/test_small_input.py \
  --ffmpeg tools/ffmpeg.exe --models tools/models \
  --json ffmpeg-realesrgan/tests/evidence/small-input-report.json
```

可选的旧引擎或参考 FFmpeg 对比参数、覆盖范围和报告格式见 [滤镜测试说明](tests/README.md)。

### 应用集成测试

```bash
cargo test --manifest-path app/ext/re4x-native/Cargo.toml --no-fail-fast
cargo test --manifest-path app/ext/re4x-native/Cargo.toml --test real_assets -- --test-threads=1
```

真实资产测试会执行实际滤镜推理，应串行运行，避免并发争用 GPU。完整测试入口见 [测试与验证](../docs/testing.md)。

> lavapipe 是 CPU 软件 Vulkan，其通过结果不代表硬件 Vulkan 已验收。当前 Dozen 硬件后端虽能得到正确推理数值，退出阶段仍有 SIGSEGV；平台边界以 [测试与验证](../docs/testing.md) 为准。

## 源码导航

| 文件或目录 | 职责 |
| --- | --- |
| `vf_realesrgan.c` | FFmpeg 滤镜入口：格式协商、alpha staging、帧调度与输出转换 |
| `realesrgan_capi.h` / `.cpp` | C/C++ 桥接：模型加载、BGR24/RGBA 接口、极小输入补边和 ncnn 生命周期 |
| `realesrgan.h` / `.cpp` | Real-ESRGAN ncnn-Vulkan 推理实现，包含 RGB 模型路径和 alpha GPU bicubic 路径 |
| `realesrgan_*.spv.hex.h` | 离线生成的预处理、后处理 SPIR-V shader 头文件 |
| `build_filter.sh` | Windows/MSYS2 构建入口；Linux 下转调 Linux 脚本 |
| `linux/build-linux.sh` | Linux x86_64 的私有依赖、ncnn、FFmpeg 构建与暂存流程 |
| `tests/` | alpha、像素格式和极小输入回归脚本；详细说明见 `tests/README.md` |

## 许可

| 组件 | 许可与说明 |
| --- | --- |
| `vf_realesrgan.c`、`realesrgan_capi.*` | 随 RE4x 项目以 GPL-3.0 分发 |
| `realesrgan.cpp` / `.h` | 来自 Real-ESRGAN-ncnn-vulkan，BSD-3-Clause；见文件头 |
| FFmpeg | 使用 `--enable-gpl --enable-libx264`，整体为 GPLv2+；上游为 [FFmpeg n9.0](https://github.com/FFmpeg/FFmpeg/tree/n9.0) |
| libx264 | GPL-2.0+，静态链接；上游见 [VideoLAN/x264](https://code.videolan.org/videolan/x264) |
| zlib | 静态链接；上游见 [madler/zlib](https://github.com/madler/zlib) |
| ncnn / glslang | BSD 系许可，静态链接进 FFmpeg |

本目录提供构建时注入的滤镜源码；完整 configure 参数和注册修改由构建脚本给出。测试脚本与证据只用于开发验证，不随发行包分发。
