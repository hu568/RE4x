# Changelog

## 未发布（目标 v3.1.0）

> 本轮为 filter-only 单引擎与 Linux 支持改造。日期：开发中（不写发布日期；本地验收包，尚未创建 GitHub Release）。

### ✨ 新功能

- **filter-only 单一推理路径**：图片（单张、批量、目录批量、尺寸 contain/cover、双模型混合）与视频（单遍滤镜、尺寸模式、MP4/MOV/GIF；固定只用第一模型）统一走 **ffmpeg 内嵌 realesrgan 滤镜（Real-ESRGAN · ncnn-Vulkan），模型固定 4x 后由 ffmpeg 缩放到目标倍率**。删除独立 `realesrgan-ncnn-vulkan` 引擎适配、启动自检的引擎必需检查、图片引擎调用以及视频抽帧回退；缺滤镜/缺 ffmpeg 时在 Preparing 阶段直接给出可操作中文错误，不创建结果目录、不跑回退。模型 `.param/.bin` 不重编、两平台共用。
- **滤镜补齐透明通道与像素格式**：带 alpha 的输入（RGBA/BGRA/ARGB/ABGR/YUVA420P/422P/444P 等）走 RGBA 四通道路径——输入先经 swscale 写入**按行对齐的 RGBA staging 缓冲**（行 stride 取 64 字节对齐，兼容 swscale SIMD 越界写），再**逐行 memcpy 打包**成 stride=w×4 的紧致 RGBA 交给引擎；RGB 走模型、alpha 由引擎内置 GPU bicubic 4x 单独放大（与旧独立引擎等价）。**输出侧** swscale 按协商后的 `outlink->format`（而非 `in->format`）构建并写入 outlink 分配的帧，转回带 alpha 的协商输出格式；不透明格式保持 3 通道 BGR24 路径（align=1 紧致行）。Windows 最终候选实测 18/18：RGBA PNG/TIFF、无损 RGBA WebP、LA 的 alpha 与旧引擎逐像素 max diff=0，RGB max diff≤3；有损 RGBA WebP alpha max diff=1（RGB 差异来自解码器）。16-bit PNG 自动降 8-bit（RGBA64 保留 alpha）、灰度/LA 正常、BMP/TIFF/WebP/JPEG 自动协商；调色板 PNG 的 tRNS 透明仍按旧行为丢弃（旧引擎 WIC 同样输出不透明 RGB）。CAPI 的 `realesrgan_process`/`realesrgan_process_rgba` 统一各平台通道契约并处理 R/B 适配，修复 Linux 红蓝交换。
- **Linux x86_64 支持（本地验收目标）**：Rust `re4x-native` 平台适配——`paths` 按平台解析工具名（Linux `tools/ffmpeg`、可选 `tools/ffprobe`）与日志相对路径（Linux `logs/sd-enhance.log`）；Unix 子进程自成进程组，超时/主动终止/关窗 `shutdown` 对整组 `SIGKILL`（含孙进程）；`xdg-open` 打开结果/所在文件夹/日志文件夹（带早退退出码错误与僵尸回收）；启动自检改探测 ffmpeg 是否内置 `realesrgan` 滤镜；rfd 对话框在 Linux 走 XDG Desktop Portal（不引入 GTK3 依赖）。
- **Linux 构建工具链**：新增 `ffmpeg-realesrgan/linux/build-linux.sh`——在 Ubuntu 24.04（WSL2 x86_64）上无需 root 准备 nasm/libvulkan-dev/libx264-dev/zlib1g-dev 私有 sysroot、静态构建 ncnn+glslang（Vulkan、无 OpenMP）、取 pristine FFmpeg n9.0 并编出内置 `realesrgan` 滤镜的 Linux `ffmpeg`，校验滤镜注册、打印大小/sha256/`ldd`，可 `--stage` 暂存为 `tools/linux/ffmpeg`；`build_filter.sh` 在 Linux 上自动转调该脚本。
- **TSX 界面跨平台**：拖拽 `file:` URI 按 `platform.os` 解析，Linux/POSIX 保留 `/` 并正确解码空格/Unicode 的文件 URL 与裸绝对路径，Windows 规则不变；「关于」文案改为 filter-only 口径、日志代码片字体回退到系统等宽字体。
- **视频页只保留第一模型**：视频页不再显示第二模型/混合比例控件（这两个设置只对图片任务有意义），改为显示「视频仅使用第一模型」提示；视频提交固定 `secondModel=null`、`mixRatio=0`，不做 blend。图片页的混合设置在切到视频页时隐藏但不失效，切回后恢复。无头 UI 用例新增对应用例。
- **xtask 跨平台打包与冒烟**：`package`/`smoke` 支持 `--target windows|linux`（默认宿主平台）。产物按平台+架构命名并互不覆盖：Windows `release/RE4x-SD-Enhance-v<ver>-windows-<arch>/` + `.zip`；Linux `release/RE4x-SD-Enhance-v<ver>-linux-<arch>/` + `.tar.gz`（纯 Rust tar+gzip，主程序与 `tools/ffmpeg` 置执行位）。NSH 输出隔离为 `release/.nsh-out` 与 `release/.nsh-out-linux`。Linux 主程序按真实 NSH 输出命名 **`RE4xSDEnhance`**（去空格）定位（去空格名 → `.desktop` 的 `Exec=` 名 → 原显示名回退；不重命名 NSH 输出；Windows 仍 `<Name>.exe`）。tools 清单按 target 校验：Windows 只带 `ffmpeg.exe`+models（不含独立引擎与 `vcomp140.dll`），Linux 只带 `tools/ffmpeg`+models（不含任何 `.exe/.dll`）；发行树审计拒绝混入另一平台或已退役工具。Linux 冒烟用无扩展名可执行文件、`PATH=/usr/bin:/bin`、读 `/proc/<pid>/fd` 与 `/proc/net/tcp{,6}` 检查 LISTEN，并按进程组 `SIGTERM→SIGKILL` 清理；`--extreme`/`--upx` 仅 Windows。
- **极小/退化输入稳健化**：滤镜对任一维小于 `prepadding+1`（默认模型 11、spanv2 17）的输入，按边缘复制 pad 到该阈值跑推理后裁回原区域，消除上游镜像公式在极小维度越界导致的 1x1 全黑与颜色垃圾值；两维均达标的正常输入仍走原快路径、输出与修复前逐字节一致。极小图（<8px）的颜色为模型固有语义，不承诺“正确”（旧独立引擎亦同）。
- **媒体输出失败保护**：图片与视频的最终输出改为同目录唯一临时文件 `<stem>.<32hex>.part.<ext>`，整条管线成功后 `fs::rename` 原子替换目标；失败/超时只清理本次临时文件，不再删除或覆盖输出目录中同名的旧结果，也不遗留 `output.<fmt>` 半件。
- **Linux 归档权限归一化**：WSL DrvFS 会把暂存文件全部报告为 0777；tar.gz 不再继承该权限，主程序与 `tools/ffmpeg` 固定 0755，其余文档、模型与数据文件固定 0644，避免整个包 world-writable 且文档带执行位。
- **体积**：Windows 包不再携带独立引擎（6,682,624 B）与其专属 `vcomp140.dll`（212,920 B）；原始未压缩字节合计减少约 6,895,544 B，实际归档差值与新发行体积以本地验收打包实测为准。工具最终：Windows `ffmpeg.exe` 20,944,384 B、Linux `ffmpeg` 20,847,024 B（未压缩；归档压缩后体积以最终验收包实测为准）。

### 🛠 修复

- **GPU 推理回归（评审 H-1）**：filter-only 切换后旧的引擎级全局 GPU 锁消失，可能并发拉起多个 Vulkan 推理进程；现恢复进程级 `GPU_LOCK` 串行锁，`upscale_image` 与 `single_pass_video` 的整个 ffmpeg 子进程生命周期持锁（探测、resize、crop、blend 不持锁），带诊断计数与可观察串行测试。
- **`.tiff` 输入必失败（评审 H-2）**：旧后端接受 `.tiff` 但 Rust 文件头解析只认 PNG/JPEG/GIF/BMP/WebP；现只读解析经典 TIFF（小端/大端首 IFD 的 ImageWidth/ImageLength；BigTIFF 不支持、畸形返回失败不 panic），并补真实 TIFF 管线测试。
- **替换 ffmpeg 后仍失败（评审 M-2）**：滤镜探测不再永久缓存阴性结果，阳性结果绑定 ffmpeg 文件的 (len, mtime) 指纹；原地替换 ffmpeg 后下一次调用重探，无需重启。
- **滤镜参数转义不全（评审 L-1）**：`filter_escape` 改为 ffmpeg 两层转义（选项层反斜杠、单引号、冒号；滤镜图层再处理反斜杠、单引号、`[`、`]`、`,`、`;`），模型名含这些字符时滤镜图不再被破坏。
- **双模型 ratio 极值写出错误格式（评审 M-1）**：`mix_ratio=1` + `.jpg` 输出曾把暂存 PNG 字节原样复制成 `.jpg`；现 `ffmpeg::blend` 的透传仅在同扩展名时直接复制，不同扩展名（暂存 PNG → JPG 等）经 ffmpeg 正确重编码为目标格式；`mix_ratio=0` 仍在管线层跳过第二模型。
- **滤镜丢 alpha**：旧内嵌滤镜只把输入转 BGR24 三通道再转回，透明 PNG/WebP 的 alpha 被丢弃；现按输入是否带 alpha 选择 RGBA 四道路径，透明输出与旧独立引擎等价（透明用例 max diff=0）。
- **Linux 拖放不可用**：`fileUriToPath` 原写死 Windows 规则，`file:///home/me/a.png` 被转成反斜杠相对路径、裸 `/home/me/a.png` 返回 null；现按平台解析 POSIX 路径，单图/批量/视频页拖放与预览恢复正常。
- **滤镜缺失时静默回退**：旧版无滤镜会回退到独立引擎/抽帧；现直接报可操作错误，不会出现「结果看似成功但流程已退化」。
- **Linux 路径/工具名写死 `.exe`、反斜杠日志路径**：工具名、`AppInfo.logRelativePath` 按平台生成；Windows 保持 `.exe` 与 `logs\sd-enhance.log`。
- **「关于」页面过期描述**：移除独立 `realesrgan-ncnn-vulkan` 引擎与两步管线文案，改为统一的滤镜口径；日志代码片字体在 Linux 有可用等宽回退。

### 📜 合规

- `tools/` 载荷变更：独立引擎与 `vcomp140.dll` 移出 Windows 发行清单（dumpbin 实测 `vcomp140.dll` 仅被旧独立引擎导入，`ffmpeg.exe` 与主程序均不导入）；模型文件不变。两份 tools 哈希基线已由 lead 同步重建为 **10 项**（Windows `tools/ffmpeg.exe`、Linux `tools/linux/ffmpeg`、8 个模型文件；不含独立引擎与 `vcomp140.dll`）；`xtask` 打包按 target 校验源与落盘，未通过拒绝出包。
- Linux 运行时所需的系统库由系统提供，不随包分发：真实 `nsh package --target linux` 产物中的 runner `RE4xSDEnhance` 经 `ldd` 实测链接 GTK 4（`libgtk-4.so.1`）、Pango/pangocairo、cairo、harfbuzz、fontconfig、gdk_pixbuf、epoxy、X11/xcb 与 Wayland 客户端库、`libvulkan.so.1`、libstdc++ 等，**不含 WebKitGTK**（本应用不用 WebView；NSH 官方通用运行清单列的 GTK 4.14+/Pango/WebKitGTK 6.0/glibc 2.39+ 中，WebKitGTK 实测不是本包要求）。另需 `xdg-utils`（`xdg-open`）与 `xdg-desktop-portal` + GTK backend（文件对话框）。`ffmpeg` 自身只动态依赖系统 libc/libm/libvulkan。
- 第三方组件许可不变：Native Shell / NSH (Apache-2.0)、Real-ESRGAN (BSD-3)、FFmpeg (LGPL/GPL)、ncnn (BSD-3)、glslang (BSD-3)、RE+SPANV2 (NTIRE2026)。应用本身仍不发起网络请求、不监听端口。

### 验证边界（如实）

- 已验证（Windows 最终候选）：`xtask test` **217 tests：215 passed / 0 failed / 2 skipped**（Rust lib 139 + `tests/real_assets` 31 + TSX 无头 UI 45；2 skipped 为 `#[ignore]` 用例（手工 parity 等）），`xtask` 自身 unit 16 + CLI 16 通过，`nsh check app` 通过（`No type errors in app`）。滤镜 alpha/像素格式 **18/18 PASS**、极小输入 `test_small_input.py` **16/16 PASS**（`tools/ffmpeg.exe` 20,944,384 B，SHA-256 `7f7eb12d872c6895ac9c4940f627634ead76abc8baf419cc171589aae9124063`）。用户提供的两张真实 128×128 RGBA PNG 在 2x/4x 下各 4/4 通过（alpha 0–255、透明角与主体保留）。最终 Windows 实包还经真实 UI 打开文件对话框、预览并处理 227771.png 4x，输出 512×512 RGBA、透明角为 0，关于页显示 v3.1.0，关窗退出正常。TSX 无头 UI 45 passed（App 21 + dialogs 13 + drop 7 + platform 4，其中 Linux 语义用例为 `platform:"linux"` 无头模拟）。早期构建上的 lib 132 / real_assets 16 记录已由最终候选的 139 / 31 取代（历史记录）。
- **Linux 实测（lavapipe 软件 Vulkan）**：`tools/linux/ffmpeg` 最终暂存（20,847,024 B，SHA-256 `7974daf9502ec65ab1bca32d90b7fd20c580934b11f9a291041f397ed6adfbb8`，已用 `build-linux.sh --rebuild-ncnn --stage` 实际构建并暂存，含 alpha/像素格式补丁与极小/退化输入修复）在 WSL2 Ubuntu 24.04.3 的 lavapipe 上 `test_filter_alpha.py` **18/18 PASS**、`test_small_input.py` **16/16 PASS**；同一对真实 128×128 RGBA PNG 在 2x/4x 下各 4/4 通过（alpha 0–255、透明角与主体保留）；`ldd` 仅 libc/libm/libmvec/libvulkan.so.1/ld-linux 等。Linux Rust lib **142 passed / 1 ignored**、`tests/real_assets` **31/31 PASS**（串行 5027.74 s）、`nsh check app`、xtask **unit 16 + CLI 19**、最终 19 文件实包与 WSLg `xtask smoke` 均通过；实包内 FFmpeg 对同一对透明 PNG 的 2x/4x 也为 4/4。**Dozen 硬件 Vulkan 后端推理数值正确但退出阶段仍 SIGSEGV/core dump（rc=139），不能写成硬件通过**；硬件后端与 Linux 最终冻结版结论以 `PLAN/linux-build-report.md` 为准。13:02 的旧二进制 17/18（swscale SIMD 写穿紧致缓冲）已由当前 18/18 取代。
- 范围边界/待验收：Xvfb 下的原生 GTK GUI 脚本**不是**四条原生测试全部 PASS（最后窗口关闭后测试 driver 报 `host left`，不等同于 Rust 崩溃）；真实桌面会话中的 rfd 文件对话框、拖放、`xdg-open` 打开/定位/日志文件夹、剪贴板、主题渲染尚未验收；Linux 侧 Rust 真实资产、完整应用打包与真实 WSLg 冒烟已完成上述实测；最终 Windows `.zip` 与 Linux `.tar.gz` 均已生成并回读校验，最终大小/SHA-256 记录于 `PLAN/final-integration-report.md`。

## v3.0.0 (2026-12-19)

### ✨ 新功能

- **Native Shell + Rust 重写**：桌面应用由 Python(pywebview)+HTML 重写为 NSH 0.10.1 原生应用——TSX 界面（内嵌 QuickJS 执行，Win32 原生窗口 + Direct2D 绘制，不依赖 WebView2/浏览器），业务核心为随应用编译的 Rust 原生模块 `app/ext/re4x-native`（nshm，`nsh-core 0.10.1`）。发布产物为 `RE4x SD Enhance.exe` + `nsh/` 的便携目录，运行时不需要 Python、Node、.NET 或网络
- **原生界面与四页工作流**：保留中文界面、WinUI 风格与单张图片 / 批量处理 / 目录批量 / 视频处理四页；四页共享放大设置（1–8x 比例或目标尺寸、contain/cover、第二模型混合、输出格式随页面切换）；全部改用 NSH 原生基元（View/Text/Scroll/Image/Input/Slider/Switch/Combobox/Dialog/InfoBar 等）与 NSH 样式/主题令牌，不引入 React/Vue/DOM/HTML；深浅主题跟随系统并可手动切换，选择经 NSH Storage 持久化
- **原生文件与结果操作**：图片/视频/目录/另存为对话框改由 Rust `rfd` 提供；新增拖拽（`onFileDrop`，前后端共用同一份扩展名列表，GIF 不再被当作图片输入）与图片预览；结果卡片保留「打开 / 所在文件夹 / 另存为…」，另存为改为直接复制到对话框选定的完整目标文件路径；「关于」保留 GitHub 链接（NSH `openUrl` 交系统默认浏览器打开）与复制链接反馈，日志只显示相对路径 `logs/sd-enhance.log`
- **任务与进度模型重构**：任务状态固定为 `queued | running | succeeded | failed`，进度阶段改用 `Stage` 枚举再映射中文文案（取代 `upscaling_frame_204` 这类字符串解析）；最多保留 100 个任务，超限只淘汰最早完成的并清理其结果缓存；结果与临时文件继续放在 `TMP/`
- **启动自检与子进程托管**：启动即检查引擎、ffmpeg、模型并给出可操作的中文提示；子进程统一用参数数组直接启动（不经 shell、无控制台窗口），同时排空 stdout/stderr，Windows Job Object 在超时或应用退出时结束整棵进程树；引擎调用仍由全局 GPU 锁串行化
- **日志与缓存保持并加固**：`logs/sd-enhance.log`（每日午夜轮转保留 7 天）记录启动、任务生命周期、子进程命令与失败 stderr 尾段；清理缓存只清 `TMP/` 内容、不跟随链接，有任务运行时拒绝（`tasks-running`）；`RE4X_HOME` 可覆盖应用根目录，打包时默认取 exe 所在目录
- **新构建与发版工具链 `xtask/`**：独立 Rust 二进制提供 `check`（`nsh check app`）、`test`（`nsh test app`）、`package [--skip-build]`、`version [X.Y.Z] [--build N]`；`package` 调 `nsh package app --target windows` 后组装 `release/RE4x-SD-Enhance-v<version>/`（应用 exe 与 `nsh/` 在根，原样复制 `tools/` 与文档），用 zip crate（deflate）打出顶层目录统一的发行 zip；打包时核对 tools 哈希基线，打印大小与 sha256，并回读 zip 逐条校验条目名
- **测试体系更新**：TSX 无头 UI 测试（`nsh test app`）覆盖四页切换、校验提示、任务中禁重复提交、进度阶段文案、结果动作、清理缓存被拒/成功、关于、主题持久化、单图/视频槽分离与拖拽扩展名；Rust 侧有纯逻辑单元测试与真实引擎/ffmpeg 集成测试（`app/ext/re4x-native/tests/real_assets.rs`，无 mock）；`xtask` 自身带单元测试与 CLI 测试

### 🛠 修复

- **单图与视频槽位串用**：旧界面两类文件共用一个变量，切换页面可能残留另一页的文件；新界面使用相互独立的槽位
- **GIF 可拖入却无法处理**：前端选择/拖拽与后端校验统一读取 `AppInfo` 的同一份扩展名与格式列表（图片 `.jpg .jpeg .png .webp .bmp .tiff`，视频 `.mp4 .webm .avi .mov .mkv`；图片输出 png/jpg，视频输出 mp4/mov/gif）
- **移除 .NET / WebView2 启动链**：不再依赖 .NET Framework 4.8、WebView2 与 pythonnet 重试逻辑；工具缺失由启动自检返回可操作的中文问题列表，而不是窗口崩溃
- **保留 v2.x 已修复的行为并等价迁移**：模型基名折叠导致静默黑帧（真实文件干解析）、批量/目录忽略尺寸模式、视频尺寸模式奇数宽高导致 libx264 失败（最终宽高取偶数且 ≥2）、错误日志只截头部而丢失真实报错（保留 stderr 尾段）、超大源图不再受 Pillow 像素上限限制（Rust 侧仅读文件头）等

### 📜 合规

- 移除 Python 实现（`server/`、`server/tests/`、`package_release.py`）及 pywebview、WinUIonWeb CSS 等仅属于旧网页界面的依赖；发行包不再包含 Python 运行时或 WebView 资源
- 工具链固定为 NSH **0.10.1** 与 Rust **1.97.0**（MSVC）+ Windows SDK；`app/nsh.json` 声明 `nsh: ">=0.10.1, <0.11"`，`nsh.lock` 锁定扩展依赖版本
- `tools/`（`ffmpeg.exe`、`realesrgan-ncnn-vulkan.exe`、`vcomp140.dll`、`models/`）继续原样分发，不重编译；`xtask package` 逐个核对 sha256 与 `PLAN/tools-baseline.sha256`（内置副本 `xtask/tools-baseline.sha256`）一致后才写入发行包
- 新增第三方组件 Native Shell (NSH)（Apache-2.0，https://nsh.dev）作为界面框架与随包运行时；Real-ESRGAN(BSD-3)、FFmpeg(LGPL/GPL)、ncnn(BSD-3)、glslang(BSD-3)、RE+SPANV2(NTIRE2026) 等原有组件许可不变
- 应用本身不发起网络请求，不提供 HTTP 服务、不监听端口；仅「关于」中的 GitHub 链接经系统默认浏览器打开；构建工具链首次使用 NSH 时下载 TypeScript 编译器属于开发期行为，不是运行时依赖

## v2.5.0 (2026-10-14)

### ✨ 新功能

- **关于页加入 GitHub 仓库链接**: 「关于」对话框新增仓库行——链接按钮通过新增的 `GuiApi.open_external(url)` 交给系统默认浏览器打开（WebView2 直接跳转会把 GUI 窗口整个换成网页），旁边附「复制链接」按钮（`navigator.clipboard`，成功/失败用 InfoBar 提示）；`open_external` 只接受 `http/https`，其余一律拒绝
- **启动默认模型固定为 R-ESRGAN 4x+ Anime**: 默认模型由 `server/models.py` 的 `DEFAULT_MODEL`（`realesrgan-x4plus-anime`）唯一提供，GUI 启动时经新增的 `GuiApi.get_default_model()` 预选下拉框，`core.parse_params` 的兜底同源——此前下拉框只是列表排序中的一项、与后端兜底是两个各写一份的字面量。用户删掉该模型时自动回退到第一个可用模型

### 🛠 修复

- **关于页泄漏用户安装绝对路径**: 发行版不应把 `D:\CODE\RE4x\logs\sd-enhance.log` 这类本机绝对路径显示在界面上。`get_log_path()`（返回绝对路径）改为 `get_log_rel_path()`，只对外给出相对程序根的 `logs\sd-enhance.log`；原先的「贴日志排查」入口改由「打开日志文件夹」按钮承接（绝对路径只在 Python 侧解析，不进 DOM）

## v2.4.0 (2026-10-12)

### ✨ 新功能

- **应用图标（Win11 Fluent「像素重生」）**: 新增 `design/icon/` 设计资源目录——蓝青渐变底板上，低分辨率像素块沿对角线逐级放大、汇入高清照片卡片；`icon.svg` 矢量源 + `design_brief.json` + 16/32/48/64/128/256/1024 多尺寸透明 PNG + 6 帧 `.ico`（`render_transparent.py` 矢量直渲染透明底、`build_assets.py` 组装 ico 与预览图）。图标已接入 `build.spec` 与 `app.py`，**exe 文件图标与 pywebview 窗口标题栏图标均已内嵌**
- **导航底部「清理缓存」**: 导航窗格「关于」上方新增清理项——二次确认对话框后清空 `TMP/`，成功/拒绝用 InfoBar（success/warning）提示；有任务运行中时拒绝（`error=tasks-running`），`clear_cache()` 返回 `{success, freed_bytes, error}`
- **默认放大目标 2x → 4x**: 四个功能页默认倍率由 2x 提升为 4x（模型原生倍率，减少二次 lanczos 缩放损失）

### 🛠 修复

- **批量 / 目录任务忽略尺寸模式**: 选「按目标尺寸」（width/height/crop）时，单图任务正确缩放到目标尺寸，但批量与目录任务仍按比例放大——`_compute_dimension_upscale()` 的计算结果没有传到批量/目录管线。现在单图 / 多文件 / 目录三条路径共用同一套尺寸换算（contain 适应 / cover 裁剪一致），新增回归测试覆盖批量与目录的尺寸模式

## v2.3.0 (2026-09-27)

### ✨ 新功能：WinUI 11 风格界面重构

- **WinUIonWeb 样式层**: 桌面 GUI 重构为 WinUI 11 风格，样式取自开源项目 [WinUIonWeb](https://github.com/Furry-Xiyi/WinUIonWeb)（**GPL-3.0**，仅取其 CSS——主题令牌 + 控件样式），不引入 Vue / 任何前端框架；交互（下拉弹层、滑条、开关、导航指示条、对话框）由原生 JS 实现，pywebview + WebView2 架构与 js_api 契约零改动
- **NavigationView 导航布局**: 左侧导航窗格（汉堡按钮收起、内容区左上角一键展开、选中项指示条）+ 右侧内容区（WinUI 式页面标题、切换入场动画）
- **设置区改为 Windows 11 设置卡片**: 放大模型、模式、倍数、混合、输出格式等排入 SettingsCard；控件换新——ComboBox 弹层（含选中胶囊）、Slider、ToggleSwitch、InfoBar、进度条 + 忙碌圈、关于页改为 ContentDialog
- **深浅主题**: 跟随系统（prefers-color-scheme），导航底部「深色模式」开关手动切换，localStorage（`re4x-theme`）持久化
- **拖拽 & 卡内预览**: 支持文件拖放到选择卡片，卡片内即时预览（<512KB base64），导航窗格收起带动画
- **零额外依赖**: 图标使用系统自带 Segoe Fluent Icons / Segoe MDL2 Assets 字体，发行包体积基本不变

### 🛠 修复

- **模型基名折叠导致静默黑帧**: 下拉框展示折叠基名（如 `realesr-animevideov3`），引擎与 ffmpeg 滤镜都直接拼接 `<基名>.param/.bin`，磁盘实际文件是 `realesr-animevideov3-x4` → 模型加载失败（滤镜端表现为**静默黑帧**）。新增 `resolve_model_param()` 把基名映射回磁盘真实 .param 干，`parse_params` 后供引擎与滤镜共用
- **滤镜端模型加载失败即报错退出**: 不再带着未加载的模型继续跑，初始化失败直接退出并给出明确错误
- **WinUIonWeb 许可标注**: GPL-3.0（原误标 MIT），版权与来源声明修正

## v2.2.0 (2026-08-14)

### ✨ 新功能：FFmpeg 滤镜链内嵌 Real-ESRGAN（issue #3）

- **realesrgan 滤镜**: 把 Real-ESRGAN（ncnn-Vulkan）编进自构建 ffmpeg 的 libavfilter（新增 `ffmpeg-realesrgan/` 源码目录：`vf_realesrgan.c` 滤镜 + extern "C" 桥接 + RE+SPANV2 引擎实现），一条命令完成视频放大：`ffmpeg -i in.mp4 -vf "realesrgan=model=...,scale=..." -c:v libx264 out.mp4`
- **消除中间帧**: 视频管线从「抽帧 → 引擎逐帧放大 → 合成」两步改为**单进程单命令**——帧在滤镜链内以 AVFrame 指针传递，零中间文件、零二次磁盘 IO、不再反复拉起引擎子进程（长视频不再产生几十 GB 临时帧）
- **自动回退**: `server/core.py` 启动时探测 `ffmpeg -filters`，无 realesrgan 滤镜（如 gyan 备选版 ffmpeg）自动回退旧两步管线，向后兼容
- **进度可见**: 单遍管线解析 `ffmpeg -progress`（out_time_us 对照源时长），GUI 进度条照常更新
- **视频尺寸**: scale 模式改为滤镜表达式 `trunc(iw*S/8)*2`（模型 4x 输出直接按比例缩放，顺带修复旧管线 scale 模式奇数尺寸会导致 libx264 报错的隐患）
- **构建**: `tools/build_ncnn.sh`（MinGW 静态 libncnn.a + Vulkan）+ `ffmpeg-realesrgan/build_filter.sh`（注册滤镜 + configure + make）；链接要点：`--extra-libs` 含 `-lstdc++` 触发 C++ 链接器，`-static` 与 MinGW import lib 冲突改为 `-static-libgcc -static-libstdc++`（vulkan-1.dll 为 Windows 系统库）
- **测试**: 新增滤镜探测断言 + 单遍管线零中间帧目录回归测试；全部视频端到端测试（mp4/mov/dimension）改走新管线自动验证

## v2.1.6 (2026-08-14)

### 🛠 修复

- **视频输出格式 AVI → MOV**（[issue #2](https://github.com/hu568/RE4x/issues/2)）: 原 `avi` 选项形同虚设——合并逻辑 `out_ext = 'gif' if output_format == 'gif' else 'mp4'` 把非 gif 一律输出为 `.mp4`，UI 却提供 avi 选项，功能与界面不一致。现将视频输出格式改为 `mp4 / mov / gif`：合并逻辑简化为 `out_ext = output_format`，MOV 复用 MP4 合并命令（libx264 + yuv420p + 音频 copy），ffmpeg 按 `.mov` 扩展名自动选择 mov muxer；AVI 源视频的读取（demuxer 白名单）保留不变
- **ffmpeg 白名单显式补 mov muxer**: configure 增加 `--enable-muxer=mov` 并重新构建最小版（mov 与 mp4 同源 `movenc.c`，此前随 mp4 一并注册，此次显式化以自文档化；体积不变约 7.5MB）
- **测试与文档**: 新增 MOV 视频端到端回归测试（真实引擎 + 抽帧验证容器可解码）；`test_parse_params_video_formats` 断言同步为 mp4/mov/gif；README / TOOLS.md / FFmpeg 构建文档 / AGENTS.md 同步更新

## v2.1.5 (2026-08-08)

### 🛠 修复

- **视频尺寸模式奇数宽高导致合并失败**（[issue #1](https://github.com/hu568/RE4x/issues/1)）: 尺寸模式（contain/crop）计算最终尺寸时只做 `round()`，可能得到奇数宽高（如 `round(960×2.2222)=2133`），而 libx264 + yuv420p 要求宽高为偶数，视频帧合并报 `width not divisible by 2` 失败。现在 `_compute_dimension_upscale()` 将最终宽高向下取整为偶数（`max(2, n & ~1)`），单图 crop 分支同步使用取偶后的尺寸（奇数目标输出与用户设定最多差 1px，属有意行为，保证任意尺寸模式结果均可直接编码）
- **错误日志截断丢失真实报错**: 帧提取/合并失败时 stderr 用 `[:500]` 截断头部，ffmpeg banner 占满后真正的报错行（如 `width not divisible by 2`）被截掉。改为 `_ffmpeg_error()` 保留 stderr 尾部

## v2.1.3 (2026-08-07)

### 🛠 修复

- **coreclr 回退**: `_ensure_dotnet()` 此前 netfx 加载失败会直接弹窗退出，**堵死了 pywebview 自带的「netfx 失败 → 自动切 coreclr」回退机制**。现在改为：netfx 重试 2 次失败后自动切 `PYTHONNET_RUNTIME=coreclr` 再试 2 次，都失败才弹窗。实测 `Failed to resolve Python.Runtime.Loader.Initialize`（netfx 解析 Python.Runtime.dll 失败）场景下，coreclr 回退可正常启动

## v2.1.2 (2026-08-07)

### 🛠 修复

- **pythonnet 加载自动重试**: `_ensure_dotnet()` 中 `import clr` 失败时**自动重试一次**（间隔 2 秒）。此前「解压后立刻双击」或杀软瞬时扫描锁定 DLL 会导致偶发启动失败——这类瞬时锁 1-2 秒即释放，重试后通常直接成功，不再弹窗打扰

## v2.1.1 (2026-08-07)

### 🛠 修复

- **启动自检（.NET 环境）**: 新增 `_ensure_dotnet()`——启动时检测 .NET Framework 版本（需 4.7.2+，读取注册表 Release 值）并预加载 pythonnet（`import clr`）。此前若 .NET 组件缺失/过旧，`webview.start()` 会以晦涩的 traceback 崩溃（`Failed to resolve Python.Runtime.Loader.Initialize`）；现在会弹出明确的中文提示框（附 .NET Framework 4.8 下载指引）并记录日志，不再裸报错
- **文档**: README 补充系统要求（Win10/11 + .NET Framework 4.8 + WebView2）；RELEASE_INFO 版本号更新

## v2.1.0 (2026-08-07)

### ✨ 新功能：SPANV2 引擎与模型

- **SPANV2 引擎**: 引入子项目 RE+SPANV2（NTIRE2026）的引擎源码到 `engine-src/`——Real-ESRGAN-ncnn-vulkan 改造版（`WITH_LAYER_convolutiondepthwise` + prepadding=16），配套编译产物替换 `tools/realesrgan-ncnn-vulkan.exe`（5.9MB → 6.4MB）
- **spanv2 模型**: 新增 `tools/models/spanv2`（NTIRE2026 Efficient SR，param + bin 仅 0.5MB），GUI 模型下拉自动探测并显示 "SPANV2 (NTIRE2026)"；实测 220×220 → 440×440 放大成功
- **测试**: `test_models` 增加 spanv2 检测断言（≥3 模型）
- **文档**: README 下载指引改为「自构建 SPANV2 引擎 / 原版引擎」双方案；TOOLS.md 记录 spanv2 与引擎更新；`.gitignore` 忽略引擎 .bak 备份

### 📜 合规

- **GPL 合规记录**: 当时的 FFmpeg 构建文档记录 libx264 具体版本（MSYS2 0.165.r3222）与 zlib 外部依赖、对应源码获取途径，说明本项目代码不构成衍生作品

## v2.0.0 (2026-08-06)

### 🎨 重写 GUI：Web 版 → 桌面应用

- **pywebview 桌面壳**: 替代 Flask + 浏览器架构，原生窗口 + 系统 WebView2 渲染，双击 exe 即用（无需浏览器、无需 HTTP）
- **全新前端**: `server/ui/index.html` 重写为桌面风格（侧边导航 + 卡片布局 + 原生文件对话框），通过 `window.pywebview.api.*` 桥接 Python
- **架构重构**: 删除 `routes.py` / `main.py` / Flask 依赖，业务逻辑抽取为 `server/core.py`（`UpscaleService` + `TaskManager`），新增 `gui_api.py` 桥接层
- **本地路径直读**: 不再上传文件，直接处理本地路径，去掉 50MB 上传限制与 MIME 校验
- **模型加载竞态修复**: pywebview 的 `js_api` 异步注入，前端初始化改为监听 `pywebviewready` 事件（此前立即执行会导致模型下拉框永远为空）
- **exe 放根目录**: 打包输出到项目根目录（`sd-enhance-server.exe` + `_internal/` 与 `tools/` 平级），解压即见、双击即用；删除 `start.bat`；frozen 路径解析改为「exe 同级」（dev 模式按文件位置推导项目根，任意 cwd 启动都正确）
- **视频格式修复**: `parse_params` 曾把非 png/jpg 的 `output_format` 静默改写成 `'png'`，导致视频任务报荒谬的「Unsupported output format: png」——改为按任务类型白名单校验（图片 png/jpg，视频 mp4/avi/gif），格式不再被篡改
- **ffmpeg 9.0 兼容**: 视频提取帧改用 `-fps_mode cfr`（9.0 移除了 `-vsync`，旧参数会导致提取必然失败）
- **端到端视频测试**: 新增真实 mp4 放大测试（提取→4x→缩放→合成），此前测试无视频成功路径、两个 bug 均未被覆盖
- **视频按尺寸修复**: 视频任务此前忽略 width/height（`target_scale` 为空时静默退回 2x），现完整支持按尺寸模式——contain 等比缩放、cover 缩放后居中裁剪，均有真实视频端到端测试
- **运行日志**: 新增 `server/logutil.py`，每次启动自动写 `logs/sd-enhance.log`（每日轮转保留 7 天），记录启动信息、任务生命周期、引擎/ffmpeg 子进程命令与失败 stderr；GUI「关于」弹窗显示日志路径，dev/测试环境同样写日志
- **子进程无窗口**: 新增 `server/procutils.py`，所有 ffmpeg/引擎子进程调用统一走 `popen()`（Windows 下自动加 `CREATE_NO_WINDOW`）——修复 GUI 使用时反复弹出空命令行终端的问题（共 9 处 Popen 全覆盖）
- **ffmpeg 自构建**: 发行 ffmpeg 换为自构建白名单最小版（ffmpeg 9.0 全静态，仅本项目所需组件），`tools/ffmpeg.exe` 103M → **7.5M**；发行 zip 降至约 62MB（当前构建与许可说明见 [ffmpeg-realesrgan/README.md](ffmpeg-realesrgan/README.md)）

### 📦 缩小发行包体积

- **精简 ffmpeg**: 全功能构建（295MB）→ gyan.dev essentials 精简构建（约 105MB）
- **模型精简**: 移除 `realesr-animevideov3` 系列（3.7MB），发行包仅保留 `realesrgan-x4plus` + `realesrgan-x4plus-anime`
- **移除调试运行库**: 删除 `vcomp140d.dll`
- **打包瘦身**: 移除 Flask/Werkzeug/cryptography 依赖，`build.spec` 改用 `collect_all('pywebview')` + `console=False`
- **默认模型调整**: `realesr-animevideov3` → `realesrgan-x4plus-anime`

### ✅ 测试

- `test_routes.py`（Flask API 测试）重写为 `test_core.py`（`UpscaleService` 测试：参数校验/单图管线/批量/目录/视频/zip），覆盖保持

### 📝 文档

- README / AGENTS.md 全面更新为新架构；修正 AGENTS.md 中"二进制已追踪"的过时描述

## v1.0.1 (2026-08-05)

### 🔒 安全加固

- **修复路径穿越漏洞**: `/api/results/<task_id>/...` 端点增加严格 task-id 格式校验（8 位十六进制）与 `os.path.commonpath` 目录边界检查，杜绝通过编码分隔符读取任意文件 (#380b6e6)
- **上传文件名清洗**: 保存上传文件前对文件名做 `basename` 处理，路径分隔符/穿越组件不再进入保存路径 (#380b6e6)
- **前端自 XSS 防护**: Web UI 中文件名、错误消息等用户可控内容插入 DOM 前统一转义 (#380b6e6)

### 🛠 修复

- **GPU 并发锁**: 视频帧批量放大期间全局锁覆盖整个引擎执行期，避免与单张请求并发抢占 GPU (#380b6e6)
- **参数校验**: 所有端点的 `scale`（0.1–8）与 `mix_ratio`（0–1）统一校验，拒绝非法/NaN/越界值返回 400 而非 500 (#380b6e6)
- **文档修正**: `/api/upscale/dir` 说明如实声明按设计可处理任意本地目录，避免误导 (#380b6e6)

### ✅ 测试

- 新增路径穿越、参数校验、NaN 拒绝等 10 个回归测试，完整套件 56 项全部通过 (#380b6e6)

## v1.0.0 (2026-06-27)

### ✨ 新功能

- **Flask 后端服务**: 实现完整的放大 API 路由、任务管理、统一放大管线 (#7db779c)
- **Web UI**: 基于真实 API 驱动的四标签页界面 — 单张/批量/目录/视频处理 (#7752e81)
- **统一放大管线**: 模型固定 4x → ffmpeg Lanczos 缩放到目标，支持 1x-8x 及精确尺寸 (#7db779c)
- **视频处理**: 提取帧 → 逐帧 AI 放大 → ffmpeg 合成（保留原音频）(#7db779c)
- **双级放大器混合**: 通过 ffmpeg blend 滤镜混合两个模型的放大结果 (#7752e81)
- **自动模型探测**: 扫描 `tools/models/*.param` 动态加载可用模型 (#6f862ec)
- **一键启动脚本**: `start.bat` 自动检测开发/生产模式并打开浏览器 (#46f449f)
- **PyInstaller 打包**: `build.spec` 配置，支持构建独立 exe 分发 (#664c5bc)
- **图片缩放/裁剪**: 统一管线第二步，支持 cover（裁剪）和 contain（适应）模式 (#664c5bc)

### 🛠 工程化

- **测试套件**: pytest 集成测试覆盖 engine/mixer/routes/resizer (#46f449f)
- **打包脚本**: `package_release.py` 自动构建并打包发行 zip (#664c5bc)
- **GPU 并发锁**: `threading.Lock` 确保同一时间只有一个引擎进程运行 (#7db779c)
- **路径感知**: 开发模式（python main.py）和生产模式（PyInstaller exe）自动切换路径 (#6f862ec)

### 🐛 修复

- **start.bat 编码**: 修复 GBK 编码兼容性和 CMD 语法（goto labels 替代 else if）(#4be8a1d)

### 📦 依赖

- Real-ESRGAN ncnn Vulkan — AI 图片放大引擎（需自行下载）
- FFmpeg — 视频处理、图片缩放/裁剪/混合（需自行下载）
