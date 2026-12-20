# RE4x SD Enhance

便携式 AI 图片/视频放大工具，支持 Windows 10/11 x64 与 Linux x86_64。应用采用 Native Shell（NSH）原生界面与 Rust 后端，所有处理均在本地完成，不上传文件、不联网、不监听端口。

## 功能

- **图片放大**：支持单张、多文件和整个目录，可按 1–8 倍比例或目标尺寸处理。
- **双模型混合**：图片任务可用两个模型分别放大，再按指定比例混合。
- **视频放大**：单遍完成放大与合成，保留原音频，支持 MP4、MOV、GIF 输出。
- **原生桌面体验**：支持文件对话框、拖拽、图片预览、深浅主题和结果另存。
- **便携与可靠**：无需 Python、Node、CUDA、PyTorch 或 WebView；失败时保护已有结果，并提供启动自检与运行日志。

图片与视频统一使用发行包自带 FFmpeg 中的 `realesrgan` 滤镜（Real-ESRGAN · ncnn-Vulkan）。模型固定放大 4 倍，再由 FFmpeg 缩放到目标倍率，不需要独立引擎程序。

## 快速开始

### Windows

1. 解压 `RE4x-SD-Enhance-v<版本>-windows-x86_64.zip`。
2. 双击解压目录中的 `RE4x SD Enhance.exe`。
3. 选择图片或视频，设置模型与放大方式，然后点击「开始」。

### Linux

1. 解压 `RE4x-SD-Enhance-v<版本>-linux-x86_64.tar.gz`。
2. 在解压目录运行：

```bash
./RE4xSDEnhance
```

3. 选择图片或视频，设置模型与放大方式，然后点击「开始」。

Linux 需要 GTK 4.14+、X11 或 Wayland、Vulkan loader/驱动等桌面运行库。完整系统要求、目录说明和故障排查见 [使用说明](docs/usage.md)。

## 可用模型

| 模型 | 适用场景 |
| --- | --- |
| `realesrgan-x4plus-anime` | 动漫图片，默认推荐 |
| `realesrgan-x4plus` | 通用图片 |
| `spanv2` | 高效细节增强 |
| `realesr-animevideov3-x4` | 通用视频超分 |

模型文件位于 `tools/models/`，由 `.param` 与 `.bin` 成对组成，Windows 与 Linux 共用。

## 文档

| 文档 | 内容 |
| --- | --- |
| [使用说明](docs/usage.md) | 安装启动、系统要求、功能设置、结果与日志、故障排查 |
| [开发指南](docs/development.md) | 开发环境、准备运行时工具、源码运行与常用命令 |
| [技术架构](docs/architecture.md) | 目录结构、TSX/Rust 分工、处理管线与平台集成 |
| [测试与验证](docs/testing.md) | 测试命令、覆盖范围、当前验证状态与已知边界 |
| [打包与发布](docs/releasing.md) | xtask、版本号、发行包、冒烟检查与发布流程 |

也可从 [文档导航](docs/README.md) 开始阅读。版本变化见 [CHANGELOG](CHANGELOG.md)，随包说明见 [RELEASE_INFO](RELEASE_INFO.txt)。

## 从源码构建

源码仓库不包含 FFmpeg 和模型等大型二进制文件。请先按 [开发指南](docs/development.md) 准备 NSH、Rust 与 `tools/`，再运行检查、测试或打包命令。

## 许可

本项目源码采用 [GPL-3.0](LICENSE)。Real-ESRGAN、FFmpeg、ncnn、glslang、Native Shell 等第三方组件遵循各自许可；系统提供的桌面与 Vulkan 运行库不随包分发。
