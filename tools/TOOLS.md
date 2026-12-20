# tools/ 目录说明

`tools/` 保存 RE4x 的运行时工具、模型和本地构建输入。大型二进制不进入 Git；完整发行包已经包含对应平台所需的文件。

## 运行时布局

| 源码目录中的文件 | Windows 发行包 | Linux 发行包 |
| --- | --- | --- |
| `tools/ffmpeg.exe` | `tools/ffmpeg.exe` | 不使用 |
| `tools/linux/ffmpeg` | 不使用 | 映射为 `tools/ffmpeg` |
| `tools/models/` | 原样复制 | 原样复制 |

FFmpeg 必须包含内嵌 `realesrgan` 滤镜。图片与视频统一通过该滤镜推理，不再需要独立的 `realesrgan-ncnn-vulkan` 引擎、`vcomp140.dll` 或抽帧回退流程。

`ffprobe` 是可选的视频信息探测工具；缺失时应用回退到 `ffmpeg -i`，不影响启动自检。

## 获取或构建

- **直接使用**：从完整发行包复制对应平台的 FFmpeg 和模型。
- **Windows 构建**：在 MSYS2 ucrt64 中运行 `ffmpeg-realesrgan/build_filter.sh`。
- **Linux 构建**：运行 `bash ffmpeg-realesrgan/linux/build-linux.sh --rebuild-ncnn --stage`，产物暂存到 `tools/linux/`。

完整环境要求与命令见 [开发指南](../docs/development.md)，滤镜源码和构建细节见 [ffmpeg-realesrgan/README.md](../ffmpeg-realesrgan/README.md)。

## 模型

默认模型文件如下：

```text
models/
├── realesrgan-x4plus-anime.param / .bin
├── realesrgan-x4plus.param / .bin
├── spanv2.param / .bin
└── realesr-animevideov3-x4.param / .bin
```

每个模型的 `.param` 与 `.bin` 必须成对。应用自动扫描 `models/*.param`，可自行增删；模型固定输出 4x，再由 FFmpeg 缩放到目标倍率或尺寸。

## 哈希基线与打包

- `PLAN/tools-baseline.sha256` 是本地优先基线，`xtask/tools-baseline.sha256` 是内置副本，两者应保持一致。
- 打包前逐文件校验源工具和模型，组装后再次校验落盘结果；缺失或哈希不符会停止出包。
- Windows 与 Linux 只选择自身需要的工具条目，不携带另一平台或已退役的二进制。
- 更新工具时应同步两份基线，不要绕过校验。具体流程见 [打包与发布](../docs/releasing.md)。

## 快速检查

```powershell
# Windows / PowerShell
& tools/ffmpeg.exe -hide_banner -filters | Select-String realesrgan
```

```bash
# Linux / WSL
tools/linux/ffmpeg -hide_banner -filters | grep realesrgan
```

滤镜专项测试见 [测试说明](../ffmpeg-realesrgan/tests/README.md)，应用测试入口见 [测试与验证](../docs/testing.md)。

## 本地构建输入

`ffmpeg-src/`、`ncnn-src/`、`ncnn-build/`、`build/`、旧备份和暂存二进制只用于本机构建，不随发行包复制。当前发行布局以实际归档和 [RELEASE_INFO.txt](../RELEASE_INFO.txt) 为准。
