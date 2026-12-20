# 技术架构

RE4x 采用 TSX 原生界面、Rust 业务核心和自构建 FFmpeg 滤镜三层结构。Windows 与 Linux 共用同一套界面与处理管线，只在路径、进程管理和系统集成处保留平台差异。

## 仓库结构

```text
app/
├── nsh.json                  应用元数据与版本唯一真源
├── App.tsx                   原生窗口与应用入口
├── src/                      页面、状态、设置、对话框与后端适配
├── tests/                    TSX 无头 UI 测试
└── ext/re4x-native/          Rust 原生业务模块
    ├── src/api.rs            模块 API 与全局状态
    ├── src/api_types.rs      Rust ↔ TSX 共享类型
    ├── src/pipeline.rs       单图、批量、目录与视频管线
    ├── src/ffmpeg.rs         滤镜、缩放、裁剪、混合与视频适配
    ├── src/process.rs        子进程托管与清理
    └── tests/real_assets.rs  真实 FFmpeg 与模型集成测试
xtask/                        独立构建、测试、打包与发版工具
tools/                        运行时 FFmpeg 与模型（大型文件不入 Git）
ffmpeg-realesrgan/            内嵌滤镜源码、构建脚本与专项测试
engine-src/                   已退役独立引擎的历史参考源码
test-data/                    只读测试素材
design/                       只读图标设计源
docs/                         按主题拆分的项目文档
release/                      本地打包输出（不入 Git）
```

## 调用关系

```text
App.tsx / app/src/**
        │ NSH 原生基元、signal/effect、Storage、Clipboard、onFileDrop
        ▼
app/src/backend.ts
        │ 唯一导入 re4x-native 的 TypeScript 模块
        ▼
Rust #[module] Re4x
        ├── 参数校验、模型解析、任务与缓存
        ├── pipeline.rs 统一处理管线
        │      └── ffmpeg.rs → tools/ffmpeg(.exe)
        └── 文件对话框、日志、系统集成与启动自检
```

`app/src/backend.ts` 定义窄后端接口，便于 UI 测试注入假后端。Rust 异步方法在 TSX 侧返回 Promise，并转换为 camelCase 方法名；错误以字符串拒绝，界面优先显示可操作的中文提示。

## 界面层

- `App.tsx` 挂载固定初始尺寸的原生窗口，并提供最小尺寸限制。Windows 使用 Win32 + Direct2D，Linux 使用 GTK 4。
- 左侧导航包含单张图片、批量处理、目录批量、视频处理，以及缓存、关于和主题入口。
- 四个页面共享放大设置；第二模型和混合比例只用于图片任务。
- 任务运行期间禁用重复提交，通过不重叠轮询读取状态与进度。
- 拖拽路径按平台解析：Windows 支持盘符和 UNC，POSIX 保留绝对路径并解码文件 URI。
- 主题可跟随系统或手动切换，选择通过 NSH Storage 持久化。

## 统一滤镜管线

图片和视频只有一条推理路径：FFmpeg 内嵌 `realesrgan` 滤镜以 ncnn-Vulkan 推理，模型固定输出 4x，再由 FFmpeg 缩放到目标倍率。没有独立引擎调用，也没有普通 FFmpeg 加抽帧的回退路径。

### 图片

- 单图、批量和目录模式共用 `pipeline.rs` 中的实现。
- 比例模式在 4x 输出后按目标比例缩放；尺寸模式按源宽高计算 contain 或 cover 计划，必要时使用临时尺寸文件后裁剪。
- 每个模型遍使用一条 FFmpeg 命令，不生成旧管线的 `pipe4x_*` 中间 PNG；尺寸和双模型场景仍使用受控临时文件。
- 启用第二模型时，两路结果分别暂存，再用 FFmpeg `blend` 混合；比例为 0 时管线只运行第一模型。
- 不同输出扩展名之间不能直接复制暂存字节，需要由 FFmpeg 编码为目标格式。

### 视频

- 单条 FFmpeg 命令完成放大、目标尺寸处理、编码与合成，不抽取中间帧。
- 视频固定只使用第一模型。
- 通过 FFmpeg progress 输出计算任务进度，尽可能复制原音频；视频输出支持 MP4、MOV 和 GIF。
- 视频信息优先由可选 `ffprobe` 获取，缺失时解析 `ffmpeg -i` 输出。

### 输出安全

图片与视频最终输出都先写为同目录唯一 `.part` 文件，成功后改名替换；失败、超时或进程终止时只清理本次临时文件，不删除已有结果。

## 进程与 GPU 管理

- 子进程通过参数数组直接启动，不经过 shell；stdin 置空，并同时排空 stdout 与 stderr。
- Windows 使用无控制台窗口创建标志和 Job Object，确保超时或退出时结束整棵进程树。
- Unix 让每个子进程自成进程组，超时、主动终止或应用关闭时对进程组发信号，覆盖孙进程。
- 全局 GPU 锁串行化图片推理与视频推理的整个子进程生命周期；探测、缩放、裁剪和混合不持有该锁。

## 任务、路径与缓存

- 任务状态固定为 `queued`、`running`、`succeeded`、`failed`，进度阶段由 Rust `Stage` 枚举提供。
- 最多保留 100 个任务，超限时只淘汰最早完成的任务及其缓存。
- 默认应用根目录是主程序所在目录；测试可通过 `RE4X_HOME` 覆盖。
- 缓存清理只处理 `TMP/` 内容，不跟随链接；有排队或运行中任务时拒绝清理。

## 启动自检与系统集成

- 启动时检查 FFmpeg 是否存在、能否执行、是否注册 `realesrgan` 滤镜，再检查模型配对。
- 滤镜阳性探测结果按 FFmpeg 路径与文件指纹缓存；阴性结果不缓存，替换文件后会重新探测。
- Windows 通过 ShellExecuteW 与 Explorer 打开结果或所在目录；Linux 使用 `xdg-open`，只保证打开所在文件夹，不保证选中文件。
- 文件选择与保存对话框由 Rust `rfd` 提供；Linux 使用 XDG Desktop Portal。
- 日志记录启动、自检、任务生命周期、子进程命令和失败 stderr 尾段，每日轮转并保留 7 天。
- 应用自身不联网、不启动 HTTP 服务；只有关于页的仓库链接交给系统浏览器。

构建入口见 [开发指南](development.md)，测试覆盖见 [测试与验证](testing.md)。
