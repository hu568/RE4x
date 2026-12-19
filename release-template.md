<!--
RE4x GitHub Release 说明模板（与历史 Release 格式一致）

使用方法：
1. 复制本文件「模板正文」（HTML 注释之后的部分）到 release/v<版本>-notes.md
   （release/ 目录已 gitignore，notes 文件不进仓库；文件名如 v3.0.0-notes.md）
2. 替换占位符：
   - {{TAG}}      新版本号（如 v3.0.0）
   - {{PREV_TAG}} 上一版本号（如 v2.5.0，用于「修复（自 …）」与 Full Changelog 对比链接）
   - {{FIXES}}    本次修复/变更条目，照 CHANGELOG 要点写：
     每条一行「- **加粗标题**（[issue #N](链接)）: 一句说明——问题现象、原因、现在的行为」
     没有 issue 时省略括号链接
3. 「✨ 新特性」「📦 使用方法」「⚖️ 许可」三个小节是固定段落，每次原样保留
   （新特性段落若跨版本有变化，随版本更新其内容，但保留这三个小节标题与顺序）
4. 发行包由仓库根目录的 xtask 生成：
     cargo run --manifest-path xtask/Cargo.toml -- package
   → release/RE4x-SD-Enhance-v<版本>/ 与 release/RE4x-SD-Enhance-v<版本>.zip
5. 创建或更新 Release：

   gh release create {{TAG}} release/RE4x-SD-Enhance-{{TAG}}.zip \
     --repo hu568/RE4x --title "RE4x SD Enhance {{TAG}}" \
     --notes-file release/{{TAG}}-notes.md

   已发布的 Release 更新说明用：gh release edit {{TAG}} --notes-file ...
-->
便携式 AI 图片/视频放大工具包。无需安装、无需 CUDA/PyTorch、无需浏览器/WebView2、无需 Python/Node，解压双击 exe 即用。

## 🔧 修复（自 {{PREV_TAG}}）

{{FIXES}}

## ✨ 新特性（v3.0.0：Native Shell + Rust）

- **Native Shell + Rust 原生重写**：NSH 0.10.1 的 TSX 界面（内嵌 QuickJS，Win32 原生窗口 + Direct2D，不依赖 WebView2/浏览器）+ Rust 业务核心 `re4x-native`（nshm）
- **便携包零运行时依赖**：`RE4x SD Enhance.exe` + `nsh/` + `tools/`，一台 Windows 10/11 x64 解压即用；不需要 Python/Node/.NET，不联网、不占端口
- **四页工作流完整保留**：单张图片 / 批量处理 / 目录批量 / 视频处理；比例 1–8x 与目标尺寸（contain/cover）、双模型混合、图片 png/jpg、视频 mp4/mov/gif
- **原生文件对话框与拖拽**：rfd 原生选择/另存对话框、拖拽文件与图片预览、结果「打开 / 所在文件夹 / 另存为…」
- **视频单命令 / 自动回退**：ffmpeg 内嵌 realesrgan 滤镜时零中间帧；旧版 ffmpeg 自动回退「抽帧 → 逐帧放大 → 合成」，保留原音频
- **任务进度与日志**：结构化任务状态与中文阶段文案；`logs/sd-enhance.log` 每日轮转保留 7 天；清理缓存二次确认，有任务运行时拒绝
- **深浅主题与关于**：跟随系统或手动切换并持久化；关于页显示版本与相对日志路径，GitHub 链接交系统默认浏览器打开

## 📦 使用方法

1. 解压 zip（资源管理器直接解压即可），得到 `RE4x-SD-Enhance-{{TAG}}/` 目录
2. 双击目录根部的 `RE4x SD Enhance.exe`（保持 `nsh/` 与 `tools/` 与 exe 同目录，勿删）
3. 选择图片/视频，设置模型与倍率（或目标尺寸），点「开始」

> 系统要求：Windows 10/11 x64。首次运行会在程序目录旁生成 `TMP/` 与 `logs/`。

## ⚖️ 许可

GPL-3.0，免费开源，仅供学习参考，严禁商业倒卖。

**第三方组件**：Native Shell / NSH (Apache-2.0)、Real-ESRGAN (BSD-3)、FFmpeg (GPL/LGPL)、ncnn (BSD-3)、glslang (BSD-3)、RE+SPANV2 (NTIRE2026)

**Full Changelog**: https://github.com/hu568/RE4x/compare/{{PREV_TAG}}...{{TAG}}
