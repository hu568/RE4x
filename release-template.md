<!--
RE4x GitHub Release 说明模板（与历史 Release 格式一致）

使用方法：
1. 复制本文件「模板正文」（HTML 注释之后的部分）到 release/v<版本>-notes.md
   （release/ 目录已 gitignore，notes 文件不进仓库；文件名如 v3.1.0-notes.md）
2. 替换占位符：
   - {{TAG}}      新版本号（如 v3.1.0）
   - {{PREV_TAG}} 上一版本号（如 v3.0.0，用于「修复（自 …）」与 Full Changelog 对比链接）
   - {{FIXES}}    本次修复/变更条目，照 CHANGELOG 要点写：
     每条一行「- **加粗标题**（[issue #N](链接)）: 一句说明——问题现象、原因、现在的行为」
     没有 issue 时省略括号链接
3. 「✨ 新特性」「📦 使用方法」「⚖️ 许可」三个小节是固定段落，每次原样保留
   （新特性段落若跨版本有变化，随版本更新其内容，但保留这三个小节标题与顺序）
4. 发行包由仓库根目录的 xtask 按平台生成（完整构建需在对应宿主上执行；
   本轮 v3.1.0 目标为本地验收包，不创建 GitHub Release）：
     cargo run --manifest-path xtask/Cargo.toml -- package --target windows
   → release/RE4x-SD-Enhance-{{TAG}}-windows-x86_64/ 与同名 .zip
     cargo run --manifest-path xtask/Cargo.toml -- package --target linux   # Linux/WSL 宿主
   → release/RE4x-SD-Enhance-{{TAG}}-linux-x86_64/ 与同名 .tar.gz
   （{{TAG}} 已含前缀 v，故归档名为 RE4x-SD-Enhance-{{TAG}}-<platform>-<arch>；
    旧 v3.0.0 的 Windows 路径 release/RE4x-SD-Enhance-v3.0.0/ + .zip 不再由新版本生成）
5. 创建或更新 Release（同时上传 Windows 与 Linux 归档；只发单平台时删掉另一项）：

   gh release create {{TAG}} \
     release/RE4x-SD-Enhance-{{TAG}}-windows-x86_64.zip \
     release/RE4x-SD-Enhance-{{TAG}}-linux-x86_64.tar.gz \
     --repo hu568/RE4x --title "RE4x SD Enhance {{TAG}}" \
     --notes-file release/{{TAG}}-notes.md

   已发布的 Release 更新说明用：gh release edit {{TAG}} --notes-file ...
-->
便携式 AI 图片/视频放大工具包（Windows 10/11 x64 与 Linux x86_64）。无需安装、无需 CUDA/PyTorch、无需浏览器/WebView2、无需 Python/Node；Windows 解压双击 `RE4x SD Enhance.exe` 即用，Linux 解压后运行根目录无扩展名的可执行文件。

## 🔧 修复（自 {{PREV_TAG}}）

{{FIXES}}

## ✨ 新特性（{{TAG}}：filter-only 单引擎与 Linux 支持）

- **单一推理路径（filter-only）**：图片（单张 / 批量 / 目录批量 / 尺寸 contain·cover / 双模型混合）与视频（单遍滤镜、MP4/MOV/GIF；固定只用第一模型，视频页不显示第二模型/混合设置）统一走 **ffmpeg 内嵌 realesrgan 滤镜（Real-ESRGAN · ncnn-Vulkan），模型固定 4x 后由 ffmpeg 缩放到目标倍率**；不再随包携带独立的 `realesrgan-ncnn-vulkan` 引擎及其 `vcomp140.dll`，也没有抽帧回退。滤镜缺失或 ffmpeg 不可用时直接给出可操作的中文错误
- **透明图与像素格式**：带 alpha 的 PNG/WebP/TIFF/BMP 等按 RGBA 四通道路径放大（RGB 走模型、alpha 走 GPU bicubic 4x，与旧引擎等价）；16-bit 自动降 8-bit（RGBA64 保留 alpha）、灰度/LA、BMP/TIFF/WebP/JPEG 自动协商；调色板 PNG 的 tRNS 透明仍与旧行为一致地丢弃
- **Linux x86_64 支持**：同一份 TSX 界面经 NSH 的 GTK 4 后端运行；Rust 侧提供 Unix 进程组清理、`xdg-open` 系统集成、平台工具名/日志路径、XDG Desktop Portal 文件对话框与滤镜自检；新增 Linux 版 ffmpeg 构建脚本与跨平台 `xtask`（`--target windows|linux`、Linux `.tar.gz`、`/proc` 端口检查冒烟）
- **拖放与文案修正**：Linux 文件管理器拖入的 `file:` URI / 裸 POSIX 路径按平台正确解析；「关于」改为统一的 filter-only 说明并补充 Linux 可用的等宽字体回退
- **原生桌面 GUI**：保留四个功能页、原生文件对话框与拖拽、深浅主题、启动自检、缓存清理、结果「打开 / 所在文件夹 / 另存为…」、日志每日轮转 7 天；不引入 WebView，不联网、不监听端口

## 📦 使用方法

下载对应平台的归档（均在各自顶层目录 `RE4x-SD-Enhance-{{TAG}}-<platform>-x86_64/` 下）：

1. **Windows**：解压 `RE4x-SD-Enhance-{{TAG}}-windows-x86_64.zip`，双击目录根部的 `RE4x SD Enhance.exe`（保持 `nsh/` 与 `tools/` 与 exe 同目录，勿删）
2. **Linux**：`tar -xzf RE4x-SD-Enhance-{{TAG}}-linux-x86_64.tar.gz`，进入目录后运行 `./RE4xSDEnhance`（NSH 生成的去空格文件名；保持 `nsh/` 与 `tools/` 同目录；`tools/ffmpeg` 需保留执行位）
3. 选择图片/视频，设置模型与倍率 1–8x（或目标尺寸），点「开始」

> 系统要求：Windows 10/11 x64（无需 .NET/WebView2/Python/Node，需系统 Vulkan loader 与 GPU 驱动）；Linux x86_64 需 Ubuntu 24.04 或更新（glibc 2.39+）、GTK 4 4.14+ 与 Pango/Cairo 等桌面栈（Ubuntu/Debian：`libgtk-4-1` 及其依赖）、X11 或 Wayland 显示服务、Vulkan loader 与可用 GPU 驱动/ICD（如 `libvulkan1`、`mesa-vulkan-drivers`）、`xdg-utils`，以及 `xdg-desktop-portal` 与 GTK backend（文件对话框）。NSH 通用清单还列 WebKitGTK 6.0（`libwebkitgtk-6.0-4`），但本应用不用 WebView，实际 runner `ldd` 无 WebKitGTK，实测不要求。运行时会生成 `TMP/` 与 `logs/`。

## ⚖️ 许可

GPL-3.0，免费开源，仅供学习参考，严禁商业倒卖。

**第三方组件**：Native Shell / NSH (Apache-2.0)、Real-ESRGAN (BSD-3)、FFmpeg (GPL/LGPL)、ncnn (BSD-3)、glslang (BSD-3)、RE+SPANV2 (NTIRE2026)。Linux 系统提供的 GTK 4、Pango、Cairo、X11/Wayland 库、Vulkan loader、xdg-utils 等不随包分发（本应用 runner `ldd` 不含 WebKitGTK）。

**Full Changelog**: https://github.com/hu568/RE4x/compare/{{PREV_TAG}}...{{TAG}}
