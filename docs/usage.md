# 使用说明

RE4x SD Enhance 是便携式本地图片/视频放大工具。无需安装 Python、Node、CUDA、PyTorch、.NET 或 WebView，也不需要把文件上传到网络服务。

## 系统要求

### Windows

- Windows 10/11 x64。
- 系统 Vulkan loader（`vulkan-1.dll`）与可用的 GPU 驱动。
- 解压目录可移动，但请保持主程序、`nsh/`、`tools/` 和文档的相对位置不变。

### Linux

- Linux x86_64，基线为 Ubuntu 24.04 或更新版本，glibc 2.39+。
- GTK 4.14+、Pango、Cairo 等桌面运行库；Ubuntu/Debian 通常安装 `libgtk-4-1` 及其依赖。
- X11 或 Wayland 桌面显示服务。
- Vulkan loader 与可用驱动/ICD，例如 `libvulkan1` 和 `mesa-vulkan-drivers`；无硬件 GPU 的环境可使用 lavapipe 软件 Vulkan，但速度较慢。
- `xdg-utils` 提供 `xdg-open`，用于打开结果、所在文件夹和日志文件夹。
- 原生文件对话框需要 `xdg-desktop-portal` 与对应的 GTK backend。

本应用不使用 WebView。虽然 NSH 的通用依赖清单包含 WebKitGTK 6.0，但 RE4x 的实际 Linux runner 不链接 WebKitGTK，因此本包不强制要求它，也不要求 GTK 3。

## 安装与启动

### Windows

1. 解压 `RE4x-SD-Enhance-v<版本>-windows-x86_64.zip`。
2. 进入同名目录，双击 `RE4x SD Enhance.exe`。
3. 不要只复制 exe；`nsh/` 与 `tools/` 都是运行所需内容。

发行目录的核心结构如下：

```text
RE4x SD Enhance.exe
nsh/
tools/ffmpeg.exe
tools/models/
docs/
README.md / LICENSE / RELEASE_INFO.txt / CHANGELOG.md
```

### Linux

```bash
tar -xzf RE4x-SD-Enhance-v<版本>-linux-x86_64.tar.gz
cd RE4x-SD-Enhance-v<版本>-linux-x86_64
./RE4xSDEnhance
```

`RE4xSDEnhance` 是 NSH 生成的无扩展名主程序；`com.hu568.re4x.desktop` 是桌面入口。发行目录还包含 `nsh/`、AppStream 元数据、应用图标、`tools/ffmpeg`、模型和 `docs/`。

## 基本操作

1. 在左侧选择「单张图片」「批量处理」「目录批量」或「视频处理」。
2. 通过文件对话框或拖拽添加输入；目录模式还需要选择输出目录。
3. 选择模型、放大方式与输出格式。
4. 点击「开始」，等待进度完成。
5. 在结果卡片选择「打开」「所在文件夹」或「另存为…」。

同一时间只运行一个界面任务，任务期间不会重复提交。关闭窗口时，应用会清理其管理的子进程。

## 放大设置

### 按比例

界面提供 1–8 倍比例。模型始终先放大 4 倍，再由 FFmpeg 缩放到目标倍率；这并不是多遍重复推理。

### 按目标尺寸

- **contain（适应）**：保持宽高比，完整内容放入目标尺寸。
- **cover（裁剪）**：保持宽高比并覆盖目标尺寸，多余部分会被裁剪。

最终视频尺寸会调整为不小于 2 的偶数宽高，以兼容常见编码器。

### 双模型混合（仅图片）

图片任务可选择第二模型并设置混合比例。两个模型各处理一次，再由 FFmpeg 按比例混合；比例为 0 时只使用第一模型，比例为 1 时使用第二模型结果。

视频任务固定只使用第一模型，不执行双模型混合。切换到视频页时图片混合设置会暂时隐藏，切回图片页后恢复。

## 支持的格式

| 类型 | 格式 |
| --- | --- |
| 图片输入 | JPG、JPEG、PNG、WebP、BMP、TIFF |
| 图片输出 | PNG、JPG |
| 视频输入 | MP4、WebM、AVI、MOV、MKV |
| 视频输出 | MP4、MOV、GIF |

GIF 不作为图片输入。经典 TIFF 可读取尺寸；BigTIFF 不在支持范围内。

## 模型

| 模型 | 适用场景 | 固定输出 |
| --- | --- | --- |
| `realesrgan-x4plus-anime` | 动漫图片，默认推荐 | 4x |
| `realesrgan-x4plus` | 通用图片 | 4x |
| `spanv2` | 高效细节增强 | 4x |
| `realesr-animevideov3-x4` | 通用视频超分 | 4x |

`tools/models/` 中成对的 `.param` 与 `.bin` 会被自动发现，可自行增删模型。默认模型不存在时，应用回退到第一个可用模型。

## 输出、缓存与日志

- 单图结果写入 `TMP/single/`；批量任务结果写入 `TMP/results/<任务 ID>/`，目录模式可指定输出目录。
- 最终输出先写为同目录下的唯一 `.part` 临时文件，完整成功后再替换目标；失败或超时只清理本次临时文件，不破坏同名旧结果。
- 「清理缓存」只清理 `TMP/` 内容；任务排队或运行时会拒绝清理。
- 日志位于程序目录下的 `logs/sd-enhance.log`，Windows 界面显示为 `logs\sd-enhance.log`；日志每日轮转并保留 7 天。
- 「关于」窗口提供日志文件夹入口。反馈问题时请附上相关时间段的日志。

## 图片处理边界

- 支持带 alpha 的常见图片格式，透明通道会单独放大并保留到支持透明的输出格式。
- 16-bit 图片会降为 8-bit；调色板 PNG 的 tRNS 透明按既有行为可能丢失。
- 任一维过小的图片会先补边再裁回，以避免越界和 1×1 全黑；小于 8 像素的图片颜色仍受模型语义限制，不承诺得到符合预期的颜色。
- 视频会保留可复制的原音频；GIF 输出不包含音频。

## 故障排查

### 启动时提示缺少 FFmpeg 或 realesrgan 滤镜

请使用完整发行包中的 `tools/ffmpeg.exe`（Windows）或 `tools/ffmpeg`（Linux）。普通系统 FFmpeg 通常不含本项目所需的内嵌滤镜，不能直接替换。若文件被安全软件隔离，请恢复可信发行包中的文件。

### 提示模型缺失或不成对

检查 `tools/models/` 中每个模型是否同时存在 `.param` 与 `.bin`，并确认至少保留一个完整模型。

### Linux 无法打开文件对话框或结果

检查 `xdg-desktop-portal`、GTK backend 和 `xdg-utils` 是否安装，并确认当前存在可用的 X11 或 Wayland 桌面会话。

### 处理速度慢

Real-ESRGAN 推理依赖 Vulkan。请确认使用合适的硬件驱动；lavapipe 是软件实现，只适合功能验证或低性能场景。双模型图片任务会执行两次推理，耗时也会相应增加。

开发与源码构建见 [开发指南](development.md)，平台验证限制见 [测试与验证](testing.md)。
