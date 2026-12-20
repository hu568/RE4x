# ffmpeg-realesrgan 滤镜测试（alpha / 像素格式 / 极小输入）

本目录是 `realesrgan` 滤镜的自动化回归测试，对应共享任务 `filter-alpha` / `filter-formats` / `small-input-regression`。
包含两套脚本：`test_filter_alpha.py`（18 例 alpha/像素格式）与 `test_small_input.py`（16 例极小/退化尺寸）。
脚本不依赖仓库里的测试图片：每次运行用 Pillow + numpy 在临时目录生成全部样张（16-bit PNG 用标准库写）。

## 文件

| 文件 | 说明 |
|---|---|
| `test_filter_alpha.py` | 18 个用例的端到端测试：真实调用目标 ffmpeg 的 `realesrgan` 滤镜（真实 ncnn/Vulkan 推理），检查 alpha、RGB 通道顺序、输入/输出像素格式；可选与旧独立引擎逐像素对比 |
| `test_small_input.py` | 16 个极小/退化尺寸用例：1x1、1xN/Nx1、阈值（prepadding+1）上下、spanv2 阈值；断言 exit0/4x 尺寸/非全黑/alpha；可选 `--reference-ffmpeg` 对达标尺寸做逐字节一致对照 |
| `evidence/windows-report.json` | 2026-12-20 Windows 临时重编 ffmpeg 的完整实测结果（18/18 PASS） |
| `evidence/windows-2026-12-20-hashes.txt` | 当时冻结的滤镜源码、临时 ffmpeg、未改动的 tools 哈希及测试命令 |

## 运行

需要 Python 3.9+、Pillow、numpy（Windows 可用工作区 bundled Python；Linux 需自备 Pillow/numpy）。
在仓库根目录：

```bash
python ffmpeg-realesrgan/tests/test_filter_alpha.py \
    --ffmpeg tools/ffmpeg.exe --models tools/models \
    --baseline-engine tools/realesrgan-ncnn-vulkan.exe \
    --json ffmpeg-realesrgan/tests/evidence/report.json
```

- `--ffmpeg`：必须是包含本次 alpha 补丁的 ffmpeg（默认 `<repo>/tools/ffmpeg.exe`；2026-09-27 旧构建会丢 alpha，必然失败）。
- `--models`：模型目录，默认 `<repo>/tools/models`；脚本以 `models` 目录的父目录为 cwd、用相对目录名 `model_path=<models basename>` 调滤镜。
- `--model`：默认 `realesrgan-x4plus-anime`。
- `--baseline-engine`：可选，旧独立引擎 `realesrgan-ncnn-vulkan(.exe)`；给了就对每个用例生成旧引擎 PNG 并对比（Linux 无旧 exe 时可省略，仍会做全部结构性检查：无红蓝交换、alpha 保留/渐变/棋盘、格式/尺寸）。
- `--json`：写出逐用例 checks 的机器可读报告；`--work-dir`/`--keep` 可保留输入、输出、日志。
- Linux：`python3 ffmpeg-realesrgan/tests/test_filter_alpha.py --ffmpeg /path/to/ffmpeg --models /path/to/models --json ...`。

退出码：0 = 全部用例通过；1 = 有失败；2 = ffmpeg/模型目录/滤镜不可用。

## 用例与样张

所有样张 24×24，模型 4x 输出 96×96。颜色样张是不对称四象限：左上红(230,30,20)、右上绿(20,210,40)、左下蓝(25,50,230)、右下橙(240,150,20)；四象限中心色必须保持红/绿/蓝/橙，可直接抓 Linux 红蓝交换。

| 用例 | 输入 | ffmpeg 解码/协商输入格式 | 输出 PNG 模式 | alpha 检查 |
|---|---|---|---|---|
| png_rgb24 | RGB PNG | rgb24 | RGB | 全 255 |
| png_rgba_gradient | RGBA PNG，水平 alpha 0→255 渐变 | rgba | RGBA | 4x 后仍 0→255 单调渐变，中点≈128 |
| png_rgba_checker | RGBA PNG，8px 棋盘 alpha 0/255 | rgba | RGBA | 有 0/255/中间值（GPU bicubic 过渡） |
| png_la_gray_alpha | LA PNG（灰+alpha 渐变） | ya8（FFmpeg 自动转 rgba） | RGBA | 255→0 渐变保留 |
| bmp_bgr24 | 24-bit RGB BMP | bgr24 | RGB | 全 255 |
| bmp_bgra | 32-bit RGBA BMP | bgra | RGBA | 0→255 渐变保留 |
| tiff_rgb24 | RGB TIFF | rgb24 | RGB | 全 255 |
| tiff_rgba | RGBA TIFF | rgba | RGBA | 0→255 渐变保留 |
| webp_argb_opaque | 无损 RGB WebP | argb（解码器固定输出带 alpha） | RGBA | 全 255 |
| webp_argb_lossless_alpha | 无损 RGBA WebP | argb | RGBA | 0→255 渐变保留 |
| webp_yuva420p_lossy_alpha | 有损 RGBA WebP | yuva420p | RGBA | 0→255 渐变保留 |
| png_rgb48be | 16-bit RGB PNG | rgb48be（FFmpeg 自动降 8-bit） | RGB | 全 255 |
| png_rgba64be | 16-bit RGBA PNG | rgba64be（自动转 rgba，8-bit） | RGBA | 0→255 渐变保留 |
| png_gray8 | 8-bit 灰度 PNG | gray | L | 无 alpha |
| png_gray16be | 16-bit 灰度 PNG | gray16be（自动转 gray，8-bit） | L | 无 alpha |
| png_pal8 | 调色板 PNG | pal8（滤镜前自动转 rgb24） | RGB | 无 alpha |
| png_pal8_trns | 带 tRNS 透明调色板的 PNG | pal8（滤镜前自动转 rgb24） | RGB | **透明丢失**（与旧引擎 WIC 结果一致） |
| jpeg_yuvj420p | JPEG (yuvj420p) | yuvj420p（自动转 yuv420p） | RGB | 无 alpha |

16-bit PNG 由脚本自行写入（color type 0/2/6，bit depth 16，大端样本值 = 8-bit 值×257）；`rgba16.png` 的 alpha 与 `rgba.png` 同梯度。

## 极小/退化尺寸回归（test_small_input.py）

覆盖滤镜在**任一边小于模型感受野阈值 `prepadding+1`**（默认模型 11，spanv2 17）时的行为。上游 preproc shader 的镜像公式在维度 < `prepadding+1` 时反射坐标为负、模型越界读，1x1 会整幅全黑；滤镜现按**边缘复制 pad 到 `prepadding+1` 后推理、再裁回原区域**消除越界，两维达标的正常输入仍走原快路径（输出与修复前逐字节一致）。

```bash
# Windows
python ffmpeg-realesrgan/tests/test_small_input.py --ffmpeg tools/ffmpeg.exe --models tools/models \
    --json ffmpeg-realesrgan/tests/evidence/small-input.json
# Linux（WSL 需先 export VK_ICD_FILENAMES=<可用 ICD>，例如 lavapipe lvp_icd.json）
python3 ffmpeg-realesrgan/tests/test_small_input.py --ffmpeg tools/ffmpeg --models tools/models \
    --reference-ffmpeg <修复前正式二进制，可选> --json <report.json>
```

- 参数：`--ffmpeg`（默认 `<repo>/tools/ffmpeg.exe`）、`--models`（默认 `<repo>/tools/models`）、`--model`（默认 `realesrgan-x4plus-anime`）、`--reference-ffmpeg`（对达标尺寸断言逐字节等于参考）、`--baseline-engine`（对达标尺寸与旧引擎 RGB 对照）、`--work-dir`/`--keep`、`--json`。
- 断言：退化用例检查 exit0、4x 尺寸、输出模式、**非全黑**（`rgb.max()>8`），rgba 且两维 > 1 时断言 alpha 存在；`<8px` **不做**颜色象限断言（模型固有语义，不判“正确”）；阈值用例检查 10x10/16x16（下方）与 11x11/17x17（达标）及奇数尺寸。
- 实测：修复后 **16/16 PASS**（含 spanv2 16/17、11x11/17x17/24x24 的 byte_identical_to_reference=ok）；对修复前二进制为 **14/16**（恰为 `degenerate_rgb_1x1` / `degenerate_rgba_1x1` 的 not_black 失败），证明能捕获全黑回归。详见 `PLAN/small-input-report.md`。

## 实测结果（Windows，2026-12-20）

目标二进制为从 `tools/ffmpeg-src` 拷到 `C:\dev\re4x-filter-win\ffmpeg-src` 的临时构建（未覆盖 `tools/ffmpeg.exe`）：

```bash
# 在 MSYS2 ucrt64 bash 中，把 repo 的 3 个滤镜源文件覆盖到临时树的 libavfilter/ 后：
export MSYSTEM=UCRT64; export PATH=/usr/bin:/ucrt64/bin:/c/Program\ Files/CMake/bin:$PATH
cd /c/dev/re4x-filter-win/ffmpeg-src && make -j8 all   # EXIT 0，产物 20942848 B
```

Windows 结果：**18/18 PASS**（详见 `evidence/windows-report.json`）。与旧独立引擎 `tools/realesrgan-ncnn-vulkan.exe` 同模型逐像素对比的实测值（max / mean，0–255）：

| 用例 | 旧引擎输出模式 | 新滤镜输出模式 | alpha max diff | RGB max diff | RGB mean diff | 说明 |
|---|---|---|---|---|---|---|
| png_rgb24 | RGB | RGB | 0 | 2 | 0.074 | 3 通道路径与旧滤镜一致 |
| png_rgba_gradient | RGBA | RGBA | **0** | 2 | 0.074 | alpha 逐像素相同 |
| png_rgba_checker | RGBA | RGBA | **0** | 2 | 0.074 | 棋盘 alpha（含 bicubic 过渡）相同 |
| png_la_gray_alpha | RGBA | RGBA | **0** | 1 | 0.037 | ya8→rgba 自动转换保留 alpha |
| bmp_bgr24 | RGB | RGB | 0 | 2 | 0.074 | |
| bmp_bgra | RGB（旧丢 alpha） | RGBA | 旧无 alpha | 2 | 0.074 | 新滤镜保留 BMP alpha（超集，非回归） |
| tiff_rgb24 | RGB | RGB | 0 | 2 | 0.074 | |
| tiff_rgba | RGBA | RGBA | **0** | 2 | 0.074 | |
| webp_argb_opaque | RGB | RGBA(全255) | 0 | 2 | 0.074 | WebP 解码恒为 argb |
| webp_argb_lossless_alpha | RGBA | RGBA | **0** | 3 | 0.088 | |
| webp_yuva420p_lossy_alpha | RGBA | RGBA | 1 | 120 | 5.639 | alpha 等价；颜色差异来自 FFmpeg 解码为 yuva420p（sws）vs 旧引擎 libwebp 直接解码，旧滤镜(丢alpha)对旧引擎同样 max 120/mean 6.28 |
| png_rgb48be | RGB | RGB | 0 | 5 | 0.442 | 16-bit 自动降 8-bit |
| png_rgba64be | RGB（旧丢 alpha） | RGBA | 旧无 alpha | 5 | 0.442 | 新滤镜保留 16-bit RGBA 的 alpha（8-bit） |
| png_gray8 | RGB | L | 0 | 4 | 0.611 | 灰度值保持 |
| png_gray16be | RGB | L | 0 | 7 | 1.067 | 16-bit 灰度自动降 8-bit |
| png_pal8 | RGB | RGB | 0 | 3 | 0.075 | |
| png_pal8_trns | RGB | RGB | 0 | 3 | 0.075 | 旧/新都输出不透明 RGB |
| jpeg_yuvj420p | RGB | RGB | 0 | 57 | 2.873 | JPEG 解码 FFmpeg vs WIC 的舍入差异（非 alpha 路径） |

### 特殊格式结论（供管线/文档引用）

- **透明通道**：滤镜现在对任何带 alpha 的协商格式（RGBA/BGRA/ARGB/ABGR/YUVA420P/422P/444P）走 4 通道 RGBA 路径：sws 转 packed RGBA → CAPI `realesrgan_process_rgba` → 引擎 4 通道路径（RGB 走模型，alpha 复用旧引擎同款 GPU bicubic 4x）→ sws 转回协商格式。不透明格式保持原 3 通道 BGR24 路径不变。
- **调色板**：`pal8` 不在滤镜格式列表，FFmpeg 在滤镜前自动 `pal8→rgb24`；原 PNG tRNS 调色板透明被丢弃，输出不透明 RGB。旧独立引擎（WIC）对同一 `palette_trns.png` 也输出不透明 RGB，行为一致。若未来需要保留 tRNS alpha，需在链前显式 `format=rgba`（FFmpeg 的 pal8→rgba 可保留），但会偏离旧行为，建议另行决策。
- **16-bit**：滤镜/引擎只做 8-bit；`rgb48be→rgb24`、`rgba64be→rgba`（alpha 保留）、`gray16be→gray` 由 FFmpeg 自动插 `auto_scale` 在滤镜前完成，输出 8-bit PNG。旧引擎经 WIC 也是 8-bit，且对 16-bit RGBA 丢 alpha；新滤镜 RGBA 路径保留 alpha。
- **灰度/LA**：`gray` 走原路径；`ya8`（LA PNG）自动转 `rgba` 后保留并放大 alpha，输出 RGBA。
- **BMP/TIFF/WebP/JPEG**：无需管线 `format=` 归一化；BMP(bgr24/bgra)、TIFF(rgb24/rgba)、WebP(argb 或 yuva420p)、JPEG(yuvj420p→yuv420p) 均由 FFmpeg 自动协商。
- **WebP**：解码器对无损 WebP（含不透明）输出 `argb`，对 default 有损 RGBA WebP 输出 `yuva420p`；两者都由新滤镜的 alpha 路径处理。有损 WebP 的颜色差异是 FFmpeg 与 libwebp 解码器差异（旧滤镜在这个输入上已存在同样差异），alpha 与旧引擎 max diff=1。

## Linux 实测

由 linux-builder（task-3）在 Ubuntu WSL2 的 lavapipe 软件 Vulkan 上用最终冻结源码重建并复测：`test_filter_alpha.py` **18/18 PASS**、`test_small_input.py` **16/16 PASS**（`PLAN/small-input-report.md`、`PLAN/linux-build-report.md`，以及 `ffmpeg-realesrgan/linux/evidence/`）。**Dozen 硬件后端推理数值正确但退出阶段仍 SIGSEGV/core dump（rc=139）**，不能写成硬件通过；Linux 侧真实资产 31/31、完整打包与 WSLg 冒烟已通过；真实桌面交互仍未验收。

## 备注

- 脚本内 `BASELINE_RULES` 的容差是对上述实测数据的保守放大；旧引擎对 BMP RGBA / 16-bit RGBA 丢 alpha 属旧引擎限制，新滤镜为严格超集，基线对比时明示 `alpha=skip`。
- `tools/ffmpeg.exe` 已由 lead 用本次源码正式重编为最终候选（20,944,384 B / `7f7eb12d…`），Linux `tools/linux/ffmpeg` 为最终暂存（20,847,024 B / `7974daf9…`）；2026-09-27 旧版不含 alpha 补丁；`PLAN/pre-smallfix/` 的参考二进制含 alpha 但不含极小/退化输入修复，均不是当前交付。
- 本目录只含测试与实测证据，不含工具二进制。
